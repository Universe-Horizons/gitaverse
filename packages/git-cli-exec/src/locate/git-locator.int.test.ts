import { execFileSync } from 'node:child_process';
import { realpathSync } from 'node:fs';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  makeIsolatedGitEnv,
  RepoFixture,
  isOs,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';
import { RecordingLogger } from '@git-averse/testing';

import { unwrap } from '../__fixtures__/helpers.js';
import { infoOf, intStack } from '../__fixtures__/int-stack.js';
import { realEnv, realFs } from '../__fixtures__/real-os.js';
import { RealProcessSpawner } from '../__fixtures__/real-spawner.js';

import { GitLocator, wellKnownGitPaths } from './git-locator.js';

let env: IsolatedGitEnv;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

function gitVersionText(): string {
  return execFileSync(env.git, ['--version'], { env: { ...env.env }, encoding: 'utf8' });
}

function locator(vars: Readonly<Record<string, string>>): GitLocator {
  return new GitLocator({
    env: realEnv(vars),
    fs: realFs,
    spawner: new RealProcessSpawner(),
    logger: new RecordingLogger(),
  });
}

describe('GitLocator with real git', () => {
  it('finds git on PATH and parses its version and capabilities', async () => {
    const inst = unwrap(await locator(env.env).locate());
    const text = gitVersionText();
    expect(text).toContain(inst.version.raw);
    expect(inst.version.major).toBeGreaterThanOrEqual(2);
    expect(inst.capabilities.executable).toBe(inst.executable);
    expect(inst.capabilities.aheadBehindFormat).toBe(
      inst.version.minor >= 41 || inst.version.major > 2,
    );
    expect(inst.env['GIT_CONFIG_GLOBAL']).toBeUndefined();
    expect(inst.env['HOME']).toBe(env.env['HOME']);
  });

  it('uses a preferred absolute path', async () => {
    const found = unwrap(await locator(env.env).locate());
    const real = realpathSync(found.executable);
    const inst = unwrap(await locator(env.env).locate(real));
    expect(inst.executable).toBe(real);
    expect(inst.version).toEqual(found.version);
  });

  it('falls back to well-known locations when PATH has no git', async () => {
    const vars = { ...env.env, PATH: '/nonexistent-dir', Path: 'C:\\nonexistent' };
    const known = wellKnownGitPaths(realEnv(vars));
    const r = await locator(vars).locate();
    if (
      known.some((p) => {
        try {
          return realpathSync(p) !== '';
        } catch {
          return false;
        }
      })
    ) {
      expect(known).toContain(unwrap(r).executable);
    } else {
      expect(r.ok).toBe(false);
    }
  });

  it.skipIf(!isOs('win32'))('finds git.exe in Program Files on Windows', async () => {
    const vars = { ...env.env, Path: 'C:\\Windows\\System32' };
    const inst = unwrap(await locator(vars).locate());
    expect(inst.executable.toLowerCase()).toMatch(/git\.exe$/);
  });

  it.skipIf(!isOs('darwin'))(
    'finds Homebrew git (or the CLT git) on macOS without PATH',
    async () => {
      const inst = unwrap(await locator({ ...env.env, PATH: '/nonexistent' }).locate());
      expect(wellKnownGitPaths(realEnv(env.env))).toContain(inst.executable);
    },
  );

  it('reports GitNotFound for a missing preferred executable', async () => {
    const r = await locator(env.env).locate('/definitely/not/here/git');
    expect(r.ok ? undefined : r.error.code).toBe('GitNotFound');
  });

  it('probeRepo detects object format, commit-graph and Bloom filters', async () => {
    const { locator: loc, installation } = await intStack(env);
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .commit('b', { files: { 'b.txt': 'b\n' } })
      .build();
    try {
      expect(unwrap(await loc.probeRepo(installation, infoOf(repo)))).toEqual({
        objectFormat: 'sha1',
        hasCommitGraph: false,
        changedPathsBloom: false,
        refFormat: 'files',
        isShallow: false,
      });
      await repo.git(['commit-graph', 'write', '--reachable']);
      expect(unwrap(await loc.probeRepo(installation, infoOf(repo)))).toMatchObject({
        hasCommitGraph: true,
        changedPathsBloom: false,
      });
      await repo.git(['commit-graph', 'write', '--reachable', '--changed-paths']);
      expect(unwrap(await loc.probeRepo(installation, infoOf(repo)))).toMatchObject({
        hasCommitGraph: true,
        changedPathsBloom: true,
      });
    } finally {
      await repo.dispose();
    }
  });

  it('probeRepo detects a split commit-graph chain and a sha256 repository', async () => {
    const { locator: loc, installation } = await intStack(env);
    const repo = await RepoFixture.in(env)
      .init({ objectFormat: 'sha256' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build();
    try {
      await repo.git(['commit-graph', 'write', '--reachable', '--split', '--changed-paths']);
      expect(unwrap(await loc.probeRepo(installation, infoOf(repo)))).toEqual({
        objectFormat: 'sha256',
        hasCommitGraph: true,
        changedPathsBloom: true,
        refFormat: 'files',
        isShallow: false,
      });
    } finally {
      await repo.dispose();
    }
  });

  it('probeRepo reports NotARepository outside a repository', async () => {
    const { locator: loc, installation } = await intStack(env);
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build();
    const info = infoOf(repo);
    await repo.dispose();
    // HOME of the isolated environment is a plain directory outside any repository.
    const home = env.home as typeof info.gitDir;
    const r = await loc.probeRepo(installation, {
      ...info,
      worktree: null,
      gitDir: home,
      commonDir: home,
    });
    expect(r.ok ? undefined : r.error.code).toBe('NotARepository');
  });
});

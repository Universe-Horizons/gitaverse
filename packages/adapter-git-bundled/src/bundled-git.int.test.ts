import { existsSync } from 'node:fs';
import { chmod, mkdir, mkdtemp, readFile, rm, symlink, unlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, dirname, isAbsolute, join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { GitCommandBuilder } from '@git-averse/git-cli-exec';
import { makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { RecordingLogger } from '@git-averse/testing';

import { realEnv, realFs } from './__fixtures__/real-os.js';
import { RealProcessSpawner } from './__fixtures__/real-spawner.js';
import { BundledGitStrategy, bundleDirName, defaultLocatorChain } from './bundled-git.js';

let env: IsolatedGitEnv;
let root: string;
let layoutDir: string;

const win = process.platform === 'win32';
const arch = process.arch;

/** Absolute path of the test git (`env.git` may be a bare name resolved on PATH). */
function absoluteGit(git: string, vars: Readonly<Record<string, string>>): string {
  if (isAbsolute(git)) return git;
  const path = vars['PATH'] ?? vars['Path'] ?? '';
  for (const dir of path.split(delimiter)) {
    if (dir === '' || !isAbsolute(dir)) continue;
    for (const name of win ? [`${git}.exe`, git] : [git]) {
      if (existsSync(join(dir, name))) return join(dir, name);
    }
  }
  throw new Error(`test git not found: ${git}`);
}

/** Git for Windows install root (the directory holding `cmd\\git.exe`) above `git`. */
function windowsGitRoot(git: string): string {
  let d = dirname(git);
  for (let i = 0; i < 4; i++) {
    if (existsSync(join(d, 'cmd', 'git.exe'))) return d;
    d = dirname(d);
  }
  throw new Error(`not a Git for Windows layout: ${git}`);
}

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  const git = absoluteGit(env.git, env.env);
  root = await mkdtemp(join(tmpdir(), 'ga-bundle-'));
  const platform = win ? 'win32' : process.platform === 'darwin' ? 'darwin' : 'linux';
  layoutDir = join(root, bundleDirName(platform, arch));
  if (win) {
    // `cmd\\git.exe` is a launcher that resolves `mingw64` relative to itself, so the whole
    // install is exposed as the bundle through a junction (no admin rights needed).
    await symlink(windowsGitRoot(git), layoutDir, 'junction');
  } else {
    // A relocatable stand-in for a shipped git: forwards to the isolated test git.
    await mkdir(join(layoutDir, 'bin'), { recursive: true });
    const target = join(layoutDir, 'bin', 'git');
    await writeFile(target, `#!/bin/sh\nexec "${git}" "$@"\n`);
    await chmod(target, 0o755);
  }
});

afterAll(async () => {
  // Remove the junction itself first so nothing can ever recurse into the real git install.
  if (win) await unlink(layoutDir).catch(() => undefined);
  await rm(root, { recursive: true, force: true });
  await env.dispose();
});

function deps(vars = env.env) {
  return {
    env: realEnv(vars),
    fs: realFs,
    spawner: new RealProcessSpawner(),
    logger: new RecordingLogger(),
  };
}

describe('BundledGitStrategy with a real git', () => {
  it('locates the bundle and runs git through the core command path', async () => {
    const d = deps();
    const r = await new BundledGitStrategy(d, { bundleRoot: root }).locate();
    if (!r.ok || r.value === null) throw new Error('bundle not located');
    expect(r.value.executable.startsWith(layoutDir)).toBe(true);
    expect(r.value.version.major).toBeGreaterThanOrEqual(2);

    // Same path production uses: the builder (filtered env, pinned variables) and a spawner.
    const work = await mkdtemp(join(tmpdir(), 'ga-bundle-init-'));
    try {
      const cmd = GitCommandBuilder.for(null, r.value).sub('init').cwd(work).build();
      expect(cmd.rejected).toBeUndefined();
      expect(cmd.executable).toBe(r.value.executable);
      const h = d.spawner.spawn({
        executable: cmd.executable,
        args: cmd.args,
        cwd: work,
        env: cmd.env,
        stdin: 'ignore',
        windowsHide: true,
      });
      if (!h.ok) throw new Error('spawn failed');
      const drain = async (it: AsyncIterable<Uint8Array>): Promise<number> => {
        let n = 0;
        for await (const chunk of it) n += chunk.length;
        return n;
      };
      await Promise.all([drain(h.value.stdout), drain(h.value.stderr)]);
      expect((await h.value.exit).code).toBe(0);
      expect(await readFile(join(work, '.git', 'HEAD'), 'utf8')).toMatch(/^ref: refs\/heads\//);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it('is null for a root without a bundle and falls back to the system git', async () => {
    const empty = await mkdtemp(join(tmpdir(), 'ga-empty-'));
    try {
      const d = deps();
      expect(await new BundledGitStrategy(d, { bundleRoot: empty }).locate()).toEqual({
        ok: true,
        value: null,
      });
      const r = await defaultLocatorChain(d, { bundleRoot: empty }).locate();
      if (!r.ok || r.value === null) throw new Error('no system git');
      expect(r.value.executable.startsWith(empty)).toBe(false);
    } finally {
      await rm(empty, { recursive: true, force: true });
    }
  });

  it('honours the system-git toggle', async () => {
    const r = await defaultLocatorChain(deps(), { bundleRoot: root }).locate({
      useSystemGit: true,
    });
    if (!r.ok || r.value === null) throw new Error('no system git');
    expect(r.value.executable.startsWith(layoutDir)).toBe(false);
  });

  it.skipIf(win)('rejects a bundle that is not executable git', async () => {
    const bad = await mkdtemp(join(tmpdir(), 'ga-bad-'));
    try {
      const platform = process.platform === 'darwin' ? 'darwin' : 'linux';
      const dir = join(bad, bundleDirName(platform, arch), 'bin');
      await mkdir(dir, { recursive: true });
      await writeFile(join(dir, 'git'), '#!/bin/sh\nexit 3\n');
      await chmod(join(dir, 'git'), 0o755);
      const r = await new BundledGitStrategy(deps(), { bundleRoot: bad }).locate();
      expect(r).toEqual({ ok: true, value: null });
    } finally {
      await rm(bad, { recursive: true, force: true });
    }
  });
});

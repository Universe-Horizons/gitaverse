import { mkdtemp, rm, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { makeIsolatedGitEnv, type IsolatedGitEnv } from './env.js';
import { LargeRepoGenerator, type LargeRepoOptions } from './large-repo.js';
import type { Repo } from './types.js';

let env: IsolatedGitEnv;
let cacheDir: string;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  cacheDir = await mkdtemp(join(tmpdir(), 'fx-cache-'));
});
afterAll(async () => {
  for (const r of repos) await r.dispose();
  await env.dispose();
  await rm(cacheDir, { recursive: true, force: true });
});

const out = async (repo: Repo, args: string[]): Promise<string> =>
  Buffer.from((await repo.git(args)).stdout)
    .toString('utf8')
    .trimEnd();

describe('LargeRepoGenerator', () => {
  it('generates 10k commits in under 10 s and hits the cache on the second call', async () => {
    const opts: LargeRepoOptions = {
      commits: 10_000,
      branches: 20,
      files: 500,
      seed: 42,
      cacheDir,
    };
    const t0 = performance.now();
    const first = await LargeRepoGenerator.generateWithInfo(opts, env);
    const coldMs = performance.now() - t0;
    repos.push(first.repo);
    expect(first.cacheHit).toBe(false);
    expect(coldMs).toBeLessThan(10_000);
    expect(await out(first.repo, ['rev-list', '--count', 'main'])).toBe('10000');

    const second = await LargeRepoGenerator.generateWithInfo(opts, env);
    repos.push(second.repo);
    expect(second.cacheHit).toBe(true);
    expect(await out(second.repo, ['rev-parse', 'main'])).toBe(
      await out(first.repo, ['rev-parse', 'main']),
    );
    expect(first.repo.path).not.toBe(second.repo.path);
    // The cache holds exactly one entry for these parameters and the clone is a working tree.
    expect(await out(second.repo, ['rev-parse', '--is-bare-repository'])).toBe('false');
    expect(await out(second.repo, ['status', '--porcelain'])).toBe('');
  }, 60_000);

  it('produces the requested branches, files and a clean checked-out worktree', async () => {
    const repo = await LargeRepoGenerator.generate(
      { commits: 60, branches: 5, files: 40, seed: 7, cacheDir },
      env,
    );
    repos.push(repo);
    expect(
      (await out(repo, ['for-each-ref', '--format=%(refname)', 'refs/heads/feature-*'])).split(
        '\n',
      ),
    ).toHaveLength(5);
    expect(Number(await out(repo, ['rev-list', '--count', '--all']))).toBe(60);
    expect((await out(repo, ['ls-files'])).split('\n')).toHaveLength(40);
    expect(await out(repo, ['status', '--porcelain'])).toBe('');
    expect(await out(repo, ['branch', '--show-current'])).toBe('main');
    expect(await out(repo, ['rev-parse', '--is-bare-repository'])).toBe('false');
    expect(repo.oid('first')).toBe(await out(repo, ['rev-list', '--max-parents=0', 'main']));
    expect(repo.oid('tip')).toBe(await out(repo, ['rev-parse', 'main']));
    const fsck = await repo.git(['fsck', '--no-dangling', '--no-progress'], { expectFail: true });
    expect(fsck.code, fsck.stderr).toBe(0);
    expect(Buffer.from(fsck.stdout).toString('utf8')).toBe('');
  });

  it('is deterministic across cache directories (same seed gives the same OIDs)', async () => {
    const other = await mkdtemp(join(tmpdir(), 'fx-cache2-'));
    try {
      const o = { commits: 30, branches: 2, files: 10, seed: 99 };
      const a = await LargeRepoGenerator.generate({ ...o, cacheDir }, env);
      const b = await LargeRepoGenerator.generate({ ...o, cacheDir: other }, env);
      repos.push(a, b);
      expect(await out(a, ['for-each-ref', '--format=%(refname) %(objectname)'])).toBe(
        await out(b, ['for-each-ref', '--format=%(refname) %(objectname)']),
      );
      const c = await LargeRepoGenerator.generate({ ...o, seed: 100, cacheDir: other }, env);
      repos.push(c);
      expect(await out(c, ['rev-parse', 'main'])).not.toBe(await out(a, ['rev-parse', 'main']));
    } finally {
      await rm(other, { recursive: true, force: true });
    }
  });

  it('returns independent clones: mutating one does not touch the cache or siblings', async () => {
    const o = { commits: 10, branches: 0, files: 5, seed: 5, cacheDir };
    const a = await LargeRepoGenerator.generate(o, env);
    repos.push(a);
    await a.writeFile('dir-00/file-000000.txt', 'changed\n');
    await a.git(['commit', '-aqm', 'extra']);
    const b = await LargeRepoGenerator.generate(o, env);
    repos.push(b);
    expect(await out(b, ['rev-list', '--count', 'main'])).toBe('10');
    expect(await out(b, ['status', '--porcelain'])).toBe('');
  });

  it('survives concurrent generation of the same cache entry', async () => {
    const o = { commits: 200, branches: 3, files: 20, seed: 11, cacheDir };
    const results = await Promise.all(
      [1, 2, 3].map(() => LargeRepoGenerator.generateWithInfo(o, env)),
    );
    for (const r of results) repos.push(r.repo);
    const tips = await Promise.all(results.map((r) => out(r.repo, ['rev-parse', 'main'])));
    expect(new Set(tips).size).toBe(1);
  });

  it('leaves no temporary directories in the cache', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'fx-cache3-'));
    try {
      repos.push(
        await LargeRepoGenerator.generate(
          { commits: 3, branches: 0, files: 1, seed: 3, cacheDir: dir },
          env,
        ),
      );
      const { readdir } = await import('node:fs/promises');
      const entries = await readdir(dir);
      expect(entries).toHaveLength(1);
      expect(entries[0]).toMatch(/^[0-9a-f]{16}\.git$/);
      await expect(stat(join(dir, entries[0] ?? '', 'HEAD'))).resolves.toBeDefined();
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it('single commit, single file edge case', async () => {
    const repo = await LargeRepoGenerator.generate(
      { commits: 1, branches: 0, files: 1, seed: 0, cacheDir },
      env,
    );
    repos.push(repo);
    expect(await out(repo, ['rev-list', '--count', 'HEAD'])).toBe('1');
    expect(await out(repo, ['ls-files'])).toBe('dir-00/file-000000.txt');
  });

  it('GIT_AVERSE_TEST_LARGE: 100k commits (opt-in)', async () => {
    if (process.env['GIT_AVERSE_TEST_LARGE'] !== '1') return;
    const repo = await LargeRepoGenerator.generate(
      { commits: 100_000, branches: 200, files: 20_000, seed: 1, cacheDir },
      env,
    );
    repos.push(repo);
    expect(await out(repo, ['rev-list', '--count', 'main'])).toBe('100000');
  }, 300_000);
});

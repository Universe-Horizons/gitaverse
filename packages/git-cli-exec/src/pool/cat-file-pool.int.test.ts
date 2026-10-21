import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  makeIsolatedGitEnv,
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import { dec, unwrap, unwrapErr } from '../__fixtures__/helpers.js';
import { infoOf, intStack, type IntStack } from '../__fixtures__/int-stack.js';

import { CatFileBatchPool } from './cat-file-pool.js';

let env: IsolatedGitEnv;
let stack: IntStack;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
});
afterAll(async () => {
  await env.dispose();
});

function pool(
  repo: Repo,
  o: { max?: number; idleMs?: number; inlineMaxBytes?: number } = {},
): CatFileBatchPool {
  return new CatFileBatchPool(stack.executor, infoOf(repo), {
    max: o.max ?? 2,
    idleMs: o.idleMs ?? 60_000,
    inlineMaxBytes: o.inlineMaxBytes ?? 1024 * 1024,
    installation: stack.installation,
    clock: stack.clock,
  });
}

async function catFile(repo: Repo, ...args: string[]): Promise<Uint8Array> {
  return (await repo.git(['cat-file', ...args])).stdout;
}

describe.each(['sha1', 'sha256'] as const)(
  'CatFileBatchPool with real git (%s)',
  (objectFormat) => {
    let repo: Repo;
    beforeAll(async () => {
      repo = await RepoFixture.in(env)
        .init({ objectFormat })
        .commit('a', {
          files: { 'a.txt': 'alpha\n', 'dir/ünï code.txt': 'ü\r\n', 'empty.txt': '' },
        })
        .binary('bin.dat', new Uint8Array([0, 10, 13, 255, 0, 1]))
        .commit('b', { files: { 'b.txt': 'beta\n' } })
        .tag('v1', { at: 'b', message: 'release' })
        .build();
      await repo.git(['add', 'bin.dat']);
      await repo.git(['commit', '-qm', 'bin']);
    });
    afterAll(async () => {
      await repo.dispose();
    });

    it('round-trips commits, trees, blobs and tags', async () => {
      const p = pool(repo);
      try {
        for (const spec of [
          'HEAD',
          'HEAD^{tree}',
          'HEAD:a.txt',
          'HEAD:dir/ünï code.txt',
          'HEAD:empty.txt',
          'HEAD:bin.dat',
          'v1',
          'HEAD:dir',
        ]) {
          const r = unwrap(await p.read(spec));
          const oid = dec((await repo.git(['rev-parse', '--verify', spec])).stdout).trim();
          const type = dec(await catFile(repo, '-t', spec)).trim();
          const size = Number(dec(await catFile(repo, '-s', spec)).trim());
          const body = await catFile(repo, type, spec);
          expect(r.type, spec).toBe(type);
          expect(r.size, spec).toBe(size);
          expect([...r.body], spec).toEqual([...body]);
          expect(r.truncated).toBe(false);
          expect(r.oid).toBe(oid);
          expect(r.oid.length).toBe(objectFormat === 'sha1' ? 40 : 64);
          expect(unwrap(await p.info(spec))).toEqual({ oid: r.oid, type: r.type, size: r.size });
        }
        expect(unwrapErr(await p.info('HEAD:missing.txt')).code).toBe('NotFound');
        expect(p.stats.spawned).toBe(1);
      } finally {
        await p.dispose();
      }
    });

    it('serves concurrent requests with at most max processes', async () => {
      const p = pool(repo, { max: 2 });
      try {
        const specs = Array.from({ length: 30 }, (_, i) =>
          i % 3 === 0 ? 'HEAD:a.txt' : i % 3 === 1 ? 'HEAD:b.txt' : 'HEAD',
        );
        const results = await Promise.all(specs.map((s) => p.read(s)));
        for (const r of results) expect(r.ok).toBe(true);
        expect(p.stats.spawned).toBeLessThanOrEqual(2);
      } finally {
        await p.dispose();
      }
    });
  },
);

describe('CatFileBatchPool lifecycle with real git', () => {
  it('streams objects above the inline threshold, capped', async () => {
    const repo = await RepoFixture.in(env)
      .commit('base', { files: { 'x.txt': 'x\n' } })
      .largeFile('big.bin', 200_000)
      .build();
    await repo.git(['add', 'big.bin']);
    await repo.git(['commit', '-qm', 'big']);
    const p = pool(repo, { inlineMaxBytes: 1000 });
    try {
      const full = unwrap(await p.read('HEAD:big.bin', { maxBytes: 1_000_000 }));
      expect(full.body.length).toBe(200_000);
      expect([...full.body.subarray(0, 64)]).toEqual([
        ...(await catFile(repo, 'blob', 'HEAD:big.bin')).subarray(0, 64),
      ]);
      const capped = unwrap(await p.read('HEAD:big.bin', { maxBytes: 5000 }));
      expect(capped.body.length).toBe(5000);
      expect(capped.truncated).toBe(true);
    } finally {
      await p.dispose();
      await repo.dispose();
    }
  });

  it('idle processes exit on their own', async () => {
    const repo = await RepoFixture.in(env)
      .commit('base', { files: { 'x.txt': 'x\n' } })
      .build();
    const p = pool(repo, { idleMs: 50 });
    try {
      unwrap(await p.info('HEAD'));
      expect(p.stats.processes).toBe(1);
      await eventually(() => p.stats.processes === 0 && stack.scheduler.stats.running === 0, {
        timeoutMs: 5000,
      });
      unwrap(await p.info('HEAD'));
      expect(p.stats.spawned).toBe(2);
    } finally {
      await p.dispose();
      await repo.dispose();
    }
  });

  it('cancel mid-request kills and evicts; the pool keeps working', async () => {
    const repo = await RepoFixture.in(env)
      .commit('base', { files: { 'x.txt': 'x\n' } })
      .build();
    const p = pool(repo);
    try {
      const r = await p.info('HEAD', { signal: AbortSignal.abort() });
      expect(unwrapErr(r).code).toBe('Cancelled');
      unwrap(await p.info('HEAD'));
      const ac = new AbortController();
      const pending = p.read('HEAD:x.txt', { signal: ac.signal });
      ac.abort();
      const res = await pending;
      expect(res.ok ? 'ok' : res.error.code).toMatch(/ok|Cancelled/);
      unwrap(await p.read('HEAD:x.txt'));
    } finally {
      await p.dispose();
      await repo.dispose();
    }
  });

  it('after dispose, gc --prune=now succeeds (pack files are not held open)', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .commit('b', { files: { 'b.txt': 'b\n' } })
      .build();
    await repo.git(['repack', '-adq']);
    const p = pool(repo, { max: 3 });
    try {
      await Promise.all([p.read('HEAD:a.txt'), p.read('HEAD:b.txt'), p.read('HEAD')]);
      await p.dispose();
      expect(p.stats.processes).toBe(0);
      await repo.git(['commit', '--allow-empty', '-qm', 'c']);
      const gc = await repo.git(['gc', '--prune=now', '--quiet'], { expectFail: true });
      expect(gc.code, gc.stderr).toBe(0);
      expect(unwrapErr(await p.info('HEAD')).code).toBe('Cancelled');
    } finally {
      await p.dispose();
      await repo.dispose();
    }
  });
});

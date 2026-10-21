import { describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';

import { drain, errCode, fakeRepo } from '../read/__fixtures__/helpers.js';

import { hunk, porcelain, unitBlame } from './__fixtures__/unit.js';
import { BlameCache, estimateHunksBytes } from './cache.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;
const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const C = 'c'.repeat(40);
const text = porcelain([hunk(A, 1, ['x', 'y']), hunk(B, 3, ['z'])]);

describe('BlameCache', () => {
  const repo = fakeRepo();
  const key = (oid: string, p = 'f', o = {}) => BlameCache.key(repo, oid, path(p), o);

  it('keys distinguish repository, commit, path and every option', () => {
    const keys = new Set([
      key(A),
      key(B),
      key(A, 'g'),
      key(A, 'f', { ignoreWhitespace: true }),
      key(A, 'f', { moves: true }),
      key(A, 'f', { copies: true }),
      BlameCache.key(fakeRepo({ id: 'other' }), A, path('f'), {}),
    ]);
    expect(keys.size).toBe(7);
    expect(key(A, 'f', { moves: false })).toBe(key(A));
  });

  it('stores and returns hunks, refreshing recency', () => {
    const c = new BlameCache(1_000_000);
    const hs = [hunk(A, 1, ['x'])];
    expect(c.set('k', 'r', hs)).toBe(true);
    expect(c.get('k')).toBe(hs);
    expect(c.get('missing')).toBeUndefined();
    expect(c.size).toBe(1);
    expect(c.bytes).toBe(estimateHunksBytes(hs));
  });

  it('evicts least recently used entries when over capacity', () => {
    const one = [hunk(A, 1, ['x'.repeat(100)])];
    const size = estimateHunksBytes(one);
    const c = new BlameCache(size * 2 + 10);
    c.set('a', 'r', one);
    c.set('b', 'r', one);
    c.get('a');
    c.set('c', 'r', one);
    expect(c.get('b')).toBeUndefined();
    expect(c.get('a')).toBe(one);
    expect(c.get('c')).toBe(one);
    expect(c.bytes).toBeLessThanOrEqual(size * 2 + 10);
  });

  it('does not store a result larger than the capacity (and drops the old entry)', () => {
    const c = new BlameCache(100);
    expect(c.set('k', 'r', [hunk(A, 1, ['x'])])).toBe(false);
    expect(c.size).toBe(0);
    const big = new BlameCache(estimateHunksBytes([hunk(A, 1, ['x'])]));
    big.set('k', 'r', [hunk(A, 1, ['x'])]);
    expect(big.set('k', 'r', [hunk(A, 1, ['y'.repeat(10_000)])])).toBe(false);
    expect(big.get('k')).toBeUndefined();
    expect(big.bytes).toBe(0);
  });

  it('replaces an entry under the same key without double counting', () => {
    const c = new BlameCache(1_000_000);
    c.set('k', 'r', [hunk(A, 1, ['x'])]);
    const bytes = c.bytes;
    c.set('k', 'r', [hunk(A, 1, ['x'])]);
    expect(c.bytes).toBe(bytes);
    expect(c.size).toBe(1);
  });

  it('invalidateRepo and clear', () => {
    const c = new BlameCache(1_000_000);
    c.set('a', 'r1', [hunk(A, 1, ['x'])]);
    c.set('b', 'r2', [hunk(A, 1, ['x'])]);
    c.invalidateRepo('r1');
    expect(c.get('a')).toBeUndefined();
    expect(c.get('b')).toBeDefined();
    c.clear();
    expect([c.size, c.bytes]).toEqual([0, 0]);
  });

  it('a zero or negative capacity stores nothing', () => {
    for (const max of [0, -5]) {
      const c = new BlameCache(max);
      expect(c.set('k', 'r', [hunk(A, 1, ['x'])])).toBe(false);
    }
  });

  it('estimates grow with content', () => {
    expect(estimateHunksBytes([hunk(A, 1, ['x'.repeat(1000)])])).toBeGreaterThan(
      estimateHunksBytes([hunk(A, 1, ['x'])]) + 1500,
    );
    expect(estimateHunksBytes([])).toBe(0);
  });
});

describe('CachingBlamePort', () => {
  const blame = (
    u: ReturnType<typeof unitBlame>,
    r = 'HEAD',
    p = 'f.txt',
    o = {},
    repo = fakeRepo(),
  ) => u.blame.blame(repo, rev(r), path(p), o);

  it('resolves the revision, then serves the second call from the cache', async () => {
    const u = unitBlame();
    u.spawner.on(['rev-parse']).stdout(`${C}\n`).persist();
    u.spawner.on(['blame']).stdout(text);
    const first = await drain(blame(u));
    const second = await drain(blame(u));
    expect(second).toEqual(first);
    expect(u.allArgs()).toEqual([
      ['rev-parse', '--verify', '--end-of-options', 'HEAD^{commit}'],
      ['blame', '--porcelain', C, '--', 'f.txt'],
      ['rev-parse', '--verify', '--end-of-options', 'HEAD^{commit}'],
    ]);
    expect(u.blame.cache.size).toBe(1);
  });

  it('a moving ref is never stale: a new commit id means a new blame', async () => {
    const u = unitBlame();
    u.spawner.on(['rev-parse']).stdout(`${A}\n`);
    u.spawner.on(['rev-parse']).stdout(`${B}\n`);
    u.spawner.on(['blame']).stdout(porcelain([hunk(A, 1, ['old'])]));
    u.spawner.on(['blame']).stdout(porcelain([hunk(B, 1, ['new'])]));
    expect((await drain(blame(u)))[0]?.lines).toEqual(['old']);
    expect((await drain(blame(u)))[0]?.lines).toEqual(['new']);
    expect(u.blame.cache.size).toBe(2);
  });

  it('a full object id skips the resolution', async () => {
    const u = unitBlame();
    u.spawner.on(['blame']).stdout(text);
    await drain(blame(u, A));
    await drain(blame(u, A));
    expect(u.allArgs()).toEqual([['blame', '--porcelain', A, '--', 'f.txt']]);
    const s = 'd'.repeat(64);
    u.spawner.on(['blame']).stdout(porcelain([hunk(s, 1, ['q'])]));
    await drain(blame(u, s));
    await drain(blame(u, s));
    expect(u.spawner.calls).toHaveLength(2);
  });

  it('options, paths and repositories are separate cache entries', async () => {
    const u = unitBlame();
    u.spawner.on(['blame']).stdout(text).persist();
    await drain(blame(u, A));
    await drain(blame(u, A, 'f.txt', { ignoreWhitespace: true }));
    await drain(blame(u, A, 'g.txt'));
    await drain(blame(u, A, 'f.txt', {}, fakeRepo({ id: 'other' })));
    expect(u.spawner.calls).toHaveLength(4);
    await drain(blame(u, A, 'f.txt', { ignoreWhitespace: false }));
    expect(u.spawner.calls).toHaveLength(4);
  });

  it('does not cache failures, parse errors or cancelled runs', async () => {
    const u = unitBlame();
    u.spawner.on(['blame']).stderr("fatal: no such path 'f.txt' in HEAD\n").exit(128);
    u.spawner.on(['blame']).stdout(`${text}garbage\n`);
    u.spawner.on(['blame']).stdout(text);
    const s1 = blame(u, A);
    await drain(s1);
    expect(errCode(await s1.completion)).toBe('NotFound');
    const s2 = blame(u, A);
    await drain(s2);
    expect(errCode(await s2.completion)).toBe('ParseError');
    expect(u.blame.cache.size).toBe(0);
    expect((await drain(blame(u, A))).length).toBe(2);
    expect(u.blame.cache.size).toBe(1);
  });

  it('a cancelled run is not cached and kills git', async () => {
    const u = unitBlame();
    u.spawner.on(['blame']).stdout(text).hang();
    const s = blame(u, A);
    const it = s[Symbol.asyncIterator]();
    await it.next();
    s.cancel();
    expect(errCode(await s.completion)).toBe('Cancelled');
    expect(u.blame.cache.size).toBe(0);
    expect(u.spawner.calls[0]?.killed).toBe('tree');
  });

  it('an abort signal before resolution cancels without spawning blame', async () => {
    const u = unitBlame();
    u.spawner.on(['rev-parse']).stdout(`${A}\n`).hang();
    const ac = new AbortController();
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f'), {}, { signal: ac.signal });
    const pending = drain(s);
    await new Promise((r) => setImmediate(r));
    ac.abort();
    await pending;
    expect(errCode(await s.completion)).toBe('Cancelled');
    expect(u.allArgs().some((a) => a[0] === 'blame')).toBe(false);
  });

  it('cancelling while replaying a cached result reports Cancelled', async () => {
    const u = unitBlame();
    u.spawner.on(['blame']).stdout(text);
    await drain(blame(u, A));
    const s = blame(u, A);
    const it = s[Symbol.asyncIterator]();
    await it.next();
    s.cancel();
    expect(errCode(await s.completion)).toBe('Cancelled');
    expect(u.spawner.calls).toHaveLength(1);
  });

  it('propagates resolution failures and unexpected rev-parse output', async () => {
    const u = unitBlame();
    u.spawner.on(['rev-parse']).stderr('fatal: Needed a single revision\n').exit(128);
    const s1 = blame(u, 'nope');
    await drain(s1);
    expect(errCode(await s1.completion)).toBe('UnknownRevision');
    const u2 = unitBlame();
    u2.spawner.on(['rev-parse']).stdout('not an id\n');
    const s2 = blame(u2, 'HEAD');
    await drain(s2);
    expect(errCode(await s2.completion)).toBe('ParseError');
    expect(u2.allArgs().some((a) => a[0] === 'blame')).toBe(false);
  });

  it('rejects revisions that cannot be peeled safely', async () => {
    const u = unitBlame();
    const s = u.blame.blame(fakeRepo(), '--x' as never, path('f'), {});
    await drain(s);
    expect(errCode(await s.completion)).toBe('InvalidArgument');
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('results larger than the cache are streamed but not stored', async () => {
    const u = unitBlame({ cacheMaxBytes: 200 });
    u.spawner.on(['blame']).stdout(text).persist();
    expect((await drain(blame(u, A))).length).toBe(2);
    expect((await drain(blame(u, A))).length).toBe(2);
    expect(u.spawner.calls).toHaveLength(2);
    expect(u.blame.cache.size).toBe(0);
  });

  it('streams hunks before git finishes (cache fill happens on completion only)', async () => {
    const u = unitBlame();
    u.spawner.on(['blame']).stdout(text);
    const s = blame(u, A);
    const it = s[Symbol.asyncIterator]();
    const first = await it.next();
    expect(first.done).toBe(false);
    for (;;) if ((await it.next()).done === true) break;
    expect(u.blame.cache.size).toBe(1);
  });
});

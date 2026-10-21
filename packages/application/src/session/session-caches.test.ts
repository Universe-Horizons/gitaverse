import { describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  type Blob,
  type Diff,
  type FileDiff,
  type Ref,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import { AppError, ByteBudget, err, ok } from '@git-averse/kernel';

import { GenerationClock } from './generation-clock.js';
import { blobBytes, diffBytes, liveCacheKeyPrefix, SessionCaches } from './session-caches.js';

const oid = (c: string) => unsafeOid(c.repeat(40));

function ref(name: string, c = 'a'): Ref {
  return { name: unsafeRefName(name), oid: oid(c), objectType: 'commit', isHead: false };
}

function status(n: number): WorkingTreeStatus {
  return {
    head: { kind: 'branch', ref: unsafeRefName('refs/heads/main'), oid: oid('a') },
    entries: [],
    stashCount: n,
    operation: { kind: 'none' },
    untrackedMode: 'all',
    truncated: false,
  };
}

function blob(bytes: number): Blob {
  return {
    oid: oid('b'),
    size: bytes,
    bytes: new Uint8Array(bytes),
    truncated: false,
    info: { size: bytes, isBinary: true },
  };
}

function fileDiff(lines: number): FileDiff {
  return {
    path: 'src/a.ts' as FileDiff['path'],
    status: 'M',
    binary: false,
    hunks: [
      {
        header: { oldStart: 1, oldLines: lines, newStart: 1, newLines: lines, section: 'fn' },
        lines: Array.from({ length: lines }, (_, i) => ({
          kind: 'context' as const,
          text: `l${String(i)}`,
        })),
      },
    ],
    eol: 'lf',
    truncated: false,
    noNewlineAtEof: { old: false, new: false },
  };
}

function make(totalBytes = 100_000) {
  const generations = new GenerationClock();
  const budget = new ByteBudget(totalBytes);
  const slice = budget.reserve('s', 1);
  const caches = new SessionCaches(generations, slice, { detailsMax: 2 });
  return { generations, budget, slice, caches };
}

describe('SessionCaches', () => {
  describe('load (compare-and-set by area)', () => {
    it('loads once and serves hits while the areas are unchanged', async () => {
      const { caches, generations } = make();
      let calls = 0;
      const loader = async () => {
        calls++;
        return ok([ref('refs/heads/main')] as readonly Ref[]);
      };
      expect(await caches.load('refs', loader)).toEqual(ok([ref('refs/heads/main')]));
      expect(await caches.load('refs', loader)).toEqual(ok([ref('refs/heads/main')]));
      // A worktree change does not touch refs.
      generations.bump(['worktree']);
      await caches.load('refs', loader);
      expect(calls).toBe(1);
      expect(caches.stats).toEqual({ hits: 2, loads: 1, casRejected: 0 });
      generations.bump(['refs']);
      await caches.load('refs', loader);
      expect(calls).toBe(2);
    });

    it('a status read spanning an index bump is discarded and retried once', async () => {
      const { caches, generations } = make();
      let calls = 0;
      const result = await caches.load('status', async () => {
        calls++;
        if (calls === 1) generations.bump(['index']);
        return ok(status(calls));
      });
      expect(result).toEqual(ok(status(2)));
      expect(calls).toBe(2);
      expect(caches.status.get()?.value).toEqual(status(2));
      expect(caches.status.get()?.generations.index).toBe(1);
      expect(caches.stats.casRejected).toBe(1);
    });

    it('a retry that races again is returned but not cached', async () => {
      const { caches, generations } = make();
      let calls = 0;
      const result = await caches.load('status', async () => {
        calls++;
        generations.bump(['worktree']);
        return ok(status(calls));
      });
      expect(result).toEqual(ok(status(2)));
      expect(calls).toBe(2);
      expect(caches.status.get()).toBeUndefined();
      expect(caches.stats.casRejected).toBe(2);
    });

    it('a change in an unrelated area does not reject the write', async () => {
      const { caches, generations } = make();
      let calls = 0;
      await caches.load('opState', async () => {
        calls++;
        generations.bump(['worktree', 'refs']);
        return ok({ kind: 'none' } as const);
      });
      expect(calls).toBe(1);
      expect(caches.opState.get()?.value).toEqual({ kind: 'none' });
    });

    it('passes loader errors through and caches nothing', async () => {
      const { caches } = make();
      const e = AppError.create({ code: 'GitFailed', message: { key: 'k', fallback: 'f' } });
      expect(await caches.load('refs', async () => err(e))).toEqual(err(e));
      expect(caches.refs.get()).toBeUndefined();
    });
  });

  describe('invalidate', () => {
    async function filled() {
      const m = make();
      await m.caches.load('refs', async () => ok([ref('refs/heads/main')]));
      await m.caches.load('status', async () => ok(status(0)));
      await m.caches.load('opState', async () => ok({ kind: 'none' } as const));
      m.caches.details.set(oid('c'), {} as never);
      m.caches.diffs.set('commit:abc', fileDiff(2));
      m.caches.diffs.set(`${liveCacheKeyPrefix}worktree:src/a.ts`, fileDiff(2));
      m.caches.blobs.set('blob:abc', blob(10));
      m.caches.blobs.set(`${liveCacheKeyPrefix}worktree:a.bin`, blob(10));
      return m;
    }

    it('a working-tree edit drops status and live entries only', async () => {
      const { caches } = await filled();
      caches.invalidate(['worktree']);
      expect(caches.refs.get()).toBeDefined();
      expect(caches.opState.get()).toBeDefined();
      expect(caches.status.get()).toBeUndefined();
      expect(caches.details.size).toBe(1);
      expect(caches.diffs.has('commit:abc')).toBe(true);
      expect(caches.diffs.has(`${liveCacheKeyPrefix}worktree:src/a.ts`)).toBe(false);
      expect(caches.blobs.has('blob:abc')).toBe(true);
      expect(caches.blobs.has(`${liveCacheKeyPrefix}worktree:a.bin`)).toBe(false);
    });

    it('a refs change drops refs and status (upstream tracking) but keeps op state', async () => {
      const { caches } = await filled();
      caches.invalidate(['refs']);
      expect(caches.refs.get()).toBeUndefined();
      expect(caches.status.get()).toBeUndefined();
      expect(caches.opState.get()).toBeDefined();
      expect(caches.diffs.has(`${liveCacheKeyPrefix}worktree:src/a.ts`)).toBe(true);
    });

    it('opState drops op state and status', async () => {
      const { caches } = await filled();
      caches.invalidate(['opState']);
      expect(caches.opState.get()).toBeUndefined();
      expect(caches.status.get()).toBeUndefined();
      expect(caches.refs.get()).toBeDefined();
    });

    it('objects and an empty list drop nothing', async () => {
      const { caches } = await filled();
      caches.invalidate([]);
      caches.invalidate(['objects']);
      expect(caches.refs.get()).toBeDefined();
      expect(caches.status.get()).toBeDefined();
      expect(caches.diffs.size).toBe(2);
    });

    it('a live key overwritten with an immutable key is no longer tracked as live', async () => {
      const { caches } = make();
      const key = `${liveCacheKeyPrefix}x`;
      caches.diffs.set(key, fileDiff(1));
      caches.diffs.delete(key);
      caches.diffs.set('commit:x', fileDiff(1));
      caches.invalidate(['index']);
      expect(caches.diffs.has('commit:x')).toBe(true);
    });
  });

  describe('byte budget', () => {
    it('diffs and blobs share the slice and evict least recently used entries', () => {
      const { caches, slice } = make(2000);
      expect(caches.blobs.set('blob:1', blob(700))).toBe(true);
      expect(caches.blobs.set('blob:2', blob(700))).toBe(true);
      expect(caches.blobs.set('blob:3', blob(700))).toBe(true);
      expect(caches.blobs.has('blob:1')).toBe(false);
      expect(slice.used).toBeLessThanOrEqual(slice.limit);
      expect(caches.blobs.set('huge', blob(5000))).toBe(false);
    });

    it('evicted live entries are forgotten too', () => {
      const { caches } = make(1000);
      caches.blobs.set(`${liveCacheKeyPrefix}1`, blob(600));
      caches.blobs.set('blob:2', blob(600));
      expect(caches.blobs.has(`${liveCacheKeyPrefix}1`)).toBe(false);
      caches.invalidate(['worktree']);
      expect(caches.blobs.has('blob:2')).toBe(true);
    });

    it('details are bounded by count', () => {
      const { caches } = make();
      caches.details.set(oid('1'), {} as never);
      caches.details.set(oid('2'), {} as never);
      caches.details.set(oid('3'), {} as never);
      expect(caches.details.size).toBe(2);
      expect(caches.details.has(oid('1'))).toBe(false);
    });

    it('dispose empties everything and returns the bytes', async () => {
      const { caches, slice } = make();
      await caches.load('refs', async () => ok([]));
      caches.blobs.set('blob:1', blob(100));
      caches.diffs.set('d', fileDiff(3));
      caches.details.set(oid('1'), {} as never);
      caches.dispose();
      expect(slice.used).toBe(0);
      expect(caches.refs.get()).toBeUndefined();
      expect(caches.details.size).toBe(0);
      expect(caches.blobs.set('blob:2', blob(1))).toBe(false);
    });
  });

  describe('size estimates', () => {
    it('grow with content', () => {
      expect(diffBytes(fileDiff(10))).toBeGreaterThan(diffBytes(fileDiff(1)));
      const small: Diff = { files: [], truncated: false };
      const big: Diff = {
        files: [
          { path: 'a' as never, status: 'M', binary: false },
          { path: 'b' as never, origPath: 'c' as never, status: 'R', binary: false },
        ],
        truncated: false,
      };
      expect(diffBytes(big)).toBeGreaterThan(diffBytes(small));
      expect(blobBytes(blob(1000))).toBe(1256);
    });

    it('count headers without a section and unicode text', () => {
      const d = fileDiff(1);
      const noSection: FileDiff = {
        ...d,
        origPath: 'old name ü.ts' as FileDiff['path'],
        hunks: [{ header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 }, lines: [] }],
      };
      expect(diffBytes(noSection)).toBeGreaterThan(0);
    });
  });
});

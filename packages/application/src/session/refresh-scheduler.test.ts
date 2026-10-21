import { describe, expect, it, vi } from 'vitest';

import { unsafeRefName } from '@git-averse/domain';
import { AppError, deferred, ok, type AsyncResult } from '@git-averse/kernel';
import type { RefUpdatePort } from '@git-averse/ports';
import { scriptedPort } from '@git-averse/testing';

import { makeHarness, makeInfo, untracked, type Harness } from './__fixtures__/harness.js';
import { maxEchoPathsPerArea } from './refresh-scheduler.js';

/** Runs a write whose body the test controls. */
function openWrite(h: Harness, touches: Parameters<Harness['lock']['write']>[1]['touches']) {
  const started = deferred<undefined>();
  const finish = deferred<undefined>();
  const done = h.lock.write(
    async (): AsyncResult<undefined> => {
      started.resolve(undefined);
      await finish.promise;
      return ok(undefined);
    },
    { touches },
  );
  return {
    started: started.promise,
    end: async () => {
      finish.resolve(undefined);
      await done;
      await h.settle();
    },
  };
}

const mainRef = unsafeRefName('refs/heads/main');

describe('RefreshScheduler', () => {
  describe('debounce', () => {
    it('refreshes on the trailing edge after minWaitMs', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'worktree', path: '/repo/a.txt' }]);
      await h.clock.advance(149);
      expect(h.changed()).toEqual([]);
      expect(h.refresh.stats.pending).toEqual(['worktree']);
      await h.clock.advance(1);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      expect(h.changed()[0]).toMatchObject({ areas: ['worktree'], cause: 'watcher' });
      expect(h.generations.current().worktree).toBe(1);
      expect(h.refresh.stats.refreshes).toBe(1);
    });

    it('coalesces notifications inside the window into one event', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(100);
      h.refresh.notify([{ area: 'config' }, { area: 'worktree' }]);
      await h.clock.advance(100);
      h.refresh.notify([{ area: 'opState' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['worktree', 'config', 'opState']]);
    });

    it('never waits longer than maxWaitMs after the first pending change', async () => {
      const h = await makeHarness();
      for (let t = 0; t < 2000; t += 100) {
        h.refresh.notify([{ area: 'worktree' }]);
        await h.clock.advance(100);
      }
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      expect(h.clock.elapsed).toBe(2000);
    });

    it('adapts the wait: clamp(2 × last refresh, 150, 2000)', async () => {
      const h = await makeHarness({ statusDelayMs: 400 });
      expect(h.refresh.stats.nextWaitMs).toBe(150);
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.clock.advance(400);
      await h.settle();
      expect(h.refresh.stats.lastRefreshMs).toBe(400);
      expect(h.refresh.stats.nextWaitMs).toBe(800);
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(799);
      expect(h.changed()).toHaveLength(1);
      await h.clock.advance(1);
      await h.settle();
      expect(h.changed()).toHaveLength(2);
    });

    it('caps the adaptive wait at maxWaitMs', async () => {
      const h = await makeHarness({ statusDelayMs: 5000 });
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.clock.advance(5000);
      await h.settle();
      expect(h.refresh.stats.lastRefreshMs).toBe(5000);
      expect(h.refresh.stats.nextWaitMs).toBe(2000);
    });

    it('ignores empty notifications and notifications while stopped', async () => {
      const h = await makeHarness({ start: false });
      h.refresh.notify([{ area: 'worktree' }]);
      await h.refresh.start();
      h.refresh.notify([]);
      await h.clock.advance(5000);
      expect(h.changed()).toEqual([]);
    });
  });

  describe('writes', () => {
    it('buffers events during a write and flushes them with the touches on writeEnd', async () => {
      const h = await makeHarness();
      const w = openWrite(h, ['head', 'refs']);
      await w.started;
      h.refresh.notify([{ area: 'worktree' }]);
      h.refresh.notify([{ area: 'config' }, { area: 'worktree' }]);
      await h.clock.advance(10_000);
      expect(h.changed()).toEqual([]);
      expect(h.refresh.stats.writing).toBe(true);
      expect(h.refresh.stats.bufferedDuringWrite).toBe(3);
      await w.end();
      expect(h.changed().map((e) => [e.areas, e.cause])).toEqual([
        [['refs', 'head', 'worktree', 'config'], 'command'],
      ]);
    });

    it('a write with no touches still flushes what was buffered', async () => {
      const h = await makeHarness();
      const w = openWrite(h, []);
      await w.started;
      h.refresh.notify([{ area: 'opState' }]);
      await w.end();
      expect(h.changed().map((e) => [e.areas, e.cause])).toEqual([[['opState'], 'watcher']]);
    });

    it('a write with nothing to refresh emits nothing', async () => {
      const h = await makeHarness();
      const w = openWrite(h, []);
      await w.started;
      await w.end();
      expect(h.changed()).toEqual([]);
    });

    it('a debounced refresh pending when the write starts is folded into the flush', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(50);
      const w = openWrite(h, ['index']);
      await w.started;
      await h.clock.advance(1000);
      expect(h.changed()).toEqual([]);
      await w.end();
      expect(h.changed().map((e) => e.areas)).toEqual([['index', 'worktree']]);
    });

    it('a forceRefresh inside the write covers earlier buffered changes of its areas only', async () => {
      const h = await makeHarness();
      const w = openWrite(h, ['refs', 'head']);
      await w.started;
      h.refresh.notify([{ area: 'refs' }]);
      await h.refresh.forceRefresh(['refs', 'head'], 'command');
      expect(h.changed().map((e) => [e.areas, e.cause])).toEqual([[['refs', 'head'], 'command']]);
      h.refresh.notify([{ area: 'index' }]);
      await w.end();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'head'], ['index']]);
    });

    it('a change of a forced area after the forced refresh is still refreshed', async () => {
      const h = await makeHarness();
      const w = openWrite(h, ['refs']);
      await w.started;
      await h.refresh.forceRefresh(['refs'], 'command');
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/heads/x') }]);
      await w.end();
      expect(h.changed().map((e) => [e.areas, e.cause])).toEqual([
        [['refs'], 'command'],
        [['refs'], 'watcher'],
      ]);
    });
  });

  describe('echo detection by fingerprint', () => {
    it('the late watcher echo of a refreshed command is a no-op', async () => {
      const h = await makeHarness();
      const w = openWrite(h, ['refs', 'head', 'index']);
      await w.started;
      // The command moves the branch and rewrites the index.
      h.fs.seed({
        '/repo/.git/refs/heads/main': `${'b'.repeat(40)}\n`,
        '/repo/.git/index': 'DIRC-index-v2',
      });
      await h.refresh.forceRefresh(['refs', 'head', 'index'], 'command');
      await h.refresh.recordFingerprint();
      await w.end();
      expect(h.changed()).toHaveLength(1);
      // The watcher reports the same files late.
      h.refresh.notify([
        { area: 'refs', ref: mainRef, path: '/repo/.git/refs/heads/main' },
        { area: 'index', path: '/repo/.git/index' },
      ]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      expect(h.refresh.stats.dedupedEchoes).toBe(1);
      // A real external change afterwards is refreshed.
      h.fs.seed({ '/repo/.git/refs/heads/main': `${'c'.repeat(40)}\n` });
      h.refresh.notify([{ area: 'refs', ref: mainRef, path: '/repo/.git/refs/heads/main' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([
        ['refs', 'head', 'index'],
        ['refs', 'head'],
      ]);
    });

    it('a duplicate notification of an already refreshed file state is dropped', async () => {
      const h = await makeHarness();
      h.fs.seed({ '/repo/.git/config': '[core]\n\tbare = false\n' });
      h.refresh.notify([{ area: 'config', path: '/repo/.git/config' }]);
      await h.clock.advance(150);
      await h.settle();
      h.refresh.notify([{ area: 'config', path: '/repo/.git/config' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['config']]);
    });

    it('an area is refreshed when only some of its files are known (head, implied by the known main ref, is not)', async () => {
      const h = await makeHarness();
      h.fs.seed({ '/repo/.git/refs/heads/new': `${'d'.repeat(40)}\n` });
      h.refresh.notify([
        { area: 'refs', ref: mainRef, path: '/repo/.git/refs/heads/main' },
        { area: 'refs', ref: unsafeRefName('refs/heads/new'), path: '/repo/.git/refs/heads/new' },
      ]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs']]);
    });

    it('a change in a file never fingerprinted refreshes even when the base files are known', async () => {
      const h = await makeHarness();
      h.fs.seed({ '/repo/.git/MERGE_HEAD': `${'e'.repeat(40)}\n` });
      h.refresh.notify([{ area: 'opState', path: '/repo/.git/MERGE_HEAD' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['opState']]);
    });

    it('a deleted file is a state too (missing → missing is an echo)', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'opState', path: '/repo/.git/MERGE_HEAD' }]);
      await h.clock.advance(150);
      await h.settle();
      h.refresh.notify([{ area: 'opState', path: '/repo/.git/MERGE_HEAD' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
    });

    it('an I/O error while fingerprinting counts as a real change', async () => {
      const h = await makeHarness();
      h.fs.failNext('stat', 'Io');
      h.refresh.notify([{ area: 'refs', ref: mainRef, path: '/repo/.git/refs/heads/main' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
    });

    it('large files are fingerprinted by stat, directories by mtime', async () => {
      const h = await makeHarness();
      h.fs.seed({ '/repo/.git/packed-refs': 'x'.repeat(10_000) });
      h.fs.seedDir('/repo/.git/rebase-merge');
      h.refresh.notify([
        { area: 'refs', path: '/repo/.git/packed-refs' },
        { area: 'opState', path: '/repo/.git/rebase-merge' },
      ]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      h.refresh.notify([
        { area: 'refs', path: '/repo/.git/packed-refs' },
        { area: 'opState', path: '/repo/.git/rebase-merge' },
      ]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
    });

    it('a change wider than maxEchoPathsPerArea is refreshed without an echo check', async () => {
      const h = await makeHarness();
      const batch = (n: number) =>
        Array.from({ length: n }, (_, i) => ({
          area: 'refs' as const,
          path: `/repo/.git/refs/tags/t${String(i)}`,
        }));
      // Within the cap, the repeated batch of (missing) files is an echo.
      h.refresh.notify(batch(maxEchoPathsPerArea));
      await h.clock.advance(150);
      await h.settle();
      h.refresh.notify(batch(maxEchoPathsPerArea));
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      expect(h.refresh.stats.dedupedEchoes).toBe(1);
      // Beyond it, the batch is refreshed again without fingerprinting its files.
      const stat = vi.spyOn(h.fs, 'stat');
      h.refresh.notify(batch(maxEchoPathsPerArea + 1));
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(2);
      expect(h.refresh.stats.dedupedEchoes).toBe(1);
      expect(stat.mock.calls.length).toBeLessThan(maxEchoPathsPerArea);
    });

    it('working-tree changes are never treated as echoes', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'worktree', path: '/repo/a.txt' }]);
      await h.clock.advance(150);
      await h.settle();
      h.refresh.notify([{ area: 'worktree', path: '/repo/a.txt' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(2);
    });

    it('recordFingerprint skips files of areas with an unsettled change', async () => {
      const h = await makeHarness();
      // An external index change arrives, then (before the debounce) someone records.
      h.fs.seed({ '/repo/.git/index': 'DIRC-external' });
      h.refresh.notify([{ area: 'index', path: '/repo/.git/index' }]);
      await h.refresh.recordFingerprint();
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['index']]);
    });
  });

  describe('HEAD tracking', () => {
    it('a move of the branch HEAD points at also changes head', async () => {
      const h = await makeHarness();
      h.fs.seed({ '/repo/.git/refs/heads/main': `${'1'.repeat(40)}\n` });
      h.refresh.notify([{ area: 'refs', ref: mainRef, path: '/repo/.git/refs/heads/main' }]);
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/heads/other') }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'head']]);
    });

    it('another branch only changes refs', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/heads/x') }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs']]);
    });

    it('a stash change also changes refs', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'stash', ref: unsafeRefName('refs/stash') }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'stash']]);
    });

    it('packed-refs may hold the current branch; not when HEAD is detached', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'refs' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'head']]);
      h.fs.seed({ '/repo/.git/HEAD': `${'a'.repeat(40)}\n` });
      h.refresh.notify([{ area: 'head' }]);
      await h.clock.advance(150);
      await h.settle();
      h.refresh.notify([{ area: 'refs' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'head'], ['head'], ['refs']]);
    });

    it('follows HEAD to a new branch after a checkout', async () => {
      const h = await makeHarness();
      h.fs.seed({ '/repo/.git/HEAD': 'ref: refs/heads/dev\n' });
      h.refresh.notify([{ area: 'head', path: '/repo/.git/HEAD' }]);
      await h.clock.advance(150);
      await h.settle();
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/heads/dev') }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['head'], ['refs', 'head']]);
    });

    it('tracks a current branch with a non-ASCII name', async () => {
      const h = await makeHarness({ start: false });
      h.fs.seed({ '/repo/.git/HEAD': 'ref: refs/heads/ünï\n' });
      await h.refresh.start();
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/heads/ünï') }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'head']]);
    });

    it('with an unreadable HEAD every branch counts as possibly current', async () => {
      const h = await makeHarness({ start: false });
      await h.fs.remove('/repo/.git/HEAD', { recursive: false });
      await h.refresh.start();
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/heads/any') }]);
      h.refresh.notify([{ area: 'refs', ref: unsafeRefName('refs/tags/v1') }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['refs', 'head']]);
    });
  });

  describe('visibility', () => {
    it('pauses working-tree refresh while hidden and resumes when visible', async () => {
      const h = await makeHarness();
      h.session.setVisibility('hidden');
      h.refresh.notify([{ area: 'worktree' }, { area: 'config' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['config']]);
      expect(h.refresh.stats.paused).toEqual(['worktree']);
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(5000);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      h.session.setVisibility('visible');
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['config'], ['worktree']]);
      expect(h.refresh.stats.paused).toEqual([]);
    });

    it('background sessions are paused too and do not reload status', async () => {
      const h = await makeHarness({ visibility: 'background' });
      h.refresh.notify([{ area: 'worktree' }, { area: 'index' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['index']]);
      expect(h.statusCalls()).toBe(0);
    });

    it('becoming visible with nothing paused does nothing', async () => {
      const h = await makeHarness({ visibility: 'hidden' });
      h.session.setVisibility('visible');
      await h.clock.advance(1000);
      expect(h.changed()).toEqual([]);
    });
  });

  describe('status reload', () => {
    it('reloads status into the cache after a working-tree change', async () => {
      const h = await makeHarness();
      h.model.mutate((d) => {
        d.status = { ...d.status, entries: [untracked('new.txt')] };
      });
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.statusCalls()).toBe(1);
      expect(h.caches.status.get()?.value.entries.map((e) => e.path)).toEqual(['new.txt']);
      expect(h.caches.status.get()?.generations).toEqual(h.generations.current());
    });

    it('does not reload for areas status does not depend on', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'objects' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
      expect(h.statusCalls()).toBe(0);
    });

    it('can be disabled', async () => {
      const h = await makeHarness({ refresh: { prefetchStatus: false } });
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.statusCalls()).toBe(0);
    });

    it('a failing reload emits refresh.failed', async () => {
      const h = await makeHarness();
      h.model.failNext('status.status', 'GitFailed');
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      const failed = h.events.filter((e) => e.type === 'refresh.failed');
      expect(failed).toHaveLength(1);
      expect(failed[0]?.event).toMatchObject({ error: { code: 'GitFailed' } });
      expect(h.refresh.stats.failures).toBe(1);
    });

    it('a superseded reload is cancelled without refresh.failed', async () => {
      const h = await makeHarness({ statusDelayMs: 1000 });
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      await h.refresh.forceRefresh(['index'], 'manual');
      await h.clock.advance(2000);
      await h.settle();
      expect(h.events.filter((e) => e.type === 'refresh.failed')).toEqual([]);
      expect(h.caches.status.get()?.generations).toEqual(h.generations.current());
    });

    it('bare repositories never reload status', async () => {
      const h = await makeHarness({ info: makeInfo({ bare: true, commonDir: '/repo/.git' }) });
      await h.refresh.forceRefresh(['index'], 'manual');
      await h.settle();
      expect(h.statusCalls()).toBe(0);
    });

    it('degrades untracked files to "no" above the threshold', async () => {
      const h = await makeHarness({ refresh: { untrackedThreshold: 3 } });
      h.model.mutate((d) => {
        d.status = {
          ...d.status,
          entries: ['a', 'b', 'c', 'd', 'e'].map((n) => untracked(`${n}.txt`)),
        };
      });
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.events.filter((e) => e.type === 'repo.degraded')).toEqual([
        { type: 'repo.degraded', event: { reason: 'untrackedFilesOverThreshold' } },
      ]);
      expect(h.refresh.untrackedMode).toBe('no');
      expect(h.refresh.stats.untrackedMode).toBe('no');
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.caches.status.get()?.value.untrackedMode).toBe('no');
      expect(h.caches.status.get()?.value.entries).toEqual([]);
      expect(h.events.filter((e) => e.type === 'repo.degraded')).toHaveLength(1);
    });

    it('stays at the threshold without degrading', async () => {
      const h = await makeHarness({ refresh: { untrackedThreshold: 2, untrackedMode: 'normal' } });
      h.model.mutate((d) => {
        d.status = { ...d.status, entries: [untracked('a'), untracked('b')] };
      });
      await h.refresh.forceRefresh(['worktree'], 'manual');
      await h.settle();
      expect(h.refresh.untrackedMode).toBe('normal');
    });
  });

  describe('forceRefresh', () => {
    it('refreshes now and takes pending areas along', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'config' }]);
      await h.refresh.forceRefresh(['refs'], 'manual');
      expect(h.changed().map((e) => [e.areas, e.cause])).toEqual([[['refs', 'config'], 'manual']]);
      await h.clock.advance(1000);
      expect(h.changed()).toHaveLength(1);
    });

    it('is a no-op when stopped', async () => {
      const h = await makeHarness();
      h.refresh.stop();
      await h.refresh.forceRefresh(['refs'], 'manual');
      expect(h.changed()).toEqual([]);
    });

    it('refreshes run one at a time', async () => {
      const h = await makeHarness();
      await Promise.all([
        h.refresh.forceRefresh(['refs'], 'manual'),
        h.refresh.forceRefresh(['index'], 'manual'),
        h.refresh.forceRefresh(['config'], 'manual'),
      ]);
      expect(h.changed().map((e) => e.generations)).toEqual([
        expect.objectContaining({ refs: 1, index: 0, config: 0 }),
        expect.objectContaining({ refs: 1, index: 1, config: 0 }),
        expect.objectContaining({ refs: 1, index: 1, config: 1 }),
      ]);
    });
  });

  describe('lifecycle', () => {
    it('stop drops pending changes and timers; start works again', async () => {
      const h = await makeHarness();
      h.refresh.notify([{ area: 'worktree' }]);
      h.refresh.stop();
      h.refresh.stop();
      await h.clock.advance(5000);
      expect(h.changed()).toEqual([]);
      expect(h.clock.pendingTimers).toBe(0);
      expect((await h.refresh.start()).ok).toBe(true);
      expect((await h.refresh.start()).ok).toBe(true);
      h.refresh.notify([{ area: 'worktree' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toHaveLength(1);
    });

    it('stop during a write forgets the write', async () => {
      const h = await makeHarness();
      const w = openWrite(h, ['refs']);
      await w.started;
      h.refresh.notify([{ area: 'index' }]);
      h.refresh.stop();
      await w.end();
      expect(h.changed()).toEqual([]);
      expect(h.refresh.stats.writing).toBe(false);
    });

    it('a throwing listener is logged and the scheduler keeps going', async () => {
      const h = await makeHarness();
      h.session.events.on('repo.changed', () => {
        throw new Error('listener defect');
      });
      await h.refresh.forceRefresh(['refs'], 'manual');
      await h.refresh.forceRefresh(['index'], 'manual');
      expect(h.changed()).toHaveLength(2);
      expect(h.logger.messages('error')).toContain('repo event listener threw');
    });
  });

  describe('idle update-index --refresh', () => {
    function refUpdate() {
      const port = scriptedPort<RefUpdatePort>('refUpdate');
      return port;
    }

    it('runs once under the write lock after the idle period, with no refresh', async () => {
      const port = refUpdate();
      port.expectCall('updateIndexRefresh').returns(ok(undefined));
      const h = await makeHarness({ refUpdate: port, refresh: { idleRefreshIndexMs: 1000 } });
      const writes: string[] = [];
      h.lock.events.on('writeStart', (e) => writes.push(`start:${e.touches.join()}`));
      h.lock.events.on('writeEnd', () => writes.push('end'));
      await h.clock.advance(999);
      expect(port.callsTo('updateIndexRefresh')).toHaveLength(0);
      await h.clock.advance(1);
      await h.settle();
      expect(port.callsTo('updateIndexRefresh')).toHaveLength(1);
      expect(writes).toEqual(['start:', 'end']);
      await h.clock.advance(10_000);
      await h.settle();
      expect(port.callsTo('updateIndexRefresh')).toHaveLength(1);
      expect(h.changed()).toEqual([]);
      port.verifyNoUnexpectedCalls();
    });

    it('an index that changed before the restat was measured is refreshed conservatively', async () => {
      const port = refUpdate();
      port.expectCall('updateIndexRefresh').returns(ok(undefined));
      const h = await makeHarness({ refUpdate: port, refresh: { idleRefreshIndexMs: 500 } });
      await h.clock.advance(499);
      port.expectCall('updateIndexRefresh').returns(ok(undefined));
      const seedDuring = h.lock.events.on('writeStart', () => {
        h.fs.seed({ '/repo/.git/index': 'DIRC-restat' });
      });
      await h.clock.advance(1);
      await h.settle();
      seedDuring.release();
      h.refresh.notify([{ area: 'index', path: '/repo/.git/index' }]);
      await h.clock.advance(150);
      await h.settle();
      // The restat happened inside the write before the before-fingerprint was taken, so the
      // index state is new: refreshed (conservative), never swallowed.
      expect(h.changed().map((e) => e.areas)).toEqual([['index']]);
    });

    it('an external index change racing with the idle restat is not swallowed', async () => {
      const port = refUpdate();
      port.expectCall('updateIndexRefresh').returns(ok(undefined));
      const h = await makeHarness({ refUpdate: port, refresh: { idleRefreshIndexMs: 500 } });
      // Someone runs `git add` just before the idle restat; its notification arrives late.
      h.fs.seed({ '/repo/.git/index': 'DIRC-external-add' });
      await h.clock.advance(500);
      await h.settle();
      h.refresh.notify([{ area: 'index', path: '/repo/.git/index' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed().map((e) => e.areas)).toEqual([['index']]);
    });

    it('a restat of a known index is remembered, so its echo refreshes nothing', async () => {
      const port = scriptedPort<RefUpdatePort>('refUpdate');
      const h = await makeHarness({ refresh: { idleRefreshIndexMs: 500 }, start: false });
      // A port that rewrites the index like `update-index --refresh` would.
      const restat: RefUpdatePort = {
        ...port,
        updateIndexRefresh: async () => {
          h.fs.seed({ '/repo/.git/index': 'DIRC-restat' });
          return ok(undefined);
        },
      };
      Object.assign(h.engine, { refUpdate: restat });
      await h.refresh.start();
      await h.clock.advance(500);
      await h.settle();
      h.refresh.notify([{ area: 'index', path: '/repo/.git/index' }]);
      await h.clock.advance(150);
      await h.settle();
      expect(h.changed()).toEqual([]);
    });

    it('re-arms after each refresh and skips hidden sessions', async () => {
      const port = refUpdate();
      port.expectCall('updateIndexRefresh').returns(ok(undefined)).persist();
      const h = await makeHarness({ refUpdate: port, refresh: { idleRefreshIndexMs: 1000 } });
      h.refresh.notify([{ area: 'config' }]);
      await h.clock.advance(900);
      await h.settle();
      // The refresh at 150 ms re-armed the timer: nothing ran at 1000 ms.
      expect(port.callsTo('updateIndexRefresh')).toHaveLength(0);
      await h.clock.advance(300);
      await h.settle();
      expect(port.callsTo('updateIndexRefresh')).toHaveLength(1);
      h.session.setVisibility('hidden');
      await h.refresh.forceRefresh(['config'], 'manual');
      await h.clock.advance(5000);
      await h.settle();
      expect(port.callsTo('updateIndexRefresh')).toHaveLength(1);
    });

    it('a failure is only logged', async () => {
      const port = refUpdate();
      port.expectCall('updateIndexRefresh').returns({
        ok: false,
        error: AppError.create({ code: 'IndexLocked', message: { key: 'k', fallback: 'f' } }),
      });
      const h = await makeHarness({ refUpdate: port, refresh: { idleRefreshIndexMs: 100 } });
      await h.clock.advance(100);
      await h.settle();
      expect(h.logger.messages('debug')).toContain('idle update-index --refresh failed');
      expect(h.lock.state.writer).toBe(false);
    });

    it('is not armed without a RefUpdatePort or when disabled', async () => {
      const h = await makeHarness({ refresh: { idleRefreshIndexMs: 100 } });
      await h.clock.advance(1000);
      expect(h.clock.pendingTimers).toBe(0);
    });
  });
});

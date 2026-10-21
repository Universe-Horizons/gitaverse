import { describe, expect, it, vi } from 'vitest';

import { FakeFileWatcher, RecordingLogger } from '@git-averse/testing';

import { makeHarness, makeInfo } from './__fixtures__/harness.js';
import type { RefreshChange } from './refresh-scheduler.js';
import { WatcherHub } from './watcher-hub.js';

async function twoWorktrees() {
  const main = await makeHarness();
  const wt = await makeHarness({
    info: makeInfo({
      id: 'scenario-repo~a',
      root: '/wt/a',
      gitDir: '/repo/.git/worktrees/a',
      commonDir: '/repo/.git',
    }),
  });
  const mainNotify = vi.spyOn(main.refresh, 'notify');
  const wtNotify = vi.spyOn(wt.refresh, 'notify');
  return { main, wt, mainNotify, wtNotify };
}

function changesOf(spy: { mock: { calls: readonly (readonly unknown[])[] } }): RefreshChange[][] {
  // notify is called with one argument, the change list.
  return spy.mock.calls.map((c) => c[0] as RefreshChange[]);
}

describe('WatcherHub', () => {
  it('shares one git-dir watch per common dir and fans batches out per session', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const { main, wt, mainNotify, wtNotify } = await twoWorktrees();
    const r1 = await hub.attach(main.session);
    const r2 = await hub.attach(wt.session);
    expect(r1.ok && r2.ok).toBe(true);
    const gitDirWatches = watcher.watches.filter((w) => w.kind === 'gitDir');
    expect(gitDirWatches).toEqual([
      { kind: 'gitDir', roots: ['/repo/.git'], ignore: [], active: true },
    ]);
    expect(hub.stats).toEqual({ gitDirWatches: 1, worktreeWatches: 2, sessions: 2 });

    watcher.emitGitDir([
      '/repo/.git/worktrees/a/HEAD',
      '/repo/.git/refs/heads/a',
      '/repo/.git/objects/x',
    ]);
    expect(changesOf(mainNotify)).toEqual([
      [
        { area: 'refs', path: '/repo/.git/worktrees/a/HEAD' },
        { area: 'refs', ref: 'refs/heads/a', path: '/repo/.git/refs/heads/a' },
      ],
    ]);
    expect(changesOf(wtNotify)).toEqual([
      [
        { area: 'head', path: '/repo/.git/worktrees/a/HEAD' },
        { area: 'refs', ref: 'refs/heads/a', path: '/repo/.git/refs/heads/a' },
      ],
    ]);
  });

  it('keeps the shared watch until the last session detaches', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const { main, wt, wtNotify } = await twoWorktrees();
    const r1 = await hub.attach(main.session);
    const r2 = await hub.attach(wt.session);
    if (!r1.ok || !r2.ok) throw new Error('attach failed');
    r1.value.release();
    r1.value.release();
    expect(watcher.watches.find((w) => w.kind === 'gitDir')?.active).toBe(true);
    watcher.emitGitDir(['/repo/.git/index']);
    expect(changesOf(wtNotify)).toEqual([]);
    watcher.emitGitDir(['/repo/.git/worktrees/a/index']);
    expect(changesOf(wtNotify)).toEqual([
      [{ area: 'index', path: '/repo/.git/worktrees/a/index' }],
    ]);
    r2.value.release();
    expect(watcher.active).toBe(0);
    expect(hub.stats).toEqual({ gitDirWatches: 0, worktreeWatches: 0, sessions: 0 });
    // A new attach starts a new watch.
    const r3 = await hub.attach(main.session);
    expect(r3.ok).toBe(true);
    expect(watcher.watches.filter((w) => w.kind === 'gitDir' && w.active)).toHaveLength(1);
  });

  it('different repositories get different watches', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const a = await makeHarness();
    const b = await makeHarness({ info: makeInfo({ id: 'other', root: '/other' }) });
    await hub.attach(a.session);
    await hub.attach(b.session);
    expect(hub.stats.gitDirWatches).toBe(2);
  });

  it('concurrent attaches share the watch that is still starting', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const { main, wt } = await twoWorktrees();
    const [r1, r2] = await Promise.all([hub.attach(main.session), hub.attach(wt.session)]);
    expect(r1.ok && r2.ok).toBe(true);
    expect(watcher.watches.filter((w) => w.kind === 'gitDir')).toHaveLength(1);
  });

  it('routes worktree batches to their own session only', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const { main, wt, mainNotify, wtNotify } = await twoWorktrees();
    await hub.attach(main.session);
    await hub.attach(wt.session);
    watcher.emitWorktree(['/wt/a/src/x.ts', '/wt/a/.git']);
    expect(changesOf(mainNotify)).toEqual([]);
    expect(changesOf(wtNotify)).toEqual([[{ area: 'worktree', path: '/wt/a/src/x.ts' }]]);
    expect(watcher.watches.filter((w) => w.kind === 'worktree').map((w) => w.roots)).toEqual([
      ['/repo'],
      ['/wt/a'],
    ]);
  });

  it('overflow batches mark every area of their kind as changed (without paths)', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    const notify = vi.spyOn(h.refresh, 'notify');
    await hub.attach(h.session);
    watcher.emitGitDir([], true);
    watcher.emitWorktree([], true);
    const calls = changesOf(notify);
    expect(calls[0]?.map((c) => c.area)).toEqual([
      'refs',
      'head',
      'index',
      'stash',
      'config',
      'opState',
    ]);
    expect(calls[0]?.every((c) => c.path === undefined)).toBe(true);
    expect(calls[1]).toEqual([{ area: 'worktree' }]);
  });

  it('batches of ignored paths deliver nothing', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    const notify = vi.spyOn(h.refresh, 'notify');
    await hub.attach(h.session);
    watcher.emitGitDir(['/repo/.git/objects/ab/cd', '/repo/.git/logs/HEAD']);
    expect(notify).not.toHaveBeenCalled();
  });

  it('stops the worktree watch for background sessions and restarts it', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    await hub.attach(h.session);
    expect(hub.stats.worktreeWatches).toBe(1);
    h.session.setVisibility('background');
    expect(hub.stats.worktreeWatches).toBe(0);
    expect(watcher.watches.filter((w) => w.kind === 'worktree' && w.active)).toHaveLength(0);
    h.session.setVisibility('hidden');
    await h.settle();
    expect(hub.stats.worktreeWatches).toBe(1);
    h.session.setVisibility('visible');
    await h.settle();
    expect(hub.stats.worktreeWatches).toBe(1);
  });

  it('a background session attaches with git-dir watching only', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness({ visibility: 'background' });
    await hub.attach(h.session);
    expect(hub.stats).toEqual({ gitDirWatches: 1, worktreeWatches: 0, sessions: 1 });
  });

  it('a bare repository gets no worktree watch', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness({ info: makeInfo({ bare: true }) });
    await hub.attach(h.session);
    expect(hub.stats.worktreeWatches).toBe(0);
  });

  it('returns the git-dir watch error and leaves nothing behind', async () => {
    const watcher = new FakeFileWatcher();
    const logger = new RecordingLogger();
    const hub = new WatcherHub(watcher, logger);
    const h = await makeHarness();
    watcher.failNext('Io', 'gitDir');
    const r = await hub.attach(h.session);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Io');
    expect(hub.stats).toEqual({ gitDirWatches: 0, worktreeWatches: 0, sessions: 0 });
    expect(logger.messages('warn')).toContain('git dir watch failed');
    // The next attach retries.
    expect((await hub.attach(h.session)).ok).toBe(true);
  });

  it('a failing worktree watch degrades the session but keeps the git-dir watch', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    watcher.failNext('Io', 'worktree');
    const r = await hub.attach(h.session);
    expect(r.ok).toBe(true);
    expect(hub.stats).toEqual({ gitDirWatches: 1, worktreeWatches: 0, sessions: 1 });
    expect(h.events.filter((e) => e.type === 'repo.degraded')).toEqual([
      { type: 'repo.degraded', event: { reason: 'worktreeWatchUnavailable' } },
    ]);
  });

  it('an aborted signal fails the attach before any watch starts', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    const controller = new AbortController();
    controller.abort();
    const r = await hub.attach(h.session, { signal: controller.signal });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Cancelled');
    expect(watcher.watches).toEqual([]);
  });

  it('aborting while the shared watch starts detaches only that caller', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const { main, wt } = await twoWorktrees();
    const controller = new AbortController();
    const p1 = hub.attach(main.session, { signal: controller.signal });
    const p2 = hub.attach(wt.session);
    controller.abort();
    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1.ok).toBe(false);
    expect(r2.ok).toBe(true);
    expect(hub.stats.sessions).toBe(1);
    expect(hub.stats.gitDirWatches).toBe(1);
  });

  it('releasing every session while the watch is still starting stops it once started', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    const controller = new AbortController();
    const p = hub.attach(h.session, { signal: controller.signal });
    controller.abort();
    expect((await p).ok).toBe(false);
    await h.settle();
    expect(watcher.active).toBe(0);
    expect(hub.stats.gitDirWatches).toBe(0);
  });

  it('a session that throws in notify does not stop delivery to others', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const { main, wt, wtNotify } = await twoWorktrees();
    vi.spyOn(main.refresh, 'notify').mockImplementation(() => {
      throw new Error('defect');
    });
    await hub.attach(main.session);
    await hub.attach(wt.session);
    watcher.emitGitDir(['/repo/.git/packed-refs']);
    expect(wtNotify).toHaveBeenCalledTimes(1);
    expect(main.logger.messages('error')).toContain('refresh notify threw');
  });

  it('a released session receives nothing more', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness();
    const notify = vi.spyOn(h.refresh, 'notify');
    const r = await hub.attach(h.session);
    if (!r.ok) throw new Error('attach failed');
    r.value.release();
    watcher.emitGitDir(['/repo/.git/index']);
    watcher.emitWorktree(['/repo/a']);
    h.session.setVisibility('background');
    h.session.setVisibility('visible');
    await h.settle();
    expect(notify).not.toHaveBeenCalled();
    expect(hub.stats.worktreeWatches).toBe(0);
  });

  it('a worktree watch that finishes starting after a stop is released', async () => {
    const watcher = new FakeFileWatcher();
    const hub = new WatcherHub(watcher, new RecordingLogger());
    const h = await makeHarness({ visibility: 'background' });
    await hub.attach(h.session);
    // Start (async) then immediately stop again.
    h.session.setVisibility('visible');
    h.session.setVisibility('background');
    await h.settle();
    expect(hub.stats.worktreeWatches).toBe(0);
    expect(watcher.watches.filter((w) => w.kind === 'worktree' && w.active)).toHaveLength(0);
  });
});

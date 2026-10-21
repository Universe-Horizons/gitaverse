import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import type { WatchBatch } from '@git-averse/ports';

import { ManualTimers, makeTempDir, recordingLogger } from '../__fixtures__/helpers.js';

import { BatchCoalescer } from './batch-coalescer.js';
import { DirWatchSet, eventPath, isWatchLimitError, type FsWatchFn } from './fs-watch.js';
import { NodeFileWatcher, type ParcelLike } from './node-file-watcher.js';

function errno(code: string, message = `${code}: simulated`): Error & { code: string } {
  return Object.assign(new Error(message), { code });
}

/** A scriptable fs.watch: records watched directories, fires events, can throw. */
class FakeFsWatch {
  readonly watched = new Map<
    string,
    {
      readonly listener: (t: string, f: string | null) => void;
      readonly recursive: boolean;
      error?: (e: unknown) => void;
      closed: boolean;
    }
  >();
  throwFor: ((dir: string) => Error | undefined) | undefined;

  readonly fn: FsWatchFn = (path, options, listener) => {
    const toThrow = this.throwFor?.(path);
    if (toThrow instanceof Error) throw toThrow;
    const entry: {
      readonly listener: (t: string, f: string | null) => void;
      readonly recursive: boolean;
      error?: (e: unknown) => void;
      closed: boolean;
    } = { listener, recursive: options.recursive, closed: false };
    this.watched.set(path, entry);
    return {
      close: () => {
        entry.closed = true;
      },
      on: (_event, l) => {
        entry.error = l;
        return undefined;
      },
    };
  };

  open(): string[] {
    return [...this.watched].filter(([, e]) => !e.closed).map(([d]) => d);
  }

  fire(dir: string, type: string, name: string | null): void {
    const e = this.watched.get(dir);
    if (e === undefined || e.closed) throw new Error(`not watching ${dir}`);
    e.listener(type, name);
  }
}

class FakeParcel implements ParcelLike {
  readonly subscriptions: {
    readonly dir: string;
    readonly ignore: readonly string[];
    readonly fn: (error: Error | null, events: readonly { readonly path: string }[]) => unknown;
    unsubscribed: boolean;
  }[] = [];
  failWith: Error | undefined;

  subscribe(
    dir: string,
    fn: (error: Error | null, events: readonly { readonly path: string }[]) => unknown,
    opts?: { ignore?: string[] },
  ): Promise<{ unsubscribe(): Promise<void> }> {
    if (this.failWith !== undefined) return Promise.reject(this.failWith);
    const sub = { dir, ignore: opts?.ignore ?? [], fn, unsubscribed: false };
    this.subscriptions.push(sub);
    return Promise.resolve({
      unsubscribe: () => {
        sub.unsubscribed = true;
        return Promise.reject(new Error('unsubscribe failure is only logged'));
      },
    });
  }
}

describe('BatchCoalescer', () => {
  it('delivers one de-duplicated batch per window', () => {
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const c = new BatchCoalescer(
      (b) => batches.push(b),
      timers,
      { windowMs: 50, maxPaths: 10 },
      recordingLogger().logger,
    );
    c.add('/a');
    c.add('/b');
    c.add('/a');
    timers.advance(49);
    expect(batches).toEqual([]);
    timers.advance(1);
    expect(batches).toEqual([{ paths: ['/a', '/b'], overflow: false }]);
    c.add('/c');
    timers.advance(50);
    expect(batches[1]).toEqual({ paths: ['/c'], overflow: false });
    timers.advance(500);
    expect(batches).toHaveLength(2);
  });

  it('flags overflow beyond maxPaths and drops paths', () => {
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const c = new BatchCoalescer(
      (b) => batches.push(b),
      timers,
      { windowMs: 10, maxPaths: 3 },
      recordingLogger().logger,
    );
    for (let i = 0; i < 10; i++) c.add(`/p${String(i)}`);
    timers.advance(10);
    expect(batches).toEqual([{ paths: [], overflow: true }]);
    c.add('/after');
    timers.advance(10);
    expect(batches[1]).toEqual({ paths: ['/after'], overflow: false });
  });

  it('markOverflow alone produces an overflow batch; flush delivers immediately', () => {
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const c = new BatchCoalescer(
      (b) => batches.push(b),
      timers,
      { windowMs: 10, maxPaths: 3 },
      recordingLogger().logger,
    );
    c.markOverflow();
    c.flush();
    expect(batches).toEqual([{ paths: [], overflow: true }]);
    c.flush();
    expect(batches).toHaveLength(1);
    expect(timers.pending).toBe(0);
  });

  it('logs a throwing callback and keeps working; dispose stops delivery', () => {
    const timers = new ManualTimers();
    const { logger, records } = recordingLogger();
    let calls = 0;
    const c = new BatchCoalescer(
      () => {
        calls++;
        throw new Error('consumer bug');
      },
      timers,
      { windowMs: 10, maxPaths: 3 },
      logger,
    );
    c.add('/a');
    timers.advance(10);
    expect(calls).toBe(1);
    expect(records().some((r) => r.level === 'error')).toBe(true);
    c.add('/b');
    c.dispose();
    c.dispose();
    timers.advance(10);
    c.add('/c');
    c.markOverflow();
    timers.advance(10);
    expect(calls).toBe(1);
  });
});

describe('fs-watch helpers', () => {
  it('recognises watch-limit errors by code and message', () => {
    expect(isWatchLimitError(errno('ENOSPC'))).toBe(true);
    expect(isWatchLimitError(errno('EMFILE'))).toBe(true);
    expect(isWatchLimitError(new Error('inotify_add_watch failed: No space left on device'))).toBe(
      true,
    );
    expect(isWatchLimitError(new Error('Too many open files'))).toBe(true);
    expect(isWatchLimitError(errno('EACCES'))).toBe(false);
    expect(isWatchLimitError('ENOSPC')).toBe(false);
  });

  it('eventPath joins the entry name, or returns the directory', () => {
    expect(eventPath('/d', 'f')).toBe(join('/d', 'f'));
    expect(eventPath('/d', null)).toBe('/d');
    expect(eventPath('/d', '')).toBe('/d');
  });

  it('DirWatchSet adds once, treats a vanished directory as false, rethrows others, drops lost watchers', () => {
    const fake = new FakeFsWatch();
    const lost: string[] = [];
    const set = new DirWatchSet(
      fake.fn,
      () => undefined,
      (d) => lost.push(d),
      recordingLogger().logger,
    );
    expect(set.add('/a')).toBe(true);
    expect(set.add('/a')).toBe(true);
    expect(set.size).toBe(1);
    fake.throwFor = (d) =>
      d === '/gone' ? errno('ENOENT') : d === '/full' ? errno('ENOSPC') : undefined;
    expect(set.add('/gone')).toBe(false);
    expect(() => set.add('/full')).toThrow(/ENOSPC/);
    fake.watched.get('/a')?.error?.(errno('EPERM'));
    expect(set.has('/a')).toBe(false);
    expect(lost).toEqual(['/a']);
    set.close();
    expect(set.add('/b')).toBe(true);
    expect(set.size).toBe(0);
  });

  it('DirWatchSet logs a failing close', () => {
    const { logger, records } = recordingLogger();
    const set = new DirWatchSet(
      () => ({
        close: () => {
          throw new Error('close failed');
        },
        on: () => undefined,
      }),
      () => undefined,
      () => undefined,
      logger,
    );
    set.add('/x');
    set.close();
    expect(records().some((r) => r.msg.includes('closing'))).toBe(true);
  });
});

describe('NodeFileWatcher with injected backends', () => {
  let tmp: { readonly path: string; dispose(): Promise<void> };
  beforeEach(async () => {
    tmp = await makeTempDir();
  });
  afterEach(async () => {
    await tmp.dispose();
  });

  async function gitLayout(): Promise<{ readonly gitDir: string }> {
    const gitDir = join(tmp.path, 'repo', '.git');
    for (const d of [
      'refs/heads/feature',
      'refs/tags',
      'refs/remotes/origin',
      'logs/refs',
      'objects/ab',
      'worktrees/wt1',
      'reftable',
    ]) {
      await mkdir(join(gitDir, d), { recursive: true });
    }
    return { gitDir };
  }

  it('watches the git dir shallowly: refs subtree, worktrees, reftable; not logs or objects', async () => {
    const { gitDir } = await gitLayout();
    const fake = new FakeFsWatch();
    const w = new NodeFileWatcher(recordingLogger().logger, {
      fsWatch: fake.fn,
      timers: new ManualTimers(),
    });
    const r = await w.watchGitDir(gitDir, gitDir, () => undefined);
    expect(r.ok).toBe(true);
    const rel = fake
      .open()
      .map((d) => d.slice(gitDir.length).replace(/\\/g, '/'))
      .sort();
    expect(rel).toEqual([
      '',
      '/refs',
      '/refs/heads',
      '/refs/heads/feature',
      '/refs/remotes',
      '/refs/remotes/origin',
      '/refs/tags',
      '/reftable',
      '/worktrees',
      '/worktrees/wt1',
    ]);
    expect([...fake.watched.values()].every((e) => !e.recursive)).toBe(true);
    if (r.ok) {
      r.value.release();
      r.value.release();
    }
    expect(fake.open()).toEqual([]);
  });

  it('coalesces events and picks up directories created later', async () => {
    const { gitDir } = await gitLayout();
    const fake = new FakeFsWatch();
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const w = new NodeFileWatcher(recordingLogger().logger, {
      fsWatch: fake.fn,
      timers,
      coalesceMs: 20,
    });
    const r = await w.watchGitDir(gitDir, gitDir, (b) => batches.push(b));
    expect(r.ok).toBe(true);
    fake.fire(gitDir, 'change', 'index');
    fake.fire(gitDir, 'change', 'index');
    fake.fire(join(gitDir, 'refs', 'heads'), 'change', 'main');
    timers.advance(20);
    expect(batches).toEqual([
      { paths: [join(gitDir, 'index'), join(gitDir, 'refs', 'heads', 'main')], overflow: false },
    ]);
    await mkdir(join(gitDir, 'refs', 'heads', 'topic'));
    fake.fire(join(gitDir, 'refs', 'heads'), 'rename', 'topic');
    const topic = join(gitDir, 'refs', 'heads', 'topic');
    for (let i = 0; i < 50 && !fake.open().includes(topic); i++)
      await new Promise((res) => setTimeout(res, 5));
    expect(fake.open()).toContain(topic);
    if (r.ok) r.value.release();
  });

  it('rescans the layout for directory events only, not for loose ref or lock file churn', async () => {
    const { gitDir } = await gitLayout();
    const fake = new FakeFsWatch();
    const w = new NodeFileWatcher(recordingLogger().logger, {
      fsWatch: fake.fn,
      timers: new ManualTimers(),
    });
    const r = await w.watchGitDir(gitDir, gitDir, () => undefined);
    expect(r.ok).toBe(true);
    const heads = join(gitDir, 'refs', 'heads');
    const silent = join(heads, 'silent');
    await mkdir(silent);
    // What every git write produces: lock files and loose refs appearing and vanishing.
    fake.fire(gitDir, 'rename', 'index.lock');
    fake.fire(heads, 'rename', 'main.lock');
    fake.fire(heads, 'rename', 'main');
    await new Promise((res) => setTimeout(res, 50));
    expect(fake.open()).not.toContain(silent);
    // A directory event (its own name) is what picks the new directory up.
    fake.fire(heads, 'rename', 'silent');
    for (let i = 0; i < 50 && !fake.open().includes(silent); i++)
      await new Promise((res) => setTimeout(res, 5));
    expect(fake.open()).toContain(silent);
    // A watcher that is lost triggers a rescan too, which re-watches the directory.
    fake.watched.get(silent)?.error?.(errno('EPERM'));
    expect(fake.open()).not.toContain(silent);
    for (let i = 0; i < 50 && !fake.open().includes(silent); i++)
      await new Promise((res) => setTimeout(res, 5));
    expect(fake.open()).toContain(silent);
    if (r.ok) r.value.release();
  });

  it('flags every batch as overflow when refs/ holds more directories than it may watch', async () => {
    const { gitDir } = await gitLayout();
    for (const d of ['a', 'b', 'c', 'd', 'e']) await mkdir(join(gitDir, 'refs', 'heads', d));
    const fake = new FakeFsWatch();
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const { logger, records } = recordingLogger();
    const w = new NodeFileWatcher(logger, { fsWatch: fake.fn, timers, maxWatchedDirs: 3 });
    const r = await w.watchGitDir(gitDir, gitDir, (b) => batches.push(b));
    expect(r.ok).toBe(true);
    timers.advance(50);
    expect(batches).toEqual([{ paths: [], overflow: true }]);
    fake.fire(gitDir, 'change', 'index');
    timers.advance(50);
    expect(batches[1]).toEqual({ paths: [], overflow: true });
    expect(
      records().filter((x) => x.level === 'warn' && x.msg.includes('loose ref directories')),
    ).toHaveLength(1);
    expect(w.backend).toBe('parcel');
    if (r.ok) r.value.release();
  });

  it('watches the common dir as well for a linked worktree', async () => {
    const { gitDir } = await gitLayout();
    const wtGitDir = join(gitDir, 'worktrees', 'wt1');
    const fake = new FakeFsWatch();
    const w = new NodeFileWatcher(recordingLogger().logger, {
      fsWatch: fake.fn,
      timers: new ManualTimers(),
    });
    const r = await w.watchGitDir(wtGitDir, gitDir, () => undefined);
    expect(r.ok).toBe(true);
    expect(fake.open()).toContain(wtGitDir);
    expect(fake.open()).toContain(gitDir);
    if (r.ok) r.value.release();
  });

  it('returns NotFound for missing directories and Cancelled for an aborted signal', async () => {
    const w = new NodeFileWatcher(recordingLogger().logger, { fsWatch: new FakeFsWatch().fn });
    const missing = await w.watchGitDir(
      join(tmp.path, 'nope'),
      join(tmp.path, 'nope'),
      () => undefined,
    );
    expect(!missing.ok && missing.error.code).toBe('NotFound');
    const wt = await w.watchWorktree(join(tmp.path, 'nope'), { ignore: [] }, () => undefined);
    expect(!wt.ok && wt.error.code).toBe('NotFound');
    const c1 = await w.watchGitDir(tmp.path, tmp.path, () => undefined, {
      signal: AbortSignal.abort(),
    });
    expect(!c1.ok && c1.error.code).toBe('Cancelled');
    const c2 = await w.watchWorktree(tmp.path, { ignore: [] }, () => undefined, {
      signal: AbortSignal.abort(),
    });
    expect(!c2.ok && c2.error.code).toBe('Cancelled');
  });

  it('degrades to none with a diagnostic when fs.watch hits the inotify limit on the git dir', async () => {
    const { gitDir } = await gitLayout();
    const fake = new FakeFsWatch();
    fake.throwFor = (d) => (d.endsWith('tags') ? errno('ENOSPC') : undefined);
    const { logger, records } = recordingLogger();
    const w = new NodeFileWatcher(logger, { fsWatch: fake.fn, preferBackend: 'fs' });
    expect(w.backend).toBe('fs');
    const r = await w.watchGitDir(gitDir, gitDir, () => undefined);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(!r.ok && r.error.details['reason']).toBe('watchLimit');
    expect(w.backend).toBe('none');
    expect(fake.open()).toEqual([]);
    expect(records().filter((x) => x.level === 'warn' && x.msg.includes('degraded'))).toHaveLength(
      1,
    );
  });

  it('maps other fs.watch failures on the git dir to Io without degrading', async () => {
    const { gitDir } = await gitLayout();
    const fake = new FakeFsWatch();
    fake.throwFor = () => errno('EACCES');
    const w = new NodeFileWatcher(recordingLogger().logger, { fsWatch: fake.fn });
    const r = await w.watchGitDir(gitDir, gitDir, () => undefined);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(w.backend).toBe('parcel');
  });

  it('reports none + diagnostic when parcel hits the inotify limit (simulated)', async () => {
    const parcel = new FakeParcel();
    parcel.failWith = new Error("inotify_add_watch on '/x' failed: No space left on device");
    const { logger, records } = recordingLogger();
    const w = new NodeFileWatcher(logger, { parcel });
    expect(w.backend).toBe('parcel');
    const r = await w.watchWorktree(tmp.path, { ignore: [] }, () => undefined);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(!r.ok && r.error.details['reason']).toBe('watchLimit');
    expect(w.backend).toBe('none');
    const warn = records().find((x) => x.level === 'warn');
    expect(warn?.msg).toMatch(/max_user_watches/);
  });

  it('maps other parcel failures to Io', async () => {
    const parcel = new FakeParcel();
    parcel.failWith = errno('EACCES');
    const w = new NodeFileWatcher(recordingLogger().logger, { parcel });
    const r = await w.watchWorktree(tmp.path, { ignore: [] }, () => undefined);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(w.backend).toBe('parcel');
  });

  it('passes .git plus the ignore list to parcel and forwards events', async () => {
    const parcel = new FakeParcel();
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const w = new NodeFileWatcher(recordingLogger().logger, { parcel, timers });
    const r = await w.watchWorktree(tmp.path, { ignore: ['node_modules', '**/*.log'] }, (b) =>
      batches.push(b),
    );
    expect(r.ok).toBe(true);
    const sub = parcel.subscriptions[0];
    expect(sub?.ignore).toEqual(['.git', 'node_modules', '**/*.log']);
    sub?.fn(null, [{ path: join(tmp.path, 'a') }, { path: join(tmp.path, 'b') }]);
    timers.advance(50);
    expect(batches).toEqual([
      { paths: [join(tmp.path, 'a'), join(tmp.path, 'b')], overflow: false },
    ]);
    sub?.fn(new Error('Event queue overflow'), []);
    timers.advance(50);
    expect(batches[1]).toEqual({ paths: [], overflow: true });
    if (r.ok) r.value.release();
    await new Promise((res) => setTimeout(res, 0));
    expect(sub?.unsubscribed).toBe(true);
    sub?.fn(null, [{ path: join(tmp.path, 'late') }]);
    timers.advance(50);
    expect(batches).toHaveLength(2);
  });

  it('releases the subscription when cancelled while subscribing', async () => {
    const parcel = new FakeParcel();
    const c = new AbortController();
    const slowParcel: ParcelLike = {
      subscribe: async (dir, fn, opts) => {
        c.abort();
        return parcel.subscribe(dir, fn, opts);
      },
    };
    const w = new NodeFileWatcher(recordingLogger().logger, { parcel: slowParcel });
    const r = await w.watchWorktree(tmp.path, { ignore: [] }, () => undefined, {
      signal: c.signal,
    });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    await new Promise((res) => setTimeout(res, 0));
    expect(parcel.subscriptions[0]?.unsubscribed).toBe(true);
  });

  it('falls back to fs when parcel cannot load, with a warning', async () => {
    const fake = new FakeFsWatch();
    const { logger, records } = recordingLogger();
    const w = new NodeFileWatcher(logger, { parcel: null, fsWatch: fake.fn, platform: 'darwin' });
    const r = await w.watchWorktree(tmp.path, { ignore: [] }, () => undefined);
    expect(r.ok).toBe(true);
    expect(w.backend).toBe('fs');
    expect(fake.watched.get(tmp.path)?.recursive).toBe(true);
    expect(records().some((x) => x.level === 'warn' && x.msg.includes('parcel'))).toBe(true);
    if (r.ok) r.value.release();
  });

  it('fs backend on macOS/Windows: one recursive watcher with ignore filtering', async () => {
    const fake = new FakeFsWatch();
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const w = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: 'fs',
      fsWatch: fake.fn,
      platform: 'win32',
      timers,
    });
    const r = await w.watchWorktree(tmp.path, { ignore: ['node_modules'] }, (b) => batches.push(b));
    expect(r.ok).toBe(true);
    fake.fire(tmp.path, 'change', join('src', 'a.ts'));
    fake.fire(tmp.path, 'change', join('node_modules', 'x', 'y.js'));
    fake.fire(tmp.path, 'change', join('.git', 'index'));
    timers.advance(50);
    expect(batches).toEqual([{ paths: [join(tmp.path, 'src', 'a.ts')], overflow: false }]);
    if (r.ok) r.value.release();
  });

  it('fs backend on Linux: one shallow watcher per non-ignored directory, new dirs added', async () => {
    for (const d of ['src/deep', 'node_modules/pkg', '.git/objects', 'build']) {
      await mkdir(join(tmp.path, d), { recursive: true });
    }
    const fake = new FakeFsWatch();
    const w = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: 'fs',
      fsWatch: fake.fn,
      platform: 'linux',
      timers: new ManualTimers(),
    });
    const r = await w.watchWorktree(
      tmp.path,
      { ignore: ['build', 'node_modules'] },
      () => undefined,
    );
    expect(r.ok).toBe(true);
    const rel = fake
      .open()
      .map((d) => d.slice(tmp.path.length).replace(/\\/g, '/'))
      .sort();
    expect(rel).toEqual(['', '/src', '/src/deep']);
    await mkdir(join(tmp.path, 'src', 'new', 'inner'), { recursive: true });
    fake.fire(join(tmp.path, 'src'), 'rename', 'new');
    const inner = join(tmp.path, 'src', 'new', 'inner');
    for (let i = 0; i < 50 && !fake.open().includes(inner); i++)
      await new Promise((res) => setTimeout(res, 5));
    expect(fake.open()).toContain(inner);
    if (r.ok) r.value.release();
    expect(fake.open()).toEqual([]);
  });

  it('fs backend on Linux reports overflow beyond maxWatchedDirs and degrades on ENOSPC', async () => {
    for (let i = 0; i < 5; i++) await mkdir(join(tmp.path, `d${String(i)}`));
    const fake = new FakeFsWatch();
    const timers = new ManualTimers();
    const batches: WatchBatch[] = [];
    const w = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: 'fs',
      fsWatch: fake.fn,
      platform: 'linux',
      timers,
      maxWatchedDirs: 3,
    });
    const r = await w.watchWorktree(tmp.path, { ignore: [] }, (b) => batches.push(b));
    expect(r.ok).toBe(true);
    expect(fake.open()).toHaveLength(3);
    timers.advance(50);
    expect(batches).toEqual([{ paths: [], overflow: true }]);
    if (r.ok) r.value.release();

    const limited = new FakeFsWatch();
    limited.throwFor = (d) => (d.endsWith('d3') ? errno('ENOSPC') : undefined);
    const w2 = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: 'fs',
      fsWatch: limited.fn,
      platform: 'linux',
    });
    const r2 = await w2.watchWorktree(tmp.path, { ignore: [] }, () => undefined);
    expect(!r2.ok && r2.error.details['reason']).toBe('watchLimit');
    expect(w2.backend).toBe('none');
    expect(limited.open()).toEqual([]);

    const denied = new FakeFsWatch();
    denied.throwFor = () => errno('EACCES');
    const w3 = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: 'fs',
      fsWatch: denied.fn,
      platform: 'linux',
    });
    const r3 = await w3.watchWorktree(tmp.path, { ignore: [] }, () => undefined);
    expect(!r3.ok && r3.error.code).toBe('Io');
    expect(w3.backend).toBe('fs');
  });
});

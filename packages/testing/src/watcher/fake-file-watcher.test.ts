import { describe, expect, it } from 'vitest';

import type { WatchBatch } from '@git-averse/ports';

import { errCode, unwrapOk } from '../__fixtures__/helpers.js';

import { FakeFileWatcher } from './fake-file-watcher.js';

describe('FakeFileWatcher', () => {
  it('reports the backend (default fs)', () => {
    expect(new FakeFileWatcher().backend).toBe('fs');
    expect(new FakeFileWatcher({ backend: 'none' }).backend).toBe('none');
  });

  it('delivers git-dir batches only to git-dir watches, synchronously', async () => {
    const w = new FakeFileWatcher();
    const git: WatchBatch[] = [];
    const wt: WatchBatch[] = [];
    unwrapOk(await w.watchGitDir('/r/.git', '/r/.git', (b) => git.push(b)));
    unwrapOk(await w.watchWorktree('/r', { ignore: ['node_modules/**'] }, (b) => wt.push(b)));
    w.emitGitDir(['/r/.git/HEAD', '/r/.git/index']);
    expect(git).toEqual([{ paths: ['/r/.git/HEAD', '/r/.git/index'], overflow: false }]);
    expect(wt).toEqual([]);
    w.emitWorktree([], true);
    expect(wt).toEqual([{ paths: [], overflow: true }]);
    expect(w.active).toBe(2);
  });

  it('records roots (with a distinct common dir) and ignore globs', async () => {
    const w = new FakeFileWatcher();
    unwrapOk(await w.watchGitDir('/r/.git/worktrees/wt', '/r/.git', () => undefined));
    unwrapOk(await w.watchGitDir('/s/.git', '/s/.git', () => undefined));
    unwrapOk(await w.watchWorktree('C:\\My Repo', { ignore: ['dist'] }, () => undefined));
    expect(w.watches).toEqual([
      { kind: 'gitDir', roots: ['/r/.git/worktrees/wt', '/r/.git'], ignore: [], active: true },
      { kind: 'gitDir', roots: ['/s/.git'], ignore: [], active: true },
      { kind: 'worktree', roots: ['C:\\My Repo'], ignore: ['dist'], active: true },
    ]);
  });

  it('release stops delivery, is idempotent and updates active', async () => {
    const w = new FakeFileWatcher();
    let n = 0;
    const r = unwrapOk(await w.watchGitDir('/g', '/g', () => n++));
    r.release();
    r.release();
    w.emitGitDir(['/g/HEAD']);
    expect(n).toBe(0);
    expect(w.active).toBe(0);
    expect(w.watches[0]?.active).toBe(false);
  });

  it('a callback may release its own watch or start another during delivery', async () => {
    const w = new FakeFileWatcher();
    const seen: string[] = [];
    const r = unwrapOk(
      await w.watchGitDir('/g', '/g', () => {
        seen.push('first');
        r.release();
        void w.watchGitDir('/g', '/g', () => seen.push('late'));
      }),
    );
    w.emitGitDir(['/g/x']);
    expect(seen).toEqual(['first']);
    await Promise.resolve();
    w.emitGitDir(['/g/y']);
    expect(seen).toEqual(['first', 'late']);
  });

  it('copies the path list given to emit', async () => {
    const w = new FakeFileWatcher();
    const got: WatchBatch[] = [];
    unwrapOk(await w.watchWorktree('/r', { ignore: [] }, (b) => got.push(b)));
    const paths = ['/r/a'];
    w.emitWorktree(paths);
    paths.push('/r/b');
    expect(got[0]?.paths).toEqual(['/r/a']);
  });

  it('failNext fails the next matching watch call', async () => {
    const w = new FakeFileWatcher();
    w.failNext('Io', 'worktree');
    w.failNext('NotFound');
    expect(errCode(await w.watchGitDir('/g', '/g', () => undefined))).toBe('NotFound');
    expect(errCode(await w.watchWorktree('/r', { ignore: [] }, () => undefined))).toBe('Io');
    expect((await w.watchWorktree('/r', { ignore: [] }, () => undefined)).ok).toBe(true);
    expect(w.active).toBe(1);
  });

  it('an aborted signal is Cancelled and starts nothing', async () => {
    const w = new FakeFileWatcher();
    const ac = new AbortController();
    ac.abort();
    expect(errCode(await w.watchGitDir('/g', '/g', () => undefined, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
    expect(w.watches).toEqual([]);
  });

  it('emitting with no watch is a no-op', () => {
    const w = new FakeFileWatcher();
    expect(() => {
      w.emitGitDir(['/x']);
      w.emitWorktree(['/x'], true);
    }).not.toThrow();
  });
});

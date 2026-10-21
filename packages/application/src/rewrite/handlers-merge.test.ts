/**
 * The merge handlers (`merge`, `merge.fastForward`, `merge.squash`) on the in-memory model:
 * parameters, preconditions, the recorded outcome, and the undo/redo state machine.
 */
import { describe, expect, it } from 'vitest';

import { ok, type AsyncResult } from '@git-averse/kernel';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import { createRewriteHandlers, rewriteHandlers } from './handlers/index.js';
import type { MergeOptions, MergeOutcome, RewritePorts } from './ports.js';
import type { RewriteHandler, RewriteCommandKind, RewriteOutcome } from './types.js';

function handler<K extends RewriteCommandKind>(
  type: K,
  ports?: RewritePorts,
): Required<RewriteHandler<K>> {
  const h = createRewriteHandlers(ports === undefined ? {} : { ports }).find(
    (x) => (x.type as string) === type,
  );
  if (h === undefined) throw new Error(type);
  // The handler registered for `type` is a `RewriteHandler<K>`.
  return h as unknown as Required<RewriteHandler<K>>;
}

/** main: a ← b (HEAD); feature: a ← f. */
function diverged(): FakeRepo {
  const r = new FakeRepo();
  r.commit('a');
  r.commit('b', ['a']);
  r.commit('f', ['a']);
  r.moveHead(r.oid('b'));
  r.refs.set('refs/heads/feature', r.oid('f'));
  return r;
}

const snap = {} as never;

/** A merge port that applies `effect` to the model and answers `out`. */
function mergePort(
  r: FakeRepo,
  effect: (o: MergeOptions) => MergeOutcome,
  seen: MergeOptions[] = [],
): RewritePorts {
  return fakePorts({
    merge: {
      merge: (_repo, o): AsyncResult<MergeOutcome> => {
        seen.push(o);
        return Promise.resolve(ok(effect(o)));
      },
    },
  });
}

describe('merge handler', () => {
  it('has the declared shape and parameter schema', () => {
    const h = handler('merge');
    expect(h.kind).toBe('rewrite');
    expect(h.undoable).toBe(true);
    expect(h.cancellable).toBe('queued-only');
    const p = h.schema.parse({ source: 'feature' });
    expect(p).toEqual({
      source: 'feature',
      ff: 'auto',
      allowUnrelatedHistories: false,
      noVerify: false,
    });
    expect(h.schema.safeParse({ source: '-x' }).success).toBe(false);
    expect(h.schema.safeParse({ source: 'f', message: '  ' }).success).toBe(false);
    expect(h.schema.safeParse({ source: 'f', ff: 'sometimes' }).success).toBe(false);
    expect(h.describe(p).fallback).toBe('Merge feature');
    expect(h.touches(p)).toEqual(['head', 'refs', 'worktree', 'opState']);
    expect(h.refsTouched(p)).toBe('head');
    expect(h.discardsWorktree(p)).toBe(false);
    expect(rewriteHandlers.map((x) => x.type)).toContain('merge');
  });

  it('checks the worktree, a born HEAD and the source before running', async () => {
    const h = handler('merge');
    const p = h.schema.parse({ source: 'feature' });
    expectErr(await h.preconditions(new FakeRepo({ bare: true }).ctx(), p), 'PreconditionFailed');
    expectErr(await h.preconditions(new FakeRepo().ctx(), p), 'PreconditionFailed');
    const r = diverged();
    expect(expectOk(await h.preconditions(r.ctx(), p))).toEqual([]);
    expectErr(await h.preconditions(r.ctx(), { ...p, source: 'nope' }), 'UnknownRevision');
  });

  it('answers Unsupported without rewrite ports', async () => {
    const r = diverged();
    const h = handler('merge');
    expectErr(await h.execute(r.ctx(), h.schema.parse({ source: 'feature' })), 'Unsupported');
  });

  it('records a merge commit outcome and passes every option to the port', async () => {
    const r = diverged();
    r.commit('mc', ['b', 'f']);
    const seen: MergeOptions[] = [];
    const ports = mergePort(
      r,
      () => {
        r.moveHead(r.oid('mc'));
        return { status: 'merged', head: brand.oid(r.oid('mc')) };
      },
      seen,
    );
    const h = handler('merge', ports);
    const ctx = r.ctx();
    const out = expectOk(
      await h.execute(ctx, {
        source: 'feature',
        ff: 'no',
        message: 'Msg',
        allowUnrelatedHistories: true,
        noVerify: true,
      }),
    );
    expect(seen).toEqual([
      {
        source: 'feature',
        ff: 'no',
        message: 'Msg',
        allowUnrelatedHistories: true,
        noVerify: true,
      },
    ]);
    expect(out).toEqual({
      status: 'merged',
      conflicts: [],
      pre: { ref: 'refs/heads/main', oid: r.oid('b') },
      post: { ref: 'refs/heads/main', oid: r.oid('mc') },
      target: { ref: 'refs/heads/main', before: r.oid('b') },
      refs: [{ ref: 'refs/heads/main', before: r.oid('b'), after: r.oid('mc') }],
      indexBefore: r.treeOf(r.oid('b')),
    });
    const session = ctx.session as unknown as { refreshes: string[][] };
    expect(session.refreshes).toContainEqual(['index']);
  });

  it('records a stop with its reason, operation and conflicts', async () => {
    const r = diverged();
    const ports = mergePort(r, () => {
      r.op = { kind: 'merge', heads: [brand.oid(r.oid('f'))] };
      r.index = null;
      return {
        status: 'stopped',
        reason: 'conflicts',
        operation: r.op,
        conflicts: [
          { path: 'x.txt' as never, pathLossy: false, kind: 'bothModified', type: 'file' },
        ],
        head: brand.oid(r.oid('b')),
      };
    });
    const out = expectOk(
      await handler('merge', ports).execute(r.ctx(), {
        source: 'feature',
        ff: 'auto',
        allowUnrelatedHistories: false,
        noVerify: false,
      }),
    );
    expect(out.status).toBe('stopped');
    expect(out.reason).toBe('conflicts');
    expect(out.operation).toBe('merge');
    expect(out.conflicts).toEqual([{ path: 'x.txt', kind: 'bothModified', type: 'file' }]);
    expect(out.refs).toEqual([]);
  });

  it('passes port errors through and fails when the state cannot be read before', async () => {
    const r = diverged();
    const failing = fakePorts({
      merge: { merge: () => Promise.resolve({ ok: false, error: fakeError('NonFastForward') }) },
    });
    const p = {
      source: 'feature',
      ff: 'only' as const,
      allowUnrelatedHistories: false,
      noVerify: false,
    };
    expectErr(await handler('merge', failing).execute(r.ctx(), p), 'NonFastForward');
    r.failNext('refs.list', fakeError('Io'));
    expectErr(await handler('merge', failing).execute(r.ctx(), p), 'Io');
    r.failNext('write-tree', fakeError('Cancelled'));
    expectErr(await handler('merge', failing).execute(r.ctx(), p), 'Cancelled');
  });
});

describe('merge undo and redo', () => {
  /** A finished merge outcome on the model: main moved from b to mc. */
  async function merged(): Promise<{ r: FakeRepo; out: RewriteOutcome }> {
    const r = diverged();
    r.commit('mc', ['b', 'f']);
    const ports = mergePort(r, () => {
      r.moveHead(r.oid('mc'));
      return { status: 'merged', head: brand.oid(r.oid('mc')) };
    });
    const out = expectOk(
      await handler('merge', ports).execute(r.ctx(), {
        source: 'feature',
        ff: 'no',
        allowUnrelatedHistories: false,
        noVerify: false,
      }),
    );
    r.calls.length = 0;
    return { r, out };
  }

  it('undo resets the branch back with --keep; redo moves it forward again', async () => {
    const { r, out } = await merged();
    const h = handler('merge');
    const p = h.schema.parse({ source: 'feature' });
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.refs.get('refs/heads/main')).toBe(r.oid('b'));
    expect(r.calls).toEqual([`reset keep ${r.oid('b')}`]);
    r.calls.length = 0;
    expect(expectOk(await h.redo(r.ctx(), p, snap, out))).toBe(out);
    expect(r.refs.get('refs/heads/main')).toBe(r.oid('mc'));
    expect(r.calls).toEqual([`reset keep ${r.oid('mc')}`]);
  });

  it('undo refuses (UndoConflict) when HEAD moved or switched since, changing nothing', async () => {
    const { r, out } = await merged();
    const h = handler('merge');
    const p = h.schema.parse({ source: 'feature' });
    r.commit('later', ['mc']);
    r.moveHead(r.oid('later'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
    r.onBranch('feature');
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
    expect(r.calls).toEqual([]);
  });

  it('redo refuses when HEAD is not where the command started', async () => {
    const { r, out } = await merged();
    const h = handler('merge');
    const p = h.schema.parse({ source: 'feature' });
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
  });

  it('a stopped merge: no-op when aborted, reset when concluded, refused otherwise', async () => {
    const r = diverged();
    const h = handler('merge');
    const p = h.schema.parse({ source: 'feature' });
    const stopped: RewriteOutcome = {
      status: 'stopped',
      reason: 'conflicts',
      operation: 'merge',
      conflicts: [],
      pre: { ref: 'refs/heads/main', oid: r.oid('b') },
      post: { ref: 'refs/heads/main', oid: r.oid('b') },
      target: { ref: 'refs/heads/main', before: r.oid('b') },
      refs: [],
      indexBefore: null,
    };
    expectOk(await h.undo(r.ctx(), p, snap, stopped));
    expect(r.calls).toEqual([]);
    // Concluded later: HEAD is a merge whose first parent is the old tip.
    r.commit('concluded', ['b', 'f']);
    r.moveHead(r.oid('concluded'));
    r.calls.length = 0;
    expectOk(await h.undo(r.ctx(), p, snap, stopped));
    expect(r.refs.get('refs/heads/main')).toBe(r.oid('b'));
    // Not a conclusion: an ordinary commit on top.
    r.commit('other', ['b']);
    r.moveHead(r.oid('other'));
    expectErr(await h.undo(r.ctx(), p, snap, stopped), 'UndoConflict');
    // On another branch.
    r.onBranch('feature');
    expectErr(await h.undo(r.ctx(), p, snap, stopped), 'UndoConflict');
    expectErr(await h.redo(r.ctx(), p, snap, stopped), 'PreconditionFailed');
  });

  it('reads back a staged index of the time before when it differs from its commit', async () => {
    const { r, out } = await merged();
    const h = handler('merge');
    const staged = { ...out, indexBefore: 'e'.repeat(40) };
    expectOk(await h.undo(r.ctx(), h.schema.parse({ source: 'feature' }), snap, staged));
    expect(r.calls).toEqual([`reset keep ${r.oid('b')}`, `read-tree ${'e'.repeat(40)}`]);
    expect(r.index).toBe('e'.repeat(40));
  });

  it('undo surfaces a refused reset (local changes in the way)', async () => {
    const { r, out } = await merged();
    r.failNext('reset', fakeError('WouldOverwrite'));
    const h = handler('merge');
    expectErr(
      await h.undo(r.ctx(), h.schema.parse({ source: 'feature' }), snap, out),
      'WouldOverwrite',
    );
  });
});

describe('fast-forward handler', () => {
  /** main: a ← b (HEAD); behind: a. */
  function behind(): FakeRepo {
    const r = new FakeRepo();
    r.commit('a');
    r.commit('b', ['a']);
    r.moveHead(r.oid('b'));
    r.refs.set('refs/heads/behind', r.oid('a'));
    return r;
  }

  it('declares its refs and validates the branch name', () => {
    const h = handler('merge.fastForward');
    expect(h.refsTouched({ target: 'main' })).toBe('head');
    expect(h.refsTouched({ branch: 'behind', target: 'main' })).toEqual(['refs/heads/behind']);
    expect(h.schema.safeParse({ branch: '-x', target: 'main' }).success).toBe(false);
    expect(h.schema.safeParse({ branch: 'refs/tags/x', target: 'main' }).success).toBe(false);
    expect(h.describe({ target: 'main' }).fallback).toBe('Fast-forward HEAD to main');
    expect(h.describe({ branch: 'refs/heads/x', target: 'main' }).fallback).toBe(
      'Fast-forward x to main',
    );
  });

  it('moves another branch with compare-and-swap; undo and redo move it back and forth', async () => {
    const r = behind();
    const h = handler('merge.fastForward', fakePorts());
    const p = { branch: 'behind', target: 'main' };
    expect(expectOk(await h.preconditions(r.ctx(), p))).toEqual([]);
    const out = expectOk(await h.execute(r.ctx(), p));
    expect(out.status).toBe('fastForward');
    expect(out.target).toEqual({ ref: 'refs/heads/behind', before: r.oid('a') });
    expect(r.refs.get('refs/heads/behind')).toBe(r.oid('b'));
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.refs.get('refs/heads/behind')).toBe(r.oid('a'));
    expectOk(await h.redo(r.ctx(), p, snap, out));
    expect(r.refs.get('refs/heads/behind')).toBe(r.oid('b'));
    r.refs.set('refs/heads/behind', r.oid('a'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
  });

  it('is upToDate when the branch is already there', async () => {
    const r = behind();
    const out = expectOk(
      await handler('merge.fastForward', fakePorts()).execute(r.ctx(), {
        branch: 'behind',
        target: r.oid('a'),
      }),
    );
    expect(out.status).toBe('upToDate');
    expect(out.refs).toEqual([]);
  });

  it('uses merge --ff-only for the checked-out branch', async () => {
    const r = behind();
    r.onBranch('behind');
    const seen: MergeOptions[] = [];
    const ports = mergePort(
      r,
      () => {
        r.moveHead(r.oid('b'));
        return { status: 'fastForward', head: brand.oid(r.oid('b')) };
      },
      seen,
    );
    const h = handler('merge.fastForward', ports);
    expectOk(await h.preconditions(r.ctx(), { target: 'main' }));
    const out = expectOk(await h.execute(r.ctx(), { target: 'main' }));
    expect(seen).toEqual([{ source: r.oid('b'), ff: 'only' }]);
    expect(out.post).toEqual({ ref: 'refs/heads/behind', oid: r.oid('b') });
    expectErr(
      await handler('merge.fastForward').execute(r.ctx(), { target: 'main' }),
      'Unsupported',
    );
  });

  it('refuses a detached HEAD, a missing branch, another worktree and a divergence', async () => {
    const r = behind();
    const h = handler('merge.fastForward', fakePorts());
    expectErr(await h.preconditions(r.ctx(), { branch: 'nope', target: 'main' }), 'NotFound');
    expectErr(await h.execute(r.ctx(), { branch: 'nope', target: 'main' }), 'NotFound');
    r.worktreePaths.set('refs/heads/behind', '/elsewhere');
    expectErr(
      await h.preconditions(r.ctx(), { branch: 'behind', target: 'main' }),
      'PreconditionFailed',
    );
    r.worktreePaths.clear();
    r.commit('c', ['a']);
    r.refs.set('refs/heads/side', r.oid('c'));
    expectErr(await h.preconditions(r.ctx(), { branch: 'side', target: 'main' }), 'NonFastForward');
    expectErr(await h.preconditions(r.ctx(), { branch: 'side', target: 'zzz' }), 'UnknownRevision');
    r.detach('a');
    expectErr(await h.preconditions(r.ctx(), { target: 'main' }), 'DetachedHead');
    const bare = new FakeRepo({ bare: true });
    bare.commit('a');
    expectErr(await h.preconditions(bare.ctx(), { target: 'main' }), 'PreconditionFailed');
  });

  it('reports Stale when the branch moved between the check and the update', async () => {
    const r = behind();
    r.failNext('update-ref', fakeError('PreconditionFailed'));
    expectErr(
      await handler('merge.fastForward', fakePorts()).execute(r.ctx(), {
        branch: 'behind',
        target: 'main',
      }),
      'Stale',
    );
    r.failNext('update-ref', fakeError('Io'));
    expectErr(
      await handler('merge.fastForward', fakePorts()).execute(r.ctx(), {
        branch: 'behind',
        target: 'main',
      }),
      'Io',
    );
  });
});

describe('squash merge handler', () => {
  async function squashed(): Promise<{ r: FakeRepo; out: RewriteOutcome; ports: RewritePorts }> {
    const r = diverged();
    const staged = 'f'.repeat(40);
    const ports = mergePort(r, (o) => {
      expect(o.squash).toBe(true);
      r.index = staged;
      r.status = [
        { path: 'f.txt', index: 'A', worktree: '.', modes: {}, pathLossy: false },
        { path: 'b.txt', index: 'M', worktree: '.', modes: {}, pathLossy: false },
      ] as never;
      return { status: 'squashed', head: brand.oid(r.oid('b')) };
    });
    const out = expectOk(
      await handler('merge.squash', ports).execute(r.ctx(), {
        source: 'feature',
        allowUnrelatedHistories: false,
      }),
    );
    r.calls.length = 0;
    return { r, out, ports };
  }

  it('records the index it left; undo puts index and files back', async () => {
    const { r, out } = await squashed();
    expect(out.status).toBe('squashed');
    expect(out.staged).toEqual({ index: 'f'.repeat(40) });
    const h = handler('merge.squash');
    const p = h.schema.parse({ source: 'feature' });
    expect(h.touches(p)).toEqual(['head', 'refs', 'worktree', 'opState']);
    // After reading the old index back, f.txt is untracked and b.txt modified.
    const reads: string[] = [];
    const origStatus = r.status;
    const ctx = r.ctx();
    const engine = ctx.engine as unknown as { status: { status: (...a: unknown[]) => unknown } };
    let call = 0;
    engine.status.status = () => {
      call++;
      reads.push(String(call));
      if (call === 1) return Promise.resolve(ok({ entries: origStatus }));
      return Promise.resolve(
        ok({
          entries: [
            { path: 'f.txt', index: '?', worktree: '?', modes: {}, pathLossy: false },
            { path: 'b.txt', index: '.', worktree: 'M', modes: {}, pathLossy: false },
          ],
        }),
      );
    };
    expectOk(await h.undo(ctx, p, snap, out));
    expect(r.calls).toEqual([
      `read-tree --reset ${r.treeOf(r.oid('b'))}`,
      'discard b.txt',
      'clean f.txt',
    ]);
  });

  it('undo refuses when the index changed or a file was edited afterwards', async () => {
    const { r, out } = await squashed();
    const h = handler('merge.squash');
    const p = h.schema.parse({ source: 'feature' });
    r.index = '1'.repeat(40);
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
    r.index = 'f'.repeat(40);
    r.status = [{ path: 'b.txt', index: 'M', worktree: 'M', modes: {}, pathLossy: false }] as never;
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
    r.moveHead(r.oid('a'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
  });

  it('undo with nothing staged any more is a no-op; with unmerged paths it skips the index check', async () => {
    const { r, out } = await squashed();
    const h = handler('merge.squash');
    const p = h.schema.parse({ source: 'feature' });
    r.status = [];
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.calls).toEqual([]);
    const conflicted: RewriteOutcome = { ...out, status: 'stopped', staged: { index: null } };
    r.status = [
      {
        path: 'x',
        index: 'U',
        worktree: 'U',
        conflict: 'bothModified',
        modes: {},
        pathLossy: false,
      },
    ] as never;
    r.index = null;
    expectOk(await h.undo(r.ctx(), p, snap, conflicted));
    expect(r.calls[0]).toBe(`read-tree --reset ${r.treeOf(r.oid('b'))}`);
  });

  it('redo stages again from the same state; refuses another HEAD or index', async () => {
    const { r, out, ports } = await squashed();
    const h = handler('merge.squash', ports);
    const p = h.schema.parse({ source: 'feature' });
    r.index = '1'.repeat(40);
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
    r.index = out.indexBefore;
    const again = expectOk(await h.redo(r.ctx(), p, snap, out));
    expect(again.status).toBe('squashed');
    r.moveHead(r.oid('a'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
  });

  it('checks preconditions like merge', async () => {
    const h = handler('merge.squash');
    const p = h.schema.parse({ source: 'feature' });
    expect(h.describe(p).fallback).toBe('Squash merge feature');
    expectErr(await h.preconditions(new FakeRepo().ctx(), p), 'PreconditionFailed');
    expectErr(await h.preconditions(new FakeRepo({ bare: true }).ctx(), p), 'PreconditionFailed');
    expectOk(await h.preconditions(diverged().ctx(), p));
    expectErr(await h.preconditions(diverged().ctx(), { ...p, source: 'x' }), 'UnknownRevision');
    expectErr(await h.execute(diverged().ctx(), p), 'Unsupported');
  });
});

/**
 * The `rebase` and `cherryPick` handlers on the in-memory model: option mapping (plans become
 * todo items), preconditions and warnings, outcomes, and undo/redo including the conclusion
 * evidence (`ORIG_HEAD`, the pick count).
 */
import { describe, expect, it } from 'vitest';

import { ok, type AsyncResult } from '@git-averse/kernel';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import { createRewriteHandlers } from './handlers/index.js';
import { todoItems } from './handlers/rebase.js';
import type {
  CherryPickOptions,
  RebaseStartOptions,
  RewritePorts,
  SequenceOutcome,
} from './ports.js';
import type {
  CherryPickResult,
  PlanEntry,
  RebaseParams,
  RewriteCommandKind,
  RewriteHandler,
  RewriteOutcome,
} from './types.js';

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

const snap = {} as never;
const A = 'a'.repeat(40);
const B = 'b'.repeat(40);

/** main: base ← m1; topic (HEAD): base ← t1 ← t2. */
function topic(): FakeRepo {
  const r = new FakeRepo();
  r.commit('base');
  r.commit('m1', ['base']);
  r.commit('t1', ['base']);
  r.commit('t2', ['t1']);
  r.refs.set('refs/heads/main', r.oid('m1'));
  r.refs.set('refs/heads/topic', r.oid('t2'));
  r.onBranch('topic');
  return r;
}

function rebasePort(
  r: FakeRepo,
  effect: (o: RebaseStartOptions) => SequenceOutcome,
  seen: RebaseStartOptions[] = [],
): RewritePorts {
  return fakePorts({
    rebase: {
      start: (_repo, o): AsyncResult<SequenceOutcome> => {
        seen.push(o);
        return Promise.resolve(ok(effect(o)));
      },
    },
  });
}

const base = (p: Partial<RebaseParams>): RebaseParams => ({
  root: false,
  rebaseMerges: false,
  updateRefs: false,
  ...p,
});

describe('rebase handler: parameters', () => {
  const h = handler('rebase');

  it('validates the option set', () => {
    expect(h.schema.parse({ upstream: 'main' })).toEqual({
      upstream: 'main',
      root: false,
      rebaseMerges: false,
      updateRefs: false,
    });
    expect(h.schema.safeParse({}).success).toBe(false);
    expect(h.schema.safeParse({ root: true, upstream: 'main' }).success).toBe(false);
    expect(h.schema.safeParse({ root: true, to: 'x' }).success).toBe(false);
    expect(h.schema.safeParse({ from: 'x' }).success).toBe(false);
    expect(h.schema.safeParse({ from: 'x', onto: 'main' }).success).toBe(true);
    expect(h.schema.safeParse({ root: true }).success).toBe(true);
    expect(h.schema.safeParse({ upstream: 'main', to: '-x' }).success).toBe(false);
    expect(h.schema.safeParse({ upstream: 'main', plan: [] }).success).toBe(false);
    expect(
      h.schema.safeParse({ upstream: 'main', plan: [{ action: 'pick', oid: 'xyz' }] }).success,
    ).toBe(false);
    expect(h.schema.safeParse({ upstream: 'main', rebaseMerges: 'rebase-cousins' }).success).toBe(
      true,
    );
  });

  it('describes, touches and scopes its refs', () => {
    expect(h.describe(base({ upstream: 'main' })).fallback).toBe('Rebase HEAD onto main');
    expect(h.describe(base({ root: true })).fallback).toBe('Rebase HEAD onto root');
    expect(h.describe(base({ onto: 'x', from: 'y', to: 'refs/heads/t', plan: [] })).fallback).toBe(
      'Interactive rebase of t onto x',
    );
    expect(h.touches(base({ upstream: 'm', autostash: false }))).not.toContain('stash');
    expect(h.touches(base({ upstream: 'm' }))).toContain('stash');
    expect(h.refsTouched(base({ upstream: 'm' }))).toBe('head');
    expect(h.refsTouched(base({ upstream: 'm', updateRefs: true }))).toBe('all');
    expect(h.refsTouched(base({ upstream: 'm', to: 't' }))).toBe('all');
    expect(h.discardsWorktree(base({ upstream: 'm' }))).toBe(false);
  });

  it('converts plan entries into todo items', () => {
    const entries: PlanEntry[] = [
      { action: 'pick', oid: A, subject: 's' },
      { action: 'reword', oid: B, message: 'm' },
      { action: 'fixup', oid: A, fixupMessage: 'use' },
      { action: 'exec', command: 'x' },
      { action: 'break' },
      { action: 'label', label: 'l' },
      { action: 'reset', label: 'l' },
      { action: 'merge', heads: ['l'], original: A, message: 'mm' },
      { action: 'merge', heads: ['l'] },
      { action: 'update-ref', ref: 'refs/heads/x' },
    ];
    expect(expectOk(todoItems(entries))).toEqual(entries);
    expectErr(todoItems([{ action: 'pick', oid: 'zz' }]), 'InvalidArgument');
    expectErr(todoItems([{ action: 'merge', heads: ['l'], original: 'zz' }]), 'InvalidArgument');
    expectErr(todoItems([{ action: 'update-ref', ref: 'refs/heads/a..b' }]), 'InvalidArgument');
  });
});

describe('rebase handler: preconditions', () => {
  const h = handler('rebase');

  it('needs a worktree and a born HEAD; validates the plan', async () => {
    expectErr(
      await h.preconditions(new FakeRepo({ bare: true }).ctx(), base({ upstream: 'm' })),
      'PreconditionFailed',
    );
    expectErr(
      await h.preconditions(new FakeRepo().ctx(), base({ upstream: 'm' })),
      'PreconditionFailed',
    );
    const r = topic();
    const bad = await h.preconditions(
      r.ctx(),
      base({ upstream: 'main', plan: [{ action: 'squash', oid: r.oid('t1') }] }),
    );
    expect(expectErr(bad, 'InvalidArgument').message.key).toBe('rewrite.plan.squashFirst');
    expect(expectOk(await h.preconditions(r.ctx(), base({ upstream: 'main' })))).toEqual([]);
  });

  it('warns when the oldest replayed commits are published', async () => {
    const r = topic();
    r.remoteContains.set(r.oid('t1'), ['refs/remotes/origin/topic']);
    const w = expectOk(await h.preconditions(r.ctx(), base({ upstream: 'main' })));
    expect(w.map((x) => x.code)).toEqual(['rewrite.rewritesPublished']);
    expect(w[0]?.details?.['commits']).toBe(r.oid('t1'));
    const root = expectOk(await h.preconditions(r.ctx(), base({ root: true })));
    expect(root).toEqual([]);
    const ranged = expectOk(
      await h.preconditions(r.ctx(), base({ onto: 'main', from: r.oid('t1'), to: 'topic' })),
    );
    expect(ranged).toEqual([]);
  });

  it('tolerates a failing history read or published check; returns cancellation', async () => {
    const r = topic();
    r.failNext('log.search', fakeError('GitFailed'));
    expect(expectOk(await h.preconditions(r.ctx(), base({ upstream: 'main' })))).toEqual([]);
    r.failNext('log.search', fakeError('Cancelled'));
    expectErr(await h.preconditions(r.ctx(), base({ upstream: 'main' })), 'Cancelled');
    r.failNext('log.containingRefs', fakeError('GitFailed'));
    expect(expectOk(await h.preconditions(r.ctx(), base({ upstream: 'main' })))).toEqual([]);
    r.failNext('log.containingRefs', fakeError('Timeout'));
    expectErr(await h.preconditions(r.ctx(), base({ upstream: 'main' })), 'Timeout');
  });
});

describe('rebase handler: execute', () => {
  it('maps the options to the port and records the branch move', async () => {
    const r = topic();
    r.commit('t2b', ['m1']);
    const seen: RebaseStartOptions[] = [];
    const ports = rebasePort(
      r,
      () => {
        r.origHead = r.oid('t2');
        r.moveHead(r.oid('t2b'));
        return { status: 'completed', head: brand.oid(r.oid('t2b')), autostash: 'applied' };
      },
      seen,
    );
    const out = expectOk(
      await handler('rebase', ports).execute(
        r.ctx(),
        base({
          upstream: 'main',
          onto: 'main',
          plan: [
            { action: 'pick', oid: r.oid('t1') },
            { action: 'pick', oid: r.oid('t2') },
          ],
          rebaseMerges: 'rebase-cousins',
          autostash: true,
          updateRefs: true,
        }),
      ),
    );
    expect(seen).toEqual([
      {
        upstream: 'main',
        onto: 'main',
        interactive: [
          { action: 'pick', oid: r.oid('t1') },
          { action: 'pick', oid: r.oid('t2') },
        ],
        rebaseMerges: 'rebase-cousins',
        autostash: true,
        updateRefs: true,
      },
    ]);
    expect(out.status).toBe('completed');
    expect(out.autostash).toBe('applied');
    expect(out.target).toEqual({ ref: 'refs/heads/topic', before: r.oid('t2') });
    expect(out.refs).toEqual([
      { ref: 'refs/heads/topic', before: r.oid('t2'), after: r.oid('t2b') },
    ]);
  });

  it('passes root, ranges and `to`; the target is the `to` branch', async () => {
    const r = topic();
    r.onBranch('main');
    const seen: RebaseStartOptions[] = [];
    const ports = rebasePort(r, () => ({ status: 'upToDate', head: brand.oid(r.oid('m1')) }), seen);
    const h = handler('rebase', ports);
    const out = expectOk(
      await h.execute(r.ctx(), base({ onto: 'main', from: 'base', to: 'topic' })),
    );
    expect(seen[0]).toEqual({ onto: 'main', range: { from: 'base', to: 'refs/heads/topic' } });
    expect(out.target).toEqual({ ref: 'refs/heads/topic', before: r.oid('t2') });
    expectOk(await h.execute(r.ctx(), base({ upstream: 'main', to: 'topic' })));
    expect(seen[1]).toEqual({ upstream: 'main', range: { from: 'main', to: 'refs/heads/topic' } });
    expectOk(await h.execute(r.ctx(), base({ root: true, autostash: false })));
    expect(seen[2]).toEqual({ root: true, autostash: false });
    expectErr(await h.execute(r.ctx(), base({ upstream: 'main', to: 'gone' })), 'NotFound');
  });

  it('a detached HEAD rebase targets HEAD itself', async () => {
    const r = topic();
    r.detach('t2');
    const ports = rebasePort(r, () => ({ status: 'upToDate', head: brand.oid(r.oid('t2')) }));
    const out = expectOk(
      await handler('rebase', ports).execute(r.ctx(), base({ upstream: 'main' })),
    );
    expect(out.target).toEqual({ ref: null, before: r.oid('t2') });
    expect(out.pre).toEqual({ ref: null, oid: r.oid('t2') });
  });

  it('refuses without ports and on an invalid stored plan; passes port errors', async () => {
    const r = topic();
    expectErr(await handler('rebase').execute(r.ctx(), base({ upstream: 'main' })), 'Unsupported');
    const ports = rebasePort(r, () => ({ status: 'upToDate', head: null }));
    expectErr(
      await handler('rebase', ports).execute(
        r.ctx(),
        base({ upstream: 'main', plan: [{ action: 'pick', oid: 'nope' }] }),
      ),
      'InvalidArgument',
    );
    const failing = fakePorts({
      rebase: { start: () => Promise.resolve({ ok: false, error: fakeError('UnstagedChanges') }) },
    });
    expectErr(
      await handler('rebase', failing).execute(r.ctx(), base({ upstream: 'main' })),
      'UnstagedChanges',
    );
  });
});

describe('rebase handler: undo and redo', () => {
  async function stoppedThenContinued(): Promise<{ r: FakeRepo; out: RewriteOutcome }> {
    const r = topic();
    const ports = rebasePort(r, () => {
      r.origHead = r.oid('t2');
      r.op = { kind: 'rebase', interactive: true, headName: brand.ref('refs/heads/topic') };
      r.detach('m1');
      return {
        status: 'stopped',
        reason: 'edit',
        operation: r.op,
        conflicts: [],
        head: brand.oid(r.oid('m1')),
      };
    });
    const out = expectOk(
      await handler('rebase', ports).execute(r.ctx(), base({ upstream: 'main' })),
    );
    // Continued outside: the branch ends at a new commit, ORIG_HEAD still the old tip.
    r.commit('new', ['m1']);
    r.op = { kind: 'none' };
    r.onBranch('topic', 'new');
    r.calls.length = 0;
    return { r, out };
  }

  it('undoes a continued rebase when ORIG_HEAD is still the old tip', async () => {
    const { r, out } = await stoppedThenContinued();
    expect(out.status).toBe('stopped');
    expect(out.post).toEqual({ ref: null, oid: r.oid('m1') });
    const h = handler('rebase');
    expectOk(await h.undo(r.ctx(), base({ upstream: 'main' }), snap, out));
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2'));
  });

  it('refuses when ORIG_HEAD moved on or is missing', async () => {
    const { r, out } = await stoppedThenContinued();
    const h = handler('rebase');
    r.origHead = r.oid('base');
    expectErr(await h.undo(r.ctx(), base({ upstream: 'main' }), snap, out), 'UndoConflict');
    r.origHead = undefined;
    expectErr(await h.undo(r.ctx(), base({ upstream: 'main' }), snap, out), 'UndoConflict');
    r.failNext('log.revParse', fakeError('Io'));
    expectErr(await h.undo(r.ctx(), base({ upstream: 'main' }), snap, out), 'Io');
    r.failNext('discovery.head', fakeError('Io'));
    expectErr(await h.undo(r.ctx(), base({ upstream: 'main' }), snap, out), 'Io');
  });

  it('refuses to undo a continued update-refs rebase (stacked refs unknown), changing nothing', async () => {
    const { r, out } = await stoppedThenContinued();
    const p = base({ upstream: 'main', updateRefs: true });
    expectErr(await handler('rebase').undo(r.ctx(), p, snap, out), 'PreconditionFailed');
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('new'));
    expect(r.calls).toEqual([]);
  });

  it('puts HEAD back when a stacked ref cannot be moved after the reset (undo and redo)', async () => {
    const r = topic();
    r.refs.set('refs/heads/stacked', r.oid('t1'));
    r.commit('t1b', ['m1']);
    r.commit('t2b', ['t1b']);
    const ports = rebasePort(r, () => {
      r.refs.set('refs/heads/stacked', r.oid('t1b'));
      r.moveHead(r.oid('t2b'));
      return { status: 'completed', head: brand.oid(r.oid('t2b')) };
    });
    const p = base({ upstream: 'main', updateRefs: true });
    const h = handler('rebase', ports);
    const out = expectOk(await h.execute(r.ctx(), p));
    r.failNext('update-ref', fakeError('Io'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'Io');
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2b'));
    expect(r.refs.get('refs/heads/stacked')).toBe(r.oid('t1b'));
    expectOk(await h.undo(r.ctx(), p, snap, out));
    r.failNext('update-ref', fakeError('Io'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'Io');
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2'));
    expect(r.refs.get('refs/heads/stacked')).toBe(r.oid('t1'));
  });

  it('undoes a range rebase: checks the old branch out, then moves `to` back; redo goes forward', async () => {
    const r = topic();
    r.onBranch('main');
    r.commit('t2b', ['m1']);
    const ports = rebasePort(r, () => {
      r.onBranch('topic');
      r.moveHead(r.oid('t2b'));
      return { status: 'completed', head: brand.oid(r.oid('t2b')) };
    });
    const p = base({ onto: 'main', from: 'base', to: 'topic' });
    const h = handler('rebase', ports);
    const out = expectOk(await h.execute(r.ctx(), p));
    r.calls.length = 0;
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.calls).toEqual([
      'checkout refs/heads/main',
      `update-ref refs/heads/topic ${r.oid('t2')}`,
    ]);
    expect(r.head).toMatchObject({ kind: 'branch', ref: 'refs/heads/main' });
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2'));
    r.calls.length = 0;
    expectOk(await h.redo(r.ctx(), p, snap, out));
    expect(r.calls).toEqual([
      `update-ref refs/heads/topic ${r.oid('t2b')}`,
      'checkout refs/heads/topic',
    ]);
    // A refused checkout moves the branch back: nothing changes.
    expectOk(await h.undo(r.ctx(), p, snap, out));
    r.failNext('checkout', fakeError('WouldOverwrite'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'WouldOverwrite');
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2'));
    expect(r.head.ref).toBe('refs/heads/main');
  });

  it('undoes a range rebase started on a detached HEAD by detaching there again', async () => {
    const r = topic();
    r.detach('m1');
    r.commit('t2b', ['m1']);
    const ports = rebasePort(r, () => {
      r.onBranch('topic');
      r.moveHead(r.oid('t2b'));
      return { status: 'completed', head: brand.oid(r.oid('t2b')) };
    });
    const p = base({ onto: 'main', from: 'base', to: 'topic' });
    const h = handler('rebase', ports);
    const out = expectOk(await h.execute(r.ctx(), p));
    r.calls.length = 0;
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.calls).toEqual([
      `checkout ${r.oid('m1')} --detach`,
      `update-ref refs/heads/topic ${r.oid('t2')}`,
    ]);
    expect(r.head).toMatchObject({ kind: 'detached', oid: r.oid('m1') });
    // A refused checkout is passed on and changes nothing.
    expectOk(await h.redo(r.ctx(), p, snap, out));
    r.failNext('checkout', fakeError('WouldOverwrite'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'WouldOverwrite');
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2b'));
    expect(r.head.ref).toBe('refs/heads/topic');
    // A failing ref update after the checkout puts HEAD back on the target.
    r.failNext('update-ref', fakeError('Io'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'Io');
    expect(r.head).toMatchObject({ kind: 'branch', ref: 'refs/heads/topic', oid: r.oid('t2b') });
    expectOk(await h.undo(r.ctx(), p, snap, out));
    r.failNext('update-ref', fakeError('Io'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'Io');
    expect(r.head).toMatchObject({ kind: 'detached', oid: r.oid('m1') });
  });

  it('undo and redo move update-refs branches with compare-and-swap', async () => {
    const r = topic();
    r.refs.set('refs/heads/stacked', r.oid('t1'));
    r.commit('t1b', ['m1']);
    r.commit('t2b', ['t1b']);
    const ports = rebasePort(r, () => {
      r.refs.set('refs/heads/stacked', r.oid('t1b'));
      r.moveHead(r.oid('t2b'));
      return { status: 'completed', head: brand.oid(r.oid('t2b')) };
    });
    const p = base({ upstream: 'main', updateRefs: true });
    const h = handler('rebase', ports);
    const out = expectOk(await h.execute(r.ctx(), p));
    expect(out.refs.map((c) => c.ref)).toEqual(['refs/heads/stacked', 'refs/heads/topic']);
    r.refs.set('refs/heads/stacked', r.oid('base'));
    expectErr(await h.undo(r.ctx(), p, snap, out), 'UndoConflict');
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2b'));
    r.refs.set('refs/heads/stacked', r.oid('t1b'));
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.refs.get('refs/heads/stacked')).toBe(r.oid('t1'));
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2'));
    r.refs.set('refs/heads/stacked', r.oid('base'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
    r.refs.set('refs/heads/stacked', r.oid('t1'));
    expectOk(await h.redo(r.ctx(), p, snap, out));
    expect(r.refs.get('refs/heads/stacked')).toBe(r.oid('t1b'));
    expect(r.refs.get('refs/heads/topic')).toBe(r.oid('t2b'));
  });

  it('undoes a detached HEAD rebase by moving HEAD itself', async () => {
    const r = topic();
    r.detach('t2');
    r.commit('t2b', ['m1']);
    const ports = rebasePort(r, () => {
      r.moveHead(r.oid('t2b'));
      return { status: 'completed', head: brand.oid(r.oid('t2b')) };
    });
    const p = base({ upstream: 'main' });
    const h = handler('rebase', ports);
    const out = expectOk(await h.execute(r.ctx(), p));
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.head).toEqual({ kind: 'detached', oid: r.oid('t2'), ref: undefined });
    expectOk(await h.redo(r.ctx(), p, snap, out));
    expect(r.head.oid).toBe(r.oid('t2b'));
  });

  it('rejects malformed journal records (PreconditionFailed)', async () => {
    const r = topic();
    const h = handler('rebase');
    const bad: RewriteOutcome = {
      status: 'completed',
      conflicts: [],
      pre: { ref: 'not a ref', oid: r.oid('t2') },
      post: { ref: 'refs/heads/topic', oid: r.oid('t2') },
      target: { ref: 'refs/heads/topic', before: r.oid('t2') },
      refs: [],
      indexBefore: null,
    };
    expectErr(await h.undo(r.ctx(), base({ upstream: 'm' }), snap, bad), 'PreconditionFailed');
    const detached: RewriteOutcome = { ...bad, pre: { ref: null, oid: null } };
    expectErr(await h.undo(r.ctx(), base({ upstream: 'm' }), snap, detached), 'PreconditionFailed');
  });
});

describe('cherryPick handler', () => {
  function picking(): FakeRepo {
    const r = new FakeRepo();
    r.commit('base');
    r.commit('s1', ['base']);
    r.commit('s2', ['s1']);
    return r;
  }

  function pickPort(r: FakeRepo, seen: CherryPickOptions[], effect: () => SequenceOutcome) {
    return fakePorts({
      cherryPick: {
        pick: (_repo, o) => {
          seen.push(o);
          return Promise.resolve(ok(effect()));
        },
      },
    });
  }

  it('validates, describes and maps the options', async () => {
    const r = picking();
    const h0 = handler('cherryPick');
    expect(h0.schema.safeParse({ oids: [] }).success).toBe(false);
    expect(h0.schema.safeParse({ oids: [A], mainline: 0 }).success).toBe(false);
    const p = h0.schema.parse({ oids: [A.toUpperCase()] });
    expect(p).toEqual({
      oids: [A],
      noCommit: false,
      recordOrigin: false,
      allowEmpty: false,
      keepRedundant: false,
    });
    expect(h0.describe(p).fallback).toBe('Cherry-pick aaaaaaa');
    expect(h0.describe({ ...p, oids: [A, B] }).fallback).toBe('Cherry-pick 2 commits');
    expectErr(await h0.preconditions(new FakeRepo().ctx(), p), 'PreconditionFailed');
    expectErr(await h0.preconditions(new FakeRepo({ bare: true }).ctx(), p), 'PreconditionFailed');
    expectOk(await h0.preconditions(r.ctx(), p));
    expectErr(await h0.execute(r.ctx(), p), 'Unsupported');
    const seen: CherryPickOptions[] = [];
    r.commit('p1', ['base']);
    const h = handler(
      'cherryPick',
      pickPort(r, seen, () => {
        r.moveHead(r.oid('p1'));
        return { status: 'completed', head: brand.oid(r.oid('p1')) };
      }),
    );
    const out = expectOk(
      await h.execute(r.ctx(), {
        oids: [r.oid('s1')],
        mainline: 1,
        noCommit: false,
        recordOrigin: true,
        allowEmpty: true,
        keepRedundant: true,
      }),
    );
    expect(seen).toEqual([
      {
        oids: [r.oid('s1')],
        mainline: 1,
        noCommit: false,
        recordOrigin: true,
        allowEmpty: true,
        keepRedundant: true,
      },
    ]);
    expect(out.picked).toBe(1);
    expect(out.staged).toBeUndefined();
  });

  it('a continued pick is undone when at most `picked` commits are on top of the old tip', async () => {
    const r = picking();
    const h = handler('cherryPick');
    const p = h.schema.parse({ oids: [r.oid('s1'), r.oid('s2')] });
    const stopped: CherryPickResult = {
      status: 'stopped',
      reason: 'conflicts',
      operation: 'cherryPick',
      conflicts: [],
      pre: { ref: 'refs/heads/main', oid: r.oid('base') },
      post: { ref: 'refs/heads/main', oid: r.oid('base') },
      target: { ref: 'refs/heads/main', before: r.oid('base') },
      refs: [],
      indexBefore: null,
      picked: 2,
    };
    r.commit('c1', ['base']);
    r.commit('c2', ['c1']);
    r.moveHead(r.oid('c2'));
    expectOk(await h.undo(r.ctx(), p, snap, stopped));
    expect(r.refs.get('refs/heads/main')).toBe(r.oid('base'));
    r.commit('c3', ['c2']);
    r.moveHead(r.oid('c3'));
    expectErr(await h.undo(r.ctx(), p, snap, stopped), 'UndoConflict');
    r.commit('elsewhere', ['s2']);
    r.moveHead(r.oid('elsewhere'));
    expectErr(await h.undo(r.ctx(), p, snap, stopped), 'UndoConflict');
    r.failNext('log.isAncestor', fakeError('Io'));
    expectErr(await h.undo(r.ctx(), p, snap, stopped), 'Io');
    r.moveHead(r.oid('c2'));
    r.failNext('log.search', fakeError('Io'));
    expectErr(await h.undo(r.ctx(), p, snap, stopped), 'Io');
  });

  it('noCommit records the staged index; redo picks again from the same state', async () => {
    const r = picking();
    const seen: CherryPickOptions[] = [];
    const h = handler(
      'cherryPick',
      pickPort(r, seen, () => {
        r.index = '9'.repeat(40);
        return { status: 'completed', head: brand.oid(r.oid('base')) };
      }),
    );
    const p = h.schema.parse({ oids: [r.oid('s1')], noCommit: true });
    const out = expectOk(await h.execute(r.ctx(), p));
    expect(out.staged).toEqual({ index: '9'.repeat(40) });
    r.index = '1'.repeat(40);
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
    r.index = out.indexBefore;
    expect(expectOk(await h.redo(r.ctx(), p, snap, out)).staged).toEqual({
      index: '9'.repeat(40),
    });
    r.commit('x', ['base']);
    r.moveHead(r.oid('x'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
    r.failNext('write-tree', fakeError('Cancelled'));
    expectErr(await h.execute(r.ctx(), p), 'Cancelled');
  });

  it('redo of a committed pick moves the branch to the recorded result', async () => {
    const r = picking();
    r.commit('p1', ['base']);
    const h = handler(
      'cherryPick',
      pickPort(r, [], () => {
        r.moveHead(r.oid('p1'));
        return { status: 'completed', head: brand.oid(r.oid('p1')) };
      }),
    );
    const p = h.schema.parse({ oids: [r.oid('s1')] });
    const out = expectOk(await h.execute(r.ctx(), p));
    expectOk(await h.undo(r.ctx(), p, snap, out));
    expect(r.head.oid).toBe(r.oid('base'));
    expectOk(await h.redo(r.ctx(), p, snap, out));
    expect(r.head.oid).toBe(r.oid('p1'));
    expectErr(await h.redo(r.ctx(), p, snap, out), 'UndoConflict');
  });
});

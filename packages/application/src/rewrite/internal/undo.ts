/**
 * Undo and redo of the rewrite commands (implementation-plan §5, "0.4 rewrite": journal +
 * `ORIG_HEAD` + abort-if-in-progress). The rules, per recorded {@link RewriteOutcome}:
 *
 * - **Finished in the command** (`completed`, `merged`, `fastForward`, `upToDate`): HEAD must
 *   still be exactly where the command left it and every other ref it moved must still hold
 *   the value it set (compare-and-swap; `UndoConflict` otherwise, nothing changes). The branch
 *   HEAD is on goes back with `reset --keep` (uncommitted work is kept; a conflicting local
 *   change refuses with `WouldOverwrite`), the other refs with compare-and-swap updates, then
 *   HEAD is checked out where it was (a range rebase switches branches) and a staged index of
 *   the time before is read back.
 * - **Only staged** (squash merge, cherry-pick without commit, also when they stopped on
 *   conflicts): see {@link restoreStaged}.
 * - **Stopped part-way** (conflicts, `edit`, ...), the operation no longer in progress:
 *   - HEAD is back where it was before (the operation was aborted): nothing to do;
 *   - otherwise the operation was concluded later (continue, or a commit): HEAD must be on the
 *     branch the operation moves and there must be evidence it is that conclusion — for a
 *     rebase `ORIG_HEAD` is still the branch's old tip, for a merge HEAD is a merge whose first
 *     parent is the old tip, for a cherry-pick the old tip is an ancestor at most as many
 *     commits back as were picked. Then the branch goes back as above.
 *   While the operation is still in progress the pipeline refuses undo
 *   (`OperationInProgress`); `RewriteUndoService` aborts it first.
 * - **Redo** of a finished command moves back to the recorded result (HEAD must be at the
 *   state before, other refs at their old values); a stopped one cannot be redone
 *   (`PreconditionFailed`, run it again instead).
 */
import { parseOid, parseRevspec, type HeadState, type Oid } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type { CommandContext } from '../../commands/index.js';
import type { RewriteOutcome } from '../types.js';

import { applyRefChanges, localRefs, storedOid, storedRef } from './refs.js';
import { opts, readHead, rewriteFail, undoConflict } from './support.js';

/** Evidence that a stopped operation was concluded (see the module comment). */
export type ConclusionEvidence = (
  ctx: CommandContext,
  head: HeadState & { readonly oid: Oid },
  outcome: RewriteOutcome,
) => AsyncResult<boolean>;

/** `PreconditionFailed`: a journal record is malformed. */
function invalidRecord(what: string): AsyncResult<never> {
  return Promise.resolve(
    rewriteFail('PreconditionFailed', 'undo.invalidRecord', 'The recorded state is incomplete.', {
      what,
    }),
  );
}

/** `UndoConflict` unless every ref of `changes` holds its `side` value now. */
async function expectRefs(
  ctx: CommandContext,
  changes: RewriteOutcome['refs'],
  side: 'before' | 'after',
): AsyncResult<void> {
  if (changes.length === 0) return ok(undefined);
  const current = await localRefs(ctx);
  if (!current.ok) return current;
  for (const c of changes) {
    const want = side === 'before' ? c.before : c.after;
    const have = current.value.get(c.ref) ?? null;
    if (have !== want) {
      return undoConflict('ref', { ref: c.ref, expected: want ?? '-', actual: have ?? '-' });
    }
  }
  return ok(undefined);
}

/** True when HEAD is on `ref` (`null`: detached). */
function onRef(h: HeadState, ref: string | null): boolean {
  return ref === null ? h.kind === 'detached' : h.kind === 'branch' && h.ref === ref;
}

/** True when HEAD is exactly the record. */
function isAt(h: HeadState, rec: { readonly ref: string | null; readonly oid: string | null }) {
  return onRef(h, rec.ref) && (h.oid ?? null) === rec.oid;
}

/** `git reset --keep <oid>`: moves HEAD's branch (or detached HEAD), keeping local changes. */
async function resetKeep(ctx: CommandContext, oid: string): AsyncResult<void> {
  const target = parseRevspec(oid);
  if (!target.ok) return target;
  return ctx.engine.reset.reset(
    ctx.session.info,
    { target: target.value, mode: 'keep' },
    opts(ctx),
  );
}

/** Best-effort rollback of a {@link resetKeep} to `from` after a later step failed. */
async function resetBack(
  ctx: CommandContext,
  from: string | undefined,
  what: 'undo' | 'redo',
): Promise<void> {
  if (from === undefined) return;
  const back = await resetKeep(ctx, from);
  if (!back.ok) ctx.logger.warn(`${what}: HEAD could not be put back`, { code: back.error.code });
}

/** Checks HEAD out at the record: its branch, or detached at its commit. */
async function checkoutRecord(
  ctx: CommandContext,
  rec: { readonly ref: string | null; readonly oid: string | null },
): AsyncResult<void> {
  const h = await readHead(ctx);
  if (!h.ok) return h;
  if (isAt(h.value, rec)) return ok(undefined);
  const repo = ctx.session.info;
  if (rec.ref !== null) {
    const ref = storedRef(rec.ref);
    if (ref === undefined) return invalidRecord('head.ref');
    const r = await ctx.engine.branch.checkout(repo, { target: ref }, opts(ctx));
    return r.ok ? ok(undefined) : r;
  }
  const oid = await storedOid(rec.oid, 'head.oid');
  if (!oid.ok) return oid;
  const target = parseRevspec(oid.value);
  if (!target.ok) return target;
  const r = await ctx.engine.branch.checkout(
    repo,
    { target: target.value, detach: true },
    opts(ctx),
  );
  return r.ok ? ok(undefined) : r;
}

/** Reads back a staged index of the time before (an index tree that differs from its HEAD's). */
async function restoreStagedIndex(ctx: CommandContext, r: RewriteOutcome): AsyncResult<void> {
  const tree = r.indexBefore;
  const oid = r.pre.oid === null ? undefined : parseOid(r.pre.oid);
  if (tree === null || !oid?.ok) return ok(undefined);
  const commit = await ctx.engine.log.commit(ctx.session.info, oid.value, opts(ctx));
  if (!commit.ok) return commit;
  if (commit.value.tree === tree) return ok(undefined);
  const treeish = parseRevspec(tree);
  if (!treeish.ok) return treeish;
  return ctx.engine.refUpdate.readTree(ctx.session.info, treeish.value, {}, opts(ctx));
}

/** Moves the operation's target back and puts HEAD where it was. */
async function moveBack(
  ctx: CommandContext,
  r: RewriteOutcome,
  head: HeadState,
  others: RewriteOutcome['refs'],
): AsyncResult<void> {
  const target = r.target.ref;
  if (target !== null && r.pre.ref !== target && onRef(head, target)) {
    // HEAD leaves the target branch (a range rebase checked it out): check out where HEAD was
    // first, so a refused checkout changes nothing, then move the target as a plain ref.
    const back = await checkoutRecord(ctx, r.pre);
    if (!back.ok) return back;
    const moved = { ref: target, before: r.target.before, after: head.oid ?? null };
    const refs = await applyRefChanges(ctx, [moved, ...others], 'undo', 'git-averse: undo');
    if (!refs.ok) {
      const again = await checkoutRecord(ctx, { ref: target, oid: head.oid ?? null });
      if (!again.ok)
        ctx.logger.warn('undo: HEAD could not be put back', { code: again.error.code });
      return refs;
    }
    return restoreStagedIndex(ctx, r);
  }
  let resetFrom: string | undefined;
  if (onRef(head, target) && head.oid !== undefined && head.oid !== r.target.before) {
    const reset = await resetKeep(ctx, r.target.before);
    if (!reset.ok) return reset;
    resetFrom = head.oid;
  }
  const refs = await applyRefChanges(ctx, others, 'undo', 'git-averse: undo');
  if (!refs.ok) {
    // The other refs were checked beforehand; a failure here (a race, an I/O error) must not
    // leave HEAD's branch moved back alone.
    await resetBack(ctx, resetFrom, 'undo');
    return refs;
  }
  const back = await checkoutRecord(ctx, r.pre);
  if (!back.ok) return back;
  return restoreStagedIndex(ctx, r);
}

/**
 * Undo of a command that only staged (squash merge, cherry-pick without commit): HEAD must not
 * have moved and the index must still be what the command left (when it had no unmerged
 * paths). The staged or conflicted paths go back to the snapshot's index and their files with
 * them (files the command added are deleted, changed ones restored). Refuses (`UndoConflict`)
 * when such a file was edited afterwards (its worktree differs from the index and it is not
 * conflicted).
 */
export async function restoreStaged(ctx: CommandContext, r: RewriteOutcome): AsyncResult<void> {
  const repo = ctx.session.info;
  const o = opts(ctx);
  const h = await readHead(ctx);
  if (!h.ok) return h;
  if (!isAt(h.value, r.pre)) {
    return undoConflict('head', { expected: r.pre.oid ?? '-', actual: h.value.oid ?? '-' });
  }
  const recorded = r.staged?.index ?? null;
  if (recorded !== null) {
    const now = await ctx.engine.refUpdate.writeTree(repo, {}, o);
    if (!now.ok || now.value !== recorded) return undoConflict('index');
  }
  const st = await ctx.engine.status.status(repo, { untracked: 'no' }, o);
  if (!st.ok) return st;
  const touched = st.value.entries.filter((e) => e.conflict !== undefined || e.index !== '.');
  if (touched.length === 0) return ok(undefined);
  const edited = touched.find(
    (e) => e.conflict === undefined && e.worktree !== '.' && e.modes.worktree !== '160000',
  );
  if (edited !== undefined) return undoConflict('worktree', { path: edited.path });
  const paths: Pathspec[] = [];
  for (const e of touched) {
    paths.push({ path: e.path });
    if (e.origPath !== undefined) paths.push({ path: e.origPath });
  }
  const tree = r.indexBefore ?? 'HEAD';
  const treeish = parseRevspec(tree);
  if (!treeish.ok) return treeish;
  const read = await ctx.engine.refUpdate.readTree(repo, treeish.value, { reset: true }, o);
  if (!read.ok) return read;
  const after = await ctx.engine.status.status(repo, { untracked: 'all', paths }, o);
  if (!after.ok) return after;
  const restore: Pathspec[] = [];
  const remove: Pathspec[] = [];
  for (const e of after.value.entries) {
    if (e.modes.worktree === '160000' || e.modes.index === '160000') continue;
    if (e.index === '?') remove.push({ path: e.path });
    else if (e.index !== '!' && e.worktree !== '.') restore.push({ path: e.path });
  }
  if (restore.length > 0) {
    const d = await ctx.engine.workingTree.discard(
      repo,
      restore,
      { staged: false, worktree: true },
      o,
    );
    if (!d.ok) return d;
  }
  if (remove.length > 0) {
    const c = await ctx.engine.workingTree.clean(
      repo,
      remove,
      { directories: false, ignored: false },
      o,
    );
    if (!c.ok) return c;
  }
  return ok(undefined);
}

/** Undo of a command that moves HEAD's branch (see the module comment). */
export async function undoOutcome(
  ctx: CommandContext,
  r: RewriteOutcome,
  evidence: ConclusionEvidence,
): AsyncResult<void> {
  const h = await readHead(ctx);
  if (!h.ok) return h;
  const head = h.value;
  if (r.staged !== undefined) return restoreStaged(ctx, r);
  if (r.status === 'stopped') {
    // Aborted (or concluded and that conclusion undone): nothing of the operation is left in
    // the refs; staged leftovers are not touched, as they may be the user's work by now.
    if (isAt(head, r.pre)) return ok(undefined);
    if (!onRef(head, r.target.ref) || head.oid === undefined) {
      return undoConflict('head', { expected: r.target.ref ?? 'HEAD', actual: head.ref ?? 'HEAD' });
    }
    const concluded = await evidence(ctx, { ...head, oid: head.oid }, r);
    if (!concluded.ok) return concluded;
    if (!concluded.value) return undoConflict('head', { reason: 'notConcluded' });
    return moveBack(ctx, r, head, []);
  }
  if (!isAt(head, r.post)) {
    return undoConflict('head', { expected: r.post.oid ?? '-', actual: head.oid ?? '-' });
  }
  const movedByReset = r.post.ref === r.target.ref ? r.target.ref : undefined;
  const others = r.refs.filter((c) => c.ref !== movedByReset);
  // Check the other refs before anything moves, so a mismatch changes nothing.
  const check = await expectRefs(ctx, others, 'after');
  if (!check.ok) return check;
  return moveBack(ctx, r, head, others);
}

/** Redo of a command that finished (see the module comment). */
export async function redoOutcome(ctx: CommandContext, r: RewriteOutcome): AsyncResult<void> {
  if (r.status === 'stopped') {
    return rewriteFail(
      'PreconditionFailed',
      'redo.stopped',
      'An operation that stopped part-way cannot be redone; run it again.',
    );
  }
  const h = await readHead(ctx);
  if (!h.ok) return h;
  if (!isAt(h.value, r.pre)) {
    return undoConflict('head', { expected: r.pre.oid ?? '-', actual: h.value.oid ?? '-' });
  }
  const movedByReset = r.post.ref === r.target.ref ? r.target.ref : undefined;
  const others = r.refs.filter((c) => c.ref !== movedByReset);
  const check = await expectRefs(ctx, others, 'before');
  if (!check.ok) return check;
  const target = r.target.ref;
  if (target !== null && r.pre.ref !== target && r.post.ref === target) {
    // HEAD ends on the target branch (a range rebase): move it as a plain ref while it is not
    // checked out, then check it out; a refused checkout moves the refs back.
    const moved = { ref: target, before: r.target.before, after: r.post.oid };
    const refs = await applyRefChanges(ctx, [moved, ...others], 'redo', 'git-averse: redo');
    if (!refs.ok) return refs;
    const to = await checkoutRecord(ctx, r.post);
    if (!to.ok) {
      const back = await applyRefChanges(ctx, [moved, ...others], 'undo', 'git-averse: redo');
      if (!back.ok) ctx.logger.warn('redo: refs could not be put back', { code: back.error.code });
      return to;
    }
    return ok(undefined);
  }
  let resetFrom: string | undefined;
  if (movedByReset !== undefined) {
    if (r.post.oid !== null && r.post.oid !== r.target.before) {
      const reset = await resetKeep(ctx, r.post.oid);
      if (!reset.ok) return reset;
      resetFrom = h.value.oid;
    }
  }
  const refs = await applyRefChanges(ctx, others, 'redo', 'git-averse: redo');
  if (!refs.ok) {
    await resetBack(ctx, resetFrom, 'redo');
    return refs;
  }
  return checkoutRecord(ctx, r.post);
}

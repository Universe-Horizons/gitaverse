/**
 * Building blocks of the custom undo/redo steps of the local commands: compare-and-swap checks,
 * putting HEAD back, restoring the index and the worktree from a snapshot, and rewriting the
 * stash list so entries come back at their old positions with their old object ids.
 */
import {
  parseOid,
  parseRefName,
  parseRevspec,
  type HeadState,
  type Oid,
  type RefName,
} from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type { CommandContext, RepoSnapshot } from '../../commands/index.js';

import { localFail, opts, readHead, stashList, undoConflict } from './support.js';

/** Snapshot warnings meaning the discarded worktree data was not captured. */
const missingBackupCodes: ReadonlySet<string> = new Set([
  'undo.backupTooLarge',
  'undo.backupUnavailable',
]);

/**
 * Refuses (before anything changes) when the snapshot's backup was requested but not taken:
 * restoring the worktree would then lose the files the backup should have held.
 */
export function checkBackup(snap: RepoSnapshot): AsyncResult<void> {
  if (snap.warnings.some((w) => missingBackupCodes.has(w.code))) {
    return Promise.resolve(
      localFail(
        'PreconditionFailed',
        'undo.noBackup',
        'The worktree changes were not backed up, so this cannot be undone safely.',
      ),
    );
  }
  return Promise.resolve(ok(undefined));
}

/** HEAD as recorded by a result: branch (`ref`) or detached, at `oid`. */
export interface ExpectedHead {
  readonly ref?: string | undefined;
  readonly oid: string;
}

/** `UndoConflict` unless HEAD is at `expected` (same branch, same commit). */
export async function expectHead(
  ctx: CommandContext,
  expected: ExpectedHead,
): AsyncResult<HeadState> {
  const h = await readHead(ctx);
  if (!h.ok) return h;
  const sameRef =
    expected.ref === undefined ? h.value.kind === 'detached' : h.value.ref === expected.ref;
  if (!sameRef || h.value.oid !== expected.oid) {
    return undoConflict('head', { expected: expected.oid, actual: h.value.oid ?? '-' });
  }
  return ok(h.value);
}

/** `UndoConflict` unless HEAD is exactly the snapshot's HEAD. */
export async function expectSnapshotHead(
  ctx: CommandContext,
  snap: RepoSnapshot,
): AsyncResult<HeadState> {
  const h = await readHead(ctx);
  if (!h.ok) return h;
  const want = snap.head;
  const same =
    h.value.kind === want.kind &&
    (want.kind === 'detached'
      ? h.value.oid === want.oid
      : h.value.ref === want.ref && h.value.oid === want.oid);
  if (!same) return undoConflict('head', { expected: want.oid ?? want.ref ?? '-' });
  return ok(h.value);
}

/**
 * Moves the commit HEAD points at from `from` back to `to` without touching index or worktree:
 * the branch with compare-and-swap, or a detached HEAD (`update-ref HEAD` with `from` expected).
 */
export async function moveHeadCommit(
  ctx: CommandContext,
  head: HeadState,
  from: Oid,
  to: Oid,
  reason: string,
): AsyncResult<void> {
  const repo = ctx.session.info;
  const target: RefName | 'HEAD' =
    head.kind === 'detached' || head.ref === undefined ? 'HEAD' : head.ref;
  const r = await ctx.engine.refUpdate.update(repo, target, to, from, reason, opts(ctx));
  if (!r.ok && r.error.code === 'PreconditionFailed') return undoConflict('ref', { ref: target });
  return r;
}

/** Reads the snapshot's index tree into the index (when it was captured). */
export async function restoreIndex(ctx: CommandContext, snap: RepoSnapshot): AsyncResult<void> {
  if (!snap.indexCaptured || snap.indexTree === undefined) return ok(undefined);
  return ctx.engine.refUpdate.readTree(
    ctx.session.info,
    snap.indexTree,
    { reset: true },
    opts(ctx),
  );
}

/**
 * Brings the worktree files under `scope` back to the snapshot, once HEAD and the index are
 * back: files that were dirty then come from the backup commit; any other file that differs
 * from the index now is restored from the index, and untracked files that are not in the backup
 * (so did not exist then) are deleted. Ignored files are never touched. Call {@link checkBackup}
 * first.
 */
export async function restoreWorktree(
  ctx: CommandContext,
  snap: RepoSnapshot,
  scope: readonly Pathspec[],
): AsyncResult<void> {
  const repo = ctx.session.info;
  if (repo.worktree === null || scope.length === 0) return ok(undefined);
  const o = opts(ctx);
  const st = await ctx.engine.status.status(repo, { untracked: 'all', paths: [...scope] }, o);
  if (!st.ok) return st;
  const backedUp = new Set(snap.backupPaths);
  const tracked: Pathspec[] = [];
  const untracked: Pathspec[] = [];
  for (const e of st.value.entries) {
    if (backedUp.has(e.path) || e.conflict !== undefined) continue;
    if (e.modes.worktree === '160000' || e.modes.index === '160000') continue;
    if (e.index === '?') untracked.push({ path: e.path });
    else if (e.index !== '!' && e.worktree !== '.') tracked.push({ path: e.path });
  }
  if (tracked.length > 0) {
    const r = await ctx.engine.workingTree.discard(
      repo,
      tracked,
      { staged: false, worktree: true },
      o,
    );
    if (!r.ok) return r;
  }
  if (untracked.length > 0) {
    const r = await ctx.engine.workingTree.clean(
      repo,
      untracked,
      { directories: false, ignored: false },
      o,
    );
    if (!r.ok) return r;
  }
  if (snap.backup !== undefined && snap.backupPaths.length > 0) {
    const source = parseRevspec(snap.backup);
    if (!source.ok) return source;
    const r = await ctx.engine.workingTree.restore(
      repo,
      source.value,
      snap.backupPaths.map((path) => ({ path })),
      { staged: false, worktree: true },
      o,
    );
    if (!r.ok) return r;
  }
  return ok(undefined);
}

/** A stash entry to keep or re-create: its commit and reflog subject. */
export interface StashSlot {
  readonly oid: string;
  readonly message: string;
}

/** Same commit and same reflog subject (a rename keeps the commit but changes the subject). */
function sameSlot(a: StashSlot | undefined, b: StashSlot | undefined): boolean {
  return a !== undefined && a.oid === b?.oid && a.message === b.message;
}

/**
 * Makes the stash list exactly `desired` (index 0 first): entries above the longest common tail
 * (same commit and message) are dropped and the missing ones stored back bottom-up (`git stash store`), so restored entries
 * keep their object ids and positions. Dropped stash commits stay in the object database, so a
 * failure part-way loses no data (the error names the entries still to store).
 */
export async function rewriteStashList(
  ctx: CommandContext,
  desired: readonly StashSlot[],
): AsyncResult<void> {
  const repo = ctx.session.info;
  const o = opts(ctx);
  const current = await stashList(ctx);
  if (!current.ok) return current;
  const cur = current.value;
  let common = 0;
  while (
    common < cur.length &&
    common < desired.length &&
    sameSlot(cur[cur.length - 1 - common], desired[desired.length - 1 - common])
  ) {
    common++;
  }
  for (let i = 0; i < cur.length - common; i++) {
    const r = await ctx.engine.stash.drop(repo, 0, o);
    if (!r.ok) return r;
  }
  for (let i = desired.length - common - 1; i >= 0; i--) {
    const slot = desired[i];
    if (slot === undefined) continue;
    const oid = parseOid(slot.oid);
    if (!oid.ok) return oid;
    const r = await ctx.engine.stash.store(repo, oid.value, slot.message, o);
    if (!r.ok) {
      return localFail('Io', 'stashRewrite', 'The stash list could not be restored completely.', {
        missing: desired.slice(0, i + 1).map((s) => s.oid),
      });
    }
  }
  return ok(undefined);
}

/** `UndoConflict` unless the ref `name` currently points at `oid` (`null`: does not exist). */
export async function expectRef(
  ctx: CommandContext,
  name: string,
  oid: string | null,
): AsyncResult<RefName> {
  const ref = parseRefName(name);
  if (!ref.ok) return ref;
  const listed = await ctx.engine.refs.list(ctx.session.info, { patterns: [ref.value] }, opts(ctx));
  if (!listed.ok) return listed;
  const have = listed.value.find((r) => r.name === ref.value)?.oid ?? null;
  if (have !== oid)
    return undoConflict('ref', { ref: name, expected: oid ?? '-', actual: have ?? '-' });
  return ok(ref.value);
}

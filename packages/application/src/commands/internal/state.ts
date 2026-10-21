/**
 * Reading the parts of repository state the journal records (HEAD, refs in scope, index tree)
 * and the compare-and-swap transition between two recorded states used by undo and redo.
 */
import {
  parseOid,
  parseRefName,
  parseRevspec,
  type HeadState,
  type Oid,
  type RefName,
} from '@git-averse/domain';
import { err, ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type { CommandContext, RecordedHead, RecordedState } from '../types.js';

import { commandError, fail, internalRefPrefix, isAbort } from './support.js';

/** Which refs a snapshot or a recorded state covers. */
export type RefScope = 'all' | readonly string[];

/** `HeadState` as plain JSON. */
export function recordHead(h: HeadState): RecordedHead {
  return {
    kind: h.kind,
    ...(h.ref === undefined ? {} : { ref: h.ref }),
    ...(h.oid === undefined ? {} : { oid: h.oid }),
  };
}

/** Current HEAD. */
export async function readHead(ctx: CommandContext): AsyncResult<RecordedHead> {
  const h = await ctx.engine.discovery.head(ctx.session.info, { signal: ctx.signal });
  return h.ok ? ok(recordHead(h.value)) : h;
}

/**
 * Current values of the refs in `scope` (`'all'`: every ref the refs port lists; a list: exactly
 * those names, `null` for missing ones). Our own refs (`refs/git-averse/*`, which the port
 * contract already hides) are never part of a state: the undo chain moves with every snapshot
 * and must not be compared or restored.
 */
export async function readRefs(
  ctx: CommandContext,
  scope: RefScope,
): AsyncResult<Record<string, string | null>> {
  const out: Record<string, string | null> = {};
  if (scope !== 'all' && scope.length === 0) return ok(out);
  const listed = await ctx.engine.refs.list(
    ctx.session.info,
    scope === 'all' ? {} : { patterns: [...scope] },
    { signal: ctx.signal },
  );
  if (!listed.ok) return listed;
  if (scope === 'all') {
    for (const r of listed.value) if (!r.name.startsWith(internalRefPrefix)) out[r.name] = r.oid;
    return ok(out);
  }
  for (const name of scope) out[name] = null;
  // for-each-ref patterns also match refs below a name (`refs/heads/a` → `refs/heads/a/b`).
  for (const r of listed.value) if (r.name in out) out[r.name] = r.oid;
  return ok(out);
}

/** `git write-tree` of the current index. */
export async function readIndexTree(ctx: CommandContext): AsyncResult<Oid> {
  return ctx.engine.refUpdate.writeTree(ctx.session.info, {}, { signal: ctx.signal });
}

/** Reads the state covering `scope` (and the index tree when `index`). */
export async function readState(
  ctx: CommandContext,
  scope: RefScope,
  index: boolean,
): AsyncResult<RecordedState> {
  const head = await readHead(ctx);
  if (!head.ok) return head;
  const refs = await readRefs(ctx, scope);
  if (!refs.ok) return refs;
  if (!index) return ok({ head: head.value, refs: refs.value });
  const tree = await readIndexTree(ctx);
  if (!tree.ok) return tree;
  return ok({ head: head.value, refs: refs.value, indexTree: tree.value });
}

function sameHead(a: RecordedHead, b: RecordedHead): boolean {
  if (a.kind !== b.kind) return false;
  return a.kind === 'detached' ? a.oid === b.oid : a.ref === b.ref;
}

function conflict(what: string, details: Readonly<Record<string, string>>): Result<never> {
  return fail(
    'UndoConflict',
    'undo.conflict',
    'The repository changed since the operation; nothing was changed.',
    { ...details, what },
  );
}

interface Differences {
  readonly changed: readonly string[];
  readonly headChanges: boolean;
  readonly indexChanges: boolean;
}

function differences(a: RecordedState, b: RecordedState, index: boolean): Differences {
  const names = [...new Set([...Object.keys(a.refs), ...Object.keys(b.refs)])].sort();
  return {
    changed: names.filter((n) => (a.refs[n] ?? null) !== (b.refs[n] ?? null)),
    headChanges: !sameHead(a.head, b.head),
    indexChanges:
      index &&
      a.indexTree !== undefined &&
      b.indexTree !== undefined &&
      a.indexTree !== b.indexTree,
  };
}

async function verifyDiff(
  ctx: CommandContext,
  expected: RecordedState,
  diff: Differences,
): AsyncResult<RecordedHead | undefined> {
  if (diff.changed.length > 0) {
    const current = await readRefs(ctx, diff.changed);
    if (!current.ok) return current;
    for (const n of diff.changed) {
      const want = expected.refs[n] ?? null;
      const have = current.value[n] ?? null;
      if (want !== have) {
        return conflict('ref', { ref: n, expected: want ?? '-', actual: have ?? '-' });
      }
    }
  }
  let currentHead: RecordedHead | undefined;
  if (diff.headChanges) {
    const h = await readHead(ctx);
    if (!h.ok) return h;
    currentHead = h.value;
    if (!sameHead(h.value, expected.head))
      return conflict('head', { expected: expected.head.kind });
  }
  if (diff.indexChanges) {
    const tree = await readIndexTree(ctx);
    if (!tree.ok) {
      if (isAbort(tree.error)) return tree;
      return conflict('index', { reason: tree.error.code });
    }
    if (tree.value !== expected.indexTree) return conflict('index', {});
  }
  return ok(currentHead);
}

/**
 * Checks that the repository is still in state `expected` for everything that differs between
 * `expected` and `other` (refs, HEAD, and the index tree when `index`).
 *
 * @returns Err with `UndoConflict` naming the first difference.
 */
export async function verifyAt(
  ctx: CommandContext,
  expected: RecordedState,
  other: RecordedState,
  index: boolean,
): AsyncResult<void> {
  const r = await verifyDiff(ctx, expected, differences(expected, other, index));
  return r.ok ? ok(undefined) : r;
}

/** Options of {@link transition}. */
export interface TransitionOptions {
  /** Restore the index tree too (when both states have one). */
  readonly index: boolean;
  /** After the rest: restore these paths in the worktree from this commit (a backup). */
  readonly worktreeFrom?: { readonly commit: Oid; readonly paths: readonly string[] };
  /** Reflog reason. */
  readonly reason: string;
}

/**
 * Moves the repository from state `from` to state `to`, compare-and-swap: every ref, HEAD and
 * index tree that differs between the two must currently equal its `from` value, otherwise
 * `UndoConflict` is returned before anything changes. Ref updates then pass `from` as
 * `expectedOld`, so a change racing with the transition is also refused (never forced).
 *
 * Refs outside both states are untouched. HEAD moves first: a detaching checkout is the one step
 * that can still be refused after the verification (local changes, `UndoConflict`), and then
 * nothing has changed yet. Deletions run before creations so a ref can turn into a directory of
 * refs (`refs/heads/a` → `refs/heads/a/b`) and back.
 */
export async function transition(
  ctx: CommandContext,
  from: RecordedState,
  to: RecordedState,
  opts: TransitionOptions,
): AsyncResult<void> {
  const repo = ctx.session.info;
  const o = { signal: ctx.signal };
  const diff = differences(from, to, opts.index);
  const { changed, headChanges, indexChanges } = diff;

  // 1. Verify everything first.
  const verified = await verifyDiff(ctx, from, diff);
  if (!verified.ok) return verified;
  const currentHead = verified.value;

  // 2. Apply: HEAD, then ref deletions, updates and creations, the index, the worktree files.
  if (headChanges) {
    const r = await moveHead(ctx, currentHead ?? from.head, to.head, opts.reason);
    if (!r.ok) return r;
  }
  const ordered = [
    ...changed.filter((n) => (to.refs[n] ?? null) === null),
    ...changed.filter((n) => (to.refs[n] ?? null) !== null),
  ];
  for (const n of ordered) {
    const name = parseRefName(n);
    if (!name.ok) return name;
    const oldRaw = from.refs[n] ?? null;
    const old = oldRaw === null ? null : parseOid(oldRaw);
    if (old !== null && !old.ok) return old;
    const newRaw = to.refs[n] ?? null;
    let r: Result<void>;
    if (newRaw === null) {
      r = await ctx.engine.refUpdate.delete(repo, name.value, old?.value, o);
    } else {
      const next = parseOid(newRaw);
      if (!next.ok) return next;
      r = await ctx.engine.refUpdate.update(
        repo,
        name.value,
        next.value,
        old === null ? null : old.value,
        opts.reason,
        o,
      );
    }
    if (!r.ok) {
      return r.error.code === 'PreconditionFailed' ? conflict('ref', { ref: n }) : r;
    }
  }
  if (indexChanges && to.indexTree !== undefined) {
    const tree = parseOid(to.indexTree);
    if (!tree.ok) return tree;
    const r = await ctx.engine.refUpdate.readTree(repo, tree.value, { reset: true }, o);
    if (!r.ok) return r;
  }
  if (opts.worktreeFrom !== undefined && opts.worktreeFrom.paths.length > 0) {
    const rev = parseRevspec(opts.worktreeFrom.commit);
    if (!rev.ok) return rev;
    const paths: Pathspec[] = opts.worktreeFrom.paths.map((p) => ({ path: p }));
    const r = await ctx.engine.workingTree.restore(
      repo,
      rev.value,
      paths,
      { staged: false, worktree: true },
      o,
    );
    if (!r.ok) return r;
  }
  return ok(undefined);
}

/**
 * Points HEAD at `to`: `symbolic-ref` for a branch (also unborn); for a detached HEAD,
 * `update-ref HEAD` when HEAD is already detached, otherwise a detaching checkout (the only
 * port operation that detaches a symbolic HEAD).
 */
async function moveHead(
  ctx: CommandContext,
  current: RecordedHead,
  to: RecordedHead,
  reason: string,
): AsyncResult<void> {
  const repo = ctx.session.info;
  const o = { signal: ctx.signal };
  if (to.kind !== 'detached') {
    if (to.ref === undefined) {
      return fail('PreconditionFailed', 'undo.headUnknown', 'The recorded HEAD has no branch.');
    }
    const ref: Result<RefName> = parseRefName(to.ref);
    if (!ref.ok) return ref;
    return ctx.engine.refUpdate.symbolicUpdate(repo, 'HEAD', ref.value, o);
  }
  if (to.oid === undefined) {
    return fail('PreconditionFailed', 'undo.headUnknown', 'The recorded HEAD has no commit.');
  }
  const oid = parseOid(to.oid);
  if (!oid.ok) return oid;
  if (current.kind === 'detached' && current.oid !== undefined) {
    const old = parseOid(current.oid);
    if (!old.ok) return old;
    const r = await ctx.engine.refUpdate.update(repo, 'HEAD', oid.value, old.value, reason, o);
    return r.ok || r.error.code !== 'PreconditionFailed' ? r : conflict('head', {});
  }
  const rev = parseRevspec(oid.value);
  if (!rev.ok) return rev;
  const r = await ctx.engine.branch.checkout(repo, { target: rev.value, detach: true }, o);
  if (r.ok) return ok(undefined);
  return r.error.code === 'WouldOverwrite'
    ? err(
        commandError('UndoConflict', 'undo.wouldOverwrite', 'Local changes block restoring HEAD.'),
      )
    : r;
}

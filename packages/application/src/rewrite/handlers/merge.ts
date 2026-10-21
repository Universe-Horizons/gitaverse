/**
 * Merging (F-085, F-086, F-099): `merge` (fast-forward policy, message, unrelated histories),
 * `merge.fastForward` (any local branch, checked out or not) and `merge.squash` (stage only).
 */
import { z } from 'zod';

import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import { applyRefChanges } from '../internal/refs.js';
import {
  branchRef,
  bornHead,
  headRecord,
  message,
  messageSchema,
  must,
  needWorktree,
  opts,
  readHead,
  refNameSchema,
  resolveCommit,
  rev,
  revSchema,
  rewriteFail,
  shortRef,
  undoConflict,
} from '../internal/support.js';
import { redoOutcome, undoOutcome, type ConclusionEvidence } from '../internal/undo.js';
import type {
  FastForwardParams,
  MergeParams,
  RewriteHandler,
  RewriteOutcome,
  SquashMergeParams,
} from '../types.js';

import {
  before,
  indexTreeOrNull,
  movingAreas,
  outcome,
  portsFor,
  type RewriteHandlerDeps,
} from './common.js';

const mergeSchema = z.object({
  source: revSchema,
  ff: z.enum(['auto', 'only', 'no']).default('auto'),
  message: messageSchema.optional(),
  allowUnrelatedHistories: z.boolean().default(false),
  noVerify: z.boolean().default(false),
});

/** Areas a merge changes. */
const mergeAreas = movingAreas;

/** A concluded merge: HEAD is a merge whose first parent is the old tip. */
export const mergeConcluded: ConclusionEvidence = async (ctx, head, r) => {
  const c = await ctx.engine.log.commit(ctx.session.info, head.oid, opts(ctx));
  if (!c.ok) return c;
  return ok(c.value.parents.length >= 2 && c.value.parents[0] === r.target.before);
};

/** Fast-forwards and squash merges never stop part-way; nothing concludes them later. */
const neverConcluded: ConclusionEvidence = () => Promise.resolve(ok(false));

async function undoMoving(
  ctx: CommandContext,
  r: RewriteOutcome,
  evidence: ConclusionEvidence,
): AsyncResult<void> {
  return undoOutcome(ctx, r, evidence);
}

async function redoMoving(ctx: CommandContext, r: RewriteOutcome): AsyncResult<RewriteOutcome> {
  const done = await redoOutcome(ctx, r);
  return done.ok ? ok(r) : done;
}

/** The `merge` handler (F-085). */
export function mergeHandler(deps: RewriteHandlerDeps): RewriteHandler<'merge'> {
  return {
    type: 'merge',
    kind: 'rewrite',
    undoable: true,
    cancellable: 'queued-only',
    schema: mergeSchema,
    describe: (p: MergeParams) =>
      message('merge.describe', `Merge ${p.source}`, { source: p.source }),
    touches: () => mergeAreas,
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const head = await bornHead(ctx);
      if (!head.ok) return head;
      const source = await resolveCommit(ctx, p.source);
      return source.ok ? ok([]) : source;
    },
    async execute(ctx, p) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const b = await before(ctx);
      if (!b.ok) return b;
      const r = await ports.value.merge.merge(
        ctx.session.info,
        {
          source: rev(p.source),
          ff: p.ff,
          ...(p.message === undefined ? {} : { message: p.message }),
          allowUnrelatedHistories: p.allowUnrelatedHistories,
          noVerify: p.noVerify,
        },
        opts(ctx),
      );
      if (!r.ok) return r;
      return outcome(ctx, b.value, r.value);
    },
    undo: (ctx, _p, _snap, r) => undoMoving(ctx, r, mergeConcluded),
    redo: (ctx, _p, _snap, r) => redoMoving(ctx, r),
  };
}

const fastForwardSchema = z.object({
  branch: refNameSchema(branchRef).optional(),
  target: revSchema,
});

/** The branch a fast-forward moves: the given one, else the checked-out one. */
async function fastForwardBranch(ctx: CommandContext, p: FastForwardParams) {
  if (p.branch !== undefined) return ok(must(branchRef(p.branch)));
  const head = await readHead(ctx);
  if (!head.ok) return head;
  if (head.value.kind !== 'branch' || head.value.ref === undefined) {
    return rewriteFail('DetachedHead', 'fastForward.detached', 'HEAD is not on a branch.');
  }
  return ok(head.value.ref);
}

/**
 * The `merge.fastForward` handler (F-086): moves a local branch to a descendant. The checked-out
 * branch moves with `merge --ff-only` (index and worktree follow); another branch moves with a
 * compare-and-swap ref update, refused while it is checked out in another worktree.
 */
export function fastForwardHandler(deps: RewriteHandlerDeps): RewriteHandler<'merge.fastForward'> {
  return {
    type: 'merge.fastForward',
    kind: 'rewrite',
    undoable: true,
    cancellable: 'queued-only',
    schema: fastForwardSchema,
    describe: (p) =>
      message(
        'fastForward.describe',
        `Fast-forward ${p.branch === undefined ? 'HEAD' : shortRef(p.branch)} to ${p.target}`,
        { branch: p.branch ?? 'HEAD', target: p.target },
      ),
    touches: () => movingAreas,
    refsTouched: (p) => (p.branch === undefined ? 'head' : [must(branchRef(p.branch))]),
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const branch = await fastForwardBranch(ctx, p);
      if (!branch.ok) return branch;
      const head = await readHead(ctx);
      if (!head.ok) return head;
      const onHead = head.value.kind === 'branch' && head.value.ref === branch.value;
      if (onHead) {
        const wt = needWorktree(ctx.session.info);
        if (!wt.ok) return wt;
      }
      const listed = await ctx.engine.refs.list(
        ctx.session.info,
        { patterns: [branch.value] },
        opts(ctx),
      );
      if (!listed.ok) return listed;
      const ref = listed.value.find((r) => r.name === branch.value);
      if (ref === undefined) {
        return rewriteFail('NotFound', 'fastForward.noBranch', 'The branch does not exist.', {
          branch: branch.value,
        });
      }
      if (!onHead && ref.worktreePath !== undefined) {
        return rewriteFail(
          'PreconditionFailed',
          'fastForward.checkedOutElsewhere',
          'The branch is checked out in another worktree; fast-forward it there.',
          { branch: branch.value, worktree: ref.worktreePath },
        );
      }
      const target = await resolveCommit(ctx, p.target);
      if (!target.ok) return target;
      const ancestor = await ctx.engine.log.isAncestor(
        ctx.session.info,
        rev(ref.oid),
        rev(target.value),
        opts(ctx),
      );
      if (!ancestor.ok) return ancestor;
      if (!ancestor.value) {
        return rewriteFail(
          'NonFastForward',
          'fastForward.diverged',
          'The branch is not an ancestor of the target; merge or rebase instead.',
          { branch: branch.value, target: p.target },
        );
      }
      return ok([]);
    },
    async execute(ctx, p) {
      const branch = await fastForwardBranch(ctx, p);
      if (!branch.ok) return branch;
      const target = await resolveCommit(ctx, p.target);
      if (!target.ok) return target;
      const b = await before(ctx);
      if (!b.ok) return b;
      const head = b.value.head;
      if (head.kind === 'branch' && head.ref === branch.value) {
        const ports = portsFor(ctx, deps);
        if (!ports.ok) return ports;
        const r = await ports.value.merge.merge(
          ctx.session.info,
          { source: rev(target.value), ff: 'only' },
          opts(ctx),
        );
        if (!r.ok) return r;
        return outcome(ctx, b.value, r.value);
      }
      const old = b.value.refs.get(branch.value);
      if (old === undefined) {
        return rewriteFail('NotFound', 'fastForward.noBranch', 'The branch does not exist.', {
          branch: branch.value,
        });
      }
      if (old !== target.value) {
        const moved = await applyRefChanges(
          ctx,
          [{ ref: branch.value, before: old, after: target.value }],
          'redo',
          `git-averse: fast-forward ${shortRef(branch.value)}`,
        );
        if (!moved.ok) {
          return moved.error.code === 'UndoConflict'
            ? rewriteFail('Stale', 'fastForward.moved', 'The branch moved meanwhile.')
            : moved;
        }
      }
      return outcome(
        ctx,
        b.value,
        { status: old === target.value ? 'upToDate' : 'fastForward', head: head.oid },
        { ref: branch.value, before: old },
      );
    },
    undo: (ctx, _p, _snap, r) => undoMoving(ctx, r, neverConcluded),
    redo: (ctx, _p, _snap, r) => redoMoving(ctx, r),
  };
}

const squashSchema = z.object({
  source: revSchema,
  allowUnrelatedHistories: z.boolean().default(false),
});

async function squash(
  ctx: CommandContext,
  deps: RewriteHandlerDeps,
  p: SquashMergeParams,
): AsyncResult<RewriteOutcome> {
  const ports = portsFor(ctx, deps);
  if (!ports.ok) return ports;
  const b = await before(ctx);
  if (!b.ok) return b;
  const r = await ports.value.merge.merge(
    ctx.session.info,
    {
      source: rev(p.source),
      ff: 'auto',
      squash: true,
      allowUnrelatedHistories: p.allowUnrelatedHistories,
    },
    opts(ctx),
  );
  if (!r.ok) return r;
  const index = await indexTreeOrNull(ctx);
  if (!index.ok) return index;
  return outcome(ctx, b.value, r.value, undefined, { staged: { index: index.value } });
}

/**
 * The `merge.squash` handler (F-099): stages the changes of the source without committing (the
 * user writes one commit). Undo puts the index and the changed files back; redo stages again.
 */
export function squashMergeHandler(deps: RewriteHandlerDeps): RewriteHandler<'merge.squash'> {
  return {
    type: 'merge.squash',
    kind: 'rewrite',
    undoable: true,
    cancellable: 'queued-only',
    schema: squashSchema,
    describe: (p) => message('squash.describe', `Squash merge ${p.source}`, { source: p.source }),
    touches: () => movingAreas,
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const head = await bornHead(ctx);
      if (!head.ok) return head;
      const source = await resolveCommit(ctx, p.source);
      return source.ok ? ok([]) : source;
    },
    execute: (ctx, p) => squash(ctx, deps, p),
    undo: (ctx, _p, _snap, r) => undoMoving(ctx, r, neverConcluded),
    async redo(ctx, p, _snap, r) {
      const head = await readHead(ctx);
      if (!head.ok) return head;
      const at = headRecord(head.value);
      if (at.ref !== r.pre.ref || at.oid !== r.pre.oid) return undoConflict('head');
      if (r.indexBefore !== null) {
        const now = await indexTreeOrNull(ctx);
        if (!now.ok) return now;
        if (now.value !== r.indexBefore) return undoConflict('index');
      }
      return squash(ctx, deps, p);
    },
  };
}

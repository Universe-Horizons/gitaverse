/**
 * History safety commands (F-062, F-063): reset with the four modes (Strategy: soft / mixed /
 * hard / keep) and revert (merges with a mainline parent). Reset warns before dropping published
 * commits from a branch.
 */
import { z } from 'zod';

import { parseOid, type Oid } from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, RepoSnapshot } from '../../commands/index.js';
import { PublishedStateService } from '../../queries/index.js';
import { publishedWarnings } from '../internal/published.js';
import {
  bornHead,
  message,
  must,
  oidSchema,
  opts,
  resolveCommit,
  rev,
  revSchema,
  undoConflict,
} from '../internal/support.js';
import {
  checkBackup,
  expectHead,
  expectSnapshotHead,
  moveHeadCommit,
  restoreIndex,
  restoreWorktree,
} from '../internal/undo.js';
import type { LocalResetMode, ResetParams, RevertParams } from '../types.js';

import type { LocalHandlerDeps } from './deps.js';
import type { LocalHandler } from './handler.js';

const resetSchema = z.object({
  target: revSchema,
  mode: z.enum(['soft', 'mixed', 'hard', 'keep']).default('mixed'),
});

/** Whether a reset mode changes worktree files. */
function changesWorktree(mode: LocalResetMode): boolean {
  return mode === 'hard' || mode === 'keep';
}

/**
 * Puts HEAD (branch or detached) back from `from` to the snapshot's commit, then the index and,
 * when `worktree`, the files (compare-and-swap on HEAD; nothing changes on a mismatch).
 */
async function undoHeadMove(
  ctx: CommandContext,
  snap: RepoSnapshot,
  from: string,
  worktree: boolean,
): AsyncResult<void> {
  if (snap.head.oid === undefined) return undoConflict('head');
  if (worktree) {
    const b = await checkBackup(snap);
    if (!b.ok) return b;
  }
  const head = await expectHead(ctx, {
    ...(snap.head.kind === 'detached' || snap.head.ref === undefined ? {} : { ref: snap.head.ref }),
    oid: from,
  });
  if (!head.ok) return head;
  const moved = await moveHeadCommit(
    ctx,
    head.value,
    must(parseOid(from)),
    snap.head.oid,
    'git-averse: undo',
  );
  if (!moved.ok) return moved;
  const i = await restoreIndex(ctx, snap);
  if (!i.ok) return i;
  return worktree ? restoreWorktree(ctx, snap, [{ path: '.' }]) : ok(undefined);
}

/** Most dropped commits read to find the oldest ones (beyond it only the last read counts). */
const droppedScanLimit = 20_000;

/**
 * The oldest commits a reset from `head` to `target` drops (`target..head` commits none of
 * whose parents is dropped). Published state is closed under ancestry, so checking these and
 * HEAD finds any published commit the reset drops, also below unpublished local commits.
 * A failing listing is not fatal (HEAD alone is checked); cancellation is returned.
 */
async function oldestDropped(ctx: CommandContext, target: Oid, head: Oid): AsyncResult<Oid[]> {
  const stream = ctx.engine.log.search(
    ctx.session.info,
    { refs: [rev(`${target}..${head}`)], limit: droppedScanLimit + 1 },
    opts(ctx),
  );
  const parents = new Map<Oid, readonly Oid[]>();
  let last: Oid | undefined;
  for await (const c of stream) {
    last = c.oid;
    if (parents.size >= droppedScanLimit) {
      stream.cancel();
      break;
    }
    parents.set(c.oid, c.parents);
  }
  const done = await stream.completion;
  if (!done.ok && parents.size < droppedScanLimit) {
    if (done.error.code === 'Cancelled' || done.error.code === 'Timeout') return done;
    ctx.logger.debug('dropped-commit listing failed', { code: done.error.code });
    return ok([]);
  }
  if (ctx.signal.aborted) return err(AppError.cancelled());
  const oldest = [...parents]
    .filter(([, ps]) => ps.every((p) => !parents.has(p)))
    .map(([oid]) => oid);
  if (parents.size >= droppedScanLimit && last !== undefined) oldest.push(last);
  return ok(oldest);
}

/** The `reset` handler. */
export function resetHandler(deps: LocalHandlerDeps): LocalHandler<'reset'> {
  const published = deps.published ?? new PublishedStateService();
  return {
    type: 'reset',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema: resetSchema,
    describe: (p: ResetParams) =>
      message('reset.describe', `Reset (${p.mode}) to ${p.target}`, {
        mode: p.mode,
        target: p.target,
      }),
    touches: (p) =>
      p.mode === 'soft'
        ? ['head', 'refs']
        : changesWorktree(p.mode)
          ? ['head', 'refs', 'index', 'worktree']
          : ['head', 'refs', 'index'],
    refsTouched: () => 'head',
    discardsWorktree: (p) => (changesWorktree(p.mode) ? [{ path: '.' }] : false),
    async preconditions(ctx, p) {
      const head = await bornHead(ctx);
      if (!head.ok) return head;
      const target = await resolveCommit(ctx, p.target);
      if (!target.ok) return target;
      if (target.value === head.value.oid) return ok([]);
      const forward = await ctx.engine.log.isAncestor(
        ctx.session.info,
        rev(head.value.oid),
        rev(target.value),
        opts(ctx),
      );
      if (!forward.ok) return forward;
      if (forward.value) return ok([]);
      const dropped = await oldestDropped(ctx, target.value, head.value.oid);
      if (!dropped.ok) return dropped;
      return publishedWarnings(
        ctx,
        published,
        [head.value.oid, ...dropped.value],
        'reset.dropsPublished',
        'The reset drops commits that were already pushed; others may have them.',
      );
    },
    async execute(ctx, p) {
      const head = await bornHead(ctx);
      if (!head.ok) return head;
      const target = await resolveCommit(ctx, p.target);
      if (!target.ok) return target;
      const r = await ctx.engine.reset.reset(
        ctx.session.info,
        { target: rev(target.value), mode: p.mode },
        opts(ctx),
      );
      return r.ok ? ok({ from: head.value.oid, to: target.value }) : r;
    },
    // Redo is the pipeline's: soft/mixed restore the recorded state, hard/keep run again.
    undo: (ctx, p, snap, r) => undoHeadMove(ctx, snap, r.to, changesWorktree(p.mode)),
  };
}

const revertSchema = z.object({
  oids: z.array(oidSchema).min(1).max(10_000),
  noCommit: z.boolean().default(false),
  mainline: z.number().int().min(1).max(64).optional(),
});

function revertOptions(p: RevertParams) {
  return {
    oids: p.oids.map((o) => must(parseOid(o))),
    noCommit: p.noCommit,
    ...(p.mainline === undefined ? {} : { mainline: p.mainline }),
  };
}

/**
 * `revert` (F-063): one commit or several; merges need `mainline`. Undo puts HEAD back and
 * restores index and worktree; redo reverts again and keeps the original revert commits.
 */
export const revertHandler: LocalHandler<'revert'> = {
  type: 'revert',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: revertSchema,
  describe: (p) =>
    p.oids.length === 1
      ? message('revert.describe', `Revert ${(p.oids[0] ?? '').slice(0, 7)}`, {
          oid: p.oids[0] ?? '',
        })
      : message('revert.describeMany', `Revert ${String(p.oids.length)} commits`, {
          count: p.oids.length,
        }),
  touches: () => ['head', 'refs', 'index', 'worktree', 'opState'],
  refsTouched: () => 'head',
  discardsWorktree: () => [{ path: '.' }],
  async preconditions(ctx) {
    const head = await bornHead(ctx);
    return head.ok ? ok([]) : head;
  },
  async execute(ctx, p) {
    const r = await ctx.engine.revert.revert(ctx.session.info, revertOptions(p), opts(ctx));
    if (!r.ok) return r;
    const head = await bornHead(ctx);
    return head.ok ? ok({ head: head.value.oid }) : head;
  },
  undo: (ctx, _p, snap, r) => undoHeadMove(ctx, snap, r.head, true),
  async redo(ctx, p, snap, r) {
    const head = await expectSnapshotHead(ctx, snap);
    if (!head.ok) return head;
    const again = await ctx.engine.revert.revert(ctx.session.info, revertOptions(p), opts(ctx));
    if (!again.ok) return again;
    if (p.noCommit) return ok(r);
    const now = await bornHead(ctx);
    if (!now.ok) return now;
    if (now.value.oid === r.head) return ok(r);
    // Same parent and changes, other timestamps: keep the commit the journal recorded.
    const recorded: Oid = must(parseOid(r.head));
    const kept = await moveHeadCommit(
      ctx,
      now.value,
      now.value.oid,
      recorded,
      'git-averse: redo revert',
    );
    return kept.ok ? ok(r) : kept;
  },
};

/** Cherry-picking one or several commits (F-089, F-096). */
import { z } from 'zod';

import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import { rangeCommits } from '../internal/history.js';
import {
  bornHead,
  headRecord,
  message,
  needWorktree,
  oidOf,
  oidSchema,
  opts,
  readHead,
  rev,
  undoConflict,
} from '../internal/support.js';
import { redoOutcome, undoOutcome, type ConclusionEvidence } from '../internal/undo.js';
import type { CherryPickParams, CherryPickResult, RewriteHandler } from '../types.js';

import {
  before,
  indexTreeOrNull,
  movingAreas,
  outcome,
  portsFor,
  type RewriteHandlerDeps,
} from './common.js';

const cherryPickSchema = z.object({
  oids: z.array(oidSchema).min(1).max(10_000),
  mainline: z.number().int().min(1).max(64).optional(),
  noCommit: z.boolean().default(false),
  recordOrigin: z.boolean().default(false),
  allowEmpty: z.boolean().default(false),
  keepRedundant: z.boolean().default(false),
});

/**
 * A stopped cherry-pick was continued to its end: the old tip is an ancestor of HEAD, at most as
 * many commits back as were picked.
 */
export const cherryPickConcluded: ConclusionEvidence = async (ctx, head, r) => {
  const picked = 'picked' in r && typeof r.picked === 'number' ? r.picked : 0;
  const ancestor = await ctx.engine.log.isAncestor(
    ctx.session.info,
    rev(r.target.before),
    rev(head.oid),
    opts(ctx),
  );
  if (!ancestor.ok) return ancestor;
  if (!ancestor.value) return ok(false);
  const range = await rangeCommits(
    ctx.engine.log,
    ctx.session.info,
    rev(`${r.target.before}..${head.oid}`),
    picked,
    opts(ctx),
  );
  if (!range.ok) return range;
  return ok(!range.value.truncated);
};

async function pick(
  ctx: CommandContext,
  deps: RewriteHandlerDeps,
  p: CherryPickParams,
): AsyncResult<CherryPickResult> {
  const ports = portsFor(ctx, deps);
  if (!ports.ok) return ports;
  const b = await before(ctx);
  if (!b.ok) return b;
  const r = await ports.value.cherryPick.pick(
    ctx.session.info,
    {
      oids: p.oids.map(oidOf),
      ...(p.mainline === undefined ? {} : { mainline: p.mainline }),
      noCommit: p.noCommit,
      recordOrigin: p.recordOrigin,
      allowEmpty: p.allowEmpty,
      keepRedundant: p.keepRedundant,
    },
    opts(ctx),
  );
  if (!r.ok) return r;
  let extra = {};
  if (p.noCommit) {
    const index = await indexTreeOrNull(ctx);
    if (!index.ok) return index;
    extra = { staged: { index: index.value } };
  }
  const out = await outcome(ctx, b.value, r.value, undefined, extra);
  if (!out.ok) return out;
  return ok({ ...out.value, picked: p.oids.length });
}

/** The `cherryPick` handler. */
export function cherryPickHandler(deps: RewriteHandlerDeps): RewriteHandler<'cherryPick'> {
  return {
    type: 'cherryPick',
    kind: 'rewrite',
    undoable: true,
    cancellable: 'queued-only',
    schema: cherryPickSchema,
    describe: (p) =>
      p.oids.length === 1
        ? message('cherryPick.describe', `Cherry-pick ${(p.oids[0] ?? '').slice(0, 7)}`, {
            oid: p.oids[0] ?? '',
          })
        : message('cherryPick.describeMany', `Cherry-pick ${String(p.oids.length)} commits`, {
            count: p.oids.length,
          }),
    touches: () => movingAreas,
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    async preconditions(ctx) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const head = await bornHead(ctx);
      return head.ok ? ok([]) : head;
    },
    execute: (ctx, p) => pick(ctx, deps, p),
    undo: (ctx, _p, _snap, r) => undoOutcome(ctx, r, cherryPickConcluded),
    async redo(ctx, p, _snap, r) {
      if (r.staged !== undefined) {
        // Only staged: pick again onto the same state (HEAD and index as before the command).
        const head = await readHead(ctx);
        if (!head.ok) return head;
        const at = headRecord(head.value);
        if (at.ref !== r.pre.ref || at.oid !== r.pre.oid) return undoConflict('head');
        if (r.indexBefore !== null) {
          const now = await indexTreeOrNull(ctx);
          if (!now.ok) return now;
          if (now.value !== r.indexBefore) return undoConflict('index');
        }
        return pick(ctx, deps, p);
      }
      const done = await redoOutcome(ctx, r);
      return done.ok ? ok(r) : done;
    },
  };
}

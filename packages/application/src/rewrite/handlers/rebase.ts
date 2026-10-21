/**
 * Rebasing (F-087, F-088, F-095, F-100): plain and interactive rebases onto a branch or a
 * commit, of a range, down to the root, with `--rebase-merges`, autostash and `--update-refs`.
 */
import { z } from 'zod';

import { parseOid, parseRefName, type Oid, type RefName, type Revspec } from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandContext, Warning } from '../../commands/index.js';
import { PublishedStateService } from '../../queries/index.js';
import { publishedWarning, rangeCommits, rootsOf } from '../internal/history.js';
import {
  branchRef,
  bornHead,
  message,
  messageSchema,
  must,
  needWorktree,
  oidSchema,
  opts,
  refNameSchema,
  rev,
  revSchema,
  rewriteFail,
  shortRef,
} from '../internal/support.js';
import { redoOutcome, undoOutcome, type ConclusionEvidence } from '../internal/undo.js';
import { RebasePlan } from '../plan.js';
import type { RebaseStartOptions, RebaseTodoItem } from '../ports.js';
import type { PlanEntry, RebaseParams, RewriteHandler } from '../types.js';

import { before, movingAreas, outcome, portsFor, type RewriteHandlerDeps } from './common.js';

const labelSchema = z.string().min(1).max(1024);

/** Zod schema of one plan entry (JSON form). */
export const planEntrySchema: z.ZodType<PlanEntry, z.ZodTypeDef, unknown> = z.union([
  z.object({
    action: z.enum(['pick', 'reword', 'edit', 'squash', 'fixup', 'drop']),
    oid: oidSchema,
    subject: z.string().max(4096).optional(),
    message: messageSchema.optional(),
    fixupMessage: z.enum(['discard', 'use']).optional(),
  }),
  z.object({ action: z.literal('exec'), command: z.string().min(1).max(8192) }),
  z.object({ action: z.literal('break') }),
  z.object({ action: z.enum(['label', 'reset']), label: labelSchema }),
  z.object({
    action: z.literal('merge'),
    heads: z.array(labelSchema).min(1).max(64),
    original: oidSchema.optional(),
    message: messageSchema.optional(),
  }),
  z.object({ action: z.literal('update-ref'), ref: z.string().min(1).max(1024) }),
]);

const rebaseSchema = z
  .object({
    upstream: revSchema.optional(),
    onto: revSchema.optional(),
    from: revSchema.optional(),
    to: refNameSchema(branchRef).optional(),
    root: z.boolean().default(false),
    plan: z.array(planEntrySchema).min(1).max(100_000).optional(),
    rebaseMerges: z.union([z.boolean(), z.literal('rebase-cousins')]).default(false),
    autostash: z.boolean().optional(),
    updateRefs: z.boolean().default(false),
  })
  .superRefine((p, ctx) => {
    if (p.root && (p.upstream !== undefined || p.from !== undefined || p.to !== undefined)) {
      ctx.addIssue({ code: 'custom', message: '`root` excludes `upstream`, `from` and `to`' });
    }
    if (!p.root && p.upstream === undefined && p.from === undefined) {
      ctx.addIssue({ code: 'custom', message: 'one of `upstream`, `from` or `root` is required' });
    }
    if (p.from !== undefined && p.upstream === undefined && p.onto === undefined) {
      ctx.addIssue({ code: 'custom', message: '`from` needs `onto` or `upstream`' });
    }
  });

/** The port's todo items of a validated plan. */
export function todoItems(entries: readonly PlanEntry[]): Result<RebaseTodoItem[]> {
  const out: RebaseTodoItem[] = [];
  for (const e of entries) {
    if ('oid' in e) {
      const oid = parseOid(e.oid);
      if (!oid.ok) return oid;
      out.push({
        action: e.action,
        oid: oid.value,
        ...(e.subject === undefined ? {} : { subject: e.subject }),
        ...(e.message === undefined ? {} : { message: e.message }),
        ...(e.fixupMessage === undefined ? {} : { fixupMessage: e.fixupMessage }),
      });
      continue;
    }
    switch (e.action) {
      case 'merge': {
        let original: Oid | undefined;
        if (e.original !== undefined) {
          const parsed = parseOid(e.original);
          if (!parsed.ok) return parsed;
          original = parsed.value;
        }
        out.push({
          action: 'merge',
          heads: [...e.heads],
          ...(original === undefined ? {} : { original }),
          ...(e.message === undefined ? {} : { message: e.message }),
        });
        break;
      }
      case 'update-ref': {
        const ref = parseRefName(e.ref);
        if (!ref.ok) return ref;
        out.push({ action: 'update-ref', ref: ref.value });
        break;
      }
      case 'exec':
      case 'break':
      case 'label':
      case 'reset':
        out.push(e);
        break;
    }
  }
  return ok(out);
}

/** The branch a rebase moves: `to`, else HEAD's branch (`null` when detached). */
function targetRef(p: RebaseParams, head: { readonly kind: string; readonly ref?: RefName }) {
  if (p.to !== undefined) return must(branchRef(p.to));
  return head.kind === 'branch' && head.ref !== undefined ? head.ref : null;
}

/** The range the rebase replays, as a revision for the history read. */
function replayedRange(p: RebaseParams, tip: string): Revspec {
  if (p.root === true) return rev(tip);
  const base = p.from ?? p.upstream ?? tip;
  return rev(`${base}..${tip}`);
}

/** `ORIG_HEAD` is still the old tip: the stopped rebase was continued to its end. */
export const rebaseConcluded: ConclusionEvidence = async (ctx, _head, r) => {
  const orig = await ctx.engine.log.revParse(ctx.session.info, rev('ORIG_HEAD'), opts(ctx));
  if (!orig.ok) return orig.error.code === 'UnknownRevision' ? ok(false) : orig;
  return ok(orig.value === r.target.before);
};

/**
 * A stopped `--update-refs` rebase that was continued later: git moved the stacked branches only
 * when it finished, after the result was recorded, so their old values are unknown. Undoing just
 * the target would leave them rewritten; the undo is refused instead (nothing changes).
 */
export const updateRefsNotUndoable: ConclusionEvidence = () =>
  Promise.resolve(
    rewriteFail(
      'PreconditionFailed',
      'undo.updateRefsContinued',
      'A rebase with update-refs that was continued after a stop cannot be undone here.',
    ),
  );

async function rebaseWarnings(
  ctx: CommandContext,
  published: PublishedStateService,
  p: RebaseParams,
): AsyncResult<readonly Warning[]> {
  const tip = p.to ?? 'HEAD';
  const range = await rangeCommits(
    ctx.engine.log,
    ctx.session.info,
    replayedRange(p, tip),
    20_000,
    opts(ctx),
  );
  if (!range.ok) {
    if (range.error.code === 'Cancelled' || range.error.code === 'Timeout') return range;
    ctx.logger.debug('rebase range read failed', { code: range.error.code });
    return ok([]);
  }
  const roots = rootsOf(range.value.commits);
  const oldest = range.value.truncated ? range.value.commits.slice(0, 1).map((c) => c.oid) : roots;
  return publishedWarning(ctx.session, published, oldest, ctx.logger, opts(ctx));
}

/** The `rebase` handler. */
export function rebaseHandler(deps: RewriteHandlerDeps): RewriteHandler<'rebase'> {
  const published = deps.published ?? new PublishedStateService();
  return {
    type: 'rebase',
    kind: 'rewrite',
    undoable: true,
    cancellable: 'queued-only',
    schema: rebaseSchema,
    describe: (p) => {
      const onto = p.onto ?? p.upstream ?? (p.root ? 'root' : '');
      const what = p.to === undefined ? 'HEAD' : shortRef(p.to);
      return p.plan === undefined
        ? message('rebase.describe', `Rebase ${what} onto ${onto}`, { branch: what, onto })
        : message('rebase.describeInteractive', `Interactive rebase of ${what} onto ${onto}`, {
            branch: what,
            onto,
          });
    },
    touches: (p) => (p.autostash === false ? movingAreas : [...movingAreas, 'stash']),
    refsTouched: (p) => (p.to !== undefined || p.updateRefs ? 'all' : 'head'),
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const head = await bornHead(ctx);
      if (!head.ok) return head;
      if (p.plan !== undefined) {
        const valid = RebasePlan.of(p.plan).validate();
        if (!valid.ok) return valid;
      }
      return rebaseWarnings(ctx, published, p);
    },
    async execute(ctx, p) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const b = await before(ctx);
      if (!b.ok) return b;
      const ref = targetRef(p, b.value.head);
      let targetBefore: string = b.value.head.oid;
      if (ref !== null && ref !== b.value.head.ref) {
        const old = b.value.refs.get(ref);
        if (old === undefined) {
          return rewriteFail('NotFound', 'rebase.noBranch', 'The branch does not exist.', {
            branch: ref,
          });
        }
        targetBefore = old;
      }
      let interactive: RebaseTodoItem[] | undefined;
      if (p.plan !== undefined) {
        const items = todoItems(p.plan);
        if (!items.ok) return items;
        interactive = items.value;
      }
      const start: RebaseStartOptions = {
        ...(p.upstream === undefined ? {} : { upstream: rev(p.upstream) }),
        ...(p.onto === undefined ? {} : { onto: rev(p.onto) }),
        ...(p.from === undefined && p.to === undefined
          ? {}
          : {
              range: {
                // The schema requires `upstream` when neither `from` nor `root` is given.
                from: rev(p.from ?? p.upstream ?? 'HEAD'),
                ...(p.to === undefined ? {} : { to: must(branchRef(p.to)) }),
              },
            }),
        ...(interactive === undefined ? {} : { interactive }),
        ...(p.rebaseMerges === false ? {} : { rebaseMerges: p.rebaseMerges }),
        ...(p.root ? { root: true } : {}),
        ...(p.autostash === undefined ? {} : { autostash: p.autostash }),
        ...(p.updateRefs ? { updateRefs: true } : {}),
      };
      const r = await ports.value.rebase.start(ctx.session.info, start, opts(ctx));
      if (!r.ok) return r;
      return outcome(ctx, b.value, r.value, { ref, before: targetBefore });
    },
    undo: (ctx, p, _snap, r) =>
      undoOutcome(ctx, r, p.updateRefs ? updateRefsNotUndoable : rebaseConcluded),
    async redo(ctx, _p, _snap, r) {
      const done = await redoOutcome(ctx, r);
      return done.ok ? ok(r) : done;
    },
  };
}

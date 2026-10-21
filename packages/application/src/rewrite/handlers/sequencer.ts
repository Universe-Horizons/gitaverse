/**
 * Continuing, skipping and aborting the operation in progress (F-087, F-090). These commands
 * are not journaled: the operation's own journal entry is what undo reverts (an abort restores
 * the state before the operation; a continued operation is undone through that entry).
 */
import { z } from 'zod';

import type { RepositoryOperationState } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, OperationKind, Warning } from '../../commands/index.js';
import {
  conflictSummary,
  message,
  needWorktree,
  opts,
  readHead,
  rewriteFail,
} from '../internal/support.js';
import type { SequenceOutcome } from '../ports.js';
import type {
  RewriteCommandKind,
  RewriteHandler,
  SequenceResult,
  SequencerParams,
} from '../types.js';

import { portsFor, type RewriteHandlerDeps } from './common.js';

const sequencerSchema = z.object({
  expect: z.enum(['merge', 'rebase', 'cherryPick', 'revert', 'bisect']).optional(),
});

const sequencerAreas = ['head', 'refs', 'index', 'worktree', 'opState', 'stash'] as const;

/** Every operation a sequencer command may run during. */
const during: readonly OperationKind[] = ['merge', 'rebase', 'cherryPick', 'revert'];

/** The operation in progress, checked against `expect` (`Stale` when it changed). */
async function current(
  ctx: CommandContext,
  p: SequencerParams,
): AsyncResult<RepositoryOperationState> {
  const state = await ctx.engine.discovery.operationState(ctx.session.info, opts(ctx));
  if (!state.ok) return state;
  if (state.value.kind === 'none') {
    return rewriteFail(
      'PreconditionFailed',
      'sequencer.noOperation',
      'No operation is in progress.',
    );
  }
  if (p.expect !== undefined && state.value.kind !== p.expect) {
    return rewriteFail(
      'Stale',
      'sequencer.otherOperation',
      'Another operation is in progress than the one shown.',
      { expected: p.expect, actual: state.value.kind },
    );
  }
  return ok(state.value);
}

async function check(ctx: CommandContext, p: SequencerParams): AsyncResult<readonly Warning[]> {
  const wt = needWorktree(ctx.session.info);
  if (!wt.ok) return wt;
  const state = await current(ctx, p);
  if (!state.ok) return state;
  if (state.value.kind === 'bisect') {
    return rewriteFail(
      'PreconditionFailed',
      'sequencer.bisect',
      'A bisect cannot be continued, skipped or aborted here.',
    );
  }
  return ok([]);
}

/** The JSON form of a sequence outcome. */
export function sequenceResult(out: SequenceOutcome): SequenceResult {
  if (out.status !== 'stopped') return { status: out.status, conflicts: [], head: out.head };
  return {
    status: 'stopped',
    reason: out.reason,
    operation: out.operation.kind,
    conflicts: out.conflicts.map(conflictSummary),
    head: out.head,
  };
}

function stepHandler(
  type: Extract<RewriteCommandKind, 'rewrite.continue' | 'rewrite.skip'>,
  deps: RewriteHandlerDeps,
): RewriteHandler<typeof type> {
  const verb = type === 'rewrite.continue' ? 'Continue' : 'Skip';
  return {
    type,
    kind: 'rewrite',
    undoable: false,
    cancellable: 'queued-only',
    schema: sequencerSchema,
    allowDuringOperation: during,
    describe: (p) =>
      message(
        `${type.slice('rewrite.'.length)}.describe`,
        `${verb} ${p.expect ?? 'the operation'}`,
        {
          operation: p.expect ?? '',
        },
      ),
    touches: () => sequencerAreas,
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: check,
    async execute(ctx) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const repo = ctx.session.info;
      const r =
        type === 'rewrite.continue'
          ? await ports.value.sequencer.continue(repo, opts(ctx))
          : await ports.value.sequencer.skip(repo, opts(ctx));
      return r.ok ? ok(sequenceResult(r.value)) : r;
    },
  };
}

/** The `rewrite.continue` handler. */
export const continueHandler = (deps: RewriteHandlerDeps) => stepHandler('rewrite.continue', deps);

/** The `rewrite.skip` handler. */
export const skipHandler = (deps: RewriteHandlerDeps) => stepHandler('rewrite.skip', deps);

/** The `rewrite.abort` handler: restores the state before the operation. */
export function abortHandler(deps: RewriteHandlerDeps): RewriteHandler<'rewrite.abort'> {
  return {
    type: 'rewrite.abort',
    kind: 'rewrite',
    undoable: false,
    cancellable: 'queued-only',
    schema: sequencerSchema,
    allowDuringOperation: during,
    describe: (p) =>
      message('abort.describe', `Abort ${p.expect ?? 'the operation'}`, {
        operation: p.expect ?? '',
      }),
    touches: () => sequencerAreas,
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: check,
    async execute(ctx, p) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const state = await current(ctx, p);
      if (!state.ok) return state;
      const kind = state.value.kind;
      if (kind === 'none') {
        return rewriteFail(
          'PreconditionFailed',
          'sequencer.noOperation',
          'No operation is in progress.',
        );
      }
      const r = await ports.value.sequencer.abort(ctx.session.info, opts(ctx));
      if (!r.ok) return r;
      const head = await readHead(ctx);
      if (!head.ok) return head;
      return ok({ aborted: kind, head: head.value.oid ?? null });
    },
  };
}

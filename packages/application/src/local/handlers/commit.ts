/**
 * Commit commands (F-043, F-044, F-047, F-053): commit with co-author trailers, amend (warning when the
 * commit is published), reword HEAD keeping its tree. Undo is the pipeline's default: the branch
 * goes back to the previous commit (compare-and-swap) and the index to its snapshot.
 */
import { z } from 'zod';

import type { Oid } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, Warning } from '../../commands/index.js';
import { PublishedStateService } from '../../queries/index.js';
import { publishedWarnings } from '../internal/published.js';
import { bornHead, localFail, message, messageSchema, opts } from '../internal/support.js';
import { previewTrailers } from '../trailers.js';
import type { AmendMessageParams, CommitParams } from '../types.js';

import type { LocalHandlerDeps } from './deps.js';
import type { LocalHandler } from './handler.js';

const identitySchema = z.object({
  name: z.string().max(1024),
  email: z.string().min(1).max(1024),
});

const commitSchema = z.object({
  message: messageSchema,
  amend: z.boolean().default(false),
  noVerify: z.boolean().default(false),
  sign: z.boolean().optional(),
  coAuthors: z.array(identitySchema).max(100).default([]),
  allowEmpty: z.boolean().default(false),
});

/** Forwards the output of a rejecting hook as `op.output` (the error keeps it too). */
function forwardHookOutput<T>(
  ctx: CommandContext,
  r: Awaited<AsyncResult<T>>,
): Awaited<AsyncResult<T>> {
  if (!r.ok && r.error.code === 'HookRejected') {
    const out = r.error.details['hookOutput'];
    if (typeof out === 'string' && out !== '') ctx.output({ stream: 'stderr', text: out });
  }
  return r;
}

async function amendWarnings(
  ctx: CommandContext,
  published: PublishedStateService,
): AsyncResult<readonly Warning[]> {
  const head = await bornHead(ctx);
  if (!head.ok) return head;
  return publishedWarnings(
    ctx,
    published,
    [head.value.oid],
    'commit.amendPublished',
    'The commit being amended was already pushed; others may have it.',
  );
}

/** The `commit` handler. */
export function commitHandler(deps: LocalHandlerDeps): LocalHandler<'commit'> {
  const published = deps.published ?? new PublishedStateService();
  return {
    type: 'commit',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    // A commit concludes a merge, cherry-pick or revert whose conflicts were resolved.
    allowDuringOperation: ['merge', 'cherryPick', 'revert'],
    schema: commitSchema,
    describe: (p: CommitParams) =>
      p.amend
        ? message('commit.describeAmend', 'Amend the last commit')
        : message('commit.describe', `Commit: ${p.message.split('\n')[0] ?? ''}`, {
            subject: p.message.split('\n')[0] ?? '',
          }),
    touches: () => ['head', 'refs', 'index', 'opState'],
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    preconditions: (ctx, p) => (p.amend ? amendWarnings(ctx, published) : Promise.resolve(ok([]))),
    async execute(ctx, p) {
      const r = await ctx.engine.commit.commit(
        ctx.session.info,
        {
          message: previewTrailers(p.message, p.coAuthors),
          amend: p.amend,
          noVerify: p.noVerify,
          allowEmpty: p.allowEmpty,
          ...(p.sign === undefined ? {} : { sign: p.sign }),
        },
        opts(ctx),
      );
      return forwardHookOutput(ctx, r);
    },
  };
}

const amendMessageSchema = z.object({
  message: messageSchema,
  noVerify: z.boolean().default(false),
});

/**
 * Rewords HEAD without including staged changes: the index is swapped for HEAD's tree around
 * `commit --amend` and put back afterwards (also when the commit fails).
 */
async function amendMessageOnly(ctx: CommandContext, p: AmendMessageParams): AsyncResult<Oid> {
  const repo = ctx.session.info;
  const o = opts(ctx);
  const head = await bornHead(ctx);
  if (!head.ok) return head;
  const commit = await ctx.engine.log.commit(repo, head.value.oid, o);
  if (!commit.ok) return commit;
  const saved = await ctx.engine.refUpdate.writeTree(repo, {}, o);
  if (!saved.ok) {
    return saved.error.code === 'Cancelled'
      ? saved
      : localFail(
          'PreconditionFailed',
          'amendMessage.unmerged',
          'The index has unresolved conflicts.',
        );
  }
  const swapped = await ctx.engine.refUpdate.readTree(repo, commit.value.tree, { reset: true }, o);
  if (!swapped.ok) return swapped;
  const r = forwardHookOutput(
    ctx,
    await ctx.engine.commit.commit(
      repo,
      { message: p.message, amend: true, noVerify: p.noVerify, allowEmpty: true },
      o,
    ),
  );
  // Put the staged changes back whatever happened (no signal: this must not be cancelled).
  const back = await ctx.engine.refUpdate.readTree(repo, saved.value, { reset: true });
  if (!back.ok) return back;
  await ctx.engine.refUpdate.updateIndexRefresh(repo);
  return r;
}

/** The `commit.amendMessage` handler. */
export function amendMessageHandler(deps: LocalHandlerDeps): LocalHandler<'commit.amendMessage'> {
  const published = deps.published ?? new PublishedStateService();
  return {
    type: 'commit.amendMessage',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema: amendMessageSchema,
    describe: () => message('commit.describeReword', 'Edit the last commit message'),
    touches: () => ['head', 'refs'],
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    preconditions: (ctx) => amendWarnings(ctx, published),
    execute: amendMessageOnly,
  };
}

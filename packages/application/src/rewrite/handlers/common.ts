/**
 * What the rewrite handlers share: their collaborators, port lookup, and the template of the
 * commands that move HEAD's branch (read HEAD and refs, run the port, read them again, record
 * the outcome).
 */
import type { HeadState, Oid } from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandContext } from '../../commands/index.js';
import type { PublishedStateService } from '../../queries/index.js';
import { localRefs, refChanges } from '../internal/refs.js';
import { bornHead, conflictSummary, headRecord, opts, readHead } from '../internal/support.js';
import {
  rewritePortsOf,
  type MergeOutcome,
  type RewritePorts,
  type RewritePortsSource,
  type SequenceOutcome,
} from '../ports.js';
import type { RewriteOutcome } from '../types.js';

/** Collaborators of the rewrite handlers. */
export interface RewriteHandlerDeps {
  /** Where the rewrite ports come from (default: the session's engine). */
  readonly ports?: RewritePortsSource;
  /**
   * Writes resolved files (`conflict.resolve`) and reads them for the leftover-marker warning
   * of `conflict.markResolved`; without it `conflict.resolve` answers `Unsupported`.
   */
  readonly fs?: FileSystemPort;
  /** Checks for published commits a rebase rewrites (default: a new one). */
  readonly published?: PublishedStateService;
}

/** The rewrite ports of the command's session. */
export function portsFor(ctx: CommandContext, deps: RewriteHandlerDeps): Result<RewritePorts> {
  return rewritePortsOf(ctx.session, deps.ports);
}

/** What a moving command records before running. */
export interface Before {
  readonly head: HeadState & { readonly oid: Oid };
  readonly refs: ReadonlyMap<string, string>;
  readonly index: string | null;
}

/** HEAD (born), the local refs and the index tree before a command. */
export async function before(ctx: CommandContext): AsyncResult<Before> {
  const head = await bornHead(ctx);
  if (!head.ok) return head;
  const refs = await localRefs(ctx);
  if (!refs.ok) return refs;
  const index = await indexTreeOrNull(ctx);
  if (!index.ok) return index;
  return ok({ head: head.value, refs: refs.value, index: index.value });
}

/**
 * Areas of the commands that may leave unmerged paths. They do not announce `index`: the
 * pipeline would then record the index tree after the command, which fails on unmerged paths,
 * and journal nothing (see `rewrite/index.ts`, note 10). Its refresh is requested by
 * {@link refreshIndexLater} instead.
 */
export const movingAreas = ['head', 'refs', 'worktree', 'opState'] as const;

/** Requests the `index` refresh the pipeline does not do for {@link movingAreas} commands. */
export function refreshIndexLater(ctx: CommandContext): void {
  ctx.session.refresh.forceRefresh(['index'], 'command').catch((e: unknown) => {
    ctx.logger.warn('index refresh after a rewrite command failed', { error: e });
  });
}

type PortOutcome = MergeOutcome | SequenceOutcome;

function statusOf(out: PortOutcome): RewriteOutcome['status'] {
  return out.status;
}

/**
 * The outcome of a moving command from the port's answer and the state read again afterwards.
 * `target` is what the operation moves when it concludes (default: HEAD's branch).
 */
export async function outcome(
  ctx: CommandContext,
  b: Before,
  out: PortOutcome,
  target?: RewriteOutcome['target'],
  extra: Partial<Pick<RewriteOutcome, 'staged'>> = {},
): AsyncResult<RewriteOutcome> {
  refreshIndexLater(ctx);
  const head = await readHead(ctx);
  if (!head.ok) return head;
  const refs = await localRefs(ctx);
  if (!refs.ok) return refs;
  const pre = headRecord(b.head);
  const stopped = out.status === 'stopped' ? out : undefined;
  return ok({
    status: statusOf(out),
    ...(stopped === undefined
      ? {}
      : {
          reason: stopped.reason,
          operation: stopped.operation.kind === 'bisect' ? 'none' : stopped.operation.kind,
        }),
    conflicts: stopped === undefined ? [] : stopped.conflicts.map(conflictSummary),
    ...(out.status === 'completed' && out.autostash !== undefined
      ? { autostash: out.autostash }
      : {}),
    pre,
    post: headRecord(head.value),
    target: target ?? { ref: pre.ref, before: b.head.oid },
    refs: refChanges(b.refs, refs.value),
    indexBefore: b.index,
    ...extra,
  });
}

/** The index tree now, or `null` while it has unmerged paths (or cannot be written). */
export async function indexTreeOrNull(ctx: CommandContext): AsyncResult<string | null> {
  const r = await ctx.engine.refUpdate.writeTree(ctx.session.info, {}, opts(ctx));
  if (r.ok) return ok(r.value);
  if (r.error.code === 'Cancelled' || r.error.code === 'Timeout') return r;
  return ok(null);
}

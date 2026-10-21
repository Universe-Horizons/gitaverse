/**
 * `RemoteHandler<K>`: a `CommandHandler` typed with this module's parameter and result maps,
 * and the collaborators every remote handler shares.
 */
import type { ZodType, ZodTypeDef } from 'zod';

import type { ChangeArea, RefName } from '@git-averse/domain';
import type { AsyncResult, Message } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type {
  CancellationClass,
  CommandCategory,
  CommandContext,
  CommandHandler,
  OperationKind,
  RepoSnapshot,
  Warning,
} from '../../commands/index.js';
import type { NetworkRuntime } from '../internal/network.js';
import type { PullMergePort, PullRebasePort, RemotePort } from '../ports.js';
import type { RemoteCommandKind, RemoteCommandParams, RemoteCommandResults } from '../types.js';

/** A handler of remote command kind `K` (see `CommandHandler` for each member's contract). */
export interface RemoteHandler<K extends RemoteCommandKind> {
  readonly type: K;
  readonly kind: CommandCategory;
  readonly undoable: boolean;
  readonly cancellable: CancellationClass;
  readonly schema: ZodType<RemoteCommandParams[K], ZodTypeDef, unknown>;
  readonly allowDuringOperation?: boolean | readonly OperationKind[];
  describe(p: RemoteCommandParams[K]): Message;
  touches(p: RemoteCommandParams[K]): readonly ChangeArea[];
  refsTouched(p: RemoteCommandParams[K]): readonly RefName[] | 'head' | 'all';
  discardsWorktree(p: RemoteCommandParams[K]): readonly Pathspec[] | false;
  preconditions(ctx: CommandContext, p: RemoteCommandParams[K]): AsyncResult<readonly Warning[]>;
  execute(ctx: CommandContext, p: RemoteCommandParams[K]): AsyncResult<RemoteCommandResults[K]>;
  undo?(
    ctx: CommandContext,
    p: RemoteCommandParams[K],
    snap: RepoSnapshot,
    result: RemoteCommandResults[K],
  ): AsyncResult<void>;
  redo?(
    ctx: CommandContext,
    p: RemoteCommandParams[K],
    snap: RepoSnapshot,
    result: RemoteCommandResults[K],
  ): AsyncResult<RemoteCommandResults[K]>;
}

/** Collaborators of the remote handlers. */
export interface RemoteHandlerDeps {
  readonly remote: RemotePort;
  readonly network: NetworkRuntime;
  /** `git merge` for pulls that merge (absent: such pulls answer `Unsupported`). */
  readonly merge?: PullMergePort | undefined;
  /** `git rebase` for pulls that rebase (absent: such pulls answer `Unsupported`). */
  readonly rebase?: PullRebasePort | undefined;
}

/**
 * A remote handler as a pipeline `CommandHandler`. The remote kinds are not in the pipeline's
 * closed `commandKinds` union (M-18); the registry and executor key handlers by the kind string
 * only, so the handler registers under its own name (see index.ts, deviation 2).
 */
export function asCommandHandler<K extends RemoteCommandKind>(h: RemoteHandler<K>): CommandHandler {
  // Same members and method-syntax (bivariant) signatures; only the kind union differs.
  return h as unknown as CommandHandler;
}

/** Options for engine calls made by a handler (its cancellation signal). */
export function signalled(ctx: CommandContext): { readonly signal: AbortSignal } {
  return { signal: ctx.signal };
}

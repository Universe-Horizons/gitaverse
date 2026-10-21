/**
 * `LocalHandler<K>`: a `CommandHandler` typed with the local parameter and result maps.
 *
 * The pipeline's `CommandParams`/`CommandResults` stay `unknown` for the local kinds (narrowing
 * them by declaration merging would change the pipeline's own generic code and tests), so the
 * handlers are typed here instead. Methods use method syntax like `CommandHandler`, so a
 * `LocalHandler<K>` is a `CommandHandler<K>` and registers as one.
 */
import type { ZodType, ZodTypeDef } from 'zod';

import type { ChangeArea, RefName } from '@git-averse/domain';
import type { AsyncResult, Message } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type {
  CancellationClass,
  CommandCategory,
  CommandContext,
  OperationKind,
  RepoSnapshot,
  Warning,
} from '../../commands/index.js';
import type { LocalCommandKind, LocalCommandParams, LocalCommandResults } from '../types.js';

/** A handler of local command kind `K` (see `CommandHandler` for the contract of each member). */
export interface LocalHandler<K extends LocalCommandKind> {
  readonly type: K;
  readonly kind: CommandCategory;
  readonly undoable: boolean;
  readonly cancellable: CancellationClass;
  readonly schema: ZodType<LocalCommandParams[K], ZodTypeDef, unknown>;
  readonly allowDuringOperation?: boolean | readonly OperationKind[];
  describe(p: LocalCommandParams[K]): Message;
  touches(p: LocalCommandParams[K]): readonly ChangeArea[];
  refsTouched(p: LocalCommandParams[K]): readonly RefName[] | 'head' | 'all';
  discardsWorktree(p: LocalCommandParams[K]): readonly Pathspec[] | false;
  discardsIgnored?(p: LocalCommandParams[K]): boolean;
  preconditions(ctx: CommandContext, p: LocalCommandParams[K]): AsyncResult<readonly Warning[]>;
  execute(ctx: CommandContext, p: LocalCommandParams[K]): AsyncResult<LocalCommandResults[K]>;
  undo?(
    ctx: CommandContext,
    p: LocalCommandParams[K],
    snap: RepoSnapshot,
    result: LocalCommandResults[K],
  ): AsyncResult<void>;
  redo?(
    ctx: CommandContext,
    p: LocalCommandParams[K],
    snap: RepoSnapshot,
    result: LocalCommandResults[K],
  ): AsyncResult<LocalCommandResults[K]>;
}

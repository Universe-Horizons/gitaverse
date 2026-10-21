/**
 * Configurable test handler for pipeline tests: every step is a callback, defaults succeed.
 */
import { z } from 'zod';

import type { ChangeArea, RefName } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type {
  CancellationClass,
  CommandContext,
  CommandHandler,
  CommandKind,
  OperationKind,
  RepoSnapshot,
  Warning,
} from '../types.js';

export interface ProbeOptions {
  readonly type?: CommandKind;
  readonly undoable?: boolean;
  readonly cancellable?: CancellationClass;
  readonly touches?: readonly ChangeArea[];
  readonly refsTouched?: readonly RefName[] | 'head' | 'all';
  readonly discards?: readonly Pathspec[] | false;
  readonly allowDuringOperation?: boolean | readonly OperationKind[];
  readonly schema?: z.ZodType<unknown, z.ZodTypeDef, unknown>;
  readonly onValidate?: () => void;
  readonly preconditions?: (ctx: CommandContext, p: unknown) => AsyncResult<readonly Warning[]>;
  readonly execute?: (ctx: CommandContext, p: unknown) => AsyncResult<unknown>;
  readonly undo?: (
    ctx: CommandContext,
    p: unknown,
    snap: RepoSnapshot,
    result: unknown,
  ) => AsyncResult<void>;
  readonly redo?: (
    ctx: CommandContext,
    p: unknown,
    snap: RepoSnapshot,
    result: unknown,
  ) => AsyncResult<unknown>;
}

/** A handler whose steps are the given callbacks (all optional). */
export function probeHandler(o: ProbeOptions = {}): CommandHandler {
  const base = o.schema ?? z.object({ n: z.number().optional() }).passthrough();
  const schema =
    o.onValidate === undefined
      ? base
      : z
          .unknown()
          .superRefine(() => {
            o.onValidate?.();
          })
          .pipe(base);
  return {
    type: o.type ?? 'branch.setUpstream',
    kind: 'local',
    undoable: o.undoable ?? true,
    cancellable: o.cancellable ?? 'queued-only',
    schema,
    ...(o.allowDuringOperation === undefined
      ? {}
      : { allowDuringOperation: o.allowDuringOperation }),
    describe: () => ({ key: 'probe', fallback: 'Probe command' }),
    touches: () => o.touches ?? ['refs'],
    refsTouched: () => o.refsTouched ?? [],
    discardsWorktree: () => o.discards ?? false,
    preconditions: (ctx, p) => o.preconditions?.(ctx, p) ?? Promise.resolve(ok([])),
    execute: (ctx, p) => o.execute?.(ctx, p) ?? Promise.resolve(ok('done')),
    ...(o.undo === undefined ? {} : { undo: o.undo }),
    ...(o.redo === undefined ? {} : { redo: o.redo }),
  };
}

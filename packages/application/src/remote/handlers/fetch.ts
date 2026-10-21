/**
 * `fetch`: journals the ref changes of a fetch that already ran outside the write lock (see
 * `FetchService`), so it can be undone (F-073, F-082). Undo moves every changed remote-tracking
 * ref and tag back with compare-and-swap; redo moves them forward again. `FETCH_HEAD` and the
 * downloaded objects stay (they are harmless and `gc` removes unreachable objects).
 */
import { z } from 'zod';

import type { RefName } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import { replayRefChanges } from '../internal/ref-changes.js';
import {
  internalRefPrefix,
  oidSchema,
  readRefs,
  refName,
  refNameSchema,
  remoteFail,
  remoteNameSchema,
} from '../internal/support.js';
import type { RefChange } from '../ports.js';
import type { FetchRecordParams } from '../types.js';

import type { RemoteHandler } from './handler.js';

/** Longest change list one entry records (a fetch of a huge mirror is still journaled). */
const maxRecordedChanges = 100_000;

const refChangeSchema = z
  .object({
    ref: refNameSchema.refine((s) => !s.startsWith(internalRefPrefix), 'not an internal ref'),
    kind: z.enum(['created', 'updated', 'deleted']),
    from: oidSchema.nullable(),
    to: oidSchema.nullable(),
  })
  .refine(
    (c) =>
      (c.kind === 'created' && c.from === null && c.to !== null) ||
      (c.kind === 'deleted' && c.from !== null && c.to === null) ||
      (c.kind === 'updated' && c.from !== null && c.to !== null && c.from !== c.to),
    'from/to must match the kind',
  );

const schema = z.object({
  remotes: z.union([z.literal('all'), z.array(remoteNameSchema).min(1)]),
  updates: z.array(refChangeSchema).min(1).max(maxRecordedChanges),
});

/** The changes whose ref is still at the fetched value. */
async function stillHolding(
  ctx: CommandContext,
  updates: readonly RefChange[],
): AsyncResult<readonly RefChange[]> {
  const current = await readRefs(
    { session: ctx.session, engine: ctx.engine, signal: ctx.signal },
    updates.map((u) => u.ref),
  );
  if (!current.ok) return current;
  return ok(updates.filter((u) => (current.value.get(u.ref) ?? null) === u.to));
}

/** The `fetch` record handler. */
export function fetchRecordHandler(): RemoteHandler<'fetch'> {
  return {
    type: 'fetch',
    kind: 'network',
    undoable: true,
    // Only the journal step runs here (short and local); the transfer itself was cancellable.
    cancellable: 'queued-only',
    allowDuringOperation: true,
    // The schema validates every element; the cast only narrows the inferred tuple/array types.
    schema: schema as unknown as RemoteHandler<'fetch'>['schema'],
    describe: (p: FetchRecordParams) =>
      p.remotes === 'all'
        ? { key: 'remote.cmd.fetchAll', fallback: 'Fetch all remotes' }
        : {
            key: 'remote.cmd.fetch',
            fallback: 'Fetch {remotes}',
            params: { remotes: p.remotes.join(', ') },
          },
    touches: () => ['refs'],
    // The schema validated every ref name; invalid ones cannot reach here.
    refsTouched: (p) =>
      p.updates.flatMap((u): RefName[] => {
        const r = refName(u.ref);
        return r.ok ? [r.value] : [];
      }),
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const holding = await stillHolding(ctx, p.updates);
      if (!holding.ok) return holding;
      if (holding.value.length === 0) {
        return remoteFail(
          'PreconditionFailed',
          'fetch.superseded',
          'The fetched refs moved again before the fetch could be recorded.',
          { reason: 'fetchSuperseded' },
        );
      }
      return ok([]);
    },
    async execute(ctx, p) {
      const holding = await stillHolding(ctx, p.updates);
      if (!holding.ok) return holding;
      return ok({ updates: holding.value });
    },
    undo: (ctx, _p, _snap, result) => replayRefChanges(ctx, result.updates, 'back', 'undo: fetch'),
    async redo(ctx, _p, _snap, result) {
      const r = await replayRefChanges(ctx, result.updates, 'forward', 'redo: fetch');
      return r.ok ? ok(result) : r;
    },
  };
}

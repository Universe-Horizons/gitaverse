/**
 * Compare-and-swap replay of recorded ref changes: the undo of a fetch (and of the fetch part of
 * a pull) moves every changed ref back from `to` to `from`; redo moves it forward again. All
 * refs are checked before anything moves; a failure part-way rolls back what already moved.
 */
import type { Oid, RefName } from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import type { RefChange } from '../ports.js';

import { internalRefPrefix, readRefs, refName, undoConflict } from './support.js';

/** `back`: `to` → `from` (undo); `forward`: `from` → `to` (redo). */
export type ReplayDirection = 'back' | 'forward';

interface Move {
  readonly ref: RefName;
  readonly expected: Oid | null;
  readonly target: Oid | null;
}

function movesOf(
  changes: readonly RefChange[],
  direction: ReplayDirection,
): Result<readonly Move[]> {
  const out: Move[] = [];
  for (const c of changes) {
    if (c.ref.startsWith(internalRefPrefix)) continue;
    const ref = refName(c.ref);
    if (!ref.ok) return ref;
    out.push(
      direction === 'back'
        ? { ref: ref.value, expected: c.to, target: c.from }
        : { ref: ref.value, expected: c.from, target: c.to },
    );
  }
  return ok(out);
}

async function apply(ctx: CommandContext, m: Move, reason: string): AsyncResult<void> {
  const info = ctx.session.info;
  if (m.target === null) {
    // `expected` is non-null here: a change from nothing to nothing is never recorded.
    return ctx.engine.refUpdate.delete(info, m.ref, m.expected ?? undefined);
  }
  return ctx.engine.refUpdate.update(info, m.ref, m.target, m.expected, reason);
}

/**
 * Replays `changes` in `direction` with compare-and-swap.
 *
 * @returns Err with `UndoConflict` (nothing changed) when a ref is not where the record says,
 * or the failing update's error after rolling back the moves already made.
 */
export async function replayRefChanges(
  ctx: CommandContext,
  changes: readonly RefChange[],
  direction: ReplayDirection,
  reason: string,
): AsyncResult<void> {
  const moves = movesOf(changes, direction);
  if (!moves.ok) return moves;
  if (moves.value.length === 0) return ok(undefined);
  const current = await readRefs(
    { session: ctx.session, engine: ctx.engine },
    moves.value.map((m) => m.ref),
  );
  if (!current.ok) return current;
  for (const m of moves.value) {
    const now = current.value.get(m.ref) ?? null;
    if (now !== m.expected) {
      return undoConflict('ref', { ref: m.ref, expected: m.expected ?? '-', actual: now ?? '-' });
    }
  }
  const done: Move[] = [];
  for (const m of moves.value) {
    const r = await apply(ctx, m, reason);
    if (!r.ok) {
      for (const d of done.reverse()) {
        const back = await apply(
          ctx,
          { ref: d.ref, expected: d.target, target: d.expected },
          reason,
        );
        if (!back.ok)
          ctx.logger.error('ref replay rollback failed', { ref: d.ref, code: back.error.code });
      }
      return r.error.code === 'PreconditionFailed' ? undoConflict('ref', { ref: m.ref }) : r;
    }
    done.push(m);
  }
  return ok(undefined);
}

/**
 * Ref bookkeeping of the rewrite commands: listing local branches and tags, the changes a
 * command made, and applying such changes backwards (undo) or forwards (redo) with
 * compare-and-swap.
 */
import { parseOid, parseRefName, type Oid, type RefName } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import type { RewriteRefChange } from '../types.js';

import { opts, rewriteFail, undoConflict } from './support.js';

/** Ref name → object id. */
export type RefMap = ReadonlyMap<string, string>;

/** The local branches and tags. */
export async function localRefs(ctx: CommandContext): AsyncResult<RefMap> {
  const r = await ctx.engine.refs.list(
    ctx.session.info,
    { patterns: ['refs/heads/', 'refs/tags/'] },
    opts(ctx),
  );
  if (!r.ok) return r;
  return ok(new Map(r.value.map((ref) => [ref.name, ref.oid])));
}

/** What changed from `before` to `after`, sorted by ref name. */
export function refChanges(before: RefMap, after: RefMap): RewriteRefChange[] {
  const names = new Set([...before.keys(), ...after.keys()]);
  const out: RewriteRefChange[] = [];
  for (const ref of names) {
    const b = before.get(ref) ?? null;
    const a = after.get(ref) ?? null;
    if (b !== a) out.push({ ref, before: b, after: a });
  }
  return out.sort((x, y) => (x.ref < y.ref ? -1 : x.ref > y.ref ? 1 : 0));
}

/** One step of {@link applyRefChanges}: move `ref` from `from` to `to` (`null`: absent). */
interface Move {
  readonly ref: string;
  readonly from: string | null;
  readonly to: string | null;
}

function movesOf(changes: readonly RewriteRefChange[], direction: 'undo' | 'redo'): Move[] {
  return changes.map((c) =>
    direction === 'undo'
      ? { ref: c.ref, from: c.after, to: c.before }
      : { ref: c.ref, from: c.before, to: c.after },
  );
}

async function moveRef(ctx: CommandContext, m: Move, reason: string): AsyncResult<void> {
  const repo = ctx.session.info;
  const name = parseRefName(m.ref);
  if (!name.ok) return name;
  const from = m.from === null ? null : parseOid(m.from);
  if (from !== null && !from.ok) return from;
  if (m.to === null) {
    // Deleting needs the old value (compare-and-swap); `from === null` means nothing to delete.
    if (from === null) return ok(undefined);
    return ctx.engine.refUpdate.delete(repo, name.value, from.value, opts(ctx));
  }
  const to = parseOid(m.to);
  if (!to.ok) return to;
  return ctx.engine.refUpdate.update(
    repo,
    name.value,
    to.value,
    from === null ? null : from.value,
    reason,
    opts(ctx),
  );
}

/**
 * Applies `changes` backwards (`undo`: every ref from `after` to `before`) or forwards (`redo`).
 * Every ref is first checked to hold its expected value; on any mismatch nothing changes
 * (`UndoConflict`). A failure part-way puts the refs already moved back (best effort) and
 * returns the error.
 */
export async function applyRefChanges(
  ctx: CommandContext,
  changes: readonly RewriteRefChange[],
  direction: 'undo' | 'redo',
  reason: string,
): AsyncResult<void> {
  if (changes.length === 0) return ok(undefined);
  const current = await localRefs(ctx);
  if (!current.ok) return current;
  const moves = movesOf(changes, direction);
  for (const m of moves) {
    const have = current.value.get(m.ref) ?? null;
    if (have !== m.from) {
      return undoConflict('ref', { ref: m.ref, expected: m.from ?? '-', actual: have ?? '-' });
    }
  }
  const done: Move[] = [];
  for (const m of moves) {
    const r = await moveRef(ctx, m, reason);
    if (!r.ok) {
      for (const d of done.reverse()) {
        const back = await moveRef(
          ctx,
          { ref: d.ref, from: d.to, to: d.from },
          `${reason} (rollback)`,
        );
        if (!back.ok) ctx.logger.warn('ref rollback failed', { ref: d.ref, code: back.error.code });
      }
      if (r.error.code === 'PreconditionFailed') return undoConflict('ref', { ref: m.ref });
      return r;
    }
    done.push(m);
  }
  return ok(undefined);
}

/** The commit id of `oid`, or Err when it is malformed (journal data). */
export function storedOid(oid: string | null, what: string): AsyncResult<Oid> {
  const r = oid === null ? undefined : parseOid(oid);
  if (!r?.ok) {
    return Promise.resolve(
      rewriteFail('PreconditionFailed', 'undo.invalidRecord', 'The recorded state is incomplete.', {
        what,
      }),
    );
  }
  return Promise.resolve(ok(r.value));
}

/** A ref name recorded by a result. */
export function storedRef(ref: string): RefName | undefined {
  const r = parseRefName(ref);
  return r.ok ? r.value : undefined;
}

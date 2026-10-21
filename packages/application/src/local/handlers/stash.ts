/**
 * Stash commands (F-058, F-059, F-060): push (partial, keep-index, staged, untracked), apply,
 * pop, drop (bulk), apply single paths and rename. Undo keeps stash entries' object ids and
 * positions: the list is rewritten (`drop` + `store`), never re-created from new commits.
 */
import { z } from 'zod';

import { parseRevspec as parseRev, type StashRef } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, CommandHandler } from '../../commands/index.js';
import {
  localFail,
  message,
  must,
  noWarnings,
  opts,
  pathspecs,
  relPathSchema,
  shortTextSchema,
  stashAt,
  stashList,
  undoConflict,
} from '../internal/support.js';
import { rewriteStashList, type StashSlot } from '../internal/undo.js';
import type { StashApplyParams, StashEntryRecord, StashPushParams } from '../types.js';

import type { LocalHandler } from './handler.js';
import { undoInPlace } from './staging.js';

function record(s: StashRef): StashEntryRecord {
  return { index: s.index, oid: s.oid, message: s.message };
}

function slots(list: readonly StashRef[]): StashSlot[] {
  return list.map((s) => ({ oid: s.oid, message: s.message }));
}

const indexSchema = z.number().int().min(0).max(1_000_000);

const pushSchema = z
  .object({
    message: shortTextSchema.optional(),
    paths: z.array(relPathSchema).min(1).optional(),
    includeUntracked: z.boolean().default(false),
    keepIndex: z.boolean().default(false),
    staged: z.boolean().default(false),
  })
  .refine(
    (p) => !(p.staged && (p.keepIndex || p.includeUntracked)),
    'staged excludes keepIndex and includeUntracked',
  );

function pushOptions(p: StashPushParams) {
  return {
    ...(p.message === undefined ? {} : { message: p.message }),
    ...(p.paths === undefined ? {} : { paths: pathspecs(p.paths) }),
    includeUntracked: p.includeUntracked,
    keepIndex: p.keepIndex,
    staged: p.staged,
  };
}

/** `stash.push`. Undo re-applies the entry (index included) and drops it. */
export const stashPushHandler: LocalHandler<'stash.push'> = {
  type: 'stash.push',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: pushSchema,
  describe: (p) =>
    p.message === undefined
      ? message('stash.push.describe', 'Stash changes')
      : message('stash.push.describeNamed', `Stash changes: ${p.message}`, { message: p.message }),
  touches: () => ['stash', 'index', 'worktree'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const r = await ctx.engine.stash.push(ctx.session.info, pushOptions(p), opts(ctx));
    if (!r.ok) return r;
    return ok(r.value === null ? { oid: null } : { oid: r.value.oid, message: r.value.message });
  },
  async undo(ctx, p, _snap, r) {
    if (r.oid === null) return ok(undefined);
    const repo = ctx.session.info;
    const o = opts(ctx);
    const top = await stashList(ctx);
    if (!top.ok) return top;
    if (top.value[0]?.oid !== r.oid) return undoConflict('stash', { expected: r.oid });
    if (p.keepIndex) {
      // The kept index is part of the entry; reset those paths to HEAD so `apply --index` fits.
      const entry = top.value[0];
      const changed = await ctx.engine.diff.summary(
        repo,
        { kind: 'range', from: must(parseRev(entry.baseOid)), to: must(parseRev(entry.indexOid)) },
        {},
        o,
      );
      if (!changed.ok) return changed;
      const paths = changed.value.files.flatMap((f) =>
        f.origPath === undefined ? [f.path] : [f.path, f.origPath],
      );
      if (paths.length > 0) {
        const reset = await ctx.engine.workingTree.restore(
          repo,
          must(parseRev(entry.baseOid)),
          paths.map((path) => ({ path })),
          { staged: true, worktree: true },
          o,
        );
        if (!reset.ok) return reset;
      }
    }
    const applied = await ctx.engine.stash.apply(repo, 0, { reinstateIndex: true }, o);
    if (!applied.ok) return applied.error.code === 'Conflict' ? undoConflict('worktree') : applied;
    return ctx.engine.stash.drop(repo, 0, o);
  },
  async redo(ctx, p, _snap, r) {
    if (r.oid === null) return ok(r);
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    if (listed.value.some((s) => s.oid === r.oid)) return undoConflict('stash', { present: r.oid });
    const again = await ctx.engine.stash.push(ctx.session.info, pushOptions(p), opts(ctx));
    if (!again.ok) return again;
    if (again.value === null) return undoConflict('worktree');
    // Same changes, new commit (timestamps): put the original entry back in its place.
    const now = await stashList(ctx);
    if (!now.ok) return now;
    const desired = slots(now.value);
    desired[0] = { oid: r.oid, message: r.message ?? again.value.message };
    const w = await rewriteStashList(ctx, desired);
    return w.ok ? ok(r) : w;
  },
};

const applySchema = z.object({
  index: indexSchema,
  reinstateIndex: z.boolean().default(false),
});

/** `stash.apply`. Undo restores index and worktree from the snapshot and backup. */
export const stashApplyHandler: LocalHandler<'stash.apply'> = {
  type: 'stash.apply',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: applySchema,
  describe: (p: StashApplyParams) =>
    message('stash.apply.describe', `Apply stash@{${String(p.index)}}`, { index: p.index }),
  touches: () => ['index', 'worktree'],
  refsTouched: () => [],
  discardsWorktree: () => [{ path: '.' }],
  async preconditions(ctx, p) {
    const e = await stashAt(ctx, p.index);
    return e.ok ? ok([]) : e;
  },
  async execute(ctx, p) {
    const entry = await stashAt(ctx, p.index);
    if (!entry.ok) return entry;
    const r = await ctx.engine.stash.apply(
      ctx.session.info,
      p.index,
      { reinstateIndex: p.reinstateIndex },
      opts(ctx),
    );
    return r.ok ? ok({ entry: record(entry.value) }) : r;
  },
  undo: (ctx, _p, snap) => undoInPlace(ctx, snap, [{ path: '.' }]),
};

/** `stash.pop`. Undo restores index and worktree and puts the entry back at its position. */
export const stashPopHandler: LocalHandler<'stash.pop'> = {
  type: 'stash.pop',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: applySchema,
  describe: (p) =>
    message('stash.pop.describe', `Pop stash@{${String(p.index)}}`, { index: p.index }),
  touches: () => ['stash', 'index', 'worktree'],
  refsTouched: () => [],
  discardsWorktree: () => [{ path: '.' }],
  async preconditions(ctx, p) {
    const e = await stashAt(ctx, p.index);
    return e.ok ? ok([]) : e;
  },
  async execute(ctx, p) {
    const entry = await stashAt(ctx, p.index);
    if (!entry.ok) return entry;
    const r = await ctx.engine.stash.pop(
      ctx.session.info,
      p.index,
      { reinstateIndex: p.reinstateIndex },
      opts(ctx),
    );
    return r.ok ? ok({ entry: record(entry.value) }) : r;
  },
  async undo(ctx, _p, snap, r) {
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    if (listed.value.some((s) => s.oid === r.entry.oid))
      return undoConflict('stash', { present: r.entry.oid });
    const restored = await undoInPlace(ctx, snap, [{ path: '.' }]);
    if (!restored.ok) return restored;
    const desired = slots(listed.value);
    desired.splice(Math.min(r.entry.index, desired.length), 0, {
      oid: r.entry.oid,
      message: r.entry.message,
    });
    return rewriteStashList(ctx, desired);
  },
  async redo(ctx, p, _snap, r) {
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    const at = listed.value.find((s) => s.oid === r.entry.oid);
    if (at === undefined) return undoConflict('stash', { missing: r.entry.oid });
    const popped = await ctx.engine.stash.pop(
      ctx.session.info,
      at.index,
      { reinstateIndex: p.reinstateIndex },
      opts(ctx),
    );
    return popped.ok ? ok(r) : popped;
  },
};

/** `ctx` without its cancellation signal (for a rollback that must run to the end). */
function uncancellable(ctx: CommandContext): CommandContext {
  return { ...ctx, signal: new AbortController().signal };
}

const dropSchema = z.object({ indices: z.array(indexSchema).min(1).max(10_000) });

/** `stash.drop` of one or several entries (bulk). Undo stores them back at their positions. */
export const stashDropHandler: LocalHandler<'stash.drop'> = {
  type: 'stash.drop',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: dropSchema,
  describe: (p) =>
    p.indices.length === 1
      ? message('stash.drop.describe', `Delete stash@{${String(p.indices[0] ?? 0)}}`, {
          index: p.indices[0] ?? 0,
        })
      : message('stash.drop.describeMany', `Delete ${String(p.indices.length)} stashes`, {
          count: p.indices.length,
        }),
  touches: () => ['stash'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    const missing = p.indices.find((i) => !listed.value.some((s) => s.index === i));
    if (missing !== undefined) {
      return localFail('NotFound', 'stashMissing', 'No such stash entry.', { index: missing });
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    const wanted = [...new Set(p.indices)].sort((a, b) => b - a);
    const dropped: StashEntryRecord[] = [];
    for (const i of wanted) {
      const entry = listed.value.find((s) => s.index === i);
      if (entry === undefined)
        return localFail('NotFound', 'stashMissing', 'No such stash entry.', { index: i });
      const r = await ctx.engine.stash.drop(ctx.session.info, i, opts(ctx));
      if (!r.ok) {
        // A failed command is not journaled: store back what this run already dropped.
        if (dropped.length > 0) await rewriteStashList(uncancellable(ctx), slots(listed.value));
        return r;
      }
      dropped.push(record(entry));
    }
    return ok({ dropped: dropped.reverse() });
  },
  async undo(ctx, _p, _snap, r) {
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    const present = r.dropped.find((d) => listed.value.some((s) => s.oid === d.oid));
    if (present !== undefined) return undoConflict('stash', { present: present.oid });
    const desired = slots(listed.value);
    for (const d of r.dropped)
      desired.splice(Math.min(d.index, desired.length), 0, { oid: d.oid, message: d.message });
    return rewriteStashList(ctx, desired);
  },
  async redo(ctx, _p, _snap, r) {
    const listed = await stashList(ctx);
    if (!listed.ok) return listed;
    const indices: number[] = [];
    for (const d of r.dropped) {
      const at = listed.value.find((s) => s.oid === d.oid);
      if (at === undefined) return undoConflict('stash', { missing: d.oid });
      indices.push(at.index);
    }
    for (const i of indices.sort((a, b) => b - a)) {
      const x = await ctx.engine.stash.drop(ctx.session.info, i, opts(ctx));
      if (!x.ok) return x;
    }
    return ok(r);
  },
};

const applyPathsSchema = z.object({
  index: indexSchema,
  paths: z.array(relPathSchema).min(1),
  staged: z.boolean().default(false),
});

/** `stash.applyPaths`: restores single files from an entry (F-060). */
export const stashApplyPathsHandler: LocalHandler<'stash.applyPaths'> = {
  type: 'stash.applyPaths',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: applyPathsSchema,
  describe: (p) =>
    message(
      'stash.applyPaths.describe',
      `Apply ${String(p.paths.length)} file(s) from stash@{${String(p.index)}}`,
      {
        count: p.paths.length,
        index: p.index,
      },
    ),
  touches: (p) => (p.staged ? ['index', 'worktree'] : ['worktree']),
  refsTouched: () => [],
  discardsWorktree: (p) => pathspecs(p.paths),
  async preconditions(ctx, p) {
    const e = await stashAt(ctx, p.index);
    return e.ok ? ok([]) : e;
  },
  async execute(ctx, p) {
    const entry = await stashAt(ctx, p.index);
    if (!entry.ok) return entry;
    const r = await ctx.engine.stash.applyPaths(
      ctx.session.info,
      p.index,
      pathspecs(p.paths),
      { staged: p.staged },
      opts(ctx),
    );
    return r.ok ? ok({ entry: record(entry.value) }) : r;
  },
  undo: (ctx, p, snap) => undoInPlace(ctx, snap, pathspecs(p.paths)),
};

const renameSchema = z.object({
  index: indexSchema,
  message: shortTextSchema.refine((s) => s.trim() !== '', 'a message'),
});

/** Replaces the entry `from` (at its position) by `to`. */
async function replaceEntry(
  ctx: CommandContext,
  from: StashEntryRecord,
  to: StashEntryRecord,
): AsyncResult<void> {
  const listed = await stashList(ctx);
  if (!listed.ok) return listed;
  const at = listed.value.findIndex((s) => s.oid === from.oid);
  if (at < 0) return undoConflict('stash', { missing: from.oid });
  const desired = slots(listed.value);
  desired[at] = { oid: to.oid, message: to.message };
  return rewriteStashList(ctx, desired);
}

/** `stash.rename`: changes an entry's message in place; undo puts the original entry back. */
export const stashRenameHandler: LocalHandler<'stash.rename'> = {
  type: 'stash.rename',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: renameSchema,
  describe: (p) =>
    message('stash.rename.describe', `Rename stash@{${String(p.index)}}`, {
      index: p.index,
      message: p.message,
    }),
  touches: () => ['stash'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const e = await stashAt(ctx, p.index);
    return e.ok ? ok([]) : e;
  },
  async execute(ctx, p) {
    const entry = await stashAt(ctx, p.index);
    if (!entry.ok) return entry;
    const renamed = await ctx.engine.stash.rename(ctx.session.info, p.index, p.message, opts(ctx));
    if (!renamed.ok) return renamed;
    return ok({ previous: record(entry.value), renamed: record(renamed.value) });
  },
  undo: (ctx, _p, _snap, r) => replaceEntry(ctx, r.renamed, r.previous),
  async redo(ctx, _p, _snap, r) {
    const x = await replaceEntry(ctx, r.previous, r.renamed);
    return x.ok ? ok(r) : x;
  },
};

/** The stash handlers. */
export const stashHandlers: readonly CommandHandler[] = [
  stashPushHandler,
  stashApplyHandler,
  stashPopHandler,
  stashDropHandler,
  stashApplyPathsHandler,
  stashRenameHandler,
];

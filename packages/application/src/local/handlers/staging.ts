/**
 * Staging commands (F-040, F-041, F-042, F-045, F-046): stage/unstage files and hunks/lines, raw
 * patches, discard (incl. untracked and ignored files), clean, reverting part of a commit and
 * restoring files from a commit.
 */
import { z } from 'zod';

import { PatchAlgebra, parseOid, type PatchMode } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';
import type { ApplyPatchOptions, DiffSpec } from '@git-averse/ports';

import type { CommandContext, CommandHandler, RepoSnapshot } from '../../commands/index.js';
import {
  contextSchema,
  localFail,
  message,
  must,
  noWarnings,
  oidSchema,
  opts,
  pathListSchema,
  pathspecs,
  relPathSchema,
  rev,
  selectionSchema,
  toSelection,
  unit,
} from '../internal/support.js';
import { checkBackup, restoreIndex, restoreWorktree } from '../internal/undo.js';
import type {
  ApplyPatchParams,
  CleanParams,
  DiscardParams,
  HunkSelectionParams,
  RestoreFromCommitParams,
  RevertHunkFromCommitParams,
  StageHunksParams,
  StagePathsParams,
} from '../types.js';

import type { LocalHandler } from './handler.js';

/** Staging may run while a merge or rebase waits for conflicts to be resolved. */
const anyOperation = true;

const stagePathsSchema = z.object({ paths: pathListSchema });

function countOf(paths: StagePathsParams['paths']): string {
  return paths === 'all' ? 'all' : String(paths.length);
}

function stagePathsHandler(type: 'stage' | 'unstage'): LocalHandler<typeof type> {
  const verb = type === 'stage' ? 'Stage' : 'Unstage';
  return {
    type,
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    allowDuringOperation: anyOperation,
    schema: stagePathsSchema,
    describe: (p) =>
      message(
        `${type}.describe`,
        `${verb} ${p.paths === 'all' ? 'all changes' : `${countOf(p.paths)} file(s)`}`,
        {
          count: countOf(p.paths),
        },
      ),
    touches: () => ['index'],
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: noWarnings,
    async execute(ctx, p) {
      const repo = ctx.session.info;
      const sel = p.paths === 'all' ? 'all' : pathspecs(p.paths);
      const r =
        type === 'stage'
          ? await ctx.engine.workingTree.stage(repo, sel, opts(ctx))
          : await ctx.engine.workingTree.unstage(repo, sel, opts(ctx));
      return r.ok ? ok(undefined) : r;
    },
  };
}

/** The diff a selection of `mode` refers to. */
function diffSpecOf(mode: PatchMode, oid?: string): DiffSpec {
  if (mode === 'unstage') return { kind: 'index' };
  if (mode === 'revert' && oid !== undefined) return { kind: 'commit', oid: must(parseOid(oid)) };
  return { kind: 'worktree' };
}

/**
 * Builds the patch of `sel` against the current diff (`mode` decides which one).
 *
 * @returns Err with `PreconditionFailed` when the file has no such change any more, the patch
 * algebra's `InvalidArgument`/`Unsupported` otherwise.
 */
export async function buildSelectionPatch(
  ctx: CommandContext,
  sel: HunkSelectionParams,
  context: number,
  mode: PatchMode,
  oid?: string,
): AsyncResult<string> {
  const selection = toSelection(sel);
  const file = await ctx.engine.diff.file(
    ctx.session.info,
    diffSpecOf(mode, oid),
    selection.path,
    { context },
    opts(ctx),
  );
  if (!file.ok) {
    return file.error.code === 'NotFound'
      ? localFail(
          'PreconditionFailed',
          'selection.stale',
          'The file has no such change any more.',
          {
            path: sel.path,
          },
        )
      : file;
  }
  if (file.value.hunks.length === 0) {
    return localFail(
      'PreconditionFailed',
      'selection.stale',
      'The file has no such change any more.',
      {
        path: sel.path,
      },
    );
  }
  return PatchAlgebra.build(file.value, selection, mode);
}

const stageHunksSchema = z.object({ selection: selectionSchema, context: contextSchema });

function stageHunksHandler(type: 'stageHunks' | 'unstageHunks'): LocalHandler<typeof type> {
  const mode: PatchMode = type === 'stageHunks' ? 'stage' : 'unstage';
  const verb = type === 'stageHunks' ? 'Stage' : 'Unstage';
  return {
    type,
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    allowDuringOperation: anyOperation,
    schema: stageHunksSchema,
    describe: (p: StageHunksParams) =>
      message(`${type}.describe`, `${verb} lines of ${p.selection.path}`, {
        path: p.selection.path,
      }),
    touches: () => ['index'],
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: noWarnings,
    async execute(ctx, p) {
      const patch = await buildSelectionPatch(ctx, p.selection, p.context, mode);
      if (!patch.ok) return patch;
      return unit(
        ctx.engine.workingTree.applyPatch(
          ctx.session.info,
          patch.value,
          { index: true, worktree: false, reverse: mode === 'unstage' },
          opts(ctx),
        ),
      );
    },
  };
}

const applyPatchSchema = z
  .object({
    patch: z
      .string()
      .min(1)
      .max(64 * 1024 * 1024),
    index: z.boolean().default(true),
    worktree: z.boolean().default(false),
    reverse: z.boolean().default(false),
  })
  .refine((p) => p.index || p.worktree, 'apply to the index, the worktree or both');

function applyOptions(p: ApplyPatchParams, reverse: boolean, check: boolean): ApplyPatchOptions {
  return { index: p.index, worktree: p.worktree, reverse, ...(check ? { check: true } : {}) };
}

/**
 * `git apply --index` compares the worktree with the index using stat data, so files rewritten
 * with the same content would read as "does not match index": refresh the index first.
 */
async function refreshFor(
  ctx: CommandContext,
  index: boolean,
  worktree: boolean,
): AsyncResult<void> {
  if (!(index && worktree)) return ok(undefined);
  return ctx.engine.refUpdate.updateIndexRefresh(ctx.session.info, opts(ctx));
}

/** Applies `p` (or its inverse), checking first so a stale patch changes nothing. */
async function applyChecked(
  ctx: CommandContext,
  p: ApplyPatchParams,
  reverse: boolean,
): AsyncResult<void> {
  const repo = ctx.session.info;
  const refreshed = await refreshFor(ctx, p.index, p.worktree);
  if (!refreshed.ok) return refreshed;
  const check = await ctx.engine.workingTree.applyPatch(
    repo,
    p.patch,
    applyOptions(p, reverse, true),
    opts(ctx),
  );
  if (!check.ok) {
    return check.error.code === 'Conflict'
      ? localFail('UndoConflict', 'undo.patchConflict', 'The files changed since the operation.')
      : check;
  }
  return ctx.engine.workingTree.applyPatch(
    repo,
    p.patch,
    applyOptions(p, reverse, false),
    opts(ctx),
  );
}

/** `applyPatch`: undo applies the inverse patch, redo the patch again (both checked first). */
export const applyPatchHandler: LocalHandler<'applyPatch'> = {
  type: 'applyPatch',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: applyPatchSchema,
  describe: () => message('applyPatch.describe', 'Apply patch'),
  touches: (p) => (p.worktree ? (p.index ? ['index', 'worktree'] : ['worktree']) : ['index']),
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const refreshed = await refreshFor(ctx, p.index, p.worktree);
    if (!refreshed.ok) return refreshed;
    return unit(
      ctx.engine.workingTree.applyPatch(
        ctx.session.info,
        p.patch,
        applyOptions(p, p.reverse, false),
        opts(ctx),
      ),
    );
  },
  undo: (ctx, p) => applyChecked(ctx, p, !p.reverse),
  async redo(ctx, p) {
    const r = await applyChecked(ctx, p, p.reverse);
    return r.ok ? ok(undefined) : r;
  },
};

const discardSchema = z.object({
  target: z.discriminatedUnion('kind', [
    z.object({ kind: z.literal('paths'), paths: pathListSchema }),
    z.object({ kind: z.literal('hunks'), selection: selectionSchema, context: contextSchema }),
  ]),
  staged: z.boolean().default(false),
  untracked: z.boolean().default(false),
  ignored: z.boolean().default(false),
});

function discardScope(p: DiscardParams) {
  return p.target.kind === 'paths'
    ? pathspecs(p.target.paths)
    : [{ path: p.target.selection.path }];
}

/**
 * `discard`: drops unstaged changes of paths (with `staged`, staged ones too), deletes untracked
 * (and with `ignored`, ignored) files under them, or reverse-applies a hunk/line selection to the
 * worktree. The dirty files are backed up first, so undo restores them (F-042).
 */
export const discardHandler: LocalHandler<'discard'> = {
  type: 'discard',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: discardSchema,
  describe: (p) =>
    p.target.kind === 'hunks'
      ? message('discard.describeLines', `Discard lines of ${p.target.selection.path}`, {
          path: p.target.selection.path,
        })
      : message('discard.describe', 'Discard changes'),
  touches: (p) => (p.staged ? ['index', 'worktree'] : ['worktree']),
  refsTouched: () => [],
  discardsWorktree: (p) => discardScope(p),
  discardsIgnored: (p) => p.untracked && p.ignored,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const repo = ctx.session.info;
    const o = opts(ctx);
    if (repo.worktree === null) {
      return localFail('PreconditionFailed', 'bareRepository', 'The repository has no worktree.');
    }
    if (p.target.kind === 'hunks') {
      const patch = await buildSelectionPatch(ctx, p.target.selection, p.target.context, 'discard');
      if (!patch.ok) return patch;
      return unit(
        ctx.engine.workingTree.applyPatch(
          repo,
          patch.value,
          { index: false, worktree: true, reverse: true },
          o,
        ),
      );
    }
    const scope = discardScope(p);
    const st = await ctx.engine.status.status(
      repo,
      { untracked: 'all', ignored: p.untracked && p.ignored, paths: [...scope] },
      o,
    );
    if (!st.ok) return st;
    const tracked = st.value.entries
      .filter((e) => e.index !== '?' && e.index !== '!')
      .filter((e) => e.worktree !== '.' || (p.staged && e.index !== '.'))
      .map((e) => ({ path: e.path }));
    // Staged additions (index `A`) have nothing to go back to: unstage, then delete as untracked.
    const added = st.value.entries
      .filter((e) => p.staged && e.index === 'A')
      .map((e) => ({ path: e.path }));
    if (added.length > 0) {
      const r = await ctx.engine.workingTree.unstage(repo, added, o);
      if (!r.ok) return r;
    }
    const addedPaths = new Set(added.map((a) => a.path));
    const restorable = tracked.filter((t) => !addedPaths.has(t.path));
    if (restorable.length > 0) {
      const r = await ctx.engine.workingTree.discard(
        repo,
        restorable,
        { staged: p.staged, worktree: true },
        o,
      );
      if (!r.ok) return r;
    }
    const removeUntracked = p.untracked || added.length > 0;
    if (removeUntracked) {
      const untracked = p.untracked
        ? st.value.entries
            .filter((e) => e.index === '?' || (p.ignored && e.index === '!'))
            .map((e) => ({ path: e.path }))
        : [];
      const victims = [...untracked, ...added];
      if (victims.length > 0) {
        const r = await ctx.engine.workingTree.clean(
          repo,
          victims,
          { directories: true, ignored: p.untracked && p.ignored },
          o,
        );
        if (!r.ok) return r;
      }
    }
    return ok(undefined);
  },
};

const cleanSchema = z.object({
  paths: z.array(relPathSchema).min(1).optional(),
  directories: z.boolean().default(true),
  ignored: z.boolean().default(false),
});

/** `clean`: deletes untracked (and with `ignored`, ignored) files, backed up first. */
export const cleanHandler: LocalHandler<'clean'> = {
  type: 'clean',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: cleanSchema,
  describe: (p: CleanParams) =>
    message(
      p.ignored ? 'clean.describeIgnored' : 'clean.describe',
      p.ignored ? 'Delete untracked and ignored files' : 'Delete untracked files',
    ),
  touches: () => ['worktree'],
  refsTouched: () => [],
  discardsWorktree: (p) => pathspecs(p.paths),
  discardsIgnored: (p) => p.ignored,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const r = await ctx.engine.workingTree.clean(
      ctx.session.info,
      p.paths === undefined ? undefined : pathspecs(p.paths),
      { directories: p.directories, ignored: p.ignored },
      opts(ctx),
    );
    return r.ok ? ok(r.value.map(String)) : r;
  },
};

/** Undo of commands that changed index and worktree files under `scope` without moving HEAD. */
export async function undoInPlace(
  ctx: CommandContext,
  snap: RepoSnapshot,
  scope: ReturnType<typeof pathspecs>,
): AsyncResult<void> {
  const b = await checkBackup(snap);
  if (!b.ok) return b;
  const i = await restoreIndex(ctx, snap);
  if (!i.ok) return i;
  return restoreWorktree(ctx, snap, scope);
}

const revertHunkSchema = z.object({
  oid: oidSchema,
  selection: selectionSchema,
  context: contextSchema,
  toIndex: z.boolean().default(false),
});

/** `revertHunkFromCommit`: reverse-applies a selection of a commit's diff (F-045). */
export const revertHunkFromCommitHandler: LocalHandler<'revertHunkFromCommit'> = {
  type: 'revertHunkFromCommit',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: revertHunkSchema,
  describe: (p: RevertHunkFromCommitParams) =>
    message(
      'revertHunk.describe',
      `Revert lines of ${p.selection.path} from ${p.oid.slice(0, 7)}`,
      {
        path: p.selection.path,
        oid: p.oid,
      },
    ),
  touches: (p) => (p.toIndex ? ['index', 'worktree'] : ['worktree']),
  refsTouched: () => [],
  discardsWorktree: (p) => [{ path: p.selection.path }],
  preconditions: noWarnings,
  async execute(ctx, p) {
    const patch = await buildSelectionPatch(ctx, p.selection, p.context, 'revert', p.oid);
    if (!patch.ok) return patch;
    const refreshed = await refreshFor(ctx, p.toIndex, true);
    if (!refreshed.ok) return refreshed;
    return unit(
      ctx.engine.workingTree.applyPatch(
        ctx.session.info,
        patch.value,
        { index: p.toIndex, worktree: true, reverse: true },
        opts(ctx),
      ),
    );
  },
  undo: (ctx, p, snap) => undoInPlace(ctx, snap, [{ path: p.selection.path }]),
};

const restoreSchema = z.object({
  oid: oidSchema,
  paths: z.array(relPathSchema).min(1),
  staged: z.boolean().default(true),
});

/** `restoreFromCommit`: files as they were in a commit (F-046). */
export const restoreFromCommitHandler: LocalHandler<'restoreFromCommit'> = {
  type: 'restoreFromCommit',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: restoreSchema,
  describe: (p: RestoreFromCommitParams) =>
    message(
      'restoreFromCommit.describe',
      `Restore ${String(p.paths.length)} file(s) from ${p.oid.slice(0, 7)}`,
      {
        count: p.paths.length,
        oid: p.oid,
      },
    ),
  touches: (p) => (p.staged ? ['index', 'worktree'] : ['worktree']),
  refsTouched: () => [],
  discardsWorktree: (p) => pathspecs(p.paths),
  preconditions: noWarnings,
  execute: (ctx, p) =>
    unit(
      ctx.engine.workingTree.restore(
        ctx.session.info,
        rev(p.oid),
        pathspecs(p.paths),
        { staged: p.staged, worktree: true },
        opts(ctx),
      ),
    ),
  undo: (ctx, p, snap) => undoInPlace(ctx, snap, pathspecs(p.paths)),
};

/** The staging handlers. */
export const stagingHandlers: readonly CommandHandler[] = [
  stagePathsHandler('stage'),
  stagePathsHandler('unstage'),
  stageHunksHandler('stageHunks'),
  stageHunksHandler('unstageHunks'),
  applyPatchHandler,
  discardHandler,
  cleanHandler,
  revertHunkFromCommitHandler,
  restoreFromCommitHandler,
];

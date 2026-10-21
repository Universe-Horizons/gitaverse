/**
 * Worktree commands (F-066): add, remove (optionally deleting the branch), lock, unlock, prune.
 * Undo is the inverse command; a removed worktree comes back as a fresh checkout of the same
 * branch or commit (its files, untracked ones included, are not restored).
 */
import { z } from 'zod';

import {
  parseOid,
  parseRefName,
  parseRepoPath,
  type RepoPath,
  type Worktree,
} from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, CommandHandler } from '../../commands/index.js';
import {
  absPathSchema,
  branchRef,
  localFail,
  message,
  must,
  noWarnings,
  opts,
  refNameSchema,
  rev,
  revSchema,
  shortTextSchema,
  undoConflict,
  unit,
} from '../internal/support.js';
import { expectRef } from '../internal/undo.js';
import type { DeletedBranch, WorktreeAddParams, WorktreeLockResult } from '../types.js';

import type { LocalHandler } from './handler.js';

/** Normalises a native path for comparison (separators, trailing slash, Windows case). */
export function samePath(a: string, b: string): boolean {
  const norm = (s: string): string => {
    const slashed = s.replace(/\\/g, '/').replace(/\/+$/, '');
    return /^[A-Za-z]:\//.test(slashed) ? slashed.toLowerCase() : slashed;
  };
  return norm(a) === norm(b);
}

async function findWorktree(ctx: CommandContext, path: string): AsyncResult<Worktree | undefined> {
  const listed = await ctx.engine.worktree.list(ctx.session.info, opts(ctx));
  if (!listed.ok) return listed;
  return ok(listed.value.find((w) => samePath(w.path, path)));
}

async function linkedWorktree(ctx: CommandContext, path: string): AsyncResult<Worktree> {
  const wt = await findWorktree(ctx, path);
  if (!wt.ok) return wt;
  if (wt.value === undefined)
    return localFail('NotFound', 'worktree.missing', 'No such worktree.', { path });
  if (wt.value.isMain) {
    return localFail(
      'PreconditionFailed',
      'worktree.main',
      'The main worktree cannot be changed this way.',
      { path },
    );
  }
  return ok(wt.value);
}

function repoPath(path: string): RepoPath {
  return must(parseRepoPath(path));
}

const branchName = refNameSchema(branchRef);

const addSchema = z
  .object({
    path: absPathSchema,
    branch: branchName.optional(),
    newBranch: branchName.optional(),
    commitish: revSchema.optional(),
    detach: z.boolean().default(false),
    force: z.boolean().default(false),
  })
  .refine(
    (p) => !(p.branch !== undefined && (p.newBranch !== undefined || p.detach)),
    'branch excludes newBranch and detach',
  );

/** `worktree.add`. Undo removes it (refusing when it has local changes) and a created branch. */
export const worktreeAddHandler: LocalHandler<'worktree.add'> = {
  type: 'worktree.add',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: addSchema,
  describe: (p: WorktreeAddParams) =>
    message('worktree.add.describe', `Add worktree ${p.path}`, { path: p.path }),
  touches: () => ['refs'],
  refsTouched: (p) => (p.newBranch === undefined ? [] : [must(branchRef(p.newBranch))]),
  discardsWorktree: () => false,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const created = p.newBranch === undefined ? undefined : must(branchRef(p.newBranch));
    const wt = await ctx.engine.worktree.add(
      ctx.session.info,
      {
        path: repoPath(p.path),
        ...(p.branch === undefined ? {} : { branch: must(branchRef(p.branch)) }),
        ...(created === undefined ? {} : { newBranch: created }),
        ...(p.commitish === undefined ? {} : { commitish: rev(p.commitish) }),
        detach: p.detach,
        force: p.force,
      },
      opts(ctx),
    );
    if (!wt.ok) return wt;
    return ok({
      path: wt.value.path,
      ...(wt.value.head === undefined ? {} : { head: wt.value.head }),
      ...(wt.value.branch === undefined ? {} : { branch: wt.value.branch }),
      ...(created === undefined ? {} : { createdBranch: created }),
    });
  },
  async undo(ctx, _p, _snap, r) {
    const wt = await findWorktree(ctx, r.path);
    if (!wt.ok) return wt;
    if (wt.value === undefined) return undoConflict('worktree', { path: r.path });
    if (r.createdBranch !== undefined && r.head !== undefined) {
      const b = await expectRef(ctx, r.createdBranch, r.head);
      if (!b.ok) return b;
    }
    const removed = await ctx.engine.worktree.remove(
      ctx.session.info,
      repoPath(r.path),
      { force: false },
      opts(ctx),
    );
    if (!removed.ok)
      return removed.error.code === 'UnstagedChanges'
        ? undoConflict('worktreeDirty', { path: r.path })
        : removed;
    if (r.createdBranch === undefined) return ok(undefined);
    return ctx.engine.branch.delete(
      ctx.session.info,
      { name: must(parseRefName(r.createdBranch)), force: true },
      opts(ctx),
    );
  },
  async redo(ctx, _p, _snap, r) {
    if (r.createdBranch !== undefined) {
      const b = await expectRef(ctx, r.createdBranch, null);
      if (!b.ok) return b;
    }
    const again = await ctx.engine.worktree.add(
      ctx.session.info,
      {
        path: repoPath(r.path),
        ...(r.createdBranch !== undefined
          ? {
              newBranch: must(parseRefName(r.createdBranch)),
              ...(r.head === undefined ? {} : { commitish: rev(r.head) }),
            }
          : r.branch !== undefined
            ? { branch: must(parseRefName(r.branch)) }
            : { detach: true, ...(r.head === undefined ? {} : { commitish: rev(r.head) }) }),
      },
      opts(ctx),
    );
    return again.ok ? ok(r) : again;
  },
};

const removeSchema = z.object({
  path: absPathSchema,
  force: z.boolean().default(false),
  deleteBranch: z.boolean().default(false),
});

/** `worktree.remove`. Undo re-adds it (fresh checkout) and re-creates a deleted branch. */
export const worktreeRemoveHandler: LocalHandler<'worktree.remove'> = {
  type: 'worktree.remove',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: removeSchema,
  describe: (p) =>
    message('worktree.remove.describe', `Remove worktree ${p.path}`, { path: p.path }),
  touches: () => ['refs', 'config'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const wt = await linkedWorktree(ctx, p.path);
    if (!wt.ok) return wt;
    const own = ctx.session.info.worktree;
    if (own !== null && samePath(own, wt.value.path)) {
      return localFail(
        'PreconditionFailed',
        'worktree.current',
        'A worktree cannot remove itself.',
      );
    }
    if (wt.value.locked !== undefined && !p.force) {
      return localFail('PreconditionFailed', 'worktree.locked', 'The worktree is locked.', {
        path: p.path,
      });
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const wt = await linkedWorktree(ctx, p.path);
    if (!wt.ok) return wt;
    const repo = ctx.session.info;
    if (wt.value.locked !== undefined) {
      const u = await ctx.engine.worktree.unlock(repo, wt.value.path, opts(ctx));
      if (!u.ok) return u;
    }
    const removed = await ctx.engine.worktree.remove(
      repo,
      wt.value.path,
      { force: p.force },
      opts(ctx),
    );
    if (!removed.ok) return removed;
    let deleted: DeletedBranch | undefined;
    if (p.deleteBranch && wt.value.branch !== undefined && wt.value.head !== undefined) {
      const d = await ctx.engine.branch.delete(
        repo,
        { name: wt.value.branch, force: p.force },
        opts(ctx),
      );
      if (!d.ok) return d;
      deleted = { ref: wt.value.branch, oid: wt.value.head };
    }
    return ok({
      path: wt.value.path,
      ...(wt.value.head === undefined ? {} : { head: wt.value.head }),
      ...(wt.value.branch === undefined ? {} : { branch: wt.value.branch }),
      ...(wt.value.locked === undefined ? {} : { locked: wt.value.locked }),
      ...(deleted === undefined ? {} : { deletedBranch: deleted }),
    });
  },
  async undo(ctx, _p, _snap, r) {
    const repo = ctx.session.info;
    const existing = await findWorktree(ctx, r.path);
    if (!existing.ok) return existing;
    if (existing.value !== undefined) return undoConflict('worktree', { path: r.path });
    if (r.deletedBranch !== undefined) {
      const ref = await expectRef(ctx, r.deletedBranch.ref, null);
      if (!ref.ok) return ref;
      const oid = must(parseOid(r.deletedBranch.oid));
      const c = await ctx.engine.refUpdate.update(
        repo,
        ref.value,
        oid,
        null,
        'git-averse: undo worktree.remove',
        opts(ctx),
      );
      if (!c.ok) return c;
    }
    const added = await ctx.engine.worktree.add(
      repo,
      {
        path: repoPath(r.path),
        ...(r.branch !== undefined
          ? { branch: must(parseRefName(r.branch)) }
          : { detach: true, ...(r.head === undefined ? {} : { commitish: rev(r.head) }) }),
      },
      opts(ctx),
    );
    if (!added.ok) return added;
    if (r.locked === undefined) return ok(undefined);
    return ctx.engine.worktree.lock(repo, added.value.path, r.locked.reason, opts(ctx));
  },
  async redo(ctx, p, _snap, r) {
    const wt = await linkedWorktree(ctx, r.path);
    if (!wt.ok)
      return wt.error.code === 'NotFound' ? undoConflict('worktree', { path: r.path }) : wt;
    const repo = ctx.session.info;
    if (wt.value.locked !== undefined) {
      const u = await ctx.engine.worktree.unlock(repo, wt.value.path, opts(ctx));
      if (!u.ok) return u;
    }
    const removed = await ctx.engine.worktree.remove(
      repo,
      wt.value.path,
      { force: p.force },
      opts(ctx),
    );
    if (!removed.ok) return removed;
    if (r.deletedBranch !== undefined) {
      const d = await ctx.engine.branch.delete(
        repo,
        { name: must(parseRefName(r.deletedBranch.ref)), force: true },
        opts(ctx),
      );
      if (!d.ok) return d;
    }
    return ok(r);
  },
};

const lockSchema = z.object({ path: absPathSchema, reason: shortTextSchema.optional() });

async function setLock(
  ctx: CommandContext,
  path: string,
  locked: boolean,
  reason?: string,
): AsyncResult<void> {
  const repo = ctx.session.info;
  const p = repoPath(path);
  return locked
    ? ctx.engine.worktree.lock(repo, p, reason, opts(ctx))
    : ctx.engine.worktree.unlock(repo, p, opts(ctx));
}

async function expectLock(
  ctx: CommandContext,
  path: string,
  locked: boolean,
): AsyncResult<Worktree> {
  const wt = await findWorktree(ctx, path);
  if (!wt.ok) return wt;
  if (wt.value === undefined || (wt.value.locked !== undefined) !== locked) {
    return undoConflict('worktreeLock', { path });
  }
  return ok(wt.value);
}

function lockResult(wt: Worktree): WorktreeLockResult {
  const reason = wt.locked?.reason;
  return {
    path: wt.path,
    wasLocked: wt.locked !== undefined,
    ...(reason === undefined ? {} : { previousReason: reason }),
  };
}

/** `worktree.lock` (protects it from `prune`). */
export const worktreeLockHandler: LocalHandler<'worktree.lock'> = {
  type: 'worktree.lock',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: true,
  schema: lockSchema,
  describe: (p) => message('worktree.lock.describe', `Lock worktree ${p.path}`, { path: p.path }),
  touches: () => ['refs'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const wt = await linkedWorktree(ctx, p.path);
    if (!wt.ok) return wt;
    if (wt.value.locked !== undefined) {
      return localFail(
        'PreconditionFailed',
        'worktree.alreadyLocked',
        'The worktree is already locked.',
        { path: p.path },
      );
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const wt = await linkedWorktree(ctx, p.path);
    if (!wt.ok) return wt;
    const r = await setLock(ctx, wt.value.path, true, p.reason);
    return r.ok ? ok(lockResult(wt.value)) : r;
  },
  async undo(ctx, _p, _snap, r) {
    const wt = await expectLock(ctx, r.path, true);
    if (!wt.ok) return wt;
    return setLock(ctx, r.path, false);
  },
  async redo(ctx, p, _snap, r) {
    const wt = await expectLock(ctx, r.path, false);
    if (!wt.ok) return wt;
    const x = await setLock(ctx, r.path, true, p.reason);
    return x.ok ? ok(r) : x;
  },
};

const unlockSchema = z.object({ path: absPathSchema });

/** `worktree.unlock`. Undo locks it again with the old reason. */
export const worktreeUnlockHandler: LocalHandler<'worktree.unlock'> = {
  type: 'worktree.unlock',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: true,
  schema: unlockSchema,
  describe: (p) =>
    message('worktree.unlock.describe', `Unlock worktree ${p.path}`, { path: p.path }),
  touches: () => ['refs'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const wt = await linkedWorktree(ctx, p.path);
    if (!wt.ok) return wt;
    if (wt.value.locked === undefined) {
      return localFail('PreconditionFailed', 'worktree.notLocked', 'The worktree is not locked.', {
        path: p.path,
      });
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const wt = await linkedWorktree(ctx, p.path);
    if (!wt.ok) return wt;
    const r = await setLock(ctx, wt.value.path, false);
    return r.ok ? ok(lockResult(wt.value)) : r;
  },
  async undo(ctx, _p, _snap, r) {
    const wt = await expectLock(ctx, r.path, false);
    if (!wt.ok) return wt;
    return setLock(ctx, r.path, true, r.previousReason);
  },
  async redo(ctx, _p, _snap, r) {
    const wt = await expectLock(ctx, r.path, true);
    if (!wt.ok) return wt;
    const x = await setLock(ctx, r.path, false);
    return x.ok ? ok(r) : x;
  },
};

/** `worktree.prune`: not undoable (the administrative data of missing worktrees is gone). */
export const worktreePruneHandler: LocalHandler<'worktree.prune'> = {
  type: 'worktree.prune',
  kind: 'local',
  undoable: false,
  cancellable: 'queued-only',
  allowDuringOperation: true,
  schema: z.object({}).strict(),
  describe: () => message('worktree.prune.describe', 'Prune missing worktrees'),
  touches: () => ['refs'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  execute: (ctx) => unit(ctx.engine.worktree.prune(ctx.session.info, opts(ctx))),
};

/** The worktree handlers. */
export const worktreeHandlers: readonly CommandHandler[] = [
  worktreeAddHandler,
  worktreeRemoveHandler,
  worktreeLockHandler,
  worktreeUnlockHandler,
  worktreePruneHandler,
];

/**
 * Submodule commands (F-067): add, init, update, remove. Undo restores `.gitmodules`, the index
 * and the submodule configuration; submodule working directories are not restored (a removed
 * submodule comes back as a fresh clone checked out at the recorded commit).
 */
import { z } from 'zod';

import { parseRepoRelativePath, type RepoRelativePath, type Submodule } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, CommandHandler, RepoSnapshot } from '../../commands/index.js';
import {
  localFail,
  message,
  must,
  noWarnings,
  opts,
  relPathSchema,
  shortTextSchema,
  undoConflict,
  unit,
} from '../internal/support.js';
import { checkBackup, restoreIndex, restoreWorktree } from '../internal/undo.js';

import type { LocalHandler } from './handler.js';

const gitmodules = [{ path: '.gitmodules' }];

function rel(path: string): RepoRelativePath {
  return must(parseRepoRelativePath(path.replace(/\/+$/, '')));
}

async function listSubmodules(ctx: CommandContext): AsyncResult<readonly Submodule[]> {
  return ctx.engine.submodule.list(ctx.session.info, opts(ctx));
}

async function submoduleAt(ctx: CommandContext, path: string): AsyncResult<Submodule> {
  const listed = await listSubmodules(ctx);
  if (!listed.ok) return listed;
  const want = path.replace(/\/+$/, '');
  const found = listed.value.find((s) => s.path === want);
  if (found === undefined)
    return localFail('NotFound', 'submodule.missing', 'No such submodule.', { path });
  return ok(found);
}

/** The clone URL git uses for `name`: the local config, else `.gitmodules`. */
async function urlOf(ctx: CommandContext, sub: Submodule): AsyncResult<string | undefined> {
  const configured = await ctx.engine.config.get(
    ctx.session.info,
    `submodule.${sub.name}.url`,
    opts(ctx),
  );
  if (!configured.ok) return configured;
  return ok(configured.value ?? sub.url);
}

/** After removing or re-adding: the index and `.gitmodules` as in the snapshot. */
async function restoreModules(ctx: CommandContext, snap: RepoSnapshot): AsyncResult<void> {
  const i = await restoreIndex(ctx, snap);
  if (!i.ok) return i;
  return restoreWorktree(ctx, snap, gitmodules);
}

const urlSchema = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => !s.startsWith('-') && s.trim() === s && !s.includes('\0'), 'a URL or path');

const addSchema = z.object({
  url: urlSchema,
  path: relPathSchema,
  name: shortTextSchema.refine((s) => s !== '' && !s.startsWith('-'), 'a name').optional(),
  branch: shortTextSchema.refine((s) => s !== '' && !s.startsWith('-'), 'a branch').optional(),
});

/** `submodule.add`. Undo removes it again and restores `.gitmodules` and the index. */
export const submoduleAddHandler: LocalHandler<'submodule.add'> = {
  type: 'submodule.add',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: addSchema,
  describe: (p) => message('submodule.add.describe', `Add submodule ${p.path}`, { path: p.path }),
  touches: () => ['index', 'worktree', 'config'],
  refsTouched: () => [],
  discardsWorktree: () => gitmodules,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const r = await ctx.engine.submodule.add(
      ctx.session.info,
      {
        url: p.url,
        path: rel(p.path),
        ...(p.name === undefined ? {} : { name: p.name }),
        ...(p.branch === undefined ? {} : { branch: p.branch }),
      },
      opts(ctx),
    );
    return r.ok ? ok({ name: r.value.name, path: r.value.path, url: p.url }) : r;
  },
  async undo(ctx, _p, snap, r) {
    const b = await checkBackup(snap);
    if (!b.ok) return b;
    const sub = await submoduleAt(ctx, r.path);
    if (!sub.ok)
      return sub.error.code === 'NotFound' ? undoConflict('submodule', { path: r.path }) : sub;
    const removed = await ctx.engine.submodule.remove(ctx.session.info, rel(r.path), opts(ctx));
    if (!removed.ok) return removed;
    return restoreModules(ctx, snap);
  },
  async redo(ctx, p, _snap, r) {
    const listed = await listSubmodules(ctx);
    if (!listed.ok) return listed;
    if (listed.value.some((s) => s.path === r.path))
      return undoConflict('submodule', { path: r.path });
    const again = await submoduleAddHandler.execute(ctx, p);
    return again.ok ? ok(r) : again;
  },
};

const initSchema = z.object({ paths: z.array(relPathSchema).min(1).optional() });

function selected(subs: readonly Submodule[], paths: readonly string[] | undefined): Submodule[] {
  if (paths === undefined) return [...subs];
  const want = new Set(paths.map((p) => p.replace(/\/+$/, '')));
  return subs.filter((s) => want.has(s.path));
}

async function unsetIfSet(ctx: CommandContext, key: string): AsyncResult<void> {
  const v = await ctx.engine.config.get(ctx.session.info, key, opts(ctx));
  if (!v.ok) return v;
  if (v.value === null) return ok(undefined);
  return ctx.engine.config.unset(ctx.session.info, key, 'local', opts(ctx));
}

/** `submodule.init`: registers URLs in the local config; undo unregisters what it added. */
export const submoduleInitHandler: LocalHandler<'submodule.init'> = {
  type: 'submodule.init',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: initSchema,
  describe: () => message('submodule.init.describe', 'Initialise submodules'),
  touches: () => ['config'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const before = await listSubmodules(ctx);
    if (!before.ok) return before;
    const fresh = selected(before.value, p.paths).filter((s) => s.state === 'uninitialized');
    const r = await ctx.engine.submodule.init(
      ctx.session.info,
      p.paths === undefined ? undefined : p.paths.map(rel),
      opts(ctx),
    );
    if (!r.ok) return r;
    return ok({ initialized: fresh.map((s) => ({ name: s.name, path: s.path })) });
  },
  async undo(ctx, _p, _snap, r) {
    for (const s of r.initialized) {
      for (const key of [`submodule.${s.name}.url`, `submodule.${s.name}.active`]) {
        const u = await unsetIfSet(ctx, key);
        if (!u.ok) return u;
      }
    }
    return ok(undefined);
  },
  async redo(ctx, _p, _snap, r) {
    if (r.initialized.length === 0) return ok(r);
    const x = await ctx.engine.submodule.init(
      ctx.session.info,
      r.initialized.map((s) => rel(s.path)),
      opts(ctx),
    );
    return x.ok ? ok(r) : x;
  },
};

const updateSchema = z.object({
  paths: z.array(relPathSchema).min(1).optional(),
  init: z.boolean().default(true),
  recursive: z.boolean().default(false),
});

/** `submodule.update`: not undoable (submodule checkouts are not snapshotted). */
export const submoduleUpdateHandler: LocalHandler<'submodule.update'> = {
  type: 'submodule.update',
  kind: 'local',
  undoable: false,
  cancellable: 'cooperative',
  schema: updateSchema,
  describe: () => message('submodule.update.describe', 'Update submodules'),
  touches: () => ['worktree', 'config'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  execute: (ctx, p) =>
    unit(
      ctx.engine.submodule.update(
        ctx.session.info,
        {
          ...(p.paths === undefined ? {} : { paths: p.paths.map(rel) }),
          init: p.init,
          recursive: p.recursive,
        },
        opts(ctx),
      ),
    ),
};

const removeSchema = z.object({ path: relPathSchema });

/**
 * `submodule.remove`: deinit, remove the files and clean `.gitmodules`/config. Undo clones it
 * again, restores index and `.gitmodules` and checks the recorded commit out.
 */
export const submoduleRemoveHandler: LocalHandler<'submodule.remove'> = {
  type: 'submodule.remove',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: removeSchema,
  describe: (p) =>
    message('submodule.remove.describe', `Remove submodule ${p.path}`, { path: p.path }),
  touches: () => ['index', 'worktree', 'config'],
  refsTouched: () => [],
  discardsWorktree: () => gitmodules,
  async preconditions(ctx, p) {
    const sub = await submoduleAt(ctx, p.path);
    return sub.ok ? ok([]) : sub;
  },
  async execute(ctx, p) {
    const sub = await submoduleAt(ctx, p.path);
    if (!sub.ok) return sub;
    const url = await urlOf(ctx, sub.value);
    if (!url.ok) return url;
    const r = await ctx.engine.submodule.remove(ctx.session.info, rel(p.path), opts(ctx));
    if (!r.ok) return r;
    return ok({
      name: sub.value.name,
      path: sub.value.path,
      ...(url.value === undefined ? {} : { url: url.value }),
    });
  },
  async undo(ctx, _p, snap, r) {
    if (r.url === undefined) {
      return localFail(
        'Unsupported',
        'submodule.noUrl',
        'The submodule had no URL to clone it again from.',
      );
    }
    const b = await checkBackup(snap);
    if (!b.ok) return b;
    const listed = await listSubmodules(ctx);
    if (!listed.ok) return listed;
    if (listed.value.some((s) => s.path === r.path))
      return undoConflict('submodule', { path: r.path });
    const repo = ctx.session.info;
    const added = await ctx.engine.submodule.add(
      repo,
      { url: r.url, path: rel(r.path), name: r.name },
      opts(ctx),
    );
    if (!added.ok) return added;
    const restored = await restoreModules(ctx, snap);
    if (!restored.ok) return restored;
    return ctx.engine.submodule.update(repo, { paths: [rel(r.path)], init: true }, opts(ctx));
  },
  async redo(ctx, _p, _snap, r) {
    const sub = await submoduleAt(ctx, r.path);
    if (!sub.ok)
      return sub.error.code === 'NotFound' ? undoConflict('submodule', { path: r.path }) : sub;
    const x = await ctx.engine.submodule.remove(ctx.session.info, rel(r.path), opts(ctx));
    return x.ok ? ok(r) : x;
  },
};

/** The submodule handlers. */
export const submoduleHandlers: readonly CommandHandler[] = [
  submoduleAddHandler,
  submoduleInitHandler,
  submoduleUpdateHandler,
  submoduleRemoveHandler,
];

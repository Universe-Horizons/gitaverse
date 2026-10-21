/**
 * Hooks management (F-065): `core.hooksPath` and enabling/disabling single hooks. Undo puts the
 * previous state back, refusing when it changed since.
 */
import { z } from 'zod';

import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, CommandHandler } from '../../commands/index.js';
import {
  localFail,
  message,
  noWarnings,
  opts,
  shortTextSchema,
  undoConflict,
} from '../internal/support.js';

import type { LocalHandler } from './handler.js';

/** The config key of the hooks directory (as `git config --list` prints it). */
export const hooksPathKey = 'core.hookspath';

/** The `core.hooksPath` value in the repository's local config (`null`: not set there). */
export async function localHooksPath(ctx: CommandContext): AsyncResult<string | null> {
  const listed = await ctx.engine.config.list(ctx.session.info, opts(ctx));
  if (!listed.ok) return listed;
  let value: string | null = null;
  for (const e of listed.value)
    if (e.scope === 'local' && e.key.toLowerCase() === hooksPathKey) value = e.value;
  return ok(value);
}

async function writeHooksPath(
  ctx: CommandContext,
  from: string | null,
  to: string | null,
): AsyncResult<void> {
  if (from === to) return ok(undefined);
  const repo = ctx.session.info;
  return to === null
    ? ctx.engine.config.unset(repo, 'core.hooksPath', 'local', opts(ctx))
    : ctx.engine.config.set(repo, 'core.hooksPath', to, 'local', opts(ctx));
}

async function swapHooksPath(
  ctx: CommandContext,
  expected: string | null,
  next: string | null,
): AsyncResult<void> {
  const now = await localHooksPath(ctx);
  if (!now.ok) return now;
  if (now.value !== expected) return undoConflict('config', { key: hooksPathKey });
  return writeHooksPath(ctx, expected, next);
}

const pathSchema = z.object({
  path: shortTextSchema
    .refine((s) => s !== '' && s.trim() === s, 'a path without edge spaces')
    .nullable(),
});

/** `hooks.setHooksPath` (local config); `null` goes back to `.git/hooks`. */
export const hooksSetPathHandler: LocalHandler<'hooks.setHooksPath'> = {
  type: 'hooks.setHooksPath',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: true,
  schema: pathSchema,
  describe: (p) =>
    p.path === null
      ? message('hooks.resetPath.describe', 'Use the default hooks directory')
      : message('hooks.setPath.describe', `Use hooks from ${p.path}`, { path: p.path }),
  touches: () => ['config'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  async execute(ctx, p) {
    const previous = await localHooksPath(ctx);
    if (!previous.ok) return previous;
    const w = await writeHooksPath(ctx, previous.value, p.path);
    return w.ok ? ok({ previous: previous.value, path: p.path }) : w;
  },
  undo: (ctx, _p, _snap, r) => swapHooksPath(ctx, r.path, r.previous),
  async redo(ctx, _p, _snap, r) {
    const x = await swapHooksPath(ctx, r.previous, r.path);
    return x.ok ? ok(r) : x;
  },
};

const hookName = z
  .string()
  .min(1)
  .max(255)
  .refine((s) => /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(s) && !s.endsWith('.sample'), 'a hook name');

const enabledSchema = z.object({ name: hookName, enabled: z.boolean() });

async function hookState(ctx: CommandContext, name: string): AsyncResult<boolean> {
  const listed = await ctx.engine.hooks.list(ctx.session.info, opts(ctx));
  if (!listed.ok) return listed;
  const hook = listed.value.find((h) => h.name === name);
  if (hook === undefined) return localFail('NotFound', 'hooks.missing', 'No such hook.', { name });
  return ok(hook.enabled);
}

async function swapEnabled(
  ctx: CommandContext,
  name: string,
  expected: boolean,
  next: boolean,
): AsyncResult<void> {
  if (expected === next) return ok(undefined);
  const now = await hookState(ctx, name);
  if (!now.ok) return now;
  if (now.value !== expected) return undoConflict('hook', { name });
  return ctx.engine.hooks.setEnabled(ctx.session.info, name, next, opts(ctx));
}

/** `hooks.setEnabled`: renames the hook to or from `<name>.sample`. */
export const hooksSetEnabledHandler: LocalHandler<'hooks.setEnabled'> = {
  type: 'hooks.setEnabled',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: true,
  schema: enabledSchema,
  describe: (p) =>
    p.enabled
      ? message('hooks.enable.describe', `Enable hook ${p.name}`, { name: p.name })
      : message('hooks.disable.describe', `Disable hook ${p.name}`, { name: p.name }),
  touches: () => ['config'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const s = await hookState(ctx, p.name);
    return s.ok ? ok([]) : s;
  },
  async execute(ctx, p) {
    const was = await hookState(ctx, p.name);
    if (!was.ok) return was;
    if (was.value !== p.enabled) {
      const r = await ctx.engine.hooks.setEnabled(ctx.session.info, p.name, p.enabled, opts(ctx));
      if (!r.ok) return r;
    }
    return ok({ name: p.name, wasEnabled: was.value, enabled: p.enabled });
  },
  undo: (ctx, _p, _snap, r) => swapEnabled(ctx, r.name, r.enabled, r.wasEnabled),
  async redo(ctx, _p, _snap, r) {
    const x = await swapEnabled(ctx, r.name, r.wasEnabled, r.enabled);
    return x.ok ? ok(r) : x;
  },
};

/** The hooks handlers. */
export const hooksHandlers: readonly CommandHandler[] = [
  hooksSetPathHandler,
  hooksSetEnabledHandler,
];

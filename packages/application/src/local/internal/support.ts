/**
 * Helpers shared by the local command handlers and services: errors, parameter schemas, name and
 * path conversion, small engine reads.
 */
import { z } from 'zod';

import {
  parseOid,
  parseRefName,
  parseRepoPath,
  parseRepoRelativePath,
  parseRevspec,
  type HeadState,
  type HunkSelection,
  type Oid,
  type Ref,
  type RefName,
  type RepoRelativePath,
  type Revspec,
  type StashRef,
} from '@git-averse/domain';
import {
  AppError,
  err,
  invariant,
  ok,
  type AsyncResult,
  type ErrorCode,
  type ErrorDetails,
  type Message,
  type Result,
} from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type { CommandContext, Warning } from '../../commands/index.js';
import type { HunkSelectionParams, LocalPathList } from '../types.js';

/** Builds an `AppError` with a `local.*` message key. */
export function localError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): AppError {
  return AppError.create({
    code,
    message: { key: `local.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
  });
}

/** `Err` shorthand of {@link localError}. */
export function localFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(localError(code, key, fallback, details));
}

/** `UndoConflict`: the repository changed since the command; nothing was changed. */
export function undoConflict<T = never>(what: string, details?: ErrorDetails): Result<T> {
  return localFail('UndoConflict', 'undo.conflict', 'The repository changed since the operation.', {
    ...details,
    what,
  });
}

/** A `local.*` message. */
export function message(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): Message {
  return params === undefined
    ? { key: `local.${key}`, fallback }
    : { key: `local.${key}`, fallback, params };
}

/** A warning with a `local.*` message. */
export function warning(
  code: string,
  fallback: string,
  details?: Readonly<Record<string, string | number | boolean>>,
): Warning {
  return {
    code,
    message: message(code, fallback),
    ...(details === undefined ? {} : { details }),
  };
}

/** `Ok(undefined)` for a successful port call (command results are JSON: no `void`). */
export async function unit(p: AsyncResult<void>): AsyncResult<undefined> {
  const r = await p;
  return r.ok ? ok(undefined) : r;
}

/** `ok([])` for handlers without preconditions of their own. */
export const noWarnings = (): AsyncResult<readonly Warning[]> => Promise.resolve(ok([]));

/** Call options of a handler context. */
export function opts(ctx: CommandContext): { readonly signal: AbortSignal } {
  return { signal: ctx.signal };
}

/** True when `s` has no NUL and no control characters other than TAB, LF and CR. */
function isCleanText(s: string): boolean {
  // eslint-disable-next-line no-control-regex -- rejecting control characters is the point
  return !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(s);
}

/** True for a valid repository-relative path (a trailing `/` of a directory is allowed). */
export function isRelativePath(s: string): boolean {
  const trimmed = s.endsWith('/') ? s.replace(/\/+$/, '') : s;
  return trimmed !== '' && parseRepoRelativePath(trimmed).ok;
}

/** Zod schema of a repository-relative path. */
export const relPathSchema = z
  .string()
  .min(1)
  .max(4096)
  .refine(isRelativePath, 'a repository-relative path without `..`, NUL or a leading `/`');

/** Zod schema of a non-empty path list or `'all'`. */
export const pathListSchema = z.union([
  z.literal('all'),
  z.array(relPathSchema).min(1).max(100_000),
]);

/** Zod schema of a native absolute path. */
export const absPathSchema = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => parseRepoPath(s).ok, 'an absolute path');

/** Zod schema of a revision (`HEAD~1`, an object id, a ref name). */
export const revSchema = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => parseRevspec(s).ok, 'a revision');

/** Zod schema of an object id. */
export const oidSchema = z
  .string()
  .refine((s) => parseOid(s).ok, 'an object id')
  .transform((s) => s.toLowerCase());

/** Zod schema of a commit or tag message (non-empty, no NUL or control characters). */
export const messageSchema = z
  .string()
  .max(1_000_000)
  .refine((s) => s.trim() !== '', 'a non-empty message')
  .refine(isCleanText, 'no NUL or control characters');

/** Zod schema of a short text (a stash message, a lock reason). */
export const shortTextSchema = z.string().max(4096).refine(isCleanText, 'no control characters');

/** Zod schema of a hunk selection. */
export const selectionSchema = z.object({
  path: relPathSchema,
  hunks: z
    .array(
      z.object({
        index: z.number().int().min(0),
        lines: z.array(z.number().int().min(0)).min(1).optional(),
      }),
    )
    .min(1),
});

/** Zod schema of the context lines of a diff a selection was made on. */
export const contextSchema = z.number().int().min(0).max(1000).default(3);

/** Short names starting with `-` would read as options (git refuses them as branch names). */
function dashed(full: string, prefix: string): boolean {
  return full.slice(prefix.length).startsWith('-');
}

/** Full ref name of a branch (`x` → `refs/heads/x`). */
export function branchRef(name: string): Result<RefName> {
  const full = name.startsWith('refs/') ? name : `refs/heads/${name}`;
  if (!full.startsWith('refs/heads/') || dashed(full, 'refs/heads/')) {
    return localFail('InvalidArgument', 'branchName', 'Not a local branch name.', { name });
  }
  return parseRefName(full);
}

/** Full ref name of a remote-tracking branch (`origin/x` → `refs/remotes/origin/x`). */
export function remoteRef(name: string): Result<RefName> {
  const full = name.startsWith('refs/') ? name : `refs/remotes/${name}`;
  if (!full.startsWith('refs/remotes/') || dashed(full, 'refs/remotes/')) {
    return localFail('InvalidArgument', 'remoteBranchName', 'Not a remote-tracking branch.', {
      name,
    });
  }
  return parseRefName(full);
}

/** Full ref name of a tag (`v1` → `refs/tags/v1`). */
export function tagRef(name: string): Result<RefName> {
  const full = name.startsWith('refs/') ? name : `refs/tags/${name}`;
  if (!full.startsWith('refs/tags/') || dashed(full, 'refs/tags/')) {
    return localFail('InvalidArgument', 'tagName', 'Not a tag name.', { name });
  }
  return parseRefName(full);
}

/** Schema refinement: the name is valid once completed by `toRef`. */
export function refNameSchema(toRef: (name: string) => Result<RefName>) {
  return z
    .string()
    .min(1)
    .max(1024)
    .refine((s) => toRef(s).ok, 'a valid ref name');
}

/** Unwraps a value the schema already validated (a defect when it does not hold). */
export function must<T>(r: Result<T>): T {
  // Callers pass values their zod schema already validated with the same parser; a failure is
  // a defect (the executor converts it to `Internal`).
  invariant(r.ok, 'a validated parameter was rejected by its parser');
  return r.value;
}

/** Literal pathspecs of repository-relative paths (`'all'` → the whole tree). */
export function pathspecs(paths: LocalPathList | undefined): readonly Pathspec[] {
  if (paths === undefined || paths === 'all') return [{ path: '.' }];
  return paths.map((path) => ({ path }));
}

/** The domain `HunkSelection` of validated selection params. */
export function toSelection(p: HunkSelectionParams): HunkSelection {
  const path: RepoRelativePath = must(parseRepoRelativePath(p.path));
  return {
    path,
    hunks: p.hunks.map((h) =>
      h.lines === undefined ? { index: h.index } : { index: h.index, lines: h.lines },
    ),
  };
}

/** A validated revision. */
export function rev(s: string): Revspec {
  return must(parseRevspec(s));
}

/** Current HEAD. */
export async function readHead(ctx: CommandContext): AsyncResult<HeadState> {
  return ctx.engine.discovery.head(ctx.session.info, opts(ctx));
}

/** Current HEAD, which must be born (has a commit). */
export async function bornHead(
  ctx: CommandContext,
): AsyncResult<HeadState & { readonly oid: Oid }> {
  const h = await readHead(ctx);
  if (!h.ok) return h;
  const oid = h.value.oid;
  if (oid === undefined) {
    return localFail('PreconditionFailed', 'unbornHead', 'The repository has no commits yet.');
  }
  return ok({ ...h.value, oid });
}

/** Resolves a revision to a commit id. */
export async function resolveCommit(ctx: CommandContext, target: string): AsyncResult<Oid> {
  const r = parseRevspec(target);
  if (!r.ok) return r;
  return ctx.engine.log.revParse(ctx.session.info, r.value, opts(ctx));
}

/** The ref named `name` exactly, or `undefined`. */
export async function findRef(ctx: CommandContext, name: RefName): AsyncResult<Ref | undefined> {
  const listed = await ctx.engine.refs.list(ctx.session.info, { patterns: [name] }, opts(ctx));
  if (!listed.ok) return listed;
  return ok(listed.value.find((r) => r.name === name));
}

/** The stash entries, ordered by index. */
export async function stashList(ctx: CommandContext): AsyncResult<readonly StashRef[]> {
  const r = await ctx.engine.refs.stashes(ctx.session.info, opts(ctx));
  if (!r.ok) return r;
  return ok([...r.value].sort((a, b) => a.index - b.index));
}

/** The stash entry at `index`. */
export async function stashAt(ctx: CommandContext, index: number): AsyncResult<StashRef> {
  const list = await stashList(ctx);
  if (!list.ok) return list;
  const entry = list.value.find((s) => s.index === index);
  if (entry === undefined) {
    return localFail('NotFound', 'stashMissing', 'No such stash entry.', { index });
  }
  return ok(entry);
}

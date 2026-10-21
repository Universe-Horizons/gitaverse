/**
 * Helpers shared by the rewrite handlers and services: errors and messages, parameter schemas,
 * name and path conversion, small engine reads.
 */
import { z } from 'zod';

import {
  parseOid,
  parseRefName,
  parseRepoRelativePath,
  parseRevspec,
  type HeadState,
  type Oid,
  type RefName,
  type RepoRelativePath,
  type RepositoryInfo,
  type Revspec,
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

import type { CommandContext, Warning } from '../../commands/index.js';
import type { ConflictEntry } from '../ports.js';
import type { ConflictSummary, RewriteHead } from '../types.js';

/** Builds an `AppError` with a `rewrite.*` message key. */
export function rewriteError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): AppError {
  return AppError.create({
    code,
    message: { key: `rewrite.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
  });
}

/** `Err` shorthand of {@link rewriteError}. */
export function rewriteFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(rewriteError(code, key, fallback, details));
}

/** `UndoConflict`: the repository changed since the operation; nothing was changed. */
export function undoConflict<T = never>(what: string, details?: ErrorDetails): Result<T> {
  return rewriteFail(
    'UndoConflict',
    'undo.conflict',
    'The repository changed since the operation.',
    { ...details, what },
  );
}

/** A `rewrite.*` message. */
export function message(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): Message {
  return params === undefined
    ? { key: `rewrite.${key}`, fallback }
    : { key: `rewrite.${key}`, fallback, params };
}

/** A warning with a `rewrite.*` message. */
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

/** `ok([])` for handlers without preconditions of their own. */
export const noWarnings = (): AsyncResult<readonly Warning[]> => Promise.resolve(ok([]));

/** Call options of a handler context. */
export function opts(ctx: CommandContext): { readonly signal: AbortSignal } {
  return { signal: ctx.signal };
}

/** `Cancelled`/`Timeout` stop a flow even where other failures are tolerated. */
export function isAbort(e: AppError): boolean {
  return e.code === 'Cancelled' || e.code === 'Timeout';
}

/** Unwraps a value a schema already validated (a defect when it does not hold). */
export function must<T>(r: Result<T>): T {
  // Callers pass values their zod schema validated with the same parser; a failure is a defect
  // (the executor converts it to `Internal`).
  invariant(r.ok, 'a validated parameter was rejected by its parser');
  return r.value;
}

/** A validated revision. */
export function rev(s: string): Revspec {
  return must(parseRevspec(s));
}

/** A validated object id. */
export function oidOf(s: string): Oid {
  return must(parseOid(s));
}

/** True when `s` has no NUL and no control characters other than TAB, LF and CR. */
export function isCleanText(s: string): boolean {
  // eslint-disable-next-line no-control-regex -- rejecting control characters is the point
  return !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(s);
}

/** Zod schema of a revision (`HEAD~1`, an object id, a branch name). */
export const revSchema = z
  .string()
  .min(1)
  .max(1024)
  .refine((s) => parseRevspec(s).ok, 'a revision');

/** Zod schema of a full object id (lower-cased). */
export const oidSchema = z
  .string()
  .refine((s) => parseOid(s).ok, 'an object id')
  .transform((s) => s.toLowerCase());

/** Zod schema of a commit message (non-empty, no NUL or control characters). */
export const messageSchema = z
  .string()
  .max(1_000_000)
  .refine((s) => s.trim() !== '', 'a non-empty message')
  .refine(isCleanText, 'no NUL or control characters');

/** True for a valid repository-relative path. */
export function isRelativePath(s: string): boolean {
  return s !== '' && parseRepoRelativePath(s).ok;
}

/** Zod schema of a repository-relative path. */
export const relPathSchema = z
  .string()
  .min(1)
  .max(4096)
  .refine(isRelativePath, 'a repository-relative path without `..`, NUL or a leading `/`');

/** Short names starting with `-` would read as options. */
function dashed(full: string, prefix: string): boolean {
  return full.slice(prefix.length).startsWith('-');
}

/** Full ref name of a local branch (`x` → `refs/heads/x`). */
export function branchRef(name: string): Result<RefName> {
  const full = name.startsWith('refs/') ? name : `refs/heads/${name}`;
  if (!full.startsWith('refs/heads/') || dashed(full, 'refs/heads/')) {
    return rewriteFail('InvalidArgument', 'branchName', 'Not a local branch name.', { name });
  }
  return parseRefName(full);
}

/** Full ref name of a tag (`v1` → `refs/tags/v1`). */
export function tagRef(name: string): Result<RefName> {
  const full = name.startsWith('refs/') ? name : `refs/tags/${name}`;
  if (!full.startsWith('refs/tags/') || dashed(full, 'refs/tags/')) {
    return rewriteFail('InvalidArgument', 'tagName', 'Not a tag name.', { name });
  }
  return parseRefName(full);
}

/** Zod schema of a name that `toRef` completes into a valid ref. */
export function refNameSchema(toRef: (name: string) => Result<RefName>) {
  return z
    .string()
    .min(1)
    .max(1024)
    .refine((s) => toRef(s).ok, 'a valid ref name');
}

/** The short name of a ref for messages (`refs/heads/x` → `x`). */
export function shortRef(ref: string): string {
  for (const p of ['refs/heads/', 'refs/tags/', 'refs/remotes/']) {
    if (ref.startsWith(p)) return ref.slice(p.length);
  }
  return ref;
}

/** Current HEAD. */
export async function readHead(ctx: CommandContext): AsyncResult<HeadState> {
  return ctx.engine.discovery.head(ctx.session.info, opts(ctx));
}

/** Current HEAD, which must be born. */
export async function bornHead(
  ctx: CommandContext,
): AsyncResult<HeadState & { readonly oid: Oid }> {
  const h = await readHead(ctx);
  if (!h.ok) return h;
  const oid = h.value.oid;
  if (oid === undefined) {
    return rewriteFail('PreconditionFailed', 'unbornHead', 'The repository has no commits yet.');
  }
  return ok({ ...h.value, oid });
}

/** HEAD as a result record. */
export function headRecord(h: HeadState): RewriteHead {
  return {
    ref: h.kind === 'detached' || h.ref === undefined ? null : h.ref,
    oid: h.oid ?? null,
  };
}

/** Resolves a revision to a commit id. */
export async function resolveCommit(ctx: CommandContext, target: string): AsyncResult<Oid> {
  const r = parseRevspec(target);
  if (!r.ok) return r;
  return ctx.engine.log.revParse(ctx.session.info, r.value, opts(ctx));
}

/** The JSON form of a conflicted path. */
export function conflictSummary(e: ConflictEntry): ConflictSummary {
  return { path: e.path, kind: e.kind, type: e.type };
}

/** Requires a worktree (rewrite commands need one). */
export function needWorktree(info: RepositoryInfo): Result<void> {
  if (info.worktree === null) {
    return rewriteFail(
      'PreconditionFailed',
      'bareRepository',
      'This needs a working tree; the repository is bare.',
    );
  }
  return ok(undefined);
}

/** A validated repository-relative path. */
export function relPath(s: string): RepoRelativePath {
  return must(parseRepoRelativePath(s));
}

function isWindowsPath(p: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(p) || p.startsWith('\\\\');
}

/**
 * Converts a native or repository-relative path to the repository-relative form (on a Windows
 * worktree backslashes are separators and the root compares case-insensitively).
 *
 * @returns Err with `InvalidArgument` for a path outside the worktree or an invalid one.
 */
export function toRepoRelative(
  info: Pick<RepositoryInfo, 'worktree'>,
  input: string,
): Result<string> {
  const root = info.worktree;
  const windows = root !== null && isWindowsPath(root);
  let s = windows ? input.replace(/\\/g, '/') : input;
  if (s.startsWith('/') || isWindowsPath(input)) {
    const outside = rewriteFail<string>(
      'InvalidArgument',
      'path.outside',
      'The path is outside the worktree.',
      {
        path: input,
      },
    );
    if (root === null) return outside;
    const base = (windows ? root.replace(/\\/g, '/') : root).replace(/\/+$/, '');
    const head = s.slice(0, base.length);
    const same = windows ? head.toLowerCase() === base.toLowerCase() : head === base;
    if (!same || (s.length > base.length && s[base.length] !== '/')) return outside;
    s = s.slice(base.length).replace(/^\/+/, '');
  }
  if (s.startsWith('./')) s = s.slice(2);
  if (!isRelativePath(s)) {
    return rewriteFail('InvalidArgument', 'path.invalid', 'Not a path inside the worktree.', {
      path: input,
    });
  }
  return ok(s);
}

/** {@link toRepoRelative} over a list. */
export function toRepoRelativeList(
  info: Pick<RepositoryInfo, 'worktree'>,
  inputs: readonly string[],
): Result<readonly string[]> {
  const out: string[] = [];
  for (const i of inputs) {
    const r = toRepoRelative(info, i);
    if (!r.ok) return r;
    out.push(r.value);
  }
  return ok(out);
}

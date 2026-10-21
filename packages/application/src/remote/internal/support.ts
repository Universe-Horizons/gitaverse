/**
 * Small helpers shared by the remote handlers and services: errors with `remote.*` message keys,
 * parameter schemas, name checks and engine reads.
 */
import { z } from 'zod';

import {
  parseOid,
  parseRefName,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
} from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type ErrorCode,
  type ErrorDetails,
  type Result,
} from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';

import type { RepositorySession } from '../../session/index.js';

/** Builds an `AppError` with a `remote.*` message key. */
export function remoteError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): AppError {
  return AppError.create({
    code,
    message: { key: `remote.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
  });
}

/** `Err` shorthand of {@link remoteError}. */
export function remoteFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(remoteError(code, key, fallback, details));
}

/** `UndoConflict`: the repository moved on since the command, nothing is changed. */
export function undoConflict<T = never>(what: string, details?: ErrorDetails): Result<T> {
  return remoteFail(
    'UndoConflict',
    'undo.conflict',
    'The repository changed since this operation; it cannot be undone safely.',
    { what, ...details },
  );
}

/** Prefix of the refs this application owns; never touched by remote commands. */
export const internalRefPrefix = 'refs/git-averse/';

// ---------------------------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------------------------

/** Longest remote name accepted (git has no limit; refs and config keys must stay sane). */
const maxRemoteNameLength = 255;

/**
 * Whether `name` is a usable remote name: a valid ref component (git uses it in
 * `refs/remotes/<name>/`), not starting with `-`, no `/` (we never create nested remote
 * namespaces), no `.` alone, no whitespace or control characters.
 */
export function isValidRemoteName(name: string): boolean {
  if (name.length === 0 || name.length > maxRemoteNameLength) return false;
  if (name.startsWith('-') || name.includes('/') || name === '.' || name === '..') return false;
  // eslint-disable-next-line no-control-regex -- control characters are what is refused
  if (/[\s\x00-\x1f\x7f]/.test(name)) return false;
  return parseRefName(`refs/remotes/${name}/x`).ok;
}

/** Zod schema of a remote name. */
export const remoteNameSchema = z
  .string()
  .refine(isValidRemoteName, 'a remote name (no "/", whitespace or leading "-")');

/** Zod schema of a full ref name. */
export const refNameSchema = z
  .string()
  .min(1)
  .refine((s) => parseRefName(s).ok, 'a full ref name');

/** Zod schema of a branch ref (`refs/heads/...`). */
export const branchRefSchema = refNameSchema.refine(
  (s) => s.startsWith('refs/heads/'),
  'a branch ref (refs/heads/...)',
);

/** Zod schema of an object id. */
export const oidSchema = z.string().refine((s) => parseOid(s).ok, 'an object id');

/** Zod schema of a URL or path given to git (no control characters, no leading `-`). */
export const urlSchema = z
  .string()
  .min(1)
  .max(8192)
  // eslint-disable-next-line no-control-regex -- control characters are what is refused
  .refine((s) => !/[\x00-\x1f\x7f]/.test(s), 'no control characters')
  .refine((s) => !s.startsWith('-'), 'must not start with "-"');

/** Parses a ref name known to be valid (validated by a schema); `Err(InvalidArgument)` otherwise. */
export function refName(s: string): Result<RefName> {
  const r = parseRefName(s);
  return r.ok
    ? r
    : remoteFail('InvalidArgument', 'invalidRef', 'This is not a valid ref name.', { ref: s });
}

/** Parses an object id; `Err(InvalidArgument)` otherwise. */
export function oid(s: string): Result<Oid> {
  const r = parseOid(s);
  return r.ok
    ? r
    : remoteFail('InvalidArgument', 'invalidOid', 'This is not a valid object id.', { oid: s });
}

/** The short name of a branch ref (`refs/heads/a/b` → `a/b`). */
export function branchShortName(ref: string): string {
  return ref.startsWith('refs/heads/') ? ref.slice('refs/heads/'.length) : ref;
}

// ---------------------------------------------------------------------------------------------
// Engine reads
// ---------------------------------------------------------------------------------------------

type ReadSide = Pick<GitEngine, 'discovery' | 'refs' | 'config' | 'log'>;

/** Session-like input of the reads below. */
export interface EngineScope {
  readonly session: Pick<RepositorySession, 'info'>;
  readonly engine: ReadSide;
  readonly signal?: AbortSignal | undefined;
}

function callOpts(s: EngineScope): { signal?: AbortSignal } {
  return s.signal === undefined ? {} : { signal: s.signal };
}

/** HEAD of the scope's repository. */
export function readHead(s: EngineScope): AsyncResult<HeadState> {
  return s.engine.discovery.head(s.session.info, callOpts(s));
}

/** The local branch ref `name` (`refs/heads/...`), or `null` when it does not exist. */
export async function readBranch(s: EngineScope, name: string): AsyncResult<Ref | null> {
  const listed = await s.engine.refs.list(s.session.info, { patterns: [name] }, callOpts(s));
  if (!listed.ok) return listed;
  return ok(listed.value.find((r) => r.name === name) ?? null);
}

/**
 * Current object ids of `names` (absent refs are missing from the map). Internal refs are never
 * listed by the engine, so callers never pass them.
 */
export async function readRefs(
  s: EngineScope,
  names: readonly string[],
): AsyncResult<ReadonlyMap<string, Oid>> {
  const out = new Map<string, Oid>();
  if (names.length === 0) return ok(out);
  const wanted = new Set(names);
  // `for-each-ref` patterns match whole ref names (and prefixes ending in `/`); chunked so
  // argv stays small even for a fetch that moved thousands of refs.
  const chunk = 200;
  for (let i = 0; i < names.length; i += chunk) {
    const listed = await s.engine.refs.list(
      s.session.info,
      { patterns: names.slice(i, i + chunk) },
      callOpts(s),
    );
    if (!listed.ok) return listed;
    for (const r of listed.value) if (wanted.has(r.name)) out.set(r.name, r.oid);
  }
  return ok(out);
}

/** The effective value of config `key`, or `null`. */
export function readConfig(s: EngineScope, key: string): AsyncResult<string | null> {
  return s.engine.config.get(s.session.info, key, callOpts(s));
}

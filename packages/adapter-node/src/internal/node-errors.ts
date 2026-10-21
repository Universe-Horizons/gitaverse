/**
 * Conversion of Node.js system errors (`ENOENT`, `EBUSY`, ...) to `AppError` (coding-standards §5:
 * a `catch` converts a known external exception).
 */
import { AppError } from '@git-averse/kernel';

/** The `code` property of a Node.js system error, if any. */
export function errnoCode(e: unknown): string | undefined {
  if (typeof e !== 'object' || e === null) return undefined;
  const code: unknown = (e as { readonly code?: unknown }).code; // property read on an object
  return typeof code === 'string' ? code : undefined;
}

/** True for the `AbortError` Node.js APIs reject with when their signal aborts. */
export function isAbortError(e: unknown): boolean {
  if (typeof e !== 'object' || e === null) return false;
  return errnoCode(e) === 'ABORT_ERR' || (e as { readonly name?: unknown }).name === 'AbortError'; // property read
}

const notFoundCodes: ReadonlySet<string> = new Set(['ENOENT', 'ENOTDIR']);
const transientCodes: ReadonlySet<string> = new Set([
  'EBUSY',
  'EAGAIN',
  'EMFILE',
  'ENFILE',
  'ETIMEDOUT',
]);

/** File system operation names used in messages and `details.op`. */
export type FsOp =
  | 'read'
  | 'write'
  | 'stat'
  | 'readDir'
  | 'mkdir'
  | 'remove'
  | 'realpath'
  | 'rename'
  | 'append'
  | 'watch';

/**
 * Maps a file system exception to `NotFound` (`ENOENT`, `ENOTDIR`) or `Io` (everything else;
 * `retryable` for transient codes such as `EBUSY`, or as `transient` says when given).
 */
export function fsError(e: unknown, op: FsOp, path: string, transient?: boolean): AppError {
  const code = errnoCode(e);
  if (code !== undefined && notFoundCodes.has(code)) {
    return AppError.create({
      code: 'NotFound',
      message: { key: 'error.fs.notFound', fallback: 'Path not found: {path}', params: { path } },
      details: { path, op, errno: code },
      cause: e,
    });
  }
  return AppError.create({
    code: 'Io',
    message: {
      key: 'error.fs.io',
      fallback: 'File system operation "{op}" failed on {path} ({errno}).',
      params: { op, path, errno: code ?? 'unknown' },
    },
    retryable: transient ?? (code !== undefined && transientCodes.has(code)),
    details: { path, op, ...(code === undefined ? {} : { errno: code }) },
    cause: e,
  });
}

/** `InvalidArgument` with a message key and English fallback. */
export function invalidArgument(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: params === undefined ? { key, fallback } : { key, fallback, params },
  });
}

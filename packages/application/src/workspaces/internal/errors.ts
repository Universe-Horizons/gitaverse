/** Error constructors shared by the workspaces module (all messages are translatable keys). */
import { AppError, type CallOptions, type ErrorCode } from '@git-averse/kernel';

/** `InvalidArgument` with a `error.workspaces.*` key; `params` are interpolated into `fallback`. */
export function invalid(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
  details?: Readonly<Record<string, unknown>>,
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: `error.workspaces.${key}`,
      fallback,
      ...(params === undefined ? {} : { params }),
    },
    ...(details === undefined ? {} : { details }),
  });
}

/** An error of any code with a `error.workspaces.*` key. */
export function fail(
  code: ErrorCode,
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
  details?: Readonly<Record<string, unknown>>,
): AppError {
  return AppError.create({
    code,
    message: {
      key: `error.workspaces.${key}`,
      fallback,
      ...(params === undefined ? {} : { params }),
    },
    ...(details === undefined ? {} : { details }),
  });
}

/** `Cancelled` when `o.signal` is already aborted. */
export function abortedError(o: CallOptions | undefined): AppError | undefined {
  return o?.signal?.aborted === true ? AppError.cancelled() : undefined;
}

/** True for strings containing ASCII control characters (including NUL, CR, LF, DEL). */
export function hasControlChars(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** Structural JSON equality (key order matters; callers build values deterministically). */
export function sameJson(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

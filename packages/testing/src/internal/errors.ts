/** `AppError` constructors used by the fakes, so every fake reports failures the same way. */
import { AppError, abortReason, err, type Err, type ErrorCode } from '@git-averse/kernel';

/** An `AppError` with a `testing.<area>` message key. */
export function fakeError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: Readonly<Record<string, unknown>>,
): AppError {
  return AppError.create({
    code,
    message: { key: `testing.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
  });
}

/** `err(fakeError(...))`. */
export function fakeErr(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: Readonly<Record<string, unknown>>,
): Err<AppError> {
  return err(fakeError(code, key, fallback, details));
}

/** `Err` with the abort reason when `signal` has aborted, otherwise `undefined`. */
export function abortedErr(signal: AbortSignal | undefined): Err<AppError> | undefined {
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/** Accepts an `AppError` or an `ErrorCode` shorthand (which gets a generic message). */
export type ErrorLike = AppError | ErrorCode;

/** Normalises an {@link ErrorLike}. */
export function toAppError(e: ErrorLike, area: string): AppError {
  if (typeof e !== 'string') return e;
  return fakeError(e, `${area}.injected`, `Injected ${e} failure (${area}).`);
}

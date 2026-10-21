import { AppError, err, type ErrorCode, type ErrorDetails, type Result } from '@git-averse/kernel';

/** `AppError` with a `signing.*` message key. */
export function signingError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  cause?: unknown,
): AppError {
  return AppError.create({
    code,
    message: { key: `signing.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
    ...(cause === undefined ? {} : { cause }),
  });
}

/** `Err(signingError(...))`. */
export function fail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(signingError(code, key, fallback, details));
}

/** Err(Cancelled) when the signal already aborted. */
export function abortedErr(signal: AbortSignal | undefined): Result<never> | undefined {
  return signal?.aborted === true ? err(AppError.cancelled()) : undefined;
}

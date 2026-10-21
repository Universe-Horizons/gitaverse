/** Errors of the working-file module. */
import { AppError, err, type ErrorCode, type ErrorDetails, type Result } from '@git-averse/kernel';

/** An `AppError` with a `files.*` message key. */
export function filesError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  retryable?: boolean,
): AppError {
  return AppError.create({
    code,
    message: { key: `files.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
    ...(retryable === undefined ? {} : { retryable }),
  });
}

/** `Err` shorthand of {@link filesError}. */
export function filesFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(filesError(code, key, fallback, details));
}

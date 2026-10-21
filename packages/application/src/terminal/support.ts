/** Errors of the terminal module. */
import { AppError, err, type ErrorCode, type ErrorDetails, type Result } from '@git-averse/kernel';

/** An `AppError` with a `terminal.*` message key. */
export function terminalError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): AppError {
  return AppError.create({
    code,
    message: { key: `terminal.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
  });
}

/** `Err` shorthand of {@link terminalError}. */
export function terminalFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(terminalError(code, key, fallback, details));
}

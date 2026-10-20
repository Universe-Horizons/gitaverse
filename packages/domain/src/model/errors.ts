import { AppError, err, type Err } from '@git-averse/kernel';

const MAX_ECHO = 200;

/**
 * Builds the `InvalidArgument` error returned by every smart constructor in this module.
 *
 * The offending input is echoed (truncated) in `details.input` for diagnostics; AppError.create
 * redacts it.
 */
export function invalidArgument(
  key: string,
  fallback: string,
  input: string,
  params?: Readonly<Record<string, string | number>>,
): Err<AppError> {
  return err(
    AppError.create({
      code: 'InvalidArgument',
      message: params === undefined ? { key, fallback } : { key, fallback, params },
      details: { input: input.length > MAX_ECHO ? `${input.slice(0, MAX_ECHO)}...` : input },
    }),
  );
}

/** True when `s` contains a NUL or any other ASCII control character (U+0000-U+001F, U+007F). */
export function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** Assertions shared by the rewrite services' tests. */
import { expect } from 'vitest';

import type { AppError, Result } from '@git-averse/kernel';

function describeError(e: AppError): string {
  return `${e.code} ${e.message.key}: ${e.message.fallback} ${JSON.stringify(e.details)}`;
}

/** The value of an `Ok`, failing the test with the error otherwise. */
export function expectOk<T>(r: Result<T>): T {
  if (!r.ok) expect.fail(`expected Ok, got ${describeError(r.error)}`);
  return r.value;
}

/** The error of an `Err` (with the expected code), failing the test otherwise. */
export function expectErr<T>(r: Result<T>, code?: AppError['code']): AppError {
  if (r.ok) expect.fail(`expected Err${code === undefined ? '' : ` ${code}`}, got Ok`);
  if (code !== undefined) expect(r.error.code, describeError(r.error)).toBe(code);
  return r.error;
}

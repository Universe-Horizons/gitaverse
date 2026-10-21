import { expect } from 'vitest';

import type { AppError, Result } from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';

/** The value of an `Ok`, failing the test with the error otherwise. */
export function val<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** The error of an `Err`, failing the test when it is `Ok`. */
export function fail<T>(r: Result<T>): AppError {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error;
}

export function code(r: Result<unknown>): string {
  return r.ok ? 'ok' : r.error.code;
}

export function reason(r: Result<unknown>): unknown {
  return r.ok ? undefined : r.error.details['reason'];
}

export const text = (b: Uint8Array): string => new TextDecoder().decode(b);

export function expectNoSecret(haystack: unknown, secretText: string): void {
  expect(JSON.stringify(haystack)).not.toContain(secretText);
}

/** The JSON object a request carried as its body. */
export interface RequestBody {
  readonly [key: string]: unknown;
  readonly title?: string;
  readonly head?: string;
  readonly head_commit_id?: string;
  readonly event?: string;
  readonly comments?: readonly Record<string, unknown>[];
}

export function bodyOf(req: HttpRequest | undefined): RequestBody {
  const raw = req?.body;
  if (typeof raw !== 'string') throw new Error('request has no string body');
  return JSON.parse(raw) as RequestBody;
}

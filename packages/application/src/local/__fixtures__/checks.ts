/** Assertions shared by the local services' tests. */
import { expect } from 'vitest';

import type { LocalStack } from '@git-averse/application-testing';
import type { ObservableState } from '@git-averse/git-fixtures';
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

/** States around one command: before, after, after undo, after redo. */
export interface RoundTrip<T> {
  readonly value: T;
  readonly before: ObservableState;
  readonly after: ObservableState;
}

/**
 * Runs `op`, then undo (state must equal the state before) and redo (state must equal the state
 * after), comparing `observableState`. `between` runs after the command and after the redo.
 */
export async function roundTrip<T>(
  s: LocalStack,
  op: () => Promise<Result<{ readonly value: T }>>,
  hooks: {
    readonly afterRun?: (value: T) => Promise<void> | void;
    readonly afterUndo?: () => Promise<void> | void;
    readonly changes?: boolean;
  } = {},
): Promise<RoundTrip<T>> {
  const before = await s.state();
  const r = expectOk(await op());
  const after = await s.state();
  if (hooks.changes !== false) expect(after).not.toEqual(before);
  await hooks.afterRun?.(r.value);
  expectOk(await s.undo());
  expect(await s.state()).toEqual(before);
  await hooks.afterUndo?.();
  expectOk(await s.redo());
  expect(await s.state()).toEqual(after);
  await hooks.afterRun?.(r.value);
  return { value: r.value, before, after };
}

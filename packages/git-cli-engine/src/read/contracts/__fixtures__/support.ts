/**
 * Shared types and helpers of the read contract suites. Self-contained (ports, domain, kernel,
 * testing and vitest only) so the suites can move to `ports/src/contracts/` unchanged.
 */
import { expect } from 'vitest';

import type { Oid, RepositoryInfo } from '@git-averse/domain';
import type { AppError, Result, ResultStream, StreamSummary } from '@git-averse/kernel';
import type { ContractScenarioName } from '@git-averse/testing';

/**
 * What a binding's `make(scenario)` returns for a read contract: the port, the repository it is
 * pointed at (as discovery reports it), and the object id of a scenario commit label (the
 * labels of the git-fixtures recipes, e.g. `a`, `b`, `c` in `basic`).
 */
export interface ReadSubject<P> {
  readonly port: P;
  readonly info: RepositoryInfo;
  readonly repo: unknown;
  oid(label: string): Oid;
  dispose?(): Promise<void>;
}

/** Every scenario of the catalogue (the contract sweeps run over all of them). */
export const allScenarios: readonly ContractScenarioName[] = [
  'basic',
  'tracked-branch',
  'detached',
  'bare',
  'shallow',
  'worktrees',
  'submodules',
  'sha256',
  'unicode-paths',
  'crlf',
  'conflict',
  'octopus',
  'orphan',
  'large-tags',
  'hooks-reject',
  'index-locked',
  'dirty-tree',
  'binary',
  'renames',
  'empty',
];

/** Scenarios whose HEAD is unborn (no commit). */
export const unbornScenarios: ReadonlySet<ContractScenarioName> = new Set(['empty']);

/** The value of an Ok; fails the test with the error of an Err. */
export function unwrapOk<T>(r: Result<T>): T {
  if (!r.ok) {
    throw new Error(`expected Ok, got Err(${r.error.code}): ${r.error.message.fallback}`);
  }
  return r.value;
}

/** The error code of an Err; fails the test for an Ok. */
export function errCode<T>(r: Result<T>): AppError['code'] {
  if (r.ok) throw new Error(`expected Err, got Ok: ${JSON.stringify(r.value)}`);
  return r.error.code;
}

/** Every item of a stream plus its completion. */
export async function collect<T>(
  s: ResultStream<T>,
): Promise<{ readonly items: T[]; readonly completion: Result<StreamSummary> }> {
  const items: T[] = [];
  for await (const x of s) items.push(x);
  return { items, completion: await s.completion };
}

/** Every item of a stream that must complete successfully. */
export async function drainOk<T>(s: ResultStream<T>): Promise<T[]> {
  const { items, completion } = await collect(s);
  const summary = unwrapOk(completion);
  expect(summary.partial).toBe(false);
  return items;
}

/** UTF-8 text of bytes. */
export function text(b: Uint8Array): string {
  return new TextDecoder().decode(b);
}

/** An aborted signal. */
export function abortedSignal(): AbortSignal {
  const ac = new AbortController();
  ac.abort();
  return ac.signal;
}

/** Object id length (hex characters) of a repository. */
export function hexLength(info: RepositoryInfo): number {
  return info.objectFormat === 'sha256' ? 64 : 40;
}

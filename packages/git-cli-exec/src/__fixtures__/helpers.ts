/** Shared test helpers for git-cli-exec unit tests. */
import { expect } from 'vitest';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import { noopMetrics, type Result } from '@git-averse/kernel';
import type { Platform } from '@git-averse/ports';
import {
  FakeClock,
  FakeMetrics,
  RecordingLogger,
  type ControllableProcessSpawner,
  type FakeProcessSpawner,
} from '@git-averse/testing';

import { StderrClassifier } from '../errors/stderr-classifier.js';
import { GitExecutor } from '../exec/executor.js';
import { ProcessScheduler } from '../exec/scheduler.js';
import { capabilitiesFor, parseGitVersion, type GitInstallation } from '../locate/installation.js';

/** Unwraps an Ok or fails the test. */
export function unwrap<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got Err ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** Unwraps an Err or fails the test. */
export function unwrapErr<T>(r: Result<T>): Extract<Result<T>, { ok: false }>['error'] {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error;
}

/** A fixed installation (`/usr/bin/git`, 2.43.0) with the given inherited environment. */
export function fakeInstallation(
  o: {
    readonly env?: Readonly<Record<string, string>>;
    readonly platform?: Platform;
    readonly version?: string;
    readonly executable?: string;
  } = {},
): GitInstallation {
  const version = unwrap(parseGitVersion(`git version ${o.version ?? '2.43.0'}`));
  const executable = o.executable ?? '/usr/bin/git';
  const platform = o.platform ?? 'linux';
  return {
    executable,
    version,
    capabilities: capabilitiesFor(version, executable, platform),
    env: o.env ?? { PATH: '/usr/bin:/bin', HOME: '/home/test' },
    platform,
  };
}

/** A repository record rooted at `/repo`. */
export function fakeRepo(
  o: { readonly id?: string; readonly bare?: boolean } = {},
): RepositoryInfo {
  const bare = o.bare === true;
  return {
    id: unsafeRepoId(o.id ?? 'repo-1'),
    worktree: bare ? null : unsafeRepoPath('/repo'),
    gitDir: unsafeRepoPath(bare ? '/repo.git' : '/repo/.git'),
    commonDir: unsafeRepoPath(bare ? '/repo.git' : '/repo/.git'),
    isBare: bare,
    isShallow: false,
    objectFormat: 'sha1',
  };
}

/** The fixed argv prefix every built command starts with. */
export const argvPrefix = [
  '--no-pager',
  '-c',
  'core.quotepath=false',
  '-c',
  'color.ui=never',
  '-c',
  'i18n.logOutputEncoding=UTF-8',
] as const;

/** An executor over a fake spawner with a FakeClock and recording observability. */
export function makeExecutor(
  spawner: FakeProcessSpawner | ControllableProcessSpawner,
  o: {
    readonly clock?: FakeClock;
    readonly maxConcurrent?: number;
    readonly reservedInteractive?: number;
    readonly perRepoMax?: number;
    readonly retryDelayMs?: number;
  } = {},
): {
  readonly executor: GitExecutor;
  readonly clock: FakeClock;
  readonly scheduler: ProcessScheduler;
  readonly metrics: FakeMetrics;
  readonly logger: RecordingLogger;
} {
  const clock = o.clock ?? new FakeClock();
  const metrics = new FakeMetrics();
  const logger = new RecordingLogger();
  const scheduler = new ProcessScheduler({
    maxConcurrent: o.maxConcurrent ?? 4,
    reservedInteractive: o.reservedInteractive ?? 1,
    perRepoMax: o.perRepoMax ?? 4,
    clock,
    metrics: noopMetrics,
  });
  const executor = new GitExecutor({
    spawner,
    scheduler,
    clock,
    logger,
    metrics,
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: o.retryDelayMs ?? 50,
  });
  return { executor, clock, scheduler, metrics, logger };
}

/** Lets pending promise callbacks run (one macrotask turn). */
export function tick(): Promise<void> {
  return new Promise((resolve) => {
    setImmediate(resolve);
  });
}

/** Yields several macrotask turns. */
export async function settle(turns = 5): Promise<void> {
  for (let i = 0; i < turns; i++) await tick();
}

/** Asserts that `promise` has not settled after a few turns. */
export async function expectPending(promise: Promise<unknown>): Promise<void> {
  let settled = false;
  void promise.then(
    () => {
      settled = true;
    },
    () => {
      settled = true;
    },
  );
  await settle();
  expect(settled).toBe(false);
}

/** UTF-8 encode / decode. */
export const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
export const dec = (b: Uint8Array): string => new TextDecoder().decode(b);

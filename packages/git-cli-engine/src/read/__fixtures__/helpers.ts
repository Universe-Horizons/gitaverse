/** Helpers shared by the read engine's unit tests (FakeProcessSpawner-driven engine). */
import { expect } from 'vitest';

import {
  unsafeRepoId,
  unsafeRepoPath,
  type ObjectFormat,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  CatFileBatchPool,
  GitExecutor,
  ProcessScheduler,
  StderrClassifier,
  capabilitiesFor,
  parseGitVersion,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import { noopMetrics, type AppError, type Result } from '@git-averse/kernel';
import type { GitCapabilities } from '@git-averse/ports';
import {
  FakeClock,
  FakeMetrics,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import { createGitCliReadEngine, type GitCliReadEngine } from '../engine.js';

/** Unwraps an Ok or fails the test. */
export function unwrap<T>(r: Result<T>): T {
  if (!r.ok) {
    throw new Error(`expected Ok, got Err ${r.error.code}: ${r.error.message.fallback}`);
  }
  return r.value;
}

/** The error of an Err, or a failed test. */
export function unwrapErr<T>(r: Result<T>): AppError {
  if (r.ok) throw new Error(`expected Err, got Ok ${JSON.stringify(r.value)}`);
  return r.error;
}

/** The error code of an Err. */
export function errCode<T>(r: Result<T>): string {
  return unwrapErr(r).code;
}

/** Every item of an async iterable. */
export async function drain<T>(items: AsyncIterable<T>): Promise<T[]> {
  const out: T[] = [];
  for await (const x of items) out.push(x);
  return out;
}

/** UTF-8 helpers. */
export const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
export const dec = (b: Uint8Array): string => new TextDecoder().decode(b);

/** A fixed installation (`/usr/bin/git`, default 2.43.0). */
export function fakeInstallation(version = '2.43.0'): GitInstallation {
  const v = unwrap(parseGitVersion(`git version ${version}`));
  return {
    executable: '/usr/bin/git',
    version: v,
    capabilities: capabilitiesFor(v, '/usr/bin/git', 'linux'),
    env: { PATH: '/usr/bin:/bin', HOME: '/home/test' },
    platform: 'linux',
  };
}

/** A repository record rooted at `/repo`. */
export function fakeRepo(
  o: { readonly bare?: boolean; readonly objectFormat?: ObjectFormat; readonly id?: string } = {},
): RepositoryInfo {
  const bare = o.bare === true;
  return {
    id: unsafeRepoId(o.id ?? 'repo-1'),
    worktree: bare ? null : unsafeRepoPath('/repo'),
    gitDir: unsafeRepoPath(bare ? '/repo.git' : '/repo/.git'),
    commonDir: unsafeRepoPath(bare ? '/repo.git' : '/repo/.git'),
    isBare: bare,
    isShallow: false,
    objectFormat: o.objectFormat ?? 'sha1',
  };
}

/** The fixed argv prefix of every built command (literal pathspecs mode). */
export const argvPrefix = [
  '--no-pager',
  '-c',
  'core.quotepath=false',
  '-c',
  'color.ui=never',
  '-c',
  'i18n.logOutputEncoding=UTF-8',
  '--literal-pathspecs',
] as const;

/** A unit-test engine over a FakeProcessSpawner and an in-memory file system. */
export interface UnitEngine {
  readonly engine: GitCliReadEngine;
  readonly executor: GitExecutor;
  readonly installation: GitInstallation;
  readonly spawner: FakeProcessSpawner;
  readonly fs: InMemoryFileSystem;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly pools: CatFileBatchPool[];
  /** argv after {@link argvPrefix} (or the full argv when the prefix differs) of spawn `i`. */
  args(i: number): readonly string[];
  /** Every spawn's argv minus the global prefix. */
  allArgs(): (readonly string[])[];
}

/** Strips the fixed global options of a built command. */
export function stripPrefix(args: readonly string[]): readonly string[] {
  let i = 0;
  while (i < args.length) {
    const a = args[i];
    if (a === '--no-pager' || a === '--literal-pathspecs') i += 1;
    else if (a === '-c') i += 2;
    else break;
  }
  return args.slice(i);
}

export function unitEngine(
  o: {
    readonly version?: string;
    readonly capabilitiesOverride?: Partial<GitCapabilities>;
    readonly inlineMaxBytes?: number;
    readonly graphBatchSize?: number;
    readonly files?: Readonly<Record<string, string>>;
    readonly dirs?: readonly string[];
    /** Serves every pool request (instead of a real pool over the fake spawner). */
    readonly pool?: CatFileBatchPool;
    /** A Windows-style in-memory file system (`C:\\...` paths). */
    readonly windowsFs?: boolean;
  } = {},
): UnitEngine {
  const spawner = new FakeProcessSpawner();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const fs = new InMemoryFileSystem({ windows: o.windowsFs === true });
  if (o.windowsFs !== true) fs.seedDir('/repo/.git');
  for (const d of o.dirs ?? []) fs.seedDir(d);
  fs.seed(o.files ?? {});
  const installation = fakeInstallation(o.version);
  const executor = new GitExecutor({
    spawner,
    scheduler: new ProcessScheduler({
      maxConcurrent: 8,
      reservedInteractive: 1,
      perRepoMax: 8,
      clock,
      metrics: noopMetrics,
    }),
    clock,
    logger,
    metrics: new FakeMetrics(),
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 0,
  });
  const pools: CatFileBatchPool[] = [];
  const engine = createGitCliReadEngine({
    installation,
    executor,
    fs,
    clock,
    logger,
    pool: (repo) => {
      if (o.pool !== undefined) return o.pool;
      const p = new CatFileBatchPool(executor, repo, {
        max: 1,
        idleMs: 60_000,
        inlineMaxBytes: o.inlineMaxBytes ?? 1024,
        installation,
        clock,
      });
      pools.push(p);
      return p;
    },
    ...(o.capabilitiesOverride === undefined
      ? {}
      : { capabilitiesOverride: o.capabilitiesOverride }),
    ...(o.graphBatchSize === undefined ? {} : { graphBatchSize: o.graphBatchSize }),
  });
  return {
    engine,
    executor,
    installation,
    spawner,
    fs,
    clock,
    logger,
    pools,
    args: (i) => stripPrefix(spawner.calls[i]?.args ?? []),
    allArgs: () => spawner.calls.map((c) => stripPrefix(c.args)),
  };
}

/** Asserts that `r` is an Err with `code`. */
export function expectErr<T>(r: Result<T>, code: AppError['code']): AppError {
  const e = unwrapErr(r);
  expect(e.code).toBe(code);
  return e;
}

/** Awaits `p` while advancing `clock` in small steps (for retry delays on the fake clock). */
export async function withClock<T>(clock: FakeClock, p: Promise<T>): Promise<T> {
  const state = { done: false };
  void p.finally(() => {
    state.done = true;
  });
  for (let i = 0; i < 500 && !state.done; i++) {
    await new Promise((resolve) => {
      setImmediate(resolve);
    });
    await clock.advance(5);
  }
  return p;
}

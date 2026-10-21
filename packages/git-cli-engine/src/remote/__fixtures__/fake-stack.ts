/** Unit-test stacks: the remote engine over a scripted or a controllable process spawner. */
import { expect } from 'vitest';

import {
  unsafeOid,
  unsafeRepoId,
  unsafeRepoPath,
  type Oid,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  GitExecutor,
  ProcessScheduler,
  StderrClassifier,
  capabilitiesFor,
  parseGitVersion,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import { noopMetrics, type AppError, type ErrorCode, type Result } from '@git-averse/kernel';
import type { Platform, ProcessSpawnerPort } from '@git-averse/ports';
import {
  ControllableProcessSpawner,
  FakeClock,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import type { PoolRegistry } from '../../write/index.js';
import { createGitCliRemoteEngine } from '../engine.js';
import type { GitCliRemoteEngineDeps } from '../internal/context.js';
import type { NetworkOperation, ProgressEvent, RemotePort } from '../types.js';

/** The fixed argv prefix of every built command. */
export const argvPrefix = [
  '--no-pager',
  '-c',
  'core.quotepath=false',
  '-c',
  'color.ui=never',
  '-c',
  'i18n.logOutputEncoding=UTF-8',
] as const;

export const sha = (c: string): Oid => unsafeOid(c.repeat(40).slice(0, 40));
export const OID_A = sha('a');
export const OID_B = sha('b');
export const OID_C = sha('c');

/** Records pool disposals. */
export class FakePools implements PoolRegistry {
  readonly disposed: string[] = [];
  disposeFor(repo: RepositoryInfo): Promise<void> {
    this.disposed.push(repo.id);
    return Promise.resolve();
  }
}

export function fakeRepo(o: { platform?: Platform; bare?: boolean } = {}): RepositoryInfo {
  const win = o.platform === 'win32';
  const root = win ? 'C:\\work\\my repo' : '/work/my repo';
  const sep = win ? '\\' : '/';
  const gitDir = o.bare === true ? root : `${root}${sep}.git`;
  return {
    id: unsafeRepoId('repo-1'),
    worktree: o.bare === true ? null : unsafeRepoPath(root),
    gitDir: unsafeRepoPath(gitDir),
    commonDir: unsafeRepoPath(gitDir),
    isBare: o.bare === true,
    isShallow: false,
    objectFormat: 'sha1',
  };
}

function unwrapLocal<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

export interface StackOptions {
  readonly platform?: Platform;
  readonly bare?: boolean;
  readonly version?: string;
  readonly deps?: Partial<GitCliRemoteEngineDeps>;
}

interface Common<S extends ProcessSpawnerPort> {
  readonly spawner: S;
  readonly clock: FakeClock;
  readonly fs: InMemoryFileSystem;
  readonly logger: RecordingLogger;
  readonly pools: FakePools;
  readonly installation: GitInstallation;
  readonly remote: RemotePort;
  readonly repo: RepositoryInfo;
}

function build<S extends ProcessSpawnerPort>(
  o: StackOptions,
  makeSpawner: (clock: FakeClock) => S,
): Common<S> {
  const platform = o.platform ?? 'linux';
  const clock = new FakeClock();
  const spawner = makeSpawner(clock);
  const fs = new InMemoryFileSystem({ windows: platform === 'win32', clock });
  const logger = new RecordingLogger();
  const pools = new FakePools();
  const version = unwrapLocal(parseGitVersion(`git version ${o.version ?? '2.43.0'}`));
  const executable = platform === 'win32' ? 'C:\\Git\\cmd\\git.exe' : '/usr/bin/git';
  const installation: GitInstallation = {
    executable,
    version,
    capabilities: capabilitiesFor(version, executable, platform),
    env: { PATH: '/usr/bin:/bin', HOME: '/home/test', GIT_ASKPASS: '/usr/bin/user-askpass' },
    platform,
  };
  const scheduler = new ProcessScheduler({
    maxConcurrent: 4,
    reservedInteractive: 1,
    perRepoMax: 4,
    clock,
    metrics: noopMetrics,
  });
  const executor = new GitExecutor({
    spawner,
    scheduler,
    clock,
    logger,
    metrics: noopMetrics,
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 0,
    exitGraceMs: 0,
  });
  const engine = createGitCliRemoteEngine({
    installation,
    executor,
    fs,
    clock,
    logger,
    pools,
    ...o.deps,
  });
  const repo = fakeRepo({ platform, ...(o.bare === undefined ? {} : { bare: o.bare }) });
  fs.seedDir(repo.gitDir);
  return { spawner, clock, fs, logger, pools, installation, remote: engine.remote, repo };
}

export interface FakeStack extends Common<FakeProcessSpawner> {
  /** Argument lists after {@link argvPrefix}, one per spawn. */
  argvs(): string[][];
  stdinOf(i: number): string;
  envOf(i: number): Readonly<Record<string, string>>;
}

/** The remote engine over a scripted `FakeProcessSpawner`. */
export function fakeStack(o: StackOptions = {}): FakeStack {
  const c = build(o, (clock) => new FakeProcessSpawner({ clock }));
  const dec = new TextDecoder();
  return {
    ...c,
    argvs: () =>
      c.spawner.calls.map((call) => {
        const args = [...call.args];
        const head = args.slice(0, argvPrefix.length);
        if (head.join('\0') !== argvPrefix.join('\0')) {
          throw new Error(`unexpected prefix ${head.join(' ')}`);
        }
        return args.slice(argvPrefix.length);
      }),
    stdinOf: (i) => dec.decode(c.spawner.calls[i]?.stdin ?? new Uint8Array()),
    envOf: (i) => c.spawner.calls[i]?.spec.env ?? {},
  };
}

/** The remote engine over a `ControllableProcessSpawner` (races, kills, watchdog). */
export function controllableStack(o: StackOptions = {}): Common<ControllableProcessSpawner> {
  return build(o, () => new ControllableProcessSpawner({ exitOnKill: true }));
}

/** Unwraps an Ok or fails the test with the error. */
export function unwrap<T>(r: Result<T>): T {
  if (!r.ok) {
    throw new Error(
      `expected Ok, got Err ${r.error.code}: ${r.error.message.fallback} ${JSON.stringify(r.error.details)}`,
    );
  }
  return r.value;
}

/** Asserts an Err with `code` and returns the error. */
export function expectErr<T>(r: Result<T>, code: ErrorCode): AppError {
  if (r.ok) throw new Error(`expected Err ${code}, got Ok ${JSON.stringify(r.value)}`);
  expect(r.error.code, JSON.stringify(r.error.details)).toBe(code);
  return r.error;
}

/** Collects every event of an operation, then its result. */
export async function drain<R>(
  op: NetworkOperation<R>,
): Promise<{ events: ProgressEvent[]; result: Result<R> }> {
  const events: ProgressEvent[] = [];
  for await (const e of op) events.push(e);
  return { events, result: await op.result };
}

/** Lets pending promise callbacks run (spawns and pipes of the fakes settle in microtasks). */
export async function flush(times = 20): Promise<void> {
  for (let i = 0; i < times; i++) await Promise.resolve();
}

/** The argv of a command after the fixed prefix (controllable spawner processes). */
export function tail(args: readonly string[]): string[] {
  return args.slice(argvPrefix.length);
}

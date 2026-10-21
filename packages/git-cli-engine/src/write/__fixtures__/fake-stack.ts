/** Unit-test stack: the write engine over a scripted `FakeProcessSpawner`. */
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
import { noopMetrics, type Result } from '@git-averse/kernel';
import type { Platform, WriteEngine } from '@git-averse/ports';
import {
  FakeClock,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import { createGitCliWriteEngine } from '../engine.js';
import type { PoolRegistry } from '../internal/context.js';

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

/** Records disposal calls (and an event log shared with the spawner order). */
export class FakePools implements PoolRegistry {
  readonly disposed: string[] = [];
  readonly log: string[];
  constructor(log: string[]) {
    this.log = log;
  }
  disposeFor(repo: RepositoryInfo): Promise<void> {
    this.disposed.push(repo.id);
    this.log.push(`dispose:${repo.id}`);
    return Promise.resolve();
  }
}

export interface FakeStack {
  readonly spawner: FakeProcessSpawner;
  readonly clock: FakeClock;
  readonly fs: InMemoryFileSystem;
  readonly logger: RecordingLogger;
  readonly pools: FakePools;
  readonly installation: GitInstallation;
  readonly engine: WriteEngine;
  readonly repo: RepositoryInfo;
  /** Argument lists after {@link argvPrefix}, one per spawn. */
  argvs(): string[][];
  /** stdin bytes of spawn `i` as text. */
  stdinOf(i: number): string;
  /** Environment of spawn `i`. */
  envOf(i: number): Readonly<Record<string, string>>;
}

export const sha = (c: string): Oid => unsafeOid(c.repeat(40).slice(0, 40));
export const OID_A = sha('a');
export const OID_B = sha('b');
export const OID_C = sha('c');

export function fakeRepo(o: { platform?: Platform; bare?: boolean } = {}): RepositoryInfo {
  const win = o.platform === 'win32';
  const root = win ? 'C:\\work\\my repo' : '/work/my repo';
  const sep = win ? '\\' : '/';
  return {
    id: unsafeRepoId('repo-1'),
    worktree: o.bare === true ? null : unsafeRepoPath(root),
    gitDir: unsafeRepoPath(o.bare === true ? root : `${root}${sep}.git`),
    commonDir: unsafeRepoPath(o.bare === true ? root : `${root}${sep}.git`),
    isBare: o.bare === true,
    isShallow: false,
    objectFormat: 'sha1',
  };
}

function unwrapLocal<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

export function fakeStack(
  o: { platform?: Platform; bare?: boolean; version?: string } = {},
): FakeStack {
  const platform = o.platform ?? 'linux';
  const log: string[] = [];
  const clock = new FakeClock();
  const spawner = new FakeProcessSpawner({ clock });
  const fs = new InMemoryFileSystem({ windows: platform === 'win32', clock });
  const logger = new RecordingLogger();
  const pools = new FakePools(log);
  const version = unwrapLocal(parseGitVersion(`git version ${o.version ?? '2.43.0'}`));
  const executable = platform === 'win32' ? 'C:\\Git\\cmd\\git.exe' : '/usr/bin/git';
  const installation: GitInstallation = {
    executable,
    version,
    capabilities: capabilitiesFor(version, executable, platform),
    env: { PATH: '/usr/bin:/bin', HOME: '/home/test' },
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
  });
  const engine = createGitCliWriteEngine({ installation, executor, fs, clock, logger, pools });
  const dec = new TextDecoder();
  return {
    spawner,
    clock,
    fs,
    logger,
    pools,
    installation,
    engine,
    repo: fakeRepo({ platform, ...(o.bare === undefined ? {} : { bare: o.bare }) }),
    argvs: () =>
      spawner.calls.map((c) => {
        const args = [...c.args];
        const head = args.slice(0, argvPrefix.length);
        if (head.join('\0') !== argvPrefix.join('\0'))
          throw new Error(`unexpected prefix ${head.join(' ')}`);
        return args.slice(argvPrefix.length);
      }),
    stdinOf: (i) => dec.decode(spawner.calls[i]?.stdin ?? new Uint8Array()),
    envOf: (i) => spawner.calls[i]?.spec.env ?? {},
  };
}

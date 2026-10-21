/**
 * The real-git stack of the remote engine's integration tests: the write engine's test-only OS
 * ports (no shell, process-group kill) under the fixture's isolated environment.
 */
import { isAbsolute } from 'node:path';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import {
  GitExecutor,
  GitLocator,
  ProcessScheduler,
  StderrClassifier,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import type { IsolatedGitEnv, Repo } from '@git-averse/git-fixtures';
import { noopMetrics } from '@git-averse/kernel';
import { RecordingLogger } from '@git-averse/testing';

import {
  RealClock,
  RealFileSystem,
  RealProcessSpawner,
  realEnv,
} from '../../write/__fixtures__/real-os.js';
import type { PoolRegistry } from '../../write/index.js';
import { createGitCliRemoteEngine } from '../engine.js';
import type { GitCliRemoteEngineDeps } from '../internal/context.js';
import type { RemotePort } from '../types.js';

import { unwrap } from './fake-stack.js';

/** Records which repositories had their pools closed. */
export class RecordingPools implements PoolRegistry {
  readonly disposed: string[] = [];
  disposeFor(repo: RepositoryInfo): Promise<void> {
    this.disposed.push(repo.id);
    return Promise.resolve();
  }
}

export interface IntStack {
  readonly installation: GitInstallation;
  readonly spawner: RealProcessSpawner;
  readonly fs: RealFileSystem;
  readonly clock: RealClock;
  readonly logger: RecordingLogger;
  readonly pools: RecordingPools;
  readonly remote: RemotePort;
}

/** Locates the fixture environment's git and wires a real remote engine around it. */
export async function intStack(
  env: IsolatedGitEnv,
  deps: Partial<GitCliRemoteEngineDeps> = {},
): Promise<IntStack> {
  const spawner = new RealProcessSpawner();
  const clock = new RealClock();
  const fs = new RealFileSystem();
  const logger = new RecordingLogger();
  const locator = new GitLocator({ env: realEnv(env.env), fs, spawner, logger });
  const installation = unwrap(await locator.locate(isAbsolute(env.git) ? env.git : undefined));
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
    indexLockRetryDelayMs: 20,
  });
  const pools = new RecordingPools();
  const { remote } = createGitCliRemoteEngine({
    installation,
    executor,
    fs,
    clock,
    logger,
    pools,
    ...deps,
  });
  return { installation, spawner, fs, clock, logger, pools, remote };
}

/** `RepositoryInfo` of a fixture repository. */
export function infoOf(repo: Repo, id = 'fixture'): RepositoryInfo {
  return {
    id: unsafeRepoId(id),
    worktree: repo.bare ? null : unsafeRepoPath(repo.path),
    gitDir: unsafeRepoPath(repo.gitDir),
    commonDir: unsafeRepoPath(repo.commonDir),
    isBare: repo.bare,
    isShallow: false,
    objectFormat: repo.objectFormat,
  };
}

const dec = new TextDecoder();

/** Trimmed stdout of a fixture git call. */
export async function gitText(repo: Repo, args: readonly string[], cwd?: string): Promise<string> {
  const r = await repo.git(args, cwd === undefined ? {} : { cwd });
  return dec.decode(r.stdout).trim();
}

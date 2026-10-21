/** The real-git stack used by the write engine's integration and contract tests. */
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
import type { WriteEngine } from '@git-averse/ports';
import { RecordingLogger } from '@git-averse/testing';

import { createGitCliWriteEngine } from '../engine.js';
import type { PoolRegistry } from '../internal/context.js';

import { unwrap } from './contract-support.js';
import { RealClock, RealFileSystem, RealProcessSpawner, realEnv } from './real-os.js';

export { unwrap };

/** A pool registry that records which repositories were disposed. */
export class RecordingPools implements PoolRegistry {
  readonly disposed: string[] = [];
  disposeFor(repo: RepositoryInfo): Promise<void> {
    this.disposed.push(repo.id);
    return Promise.resolve();
  }
}

export interface IntStack {
  readonly installation: GitInstallation;
  readonly executor: GitExecutor;
  readonly spawner: RealProcessSpawner;
  readonly fs: RealFileSystem;
  readonly clock: RealClock;
  readonly logger: RecordingLogger;
  readonly pools: RecordingPools;
  readonly engine: WriteEngine;
}

/** Locates the fixture environment's git and wires a real write engine around it. */
export async function intStack(env: IsolatedGitEnv): Promise<IntStack> {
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
  const engine = createGitCliWriteEngine({ installation, executor, fs, clock, logger, pools });
  return { installation, executor, spawner, fs, clock, logger, pools, engine };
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

/** stdout of a fixture git call as trimmed text. */
export async function gitText(repo: Repo, args: readonly string[]): Promise<string> {
  const r = await repo.git(args);
  return new TextDecoder().decode(r.stdout).trim();
}

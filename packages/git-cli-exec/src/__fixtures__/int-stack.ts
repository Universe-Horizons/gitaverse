/** The real-git stack used by the integration tests. */
import { isAbsolute } from 'node:path';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import type { IsolatedGitEnv, Repo } from '@git-averse/git-fixtures';
import { noopMetrics } from '@git-averse/kernel';
import { FakeMetrics, RecordingLogger } from '@git-averse/testing';

import { StderrClassifier } from '../errors/stderr-classifier.js';
import { GitExecutor } from '../exec/executor.js';
import { ProcessScheduler } from '../exec/scheduler.js';
import { GitLocator } from '../locate/git-locator.js';
import type { GitInstallation } from '../locate/installation.js';

import { unwrap } from './helpers.js';
import { RealClock, realEnv, realFs } from './real-os.js';
import { RealProcessSpawner } from './real-spawner.js';

export interface IntStack {
  readonly installation: GitInstallation;
  readonly locator: GitLocator;
  readonly executor: GitExecutor;
  readonly scheduler: ProcessScheduler;
  readonly spawner: RealProcessSpawner;
  readonly clock: RealClock;
  readonly metrics: FakeMetrics;
}

/** Locates the fixture environment's git and wires a real executor around it. */
export async function intStack(
  env: IsolatedGitEnv,
  extraVars: Readonly<Record<string, string>> = {},
): Promise<IntStack> {
  const spawner = new RealProcessSpawner();
  const clock = new RealClock();
  const metrics = new FakeMetrics();
  const locator = new GitLocator({
    env: realEnv({ ...env.env, ...extraVars }),
    fs: realFs,
    spawner,
    logger: new RecordingLogger(),
  });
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
    logger: new RecordingLogger(),
    metrics,
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 20,
  });
  return { installation, locator, executor, scheduler, spawner, clock, metrics };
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

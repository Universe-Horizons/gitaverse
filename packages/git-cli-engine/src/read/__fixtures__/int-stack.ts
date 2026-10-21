/** The real-git stack of the integration and contract tests: locator, executor, pools, engine. */
import { isAbsolute } from 'node:path';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import {
  CatFileBatchPool,
  GitExecutor,
  GitLocator,
  ProcessScheduler,
  StderrClassifier,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import type { IsolatedGitEnv, Repo } from '@git-averse/git-fixtures';
import { noopMetrics } from '@git-averse/kernel';
import type { GitCapabilities } from '@git-averse/ports';
import { FakeMetrics, RecordingLogger } from '@git-averse/testing';

import { createGitCliReadEngine, type GitCliReadEngine } from '../engine.js';

import { unwrap } from './helpers.js';
import { RealClock, realEnv, realFs } from './real-os.js';
import { RealProcessSpawner } from './real-spawner.js';

export interface IntStack {
  readonly installation: GitInstallation;
  readonly executor: GitExecutor;
  readonly spawner: RealProcessSpawner;
  readonly clock: RealClock;
  readonly logger: RecordingLogger;
  /** Pools created by engines of this stack (for assertions). */
  readonly pools: CatFileBatchPool[];
  /** A read engine over this stack; dispose it after the test. */
  engine(o?: {
    readonly capabilitiesOverride?: Partial<GitCapabilities>;
    readonly inlineMaxBytes?: number;
    readonly graphBatchSize?: number;
  }): GitCliReadEngine;
}

const installations = new Map<string, Promise<GitInstallation>>();

/** Locates the fixture environment's git once per executable and wires a real executor. */
export async function intStack(env: IsolatedGitEnv): Promise<IntStack> {
  const spawner = new RealProcessSpawner();
  const clock = new RealClock();
  const logger = new RecordingLogger();
  let located = installations.get(env.git);
  if (located === undefined) {
    const locator = new GitLocator({ env: realEnv(env.env), fs: realFs, spawner, logger });
    located = locator.locate(isAbsolute(env.git) ? env.git : undefined).then(unwrap);
    installations.set(env.git, located);
  }
  const base = await located;
  // The installation's inherited environment must be the fixture's (temp HOME, pinned config).
  const installation: GitInstallation = { ...base, env: env.env };
  const scheduler = new ProcessScheduler({
    maxConcurrent: 6,
    reservedInteractive: 1,
    perRepoMax: 6,
    clock,
    metrics: noopMetrics,
  });
  const executor = new GitExecutor({
    spawner,
    scheduler,
    clock,
    logger,
    metrics: new FakeMetrics(),
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 20,
  });
  const pools: CatFileBatchPool[] = [];
  return {
    installation,
    executor,
    spawner,
    clock,
    logger,
    pools,
    engine: (o = {}) =>
      createGitCliReadEngine({
        installation,
        executor,
        fs: realFs,
        clock,
        logger,
        pool: (repo) => {
          const p = new CatFileBatchPool(executor, repo, {
            max: 2,
            idleMs: 10_000,
            inlineMaxBytes: o.inlineMaxBytes ?? 1024 * 1024,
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
      }),
  };
}

/** `RepositoryInfo` of a fixture repository (as discovery reports it, without probing). */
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

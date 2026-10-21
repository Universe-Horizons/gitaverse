/** The real-git stack of the rewrite engine's integration tests. */
import { isAbsolute } from 'node:path';

import {
  CatFileBatchPool,
  GitExecutor,
  GitLocator,
  ProcessScheduler,
  StderrClassifier,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import type { IsolatedGitEnv } from '@git-averse/git-fixtures';
import { noopMetrics } from '@git-averse/kernel';
import { RecordingLogger } from '@git-averse/testing';

import { unwrap } from '../../write/__fixtures__/contract-support.js';
import { gitText, infoOf } from '../../write/__fixtures__/int-stack.js';
import {
  RealClock,
  RealFileSystem,
  RealProcessSpawner,
  realEnv,
} from '../../write/__fixtures__/real-os.js';
import { createGitCliRewriteEngine } from '../engine.js';
import type { RewriteEngine } from '../types.js';

export { gitText, infoOf, unwrap };

export interface RewriteIntStack {
  readonly installation: GitInstallation;
  readonly executor: GitExecutor;
  readonly spawner: RealProcessSpawner;
  readonly fs: RealFileSystem;
  readonly clock: RealClock;
  readonly logger: RecordingLogger;
  readonly engine: RewriteEngine;
  /** Pools created so far (one per worktree). */
  readonly pools: CatFileBatchPool[];
}

/** Locates the fixture environment's git and wires a real rewrite engine around it. */
export async function rewriteIntStack(env: IsolatedGitEnv): Promise<RewriteIntStack> {
  const spawner = new RealProcessSpawner();
  const clock = new RealClock();
  const fs = new RealFileSystem();
  const logger = new RecordingLogger();
  const locator = new GitLocator({ env: realEnv(env.env), fs, spawner, logger });
  const installation = unwrap(await locator.locate(isAbsolute(env.git) ? env.git : undefined));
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
    metrics: noopMetrics,
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 20,
  });
  const pools: CatFileBatchPool[] = [];
  const engine = createGitCliRewriteEngine({
    installation,
    executor,
    fs,
    clock,
    logger,
    spawner,
    pool: (repo) => {
      const p = new CatFileBatchPool(executor, repo, {
        max: 2,
        idleMs: 200,
        inlineMaxBytes: 1 << 20,
        installation,
        clock,
      });
      pools.push(p);
      return p;
    },
  });
  return { installation, executor, spawner, fs, clock, logger, engine, pools };
}

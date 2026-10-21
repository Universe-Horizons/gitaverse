/**
 * Additive (Round 2 integration, requested by the M-31, M-32 and M-48 reviews): the production
 * rewrite engine (M-29) and blame port (M-41) over a {@link RealGitEngineFactory}'s executor, so
 * the integration tests of `application`, `api-rewrite` and `api-productivity` drive merge,
 * rebase, cherry-pick, conflicts and blame against real git without loading
 * `@git-averse/git-cli-engine` by a computed module name (which bypassed the boundary checks).
 *
 * Those packages may not import `git-cli-engine`; the ports are handed to their services as
 * dependencies, exactly like `host-node` does.
 */
import { NodeProcessSpawner } from '@git-averse/adapter-node';
import type { RepositoryInfo } from '@git-averse/domain';
import {
  createGitCliBlame,
  createGitCliRewriteEngine,
  type GitCliBlame,
  type RewriteEngine,
} from '@git-averse/git-cli-engine';
import { CatFileBatchPool } from '@git-averse/git-cli-exec';

import type { RealGitEngineFactory } from './git-engine.js';

/** Options of {@link realRewriteEngine}. */
export interface RealRewriteEngineOptions {
  /** Starts external merge tools (`mergeTool.launch`); default: none (`Unsupported`). */
  readonly spawner?: boolean;
}

/** The rewrite engine on `factory`'s installation, executor and OS ports. Dispose it. */
export function realRewriteEngine(
  factory: RealGitEngineFactory,
  o: RealRewriteEngineOptions = {},
): RewriteEngine {
  return createGitCliRewriteEngine({
    installation: factory.installation,
    executor: factory.executor,
    fs: factory.fs,
    clock: factory.clock,
    logger: factory.logger,
    ...(o.spawner === true ? { spawner: new NodeProcessSpawner() } : {}),
    pool: (repo: RepositoryInfo) =>
      new CatFileBatchPool(factory.executor, repo, {
        max: 2,
        idleMs: 10_000,
        inlineMaxBytes: 1024 * 1024,
        installation: factory.installation,
        clock: factory.clock,
      }),
  });
}

/** The cached blame port on `factory`'s installation, executor and OS ports. */
export function realBlame(factory: RealGitEngineFactory): GitCliBlame {
  return createGitCliBlame({
    installation: factory.installation,
    executor: factory.executor,
    fs: factory.fs,
    clock: factory.clock,
    logger: factory.logger,
  });
}

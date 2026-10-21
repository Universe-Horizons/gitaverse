/** `createGitCliReadEngine`: the read side of the git CLI engine (Facade over the port adapters). */
import type { RepositoryInfo } from '@git-averse/domain';
import type { CatFileBatchPool, GitInstallation, GitRunner } from '@git-averse/git-cli-exec';
import type { Logger } from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, GitCapabilities, ReadEngine } from '@git-averse/ports';

import { BlobCli } from './blob.js';
import { CommitLogCli } from './commit-log.js';
import { ConfigCli } from './config.js';
import { DiffCli } from './diff.js';
import { DiscoveryCli } from './discovery.js';
import { FileHistoryCli } from './file-history.js';
import { GraphSourceCli } from './graph-source.js';
import type { ReadContext } from './internal/context.js';
import { RefsCli } from './refs.js';
import { StatusCli } from './status.js';

/** Dependencies of {@link createGitCliReadEngine}. */
export interface GitCliReadEngineDeps {
  readonly installation: GitInstallation;
  /** A `GitExecutor` (or a decorated one: any `GitRunner`). */
  readonly executor: GitRunner;
  /**
   * Creates the object pool of a repository. Called at most once per worktree (repository id
   * and git directory: linked worktrees share objects but not `HEAD`, which the pool resolves in
   * its own working directory); the engine owns the pools it obtained and disposes them in
   * `dispose()`.
   */
  readonly pool: (repo: RepositoryInfo) => CatFileBatchPool;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Overrides of the installation's capabilities (tests force fallbacks with it). */
  readonly capabilitiesOverride?: Partial<GitCapabilities>;
  /** Additive: commits per graph batch (default: the parser's, 2048). */
  readonly graphBatchSize?: number;
}

/** The engine returned by {@link createGitCliReadEngine}. */
export type GitCliReadEngine = ReadEngine & { dispose(): Promise<void> };

/**
 * Creates the read ports over the git CLI: discovery, graph source, commit log and search, refs
 * (cheap pass and lazy enrichment), status, two-phase diffs, blobs, file history and config.
 *
 * Every method follows `CallOptions` (`signal`, `priority`, `timeoutMs`); read commands run with
 * `GIT_OPTIONAL_LOCKS=0` and are killed on abort. `capabilities` are the installation's with
 * `capabilitiesOverride` applied, and select command variants (e.g. `%(ahead-behind:)` versus
 * `rev-list` counting). `dispose()` stops every object pool the engine created; it is
 * idempotent and never rejects. Calls after `dispose()` that need a pool get a new one.
 */
export function createGitCliReadEngine(deps: GitCliReadEngineDeps): GitCliReadEngine {
  const pools = new Map<string, CatFileBatchPool>();
  const caps: GitCapabilities = Object.freeze({
    ...deps.installation.capabilities,
    ...deps.capabilitiesOverride,
  });
  const ctx: ReadContext = {
    installation: deps.installation,
    caps,
    executor: deps.executor,
    fs: deps.fs,
    clock: deps.clock,
    logger: deps.logger,
    pool(repo) {
      // Linked worktrees share the repository id; `HEAD:path` must resolve in the right one.
      const key = `${repo.id}\0${repo.gitDir}`;
      let p = pools.get(key);
      if (p === undefined) {
        p = deps.pool(repo);
        pools.set(key, p);
      }
      return p;
    },
  };
  const log = new CommitLogCli(ctx);
  return {
    capabilities: caps,
    discovery: new DiscoveryCli(ctx),
    graph: new GraphSourceCli(
      ctx,
      deps.graphBatchSize === undefined ? {} : { batchSize: deps.graphBatchSize },
    ),
    log,
    refs: new RefsCli(ctx),
    status: new StatusCli(ctx),
    diff: new DiffCli(ctx, log),
    blob: new BlobCli(ctx),
    history: new FileHistoryCli(ctx),
    config: new ConfigCli(ctx),
    async dispose() {
      const all = [...pools.values()];
      pools.clear();
      await Promise.all(
        all.map(async (p) => {
          try {
            await p.dispose();
          } catch (e: unknown) {
            // dispose() never rejects: a failing pool is logged and the others still stop.
            deps.logger.warn('readEngine.pool.disposeFailed', { error: String(e) });
          }
        }),
      );
    },
  };
}

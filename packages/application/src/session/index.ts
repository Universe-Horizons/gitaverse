/**
 * Repository sessions (module M-12): registry, reader-writer lock, generations, caches,
 * refresh, watcher fan-out, resource governance and engine composition (architecture.md §9).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-12), kept minimal:
 *
 * 1. `RepoLock` methods take and return `AsyncResult` (`fn: (signal) => AsyncResult<T>`,
 *    result `AsyncResult<T>`) instead of `Promise<T>`: cancellation and timeouts while queued
 *    are expected failures and must come back as `Err(Cancelled | Timeout)`, never as a thrown
 *    abort across a public surface (coding-standards §5). `write`'s options are required since
 *    `touches` is. Named types `RepoWriteOptions`, `RepoLockState`, `RepoLockEvents` are added.
 * 2. `EngineFactory` has an extra `discover(path, o?)`: `RepositoryRegistry.open(path)` must turn a
 *    path into `RepositoryInfo` before `create(repo)` can be called, and the registry's deps
 *    have no discovery port. Hosts bind it to the CLI engine's `RepositoryDiscoveryPort`.
 * 3. `CommitDetails` does not exist in domain; it is exported here as an alias of domain's
 *    `Commit` (the fully loaded commit is exactly the lazy details tier).
 * 4. `RepoEventMap` is an interface (coding-standards §4) and adds `repo.visibilityChanged`,
 *    which the refresh scheduler, watcher hub and governor observe. `RepositorySession` carries
 *    a module-private brand symbol so it cannot be built outside the registry.
 * 5. `RefreshScheduler` adds `notify(changes)` (the watcher hub's entry point), `untrackedMode`
 *    and optional tuning (`untrackedThreshold`, `untrackedMode`, `idleRefreshIndexMs`,
 *    `prefetchStatus`). Its constructor takes `SessionCore` (the parts of a session it uses) so
 *    it can be unit-tested without a registry; likewise `WatcherHub.attach` (`WatchedSession`,
 *    plus `o?`), `ResourceGovernor.register` (`GovernedSession`) and
 *    `CommitGraphMaintenance.ensure` (`MaintainedSession`).
 * 6. `SessionCaches` adds `load(name, loader)` (generation compare-and-set with one retry),
 *    `stats` and `dispose()`. Diff and blob keys starting with `liveCacheKeyPrefix` depend on the
 *    index/worktree and are dropped with those areas; other keys must name immutable objects.
 * 7. `ResourceGovernor` adds `tryAcquireCatFile(id)` (the cat-file cap is a token pool hosts wire
 *    into their `CatFileBatchPool` factory, since application cannot import git-cli-exec).
 * 8. `RepositoryRegistry` adds `OpenOptions.visibility`; `RepoSummary` (`worktreeGroup`,
 *    `isLinkedWorktree`, `watching`) and `RegistryEvents` (`repo.opened`, `repo.closed`) are
 *    defined here. Session ids are `RepositoryInfo.id`, suffixed `~<worktree>` when two
 *    worktrees of one repository report the same id.
 * 9. `CommitGraphMaintenance` adds `whenIdle()`; `createCompositeEngine` throws (invariant) when
 *    no delegate provides a required read port.
 * 10. `WatcherHub` passes no ignore globs to `watchWorktree`: the top-level ignored directories
 *    come from `git ls-files -o -i --directory`, which no port exposes yet.
 */
export { GenerationClock } from './generation-clock.js';
export type { RepoLock, RepoLockEvents, RepoLockState, RepoWriteOptions } from './repo-lock.js';
export {
  SessionCaches,
  liveCacheKeyPrefix,
  sessionCacheAreas,
  type CommitDetails,
  type SessionCacheName,
  type SessionCacheValues,
  type SessionCachesOptions,
  type SessionCachesStats,
} from './session-caches.js';
export { PathClassifier, type PathClassification } from './path-classifier.js';
export {
  RefreshScheduler,
  type RefreshChange,
  type RefreshSchedulerDeps,
  type RefreshSchedulerOptions,
  type RefreshStats,
} from './refresh-scheduler.js';
export type {
  RefreshCause,
  RepoEventMap,
  RepositorySession,
  SessionCore,
  SessionVisibility,
} from './repository-session.js';
export { WatcherHub, type WatchedSession, type WatcherHubStats } from './watcher-hub.js';
export {
  ResourceGovernor,
  visibilityWeights,
  type GovernedSession,
  type GovernedSessionStats,
  type ResourceGovernorOptions,
  type ResourceGovernorStats,
} from './resource-governor.js';
export { createCompositeEngine } from './composite-engine.js';
export {
  CommitGraphMaintenance,
  type CommitGraphState,
  type MaintainedSession,
} from './commit-graph-maintenance.js';
export {
  RepositoryRegistry,
  type EngineFactory,
  type OpenOptions,
  type RegistryEvents,
  type RepoSummary,
  type RepositoryRegistryDeps,
} from './repository-registry.js';

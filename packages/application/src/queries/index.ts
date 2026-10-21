/**
 * Query services (module M-17): the read use cases over repository sessions, their caches and
 * the graph engine. Features F-001, F-002, F-007, F-008, F-010, F-012, F-013, F-022–F-027,
 * F-032, F-033, F-035, F-039, F-044, F-054.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-17), kept
 * minimal:
 *
 * 1. Services take a narrowed session type (`QuerySession`, or `StatusSession` where the
 *    untracked-files mode is needed): every `RepositorySession` is one.
 * 2. `CommitDetailsService.get` returns `CommitDetailsView` (commit, parents' summaries, refs,
 *    signature, files summary, trailers, co-authors): the session module already exports
 *    `CommitDetails` (an alias of `Commit`) and package barrels must not clash.
 * 3. `GraphRowsView` adds `authors` (the identities of the rows' author ids, F-013).
 *    `GraphHandleId` is plain text (`graph-<n>`). `CommitGraphService` adds `handle(id)`,
 *    `whenIdle()` and `dispose()`; its deps add optional `refs`, `status`, `decorations`,
 *    `maxLiveHandles` and `fastPathMaxCommits`. `graph.replaced.new` is the new `GraphHandle`.
 *    Synthetic rows (WIP of the session's own worktree, stashes) are inserted directly above the
 *    commit they hang off; WIP rows of linked worktrees need their own sessions (not in Round 1).
 * 4. `loadMore` pages with `skip` over the handle's pinned tips; replacing a handle keeps the
 *    walk (labels/WIP only), puts new commits above a copy of the old rows (fast path), or
 *    rebuilds. `anchorMap` covers the last `rows()` window, labelled commits and HEAD.
 *    A `repo.changed` that changes nothing the handle shows (tips, labels, WIP/stash rows) does
 *    not replace it, so its `refsGeneration` may lag the session's.
 * 5. `RefsService`, `StatusService`, `DiffService`, `FileHistoryService`, `BlobService`,
 *    `CommitSearchService` and `PublishedStateService` take optional `QueryServiceDeps`
 *    (`clock` makes `timeoutMs` one deadline per call; `logger`). `RefsView`, `Page`,
 *    `BlobView`/`BlobText` (adds `lossy`, `bom`), `FileDiffView`, `FileDiffRequestOptions`
 *    (`intraline`), `CombinedSummaryOptions` (`includeWip` plus `DiffOptions`) are defined here.
 * 6. `AvatarService` takes an optional `logger` fourth; `AvatarRef`, `AvatarProvider`,
 *    `GravatarProvider` (opt-in, SHA-256 hash, `HEAD` probe with `d=404`, remembered in the
 *    document store), `initialsOf` and `avatarColor` are defined here.
 * 7. `DomainGraphLayout` is constructed per store (`new DomainGraphLayout(store, opts, clock)`
 *    or `DomainGraphLayout.factory(clock)`), matching the `layout: (store, opts) => ...` dep.
 *
 * Integration tests run on real repositories (git-fixtures) whose snapshots are served by the
 * in-memory read model: the application package may not import `@git-averse/git-cli-engine`,
 * not even in tests (package-graph.json), so the CLI engine itself is not exercised here.
 */
export { DomainGraphLayout, type GraphLayoutFactory } from './domain-graph-layout.js';
export {
  CommitGraphService,
  maxRowsWindow,
  type CommitGraphServiceDeps,
  type GraphEvents,
  type GraphHandle,
  type GraphHandleId,
  type GraphOpenOptions,
} from './commit-graph-service.js';
export type { GraphRow, GraphRowsView } from './graph-rows.js';
export {
  RefsService,
  refsViewAreas,
  type RefsCounts,
  type RefsView,
  type RemoteRefGroup,
} from './refs-service.js';
export { StatusService } from './status-service.js';
export {
  DiffService,
  maxIntralineHunkLines,
  type CombinedSummaryOptions,
  type FileDiffRequestOptions,
  type FileDiffView,
} from './diff-service.js';
export {
  CommitDetailsService,
  type CommitDetailsServiceDeps,
  type CommitDetailsView,
} from './commit-details-service.js';
export { FileHistoryService, fileHistoryPageSize } from './file-history-service.js';
export { BlobService, type BlobReadRequest, type BlobText, type BlobView } from './blob-service.js';
export { CommitSearchService, commitSearchPageSize } from './commit-search-service.js';
export {
  AvatarService,
  GravatarProvider,
  avatarColor,
  avatarPaletteSize,
  initialsOf,
  type AvatarProvider,
  type AvatarProviderContext,
  type AvatarRef,
  type GravatarOptions,
} from './avatar-service.js';
export { PublishedStateService } from './published-state-service.js';
export type { QuerySession, StatusSession } from './session-view.js';
export type { Page, QueryServiceDeps } from './types.js';

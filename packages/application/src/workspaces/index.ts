/**
 * Workspaces (module M-44, milestone 0.6): groups of repositories (manual, synced folder,
 * `.code-workspace`), favourites and relocation of moved repositories (F-029, F-030), bulk
 * fetch / pull / open with bounded, governor-friendly scheduling (F-030), the local Launchpad
 * aggregation of pull requests, issues and work in progress (F-126) and the WIP view (F-127).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-44), kept minimal:
 *
 * 1. Everything is injected. The services take the registry (`SessionProvider`, structurally a
 *    `RepositoryRegistry`), `FetchService`, `PullService`, `PullRequestService`, `IssueService`
 *    and `StatusService` as narrow structural dependencies; `createWorkspaceServices` wires one
 *    `WorkspaceService`, `LaunchpadService` and `WipService` from them.
 * 2. Methods return `AsyncResult` and take a trailing `CallOptions`. `list` and `get` accept
 *    `checkMissing`; the document is read once by `load()`.
 * 3. Repositories are shared records (id, path, alias, favourite) referenced by workspaces, so
 *    `relocate(repoId, newPath)` fixes every workspace at once. Favourites are a flag on that
 *    record (`setFavourite`), not the path list of `AppStateService`.
 * 4. `importCodeWorkspace` / `syncFolder` return a `SyncResult` (`added`, `removed`, `skipped`)
 *    and are idempotent: the same source refreshes its workspace. Synced workspaces refuse
 *    `addRepo` (`PreconditionFailed`, `reason: 'syncedWorkspace'`); `removeRepo` there remembers
 *    the path in `excluded` so a sync does not bring it back (`include` undoes that).
 * 5. `bulk(action, workspaceId, o?)` has actions `fetch`, `pull` and `open`; clone and remove are
 *    `CloneService` and `removeRepo`. It returns Ok with one item per repository (failures,
 *    skips and cancellations are items); Err only for an unknown workspace, a missing service
 *    or an abort before anything started. Bulk fetches are not journaled by default
 *    (`record: true` journals them) because dozens of undo entries help nobody.
 * 6. `WipService.repos` returns a `WipReport` (`repos`, `skipped`, `failures`) and
 *    `LaunchpadService.items` a `LaunchpadResult` (`items`, `skipped`, `failures`, `counts`,
 *    `truncated`), so one broken repository never hides the rest.
 * 7. Closing sessions: the registry has no reference counting, so the workspace services keep
 *    leases per session id. A session workspace work opened is closed when its last workspace
 *    user is done, unless it was open before, a user asked to keep it (`open`, `keepOpen`) or its
 *    visibility changed meanwhile (the user took it over).
 * 8. Folder scans are bounded (`maxDepth`, `maxRepos`, `maxDirectories`); a truncated scan never
 *    removes members of the synced workspace.
 */
export {
  WorkspaceService,
  type ListOptions,
  type MissingRepo,
  type SyncResult,
  type SyncSkipped,
  type WorkspaceChangeReason,
  type WorkspaceEvents,
  type WorkspacePatch,
  type WorkspaceServiceDeps,
  type WorkspaceSpec,
} from './workspace-service.js';
export {
  DEFAULT_BULK_CONCURRENCY,
  runBulk,
  type BulkAction,
  type BulkDeps,
  type BulkItem,
  type BulkItemStatus,
  type BulkOptions,
  type BulkProgress,
  type BulkResult,
  type BulkSkipReason,
  type BulkSummary,
} from './bulk.js';
export {
  WipService,
  countStatus,
  readWip,
  wipRepoOf,
  type WipFailure,
  type WipOptions,
  type WipReport,
  type WipRepo,
  type WipServiceDeps,
  type WipSkipped,
} from './wip-service.js';
export {
  DEFAULT_LAUNCHPAD_LIMIT,
  LaunchpadService,
  compareItems,
  matchesText,
  type LaunchpadFailure,
  type LaunchpadFilters,
  type LaunchpadIssue,
  type LaunchpadItem,
  type LaunchpadItemBase,
  type LaunchpadKind,
  type LaunchpadOptions,
  type LaunchpadPullRequest,
  type LaunchpadResult,
  type LaunchpadScope,
  type LaunchpadServiceDeps,
  type LaunchpadSkipped,
  type LaunchpadWip,
} from './launchpad-service.js';
export {
  MAX_CODE_WORKSPACE_FOLDERS,
  MAX_CODE_WORKSPACE_LENGTH,
  codeWorkspaceName,
  fileUriToPath,
  parseCodeWorkspace,
  stripJsonComments,
  type CodeWorkspaceFolder,
  type ParsedCodeWorkspace,
  type SkippedFolder,
} from './code-workspace.js';
export {
  MAX_ROOT_SEARCH_DEPTH,
  detectRepository,
  findRepositoryRoot,
  scanForRepositories,
  type FoundRepo,
  type RepoKind,
  type ScanOptions,
  type ScanResult,
} from './repo-scan.js';
export {
  MAX_NAME_LENGTH as MAX_WORKSPACE_NAME_LENGTH,
  MAX_REPOS as MAX_WORKSPACE_REPOS,
  MAX_WORKSPACES,
  WORKSPACES_SCHEMA_VERSION,
  repoRecordSchema,
  workspaceKinds,
  workspaceRecordSchema,
  workspacesDocumentName,
  workspacesDocumentSchema,
  type RepoRecord,
  type Workspace,
  type WorkspaceKind,
  type WorkspaceRecord,
  type WorkspaceRepo,
  type WorkspacesDocument,
} from './model.js';
export {
  createWorkspaceServices,
  type WorkspaceServices,
  type WorkspaceServicesDeps,
} from './workspace-services.js';

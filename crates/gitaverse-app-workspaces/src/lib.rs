//! Gitaverse application layer (L3), workspaces: repository groups, favourites, relocation, bulk
//! operations, WIP and the inbox.
//!
//! Port of `packages/application/src/workspaces` (TS module M-44, milestone 0.6): groups of
//! repositories (manual, synced folder, `.code-workspace`), favourites and relocation of moved
//! repositories (F-029, F-030), bulk fetch / pull / open with bounded, governor-friendly
//! scheduling (F-030), the local inbox of pull requests, issues and work in
//! progress (F-126) and the WIP view (F-127). The TypeScript package `packages/application` is
//! split into one crate per module directory so that the modules can be ported in parallel
//! (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all. The rules every
//! module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-integrations`,
//! `gitaverse-app-local`, `gitaverse-app-queries`, `gitaverse-app-remote`, `gitaverse-app-session`
//! (the TS imports of `../<module>/index.js`), and only on their public items.
//!
//! This crate does no I/O: files, documents and time come from the ports (`clippy.toml` bans
//! the `std` I/O APIs).
//!
//! # Shape (TS deviations from the plan's interface sketch, kept)
//!
//! 1. Everything is injected. The services take the registry ([`SessionProvider`] inside a
//!    [`WorkspaceSessions`] handle), a fetcher (`RemoteFetcher`, implemented by
//!    `FetchService`), a [`BulkPuller`] (`PullService`), a [`PullRequestLister`]
//!    (`PullRequestService`), an [`IssueLister`] (`IssueService`) and a [`StatusReader`]
//!    (`StatusService`) as narrow dependencies; [`create_workspace_services`] wires one
//!    [`WorkspaceService`], [`InboxService`] and [`WipService`] from them.
//! 2. Methods return `Result` and take a trailing `&CallOptions`; the TS options objects that
//!    extended `CallOptions` are split into their own struct ([`ListOptions`], [`BulkOptions`],
//!    [`ScanOptions`], [`WipOptions`], [`InboxOptions`]) and the `CallOptions`.
//! 3. Repositories are shared records (id, path, alias, favourite) referenced by workspaces, so
//!    [`WorkspaceService::relocate`] fixes every workspace at once. Favourites are a flag on
//!    that record ([`WorkspaceService::set_favourite`]).
//! 4. [`WorkspaceService::import_code_workspace`] / [`WorkspaceService::sync_folder`] return a
//!    [`SyncResult`] and are idempotent. Synced workspaces refuse
//!    [`WorkspaceService::add_repo`] (`PreconditionFailed`, `reason: syncedWorkspace`);
//!    [`WorkspaceService::remove_repo`] there remembers the path in `excluded` so a sync does not
//!    bring it back ([`WorkspaceService::include`] undoes that).
//! 5. [`WorkspaceService::bulk`] has the actions fetch, pull and open and returns Ok with one
//!    item per repository; Err only for an unknown workspace, a missing service or a
//!    cancellation before anything started. Bulk fetches are not journaled by default.
//! 6. [`WipService::repos`] returns a [`WipReport`] and [`InboxService::items`] a
//!    [`InboxResult`], so one broken repository never hides the rest.
//! 7. Closing sessions: the registry has no reference counting, so the workspace services keep
//!    leases per session id in the shared [`WorkspaceSessions`] handle (TS: a `WeakMap` keyed by
//!    the registry).
//! 8. Folder scans are bounded (`max_depth`, `max_repos`, `max_directories`); a truncated scan
//!    never removes members of the synced workspace.
//! 9. External changes of the stored document are reloaded by [`WorkspaceService::run`] (the
//!    host spawns it after `load`), as the other document services do (libraries never spawn).
//!
//! # Rust additions
//!
//! Repositories in a folder (F-195): [`scan_folder`] and [`FolderReposService`] (module
//! `folder_repos`) find the repositories below a folder that is not one (breadth first,
//! bounded, with the kind of each: repository, linked worktree, submodule checkout, bare) and
//! read each one's branch, uncommitted changes and last commit on short-lived background
//! sessions. [`WorkspaceServices::folders`] is the service; [`WorkspaceServicesDeps::home`]
//! keeps the scan out of the home folder's `Library`. The synced-folder scan
//! ([`scan_for_repositories`]) keeps its TypeScript shape.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4). The narrow
//! dependency traits ([`SessionProvider`], [`WorkspaceSessions`], [`BulkPuller`],
//! [`StatusReader`], [`WorkspaceSource`], [`PullRequestLister`], [`IssueLister`]) are the Rust
//! form of the TS structural types of the barrel's `*Deps` interfaces.

// Tests assert emptiness with `assert!(x.is_empty())`, as the TS suites do.
#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions in tests, as in gitaverse-testing"
    )
)]

mod bulk;
mod call;
mod code_workspace;
mod doc_ops;
mod doc_slot;
mod errors;
mod folder_repos;
mod inbox_service;
mod model;
mod paths;
mod pool;
mod repo_scan;
mod sessions;
mod wip_service;
mod workspace_service;
mod workspace_services;

#[cfg(test)]
mod test_support;

pub use bulk::{
    BulkAction, BulkDeps, BulkItem, BulkItemStatus, BulkOptions, BulkProgress,
    BulkProgressListener, BulkProgressState, BulkPuller, BulkResult, BulkSkipReason, BulkSummary,
    DEFAULT_BULK_CONCURRENCY, run_bulk,
};
pub use code_workspace::{
    CodeWorkspaceFolder, MAX_CODE_WORKSPACE_FOLDERS, MAX_CODE_WORKSPACE_LENGTH,
    ParsedCodeWorkspace, SkippedFolder, SkippedFolderReason, code_workspace_name, file_uri_to_path,
    parse_code_workspace, strip_json_comments,
};
pub use folder_repos::{
    FolderRepo, FolderRepoFailure, FolderRepoKind, FolderRepoSummaries, FolderRepoSummary,
    FolderReposDeps, FolderReposService, FolderScan, FolderScanOptions, LastCommit, ScanCut,
    scan_folder,
};
pub use inbox_service::{
    DEFAULT_INBOX_LIMIT, InboxCounts, InboxDetail, InboxFailure, InboxFilters, InboxIssue,
    InboxItem, InboxItemBase, InboxKind, InboxOptions, InboxPullRequest, InboxResult, InboxScope,
    InboxService, InboxServiceDeps, InboxSkipReason, InboxSkipped, InboxSource, InboxStateFilter,
    InboxWip, IssueLister, PullRequestLister, compare_items, matches_text,
};
pub use model::{
    MAX_WORKSPACE_NAME_LENGTH, MAX_WORKSPACE_REPOS, MAX_WORKSPACES, RepoRecord, WORKSPACE_KINDS,
    WORKSPACES_DOCUMENT_NAME, WORKSPACES_SCHEMA_VERSION, Workspace, WorkspaceKind, WorkspaceRecord,
    WorkspaceRepo, WorkspacesDocument,
};
pub use repo_scan::{
    FoundRepo, MAX_ROOT_SEARCH_DEPTH, RepoKind, ScanOptions, ScanResult, detect_repository,
    find_repository_root, scan_for_repositories,
};
pub use sessions::{SessionProvider, WorkspaceSessions};
pub use wip_service::{
    StatusCounts, StatusReader, WipFailure, WipOperation, WipOptions, WipRead, WipRepo, WipReport,
    WipService, WipServiceDeps, WipSkipReason, WipSkipped, WipUpstream, WorkspaceSource,
    count_status, read_wip, wip_repo_of,
};
pub use workspace_service::{
    ListOptions, MissingRepo, SyncResult, SyncSkipReason, SyncSkipped, WorkspaceChangeReason,
    WorkspaceEvent, WorkspacePatch, WorkspaceService, WorkspaceServiceDeps, WorkspaceSpec,
};
pub use workspace_services::{WorkspaceServices, WorkspaceServicesDeps, create_workspace_services};

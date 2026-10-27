//! Gitaverse application layer (L3), query services: the read use cases over repository sessions,
//! their caches and the graph engine (features F-001, F-002, F-007, F-008, F-010, F-012, F-013,
//! F-022 to F-027, F-032, F-033, F-035, F-039, F-044, F-054).
//!
//! Port of `packages/application/src/queries` (TS module M-17). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crate `gitaverse-app-session` (the TS imports of `../session/index.js`),
//! and only on its public items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `QuerySession` (`Pick<RepositorySession, ...>`) | [`QuerySession`], an alias of the session crate's `SessionCore` (every `RepositorySession` derefs to one) |
//! | `StatusSession` | trait [`StatusSession`], implemented by `RepositorySession` |
//! | `QueryServiceDeps`, `Page` | [`QueryServiceDeps`] (the logger is `tracing`), [`Page`] |
//! | `RefsService`, `RefsView`, `RefsCounts`, `RemoteRefGroup`, `refsViewAreas` | same names ([`RefsGenerations`] for the view's `Pick<Generations, ...>`, [`REFS_VIEW_AREAS`]); views are shared as `Arc<RefsView>` |
//! | `StatusService` | [`StatusService`] |
//! | `DiffService`, `FileDiffView`, `FileDiffRequestOptions`, `CombinedSummaryOptions`, `maxIntralineHunkLines` | same names, [`MAX_INTRALINE_HUNK_LINES`] |
//! | `CommitDetailsService`, `CommitDetailsServiceDeps`, `CommitDetailsView` | same names |
//! | `FileHistoryService`, `fileHistoryPageSize` | [`FileHistoryService`], [`FILE_HISTORY_PAGE_SIZE`] |
//! | `BlobService`, `BlobReadRequest`, `BlobText`, `BlobView` | same names |
//! | `CommitSearchService`, `commitSearchPageSize` | [`CommitSearchService`], [`COMMIT_SEARCH_PAGE_SIZE`] |
//! | `AvatarService`, `GravatarProvider`, `AvatarProvider`, `AvatarProviderContext`, `AvatarRef`, `GravatarOptions`, `initialsOf`, `avatarColor`, `avatarPaletteSize` | same names, [`initials_of`], [`avatar_color`], [`AVATAR_PALETTE_SIZE`] |
//! | `PublishedStateService` | [`PublishedStateService`] (answers in input order as a `Vec`) |
//! | `DomainGraphLayout`, `GraphLayoutFactory` | same names |
//! | `CommitGraphService`, `CommitGraphServiceDeps`, `GraphEvents`, `GraphHandle`, `GraphHandleId`, `GraphOpenOptions`, `maxRowsWindow` | same names ([`GraphEvent`] for the events), [`MAX_ROWS_WINDOW`]; the maintenance dependency is the trait [`CommitGraphProbe`] (TS `Pick<CommitGraphMaintenance, 'ensure'>`) |
//! | `GraphRow`, `GraphRowsView` | same names |
//!
//! # Background work
//!
//! The graph service replaces handles when a session reports a change (TS starts that loop
//! with a `void` promise). Libraries never spawn (rust-coding-standards.md §9, §13.2): the
//! replacement runs on the service's `BackgroundTasks`; [`CommitGraphService::when_idle`]
//! drives it, and a host spawns [`CommitGraphService::run`].
//!
//! # Items other crates need beyond the TS barrel
//!
//! - [`sha256_hex`]: TS `queries/internal/sha256.ts` `sha256Hex` (SHA-256 of a string, lower-case
//!   hex). Needed by `gitaverse-application-testing` (feature `queries`, port of
//!   `queries/__fixtures__/harness.ts`, which derives fake object ids from it).
//!
//! The test fixtures that the tests of search import from this module (`__fixtures__/harness.ts`)
//! are in `gitaverse_application_testing::queries` (feature `queries`).
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        clippy::many_single_char_names,
        reason = "plain emptiness assertions and the one-letter names of the TS suites"
    )
)]

mod avatar_service;
mod blob_service;
mod commit_details_service;
mod commit_graph_service;
mod commit_search_service;
mod diff_service;
mod domain_graph_layout;
mod file_history_service;
mod graph_model;
mod graph_rows;
mod internal;
mod published_state_service;
mod refs_service;
mod session_view;
mod status_service;
mod types;

#[cfg(test)]
mod test_support;

pub use avatar_service::{
    AVATAR_PALETTE_SIZE, AvatarProvider, AvatarProviderContext, AvatarRef, AvatarService,
    GravatarOptions, GravatarProvider, avatar_color, initials_of,
};
pub use blob_service::{BlobReadRequest, BlobService, BlobText, BlobView};
pub use commit_details_service::{
    CommitDetailsService, CommitDetailsServiceDeps, CommitDetailsView,
};
pub use commit_graph_service::{
    CommitGraphPresence, CommitGraphProbe, CommitGraphService, CommitGraphServiceDeps, GraphEvent,
    GraphHandle, GraphHandleId, GraphLoadCount, GraphLoadProgress, GraphOpenOptions,
    GraphOpenOrder, MAX_ROWS_WINDOW,
};
pub use commit_search_service::{COMMIT_SEARCH_PAGE_SIZE, CommitSearchService};
pub use diff_service::{
    CombinedSummaryOptions, DiffService, FileDiffRequestOptions, FileDiffView,
    MAX_INTRALINE_HUNK_LINES,
};
pub use domain_graph_layout::{DomainGraphLayout, GraphLayoutFactory};
pub use file_history_service::{FILE_HISTORY_PAGE_SIZE, FileHistoryService};
pub use graph_rows::{GraphRow, GraphRowsView};
pub use internal::sha256::sha256_hex;
pub use published_state_service::PublishedStateService;
pub use refs_service::{
    REFS_VIEW_AREAS, RefsCounts, RefsGenerations, RefsService, RefsView, RemoteRefGroup,
};
pub use session_view::{QuerySession, StatusSession};
pub use status_service::StatusService;
pub use types::{Page, PageSize, QueryServiceDeps};

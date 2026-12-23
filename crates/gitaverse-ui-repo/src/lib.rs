//! Gitaverse UI: the real-repository backend of the desktop app.
//!
//! Port of `apps/desktop/electron/repo` (rust-port-plan.md §2, wave 6): the repository service
//! that opens repositories through the core, builds the "Universe" snapshot, loads details,
//! churn and diffs, and runs every operation, plus the pure layout that turns core DTOs into
//! lanes and rows. It implements `gitaverse_ui_model::GitBridge` in process, where TS crossed
//! Electron IPC (`electron/main.ts` handlers, `preload.ts`); the window half (folder picker,
//! command-line paths, terminal) is a [`WindowHost`] that `gitaverse-desktop` supplies. No GPUI
//! dependency (rust-coding-standards.md §15.1).
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `electron/repo/layout.ts` | [`layout`]: [`build_snapshot`] and its helpers (pure: DTOs to `RepoSnapshot`) |
//! | `electron/repo/service.ts` (`RepoService`, `toHunks`, `addedFileHunk`, `bodyWithoutTrailers`) | [`service`]: [`RepoService`] over the core's in-process `ApiClient` |
//! | `renderMessage` of `@gitaverse/host-node` | [`render_message`] |
//! | `electron/main.ts` `ensureService`, the repository handlers, the forwarded events; `preload.ts` | [`bridge`]: [`RepoBridge`] (`GitBridge`), [`WindowHost`], [`NoWindow`] |
//! | (new) folders without git: a folder's summary for its home | [`folders`]: [`folder_summary`] over `FileSystemPort` |
//! | (new) Imagination's file access | [`imagination`]: [`PortImaginationFs`] over `FileSystemPort` |
//! | (new) reopening where you left off (F-020): the saved tabs, layout and window in the app state | [`RepoService::load_session`], [`RepoService::save_session`], [`peek_session_window`] |
//! | (new) "What's new" (F-148): what the user last saw, in the app state | [`RepoService::whats_new_seen`], [`RepoService::record_whats_new`] |
//!
//! The service never spawns: work runs in the futures it returns, and the core's own tasks run
//! on the spawner the embedder passed to `gitaverse_host::create_core` (the GPUI background
//! executor in the app, `smol` in tests; rust-coding-standards.md §14.8).
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//! use gitaverse_ui_repo::{NoWindow, RepoBridge};
//!
//! # fn wire(core: &gitaverse_host::Core) {
//! // Before the core runs: calls wait until `attach` (or `fail`).
//! let bridge = RepoBridge::new(Arc::new(NoWindow));
//! bridge.attach(core.client.clone());
//! # }
//! ```

pub mod bridge;
pub mod folders;
pub mod imagination;
pub mod layout;
pub mod service;

pub use crate::bridge::{NoWindow, RepoBridge, UNAVAILABLE, WindowHost, unavailable};
pub use crate::folders::folder_summary;
pub use crate::imagination::PortImaginationFs;
pub use crate::layout::{
    LANE_COLORS, LayoutInput, MAX_LOCAL_LANES, MAX_MERGED_LANES, MAX_REMOTE_LANES, author_key,
    build_snapshot, conflicted_paths, initials_of, lane_color, make_author, operation_of,
    short_ref, wip_files,
};
pub use crate::service::{
    DEFAULT_LIMIT, DIFF_LAYERS, DIFF_TESTS_NESTED, IMAGINATION_SETTINGS, MAX_DIFF_BYTES,
    MAX_UNTRACKED_BYTES, MAX_UNTRACKED_COUNTED, RepoService, UNTRACKED_CACHE_ENTRIES,
    added_file_hunk, body_without_trailers, bridge_error, file_stat, layers_of, line_count,
    peek_session_window, render_message, to_hunks,
};

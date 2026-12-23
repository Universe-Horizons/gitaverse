//! Gitaverse application layer (L3), persisted app state: recents, favourites, open tabs and
//! per-repository UI state over `DocumentStorePort`, with versioned documents, numbered
//! migrations, change events and external-change reload.
//!
//! Port of `packages/application/src/appstate` (TS module M-15). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on no other application module.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # TypeScript to Rust
//!
//! | TypeScript (`appstate/index.ts`) | Rust |
//! |---|---|
//! | `AppStateService` (`recents`, `favourites`, `tabs`, `repoUi` members) | [`AppStateService`] with the accessors [`recents`](AppStateService::recents), [`favourites`](AppStateService::favourites), [`tabs`](AppStateService::tabs), [`repo_ui`](AppStateService::repo_ui) returning [`Recents`], [`Favourites`], [`Tabs`], [`RepoUi`]; the host spawns [`run`](AppStateService::run) for external-change reloads |
//! | `AppStateEvents` (`appstate.changed`) | [`AppStateEvent`] |
//! | `appStateKeys`, `AppStateKey`, `documentNames` | [`APP_STATE_KEYS`], [`AppStateKey`], [`AppStateKey::document_name`] |
//! | `appStateSchemas`, `AppStateDocs` | [`AppStateDocument::parse`], [`AppStateDocs`] (documents [`RecentsDoc`], [`FavouritesDoc`], [`TabsDoc`], [`RepoUiDoc`]) |
//! | `recentRepoSchema`, `favouriteRepoSchema`, `openTabSchema`, `graphColumnSchema`, `perRepoUiStateSchema` and their `z.infer` types | serde records [`RecentRepo`], [`FavouriteRepo`], [`OpenTab`], [`GraphColumn`], [`PerRepoUiState`], each with `validate()` |
//! | `graphFiltersSchema` | [`gitaverse_graph::GraphFilters`] (serde; ref names validated by `RefName`) |
//! | `graphColumnIds`, `defaultGraphColumns`, `defaultPerRepoUiState` | [`GRAPH_COLUMN_IDS`] ([`GraphColumnId`]), [`DEFAULT_GRAPH_COLUMNS`] / [`default_graph_columns`], [`default_per_repo_ui_state`] |
//! | `Partial<PerRepoUiState>` (the `repoUi.update` patch) | [`PerRepoUiStatePatch`] |
//! | `CURRENT_SCHEMA_VERSION`, the caps and commit limits | the same constants |
//! | `pathKey` | [`path_key`] |
//! | `migrations`, `migrateDocument`, `documentVersion`, `Migration`, `Migrated` | [`MIGRATIONS`], [`migrate_document`] / [`migrate_document_with`], [`document_version`], [`Migration`], [`Migrated`] |
//!
//! # Items other crates need beyond the TS barrel
//!
//! Dependants import the items of the TS barrel (`index.ts`), which this crate re-exports at
//! its root under their Rust names (rust-coding-standards.md §4), plus these Rust additions of
//! the session restore (F-020) and of "What's new" (F-148):
//!
//! | Rust addition | Purpose |
//! |---|---|
//! | [`TABS_SCHEMA_VERSION`], [`AppStateKey::schema_version`] | one schema version per key; `tabs` is at version 2 (migrated from 1 with a backup) |
//! | [`OpenTabKind`], [`TabView`], [`RepoTabView`], [`SavedFile`], [`SavedFileSource`], [`SavedFileArea`], [`BoardView`], [`ImaginationTabView`] | every tab kind and what each tab was showing; [`TabsDoc::active`] and [`Tabs::active`] / [`Tabs::set_with_active`] for the active tab |
//! | [`AppStateKey::Window`], [`WindowDoc`], [`WindowGeometry`], [`WindowMode`], [`WindowLayout`], [`ThemeName`], [`DiffModeName`], [`SizeByName`], [`SectionState`], [`WindowState`] ([`AppStateService::window`]) | the window's bounds and layout (`appstate/window`) |
//! | [`AppStateKey::WhatsNew`], [`WhatsNewDoc`], [`WhatsNewSeen`], [`SeenEntry`], [`SEEN_ENTRIES_CAP`], [`WhatsNew`] ([`AppStateService::whats_new`]) | the release notes the user has seen (`appstate/whats-new`, F-148) |

mod migrations;
mod model;
mod service;

#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod index_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod migrations_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod model_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod service_prop_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod service_tests;
#[cfg(test)]
mod test_support;

pub use migrations::{
    MIGRATIONS, Migrated, Migration, document_version, migrate_document, migrate_document_with,
};
pub use model::{
    APP_STATE_KEYS, AppStateDocs, AppStateDocument, AppStateKey, CURRENT_SCHEMA_VERSION,
    DEFAULT_GRAPH_COLUMNS, DEFAULT_INITIAL_COMMIT_LIMIT, FAVOURITES_CAP, FavouriteRepo,
    FavouritesDoc, GRAPH_COLUMN_IDS, GraphColumn, GraphColumnId, MAX_INITIAL_COMMIT_LIMIT,
    MIN_INITIAL_COMMIT_LIMIT, OpenTab, PerRepoUiState, PerRepoUiStatePatch, RECENTS_CAP,
    REPO_UI_CAP, RecentRepo, RecentsDoc, RepoUiDoc, RepoUiEntry, TABS_CAP, TabsDoc,
    default_graph_columns, default_per_repo_ui_state, path_key,
};
pub use model::{
    BoardView, DiffModeName, ImaginationTabView, OpenTabKind, PANEL_SIZE_MAX, PANEL_SIZE_MIN,
    RepoTabView, SavedFile, SavedFileArea, SavedFileSource, SectionState, SizeByName,
    TABS_SCHEMA_VERSION, TabView, ThemeName, WindowDoc, WindowGeometry, WindowLayout, WindowMode,
};
pub use model::{SEEN_ENTRIES_CAP, SeenEntry, WhatsNewDoc, WhatsNewSeen};
pub use service::{
    AppStateEvent, AppStateService, Favourites, Recents, RepoUi, Tabs, WhatsNew, WindowState,
};

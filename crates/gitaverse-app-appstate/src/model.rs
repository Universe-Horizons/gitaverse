//! Persisted application-state model: the document and entity records, their caps and their
//! validation. Port of `appstate/model.ts`.
//!
//! The zod schemas of TypeScript are serde records plus a validation step (rust-coding-standards.md
//! §13.5): serde checks the structure (types, required fields, enum values, integers), and
//! `validate()` checks what zod expressed beyond structure (string lengths, ranges, list caps,
//! the schema version literal). Unknown properties are ignored, as zod strips them.

use std::fmt;

use gitaverse_graph::GraphFilters;
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One persisted key; each is its own document in the `DocumentStorePort` (TS `AppStateKey`,
/// the members of `appStateKeys`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppStateKey {
    /// `recents`: recently opened repositories.
    Recents,
    /// `favourites`: favourite repositories.
    Favourites,
    /// `tabs`: open repository tabs.
    Tabs,
    /// `repoUi`: per-repository UI state.
    RepoUi,
    /// `window`: the window's bounds and layout (Rust addition, F-020 session restore).
    Window,
    /// `whatsNew`: the release notes the user has seen (Rust addition, F-148 "What's new").
    WhatsNew,
}

/// Every key, in the TS `appStateKeys` order (the order `load` reads them), then the Rust
/// additions.
pub const APP_STATE_KEYS: [AppStateKey; 6] = [
    AppStateKey::Recents,
    AppStateKey::Favourites,
    AppStateKey::Tabs,
    AppStateKey::RepoUi,
    AppStateKey::Window,
    AppStateKey::WhatsNew,
];

impl AppStateKey {
    /// The TS key string (`recents`, `favourites`, `tabs`, `repoUi`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Recents => "recents",
            Self::Favourites => "favourites",
            Self::Tabs => "tabs",
            Self::RepoUi => "repoUi",
            Self::Window => "window",
            Self::WhatsNew => "whatsNew",
        }
    }

    /// The document name in the store (TS `documentNames[key]`), e.g. `appstate/repo-ui`.
    pub const fn document_name(self) -> &'static str {
        match self {
            Self::Recents => "appstate/recents",
            Self::Favourites => "appstate/favourites",
            Self::Tabs => "appstate/tabs",
            Self::RepoUi => "appstate/repo-ui",
            Self::Window => "appstate/window",
            Self::WhatsNew => "appstate/whats-new",
        }
    }

    /// The schema version this build writes for the key's document (Rust addition): the keys
    /// whose shape never changed are at [`CURRENT_SCHEMA_VERSION`], `tabs` is at
    /// [`TABS_SCHEMA_VERSION`].
    pub const fn schema_version(self) -> u64 {
        match self {
            Self::Tabs => TABS_SCHEMA_VERSION,
            Self::Recents | Self::Favourites | Self::RepoUi | Self::Window | Self::WhatsNew => {
                CURRENT_SCHEMA_VERSION
            }
        }
    }

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Recents => 0,
            Self::Favourites => 1,
            Self::Tabs => 2,
            Self::RepoUi => 3,
            Self::Window => 4,
            Self::WhatsNew => 5,
        }
    }
}

impl fmt::Display for AppStateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Schema version of the documents whose shape never changed (`recents`, `favourites`,
/// `repoUi`) and of the Rust additions that start at 1 (`window`, `whatsNew`). Each key has its own
/// version: [`AppStateKey::schema_version`].
pub const CURRENT_SCHEMA_VERSION: u64 = 1;

/// Schema version of the `tabs` document (Rust addition): version 2 saves every tab kind, the
/// active tab and a small per-tab view (F-020 session restore).
pub const TABS_SCHEMA_VERSION: u64 = 2;

/// Maximum number of recent repositories kept (oldest dropped).
pub const RECENTS_CAP: usize = 50;
/// Maximum number of favourite repositories.
pub const FAVOURITES_CAP: usize = 1000;
/// Maximum number of open tabs.
pub const TABS_CAP: usize = 100;
/// Maximum number of repositories with remembered UI state (oldest-inserted dropped).
pub const REPO_UI_CAP: usize = 1000;
/// Default "Initial commits in graph".
pub const DEFAULT_INITIAL_COMMIT_LIMIT: u32 = 2000;
/// Minimum "Initial commits in graph".
pub const MIN_INITIAL_COMMIT_LIMIT: u32 = 500;
/// Maximum "Initial commits in graph".
pub const MAX_INITIAL_COMMIT_LIMIT: u32 = 1_000_000;

const PATH_MAX: usize = 4096;
const ALIAS_MAX: usize = 256;
const GRAPH_COLUMNS_MAX: usize = 32;
const REFS_MAX: usize = 10_000;
const REF_STRING_MAX: usize = 1024;
const AUTHORS_MAX: usize = 1000;
const AUTHOR_MAX: usize = 512;
const COLUMN_WIDTH_MIN: u32 = 16;
const COLUMN_WIDTH_MAX: u32 = 4000;
const SUMMARY_MAX: usize = 1024;
const DESCRIPTION_MAX: usize = 65_536;
const SEARCH_MAX: usize = 1024;
const PAGE_MAX: u32 = 10_000;
const ZOOM_MILLI_MIN: u32 = 50;
const ZOOM_MILLI_MAX: u32 = 32_000;
const ROTATION_MDEG_MAX: i32 = 360_000;
const PAN_MAX: i32 = 1_000_000;
const WINDOW_SIDE_MIN: u32 = 200;
const WINDOW_SIDE_MAX: u32 = 100_000;
const DISPLAY_MAX: usize = 64;
const GRAPH_ZOOM_MILLI_MIN: u32 = 100;
const GRAPH_ZOOM_MILLI_MAX: u32 = 10_000;
/// The bounds of a saved panel size. The window draws a size within its own limits; these only
/// refuse what no window can have.
pub const PANEL_SIZE_MIN: u32 = 1;
/// See [`PANEL_SIZE_MIN`].
pub const PANEL_SIZE_MAX: u32 = 100_000;
const SECTIONS_MAX: usize = 64;
const SECTION_NAME_MAX: usize = 256;
const BUILD_MAX: usize = 256;
/// Maximum number of release-note entries remembered as seen (and listed as last shown).
pub const SEEN_ENTRIES_CAP: usize = 5000;
const HASH_HEX_LEN: usize = 16;

/// A recently opened repository (TS `RecentRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRepo {
    /// Repository path (1 to 4096 characters).
    pub path: String,
    /// Display alias (1 to 256 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// When it was last opened, in milliseconds since the Unix epoch.
    pub last_opened_at: u64,
    /// The folder was not found when last opened (shown greyed out on the start screen).
    pub missing: bool,
}

/// A favourite repository (TS `FavouriteRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavouriteRepo {
    /// Repository path (1 to 4096 characters).
    pub path: String,
    /// When it was added, in milliseconds since the Unix epoch.
    pub added_at: u64,
}

/// An open tab (F-020). Worktrees of one repository share a `worktree_group` (TS `OpenTab`;
/// `kind` and `view` are Rust additions of `tabs` version 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTab {
    /// The folder the tab shows (1 to 4096 characters): the repository of a `Repo` tab, the
    /// folder of a `Folder` or `Imagination` tab. Empty for `Start` and `Demo` tabs and for
    /// the demo's Imagination tab.
    pub repo_path: String,
    /// Display alias (1 to 256 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Worktree group (1 to 4096 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_group: Option<String>,
    /// Display position.
    pub order: u64,
    /// What the tab shows (Rust addition; version 1 tabs are all repositories). Not written
    /// for a repository tab, so those keep the version 1 shape (also inside profiles).
    #[serde(default, skip_serializing_if = "OpenTabKind::is_repo")]
    pub kind: OpenTabKind,
    /// What the tab was showing (Rust addition): `repo` only on a `Repo` tab, `imagination`
    /// only on an `Imagination` tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<TabView>,
}

impl OpenTab {
    /// A repository tab without a saved view (the version 1 shape).
    pub fn repo(repo_path: impl Into<String>, order: u64) -> Self {
        Self {
            repo_path: repo_path.into(),
            alias: None,
            worktree_group: None,
            order,
            kind: OpenTabKind::Repo,
            view: None,
        }
    }
}

/// What a saved tab shows (Rust addition; version 1 tabs are all `Repo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenTabKind {
    /// `repo`: a repository.
    #[default]
    Repo,
    /// `folder`: a folder that is not a git repository.
    Folder,
    /// `imagination`: the sketchbook of a folder (an empty path is the demo's).
    Imagination,
    /// `start`: a new tab (the start screen).
    Start,
    /// `demo`: the demo repository.
    Demo,
}

impl OpenTabKind {
    /// Whether this is [`OpenTabKind::Repo`] (the default, not written).
    pub const fn is_repo(&self) -> bool {
        matches!(self, Self::Repo)
    }

    /// Whether tabs of this kind name a folder (`Repo`, `Folder`, `Imagination`).
    pub const fn has_path(self) -> bool {
        matches!(self, Self::Repo | Self::Folder | Self::Imagination)
    }
}

/// What a saved tab was showing (Rust addition, F-020).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabView {
    /// A repository tab's view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<RepoTabView>,
    /// An Imagination tab's view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imagination: Option<ImaginationTabView>,
}

/// What a repository tab was showing (Rust addition, F-020).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoTabView {
    /// The selected commit's object id (4 to 64 hex digits); `None` for the working changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    /// The diff pane's selected file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<SavedFile>,
    /// What the bottom pane showed.
    #[serde(default)]
    pub board: BoardView,
    /// The commit form's unsent summary (at most 1024 characters).
    #[serde(default)]
    pub commit_summary: String,
    /// The commit form's unsent description (at most 65 536 characters).
    #[serde(default)]
    pub commit_description: String,
    /// "Amend" was ticked.
    #[serde(default)]
    pub amend: bool,
    /// The graph search (at most 1024 characters).
    #[serde(default)]
    pub search: String,
}

/// A saved selected file (Rust addition, F-020).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    /// Its path in the repository (1 to 4096 characters).
    pub path: String,
    /// Where it came from.
    pub source: SavedFileSource,
    /// For a working-copy file: which side was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<SavedFileArea>,
}

/// Where a saved file came from (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedFileSource {
    /// `wip`: the working copy.
    Wip,
    /// `commit`: the selected commit.
    Commit,
}

/// Which side of a working-copy file was shown (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedFileArea {
    /// `staged`.
    Staged,
    /// `unstaged`.
    Unstaged,
}

/// What the bottom pane showed (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardView {
    /// `diff`.
    #[default]
    Diff,
    /// `impact`.
    Impact,
    /// `ledger`: gained and lost.
    Ledger,
    /// `tour`: the review tour.
    Tour,
}

/// What an Imagination tab was showing (Rust addition, F-020). Integers, so the documents keep
/// `Eq`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImaginationTabView {
    /// The open drawing, `.imagination/[<idea>/]<name>/drawing.json` (1 to 4096 characters);
    /// `None` for the gallery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<String>,
    /// The page, 0-based (at most 10 000).
    #[serde(default)]
    pub page: u32,
    /// Zoom in thousandths (1000 = 100 %, 50 to 32 000); `None` fits the drawing on open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom_milli: Option<u32>,
    /// Rotation in millidegrees (-360 000 to 360 000).
    #[serde(default)]
    pub rotation_mdeg: i32,
    /// Pan in view pixels (each at most 1 000 000 either way).
    #[serde(default)]
    pub pan: [i32; 2],
}

/// The window's bounds (Rust addition, F-020), in logical pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    /// Left edge (negative on a screen left of the primary one).
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// The windowed ("restore") width, 200 to 100 000.
    pub width: u32,
    /// The windowed ("restore") height, 200 to 100 000.
    pub height: u32,
    /// Windowed, maximized or full screen.
    pub mode: WindowMode,
    /// The screen's id (at most 64 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// How the window was shown (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowMode {
    /// `windowed`.
    #[default]
    Windowed,
    /// `maximized`.
    Maximized,
    /// `fullscreen`.
    Fullscreen,
}

/// The colour theme's name (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeName {
    /// `dark`.
    #[default]
    Dark,
    /// `light`.
    Light,
    /// `hc`: high contrast.
    #[serde(rename = "hc")]
    HighContrast,
}

/// Unified or split diff (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffModeName {
    /// `unified`.
    #[default]
    Unified,
    /// `split`.
    Split,
}

/// What the graph's star sizes follow (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SizeByName {
    /// `lines`.
    #[default]
    Lines,
    /// `files`.
    Files,
    /// `uniform`.
    Uniform,
}

/// Whether a section of the left panel is collapsed (Rust addition).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionState {
    /// The section's name (1 to 256 characters).
    pub name: String,
    /// Collapsed.
    pub collapsed: bool,
}

const fn yes() -> bool {
    true
}

const fn default_graph_zoom_milli() -> u32 {
    1000
}

/// The window's layout (Rust addition, F-020). Every field defaults to the start-up value, so
/// `{}` reads as the layout of a fresh window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent layout flags, each its own setting"
)]
pub struct WindowLayout {
    /// The colour theme.
    #[serde(default)]
    pub theme: ThemeName,
    /// The left panel is open.
    #[serde(default = "yes")]
    pub left_open: bool,
    /// The right panel is open.
    #[serde(default = "yes")]
    pub right_open: bool,
    /// The bottom pane is open.
    #[serde(default = "yes")]
    pub bottom_open: bool,
    /// The left panel's chosen width in pixels; absent for the automatic one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_width: Option<u32>,
    /// The right panel's chosen width in pixels; absent for the automatic one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_width: Option<u32>,
    /// The bottom pane's chosen height in pixels; absent for the automatic one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_height: Option<u32>,
    /// Unified or split diff.
    #[serde(default)]
    pub diff_mode: DiffModeName,
    /// The diff ignores whitespace.
    #[serde(default)]
    pub whitespace: bool,
    /// Changed files show as a tree.
    #[serde(default = "yes")]
    pub list_tree: bool,
    /// The graph's zoom in thousandths (100 to 10 000).
    #[serde(default = "default_graph_zoom_milli")]
    pub graph_zoom_milli: u32,
    /// What the star sizes follow.
    #[serde(default)]
    pub size_by: SizeByName,
    /// The left panel's sections (at most 64).
    #[serde(default)]
    pub sections: Vec<SectionState>,
}

impl Default for WindowLayout {
    fn default() -> Self {
        Self {
            theme: ThemeName::Dark,
            left_open: true,
            right_open: true,
            bottom_open: true,
            left_width: None,
            right_width: None,
            bottom_height: None,
            diff_mode: DiffModeName::Unified,
            whitespace: false,
            list_tree: true,
            graph_zoom_milli: default_graph_zoom_milli(),
            size_by: SizeByName::Lines,
            sections: Vec::new(),
        }
    }
}

/// A configurable graph column (F-003), TS `graphColumnIds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphColumnId {
    /// `refs`: Branch/Tag.
    Refs,
    /// `graph`.
    Graph,
    /// `message`.
    Message,
    /// `author`.
    Author,
    /// `date`.
    Date,
    /// `sha`.
    Sha,
}

/// Every graph column id, in display order (TS `graphColumnIds`).
pub const GRAPH_COLUMN_IDS: [GraphColumnId; 6] = [
    GraphColumnId::Refs,
    GraphColumnId::Graph,
    GraphColumnId::Message,
    GraphColumnId::Author,
    GraphColumnId::Date,
    GraphColumnId::Sha,
];

impl GraphColumnId {
    /// The TS string (`refs`, `graph`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refs => "refs",
            Self::Graph => "graph",
            Self::Message => "message",
            Self::Author => "author",
            Self::Date => "date",
            Self::Sha => "sha",
        }
    }

    /// The id whose TS string is `s`.
    pub fn from_name(s: &str) -> Option<Self> {
        GRAPH_COLUMN_IDS.into_iter().find(|id| id.as_str() == s)
    }
}

/// A graph column's layout (F-003), TS `GraphColumn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphColumn {
    /// Which column.
    pub id: GraphColumnId,
    /// Whether it is shown.
    pub visible: bool,
    /// Width in pixels (16 to 4000); `None` uses the default width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

const fn column(id: GraphColumnId, visible: bool) -> GraphColumn {
    GraphColumn {
        id,
        visible,
        width: None,
    }
}

/// The default column layout: Branch/Tag, Graph and Message on; Author, Date and SHA off
/// (TS `defaultGraphColumns`).
pub const DEFAULT_GRAPH_COLUMNS: [GraphColumn; 6] = [
    column(GraphColumnId::Refs, true),
    column(GraphColumnId::Graph, true),
    column(GraphColumnId::Message, true),
    column(GraphColumnId::Author, false),
    column(GraphColumnId::Date, false),
    column(GraphColumnId::Sha, false),
];

/// [`DEFAULT_GRAPH_COLUMNS`] as a list.
pub fn default_graph_columns() -> Vec<GraphColumn> {
    DEFAULT_GRAPH_COLUMNS.to_vec()
}

const fn default_initial_commit_limit() -> u32 {
    DEFAULT_INITIAL_COMMIT_LIMIT
}

/// Per-repository UI state (F-003, F-005, F-006, F-007), TS `PerRepoUiState`.
///
/// Every field has a default (serde fills absent fields like the zod `.default`), so `{}`
/// deserialises to [`default_per_repo_ui_state`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerRepoUiState {
    /// Column layout (at most 32 columns).
    #[serde(default = "default_graph_columns")]
    pub graph_columns: Vec<GraphColumn>,
    /// Hidden refs (at most 10 000, each 1 to 1024 characters).
    #[serde(default)]
    pub hidden_refs: Vec<String>,
    /// Soloed refs (at most 10 000, each 1 to 1024 characters).
    #[serde(default)]
    pub soloed_refs: Vec<String>,
    /// The graph filters (ref names are validated when deserialised).
    #[serde(default)]
    pub filters: GraphFilters,
    /// "Initial commits in graph", from [`MIN_INITIAL_COMMIT_LIMIT`] to
    /// [`MAX_INITIAL_COMMIT_LIMIT`].
    #[serde(default = "default_initial_commit_limit")]
    pub initial_commit_limit: u32,
}

/// A fresh default [`PerRepoUiState`] (TS `defaultPerRepoUiState`).
pub fn default_per_repo_ui_state() -> PerRepoUiState {
    PerRepoUiState {
        graph_columns: default_graph_columns(),
        hidden_refs: Vec::new(),
        soloed_refs: Vec::new(),
        filters: GraphFilters::default(),
        initial_commit_limit: DEFAULT_INITIAL_COMMIT_LIMIT,
    }
}

impl Default for PerRepoUiState {
    fn default() -> Self {
        default_per_repo_ui_state()
    }
}

/// A partial [`PerRepoUiState`] for `repo_ui().update` (TS `Partial<PerRepoUiState>`): `None`
/// fields keep the saved value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerRepoUiStatePatch {
    /// New column layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_columns: Option<Vec<GraphColumn>>,
    /// New hidden refs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_refs: Option<Vec<String>>,
    /// New soloed refs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soloed_refs: Option<Vec<String>>,
    /// New graph filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<GraphFilters>,
    /// New initial commit limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_commit_limit: Option<u32>,
}

impl PerRepoUiStatePatch {
    /// `state` with the fields this patch sets replaced.
    pub fn apply_to(&self, state: &PerRepoUiState) -> PerRepoUiState {
        PerRepoUiState {
            graph_columns: self
                .graph_columns
                .clone()
                .unwrap_or_else(|| state.graph_columns.clone()),
            hidden_refs: self
                .hidden_refs
                .clone()
                .unwrap_or_else(|| state.hidden_refs.clone()),
            soloed_refs: self
                .soloed_refs
                .clone()
                .unwrap_or_else(|| state.soloed_refs.clone()),
            filters: self
                .filters
                .clone()
                .unwrap_or_else(|| state.filters.clone()),
            initial_commit_limit: self
                .initial_commit_limit
                .unwrap_or(state.initial_commit_limit),
        }
    }
}

/// One repository's entry of the `repoUi` document. Entries are a list (not a record), so a
/// repository key such as `__proto__` is harmless.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoUiEntry {
    /// Repository key (repository id or path, 1 to 4096 characters).
    pub key: String,
    /// Its UI state.
    pub state: PerRepoUiState,
}

/// The `recents` document (TS `RecentsDoc`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentsDoc {
    /// Always [`CURRENT_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// Most recent first, at most [`RECENTS_CAP`].
    pub items: Vec<RecentRepo>,
}

/// The `favourites` document (TS `FavouritesDoc`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavouritesDoc {
    /// Always [`CURRENT_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// In the order they were added, at most [`FAVOURITES_CAP`].
    pub items: Vec<FavouriteRepo>,
}

/// The `tabs` document (TS `TabsDoc`; `active` is a Rust addition of version 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabsDoc {
    /// Always [`TABS_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// In display order, at most [`TABS_CAP`].
    pub items: Vec<OpenTab>,
    /// The active tab, an index into `items`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<u64>,
}

/// The `window` document (Rust addition, F-020): the window's bounds and layout, per machine
/// (a profile switch does not change it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowDoc {
    /// Always [`CURRENT_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// Where the window was; `None` until it was saved once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<WindowGeometry>,
    /// The layout.
    #[serde(default)]
    pub layout: WindowLayout,
}

/// The `whatsNew` document (Rust addition, F-148): which release notes the user has seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewDoc {
    /// Always [`CURRENT_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// What was seen; `None` until something was recorded once (a first launch tells this
    /// apart from "seen nothing").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<WhatsNewSeen>,
}

/// The release notes seen at one point (Rust addition, F-148).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsNewSeen {
    /// The build that recorded it (1 to 256 characters).
    pub build: String,
    /// When it was recorded, in milliseconds since the Unix epoch.
    pub recorded_at: u64,
    /// Every entry of that build's changelog (at most [`SEEN_ENTRIES_CAP`]).
    pub entries: Vec<SeenEntry>,
    /// The entry ids the dialog listed at the last update (at most [`SEEN_ENTRIES_CAP`]), each
    /// 16 lowercase hex digits.
    #[serde(default)]
    pub last_shown: Vec<String>,
}

/// One seen changelog entry (Rust addition): hashes as 16 lowercase hex digits, since 64-bit
/// numbers do not survive JavaScript-compatible JSON tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenEntry {
    /// The entry's identity hash.
    pub id: String,
    /// The hash of its whole text.
    pub content: String,
}

/// The `repoUi` document (TS `RepoUiDoc`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoUiDoc {
    /// Always [`CURRENT_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// Oldest-inserted first, at most [`REPO_UI_CAP`].
    pub repos: Vec<RepoUiEntry>,
}

/// The document of each key (TS `AppStateDocs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStateDocs {
    /// `recents`.
    pub recents: RecentsDoc,
    /// `favourites`.
    pub favourites: FavouritesDoc,
    /// `tabs`.
    pub tabs: TabsDoc,
    /// `repoUi`.
    pub repo_ui: RepoUiDoc,
    /// `window` (Rust addition).
    pub window: WindowDoc,
    /// `whatsNew` (Rust addition).
    pub whats_new: WhatsNewDoc,
}

impl AppStateDocs {
    /// Empty documents: what a missing document reads as (TS `emptyDocs`).
    pub fn empty() -> Self {
        Self {
            recents: RecentsDoc {
                schema_version: AppStateKey::Recents.schema_version(),
                items: Vec::new(),
            },
            favourites: FavouritesDoc {
                schema_version: AppStateKey::Favourites.schema_version(),
                items: Vec::new(),
            },
            tabs: TabsDoc {
                schema_version: AppStateKey::Tabs.schema_version(),
                items: Vec::new(),
                active: None,
            },
            repo_ui: RepoUiDoc {
                schema_version: AppStateKey::RepoUi.schema_version(),
                repos: Vec::new(),
            },
            window: WindowDoc {
                schema_version: AppStateKey::Window.schema_version(),
                geometry: None,
                layout: WindowLayout::default(),
            },
            whats_new: WhatsNewDoc {
                schema_version: AppStateKey::WhatsNew.schema_version(),
                seen: None,
            },
        }
    }

    /// The document of `key`.
    pub fn get(&self, key: AppStateKey) -> AppStateDocument {
        match key {
            AppStateKey::Recents => AppStateDocument::Recents(self.recents.clone()),
            AppStateKey::Favourites => AppStateDocument::Favourites(self.favourites.clone()),
            AppStateKey::Tabs => AppStateDocument::Tabs(self.tabs.clone()),
            AppStateKey::RepoUi => AppStateDocument::RepoUi(self.repo_ui.clone()),
            AppStateKey::Window => AppStateDocument::Window(self.window.clone()),
            AppStateKey::WhatsNew => AppStateDocument::WhatsNew(self.whats_new.clone()),
        }
    }

    /// Replaces the document of `doc`'s key.
    pub fn set(&mut self, doc: AppStateDocument) {
        match doc {
            AppStateDocument::Recents(d) => self.recents = d,
            AppStateDocument::Favourites(d) => self.favourites = d,
            AppStateDocument::Tabs(d) => self.tabs = d,
            AppStateDocument::RepoUi(d) => self.repo_ui = d,
            AppStateDocument::Window(d) => self.window = d,
            AppStateDocument::WhatsNew(d) => self.whats_new = d,
        }
    }
}

impl Default for AppStateDocs {
    fn default() -> Self {
        Self::empty()
    }
}

/// A current-version document of any key (the TS `appStateSchemas` map, as one parser).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppStateDocument {
    /// `recents`.
    Recents(RecentsDoc),
    /// `favourites`.
    Favourites(FavouritesDoc),
    /// `tabs`.
    Tabs(TabsDoc),
    /// `repoUi`.
    RepoUi(RepoUiDoc),
    /// `window` (Rust addition).
    Window(WindowDoc),
    /// `whatsNew` (Rust addition).
    WhatsNew(WhatsNewDoc),
}

impl AppStateDocument {
    /// Parses and validates a stored current-version document of `key` (TS
    /// `appStateSchemas[key].safeParse`).
    ///
    /// # Errors
    ///
    /// `ParseError` (`error.appstate.invalid-document`, with the first problem as the
    /// `reason` parameter) when the value does not have the document's shape or breaks a rule.
    pub fn parse(key: AppStateKey, value: &Value) -> Result<Self> {
        let parsed: std::result::Result<Self, String> = match key {
            AppStateKey::Recents => parse_doc(value).map(Self::Recents),
            AppStateKey::Favourites => parse_doc(value).map(Self::Favourites),
            AppStateKey::Tabs => parse_doc(value).map(Self::Tabs),
            AppStateKey::RepoUi => parse_doc(value).map(Self::RepoUi),
            AppStateKey::Window => parse_doc(value).map(Self::Window),
            AppStateKey::WhatsNew => parse_doc(value).map(Self::WhatsNew),
        };
        parsed.map_err(|reason| invalid_document(key, &reason))
    }

    /// The key this document belongs to.
    pub const fn key(&self) -> AppStateKey {
        match self {
            Self::Recents(_) => AppStateKey::Recents,
            Self::Favourites(_) => AppStateKey::Favourites,
            Self::Tabs(_) => AppStateKey::Tabs,
            Self::RepoUi(_) => AppStateKey::RepoUi,
            Self::Window(_) => AppStateKey::Window,
            Self::WhatsNew(_) => AppStateKey::WhatsNew,
        }
    }

    /// The JSON written to the store.
    ///
    /// # Errors
    ///
    /// `Internal` if serde cannot serialise the record (not expected for these types).
    pub fn to_value(&self) -> Result<Value> {
        let r = match self {
            Self::Recents(d) => serde_json::to_value(d),
            Self::Favourites(d) => serde_json::to_value(d),
            Self::Tabs(d) => serde_json::to_value(d),
            Self::RepoUi(d) => serde_json::to_value(d),
            Self::Window(d) => serde_json::to_value(d),
            Self::WhatsNew(d) => serde_json::to_value(d),
        };
        r.map_err(|e| AppError::internal(format!("appstate document not serialisable: {e}")))
    }
}

fn parse_doc<T>(value: &Value) -> std::result::Result<T, String>
where
    T: serde::de::DeserializeOwned + Validate,
{
    let doc: T = T::deserialize(value).map_err(|e| e.to_string())?;
    match doc.issue() {
        Some(issue) => Err(issue),
        None => Ok(doc),
    }
}

fn invalid_document(key: AppStateKey, reason: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.appstate.invalid-document",
            "The saved {key} is invalid: {reason}",
        )
        .with_param("key", key.as_str())
        .with_param("reason", reason),
    )
    .with_detail("key", key.as_str())
}

/// `InvalidArgument` `error.appstate.invalid` with `fallback` (the service's input errors).
pub(crate) fn invalid(message: Message) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

/// The `error.appstate.invalid` message "The value is not valid: {reason}".
pub(crate) fn invalid_value(reason: &str) -> AppError {
    invalid(
        Message::new("error.appstate.invalid", "The value is not valid: {reason}")
            .with_param("reason", reason),
    )
}

/// The rules zod expressed beyond structure. `issue` returns the first broken rule, worded
/// like the zod message.
pub(crate) trait Validate {
    fn issue(&self) -> Option<String>;
}

macro_rules! public_validate {
    ($($t:ty),* $(,)?) => {$(
        impl $t {
            /// Checks the rules the TS schema expressed beyond structure (lengths, ranges,
            /// caps, the schema version).
            ///
            /// # Errors
            ///
            /// `InvalidArgument` (`error.appstate.invalid`, the first problem as `reason`).
            pub fn validate(&self) -> Result<()> {
                match Validate::issue(self) {
                    Some(reason) => Err(invalid_value(&reason)),
                    None => Ok(()),
                }
            }
        }
    )*};
}

public_validate!(
    RecentRepo,
    FavouriteRepo,
    OpenTab,
    GraphColumn,
    PerRepoUiState,
    RepoUiEntry,
    RecentsDoc,
    FavouritesDoc,
    TabsDoc,
    RepoUiDoc,
    WindowGeometry,
    WindowLayout,
    WindowDoc,
    WhatsNewSeen,
    WhatsNewDoc,
);

/// Length in UTF-16 code units, as JavaScript (and so zod) counts it.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn check_string(field: &str, s: &str, min: usize, max: usize) -> Option<String> {
    let len = js_len(s);
    if len < min {
        Some(format!(
            "{field}: String must contain at least {min} character(s)"
        ))
    } else if len > max {
        Some(format!(
            "{field}: String must contain at most {max} character(s)"
        ))
    } else {
        None
    }
}

fn check_optional(field: &str, s: Option<&String>, max: usize) -> Option<String> {
    s.and_then(|s| check_string(field, s, 1, max))
}

fn check_len<T>(field: &str, items: &[T], max: usize) -> Option<String> {
    (items.len() > max).then(|| format!("{field}: Array must contain at most {max} element(s)"))
}

fn check_version(v: u64, expected: u64) -> Option<String> {
    (v != expected).then(|| format!("schemaVersion: Invalid literal value, expected {expected}"))
}

fn check_max<T: PartialOrd + fmt::Display + Copy>(field: &str, v: T, max: T) -> Option<String> {
    (v > max).then(|| format!("{field}: Number must be less than or equal to {max}"))
}

fn check_range<T: PartialOrd + fmt::Display + Copy>(
    field: &str,
    v: T,
    min: T,
    max: T,
) -> Option<String> {
    if v < min {
        Some(format!(
            "{field}: Number must be greater than or equal to {min}"
        ))
    } else {
        check_max(field, v, max)
    }
}

fn first_issue<'a, T: Validate + 'a>(items: impl IntoIterator<Item = &'a T>) -> Option<String> {
    items.into_iter().find_map(Validate::issue)
}

impl Validate for RecentRepo {
    fn issue(&self) -> Option<String> {
        check_string("path", &self.path, 1, PATH_MAX)
            .or_else(|| check_optional("alias", self.alias.as_ref(), ALIAS_MAX))
    }
}

impl Validate for FavouriteRepo {
    fn issue(&self) -> Option<String> {
        check_string("path", &self.path, 1, PATH_MAX)
    }
}

impl Validate for OpenTab {
    fn issue(&self) -> Option<String> {
        let path = match self.kind {
            OpenTabKind::Repo | OpenTabKind::Folder => {
                check_string("repoPath", &self.repo_path, 1, PATH_MAX)
            }
            // An empty path is the demo's sketchbook.
            OpenTabKind::Imagination => check_string("repoPath", &self.repo_path, 0, PATH_MAX),
            OpenTabKind::Start | OpenTabKind::Demo => (!self.repo_path.is_empty())
                .then(|| "repoPath: must be empty for a start or demo tab".to_owned()),
        };
        path.or_else(|| check_optional("alias", self.alias.as_ref(), ALIAS_MAX))
            .or_else(|| check_optional("worktreeGroup", self.worktree_group.as_ref(), PATH_MAX))
            .or_else(|| self.view.as_ref().and_then(|v| view_issue(self.kind, v)))
    }
}

fn view_issue(kind: OpenTabKind, view: &TabView) -> Option<String> {
    if view.repo.is_some() && kind != OpenTabKind::Repo {
        return Some("view.repo: only a repository tab has one".to_owned());
    }
    if view.imagination.is_some() && kind != OpenTabKind::Imagination {
        return Some("view.imagination: only an Imagination tab has one".to_owned());
    }
    view.repo
        .as_ref()
        .and_then(repo_view_issue)
        .or_else(|| view.imagination.as_ref().and_then(imagination_view_issue))
}

fn repo_view_issue(v: &RepoTabView) -> Option<String> {
    let selection = v.selection.as_ref().and_then(|id| {
        let hex = (4..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
        (!hex).then(|| "view.repo.selection: expected 4 to 64 hex digits".to_owned())
    });
    selection
        .or_else(|| {
            v.file
                .as_ref()
                .and_then(|f| check_string("view.repo.file.path", &f.path, 1, PATH_MAX))
        })
        .or_else(|| check_string("view.repo.commitSummary", &v.commit_summary, 0, SUMMARY_MAX))
        .or_else(|| {
            check_string(
                "view.repo.commitDescription",
                &v.commit_description,
                0,
                DESCRIPTION_MAX,
            )
        })
        .or_else(|| check_string("view.repo.search", &v.search, 0, SEARCH_MAX))
}

fn imagination_view_issue(v: &ImaginationTabView) -> Option<String> {
    check_optional("view.imagination.drawing", v.drawing.as_ref(), PATH_MAX)
        .or_else(|| check_max("view.imagination.page", v.page, PAGE_MAX))
        .or_else(|| {
            v.zoom_milli.and_then(|z| {
                check_range(
                    "view.imagination.zoomMilli",
                    z,
                    ZOOM_MILLI_MIN,
                    ZOOM_MILLI_MAX,
                )
            })
        })
        .or_else(|| {
            check_range(
                "view.imagination.rotationMdeg",
                v.rotation_mdeg,
                -ROTATION_MDEG_MAX,
                ROTATION_MDEG_MAX,
            )
        })
        .or_else(|| {
            v.pan
                .iter()
                .find_map(|p| check_range("view.imagination.pan", *p, -PAN_MAX, PAN_MAX))
        })
}

impl Validate for WindowGeometry {
    fn issue(&self) -> Option<String> {
        check_range("width", self.width, WINDOW_SIDE_MIN, WINDOW_SIDE_MAX)
            .or_else(|| check_range("height", self.height, WINDOW_SIDE_MIN, WINDOW_SIDE_MAX))
            .or_else(|| check_optional("display", self.display.as_ref(), DISPLAY_MAX))
    }
}

impl Validate for WindowLayout {
    fn issue(&self) -> Option<String> {
        check_range(
            "graphZoomMilli",
            self.graph_zoom_milli,
            GRAPH_ZOOM_MILLI_MIN,
            GRAPH_ZOOM_MILLI_MAX,
        )
        .or_else(|| {
            [
                ("leftWidth", self.left_width),
                ("rightWidth", self.right_width),
                ("bottomHeight", self.bottom_height),
            ]
            .into_iter()
            .find_map(|(name, size)| {
                size.and_then(|v| check_range(name, v, PANEL_SIZE_MIN, PANEL_SIZE_MAX))
            })
        })
        .or_else(|| check_len("sections", &self.sections, SECTIONS_MAX))
        .or_else(|| {
            self.sections
                .iter()
                .find_map(|s| check_string("sections.name", &s.name, 1, SECTION_NAME_MAX))
        })
    }
}

impl Validate for WindowDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version, AppStateKey::Window.schema_version())
            .or_else(|| self.geometry.as_ref().and_then(Validate::issue))
            .or_else(|| self.layout.issue())
    }
}

fn check_hash(field: &str, s: &str) -> Option<String> {
    let hex = s.len() == HASH_HEX_LEN
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (!hex).then(|| format!("{field}: must be {HASH_HEX_LEN} lowercase hex digits"))
}

impl Validate for WhatsNewSeen {
    fn issue(&self) -> Option<String> {
        check_string("build", &self.build, 1, BUILD_MAX)
            .or_else(|| check_len("entries", &self.entries, SEEN_ENTRIES_CAP))
            .or_else(|| check_len("lastShown", &self.last_shown, SEEN_ENTRIES_CAP))
            .or_else(|| {
                self.entries.iter().find_map(|e| {
                    check_hash("entries.id", &e.id)
                        .or_else(|| check_hash("entries.content", &e.content))
                })
            })
            .or_else(|| {
                self.last_shown
                    .iter()
                    .find_map(|id| check_hash("lastShown", id))
            })
    }
}

impl Validate for WhatsNewDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version, AppStateKey::WhatsNew.schema_version())
            .or_else(|| self.seen.as_ref().and_then(Validate::issue))
    }
}

impl Validate for GraphColumn {
    fn issue(&self) -> Option<String> {
        match self.width {
            Some(w) if w < COLUMN_WIDTH_MIN => Some(format!(
                "width: Number must be greater than or equal to {COLUMN_WIDTH_MIN}"
            )),
            Some(w) if w > COLUMN_WIDTH_MAX => Some(format!(
                "width: Number must be less than or equal to {COLUMN_WIDTH_MAX}"
            )),
            _ => None,
        }
    }
}

fn filters_issue(f: &GraphFilters) -> Option<String> {
    check_len("filters.hidden", &f.hidden, REFS_MAX)
        .or_else(|| check_len("filters.soloed", &f.soloed, REFS_MAX))
        .or_else(|| check_len("filters.authors", &f.authors, AUTHORS_MAX))
        .or_else(|| {
            f.authors
                .iter()
                .find_map(|a| check_string("filters.authors", a, 0, AUTHOR_MAX))
        })
}

impl Validate for PerRepoUiState {
    fn issue(&self) -> Option<String> {
        let limit = self.initial_commit_limit;
        check_len("graphColumns", &self.graph_columns, GRAPH_COLUMNS_MAX)
            .or_else(|| first_issue(&self.graph_columns))
            .or_else(|| check_len("hiddenRefs", &self.hidden_refs, REFS_MAX))
            .or_else(|| {
                self.hidden_refs
                    .iter()
                    .find_map(|r| check_string("hiddenRefs", r, 1, REF_STRING_MAX))
            })
            .or_else(|| check_len("soloedRefs", &self.soloed_refs, REFS_MAX))
            .or_else(|| {
                self.soloed_refs
                    .iter()
                    .find_map(|r| check_string("soloedRefs", r, 1, REF_STRING_MAX))
            })
            .or_else(|| filters_issue(&self.filters))
            .or_else(|| {
                (limit < MIN_INITIAL_COMMIT_LIMIT).then(|| {
                    format!(
                        "initialCommitLimit: Number must be greater than or equal to \
                         {MIN_INITIAL_COMMIT_LIMIT}"
                    )
                })
            })
            .or_else(|| {
                (limit > MAX_INITIAL_COMMIT_LIMIT).then(|| {
                    format!(
                        "initialCommitLimit: Number must be less than or equal to \
                         {MAX_INITIAL_COMMIT_LIMIT}"
                    )
                })
            })
    }
}

impl Validate for RepoUiEntry {
    fn issue(&self) -> Option<String> {
        check_string("key", &self.key, 1, PATH_MAX).or_else(|| self.state.issue())
    }
}

impl Validate for RecentsDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version, AppStateKey::Recents.schema_version())
            .or_else(|| check_len("items", &self.items, RECENTS_CAP))
            .or_else(|| first_issue(&self.items))
    }
}

impl Validate for FavouritesDoc {
    fn issue(&self) -> Option<String> {
        check_version(
            self.schema_version,
            AppStateKey::Favourites.schema_version(),
        )
        .or_else(|| check_len("items", &self.items, FAVOURITES_CAP))
        .or_else(|| first_issue(&self.items))
    }
}

impl Validate for TabsDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version, AppStateKey::Tabs.schema_version())
            .or_else(|| check_len("items", &self.items, TABS_CAP))
            .or_else(|| first_issue(&self.items))
            .or_else(|| tabs_issue(&self.items, self.active))
    }
}

/// The rules over a whole tab list (Rust addition): at most one demo tab, `active` in range.
pub(crate) fn tabs_issue(items: &[OpenTab], active: Option<u64>) -> Option<String> {
    let demos = items.iter().filter(|t| t.kind == OpenTabKind::Demo).count();
    if demos > 1 {
        return Some("items: at most one demo tab".to_owned());
    }
    let len = u64::try_from(items.len()).unwrap_or(u64::MAX);
    active
        .filter(|a| *a >= len)
        .map(|_| "active: must point at one of the tabs".to_owned())
}

impl Validate for RepoUiDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version, AppStateKey::RepoUi.schema_version())
            .or_else(|| check_len("repos", &self.repos, REPO_UI_CAP))
            .or_else(|| first_issue(&self.repos))
    }
}

/// Comparison key of a repository path (TS `pathKey`): trailing separators trimmed;
/// Windows-style paths (drive letter or UNC) compare case-insensitively and with `/` for `\`.
pub fn path_key(path: &str) -> String {
    let trimmed = trim_trailing_separators(path);
    let b = trimmed.as_bytes();
    let drive = matches!(b, [l, b':', b'\\' | b'/', ..] if l.is_ascii_alphabetic());
    if drive || trimmed.starts_with("\\\\") {
        trimmed.replace('\\', "/").to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn is_separator(b: u8) -> bool {
    b == b'/' || b == b'\\'
}

/// Trims trailing `/` and `\` but never reduces a path to nothing (`/`, `C:\` stay), TS
/// `trimTrailingSeparators`.
pub(crate) fn trim_trailing_separators(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes.get(end - 1).copied().is_some_and(is_separator) {
        end -= 1;
    }
    // Separators are ASCII, so `end` is on a character boundary.
    let trimmed = path.get(..end).unwrap_or(path);
    // `C:` would lose its root separator.
    let bare_drive = matches!(trimmed.as_bytes(), [l, b':'] if l.is_ascii_alphabetic());
    if bare_drive && end < bytes.len() {
        path.get(..=end).unwrap_or(path)
    } else {
        trimmed
    }
}

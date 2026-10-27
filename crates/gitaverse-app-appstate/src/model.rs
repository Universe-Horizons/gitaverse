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
}

/// Every key, in the TS `appStateKeys` order (the order `load` reads them).
pub const APP_STATE_KEYS: [AppStateKey; 4] = [
    AppStateKey::Recents,
    AppStateKey::Favourites,
    AppStateKey::Tabs,
    AppStateKey::RepoUi,
];

impl AppStateKey {
    /// The TS key string (`recents`, `favourites`, `tabs`, `repoUi`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Recents => "recents",
            Self::Favourites => "favourites",
            Self::Tabs => "tabs",
            Self::RepoUi => "repoUi",
        }
    }

    /// The document name in the store (TS `documentNames[key]`), e.g. `appstate/repo-ui`.
    pub const fn document_name(self) -> &'static str {
        match self {
            Self::Recents => "appstate/recents",
            Self::Favourites => "appstate/favourites",
            Self::Tabs => "appstate/tabs",
            Self::RepoUi => "appstate/repo-ui",
        }
    }

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Recents => 0,
            Self::Favourites => 1,
            Self::Tabs => 2,
            Self::RepoUi => 3,
        }
    }
}

impl fmt::Display for AppStateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Schema version written by this build for every document.
pub const CURRENT_SCHEMA_VERSION: u64 = 1;

/// Maximum number of recent repositories kept (oldest dropped).
pub const RECENTS_CAP: usize = 50;
/// Maximum number of favourite repositories.
pub const FAVOURITES_CAP: usize = 1000;
/// Maximum number of open tabs.
pub const TABS_CAP: usize = 100;
/// Maximum number of repositories with remembered UI state (oldest-inserted dropped).
pub const REPO_UI_CAP: usize = 1000;
/// Default "Initial commits in graph" (GitKraken default 2000).
pub const DEFAULT_INITIAL_COMMIT_LIMIT: u32 = 2000;
/// Minimum "Initial commits in graph" (GitKraken minimum 500).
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

/// An open repository tab (F-020). Worktrees of one repository share a `worktree_group`
/// (TS `OpenTab`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTab {
    /// Repository path (1 to 4096 characters).
    pub repo_path: String,
    /// Display alias (1 to 256 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Worktree group (1 to 4096 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_group: Option<String>,
    /// Display position.
    pub order: u64,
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

/// The `tabs` document (TS `TabsDoc`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabsDoc {
    /// Always [`CURRENT_SCHEMA_VERSION`] once validated.
    pub schema_version: u64,
    /// In display order, at most [`TABS_CAP`].
    pub items: Vec<OpenTab>,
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
}

impl AppStateDocs {
    /// Empty documents: what a missing document reads as (TS `emptyDocs`).
    pub fn empty() -> Self {
        let v = CURRENT_SCHEMA_VERSION;
        Self {
            recents: RecentsDoc {
                schema_version: v,
                items: Vec::new(),
            },
            favourites: FavouritesDoc {
                schema_version: v,
                items: Vec::new(),
            },
            tabs: TabsDoc {
                schema_version: v,
                items: Vec::new(),
            },
            repo_ui: RepoUiDoc {
                schema_version: v,
                repos: Vec::new(),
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
        }
    }

    /// Replaces the document of `doc`'s key.
    pub fn set(&mut self, doc: AppStateDocument) {
        match doc {
            AppStateDocument::Recents(d) => self.recents = d,
            AppStateDocument::Favourites(d) => self.favourites = d,
            AppStateDocument::Tabs(d) => self.tabs = d,
            AppStateDocument::RepoUi(d) => self.repo_ui = d,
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

fn check_version(v: u64) -> Option<String> {
    (v != CURRENT_SCHEMA_VERSION)
        .then(|| format!("schemaVersion: Invalid literal value, expected {CURRENT_SCHEMA_VERSION}"))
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
        check_string("repoPath", &self.repo_path, 1, PATH_MAX)
            .or_else(|| check_optional("alias", self.alias.as_ref(), ALIAS_MAX))
            .or_else(|| check_optional("worktreeGroup", self.worktree_group.as_ref(), PATH_MAX))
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
        check_version(self.schema_version)
            .or_else(|| check_len("items", &self.items, RECENTS_CAP))
            .or_else(|| first_issue(&self.items))
    }
}

impl Validate for FavouritesDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version)
            .or_else(|| check_len("items", &self.items, FAVOURITES_CAP))
            .or_else(|| first_issue(&self.items))
    }
}

impl Validate for TabsDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version)
            .or_else(|| check_len("items", &self.items, TABS_CAP))
            .or_else(|| first_issue(&self.items))
    }
}

impl Validate for RepoUiDoc {
    fn issue(&self) -> Option<String> {
        check_version(self.schema_version)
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

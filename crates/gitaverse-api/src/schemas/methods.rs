//! The method and event schemas of the read and app-state groups (`schemas/methods.ts`): the
//! inline result types (`<Marker>Result`), the event payloads (`<Marker>Payload`) and the
//! marker types (modules [`methods`](crate::methods) and [`events`](crate::events)).

use gitaverse_application::{
    AppStateKey, FavouriteRepo, GraphColumn, OpenTab, PerRepoUiState, RecentRepo, RefreshCause,
    WhatsNewSeen, WindowGeometry, WindowLayout,
};
use gitaverse_domain::{ChangeArea, Generations};
use serde::{Deserialize, Serialize};

use super::dtos::{
    AvatarRefDto, CommitSummaryDto, ConfigEntryDto, DoctorCheck, FileHistoryEntryDto,
    GraphHandleDto, RepoSummaryDto, RepositoryInfoDto,
};

/// Version of the envelope and method protocol; bumped on breaking wire changes (TS
/// `API_PROTOCOL_VERSION`).
pub const API_PROTOCOL_VERSION: u32 = 1;

/// `app.version` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppVersionResult {
    /// Product name (`gitaverse`).
    pub name: String,
    /// Core version.
    pub version: String,
    /// [`API_PROTOCOL_VERSION`].
    pub protocol: u32,
}

/// `app.doctor` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppDoctorResult {
    /// Core version.
    pub version: String,
    /// [`API_PROTOCOL_VERSION`].
    pub protocol: u32,
    /// Open sessions.
    pub sessions: Vec<RepoSummaryDto>,
    /// Host checks.
    pub checks: Vec<DoctorCheck>,
}

/// `repos.open` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReposOpenResult {
    /// The session id.
    pub repo_id: String,
    /// The repository.
    pub info: RepositoryInfoDto,
    /// The session as `repos.list` shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<RepoSummaryDto>,
}

/// `repos.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposListResult {
    /// Open sessions, in opening order.
    pub repos: Vec<RepoSummaryDto>,
}

/// `repos.check` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReposCheckResult {
    /// Why the session does less than usual now (`repo.degraded` reasons, sorted; empty when
    /// it is fully watched).
    pub degraded: Vec<String>,
}

/// `graph.loadMore` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphLoadMoreResult {
    /// View rows now.
    pub total: u64,
    /// The walk is complete.
    pub complete: bool,
}

/// `commits.search` result: one page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitsSearchResult {
    /// The commits of the page.
    pub items: Vec<CommitSummaryDto>,
    /// Cursor of the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// `history.file` result: one page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFileResult {
    /// The entries of the page.
    pub items: Vec<FileHistoryEntryDto>,
    /// Cursor of the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// `config.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigListResult {
    /// The entries.
    pub entries: Vec<ConfigEntryDto>,
}

/// `avatars.resolve` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarsResolveResult {
    /// One avatar per identity, in order.
    pub avatars: Vec<AvatarRefDto>,
}

/// A recently opened repository (TS `recentRepoDto`): the app-state record.
pub type RecentRepoDto = RecentRepo;
/// A favourite repository (TS `favouriteRepoDto`): the app-state record.
pub type FavouriteRepoDto = FavouriteRepo;

/// The graph filters of a repository's UI state (TS `perRepoUiStateDto.filters`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphFiltersDto {
    /// Hidden refs.
    pub hidden: Vec<String>,
    /// Soloed refs.
    pub soloed: Vec<String>,
    /// Hide remote branches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_remotes: Option<bool>,
    /// Hide tags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_tags: Option<bool>,
    /// Hide stashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_stashes: Option<bool>,
    /// Focus HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_head: Option<bool>,
    /// Author filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<Vec<String>>,
    /// First-parent history only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_parent: Option<bool>,
}

/// A repository's UI state (TS `perRepoUiStateDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerRepoUiStateDto {
    /// Column layout.
    pub graph_columns: Vec<GraphColumn>,
    /// Hidden refs.
    pub hidden_refs: Vec<String>,
    /// Soloed refs.
    pub soloed_refs: Vec<String>,
    /// Graph filters.
    pub filters: GraphFiltersDto,
    /// Initial commits in the graph.
    pub initial_commit_limit: u32,
}

impl From<&PerRepoUiState> for PerRepoUiStateDto {
    fn from(s: &PerRepoUiState) -> Self {
        let f = &s.filters;
        let flag = |b: bool| b.then_some(true);
        Self {
            graph_columns: s.graph_columns.clone(),
            hidden_refs: s.hidden_refs.clone(),
            soloed_refs: s.soloed_refs.clone(),
            filters: GraphFiltersDto {
                hidden: f.hidden.iter().map(ToString::to_string).collect(),
                soloed: f.soloed.iter().map(ToString::to_string).collect(),
                hide_remotes: flag(f.hide_remotes),
                hide_tags: flag(f.hide_tags),
                hide_stashes: flag(f.hide_stashes),
                focus_head: flag(f.focus_head),
                authors: (!f.authors.is_empty()).then(|| f.authors.clone()),
                first_parent: flag(f.first_parent),
            },
            initial_commit_limit: s.initial_commit_limit,
        }
    }
}

/// `appstate.get` result (TS discriminated union on `key`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "key", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AppstateGetResult {
    /// Recently opened repositories, most recent first.
    Recents {
        /// The list.
        value: Vec<RecentRepoDto>,
    },
    /// Favourite repositories.
    Favourites {
        /// The list.
        value: Vec<FavouriteRepoDto>,
    },
    /// Open tabs, in display order.
    Tabs {
        /// The list.
        value: Vec<OpenTab>,
        /// The active tab, an index into `value` (Rust addition).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active: Option<u64>,
    },
    /// The UI state of one repository.
    RepoUi {
        /// The repository key.
        repo_key: String,
        /// Its state (defaults when nothing is saved).
        value: PerRepoUiStateDto,
    },
    /// The window's bounds and layout (Rust addition, F-020).
    Window {
        /// Where the window was; `None` until saved once.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        geometry: Option<WindowGeometry>,
        /// The layout (defaults when nothing is saved).
        layout: WindowLayout,
    },
    /// The release notes the user has seen (Rust addition, F-148).
    WhatsNew {
        /// What was seen; `None` until something was recorded once.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<WhatsNewSeen>,
    },
}

// --- events -----------------------------------------------------------------------------------

/// `repo.changed` payload: areas of a repository changed (coalesced per repository by the
/// server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoChangedPayload {
    /// The repository.
    pub repo_id: String,
    /// Changed areas, in `changeAreas` order.
    pub areas: Vec<ChangeArea>,
    /// Generations after the change.
    pub generations: Generations,
    /// What noticed the change.
    pub cause: RefreshCause,
}

/// `repo.degraded` payload: a repository's session does less than usual (the watcher does not
/// cover it, or status skips untracked files).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoDegradedPayload {
    /// The repository.
    pub repo_id: String,
    /// Why (`worktreeWatchUnavailable`, `watchUnavailable`, `untrackedFilesOverThreshold`).
    pub reason: String,
}

/// Where a commit of an anchor map is in the new graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphAnchorDto {
    /// The commit.
    pub oid: String,
    /// Its view row in the new handle.
    pub row: u64,
}

/// `graph.replaced` payload: a graph handle opened through the API was replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphReplacedPayload {
    /// The repository.
    #[serde(rename = "repoId")]
    pub repo_id: String,
    /// The replaced handle.
    pub old: String,
    /// The new handle.
    pub new: GraphHandleDto,
    /// View rows of the commits the UI is likely anchored to.
    pub anchors: Vec<GraphAnchorDto>,
}

/// `graph.progress` payload (throttled per handle by the server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphProgressPayload {
    /// The repository.
    pub repo_id: String,
    /// The handle.
    pub handle: String,
    /// View rows loaded.
    pub loaded: u64,
    /// The walk is complete.
    pub complete: bool,
}

/// `registry.changed` payload: a repository was opened or closed (by anyone).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RegistryChangedPayload {
    /// Opened.
    Opened {
        /// The new session.
        summary: RepoSummaryDto,
    },
    /// Closed.
    Closed {
        /// The closed session.
        repo_id: String,
    },
}

/// `appstate.changed` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppstateChangedPayload {
    /// The keys whose state changed.
    pub keys: Vec<AppStateKey>,
}

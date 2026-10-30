//! One marker type per method of the read and app-state groups (TS `ApiMethods`): the call is
//! typed by its marker, `client.call::<ReposOpen>(params, &opts)` (rust-coding-standards.md
//! §14.2). [`READ_METHOD_NAMES`](crate::READ_METHOD_NAMES) and
//! [`APPSTATE_METHOD_NAMES`](crate::APPSTATE_METHOD_NAMES) list them in TS order.

use crate::NoParams;
use crate::schemas::{
    AppDoctorResult, AppVersionResult, AppstateGetParams, AppstateGetResult, AppstateSetParams,
    AvatarsResolveParams, AvatarsResolveResult, BlobDto, BlobInfoDto, BlobInfoParams,
    BlobReadParams, CommitDetailsDto, CommitDetailsParams, CommitsSearchParams,
    CommitsSearchResult, ConfigListParams, ConfigListResult, DiffCombinedSummaryParams, DiffDto,
    DiffFileParams, DiffSummaryParams, FileDiffDto, GraphCloseParams, GraphHandleDto,
    GraphLoadMoreParams, GraphLoadMoreResult, GraphOpenParams, GraphRowsDto, GraphRowsParams,
    GraphSetFiltersParams, HistoryFileParams, HistoryFileResult, RefsEnrichParams, RefsListParams,
    RefsViewDto, ReposCheckParams, ReposCheckResult, ReposCloseParams, ReposListResult,
    ReposOpenParams, ReposOpenResult, StatusDto, StatusGetParams,
};

crate::api_method! {
    /// `app.version`: the core's name, version and protocol.
    pub AppVersion = "app.version" (NoParams) -> AppVersionResult;
    /// `app.doctor`: sessions and host checks.
    pub AppDoctor = "app.doctor" (NoParams) -> AppDoctorResult;
    /// `repos.open`: opens (or finds) the repository containing a path and watches its events.
    pub ReposOpen = "repos.open" (ReposOpenParams) -> ReposOpenResult;
    /// `repos.close`: closes a session.
    pub ReposClose = "repos.close" (ReposCloseParams) -> ();
    /// `repos.list`: the open sessions.
    pub ReposList = "repos.list" (NoParams) -> ReposListResult;
    /// `repos.check`: looks for changes the watcher missed (window focus, a slow poll) and
    /// answers why the session is degraded.
    pub ReposCheck = "repos.check" (ReposCheckParams) -> ReposCheckResult;
    /// `graph.open`: opens a commit graph.
    pub GraphOpen = "graph.open" (GraphOpenParams) -> GraphHandleDto;
    /// `graph.rows`: a window of rows, columnar.
    pub GraphRows = "graph.rows" (GraphRowsParams) -> GraphRowsDto;
    /// `graph.loadMore`: loads more commits into a handle.
    pub GraphLoadMore = "graph.loadMore" (GraphLoadMoreParams) -> GraphLoadMoreResult;
    /// `graph.setFilters`: a new handle with other filters.
    pub GraphSetFilters = "graph.setFilters" (GraphSetFiltersParams) -> GraphHandleDto;
    /// `graph.close`: closes a handle.
    pub GraphClose = "graph.close" (GraphCloseParams) -> ();
    /// `refs.list`: the refs grouped for the left panel.
    pub RefsList = "refs.list" (RefsListParams) -> RefsViewDto;
    /// `refs.enrich`: loads annotations and ahead/behind counts of visible refs.
    pub RefsEnrich = "refs.enrich" (RefsEnrichParams) -> ();
    /// `status.get`: the working tree status.
    pub StatusGet = "status.get" (StatusGetParams) -> StatusDto;
    /// `diff.summary`: the files of a diff.
    pub DiffSummary = "diff.summary" (DiffSummaryParams) -> DiffDto;
    /// `diff.file`: one file's diff with hunks.
    pub DiffFile = "diff.file" (DiffFileParams) -> FileDiffDto;
    /// `diff.combinedSummary`: the files of several commits (and the WIP) together.
    pub DiffCombinedSummary = "diff.combinedSummary" (DiffCombinedSummaryParams) -> DiffDto;
    /// `commit.details`: a commit with its parents, refs, files and trailers.
    pub CommitDetails = "commit.details" (CommitDetailsParams) -> CommitDetailsDto;
    /// `commits.search`: one page of a commit search.
    pub CommitsSearch = "commits.search" (CommitsSearchParams) -> CommitsSearchResult;
    /// `history.file`: one page of a file's history.
    pub HistoryFile = "history.file" (HistoryFileParams) -> HistoryFileResult;
    /// `blob.read`: a file's content at a revision.
    pub BlobRead = "blob.read" (BlobReadParams) -> BlobDto;
    /// `blob.info`: a file's size and binary detection at a revision.
    pub BlobInfo = "blob.info" (BlobInfoParams) -> BlobInfoDto;
    /// `config.list`: git configuration entries.
    pub ConfigList = "config.list" (ConfigListParams) -> ConfigListResult;
    /// `avatars.resolve`: avatars of identities.
    pub AvatarsResolve = "avatars.resolve" (AvatarsResolveParams) -> AvatarsResolveResult;
    /// `appstate.get`: one app-state key.
    pub AppstateGet = "appstate.get" (AppstateGetParams) -> AppstateGetResult;
    /// `appstate.set`: one app-state operation.
    pub AppstateSet = "appstate.set" (AppstateSetParams) -> ();
}

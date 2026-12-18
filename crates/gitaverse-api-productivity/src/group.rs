//! The productivity method group (Registry of methods over Facade services; port of
//! `methods.ts`): `blame.*`, `search.*`, `authors.*`, `settings.*`, `keybindings.*`,
//! `themes.*`, `profiles.*`, `workspaces.*`, `inbox.*`, `wip.*`, `files.*`, `terminal.*`,
//! `notifications.*` and `folders.*` (Rust addition, F-195), and the events that bridge the
//! services' observers to connections.
//!
//! Handlers only resolve the repository session, convert wire values to service requests and
//! map the results to DTOs; every mutation of a repository (`files.write`) runs through the
//! command pipeline. A service the host did not provide answers `Unsupported` for its methods,
//! so a host without a pty (for instance) still serves everything else.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};

use futures_lite::StreamExt;
use gitaverse_api::{
    EmptyParams, Event, EventScope, EventSink, JsonValue, Method, MethodGroup, MethodGroupBuilder,
    NoParams, RequestContext,
};
use gitaverse_application::{
    AuthorIndex, BulkOptions, CommandResult, ExpectedVersion, ExternalChange, FetchRequest,
    FileVersion, FolderRepo, FolderRepoSummaries, FolderReposService, FolderScan,
    FolderScanOptions, InboxFilters, InboxOptions, InboxResult, InboxService, ListOptions,
    NewProfile, Notification, NotificationEvent, NotificationService, OpenTerminalOptions,
    ProfileEvent, ProfilePatch, ProfileService, PullRequest, ReadFileOptions, RepoSummary,
    RepositoryRegistry, RepositorySession, RunOptions, SETTING_KEYS, ScanOptions, SearchIndex,
    SearchQueryOptions, SessionCore, SettingKey, SettingsEvent, SettingsReadOptions,
    SettingsService, SettingsWriteOptions, TerminalEvent, TerminalFilter, TerminalId,
    TerminalService, WipOptions, WipReport, WipService, WorkingFile, WorkingFileService,
    WorkspaceEvent, WorkspacePatch, WorkspaceService, WorkspaceServices, WorkspaceSpec,
    WriteFileOptions, WrittenFile, path_key,
};
use gitaverse_domain::{RepoId, RepoRelativePath, Revspec};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, DetailValue, ErrorCode, Message, MessageParam, Release,
    Result,
};
use gitaverse_ports::{BlameOptions, BlamePort, FetchRemotes};
use serde_json::{Map, Value};

use crate::dto;
use crate::events::{
    FoldersScanProgress, NotificationDelivered, ProfileChanged, SettingsChanged, TerminalClosed,
    TerminalCwd, TerminalData, TerminalExited, TerminalOpened, TerminalResized,
    WorkspacesBulkProgress, WorkspacesChanged,
};
use crate::intern;
use crate::methods::{
    AuthorsList, BlameFile, FilesChangedSince, FilesRead, FilesVersion, FilesWrite, FoldersRepos,
    FoldersScan, InboxItems, KeybindingsExport, KeybindingsImport, KeybindingsResolve,
    KeybindingsSetUser, NotificationsNotify, NotificationsReset, ProfilesCreate, ProfilesGet,
    ProfilesList, ProfilesRemove, ProfilesSwitch, ProfilesUpdate, SearchQuery, SearchRebuild,
    SettingsDefinitions, SettingsGet, SettingsGetAll, SettingsReset, SettingsSet, TerminalClose,
    TerminalList, TerminalOpen, TerminalReplay, TerminalResize, TerminalWrite, ThemesActive,
    ThemesGet, ThemesList, WipRepos, WorkspacesAddRepo, WorkspacesBulk, WorkspacesCreate,
    WorkspacesGet, WorkspacesImportCodeWorkspace, WorkspacesInclude, WorkspacesList,
    WorkspacesMissing, WorkspacesRefresh, WorkspacesRelocate, WorkspacesRemove,
    WorkspacesRemoveRepo, WorkspacesReorder, WorkspacesSetAlias, WorkspacesSetFavourite,
    WorkspacesSyncFolder, WorkspacesUpdate,
};
use crate::schemas::{
    AuthorsListParams, AuthorsListResult, BlameFileParams, BlameResultDto, BulkRemotes,
    BulkResultDto, DEFAULT_BLAME_LINES, FilesChangedSinceParams, FilesChangedSinceResult,
    FilesReadParams, FilesVersionParams, FilesVersionResult, FilesWriteParams,
    FolderRepoSummariesDto, FolderScanDto, FoldersReposParams, FoldersScanParams,
    FoldersScanProgressPayload, InboxItemsParams, InboxResultDto, JsonScalar,
    KeybindingResolutionDto, KeybindingsExportResult, KeybindingsImportParams,
    KeybindingsSetUserParams, MessageParamValue, MissingRepoDto, NotificationsNotifyParams,
    NotificationsNotifyResult, ProfileChangedPayload, ProfileDto, ProfilesCreateParams,
    ProfilesGetParams, ProfilesListResult, ProfilesRemoveParams, ProfilesSwitchParams,
    ProfilesUpdateParams, ProviderFailureDto, RequestMessage, SearchQueryParams, SearchQueryResult,
    SearchRebuildParams, SearchRebuildResult, SettingDefinitionDto, SettingEntryDto,
    SettingsChangedPayload, SettingsDefinitionsResult, SettingsGetAllParams, SettingsGetAllResult,
    SettingsGetParams, SettingsSetParams, SyncResultDto, TerminalCloseParams,
    TerminalClosedPayload, TerminalCwdPayload, TerminalDataPayload, TerminalExitDto,
    TerminalExitedPayload, TerminalInput, TerminalListParams, TerminalListResult,
    TerminalOpenParams, TerminalOpenResult, TerminalOpenedPayload, TerminalReplayParams,
    TerminalReplayResult, TerminalResizeParams, TerminalResizedPayload, TerminalWriteParams,
    ThemeDto, ThemeSummaryDto, ThemesActiveParams, ThemesGetParams, ThemesListResult, WipReportDto,
    WipReposParams, WorkingFileDto, WorkspaceDto, WorkspaceRepoDto, WorkspacesAddRepoParams,
    WorkspacesBulkParams, WorkspacesChangedPayload, WorkspacesCreateParams, WorkspacesGetParams,
    WorkspacesImportCodeWorkspaceParams, WorkspacesListParams, WorkspacesListResult,
    WorkspacesMissingResult, WorkspacesRefreshParams, WorkspacesRelocateParams,
    WorkspacesRemoveParams, WorkspacesRemoveRepoParams, WorkspacesReorderParams,
    WorkspacesSetAliasParams, WorkspacesSetFavouriteParams, WorkspacesSyncFolderParams,
    WorkspacesUpdateParams, WrittenFileDto,
};
use crate::utf8::Utf8Decoder;

/// What the group needs of the blame engine (TS `BlameApiPort`, the structural copy of the
/// engine's `BlamePort`): in Rust the port itself.
pub use gitaverse_ports::BlamePort as BlameApiPort;

/// Names of the group's methods, in TS order (TS `productivityMethodNames`), then the Rust
/// additions (`folders.*`, F-195).
pub const PRODUCTIVITY_METHOD_NAMES: &[&str] = &[
    "blame.file",
    "search.query",
    "search.rebuild",
    "authors.list",
    "settings.get",
    "settings.getAll",
    "settings.set",
    "settings.reset",
    "settings.definitions",
    "keybindings.resolve",
    "keybindings.setUser",
    "keybindings.import",
    "keybindings.export",
    "themes.list",
    "themes.get",
    "themes.active",
    "profiles.list",
    "profiles.get",
    "profiles.create",
    "profiles.update",
    "profiles.switch",
    "profiles.remove",
    "workspaces.list",
    "workspaces.get",
    "workspaces.create",
    "workspaces.update",
    "workspaces.remove",
    "workspaces.reorder",
    "workspaces.addRepo",
    "workspaces.removeRepo",
    "workspaces.include",
    "workspaces.setFavourite",
    "workspaces.setAlias",
    "workspaces.importCodeWorkspace",
    "workspaces.syncFolder",
    "workspaces.refresh",
    "workspaces.relocate",
    "workspaces.missing",
    "workspaces.bulk",
    "inbox.items",
    "wip.repos",
    "files.read",
    "files.write",
    "files.version",
    "files.changedSince",
    "terminal.open",
    "terminal.write",
    "terminal.resize",
    "terminal.close",
    "terminal.list",
    "terminal.replay",
    "notifications.notify",
    "notifications.reset",
    "folders.scan",
    "folders.repos",
];

/// Names of the group's events, in TS order (TS `productivityEventNames`), then the Rust
/// additions (`folders.scanProgress`, F-195).
pub const PRODUCTIVITY_EVENT_NAMES: &[&str] = &[
    "settings.changed",
    "profile.changed",
    "workspaces.changed",
    "workspaces.bulkProgress",
    "notification.delivered",
    "terminal.opened",
    "terminal.data",
    "terminal.cwd",
    "terminal.resized",
    "terminal.exited",
    "terminal.closed",
    "folders.scanProgress",
];

// --- collaborators ----------------------------------------------------------------------------

/// Where repository ids resolve to sessions (TS `Pick<RepositoryRegistry, 'get' | 'list' |
/// 'events'>`); implemented by `RepositoryRegistry`.
pub trait ProductivitySessions: Send + Sync {
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
    /// Summaries of the open sessions.
    fn list(&self) -> Vec<RepoSummary>;
}

impl ProductivitySessions for RepositoryRegistry {
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        RepositoryRegistry::get(self, id)
    }

    fn list(&self) -> Vec<RepoSummary> {
        RepositoryRegistry::list(self)
    }
}

/// The working-file service of `files.*` (TS `Pick<WorkingFileService, 'read' | 'write' |
/// 'version' | 'changedSince'>`); implemented by `WorkingFileService`.
pub trait ProductivityFiles: Send + Sync {
    /// Reads a file for editing.
    ///
    /// # Errors
    ///
    /// See `WorkingFileService::read`.
    fn read<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<WorkingFile>>;
    /// Saves a file as one undoable command.
    ///
    /// # Errors
    ///
    /// See `WorkingFileService::write`.
    fn write<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        content: &'a str,
        options: &'a WriteFileOptions,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WrittenFile>>>;
    /// The current version of a file.
    ///
    /// # Errors
    ///
    /// See `WorkingFileService::version`.
    fn version<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<Option<FileVersion>>>;
    /// How a file differs from a version seen earlier.
    ///
    /// # Errors
    ///
    /// See `WorkingFileService::changed_since`.
    fn changed_since<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        seen: Option<&'a FileVersion>,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<ExternalChange>>;
}

impl ProductivityFiles for WorkingFileService {
    fn read<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<WorkingFile>> {
        Box::pin(WorkingFileService::read(self, session, path, o))
    }

    fn write<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        content: &'a str,
        options: &'a WriteFileOptions,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WrittenFile>>> {
        Box::pin(WorkingFileService::write(
            self, session, path, content, options, o,
        ))
    }

    fn version<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<Option<FileVersion>>> {
        Box::pin(WorkingFileService::version(self, session, path, o))
    }

    fn changed_since<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        seen: Option<&'a FileVersion>,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<ExternalChange>> {
        Box::pin(WorkingFileService::changed_since(
            self, session, path, seen, o,
        ))
    }
}

/// The inbox of `inbox.items` (TS `Pick<InboxService, 'items'>`); implemented by
/// `InboxService` (and by `WorkspaceServices`, which owns one).
pub trait ProductivityInbox: Send + Sync {
    /// The inbox of a workspace.
    ///
    /// # Errors
    ///
    /// See `InboxService::items`.
    fn items<'a>(
        &'a self,
        workspace_id: &'a str,
        filters: &'a InboxFilters,
        lo: &'a InboxOptions,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<InboxResult>>;
}

impl ProductivityInbox for InboxService {
    fn items<'a>(
        &'a self,
        workspace_id: &'a str,
        filters: &'a InboxFilters,
        lo: &'a InboxOptions,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<InboxResult>> {
        Box::pin(InboxService::items(self, workspace_id, filters, lo, o))
    }
}

impl ProductivityInbox for WorkspaceServices {
    fn items<'a>(
        &'a self,
        workspace_id: &'a str,
        filters: &'a InboxFilters,
        lo: &'a InboxOptions,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<InboxResult>> {
        Box::pin(self.inbox.items(workspace_id, filters, lo, o))
    }
}

/// The WIP view of `wip.repos` (TS `Pick<WipService, 'repos'>`); implemented by `WipService`
/// (and by `WorkspaceServices`, which owns one).
pub trait ProductivityWip: Send + Sync {
    /// The WIP report of a workspace.
    ///
    /// # Errors
    ///
    /// See `WipService::repos`.
    fn repos<'a>(
        &'a self,
        workspace_id: &'a str,
        w: &'a WipOptions,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WipReport>>;
}

impl ProductivityWip for WorkspaceServices {
    fn repos<'a>(
        &'a self,
        workspace_id: &'a str,
        w: &'a WipOptions,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WipReport>> {
        Box::pin(self.wip.repos(workspace_id, w, o))
    }
}

impl ProductivityWip for WipService {
    fn repos<'a>(
        &'a self,
        workspace_id: &'a str,
        w: &'a WipOptions,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WipReport>> {
        Box::pin(WipService::repos(self, workspace_id, w, o))
    }
}

/// Repositories in a folder, for `folders.scan` and `folders.repos` (Rust addition, F-195);
/// implemented by `FolderReposService` (and by `WorkspaceServices`, which owns one).
pub trait ProductivityFolders: Send + Sync {
    /// Scans `root` for the repositories below it, reporting progress to `on_progress`.
    ///
    /// # Errors
    ///
    /// See `FolderReposService::scan`: `InvalidArgument`, `NotFound`, `Io`, `Cancelled`.
    fn scan<'a>(
        &'a self,
        root: &'a str,
        options: &'a FolderScanOptions,
        on_progress: &'a (dyn Fn(&[FolderRepo], u32) + Send + Sync),
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FolderScan>>;

    /// Branch, uncommitted changes and last commit of each of `paths`.
    ///
    /// # Errors
    ///
    /// See `FolderReposService::summaries`: `Cancelled`.
    fn summaries<'a>(
        &'a self,
        paths: &'a [String],
        concurrency: Option<u32>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FolderRepoSummaries>>;
}

impl ProductivityFolders for FolderReposService {
    fn scan<'a>(
        &'a self,
        root: &'a str,
        options: &'a FolderScanOptions,
        on_progress: &'a (dyn Fn(&[FolderRepo], u32) + Send + Sync),
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FolderScan>> {
        Box::pin(FolderReposService::scan(
            self,
            root,
            options,
            on_progress,
            o,
        ))
    }

    fn summaries<'a>(
        &'a self,
        paths: &'a [String],
        concurrency: Option<u32>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FolderRepoSummaries>> {
        Box::pin(FolderReposService::summaries(self, paths, concurrency, o))
    }
}

impl ProductivityFolders for WorkspaceServices {
    fn scan<'a>(
        &'a self,
        root: &'a str,
        options: &'a FolderScanOptions,
        on_progress: &'a (dyn Fn(&[FolderRepo], u32) + Send + Sync),
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FolderScan>> {
        Box::pin(self.folders.scan(root, options, on_progress, o))
    }

    fn summaries<'a>(
        &'a self,
        paths: &'a [String],
        concurrency: Option<u32>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FolderRepoSummaries>> {
        Box::pin(self.folders.summaries(paths, concurrency, o))
    }
}

/// The services the group serves (TS `ProductivityServices`); every member is optional. A
/// missing member makes its methods answer `Unsupported` (and its events silent).
#[derive(Clone, Default)]
pub struct ProductivityServices {
    /// Blame (`blame.file`).
    pub blame: Option<Arc<dyn BlamePort>>,
    /// The search index (`search.*`).
    pub search: Option<Arc<SearchIndex>>,
    /// The author index (`authors.list`).
    pub authors: Option<Arc<AuthorIndex>>,
    /// Settings, keybindings and themes.
    pub settings: Option<Arc<SettingsService>>,
    /// Profiles.
    pub profiles: Option<Arc<ProfileService>>,
    /// Workspaces and bulk actions.
    pub workspaces: Option<Arc<WorkspaceService>>,
    /// The inbox.
    pub inbox: Option<Arc<dyn ProductivityInbox>>,
    /// The WIP view.
    pub wip: Option<Arc<dyn ProductivityWip>>,
    /// Working files.
    pub files: Option<Arc<dyn ProductivityFiles>>,
    /// The integrated terminal.
    pub terminal: Option<Arc<TerminalService>>,
    /// Notifications.
    pub notifications: Option<Arc<NotificationService>>,
    /// Repositories in a folder (`folders.*`, Rust addition, F-195).
    pub folders: Option<Arc<dyn ProductivityFolders>>,
}

impl std::fmt::Debug for ProductivityServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProductivityServices")
            .field("blame", &self.blame.is_some())
            .field("search", &self.search.is_some())
            .field("authors", &self.authors.is_some())
            .field("settings", &self.settings.is_some())
            .field("profiles", &self.profiles.is_some())
            .field("workspaces", &self.workspaces.is_some())
            .field("inbox", &self.inbox.is_some())
            .field("wip", &self.wip.is_some())
            .field("files", &self.files.is_some())
            .field("terminal", &self.terminal.is_some())
            .field("notifications", &self.notifications.is_some())
            .field("folders", &self.folders.is_some())
            .finish()
    }
}

/// Collaborators of [`productivity_methods`] (TS `ProductivityDeps`; bridge failures are logged
/// through `tracing`, terminal output never).
#[derive(Clone)]
pub struct ProductivityDeps {
    /// The services.
    pub services: ProductivityServices,
    /// Where repository ids resolve to sessions (the host's `RepositoryRegistry`).
    pub sessions: Arc<dyn ProductivitySessions>,
}

impl std::fmt::Debug for ProductivityDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProductivityDeps")
            .field("services", &self.services)
            .finish_non_exhaustive()
    }
}

// --- errors -----------------------------------------------------------------------------------

fn repo_not_open(repo_id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("error.api.repoNotOpen", "Repository {repoId} is not open.")
            .with_param("repoId", repo_id),
    )
}

fn unavailable(feature: &str) -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new(
            "error.api.unavailable",
            "{feature} is not available in this host.",
        )
        .with_param("feature", feature),
    )
}

fn not_found(key: &'static str, fallback: &'static str, id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new(key, fallback).with_param("id", id),
    )
}

fn unknown_setting(key: &str) -> AppError {
    let prefix: String = {
        // The first 100 UTF-16 code units, as TS `key.slice(0, 100)` (at a character boundary).
        let mut units = 0;
        key.chars()
            .take_while(|c| {
                units += c.len_utf16();
                units <= 100
            })
            .collect()
    };
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new("error.api.unknownSetting", "Unknown setting {key}.")
            .with_param("key", prefix),
    )
}

fn terminal_gone(id: &str, fallback: &'static str) -> AppError {
    not_found("error.api.terminalGone", fallback, id)
}

fn need<T: ?Sized>(service: Option<&Arc<T>>, feature: &str) -> Result<Arc<T>> {
    service.cloned().ok_or_else(|| unavailable(feature))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn usize_of(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn u64_of(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// The core of a session (what the query services read).
fn core(session: &RepositorySession) -> &SessionCore {
    session
}

/// Free-form JSON of the wire as plain `serde_json` (for the services).
fn plain(map: &BTreeMap<String, JsonValue>) -> Map<String, Value> {
    map.iter().map(|(k, v)| (k.clone(), v.to_serde())).collect()
}

// --- the group's state --------------------------------------------------------------------------

/// The streaming decoders of `terminal.write` byte input, by terminal id.
type Decoders = Arc<Mutex<HashMap<String, Utf8Decoder>>>;

struct Group {
    services: ProductivityServices,
    sessions: Arc<dyn ProductivitySessions>,
    decoders: Decoders,
}

impl Group {
    fn session_of(&self, repo_id: &str) -> Result<Arc<RepositorySession>> {
        let id = RepoId::parse(repo_id)?;
        self.sessions.get(&id).ok_or_else(|| repo_not_open(repo_id))
    }

    /// An optional repository reference: absent stays absent, unknown is an error.
    fn optional_session(&self, repo_id: Option<&str>) -> Result<Option<Arc<RepositorySession>>> {
        repo_id.map(|r| self.session_of(r)).transpose()
    }
}

/// The path settings overrides are keyed by: the worktree, or the git dir of a bare repository.
fn repo_path_of(session: &RepositorySession) -> String {
    session
        .info
        .worktree
        .as_ref()
        .unwrap_or(&session.info.git_dir)
        .to_string()
}

fn read_options(session: Option<&Arc<RepositorySession>>) -> SettingsReadOptions {
    SettingsReadOptions {
        repo: session.map(|s| repo_path_of(s)),
    }
}

fn write_options(
    session: Option<&Arc<RepositorySession>>,
    ctx: &RequestContext,
) -> SettingsWriteOptions {
    SettingsWriteOptions {
        repo: session.map(|s| repo_path_of(s)),
        call: ctx.options().clone(),
    }
}

/// Registers the handler `f` of `M` with the group state.
fn on<M, F, Fut>(b: MethodGroupBuilder, g: &Arc<Group>, f: F) -> MethodGroupBuilder
where
    M: Method,
    F: Fn(Arc<Group>, RequestContext, M::Params) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<M::Result>> + Send + 'static,
{
    let g = Arc::clone(g);
    b.method::<M, _, _>(move |ctx, p| f(Arc::clone(&g), ctx, p))
}

/// Builds the method group over the productivity services (TS `productivityMethods`).
pub fn productivity_methods(deps: ProductivityDeps) -> MethodGroup {
    let g = Arc::new(Group {
        services: deps.services,
        sessions: deps.sessions,
        decoders: Arc::default(),
    });
    let b = MethodGroup::builder("productivity");
    let b = on::<BlameFile, _, _>(b, &g, blame_file);
    let b = on::<SearchQuery, _, _>(b, &g, search_query);
    let b = on::<SearchRebuild, _, _>(b, &g, search_rebuild);
    let b = on::<AuthorsList, _, _>(b, &g, authors_list);
    let b = on::<SettingsGet, _, _>(b, &g, settings_get);
    let b = on::<SettingsGetAll, _, _>(b, &g, settings_get_all);
    let b = on::<SettingsSet, _, _>(b, &g, settings_set);
    let b = on::<SettingsReset, _, _>(b, &g, settings_reset);
    let b = on::<SettingsDefinitions, _, _>(b, &g, settings_definitions);
    let b = on::<KeybindingsResolve, _, _>(b, &g, keybindings_resolve);
    let b = on::<KeybindingsSetUser, _, _>(b, &g, keybindings_set_user);
    let b = on::<KeybindingsImport, _, _>(b, &g, keybindings_import);
    let b = on::<KeybindingsExport, _, _>(b, &g, keybindings_export);
    let b = on::<ThemesList, _, _>(b, &g, themes_list);
    let b = on::<ThemesGet, _, _>(b, &g, themes_get);
    let b = on::<ThemesActive, _, _>(b, &g, themes_active);
    let b = on::<ProfilesList, _, _>(b, &g, profiles_list);
    let b = on::<ProfilesGet, _, _>(b, &g, profiles_get);
    let b = on::<ProfilesCreate, _, _>(b, &g, profiles_create);
    let b = on::<ProfilesUpdate, _, _>(b, &g, profiles_update);
    let b = on::<ProfilesSwitch, _, _>(b, &g, profiles_switch);
    let b = on::<ProfilesRemove, _, _>(b, &g, profiles_remove);
    let b = on::<WorkspacesList, _, _>(b, &g, workspaces_list);
    let b = on::<WorkspacesGet, _, _>(b, &g, workspaces_get);
    let b = on::<WorkspacesCreate, _, _>(b, &g, workspaces_create);
    let b = on::<WorkspacesUpdate, _, _>(b, &g, workspaces_update);
    let b = on::<WorkspacesRemove, _, _>(b, &g, workspaces_remove);
    let b = on::<WorkspacesReorder, _, _>(b, &g, workspaces_reorder);
    let b = on::<WorkspacesAddRepo, _, _>(b, &g, workspaces_add_repo);
    let b = on::<WorkspacesRemoveRepo, _, _>(b, &g, workspaces_remove_repo);
    let b = on::<WorkspacesInclude, _, _>(b, &g, workspaces_include);
    let b = on::<WorkspacesSetFavourite, _, _>(b, &g, workspaces_set_favourite);
    let b = on::<WorkspacesSetAlias, _, _>(b, &g, workspaces_set_alias);
    let b = on::<WorkspacesImportCodeWorkspace, _, _>(b, &g, workspaces_import_code_workspace);
    let b = on::<WorkspacesSyncFolder, _, _>(b, &g, workspaces_sync_folder);
    let b = on::<WorkspacesRefresh, _, _>(b, &g, workspaces_refresh);
    let b = on::<WorkspacesRelocate, _, _>(b, &g, workspaces_relocate);
    let b = on::<WorkspacesMissing, _, _>(b, &g, workspaces_missing);
    let b = on::<WorkspacesBulk, _, _>(b, &g, workspaces_bulk);
    let b = on::<InboxItems, _, _>(b, &g, inbox_items);
    let b = on::<WipRepos, _, _>(b, &g, wip_repos);
    let b = on::<FilesRead, _, _>(b, &g, files_read);
    let b = on::<FilesWrite, _, _>(b, &g, files_write);
    let b = on::<FilesVersion, _, _>(b, &g, files_version);
    let b = on::<FilesChangedSince, _, _>(b, &g, files_changed_since);
    let b = on::<TerminalOpen, _, _>(b, &g, terminal_open);
    let b = on::<TerminalWrite, _, _>(b, &g, terminal_write);
    let b = on::<TerminalResize, _, _>(b, &g, terminal_resize);
    let b = on::<TerminalClose, _, _>(b, &g, terminal_close);
    let b = on::<TerminalList, _, _>(b, &g, terminal_list);
    let b = on::<TerminalReplay, _, _>(b, &g, terminal_replay);
    let b = on::<NotificationsNotify, _, _>(b, &g, notifications_notify);
    let b = on::<NotificationsReset, _, _>(b, &g, notifications_reset);
    let b = on::<FoldersScan, _, _>(b, &g, folders_scan);
    let b = on::<FoldersRepos, _, _>(b, &g, folders_repos);
    let b = b
        .event::<SettingsChanged>()
        .event::<ProfileChanged>()
        .event::<WorkspacesChanged>()
        .event::<WorkspacesBulkProgress>()
        .event::<NotificationDelivered>()
        .event::<TerminalOpened>()
        .event::<TerminalData>()
        .event::<TerminalCwd>()
        .event::<TerminalResized>()
        .event::<TerminalExited>()
        .event::<TerminalClosed>()
        .event::<FoldersScanProgress>();
    let started = Arc::clone(&g);
    b.on_start(move |sink| bridge(&started, &sink)).build()
}

// --- blame (F-034) ------------------------------------------------------------------------------

async fn blame_file(
    g: Arc<Group>,
    ctx: RequestContext,
    p: BlameFileParams,
) -> Result<BlameResultDto> {
    let blame = need(g.services.blame.as_ref(), "Blame")?;
    let session = g.session_of(&p.repo_id)?;
    let rev = Revspec::parse(&p.rev)?;
    let path = RepoRelativePath::parse(&p.path)?;
    let max = u64::from(p.max_lines.unwrap_or(DEFAULT_BLAME_LINES));
    let with_lines = p.lines != Some(false);
    let opts = BlameOptions {
        ignore_whitespace: p.ignore_whitespace == Some(true),
        moves: p.moves == Some(true),
        copies: p.copies == Some(true),
    };
    let mut stream = blame.blame(&session.info, &rev, &path, &opts, ctx.options());
    let mut hunks = Vec::new();
    let mut line_count: u64 = 0;
    let mut truncated = false;
    while let Some(h) = stream.next().await {
        if line_count + u64::from(h.line_count) > max {
            truncated = true;
            stream.cancel();
            break;
        }
        line_count += u64::from(h.line_count);
        hunks.push(dto::blame_hunk(&h, with_lines));
    }
    if !truncated {
        stream.completion().await?;
    }
    Ok(BlameResultDto {
        path: p.path,
        rev: p.rev,
        hunks,
        line_count,
        truncated,
    })
}

// --- search (F-134, F-013) ----------------------------------------------------------------------

async fn search_query(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: SearchQueryParams,
) -> Result<SearchQueryResult> {
    let search = need(g.services.search.as_ref(), "Search")?;
    let repo = p.repo_id.as_deref().map(RepoId::parse).transpose()?;
    let hits = search.query(
        &p.text,
        &SearchQueryOptions {
            kinds: p.kinds,
            limit: p.limit.map(usize_of),
            repo,
            ..SearchQueryOptions::default()
        },
    );
    Ok(SearchQueryResult {
        hits: hits.iter().map(dto::search_hit).collect(),
    })
}

async fn search_rebuild(
    g: Arc<Group>,
    ctx: RequestContext,
    p: SearchRebuildParams,
) -> Result<SearchRebuildResult> {
    let search = need(g.services.search.as_ref(), "Search")?;
    let session = g.optional_session(p.repo_id.as_deref())?;
    let r = search
        .rebuild(session.as_deref().map(core), ctx.options())
        .await?;
    Ok(SearchRebuildResult {
        entries: u64_of(r.entries),
        failures: r
            .failures
            .iter()
            .map(|f| ProviderFailureDto {
                provider: f.provider.clone(),
                error: dto::item_error(&f.error),
            })
            .collect(),
    })
}

async fn authors_list(
    g: Arc<Group>,
    ctx: RequestContext,
    p: AuthorsListParams,
) -> Result<AuthorsListResult> {
    let authors = need(g.services.authors.as_ref(), "The author index")?;
    let session = g.session_of(&p.repo_id)?;
    let cached = authors.groups(&session.id);
    let groups = if p.refresh == Some(true) || (p.refresh.is_none() && cached.is_empty()) {
        authors.refresh(core(&session), ctx.options()).await?
    } else {
        cached
    };
    Ok(AuthorsListResult {
        groups: groups.iter().map(dto::author_group).collect(),
        truncated: authors.truncated(&session.id),
    })
}

// --- settings -------------------------------------------------------------------------------------

async fn settings_get(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: SettingsGetParams,
) -> Result<SettingEntryDto> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let key = SettingKey::parse(&p.key).ok_or_else(|| unknown_setting(&p.key))?;
    let session = g.optional_session(p.repo_id.as_deref())?;
    let r = settings.get_resolved_value(key, &read_options(session.as_ref()));
    Ok(SettingEntryDto {
        key: p.key,
        value: JsonValue::from(r.value),
        origin: r.origin,
    })
}

async fn settings_get_all(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: SettingsGetAllParams,
) -> Result<SettingsGetAllResult> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let session = g.optional_session(p.repo_id.as_deref())?;
    let o = read_options(session.as_ref());
    Ok(SettingsGetAllResult {
        settings: SETTING_KEYS
            .iter()
            .map(|&key| {
                let r = settings.get_resolved_value(key, &o);
                SettingEntryDto {
                    key: key.as_str().to_owned(),
                    value: JsonValue::from(r.value),
                    origin: r.origin,
                }
            })
            .collect(),
    })
}

async fn settings_set(
    g: Arc<Group>,
    ctx: RequestContext,
    p: SettingsSetParams,
) -> Result<EmptyParams> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let session = g.optional_session(p.repo_id.as_deref())?;
    let value = p.value.as_ref().map_or(Value::Null, JsonValue::to_serde);
    settings
        .set_by_key(&p.key, &value, &write_options(session.as_ref(), &ctx))
        .await?;
    Ok(EmptyParams {})
}

async fn settings_reset(
    g: Arc<Group>,
    ctx: RequestContext,
    p: SettingsGetParams,
) -> Result<EmptyParams> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let key = SettingKey::parse(&p.key).ok_or_else(|| unknown_setting(&p.key))?;
    let session = g.optional_session(p.repo_id.as_deref())?;
    settings
        .reset(key, &write_options(session.as_ref(), &ctx))
        .await?;
    Ok(EmptyParams {})
}

async fn settings_definitions(
    g: Arc<Group>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<SettingsDefinitionsResult> {
    need(g.services.settings.as_ref(), "Settings")?;
    Ok(SettingsDefinitionsResult {
        definitions: SETTING_KEYS
            .iter()
            .map(|&key| {
                let d = key.definition();
                SettingDefinitionDto {
                    key: key.as_str().to_owned(),
                    default: JsonValue::from(d.default_value),
                    profile: d.profile,
                    repo: d.repo,
                }
            })
            .collect(),
    })
}

async fn keybindings_resolve(
    g: Arc<Group>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<KeybindingResolutionDto> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    Ok(dto::keybindings(&settings.keybindings().resolve()))
}

async fn keybindings_set_user(
    g: Arc<Group>,
    ctx: RequestContext,
    p: KeybindingsSetUserParams,
) -> Result<KeybindingResolutionDto> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let entries: Vec<Value> = p.entries.iter().map(JsonValue::to_serde).collect();
    settings
        .keybindings()
        .set_user(&entries, ctx.options())
        .await?;
    Ok(dto::keybindings(&settings.keybindings().resolve()))
}

async fn keybindings_import(
    g: Arc<Group>,
    ctx: RequestContext,
    p: KeybindingsImportParams,
) -> Result<KeybindingResolutionDto> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let r = settings
        .keybindings()
        .import_jsonc(&p.text, ctx.options())
        .await?;
    Ok(dto::keybindings(&r))
}

async fn keybindings_export(
    g: Arc<Group>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<KeybindingsExportResult> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    Ok(KeybindingsExportResult {
        text: settings.keybindings().export_jsonc(),
    })
}

async fn themes_list(
    g: Arc<Group>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<ThemesListResult> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    Ok(ThemesListResult {
        themes: settings
            .themes()
            .list()
            .into_iter()
            .map(|t| ThemeSummaryDto {
                id: t.id,
                name: t.name,
                builtin: t.builtin,
            })
            .collect(),
    })
}

async fn themes_get(g: Arc<Group>, _ctx: RequestContext, p: ThemesGetParams) -> Result<ThemeDto> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    if !settings.themes().list().iter().any(|t| t.id == p.id) {
        return Err(not_found(
            "error.api.themeNotFound",
            "There is no theme {id}.",
            &p.id,
        ));
    }
    Ok(dto::theme(&settings.themes().resolve(&p.id)))
}

async fn themes_active(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: ThemesActiveParams,
) -> Result<ThemeDto> {
    let settings = need(g.services.settings.as_ref(), "Settings")?;
    let session = g.optional_session(p.repo_id.as_deref())?;
    Ok(dto::theme(
        &settings
            .themes()
            .active(p.system, &read_options(session.as_ref())),
    ))
}

// --- profiles (F-141) -----------------------------------------------------------------------------

async fn profiles_list(
    g: Arc<Group>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<ProfilesListResult> {
    let profiles = need(g.services.profiles.as_ref(), "Profiles")?;
    Ok(ProfilesListResult {
        active_id: profiles.active().map(|p| p.id),
        profiles: profiles.list().iter().map(dto::profile).collect(),
    })
}

async fn profiles_get(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: ProfilesGetParams,
) -> Result<ProfileDto> {
    let profiles = need(g.services.profiles.as_ref(), "Profiles")?;
    profiles
        .get(&p.id)
        .map(|x| dto::profile(&x))
        .ok_or_else(|| {
            not_found(
                "error.api.profileNotFound",
                "There is no profile {id}.",
                &p.id,
            )
        })
}

async fn profiles_create(
    g: Arc<Group>,
    ctx: RequestContext,
    p: ProfilesCreateParams,
) -> Result<ProfileDto> {
    let profiles = need(g.services.profiles.as_ref(), "Profiles")?;
    let input = NewProfile {
        name: p.name,
        identity: p.identity,
        avatar: p.avatar,
        integrations: p.integrations,
        preferences: p.preferences.as_ref().map(plain),
        gitconfig_sync: p.gitconfig_sync,
    };
    let created = profiles.create(&input, ctx.options()).await?;
    Ok(dto::profile(&created))
}

async fn profiles_update(
    g: Arc<Group>,
    ctx: RequestContext,
    p: ProfilesUpdateParams,
) -> Result<ProfileDto> {
    let profiles = need(g.services.profiles.as_ref(), "Profiles")?;
    let patch = ProfilePatch {
        name: p.patch.name,
        identity: p.patch.identity,
        avatar: p.patch.avatar,
        integrations: p.patch.integrations,
        preferences: p.patch.preferences.as_ref().map(plain),
        gitconfig_sync: p.patch.gitconfig_sync,
    };
    let updated = profiles.update(&p.id, &patch, ctx.options()).await?;
    Ok(dto::profile(&updated))
}

async fn profiles_switch(
    g: Arc<Group>,
    ctx: RequestContext,
    p: ProfilesSwitchParams,
) -> Result<ProfileDto> {
    let profiles = need(g.services.profiles.as_ref(), "Profiles")?;
    let switched = profiles.switch(&p.id, ctx.options()).await?;
    Ok(dto::profile(&switched))
}

async fn profiles_remove(
    g: Arc<Group>,
    ctx: RequestContext,
    p: ProfilesRemoveParams,
) -> Result<EmptyParams> {
    let profiles = need(g.services.profiles.as_ref(), "Profiles")?;
    profiles.remove(&p.id, ctx.options()).await?;
    Ok(EmptyParams {})
}

// --- workspaces (F-029, F-030, F-126, F-127) ------------------------------------------------------

fn workspaces(g: &Group) -> Result<Arc<WorkspaceService>> {
    need(g.services.workspaces.as_ref(), "Workspaces")
}

async fn workspaces_list(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesListParams,
) -> Result<WorkspacesListResult> {
    let ws = workspaces(&g)?;
    let l = ListOptions {
        check_missing: p.check_missing == Some(true),
    };
    let r = ws.list(&l, ctx.options()).await?;
    Ok(WorkspacesListResult {
        workspaces: r.iter().map(dto::workspace).collect(),
    })
}

async fn workspaces_get(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesGetParams,
) -> Result<WorkspaceDto> {
    let ws = workspaces(&g)?;
    let l = ListOptions {
        check_missing: p.check_missing == Some(true),
    };
    Ok(dto::workspace(&ws.get(&p.id, &l, ctx.options()).await?))
}

async fn workspaces_create(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesCreateParams,
) -> Result<WorkspaceDto> {
    let ws = workspaces(&g)?;
    let spec = WorkspaceSpec {
        name: p.name,
        color: p.color,
    };
    Ok(dto::workspace(&ws.create(&spec, ctx.options()).await?))
}

async fn workspaces_update(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesUpdateParams,
) -> Result<WorkspaceDto> {
    let ws = workspaces(&g)?;
    let patch = WorkspacePatch {
        name: p.patch.name,
        color: p.patch.color,
        hidden: p.patch.hidden,
        favourite: p.patch.favourite,
    };
    Ok(dto::workspace(
        &ws.update(&p.id, &patch, ctx.options()).await?,
    ))
}

async fn workspaces_remove(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesRemoveParams,
) -> Result<EmptyParams> {
    let ws = workspaces(&g)?;
    ws.remove(&p.id, ctx.options()).await?;
    Ok(EmptyParams {})
}

async fn workspaces_reorder(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesReorderParams,
) -> Result<EmptyParams> {
    let ws = workspaces(&g)?;
    ws.reorder(&p.ids, ctx.options()).await?;
    Ok(EmptyParams {})
}

async fn workspaces_add_repo(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesAddRepoParams,
) -> Result<WorkspaceRepoDto> {
    let ws = workspaces(&g)?;
    Ok(dto::workspace_repo(
        &ws.add_repo(&p.workspace_id, &p.path, ctx.options()).await?,
    ))
}

async fn workspaces_remove_repo(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesRemoveRepoParams,
) -> Result<EmptyParams> {
    let ws = workspaces(&g)?;
    ws.remove_repo(&p.workspace_id, &p.repo_id, ctx.options())
        .await?;
    Ok(EmptyParams {})
}

async fn workspaces_include(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesAddRepoParams,
) -> Result<SyncResultDto> {
    let ws = workspaces(&g)?;
    Ok(dto::sync_result(
        &ws.include(&p.workspace_id, &p.path, ctx.options()).await?,
    ))
}

async fn workspaces_set_favourite(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesSetFavouriteParams,
) -> Result<WorkspaceRepoDto> {
    let ws = workspaces(&g)?;
    Ok(dto::workspace_repo(
        &ws.set_favourite(&p.repo_id, p.favourite, ctx.options())
            .await?,
    ))
}

async fn workspaces_set_alias(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesSetAliasParams,
) -> Result<WorkspaceRepoDto> {
    let ws = workspaces(&g)?;
    Ok(dto::workspace_repo(
        &ws.set_alias(&p.repo_id, p.alias.as_deref(), ctx.options())
            .await?,
    ))
}

async fn workspaces_import_code_workspace(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesImportCodeWorkspaceParams,
) -> Result<SyncResultDto> {
    let ws = workspaces(&g)?;
    Ok(dto::sync_result(
        &ws.import_code_workspace(&p.path, ctx.options()).await?,
    ))
}

async fn workspaces_sync_folder(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesSyncFolderParams,
) -> Result<SyncResultDto> {
    let ws = workspaces(&g)?;
    let scan = ScanOptions {
        max_depth: p.max_depth.map(i64::from),
        max_repos: p.max_repos.map(i64::from),
        include_hidden: p.include_hidden == Some(true),
        max_directories: p.max_directories.map(i64::from),
    };
    Ok(dto::sync_result(
        &ws.sync_folder(&p.path, &scan, ctx.options()).await?,
    ))
}

async fn workspaces_refresh(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesRefreshParams,
) -> Result<SyncResultDto> {
    let ws = workspaces(&g)?;
    Ok(dto::sync_result(&ws.refresh(&p.id, ctx.options()).await?))
}

async fn workspaces_relocate(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesRelocateParams,
) -> Result<WorkspaceRepoDto> {
    let ws = workspaces(&g)?;
    Ok(dto::workspace_repo(
        &ws.relocate(&p.repo_id, &p.new_path, ctx.options()).await?,
    ))
}

async fn workspaces_missing(
    g: Arc<Group>,
    ctx: RequestContext,
    _p: NoParams,
) -> Result<WorkspacesMissingResult> {
    let ws = workspaces(&g)?;
    let r = ws.missing_repos(ctx.options()).await?;
    Ok(WorkspacesMissingResult {
        missing: r
            .iter()
            .map(|x| MissingRepoDto {
                repo: dto::workspace_repo(&x.repo),
                workspaces: x.workspaces.clone(),
            })
            .collect(),
    })
}

async fn workspaces_bulk(
    g: Arc<Group>,
    ctx: RequestContext,
    p: WorkspacesBulkParams,
) -> Result<BulkResultDto> {
    let ws = workspaces(&g)?;
    let options = BulkOptions {
        repo_ids: p.repo_ids,
        concurrency: p.concurrency,
        fetch: p.fetch.map(|f| FetchRequest {
            remotes: f.remotes.map(|r| match r {
                BulkRemotes::All => FetchRemotes::All,
                BulkRemotes::Names(names) => FetchRemotes::Names(names),
            }),
            prune: f.prune,
            prune_tags: f.prune_tags,
            tags: f.tags,
            ..FetchRequest::default()
        }),
        pull: p.pull.map(|x| PullRequest {
            mode: x.mode,
            autostash: x.autostash,
        }),
        record: p.record == Some(true),
        keep_open: p.keep_open == Some(true),
        on_progress: None,
    };
    let r = ws
        .bulk(p.action, &p.workspace_id, &options, ctx.options())
        .await?;
    Ok(dto::bulk_result(&r))
}

async fn inbox_items(
    g: Arc<Group>,
    ctx: RequestContext,
    p: InboxItemsParams,
) -> Result<InboxResultDto> {
    let lp = need(g.services.inbox.as_ref(), "The inbox")?;
    let filters = InboxFilters {
        kinds: p.kinds,
        scope: p.scope,
        repo_ids: p.repo_ids,
        text: p.text,
        state: p.state,
        drafts: p.drafts,
        limit: p.limit.map(usize_of),
    };
    let lo = InboxOptions {
        concurrency: p.concurrency,
        max_pages: p.max_pages,
        per_page: p.per_page,
    };
    let r = lp
        .items(&p.workspace_id, &filters, &lo, ctx.options())
        .await?;
    Ok(dto::inbox(&r))
}

async fn wip_repos(g: Arc<Group>, ctx: RequestContext, p: WipReposParams) -> Result<WipReportDto> {
    let wip = need(g.services.wip.as_ref(), "The WIP view")?;
    let w = WipOptions {
        include_clean: p.include_clean == Some(true),
        concurrency: p.concurrency,
        repo_ids: p.repo_ids,
    };
    let r = wip.repos(&p.workspace_id, &w, ctx.options()).await?;
    Ok(dto::wip_report(&r))
}

// --- repositories in a folder (F-195, Rust addition) ----------------------------------------------

fn folders_of(g: &Group) -> Result<Arc<dyn ProductivityFolders>> {
    need(g.services.folders.as_ref(), "Repositories in a folder")
}

async fn folders_scan(
    g: Arc<Group>,
    ctx: RequestContext,
    p: FoldersScanParams,
) -> Result<FolderScanDto> {
    let folders = folders_of(&g)?;
    let defaults = FolderScanOptions::default();
    let options = FolderScanOptions {
        max_depth: p.max_depth.unwrap_or(defaults.max_depth),
        max_repos: p.max_repos.unwrap_or(defaults.max_repos),
        max_directories: p.max_directories.unwrap_or(defaults.max_directories),
        include_hidden: p.include_hidden == Some(true),
        home: None,
    };
    let emitter = ctx.clone();
    let (scan_id, root) = (p.scan_id.clone(), p.path.clone());
    let progress = move |found: &[FolderRepo], directories: u32| {
        if let Some(scan_id) = &scan_id {
            emitter.emit::<FoldersScanProgress>(
                FoldersScanProgressPayload {
                    scan_id: scan_id.clone(),
                    root: root.clone(),
                    directories,
                    found: found.iter().map(dto::folder_repo).collect(),
                },
                EventScope::all(),
            );
        }
    };
    let scan = folders
        .scan(&p.path, &options, &progress, ctx.options())
        .await?;
    Ok(dto::folder_scan(&scan))
}

async fn folders_repos(
    g: Arc<Group>,
    ctx: RequestContext,
    p: FoldersReposParams,
) -> Result<FolderRepoSummariesDto> {
    let folders = folders_of(&g)?;
    let r = folders
        .summaries(&p.paths, p.concurrency, ctx.options())
        .await?;
    Ok(dto::folder_summaries(&r))
}

// --- working files (F-144) ------------------------------------------------------------------------

fn files_of(g: &Group) -> Result<Arc<dyn ProductivityFiles>> {
    need(g.services.files.as_ref(), "Working files")
}

fn file_version(v: crate::schemas::FileVersionDto) -> FileVersion {
    FileVersion {
        mtime_ms: v.mtime_ms,
        size: v.size,
    }
}

async fn files_read(
    g: Arc<Group>,
    ctx: RequestContext,
    p: FilesReadParams,
) -> Result<WorkingFileDto> {
    let files = files_of(&g)?;
    let session = g.session_of(&p.repo_id)?;
    let o = ReadFileOptions {
        encoding: p.encoding.map(|e| e.as_str().to_owned()),
        max_bytes: p.max_bytes,
        call: ctx.options().clone(),
    };
    Ok(dto::working_file(&files.read(&session, &p.path, &o).await?))
}

async fn files_write(
    g: Arc<Group>,
    ctx: RequestContext,
    p: FilesWriteParams,
) -> Result<WrittenFileDto> {
    let files = files_of(&g)?;
    let session = g.session_of(&p.repo_id)?;
    let options = WriteFileOptions {
        encoding: p.encoding,
        eol: p.eol,
        bom: p.bom,
        stage: p.stage,
        expected: match p.expected {
            None => ExpectedVersion::Any,
            Some(None) => ExpectedVersion::Absent,
            Some(Some(v)) => ExpectedVersion::Version(file_version(v)),
        },
    };
    // The request's correlation id is the operation id, so `commands.cancel` reaches it.
    let run = RunOptions {
        op_id: Some(ctx.correlation_id().to_owned()),
        call: ctx.options().clone(),
    };
    let r = files
        .write(&session, &p.path, &p.content, &options, &run)
        .await?;
    Ok(dto::written(&r))
}

async fn files_version(
    g: Arc<Group>,
    ctx: RequestContext,
    p: FilesVersionParams,
) -> Result<FilesVersionResult> {
    let files = files_of(&g)?;
    let session = g.session_of(&p.repo_id)?;
    let o = ReadFileOptions::from(ctx.options().clone());
    let v = files.version(&session, &p.path, &o).await?;
    Ok(FilesVersionResult {
        version: v.map(|v| crate::schemas::FileVersionDto {
            mtime_ms: v.mtime_ms,
            size: v.size,
        }),
    })
}

async fn files_changed_since(
    g: Arc<Group>,
    ctx: RequestContext,
    p: FilesChangedSinceParams,
) -> Result<FilesChangedSinceResult> {
    let files = files_of(&g)?;
    let session = g.session_of(&p.repo_id)?;
    let o = ReadFileOptions::from(ctx.options().clone());
    let seen = p.seen.map(file_version);
    let change = files
        .changed_since(&session, &p.path, seen.as_ref(), &o)
        .await?;
    Ok(FilesChangedSinceResult { change })
}

// --- terminal (F-145) -----------------------------------------------------------------------------

fn terminal_of(g: &Group) -> Result<Arc<TerminalService>> {
    need(g.services.terminal.as_ref(), "The terminal")
}

fn cells(n: u32) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

async fn terminal_open(
    g: Arc<Group>,
    ctx: RequestContext,
    p: TerminalOpenParams,
) -> Result<TerminalOpenResult> {
    let term = terminal_of(&g)?;
    let session = g.session_of(&p.repo_id)?;
    let options = OpenTerminalOptions {
        worktree: p.worktree,
        cols: p.cols.map(cells),
        rows: p.rows.map(cells),
        env: p.env,
    };
    let id = term.open(core(&session), &options, ctx.options()).await?;
    // The shell may have ended and the terminal closed before the answer could be built.
    let info = term
        .get(&id)
        .ok_or_else(|| terminal_gone(id.as_str(), "The terminal {id} has already closed."))?;
    Ok(TerminalOpenResult {
        id: id.as_str().to_owned(),
        info: dto::terminal_info(&info),
    })
}

async fn terminal_write(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: TerminalWriteParams,
) -> Result<EmptyParams> {
    let term = terminal_of(&g)?;
    let id = TerminalId::new(p.id.as_str());
    let text = match p.data {
        TerminalInput::Text(t) => {
            // Text after an incomplete byte sequence: flush the pending bytes first (as
            // U+FFFD), so input keeps its order and stale bytes cannot corrupt a later write.
            let pending = lock(&g.decoders)
                .get_mut(&p.id)
                .map(Utf8Decoder::flush)
                .unwrap_or_default();
            pending + &t
        }
        TerminalInput::Bytes(bytes) => {
            if term.get(&id).is_none() {
                return Err(terminal_gone(&p.id, "The terminal {id} does not exist."));
            }
            // One streaming decoder per terminal: a character may span two writes.
            lock(&g.decoders)
                .entry(p.id.clone())
                .or_default()
                .decode(&bytes)
        }
    };
    term.write(&id, &text)?;
    Ok(EmptyParams {})
}

async fn terminal_resize(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: TerminalResizeParams,
) -> Result<EmptyParams> {
    let term = terminal_of(&g)?;
    term.resize(&TerminalId::new(p.id), cells(p.cols), cells(p.rows))?;
    Ok(EmptyParams {})
}

async fn terminal_close(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: TerminalCloseParams,
) -> Result<EmptyParams> {
    let term = terminal_of(&g)?;
    term.close(&TerminalId::new(p.id)).await?;
    Ok(EmptyParams {})
}

async fn terminal_list(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: TerminalListParams,
) -> Result<TerminalListResult> {
    let term = terminal_of(&g)?;
    let repo_id = p.repo_id.as_deref().map(RepoId::parse).transpose()?;
    let filter = TerminalFilter {
        repo_id,
        worktree: p.worktree,
    };
    Ok(TerminalListResult {
        terminals: term.list(&filter).iter().map(dto::terminal_info).collect(),
    })
}

async fn terminal_replay(
    g: Arc<Group>,
    _ctx: RequestContext,
    p: TerminalReplayParams,
) -> Result<TerminalReplayResult> {
    let term = terminal_of(&g)?;
    let id = TerminalId::new(p.id.as_str());
    let attached = term.attach(&id, |_, _| {})?;
    let (replay, truncated, offset) =
        (attached.replay.clone(), attached.truncated, attached.offset);
    attached.release();
    let info = term
        .get(&id)
        .ok_or_else(|| terminal_gone(&p.id, "The terminal {id} does not exist."))?;
    Ok(TerminalReplayResult {
        info: dto::terminal_info(&info),
        data: dto::to_bytes(&replay),
        truncated,
        offset,
    })
}

// --- notifications (F-146) ------------------------------------------------------------------------

/// A JS number as a message parameter: integral values are numbers, others (which the kernel
/// `Message` cannot hold) their JS text.
fn number_param(n: f64) -> MessageParam {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "checked to be integral and within the safe integer range"
    )]
    let whole = n as i64;
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 {
        MessageParam::Number(whole)
    } else {
        MessageParam::Text(js_number(n))
    }
}

/// `String(n)` of a JS number.
fn js_number(n: f64) -> String {
    if n.is_nan() {
        "NaN".to_owned()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        n.to_string()
    }
}

/// A client message as a kernel `Message` (interned key and parameter names; see
/// [`crate::intern`]).
fn message_of(m: &RequestMessage) -> Message {
    let mut out = Message::new(intern::key(&m.key), m.fallback.clone());
    for (name, value) in m.params.iter().flatten() {
        let Some(name) = intern::intern(name) else {
            continue;
        };
        let param = match value {
            MessageParamValue::Number(n) => number_param(*n),
            MessageParamValue::Text(t) => MessageParam::Text(t.clone()),
        };
        out = out.with_param(name, param);
    }
    out
}

fn data_of(data: &BTreeMap<String, JsonScalar>) -> BTreeMap<String, DetailValue> {
    data.iter()
        .map(|(k, v)| {
            let value = match v {
                JsonScalar::Null => DetailValue::Null,
                JsonScalar::Bool(b) => DetailValue::Bool(*b),
                JsonScalar::Number(n) => match number_param(*n) {
                    MessageParam::Number(i) => DetailValue::Int(i),
                    MessageParam::Text(t) => DetailValue::Text(t),
                },
                JsonScalar::Text(t) => DetailValue::Text(t.clone()),
            };
            (k.clone(), value)
        })
        .collect()
}

async fn notifications_notify(
    g: Arc<Group>,
    _ctx: RequestContext,
    params: NotificationsNotifyParams,
) -> Result<NotificationsNotifyResult> {
    let service = need(g.services.notifications.as_ref(), "Notifications")?;
    // `notify` is synchronous: the outcome event fires on this thread before it returns. Events
    // other threads raise meanwhile are not ours.
    let outcome = Arc::new(Mutex::new(NotificationsNotifyResult {
        delivered: false,
        id: None,
        reason: None,
    }));
    let here: ThreadId = thread::current().id();
    let watcher = {
        let outcome = Arc::clone(&outcome);
        service.events().on(move |event: &NotificationEvent| {
            if thread::current().id() != here {
                return;
            }
            let answer = match event {
                NotificationEvent::Delivered(d) => NotificationsNotifyResult {
                    delivered: true,
                    id: Some(d.id),
                    reason: None,
                },
                NotificationEvent::Suppressed { reason, .. } => NotificationsNotifyResult {
                    delivered: false,
                    id: None,
                    reason: Some(*reason),
                },
            };
            *lock(&outcome) = answer;
        })
    };
    let notification = Notification {
        severity: params.severity,
        source: params.source,
        title: params.title.as_ref().map(message_of),
        message: message_of(&params.message),
        dedupe_key: params.dedupe_key,
        data: params.data.as_ref().map(data_of),
    };
    service.notify(&notification);
    drop(watcher);
    let result = lock(&outcome).clone();
    Ok(result)
}

async fn notifications_reset(
    g: Arc<Group>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<EmptyParams> {
    let n = need(g.services.notifications.as_ref(), "Notifications")?;
    n.reset();
    Ok(EmptyParams {})
}

// --- events ---------------------------------------------------------------------------------------

/// The text of a panic payload.
fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

/// Publishes `payload`; a sink that fails is logged and never reaches the service.
fn emit<E: Event>(sink: &EventSink, payload: E::Payload, scope: EventScope) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| sink.emit::<E>(payload, scope))) {
        tracing::error!(
            event = E::NAME,
            error = %panic_text(panic.as_ref()),
            "productivity event emit failed"
        );
    }
}

/// Bridges the services' observers to `sink` (TS `bridgeEvents`): settings, profile, workspace
/// and notification events to every connection, terminal events to the connections watching
/// the terminal's repository. A sink that fails never reaches the services (it is logged);
/// terminal output is never logged. The returned guard releases every subscription.
pub fn bridge_events(deps: &ProductivityDeps, sink: &EventSink) -> Release {
    let g = Group {
        services: deps.services.clone(),
        sessions: Arc::clone(&deps.sessions),
        decoders: Arc::default(),
    };
    bridge(&g, sink)
}

fn bridge(g: &Group, sink: &EventSink) -> Release {
    let s = &g.services;
    let mut releases: Vec<Release> = Vec::new();

    if let Some(settings) = &s.settings {
        let sink = sink.clone();
        let sessions = Arc::clone(&g.sessions);
        releases.push(settings.events().on(move |e: &SettingsEvent| {
            let SettingsEvent::Changed { scope, keys, repo } = e;
            // Overrides are keyed by path: the open session with that path, if any.
            let repo_id = repo.as_deref().and_then(|path| {
                let key = path_key(path);
                sessions
                    .list()
                    .into_iter()
                    .find(|r| path_key(&r.path) == key)
                    .map(|r| r.id.to_string())
            });
            emit::<SettingsChanged>(
                &sink,
                SettingsChangedPayload {
                    scope: *scope,
                    keys: keys.clone(),
                    repo_id,
                },
                EventScope::all(),
            );
        }));
    }
    if let Some(profiles) = &s.profiles {
        let sink = sink.clone();
        releases.push(profiles.events().on(move |e: &ProfileEvent| {
            let ProfileEvent::Changed { kind, id } = e;
            emit::<ProfileChanged>(
                &sink,
                ProfileChangedPayload {
                    kind: *kind,
                    id: id.clone(),
                },
                EventScope::all(),
            );
        }));
    }
    if let Some(workspaces) = &s.workspaces {
        let sink = sink.clone();
        releases.push(workspaces.events().on(move |e: &WorkspaceEvent| match e {
            WorkspaceEvent::Changed {
                reason,
                workspace_id,
                repo_id,
            } => emit::<WorkspacesChanged>(
                &sink,
                WorkspacesChangedPayload {
                    reason: *reason,
                    workspace_id: workspace_id.clone(),
                    repo_id: repo_id.clone(),
                },
                EventScope::all(),
            ),
            WorkspaceEvent::Bulk(progress) => emit::<WorkspacesBulkProgress>(
                &sink,
                dto::bulk_progress(progress),
                EventScope::all(),
            ),
        }));
    }
    if let Some(notifications) = &s.notifications {
        let sink = sink.clone();
        releases.push(notifications.events().on(move |e: &NotificationEvent| {
            if let NotificationEvent::Delivered(d) = e {
                emit::<NotificationDelivered>(&sink, dto::delivered(d), EventScope::all());
            }
        }));
    }
    if let Some(terminal) = &s.terminal {
        let sink = sink.clone();
        let decoders = Arc::clone(&g.decoders);
        let repo_of: Arc<Mutex<HashMap<String, String>>> = Arc::default();
        // A terminal opened before the bridge started is scoped through the service.
        let weak = Arc::downgrade(terminal);
        let scoped = {
            let repo_of = Arc::clone(&repo_of);
            move |id: &TerminalId| -> Option<String> {
                if let Some(known) = lock(&repo_of).get(id.as_str()) {
                    return Some(known.clone());
                }
                let info = weak.upgrade()?.get(id)?;
                let repo = info.repo_id.to_string();
                lock(&repo_of).insert(id.as_str().to_owned(), repo.clone());
                Some(repo)
            }
        };
        releases.push(terminal.events.on(move |e: &TerminalEvent| match e {
            TerminalEvent::Opened { info } => {
                let repo_id = info.repo_id.to_string();
                lock(&repo_of).insert(info.id.as_str().to_owned(), repo_id.clone());
                emit::<TerminalOpened>(
                    &sink,
                    TerminalOpenedPayload {
                        info: dto::terminal_info(info),
                    },
                    EventScope::repo(repo_id),
                );
            }
            TerminalEvent::Data { id, data, offset } => {
                if let Some(repo_id) = scoped(id) {
                    emit::<TerminalData>(
                        &sink,
                        TerminalDataPayload {
                            repo_id: repo_id.clone(),
                            id: id.as_str().to_owned(),
                            data: dto::to_bytes(data),
                            offset: *offset,
                        },
                        EventScope::repo(repo_id),
                    );
                }
            }
            TerminalEvent::Cwd { id, cwd } => {
                if let Some(repo_id) = scoped(id) {
                    emit::<TerminalCwd>(
                        &sink,
                        TerminalCwdPayload {
                            repo_id: repo_id.clone(),
                            id: id.as_str().to_owned(),
                            cwd: cwd.to_string(),
                        },
                        EventScope::repo(repo_id),
                    );
                }
            }
            TerminalEvent::Resized { id, cols, rows } => {
                if let Some(repo_id) = scoped(id) {
                    emit::<TerminalResized>(
                        &sink,
                        TerminalResizedPayload {
                            repo_id: repo_id.clone(),
                            id: id.as_str().to_owned(),
                            cols: *cols,
                            rows: *rows,
                        },
                        EventScope::repo(repo_id),
                    );
                }
            }
            TerminalEvent::Exited { id, exit } => {
                if let Some(repo_id) = scoped(id) {
                    emit::<TerminalExited>(
                        &sink,
                        TerminalExitedPayload {
                            repo_id: repo_id.clone(),
                            id: id.as_str().to_owned(),
                            exit: TerminalExitDto {
                                exit_code: exit.exit_code,
                                signal: exit.signal,
                            },
                        },
                        EventScope::repo(repo_id),
                    );
                }
            }
            TerminalEvent::Closed { id, reason } => {
                let repo_id = scoped(id);
                lock(&repo_of).remove(id.as_str());
                lock(&decoders).remove(id.as_str());
                if let Some(repo_id) = repo_id {
                    emit::<TerminalClosed>(
                        &sink,
                        TerminalClosedPayload {
                            repo_id: repo_id.clone(),
                            id: id.as_str().to_owned(),
                            reason: *reason,
                        },
                        EventScope::repo(repo_id),
                    );
                }
            }
        }));
    }
    Release::new(move || drop(releases))
}

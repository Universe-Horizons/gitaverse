//! The read method group (Facade over the query services; port of `groups/read-methods.ts`):
//! repositories, graph, refs, status, diffs, commits, history, blobs, config, avatars and
//! `app.*`; and the events `repo.changed`, `graph.replaced`, `graph.progress`,
//! `registry.changed` and `log`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_application::{
    AvatarRef, AvatarService, BlobReadRequest, BlobService, CombinedSummaryOptions,
    CommitDetailsService, CommitDetailsServiceDeps, CommitGraphMaintenance, CommitGraphService,
    CommitGraphServiceDeps, CommitSearchService, DiffService, DomainGraphLayout,
    FileDiffRequestOptions, FileHistoryService, GraphEvent, GraphLoadCount, GraphOpenOptions,
    GraphOpenOrder, OpenOptions, QueryServiceDeps, RefsService, RegistryEvent, RepoEvent,
    RepoSummary, RepositoryRegistry, RepositorySession, StatusService, avatar_color, initials_of,
};
use gitaverse_domain::{ConfigEntry, Identity, RepoId, RepositoryInfo};
use gitaverse_graph::LaneLayoutOptions;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Message, Release, Result, TimerSource,
};
use gitaverse_ports::ConfigPort;
use serde_json::{Map, Value};

use super::conversions::{
    parse_all, repo_not_open, to_commit_query, to_diff_options, to_diff_spec, to_filters, to_oid,
    to_path, to_ref_name, to_repo_id, to_revspec,
};
use super::log_events::LogSource;
use crate::dto;
use crate::error_dto::MessageDto;
use crate::events::{
    GraphProgress, GraphReplaced, Log, RegistryChanged, RepoChanged, RepoDegraded,
};
use crate::method_group::{EventScope, EventSink, MethodGroup};
use crate::methods::{
    AppDoctor, AppVersion, AvatarsResolve, BlobInfo, BlobRead, CommitDetails, CommitsSearch,
    ConfigList, DiffCombinedSummary, DiffFile, DiffSummary, GraphClose, GraphLoadMore, GraphOpen,
    GraphRows, GraphSetFilters, HistoryFile, RefsEnrich, RefsList, ReposCheck, ReposClose,
    ReposList, ReposOpen, StatusGet,
};
use crate::schemas::{
    API_PROTOCOL_VERSION, AppDoctorResult, AppVersionResult, AvatarsResolveResult,
    CommitsSearchResult, ConfigListResult, DoctorCheck, GraphAnchorDto, GraphLoadMoreResult,
    GraphProgressPayload, GraphReplacedPayload, HistoryFileResult, LoadCountParam,
    RegistryChangedPayload, RepoChangedPayload, RepoDegradedPayload, RepoSummaryDto,
    ReposCheckResult, ReposListResult, ReposOpenResult,
};

/// Names of the read group's methods, in TS order (TS `readMethodNames`).
pub const READ_METHOD_NAMES: &[&str] = &[
    "app.version",
    "app.doctor",
    "repos.open",
    "repos.close",
    "repos.list",
    "repos.check",
    "graph.open",
    "graph.rows",
    "graph.loadMore",
    "graph.setFilters",
    "graph.close",
    "refs.list",
    "refs.enrich",
    "status.get",
    "diff.summary",
    "diff.file",
    "diff.combinedSummary",
    "commit.details",
    "commits.search",
    "history.file",
    "blob.read",
    "blob.info",
    "config.list",
    "avatars.resolve",
];

/// Names of the read group's events, in TS order (TS `readEventNames`).
pub const READ_EVENT_NAMES: &[&str] = &[
    "repo.changed",
    "repo.degraded",
    "graph.replaced",
    "graph.progress",
    "registry.changed",
    "log",
];

const DEFAULT_BLOB_MAX_BYTES: u64 = 8 * 1024 * 1024;
const DEFAULT_INITIAL_LIMIT: u32 = 2000;

/// The registry operations the read group uses (TS `ReadRegistry`, `Pick<RepositoryRegistry,
/// 'open' | 'get' | 'close' | 'list' | 'events'>`); implemented by `RepositoryRegistry`.
pub trait ReadRegistry: Send + Sync {
    /// Opens the repository containing `path`.
    ///
    /// # Errors
    ///
    /// See `RepositoryRegistry::open`.
    fn open<'a>(
        &'a self,
        path: &'a Path,
        open: OpenOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>>;
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
    /// Closes the session with `id` (never fails).
    fn close<'a>(&'a self, id: &'a RepoId, opts: &'a CallOptions) -> BoxFuture<'a, ()>;
    /// Summaries of the open sessions, in opening order.
    fn list(&self) -> Vec<RepoSummary>;
    /// `repo.opened` and `repo.closed`.
    fn events(&self) -> &EventBus<RegistryEvent>;
}

impl ReadRegistry for RepositoryRegistry {
    fn open<'a>(
        &'a self,
        path: &'a Path,
        open: OpenOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>> {
        Box::pin(RepositoryRegistry::open(self, path, open, opts))
    }

    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        RepositoryRegistry::get(self, id)
    }

    fn close<'a>(&'a self, id: &'a RepoId, opts: &'a CallOptions) -> BoxFuture<'a, ()> {
        Box::pin(RepositoryRegistry::close(self, id, opts))
    }

    fn list(&self) -> Vec<RepoSummary> {
        RepositoryRegistry::list(self)
    }

    fn events(&self) -> &EventBus<RegistryEvent> {
        &self.events
    }
}

/// Avatar resolution (TS `Pick<AvatarService, 'resolve'>`); implemented by `AvatarService`.
pub trait ReadAvatars: Send + Sync {
    /// The avatar of `identity`.
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout`.
    fn resolve<'a>(
        &'a self,
        identity: &'a Identity,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<AvatarRef>>;
}

impl ReadAvatars for AvatarService {
    fn resolve<'a>(
        &'a self,
        identity: &'a Identity,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<AvatarRef>> {
        Box::pin(AvatarService::resolve(self, identity, o))
    }
}

/// The config reader of `config.list` without a repository (TS `Pick<ConfigPort, 'list'>`);
/// implemented by every `ConfigPort`.
pub trait ReadConfig: Send + Sync {
    /// The entries of the global and system scopes (`repo` is `None`).
    ///
    /// # Errors
    ///
    /// The port's errors.
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>>;
}

impl<T: ConfigPort + ?Sized> ReadConfig for T {
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        ConfigPort::list(self, repo, opts)
    }
}

/// Host checks reported by `app.doctor` (git installation, watcher backend, ...).
pub type DoctorFn =
    Arc<dyn Fn(CallOptions) -> BoxFuture<'static, Result<Vec<DoctorCheck>>> + Send + Sync>;

/// The query services the read group uses (TS `ReadServices`); missing ones are created by the
/// group.
#[derive(Clone, Default)]
pub struct ReadServices {
    /// Commit graph (a created one uses the domain lane layout, runs on the server's spawner
    /// and is disposed when the server stops).
    pub graph: Option<Arc<CommitGraphService>>,
    /// Refs.
    pub refs: Option<Arc<RefsService>>,
    /// Status.
    pub status: Option<Arc<StatusService>>,
    /// Diffs.
    pub diff: Option<Arc<DiffService>>,
    /// Commit details.
    pub details: Option<Arc<CommitDetailsService>>,
    /// Commit search.
    pub search: Option<Arc<CommitSearchService>>,
    /// File history.
    pub history: Option<Arc<FileHistoryService>>,
    /// Blobs.
    pub blob: Option<Arc<BlobService>>,
}

impl std::fmt::Debug for ReadServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadServices")
            .field("graph", &self.graph.is_some())
            .finish_non_exhaustive()
    }
}

/// Defaults of `graph.open` and `blob.read` when the client leaves them out (TS
/// `ReadDefaults`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadDefaults {
    /// Commits of the first graph page (default 2000, GitKraken's default).
    pub initial_limit: Option<u32>,
    /// Walk order (default `auto`).
    pub order: Option<GraphOpenOrder>,
    /// Compact lanes (default false).
    pub compact: Option<bool>,
    /// Byte cap of `blob.read` (default 8 MiB).
    pub blob_max_bytes: Option<u64>,
}

/// Collaborators of [`read_methods`] (TS `ReadDeps`; the logger is `tracing`).
#[derive(Clone)]
pub struct ReadDeps {
    /// The repository registry.
    pub registry: Arc<dyn ReadRegistry>,
    /// Deadlines of the created services.
    pub clock: Arc<dyn TimerSource>,
    /// Name reported by `app.version` (default `gitaverse`).
    pub app_name: Option<String>,
    /// Version reported by `app.version` and `app.doctor`.
    pub app_version: String,
    /// Shared query services; missing ones are created by the group.
    pub services: ReadServices,
    /// Avatar resolution; without it `avatars.resolve` answers initials only (offline).
    pub avatars: Option<Arc<dyn ReadAvatars>>,
    /// Config reader for `config.list` without a repository (global and system scopes).
    pub config: Option<Arc<dyn ReadConfig>>,
    /// Host checks reported by `app.doctor`.
    pub doctor: Option<DoctorFn>,
    /// Source of `log` events (a [`LogEventSink`](crate::LogEventSink) added to the host's
    /// logger).
    pub logs: Option<Arc<dyn LogSource>>,
    /// Defaults of `graph.open` and `blob.read`.
    pub defaults: ReadDefaults,
}

impl ReadDeps {
    /// Deps with the required collaborators and nothing optional.
    pub fn new(
        registry: Arc<dyn ReadRegistry>,
        clock: Arc<dyn TimerSource>,
        app_version: impl Into<String>,
    ) -> Self {
        Self {
            registry,
            clock,
            app_name: None,
            app_version: app_version.into(),
            services: ReadServices::default(),
            avatars: None,
            config: None,
            doctor: None,
            logs: None,
            defaults: ReadDefaults::default(),
        }
    }
}

impl std::fmt::Debug for ReadDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadDeps")
            .field("app_version", &self.app_version)
            .field("defaults", &self.defaults)
            .finish_non_exhaustive()
    }
}

struct Services {
    graph: Arc<CommitGraphService>,
    refs: Arc<RefsService>,
    status: Arc<StatusService>,
    diff: Arc<DiffService>,
    details: Arc<CommitDetailsService>,
    search: Arc<CommitSearchService>,
    history: Arc<FileHistoryService>,
    blob: Arc<BlobService>,
}

fn make_services(deps: &ReadDeps) -> (Services, bool) {
    let given = &deps.services;
    let base = QueryServiceDeps {
        clock: Some(Arc::clone(&deps.clock)),
    };
    let refs = given
        .refs
        .clone()
        .unwrap_or_else(|| Arc::new(RefsService::new(base.clone())));
    let status = given
        .status
        .clone()
        .unwrap_or_else(|| Arc::new(StatusService::new(base.clone())));
    let diff = given
        .diff
        .clone()
        .unwrap_or_else(|| Arc::new(DiffService::new(base.clone())));
    let owns_graph = given.graph.is_none();
    let graph = given.graph.clone().unwrap_or_else(|| {
        let mut graph_deps = CommitGraphServiceDeps::new(
            DomainGraphLayout::factory(Arc::clone(&deps.clock)),
            Arc::new(CommitGraphMaintenance::new()),
            Arc::clone(&deps.clock),
        );
        graph_deps.refs = Some(Arc::clone(&refs));
        graph_deps.status = Some(Arc::clone(&status));
        Arc::new(CommitGraphService::new(graph_deps))
    });
    let details = given.details.clone().unwrap_or_else(|| {
        Arc::new(CommitDetailsService::new(CommitDetailsServiceDeps {
            base: base.clone(),
            refs: Some(Arc::clone(&refs)),
            diffs: Some(Arc::clone(&diff)),
            diff_options: None,
        }))
    });
    let services = Services {
        graph,
        refs,
        status,
        diff,
        details,
        search: given
            .search
            .clone()
            .unwrap_or_else(|| Arc::new(CommitSearchService::new(base.clone()))),
        history: given
            .history
            .clone()
            .unwrap_or_else(|| Arc::new(FileHistoryService::new(base.clone()))),
        blob: given
            .blob
            .clone()
            .unwrap_or_else(|| Arc::new(BlobService::new(base))),
    };
    (services, owns_graph)
}

fn bad_window(max: u32) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.api.rowsWindow",
            "At most {max} rows can be read at once.",
        )
        .with_param("max", max),
    )
    .with_detail("fields", vec!["to"])
    .with_detail("max", max)
}

fn unsupported(key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::Unsupported, Message::new(key, fallback))
}

fn graph_handle_unknown(handle: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new(
            "error.api.graphHandle",
            "Graph {handle} was not opened through the API.",
        )
        .with_param("handle", handle.to_owned()),
    )
}

fn usize_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

struct ReadState {
    registry: Arc<dyn ReadRegistry>,
    services: Services,
    owns_graph: bool,
    /// Graph handle id -> repository id, for handles opened through this group.
    handles: Mutex<HashMap<String, String>>,
    app_name: String,
    app_version: String,
    avatars: Option<Arc<dyn ReadAvatars>>,
    config: Option<Arc<dyn ReadConfig>>,
    doctor: Option<DoctorFn>,
    defaults: ReadDefaults,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ReadState {
    fn session_of(&self, repo_id: &str) -> Result<Arc<RepositorySession>> {
        let id = to_repo_id(repo_id)?;
        self.registry.get(&id).ok_or_else(|| repo_not_open(repo_id))
    }

    /// Forgets handles the service no longer knows (closed, evicted).
    fn prune(&self) {
        let ids: Vec<String> = lock(&self.handles).keys().cloned().collect();
        let gone: Vec<String> = ids
            .into_iter()
            .filter(|id| self.services.graph.handle(id).is_err())
            .collect();
        let mut handles = lock(&self.handles);
        for id in gone {
            handles.remove(&id);
        }
    }

    fn close_handles_of(&self, repo_id: &str) {
        let closing: Vec<String> = {
            let mut handles = lock(&self.handles);
            let closing: Vec<String> = handles
                .iter()
                .filter(|(_, r)| r.as_str() == repo_id)
                .map(|(h, _)| h.clone())
                .collect();
            for h in &closing {
                handles.remove(h);
            }
            closing
        };
        for h in closing {
            self.services.graph.close(&h);
        }
    }

    fn summary_of(&self, repo_id: &str) -> Option<RepoSummary> {
        self.registry
            .list()
            .into_iter()
            .find(|s| s.id.as_str() == repo_id)
    }

    fn default_checks(&self) -> Vec<DoctorCheck> {
        let mut checks = Vec::new();
        for summary in self.registry.list() {
            let Some(s) = self.registry.get(&summary.id) else {
                continue;
            };
            let caps = &s.engine.capabilities;
            let executable = caps.executable.to_string_lossy().into_owned();
            let mut params = std::collections::BTreeMap::new();
            params.insert("version".to_owned(), Value::from(caps.version.raw.clone()));
            params.insert("executable".to_owned(), Value::from(executable.clone()));
            let mut details = Map::new();
            details.insert("version".to_owned(), Value::from(caps.version.raw.clone()));
            details.insert("executable".to_owned(), Value::from(executable));
            details.insert(
                "aheadBehindFormat".to_owned(),
                Value::from(caps.ahead_behind_format),
            );
            details.insert("reftable".to_owned(), Value::from(caps.reftable));
            details.insert(
                "fsmonitorBuiltin".to_owned(),
                Value::from(caps.fsmonitor_builtin),
            );
            details.insert("sparseCone".to_owned(), Value::from(caps.sparse_cone));
            checks.push(DoctorCheck {
                id: format!("git:{}", summary.id),
                ok: true,
                message: MessageDto {
                    key: "doctor.git".to_owned(),
                    fallback: "git {version} at {executable}".to_owned(),
                    params: Some(params),
                },
                details: Some(details),
            });
        }
        checks
    }

    async fn resolve_avatar(&self, name: &str, email: &str, o: &CallOptions) -> Result<AvatarRef> {
        let identity = Identity {
            name: name.to_owned(),
            email: email.to_owned(),
        };
        match &self.avatars {
            Some(avatars) => avatars.resolve(&identity, o).await,
            None => Ok(AvatarRef::Initials {
                initials: initials_of(&identity),
                color: avatar_color(&identity),
            }),
        }
    }
}

/// The read method group (TS `readMethods`). Repository-scoped events go to the connections
/// that opened the repository with `repos.open`; `registry.changed` and `log` go to everyone.
///
/// `graph.progress` is forwarded for handles opened through the API once `graph.open` (or
/// `graph.setFilters`) has answered: the answer itself carries the first page's progress. A
/// graph service the group creates itself runs on the server's spawner (a group task) and is
/// disposed when the server stops.
pub fn read_methods(deps: ReadDeps) -> MethodGroup {
    let (services, owns_graph) = make_services(&deps);
    let state = Arc::new(ReadState {
        registry: deps.registry,
        services,
        owns_graph,
        handles: Mutex::default(),
        app_name: deps.app_name.unwrap_or_else(|| "gitaverse".to_owned()),
        app_version: deps.app_version,
        avatars: deps.avatars,
        config: deps.config,
        doctor: deps.doctor,
        defaults: deps.defaults,
    });
    let logs = deps.logs;
    let st = || Arc::clone(&state);
    let mut builder = MethodGroup::builder("read");

    let s = st();
    builder = builder.method::<AppVersion, _, _>(move |_ctx, _p| {
        let result = AppVersionResult {
            name: s.app_name.clone(),
            version: s.app_version.clone(),
            protocol: API_PROTOCOL_VERSION,
        };
        async move { Ok(result) }
    });

    let s = st();
    builder = builder.method::<AppDoctor, _, _>(move |ctx, _p| {
        let s = Arc::clone(&s);
        async move {
            let checks = match &s.doctor {
                Some(doctor) => doctor(ctx.options().clone()).await?,
                None => s.default_checks(),
            };
            Ok(AppDoctorResult {
                version: s.app_version.clone(),
                protocol: API_PROTOCOL_VERSION,
                sessions: s.registry.list().iter().map(dto::repo_summary).collect(),
                checks,
            })
        }
    });

    let s = st();
    builder = builder.method::<ReposOpen, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let opened = s
                .registry
                .open(
                    Path::new(&p.path),
                    OpenOptions {
                        visibility: p.visibility,
                    },
                    ctx.options(),
                )
                .await?;
            let id = opened.id.to_string();
            ctx.watch_repo(&id);
            let summary = s.summary_of(&id).map(|x| dto::repo_summary(&x));
            Ok(ReposOpenResult {
                info: dto::repository(&opened.info, Some(&id)),
                repo_id: id,
                summary,
            })
        }
    });

    let s = st();
    builder = builder.method::<ReposClose, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let id = to_repo_id(&p.repo_id)?;
            ctx.unwatch_repo(&p.repo_id);
            s.close_handles_of(&p.repo_id);
            s.registry.close(&id, ctx.options()).await;
            Ok(())
        }
    });

    let s = st();
    builder = builder.method::<ReposList, _, _>(move |_ctx, _p| {
        let repos = s
            .registry
            .list()
            .iter()
            .map(|r| RepoSummaryDto {
                generations: s.registry.get(&r.id).map(|x| x.generations.current()),
                ..dto::repo_summary(r)
            })
            .collect();
        async move { Ok(ReposListResult { repos }) }
    });

    let s = st();
    builder = builder.method::<ReposCheck, _, _>(move |_ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let degraded = session.refresh.check().await;
            Ok(ReposCheckResult { degraded })
        }
    });

    let s = st();
    builder = builder.method::<GraphOpen, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let filters = to_filters(p.filters.as_ref())?;
            let layout = p.layout.clone().unwrap_or_default();
            let pinned = layout
                .pinned_branch_tip
                .as_deref()
                .map(to_oid)
                .transpose()?;
            let opts = GraphOpenOptions {
                initial_limit: p
                    .initial_limit
                    .or(s.defaults.initial_limit)
                    .unwrap_or(DEFAULT_INITIAL_LIMIT),
                filters,
                order: p.order.or(s.defaults.order).unwrap_or(GraphOpenOrder::Auto),
                layout: LaneLayoutOptions {
                    compact: layout.compact.or(s.defaults.compact).unwrap_or(false),
                    pinned_branch_tip: pinned,
                    max_lanes: layout.max_lanes,
                },
            };
            let opened = s
                .services
                .graph
                .open(&session, &opts, ctx.options())
                .await?;
            s.prune();
            let repo_id = session.id.to_string();
            lock(&s.handles).insert(opened.id.clone(), repo_id.clone());
            Ok(dto::graph_handle(&opened, &repo_id))
        }
    });

    let s = st();
    builder = builder.method::<GraphRows, _, _>(move |ctx, p| {
        let max = ctx.limits().max_window_rows;
        let result = if p.to - p.from > u64::from(max) {
            Err(bad_window(max))
        } else {
            s.services
                .graph
                .rows(&p.handle, usize_of(p.from), usize_of(p.to))
                .map(|rows| dto::graph_rows(&rows))
        };
        async move { result }
    });

    let s = st();
    builder = builder.method::<GraphLoadMore, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let count = match p.count {
                LoadCountParam::All => GraphLoadCount::All,
                LoadCountParam::Count(n) => {
                    GraphLoadCount::Count(u32::try_from(n).unwrap_or(u32::MAX))
                }
            };
            let r = s
                .services
                .graph
                .load_more(&p.handle, count, ctx.options())
                .await?;
            Ok(GraphLoadMoreResult {
                total: u64::try_from(r.total).unwrap_or(u64::MAX),
                complete: r.complete,
            })
        }
    });

    let s = st();
    builder = builder.method::<GraphSetFilters, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let repo_id = lock(&s.handles).get(&p.handle).cloned();
            let Some(repo_id) = repo_id else {
                return Err(match s.services.graph.handle(&p.handle) {
                    Ok(_) => graph_handle_unknown(&p.handle),
                    Err(e) => e,
                });
            };
            let filters = to_filters(Some(&p.filters))?;
            let next = s
                .services
                .graph
                .set_filters(&p.handle, &filters, ctx.options())
                .await?;
            {
                let mut handles = lock(&s.handles);
                handles.remove(&p.handle);
                handles.insert(next.id.clone(), repo_id.clone());
            }
            Ok(dto::graph_handle(&next, &repo_id))
        }
    });

    let s = st();
    builder = builder.method::<GraphClose, _, _>(move |_ctx, p| {
        s.services.graph.close(&p.handle);
        lock(&s.handles).remove(&p.handle);
        async { Ok(()) }
    });

    let s = st();
    builder = builder.method::<RefsList, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let view = s.services.refs.list(&session, ctx.options()).await?;
            Ok(dto::refs_view(&view))
        }
    });

    let s = st();
    builder = builder.method::<RefsEnrich, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let names = parse_all(&p.refs, to_ref_name)?;
            s.services
                .refs
                .enrich_visible(&session, &names, ctx.options())
                .await
        }
    });

    let s = st();
    builder = builder.method::<StatusGet, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let status = s.services.status.get(&*session, ctx.options()).await?;
            Ok(dto::status(&status))
        }
    });

    let s = st();
    builder = builder.method::<DiffSummary, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let spec = to_diff_spec(&p.spec)?;
            let d = s
                .services
                .diff
                .summary(
                    &session,
                    &spec,
                    &to_diff_options(p.options.as_ref()),
                    ctx.options(),
                )
                .await?;
            Ok(dto::diff(&d))
        }
    });

    let s = st();
    builder = builder.method::<DiffFile, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let spec = to_diff_spec(&p.spec)?;
            let path = to_path(&p.path)?;
            let options = p.options.unwrap_or_default();
            let opts = FileDiffRequestOptions {
                intraline: options.intraline,
                diff: options.diff().to_domain(),
            };
            let f = s
                .services
                .diff
                .file(&session, &spec, &path, &opts, ctx.options())
                .await?;
            Ok(dto::file_diff_view(&f))
        }
    });

    let s = st();
    builder = builder.method::<DiffCombinedSummary, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let oids = parse_all(&p.oids, to_oid)?;
            let opts = CombinedSummaryOptions {
                include_wip: p.include_wip,
                diff: to_diff_options(p.options.as_ref()),
            };
            let d = s
                .services
                .diff
                .combined_summary(&session, &oids, &opts, ctx.options())
                .await?;
            Ok(dto::diff(&d))
        }
    });

    let s = st();
    builder = builder.method::<CommitDetails, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let oid = to_oid(&p.oid)?;
            let details = s
                .services
                .details
                .get(&session, &oid, ctx.options())
                .await?;
            Ok(dto::commit_details(&details))
        }
    });

    let s = st();
    builder = builder.method::<CommitsSearch, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let q = to_commit_query(&p.query)?;
            let page = s
                .services
                .search
                .search(&session, &q, p.cursor.as_deref(), p.limit, ctx.options())
                .await?;
            Ok(CommitsSearchResult {
                items: page.items.iter().map(dto::commit_summary).collect(),
                next: page.next,
            })
        }
    });

    let s = st();
    builder = builder.method::<HistoryFile, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let path = to_path(&p.path)?;
            let page = s
                .services
                .history
                .page(&session, &path, p.cursor.as_deref(), p.limit, ctx.options())
                .await?;
            Ok(HistoryFileResult {
                items: page.items.iter().map(dto::file_history_entry).collect(),
                next: page.next,
            })
        }
    });

    let s = st();
    builder = builder.method::<BlobRead, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let rev = to_revspec(&p.rev)?;
            let path = to_path(&p.path)?;
            let max_bytes = p
                .max_bytes
                .or(s.defaults.blob_max_bytes)
                .unwrap_or(DEFAULT_BLOB_MAX_BYTES);
            let view = s
                .services
                .blob
                .read(
                    &session,
                    &rev,
                    &path,
                    &BlobReadRequest { max_bytes },
                    ctx.options(),
                )
                .await?;
            Ok(dto::blob_view(&view))
        }
    });

    let s = st();
    builder = builder.method::<BlobInfo, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let session = s.session_of(&p.repo_id)?;
            let rev = to_revspec(&p.rev)?;
            let path = to_path(&p.path)?;
            let info = session
                .engine
                .blob
                .info(&session.info, &rev, &path, ctx.options())
                .await?;
            Ok(dto::blob_info(&info))
        }
    });

    let s = st();
    builder = builder.method::<ConfigList, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let entries = if let Some(repo_id) = &p.repo_id {
                let session = s.session_of(repo_id)?;
                session
                    .engine
                    .config
                    .list(Some(&session.info), ctx.options())
                    .await?
            } else if let Some(config) = &s.config {
                config.list(None, ctx.options()).await?
            } else {
                let any = s
                    .registry
                    .list()
                    .first()
                    .and_then(|summary| s.registry.get(&summary.id));
                let Some(session) = any else {
                    return Err(unsupported(
                        "error.api.configNoRepo",
                        "Open a repository to read the git configuration.",
                    ));
                };
                session.engine.config.list(None, ctx.options()).await?
            };
            Ok(ConfigListResult {
                entries: entries.iter().map(dto::config_entry).collect(),
            })
        }
    });

    let s = st();
    builder = builder.method::<AvatarsResolve, _, _>(move |ctx, p| {
        let s = Arc::clone(&s);
        async move {
            let mut avatars = Vec::with_capacity(p.identities.len());
            for identity in &p.identities {
                let avatar = s
                    .resolve_avatar(&identity.name, &identity.email, ctx.options())
                    .await?;
                avatars.push(dto::avatar(&avatar));
            }
            Ok(AvatarsResolveResult { avatars })
        }
    });

    builder = builder
        .event::<RepoChanged>()
        .event::<RepoDegraded>()
        .event::<GraphReplaced>()
        .event::<GraphProgress>()
        .event::<RegistryChanged>()
        .event::<Log>();

    if state.owns_graph {
        let graph = Arc::clone(&state.services.graph);
        builder = builder.task(move |cancel| async move { graph.run(cancel).await });
    }

    let s = st();
    builder
        .on_start(move |sink| start(&s, &sink, logs.as_deref()))
        .build()
}

type Sessions = Arc<Mutex<HashMap<String, Release>>>;

fn watch(sessions: &Sessions, session: &RepositorySession, sink: &EventSink) {
    let repo_id = session.id.to_string();
    let mut map = lock(sessions);
    if map.contains_key(&repo_id) {
        return;
    }
    let sink = sink.clone();
    let id = repo_id.clone();
    let release = session.events.on(move |e| match e {
        RepoEvent::Changed(c) => sink.emit::<RepoChanged>(
            RepoChangedPayload {
                repo_id: id.clone(),
                areas: c.areas.clone(),
                generations: c.generations,
                cause: c.cause,
            },
            EventScope::repo(id.clone()),
        ),
        RepoEvent::Degraded { reason } => sink.emit::<RepoDegraded>(
            RepoDegradedPayload {
                repo_id: id.clone(),
                reason: reason.clone(),
            },
            EventScope::repo(id.clone()),
        ),
        RepoEvent::RefreshFailed { .. } | RepoEvent::VisibilityChanged { .. } => {}
    });
    map.insert(repo_id, release);
}

/// Bridges registry, session, graph and log events into `sink` (TS `start`).
fn start(state: &Arc<ReadState>, sink: &EventSink, logs: Option<&dyn LogSource>) -> Release {
    let sessions: Sessions = Arc::default();
    let mut releases: Vec<Release> = Vec::new();
    for summary in state.registry.list() {
        if let Some(s) = state.registry.get(&summary.id) {
            watch(&sessions, &s, sink);
        }
    }

    let (st, sink_r, sess) = (Arc::clone(state), sink.clone(), Arc::clone(&sessions));
    releases.push(state.registry.events().on(move |e| match e {
        RegistryEvent::Opened { summary } => {
            if let Some(s) = st.registry.get(&summary.id) {
                watch(&sess, &s, &sink_r);
            }
            sink_r.emit::<RegistryChanged>(
                RegistryChangedPayload::Opened {
                    summary: dto::repo_summary(summary),
                },
                EventScope::all(),
            );
        }
        RegistryEvent::Closed { id } => {
            let released = lock(&sess).remove(id.as_str());
            drop(released);
            st.close_handles_of(id.as_str());
            sink_r.emit::<RegistryChanged>(
                RegistryChangedPayload::Closed {
                    repo_id: id.to_string(),
                },
                EventScope::all(),
            );
        }
    }));

    let (st, sink_g) = (Arc::clone(state), sink.clone());
    releases.push(state.services.graph.events.on(move |e| match e {
        GraphEvent::Replaced {
            old,
            new,
            anchor_map,
        } => {
            let Some(repo_id) = lock(&st.handles).get(old).cloned() else {
                return;
            };
            lock(&st.handles).insert(new.id.clone(), repo_id.clone());
            st.prune();
            sink_g.emit::<GraphReplaced>(
                GraphReplacedPayload {
                    repo_id: repo_id.clone(),
                    old: old.clone(),
                    new: dto::graph_handle(new, &repo_id),
                    anchors: anchor_map
                        .iter()
                        .map(|(oid, row)| GraphAnchorDto {
                            oid: oid.to_string(),
                            row: u64::try_from(*row).unwrap_or(u64::MAX),
                        })
                        .collect(),
                },
                EventScope::repo(repo_id),
            );
        }
        GraphEvent::Progress {
            handle,
            loaded,
            complete,
        } => {
            let Some(repo_id) = lock(&st.handles).get(handle).cloned() else {
                return;
            };
            sink_g.emit::<GraphProgress>(
                GraphProgressPayload {
                    repo_id: repo_id.clone(),
                    handle: handle.clone(),
                    loaded: u64::try_from(*loaded).unwrap_or(u64::MAX),
                    complete: *complete,
                },
                EventScope::repo(repo_id),
            );
        }
    }));

    if let Some(logs) = logs {
        let sink_l = sink.clone();
        releases.push(logs.on(Box::new(move |record| {
            sink_l.emit::<Log>(dto::log_record(record), EventScope::all());
        })));
    }

    let st = Arc::clone(state);
    Release::new(move || {
        drop(releases);
        let watched: Vec<Release> = lock(&sessions).drain().map(|(_, r)| r).collect();
        drop(watched);
        lock(&st.handles).clear();
        if st.owns_graph {
            st.services.graph.dispose();
        }
    })
}

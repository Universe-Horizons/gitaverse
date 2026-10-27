//! `CommitGraphService` (F-001, F-002, F-007, F-012, F-013): the commit graph as immutable,
//! windowed handles over the columnar store and the lane layout. Port of
//! `queries/commit-graph-service.ts`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::task::Poll;

use futures_lite::StreamExt;
use futures_lite::future::{poll_fn, zip};
use gitaverse_app_session::{BackgroundTasks, CommitGraphMaintenance, CommitGraphState, RepoEvent};
use gitaverse_domain::{ChangeArea, Generations, HeadKind, HeadState, Oid, Ref, Revspec, Worktree};
use gitaverse_graph::{
    DecorationProvider, GraphFilters, RefDecorator, RefVisibility, RowLabels, SyntheticRow,
    SyntheticRows, WorktreeStatus, resolve_graph_query,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Priority, Release,
    Result, TimerSource,
};
use gitaverse_ports::{ColumnarBatch, GraphOrder, GraphQuery, GraphStoreView, LaneLayoutOptions};
use serde::{Deserialize, Serialize};

use crate::domain_graph_layout::GraphLayoutFactory;
use crate::graph_model::{GraphModel, GraphModelInit, ModelState, Paging, store_batches};
use crate::graph_rows::{
    GraphRowsView, LocatedRow, Placement, RowSource, build_rows, locate, place_synthetic,
    view_length, view_of_store,
};
use crate::internal::call::{app_error, invalid_argument, lock, num, scoped, session_token};
use crate::refs_service::{RefsService, RefsView};
use crate::session_view::{QuerySession, StatusSession};
use crate::status_service::StatusService;
use crate::types::QueryServiceDeps;

/// Identifies a graph handle (`graph-<n>`); plain text so it crosses the API boundary as is.
pub type GraphHandleId = String;

/// Whether the repository had a commit-graph when the walk order was chosen (TS
/// `'present' | 'absent'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitGraphPresence {
    /// A commit-graph existed.
    Present,
    /// No commit-graph (or the probe failed).
    Absent,
}

/// An immutable view of the graph at one refs generation. `total` (view rows: commits laid out
/// plus synthetic rows) and `complete` are the values when the handle was returned;
/// `load_more` reports newer ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphHandle {
    /// The handle id.
    pub id: GraphHandleId,
    /// The `refs` generation the handle's refs were read at.
    pub refs_generation: u64,
    /// View rows.
    pub total: usize,
    /// Every commit of the walk is loaded and laid out.
    pub complete: bool,
    /// The walk order.
    pub order: GraphOrder,
    /// Whether the repository had a commit-graph when the walk order was chosen.
    pub commit_graph: CommitGraphPresence,
}

/// The order asked of [`CommitGraphService::open`]: `Auto` is topological with a commit-graph,
/// date order (fast without one) otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphOpenOrder {
    /// Topological order.
    Topo,
    /// Date order.
    Date,
    /// Topological with a commit-graph, date order otherwise.
    #[default]
    Auto,
}

/// Options of [`CommitGraphService::open`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphOpenOptions {
    /// Commits of the first page (F-007, GitKraken's default is 2000); a positive integer.
    pub initial_limit: u32,
    /// What the graph shows.
    pub filters: GraphFilters,
    /// The walk order.
    pub order: GraphOpenOrder,
    /// Lane layout options.
    pub layout: LaneLayoutOptions,
}

/// How many commits [`CommitGraphService::load_more`] loads (TS `number | 'all'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphLoadCount {
    /// At most this many (a positive integer).
    Count(u32),
    /// The rest of the history.
    All,
}

/// What [`CommitGraphService::load_more`] reports: the handle's new view length and
/// completeness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphLoadProgress {
    /// View rows.
    pub total: usize,
    /// Every commit of the walk is loaded and laid out.
    pub complete: bool,
}

/// Events of [`CommitGraphService::events`] (TS `GraphEvents`; the TS names are in the variant
/// docs and [`GraphEvent::name`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphEvent {
    /// `graph.replaced`: refs, HEAD, stashes or the WIP state changed and `old` was replaced by
    /// `new`. `anchor_map` gives the view row in `new` of the commits the UI is likely anchored
    /// to: the rows of the last `rows()` window of `old`, every labelled commit and HEAD (those
    /// still shown).
    Replaced {
        /// The replaced handle.
        old: GraphHandleId,
        /// The new handle.
        new: GraphHandle,
        /// View rows in `new` by commit id.
        anchor_map: BTreeMap<Oid, usize>,
    },
    /// `graph.progress`: rows were loaded into `handle` (after `open` and after each batch of
    /// `load_more`).
    Progress {
        /// The handle.
        handle: GraphHandleId,
        /// Its view rows now.
        loaded: usize,
        /// Whether its walk is complete.
        complete: bool,
    },
}

impl GraphEvent {
    /// The TypeScript event name (`graph.replaced`, `graph.progress`).
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Replaced { .. } => "graph.replaced",
            Self::Progress { .. } => "graph.progress",
        }
    }
}

/// The commit-graph probe and background write the service needs (TS
/// `Pick<CommitGraphMaintenance, 'ensure'>`); implemented by the session crate's
/// `CommitGraphMaintenance`.
pub trait CommitGraphProbe: Send + Sync {
    /// See `CommitGraphMaintenance::ensure`.
    ///
    /// # Errors
    ///
    /// The probe's errors (e.g. `Cancelled`).
    fn ensure<'a>(
        &'a self,
        session: &'a QuerySession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphState>>;
}

impl CommitGraphProbe for CommitGraphMaintenance {
    fn ensure<'a>(
        &'a self,
        session: &'a QuerySession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphState>> {
        Box::pin(CommitGraphMaintenance::ensure(self, session, opts))
    }
}

/// Collaborators of [`CommitGraphService`].
#[derive(Clone)]
pub struct CommitGraphServiceDeps {
    /// Builds the lane layout of a store (`DomainGraphLayout::factory(clock)` by default in
    /// hosts).
    pub layout: GraphLayoutFactory,
    /// Commit-graph probe and background write.
    pub maintenance: Arc<dyn CommitGraphProbe>,
    /// Deadlines and time slicing.
    pub clock: Arc<dyn TimerSource>,
    /// Additive: a shared ref service (a new one otherwise).
    pub refs: Option<Arc<RefsService>>,
    /// Additive: a shared status service (a new one otherwise).
    pub status: Option<Arc<StatusService>>,
    /// Additive: badge providers of the ref labels (F-004).
    pub decorations: Vec<Arc<dyn DecorationProvider>>,
    /// Additive: live handles per session (default 2).
    pub max_live_handles: Option<usize>,
    /// Additive: new commits on top above which the replacement rebuilds instead (default
    /// 5000).
    pub fast_path_max_commits: Option<usize>,
    /// Rust addition: the background tasks the handle replacement runs on (its own set
    /// otherwise; a host may share the registry's).
    pub tasks: Option<BackgroundTasks>,
}

impl CommitGraphServiceDeps {
    /// Deps with the required collaborators and the defaults for the rest.
    pub fn new(
        layout: GraphLayoutFactory,
        maintenance: Arc<dyn CommitGraphProbe>,
        clock: Arc<dyn TimerSource>,
    ) -> Self {
        Self {
            layout,
            maintenance,
            clock,
            refs: None,
            status: None,
            decorations: Vec::new(),
            max_live_handles: None,
            fast_path_max_commits: None,
            tasks: None,
        }
    }
}

impl std::fmt::Debug for CommitGraphServiceDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitGraphServiceDeps")
            .field("max_live_handles", &self.max_live_handles)
            .field("fast_path_max_commits", &self.fast_path_max_commits)
            .finish_non_exhaustive()
    }
}

/// Largest `rows()` window (TS `maxRowsWindow`).
pub const MAX_ROWS_WINDOW: usize = 1000;

/// Areas whose change replaces the session's handles.
const REPLACING_AREAS: [ChangeArea; 6] = [
    ChangeArea::Refs,
    ChangeArea::Head,
    ChangeArea::Stash,
    ChangeArea::Index,
    ChangeArea::Worktree,
    ChangeArea::OpState,
];

/// `is_ancestor` checks the fast path may spend before it falls back to a rebuild.
const MAX_ANCESTRY_CHECKS: usize = 64;

const ID_PREFIX: &str = "graph-";

/// What a built handle holds (TS `HandleInit`).
struct HandleInit {
    session: Arc<dyn StatusSession>,
    model: Arc<GraphModel>,
    opts: GraphOpenOptions,
    refs_generation: u64,
    /// The session's generations before the handle's refs were read.
    seen: Generations,
    /// Tips of this handle's walk (the resolved query's `include`).
    include: Vec<Revspec>,
    labels: RowLabels,
    synthetic: Vec<SyntheticRow>,
    head: HeadState,
}

#[derive(Default)]
struct HandleMut {
    placement: Option<(usize, Arc<Placement>)>,
    closed: bool,
    superseded_by: Option<GraphHandleId>,
    window: Option<(usize, usize)>,
}

struct HandleRecord {
    id: GraphHandleId,
    init: HandleInit,
    state: Mutex<HandleMut>,
}

impl HandleRecord {
    fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    /// Runs `f` on the model state and the placement of the synthetic rows at its current
    /// length (cached per length).
    fn view<R>(&self, f: impl FnOnce(&ModelState, &Placement) -> R) -> R {
        let mut m = lock(&self.state);
        self.init.model.read(|s| {
            let placement = match &m.placement {
                Some((laid_out, p)) if *laid_out == s.laid_out => Arc::clone(p),
                _ => {
                    let p = Arc::new(place_synthetic(
                        &self.init.synthetic,
                        |oid| s.store.index_of(oid),
                        s.laid_out,
                    ));
                    m.placement = Some((s.laid_out, Arc::clone(&p)));
                    p
                }
            };
            f(s, &placement)
        })
    }
}

struct SessionEntry {
    id: u64,
    key: usize,
    live: Vec<Arc<HandleRecord>>,
    subscription: Option<Release>,
    controller: CancellationToken,
    dirty: bool,
    running: bool,
}

#[derive(Default)]
struct GraphState {
    handles: HashMap<GraphHandleId, Arc<HandleRecord>>,
    sessions: Vec<SessionEntry>,
    issued: u64,
    next_entry: u64,
}

impl GraphState {
    fn entry_mut(&mut self, id: u64) -> Option<&mut SessionEntry> {
        self.sessions.iter_mut().find(|e| e.id == id)
    }
}

/// What closing a record releases outside the state lock.
#[derive(Default)]
struct Released {
    subscriptions: Vec<Release>,
    controllers: Vec<CancellationToken>,
}

impl Released {
    fn finish(self) {
        drop(self.subscriptions);
        for c in self.controllers {
            c.cancel_with(AppError::cancelled());
        }
    }
}

/// The walk of an open: the refs view, the walk and the labels for some filters.
struct Resolved {
    view: Arc<RefsView>,
    query: GraphQuery,
    labels: RowLabels,
}

type Probe = (GraphOrder, CommitGraphPresence);

struct GraphInner {
    events: EventBus<GraphEvent>,
    layout: GraphLayoutFactory,
    maintenance: Arc<dyn CommitGraphProbe>,
    clock: Arc<dyn TimerSource>,
    refs: Arc<RefsService>,
    status: Arc<StatusService>,
    decorator: RefDecorator,
    max_live: usize,
    fast_path_max: usize,
    tasks: BackgroundTasks,
    state: Mutex<GraphState>,
}

/// The commit graph (Facade over the refs and status services, the graph source, the columnar
/// store and the lane layout; Immutable handle).
///
/// - `open` probes for a commit-graph (scheduling a background write when missing) to pick the
///   order, resolves the filters to tips under a snapshot read (refs are cached by generation),
///   streams the first `initial_limit` commits, lays them out (time-sliced) and returns a
///   handle. The WIP row of the session's worktree (when it has changes) and the stash rows are
///   placed directly above the commits they hang off.
/// - `rows` is synchronous and windowed (at most [`MAX_ROWS_WINDOW`] rows).
/// - `load_more` continues the walk (`skip` = commits streamed so far; tips are pinned by id, so
///   pages join into one walk); `All` loads the rest. Batches loaded before a cancellation stay
///   loaded and the handle stays usable.
/// - When refs, HEAD, stashes or the WIP state change (`repo.changed`), every current handle of
///   the session is replaced by a new one and `graph.replaced` is emitted: when only labels or
///   synthetic rows changed the new handle shares the walk; when the old tips are ancestors of
///   the new ones only the new commits are walked (`log <new> ^<old>`) and put on top of a copy
///   of the old rows; otherwise the walk is rebuilt with as many rows as before. The
///   replacement runs on the service's background tasks ([`run`](Self::run),
///   [`when_idle`](Self::when_idle)).
/// - At most `max_live_handles` (2) handles per session stay open: opening another closes the
///   oldest superseded one (else the oldest). `rows` on a closed handle is `Stale`.
pub struct CommitGraphService {
    /// `graph.replaced` and `graph.progress`.
    pub events: EventBus<GraphEvent>,
    inner: Arc<GraphInner>,
}

impl std::fmt::Debug for CommitGraphService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = lock(&self.inner.state);
        f.debug_struct("CommitGraphService")
            .field("handles", &st.handles.len())
            .field("sessions", &st.sessions.len())
            .finish_non_exhaustive()
    }
}

impl CommitGraphService {
    /// A service with `deps`.
    pub fn new(deps: CommitGraphServiceDeps) -> Self {
        let events = EventBus::new();
        let base = QueryServiceDeps {
            clock: Some(Arc::clone(&deps.clock)),
        };
        let inner = Arc::new(GraphInner {
            events: events.clone(),
            refs: deps
                .refs
                .unwrap_or_else(|| Arc::new(RefsService::new(base.clone()))),
            status: deps
                .status
                .unwrap_or_else(|| Arc::new(StatusService::new(base))),
            layout: deps.layout,
            maintenance: deps.maintenance,
            clock: deps.clock,
            decorator: RefDecorator::new(deps.decorations),
            max_live: deps.max_live_handles.unwrap_or(2).max(1),
            fast_path_max: deps.fast_path_max_commits.unwrap_or(5000),
            tasks: deps.tasks.unwrap_or_default(),
            state: Mutex::new(GraphState::default()),
        });
        Self { events, inner }
    }

    /// Opens a graph of `session`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for bad options; `UnknownRevision` when a tip vanished (e.g. `gc`
    /// raced the walk); engine errors; `Cancelled`/`Timeout` (nothing is kept).
    pub async fn open<S: StatusSession + 'static>(
        &self,
        session: &Arc<S>,
        opts: &GraphOpenOptions,
        o: &CallOptions,
    ) -> Result<GraphHandle> {
        let session: Arc<dyn StatusSession> = Arc::clone(session) as Arc<dyn StatusSession>;
        let inner = &self.inner;
        scoped(
            o,
            Some(&inner.clock),
            Priority::Interactive,
            |scope| async move {
                validate_open(opts)?;
                let probe = inner.probe(session.query(), opts.order, &scope).await?;
                let built = inner
                    .build(&session, opts, probe, Some(opts.initial_limit), &scope)
                    .await?;
                let rec = inner.register(built, None, None).ok_or_else(|| {
                    AppError::internal("a new graph handle could not be registered")
                })?;
                inner.progress(&rec);
                Ok(GraphInner::snapshot(&rec))
            },
        )
        .await
    }

    /// View rows `[from, to)` of a handle, clamped to its current length.
    ///
    /// # Errors
    ///
    /// `Stale` for a closed (or evicted) handle, `NotFound` for an id this service never
    /// issued, `InvalidArgument` for a reversed window or one larger than [`MAX_ROWS_WINDOW`]
    /// rows; `Internal` for an inconsistent store (a defect).
    pub fn rows(&self, handle: &str, from: usize, to: usize) -> Result<GraphRowsView> {
        let rec = self.inner.lookup(handle)?;
        if to < from {
            return Err(invalid_argument(
                "error.graph.rowsRange",
                "Invalid row window {from}..{to}.",
                &[("from", num(from)), ("to", num(to))],
            ));
        }
        if to - from > MAX_ROWS_WINDOW {
            return Err(invalid_argument(
                "error.graph.rowsWindow",
                "At most {max} rows can be read at once.",
                &[("max", num(MAX_ROWS_WINDOW))],
            ));
        }
        let null_oid = Oid::null(rec.init.session.query().info.object_format);
        let (f, t, built) = rec.view(|s, placement| {
            let total = view_length(s.laid_out, placement);
            let f = from.min(total);
            let t = to.min(total);
            let src = RowSource {
                store: &*s.store,
                lanes: s.lanes.as_deref(),
                labels: &rec.init.labels,
                placement,
                null_oid,
            };
            (f, t, build_rows(&src, f, t))
        });
        let (rows, authors) = built?;
        lock(&rec.state).window = Some((f, t));
        Ok(GraphRowsView {
            from: f,
            rows,
            authors,
        })
    }

    /// Loads `count` more commits (`All`: the rest of the history).
    ///
    /// # Errors
    ///
    /// `Stale`/`NotFound` (see [`rows`](Self::rows)), `InvalidArgument` for a count of 0,
    /// engine errors, `Cancelled`/`Timeout` (batches loaded before stay; the handle stays
    /// usable).
    pub async fn load_more(
        &self,
        handle: &str,
        count: GraphLoadCount,
        o: &CallOptions,
    ) -> Result<GraphLoadProgress> {
        let inner = &self.inner;
        scoped(
            o,
            Some(&inner.clock),
            Priority::Visible,
            |scope| async move {
                let rec = inner.lookup(handle)?;
                let limit = match count {
                    GraphLoadCount::All => None,
                    GraphLoadCount::Count(0) => {
                        return Err(invalid_argument(
                            "error.graph.loadCount",
                            "The number of commits must be positive.",
                            &[],
                        ));
                    }
                    GraphLoadCount::Count(n) => Some(n),
                };
                let session = rec.init.session.query();
                let model = &rec.init.model;
                let progress = || inner.progress(&rec);
                model
                    .run(
                        || {
                            model.load(
                                &*session.engine.graph,
                                &session.info,
                                limit,
                                &scope,
                                &progress,
                            )
                        },
                        &scope.cancel,
                    )
                    .await?;
                inner.progress(&rec);
                let snap = GraphInner::snapshot(&rec);
                Ok(GraphLoadProgress {
                    total: snap.total,
                    complete: snap.complete,
                })
            },
        )
        .await
    }

    /// A new handle with `filters` (and the old handle's other options), which replaces
    /// `handle`: the old one is closed once the new one is ready.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open); `Stale`/`NotFound` for `handle`.
    pub async fn set_filters(
        &self,
        handle: &str,
        filters: &GraphFilters,
        o: &CallOptions,
    ) -> Result<GraphHandle> {
        let inner = &self.inner;
        scoped(
            o,
            Some(&inner.clock),
            Priority::Interactive,
            |scope| async move {
                let old = inner.lookup(handle)?;
                let opts = GraphOpenOptions {
                    filters: filters.clone(),
                    ..old.init.opts.clone()
                };
                let probe = (old.init.model.order, old.init.model.commit_graph);
                let built = inner
                    .build(
                        &old.init.session,
                        &opts,
                        probe,
                        Some(opts.initial_limit),
                        &scope,
                    )
                    .await?;
                let rec = inner.register(built, Some(&old), None).ok_or_else(|| {
                    AppError::internal("a new graph handle could not be registered")
                })?;
                inner.close(&old.id);
                inner.progress(&rec);
                Ok(GraphInner::snapshot(&rec))
            },
        )
        .await
    }

    /// Closes a handle (idempotent; unknown ids are ignored). Later `rows` calls are `Stale`.
    pub fn close(&self, handle: &str) {
        self.inner.close(handle);
    }

    /// The current snapshot of an open handle (additive).
    ///
    /// # Errors
    ///
    /// `Stale`/`NotFound` (see [`rows`](Self::rows)).
    pub fn handle(&self, handle: &str) -> Result<GraphHandle> {
        let rec = self.inner.lookup(handle)?;
        Ok(GraphInner::snapshot(&rec))
    }

    /// Resolves when no handle replacement is running (additive; for hosts and tests); drives
    /// the replacements while it waits.
    pub async fn when_idle(&self) {
        let inner = Arc::clone(&self.inner);
        self.inner
            .tasks
            .drive_until(poll_fn(move |_| {
                if lock(&inner.state).sessions.iter().any(|e| e.running) {
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }))
            .await;
    }

    /// Drives the handle replacements until `cancel` is cancelled; what a host spawns (Rust
    /// addition).
    pub async fn run(&self, cancel: CancellationToken) {
        self.inner.tasks.run(cancel).await;
    }

    /// Closes every handle and stops listening to sessions (additive). Idempotent.
    pub fn dispose(&self) {
        let released = {
            let mut st = lock(&self.inner.state);
            let records: Vec<Arc<HandleRecord>> = st.handles.values().cloned().collect();
            let mut released = Released::default();
            for rec in records {
                close_record(&mut st, &rec, &mut released);
            }
            released
        };
        released.finish();
    }
}

impl GraphInner {
    // --- building ----------------------------------------------------------------------------

    async fn probe(
        &self,
        session: &QuerySession,
        order: GraphOpenOrder,
        o: &CallOptions,
    ) -> Result<Probe> {
        let r = self.maintenance.ensure(session, o).await;
        let present = match r {
            Ok(state) => state == CommitGraphState::Present,
            Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                return Err(e);
            }
            Err(e) => {
                tracing::warn!(
                    component = "CommitGraphService",
                    code = e.code().as_str(),
                    "commit-graph probe failed"
                );
                false
            }
        };
        let chosen = match (order, present) {
            (GraphOpenOrder::Topo, _) | (GraphOpenOrder::Auto, true) => GraphOrder::Topo,
            (GraphOpenOrder::Date, _) | (GraphOpenOrder::Auto, false) => GraphOrder::Date,
        };
        let presence = if present {
            CommitGraphPresence::Present
        } else {
            CommitGraphPresence::Absent
        };
        Ok((chosen, presence))
    }

    async fn resolve(
        &self,
        session: &QuerySession,
        filters: &GraphFilters,
        order: GraphOrder,
        o: &CallOptions,
    ) -> Result<Resolved> {
        let view = self.refs.list(session, o).await?;
        let refs: Vec<Ref> = view.all_refs().cloned().collect();
        let query = GraphQuery::from(resolve_graph_query(filters, &refs, &view.head, order, None));
        let visibility = RefVisibility::from_filters(filters, &refs, &view.head);
        let labels = self.decorator.decorate(&refs, &view.head, &visibility);
        Ok(Resolved {
            view,
            query,
            labels,
        })
    }

    async fn synthetic(
        &self,
        session: &dyn StatusSession,
        view: &RefsView,
        filters: &GraphFilters,
        o: &CallOptions,
    ) -> Result<Vec<SyntheticRow>> {
        let stashes = if filters.hide_stashes {
            Vec::new()
        } else {
            SyntheticRows::stashes(&view.stashes)
        };
        let info = &session.query().info;
        let Some(path) = info.worktree.as_ref().filter(|_| !info.is_bare) else {
            return Ok(stashes);
        };
        let status = match self.status.get(session, o).await {
            Ok(status) => status,
            Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                return Err(e);
            }
            Err(e) => {
                tracing::warn!(
                    component = "CommitGraphService",
                    code = e.code().as_str(),
                    "graph: status for the WIP row failed"
                );
                return Ok(stashes);
            }
        };
        let head = &status.head;
        let worktree = Worktree {
            path: path.clone(),
            head: head.oid.clone(),
            branch: head.ref_name.clone(),
            is_bare: false,
            is_detached: head.kind == HeadKind::Detached,
            locked: None,
            prunable: None,
            is_main: info.git_dir == info.common_dir,
        };
        let mut rows = SyntheticRows::wip(&[WorktreeStatus {
            worktree: &worktree,
            status: Some(&status),
        }]);
        rows.extend(stashes);
        Ok(rows)
    }

    async fn build(
        &self,
        session: &Arc<dyn StatusSession>,
        opts: &GraphOpenOptions,
        probe: Probe,
        limit: Option<u32>,
        o: &CallOptions,
    ) -> Result<HandleInit> {
        let core = session.query();
        let seen = core.generations.current();
        let resolved = self.resolve(core, &opts.filters, probe.0, o).await?;
        let model = self.new_model(core, &opts.layout, probe, resolved.query.clone(), limit);
        let nothing = || {};
        let (loaded, synthetic) = zip(
            model.load(&*core.engine.graph, &core.info, limit, o, &nothing),
            self.synthetic(&**session, &resolved.view, &opts.filters, o),
        )
        .await;
        loaded?;
        let synthetic = synthetic?;
        Ok(HandleInit {
            session: Arc::clone(session),
            model,
            opts: opts.clone(),
            refs_generation: resolved.view.generations.refs,
            seen,
            include: resolved.query.include,
            labels: resolved.labels,
            synthetic,
            head: resolved.view.head.clone(),
        })
    }

    fn new_model(
        &self,
        session: &QuerySession,
        layout: &LaneLayoutOptions,
        probe: Probe,
        query: GraphQuery,
        limit: Option<u32>,
    ) -> Arc<GraphModel> {
        let exhausted = query.include.is_empty();
        Arc::new(GraphModel::new(GraphModelInit {
            object_format: session.info.object_format,
            layout: Arc::clone(&self.layout),
            layout_options: layout.clone(),
            paging: Paging { query, streamed: 0 },
            order: probe.0,
            commit_graph: probe.1,
            exhausted,
            initial_capacity: limit.map(|l| usize::try_from(l).unwrap_or(usize::MAX).min(1 << 20)),
        }))
    }

    // --- handles -----------------------------------------------------------------------------

    /// Lists a built handle as live; `replaces` is the handle it supersedes (evicted first).
    /// With `only_if`, nothing is registered (`None`) when that session entry is gone or
    /// `replaces` was closed meanwhile.
    fn register(
        self: &Arc<Self>,
        init: HandleInit,
        replaces: Option<&Arc<HandleRecord>>,
        only_if: Option<u64>,
    ) -> Option<Arc<HandleRecord>> {
        let mut released = Released::default();
        let rec = {
            let mut st = lock(&self.state);
            if let Some(entry_id) = only_if
                && (st.entry_mut(entry_id).is_none() || replaces.is_some_and(|r| r.is_closed()))
            {
                return None;
            }
            let entry_id = self.entry_for(&mut st, init.session.query());
            st.issued += 1;
            let id = format!("{ID_PREFIX}{}", st.issued);
            let changed = init
                .session
                .query()
                .generations
                .changed_since(&init.seen, &REPLACING_AREAS);
            let rec = Arc::new(HandleRecord {
                id: id.clone(),
                init,
                state: Mutex::new(HandleMut::default()),
            });
            st.handles.insert(id.clone(), Arc::clone(&rec));
            if let Some(old) = replaces {
                lock(&old.state).superseded_by = Some(id);
            }
            let victims = {
                let entry = st.entry_mut(entry_id)?;
                entry.live.push(Arc::clone(&rec));
                let mut victims = Vec::new();
                let mut live: Vec<Arc<HandleRecord>> = entry.live.clone();
                while live.len() > self.max_live {
                    let others = live.iter().filter(|h| !Arc::ptr_eq(h, &rec));
                    let victim = others
                        .clone()
                        .find(|h| lock(&h.state).superseded_by.is_some())
                        .or_else(|| others.clone().next())
                        .cloned();
                    let Some(victim) = victim else {
                        break;
                    };
                    live.retain(|h| !Arc::ptr_eq(h, &victim));
                    victims.push(victim);
                }
                victims
            };
            for victim in victims {
                close_record(&mut st, &victim, &mut released);
            }
            // A change that arrived while the handle was being built (before it was live, or
            // before the session was subscribed) would otherwise never replace it.
            if changed && let Some(entry) = st.entry_mut(entry_id) {
                entry.dirty = true;
                self.kick(entry);
            }
            rec
        };
        released.finish();
        Some(rec)
    }

    /// The session entry of `session`, created (and subscribed to `repo.changed`) on first use.
    fn entry_for(self: &Arc<Self>, st: &mut GraphState, session: &QuerySession) -> u64 {
        let key = session_token(session);
        if let Some(entry) = st.sessions.iter().find(|e| e.key == key) {
            return entry.id;
        }
        st.next_entry += 1;
        let id = st.next_entry;
        let weak: Weak<Self> = Arc::downgrade(self);
        let subscription = session.events.on(move |e| {
            let RepoEvent::Changed(c) = e else {
                return;
            };
            if !c.areas.iter().any(|a| REPLACING_AREAS.contains(a)) {
                return;
            }
            if let Some(inner) = weak.upgrade() {
                let mut st = lock(&inner.state);
                if let Some(entry) = st.entry_mut(id) {
                    entry.dirty = true;
                    inner.kick(entry);
                }
            }
        });
        st.sessions.push(SessionEntry {
            id,
            key,
            live: Vec::new(),
            subscription: Some(subscription),
            controller: CancellationToken::new(),
            dirty: false,
            running: false,
        });
        id
    }

    fn close(&self, handle: &str) {
        let released = {
            let mut st = lock(&self.state);
            let mut released = Released::default();
            if let Some(rec) = st.handles.get(handle).cloned() {
                close_record(&mut st, &rec, &mut released);
            }
            released
        };
        released.finish();
    }

    fn lookup(&self, id: &str) -> Result<Arc<HandleRecord>> {
        let st = lock(&self.state);
        if let Some(rec) = st.handles.get(id) {
            return Ok(Arc::clone(rec));
        }
        let issued = id
            .strip_prefix(ID_PREFIX)
            .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n >= 1 && n <= st.issued);
        if issued {
            return Err(app_error(
                ErrorCode::Stale,
                "error.graph.handleClosed",
                "The graph view was closed or replaced.",
                &[],
            ));
        }
        Err(app_error(
            ErrorCode::NotFound,
            "error.graph.unknownHandle",
            "Unknown graph view.",
            &[],
        ))
    }

    fn snapshot(rec: &HandleRecord) -> GraphHandle {
        let (total, complete) =
            rec.view(|s, placement| (view_length(s.laid_out, placement), s.complete()));
        GraphHandle {
            id: rec.id.clone(),
            refs_generation: rec.init.refs_generation,
            total,
            complete,
            order: rec.init.model.order,
            commit_graph: rec.init.model.commit_graph,
        }
    }

    fn progress(&self, rec: &HandleRecord) {
        if rec.is_closed() {
            return;
        }
        let snap = GraphInner::snapshot(rec);
        self.events.emit(&GraphEvent::Progress {
            handle: rec.id.clone(),
            loaded: snap.total,
            complete: snap.complete,
        });
    }

    // --- replacement -------------------------------------------------------------------------

    /// Starts the replacement loop of `entry` unless it runs (called with the state locked).
    fn kick(self: &Arc<Self>, entry: &mut SessionEntry) {
        if entry.running {
            return;
        }
        entry.running = true;
        let inner = Arc::clone(self);
        let entry_id = entry.id;
        self.tasks.spawn(async move {
            let mut running = RunningGuard {
                inner: Arc::clone(&inner),
                entry_id,
                armed: true,
            };
            loop {
                let recs = {
                    let mut st = lock(&inner.state);
                    let Some(entry) = st.entry_mut(entry_id) else {
                        running.armed = false;
                        return;
                    };
                    if !entry.dirty {
                        entry.running = false;
                        running.armed = false;
                        return;
                    }
                    entry.dirty = false;
                    entry.live.clone()
                };
                for rec in recs {
                    let skip = {
                        let m = lock(&rec.state);
                        m.closed || m.superseded_by.is_some()
                    };
                    if !skip {
                        inner.replace(entry_id, &rec).await;
                    }
                }
            }
        });
    }

    async fn replace(self: &Arc<Self>, entry_id: u64, old: &Arc<HandleRecord>) {
        let Some(controller) = lock(&self.state)
            .entry_mut(entry_id)
            .map(|e| e.controller.clone())
        else {
            return;
        };
        let o = CallOptions {
            cancel: controller,
            priority: Some(Priority::Visible),
            ..CallOptions::default()
        };
        let session = Arc::clone(&old.init.session);
        let core = session.query();
        let seen = core.generations.current();
        let filters = &old.init.opts.filters;
        let resolved = match self.resolve(core, filters, old.init.model.order, &o).await {
            Ok(r) => r,
            Err(e) => return replace_failed(&e),
        };
        let synthetic = match self.synthetic(&*session, &resolved.view, filters, &o).await {
            Ok(s) => s,
            Err(e) => return replace_failed(&e),
        };
        let model = if resolved.query.include == old.init.include {
            if resolved.labels == old.init.labels && synthetic == old.init.synthetic {
                // Nothing the handle shows changed: keep it (its refs generation stays older).
                return;
            }
            Arc::clone(&old.init.model)
        } else {
            match self.fast_path(old, &resolved.query, &o).await {
                Err(e) => return replace_failed(&e),
                Ok(Some(model)) => model,
                Ok(None) => {
                    let prior = &old.init.model;
                    let limit = if prior.complete() {
                        None
                    } else {
                        let laid_out = u32::try_from(prior.laid_out()).unwrap_or(u32::MAX);
                        Some(old.init.opts.initial_limit.max(laid_out))
                    };
                    let model = self.new_model(
                        core,
                        &old.init.opts.layout,
                        (prior.order, prior.commit_graph),
                        resolved.query.clone(),
                        limit,
                    );
                    let nothing = || {};
                    if let Err(e) = model
                        .load(&*core.engine.graph, &core.info, limit, &o, &nothing)
                        .await
                    {
                        return replace_failed(&e);
                    }
                    model
                }
            }
        };
        let init = HandleInit {
            session: Arc::clone(&session),
            model,
            opts: old.init.opts.clone(),
            refs_generation: resolved.view.generations.refs,
            seen,
            include: resolved.query.include,
            labels: resolved.labels,
            synthetic,
            head: resolved.view.head.clone(),
        };
        // The UI closed the handle (or every handle) meanwhile: nothing to replace.
        let Some(rec) = self.register(init, Some(old), Some(entry_id)) else {
            return;
        };
        let anchor_map = Self::anchors(old, &rec);
        let new = GraphInner::snapshot(&rec);
        self.events.emit(&GraphEvent::Replaced {
            old: old.id.clone(),
            new,
            anchor_map,
        });
    }

    /// The fast path of a replacement: when every tip that disappeared is an ancestor of a new
    /// tip, walks only the new commits and puts them above a copy of the old rows. `None` when
    /// the fast path does not apply.
    async fn fast_path(
        &self,
        old: &HandleRecord,
        query: &GraphQuery,
        o: &CallOptions,
    ) -> Result<Option<Arc<GraphModel>>> {
        let core = old.init.session.query();
        let prior = &old.init.model;
        let old_tips: HashSet<&Revspec> = old.init.include.iter().collect();
        let new_tips: HashSet<&Revspec> = query.include.iter().collect();
        let added: Vec<Revspec> = query
            .include
            .iter()
            .filter(|t| !old_tips.contains(t))
            .cloned()
            .collect();
        let removed: Vec<&Revspec> = old
            .init
            .include
            .iter()
            .filter(|t| !new_tips.contains(t))
            .collect();
        let prior_order = prior.read(|s| s.paging.query.order);
        if added.is_empty()
            || old.init.include.is_empty()
            || removed.len() * added.len() > MAX_ANCESTRY_CHECKS
            || prior_order != query.order
        {
            return Ok(None);
        }
        for tip in removed {
            let mut reachable = false;
            for a in &added {
                if core.engine.log.is_ancestor(&core.info, tip, a, o).await? {
                    reachable = true;
                    break;
                }
            }
            if !reachable {
                return Ok(None);
            }
        }
        // New commits: everything reachable from the new tips but not from the old ones.
        let mut exclude = query.exclude.clone();
        exclude.extend(old.init.include.iter().cloned());
        let fresh_query = GraphQuery {
            include: added,
            exclude,
            limit: Some(u32::try_from(self.fast_path_max.saturating_add(1)).unwrap_or(u32::MAX)),
            ..query.clone()
        };
        let mut fresh = core.engine.graph.stream(&core.info, &fresh_query, o);
        let mut batches: Vec<ColumnarBatch> = Vec::new();
        let mut count = 0_usize;
        while let Some(batch) = fresh.next().await {
            count += batch.count;
            batches.push(batch);
            if count > self.fast_path_max {
                break;
            }
        }
        if count > self.fast_path_max {
            fresh.cancel();
            return Ok(None);
        }
        fresh.completion().await?;
        drop(fresh);

        prior
            .run(
                || async {
                    let (paging, exhausted, prior_store) =
                        prior.read(|s| (s.paging.clone(), s.exhausted, Arc::clone(&s.store)));
                    let model = GraphModel::new(GraphModelInit {
                        object_format: prior_store.object_format(),
                        layout: Arc::clone(&self.layout),
                        layout_options: prior.layout_options.clone(),
                        paging,
                        order: prior.order,
                        commit_graph: prior.commit_graph,
                        exhausted,
                        initial_capacity: Some(prior_store.len() + count),
                    });
                    for batch in &batches {
                        model.append(batch)?;
                    }
                    store_batches(&prior_store, &*self.clock, &o.cancel, |b| model.append(&b))
                        .await?;
                    drop(prior_store);
                    model.lay_out(o).await?;
                    Ok(Some(Arc::new(model)))
                },
                &o.cancel,
            )
            .await
    }

    fn anchors(old: &HandleRecord, rec: &HandleRecord) -> BTreeMap<Oid, usize> {
        let mut anchors: BTreeSet<Oid> = BTreeSet::new();
        let window = lock(&old.state).window;
        if let Some((from, to)) = window {
            old.view(|s, placement| {
                let limit = to.min(view_length(s.laid_out, placement));
                for v in from..limit {
                    if let LocatedRow::Store(row) = locate(placement, v)
                        && let Ok(oid) = s.store.oid_at(row)
                    {
                        anchors.insert(oid);
                    }
                }
            });
        }
        anchors.extend(old.init.labels.keys().cloned());
        if let Some(head) = &old.init.head.oid {
            anchors.insert(head.clone());
        }
        rec.view(|s, placement| {
            anchors
                .into_iter()
                .filter_map(|oid| {
                    let row = s.store.index_of(&oid).filter(|r| *r < s.laid_out)?;
                    Some((oid, view_of_store(placement, row)))
                })
                .collect()
        })
    }
}

/// Resets `running` of a replacement loop however it ends (a panicking replacement is a defect
/// that must not wedge `when_idle`).
struct RunningGuard {
    inner: Arc<GraphInner>,
    entry_id: u64,
    /// Cleared when the loop ended normally (it reset `running` itself, under the lock that
    /// also decided to stop, so a newer loop is never marked idle).
    armed: bool,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(entry) = lock(&self.inner.state).entry_mut(self.entry_id) {
            entry.running = false;
        }
    }
}

fn replace_failed(error: &AppError) {
    if error.code() == ErrorCode::Cancelled {
        return;
    }
    tracing::warn!(
        component = "CommitGraphService",
        code = error.code().as_str(),
        "graph replacement failed"
    );
}

/// Marks `rec` closed and forgets it; the last handle of a session also unsubscribes and
/// cancels the session's replacement (released by the caller outside the lock).
fn close_record(st: &mut GraphState, rec: &Arc<HandleRecord>, released: &mut Released) {
    {
        let mut m = lock(&rec.state);
        if m.closed {
            return;
        }
        m.closed = true;
    }
    st.handles.remove(&rec.id);
    let key = session_token(rec.init.session.query());
    let Some(pos) = st.sessions.iter().position(|e| e.key == key) else {
        return;
    };
    let Some(entry) = st.sessions.get_mut(pos) else {
        return;
    };
    entry.live.retain(|h| !Arc::ptr_eq(h, rec));
    if entry.live.is_empty() {
        let entry = st.sessions.remove(pos);
        released.subscriptions.extend(entry.subscription);
        released.controllers.push(entry.controller);
    }
}

fn validate_open(opts: &GraphOpenOptions) -> Result<()> {
    if opts.initial_limit < 1 {
        return Err(invalid_argument(
            "error.graph.initialLimit",
            "The initial number of commits must be a positive integer.",
            &[],
        ));
    }
    if opts.layout.max_lanes == Some(0) {
        return Err(invalid_argument(
            "error.graph.maxLanes",
            "The lane limit must be a positive integer.",
            &[],
        ));
    }
    Ok(())
}

//! The application store: the port of `apps/desktop/src/state/store.ts` (`AppStore`).
//!
//! The store holds the [`AppState`] of the window and implements every user action, as in TS. A
//! tab is either the in-memory demo repository (each change records a snapshot for Undo/Redo)
//! or a real repository, whose actions go through the [`GitBridge`] to the headless core and
//! come back as a fresh snapshot (Undo/Redo use the core's journal).
//!
//! - **State** is an `Arc<AppState>` behind a short-held `std::sync::Mutex`. [`AppStore::state`]
//!   returns the current `Arc` (TS `getState`): a consistent snapshot a view renders from
//!   without holding any lock. [`AppStore::update`] changes a copy-on-write clone
//!   (`Arc::make_mut`) and publishes it (TS `set`).
//! - **Change notification** is a kernel `EventBus`: [`AppStore::subscribe`] (TS `subscribe`)
//!   runs the listener after each published change, outside the lock, on the thread that made
//!   the change. GPUI views observe the store through `gitaverse_ui_theme::StoreHandle`.
//! - **Actions** are methods named after the TS members in snake case (`select_wip`,
//!   `set_stage`, `open_repository`). They take `&self`: the store keeps a `Weak` to itself
//!   (it is always built as an `Arc`) for the callbacks and futures it creates.
//! - **Async work.** TS methods that returned a promise return a `'static` `Send` future
//!   ([`BoxFuture`]) whose synchronous part (the TS code before the first `await`) has already
//!   run when the method returns: [`AppStore::open_repository`], [`AppStore::pick_repository`],
//!   [`AppStore::open_dropped`], [`AppStore::load_recents`], [`AppStore::start`],
//!   [`AppStore::refresh`], [`AppStore::load_diff`], [`AppStore::respond_credential`]. Await it
//!   or hand it to [`AppStore::spawn`]. Fire-and-forget work of the other actions (TS
//!   `void promise`) runs on the injected [`Spawner`]; timers come from the injected
//!   [`TimerSource`] (TS `Clock`). The store never blocks and never spawns anything else
//!   (rust-coding-standards.md §9).
//! - **Cancellation** (rust-coding-standards.md §15.4). Every bridge call carries a
//!   [`CallOptions`] whose token the store cancels when it is disposed. Loads that a newer one
//!   supersedes keep the token of their kind and cancel the previous one before starting: the
//!   diff of the selected file, the details of the selected commit and the churn of each
//!   repository (closing a tab cancels its churn; the backend cancels the rest of a closed
//!   session). Results of cancelled loads are dropped; stale results are also still dropped by
//!   key, as in TS. The sizes of commits near the view stop loading when the view moves on
//!   ([`AppStore::load_sizes`]).
//! - **Refreshes** (Rust addition). Each real repository keeps the changes not shown yet and
//!   the loads running. A `repo.changed` is loaded at once, without a debounce of the store's
//!   own (the core's scheduler already waits), or after the refresh or operation running. A
//!   background tab stays stale until shown, and a result older than the one applied is
//!   dropped. Snapshots carry the core's counters from before their reads, so an event they
//!   cover (an operation's own echo) loads nothing.
//! - **Safety net** (Rust addition). While the window has focus, the active repository is
//!   checked for changes the watcher missed when focus comes back and every 60 s (5 s while
//!   its live updates are degraded); the core's `repo.degraded` reasons are kept per
//!   repository for the status bar.
//! - **View hooks** ([`ViewHooks`], TS `registerView`) let actions scroll the graph, focus the
//!   commit search and write to the clipboard. They may be called on any thread.
//!
//! Locks: the state lock may be held while the store's internal lock is taken, never the
//! reverse; timer handles are dropped outside both.

mod actions;
mod analysis;
mod architecture;
mod architecture_curation;
mod architecture_export;
mod architecture_flows;
mod architecture_since;
mod branches;
mod changes;
mod folder_repos;
mod folders;
mod history;
mod layout;
mod live;
mod merged;
mod profile;
mod repos;
mod session;
mod sizes;
mod slice;
mod whats_new;
mod worktrees;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, EventBus, Release, TimerSource};

use self::repos::Loaded;
use crate::bridge::{
    BridgeError, BridgeEvent, BridgeResult, ChangedAreas, GitBridge, OpOutcome, OperationKind,
    RepoGenerations, RepoOp, RepoOperation,
};
use crate::state::{AppState, Callback, Operation, Selection, Tab, Toast, ToastKind, ToastOptions};

pub use self::analysis::{WIP_LOOKUP_MS, analysis_target, wip_probe};
pub use self::architecture::{ARCH_REFRESH_MS, ARCH_ZOOM_MAX, ARCH_ZOOM_MIN, ARCH_ZOOM_STEP};
pub use self::branches::{CheckoutMode, SequencerStep};
pub use self::layout::PaletteItem;
pub use self::live::{LIVE_POLL_DEGRADED_MS, LIVE_POLL_MS};
pub use self::slice::{initial_state, restore_snapshot, snapshot_of};

/// Runs a future to completion somewhere else: the embedder's executor (the same shape as
/// `gitaverse_api::Spawner` and `gitaverse_host`'s spawner, rust-coding-standards.md §14.8).
pub type Spawner = Arc<dyn Fn(BoxFuture<'static, ()>) + Send + Sync>;

/// Undo entries kept per tab (TS `HISTORY_LIMIT`).
pub const HISTORY_LIMIT: usize = 60;
/// How long an ordinary toast stays, in milliseconds (TS `TOAST_MS`).
pub const TOAST_MS: u64 = 5200;
/// Toasts shown at once (TS `MAX_TOASTS`).
pub const MAX_TOASTS: usize = 4;
/// Commits of the demo's simulated big history (TS `TOTAL_COMMITS`).
pub const TOTAL_COMMITS: usize = 48_213;
/// Commits added by "Load older" in a real repository (TS `LOAD_STEP`).
pub const LOAD_STEP: usize = 1000;
/// Commits whose size (churn) is loaded in the background, newest first (TS `CHURN_BUDGET`).
pub const CHURN_BUDGET: usize = 400;
/// Commits per churn request (TS `CHURN_CHUNK`).
pub const CHURN_CHUNK: usize = 40;
/// Tick of the simulated progress of demo operations and the demo clone, in milliseconds.
const PROGRESS_TICK_MS: u64 = 80;

/// What the store needs from its embedder (TS constructor arguments `clock`, `bridge`).
#[derive(Clone)]
pub struct StoreDeps {
    /// Time and timers (TS `Clock`; a manual clock in tests). `now()` is read as the wall
    /// clock, milliseconds since the Unix epoch (new demo commits get it as their time), so
    /// pass a `ClockPort` (`gitaverse_adapter_os::SystemClock`, or `gitaverse_testing::FakeClock`
    /// in tests).
    pub clock: Arc<dyn TimerSource>,
    /// The real-repository backend; `None` runs the demo only (TS: no `window.gitaverse`).
    pub bridge: Option<Arc<dyn GitBridge>>,
    /// Where the store's async work runs.
    pub spawn: Spawner,
}

impl std::fmt::Debug for StoreDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreDeps")
            .field("bridge", &self.bridge.is_some())
            .finish_non_exhaustive()
    }
}

/// A published state change (the payload of [`AppStore::subscribe`] listeners is empty, as in
/// TS: listeners read [`AppStore::state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreChanged;

/// Scrolls the graph to the row of a commit or of the working changes.
pub type ScrollHook = Arc<dyn Fn(&Selection) + Send + Sync>;
/// A hook without arguments.
pub type ActionHook = Arc<dyn Fn() + Send + Sync>;
/// Writes text to the clipboard.
pub type ClipboardHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Hooks the views register so actions can scroll, focus or copy (TS `ViewHooks`). Hooks may
/// be called on any thread (an action finishing on the background executor), so a GPUI view
/// forwards them to its foreground task.
#[derive(Clone, Default)]
pub struct ViewHooks {
    /// Brings a row of the graph into view (TS `scrollTo`).
    pub scroll_to: Option<ScrollHook>,
    /// Focuses the commit search (TS `focusSearch`).
    pub focus_search: Option<ActionHook>,
    /// Writes text to the clipboard (TS `navigator.clipboard.writeText` in `copyText` and
    /// `copySha`).
    pub copy_text: Option<ClipboardHook>,
}

impl std::fmt::Debug for ViewHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewHooks")
            .field("scroll_to", &self.scroll_to.is_some())
            .field("focus_search", &self.focus_search.is_some())
            .field("copy_text", &self.copy_text.is_some())
            .finish()
    }
}

/// The active tab's real repository (TS `real()`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RealRepo {
    /// The core's session id.
    pub repo_id: String,
    /// Absolute path.
    pub path: String,
}

/// A repeating timer of the store (TS `opTimer`, `cloneTimer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Op,
    Clone,
}

struct Interval {
    generation: u64,
    release: Option<Release>,
}

/// The store's private state (TS private fields), behind its own lock.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of the store's timers, polls and session saves"
)]
struct Inner {
    op_timer: Option<Interval>,
    clone_timer: Option<Interval>,
    /// One-shot timers by id, kept until they fire (dropping one cancels it).
    timers: HashMap<u64, Release>,
    view: (u64, ViewHooks),
    /// The last computed history ([`AppStore::history`]).
    history: Option<history::HistoryMemo>,
    /// Saved state of the tabs that are not active, by tab id.
    slices: HashMap<String, slice::Slice>,
    /// Snapshot bookkeeping of each real repository: changes not shown yet (a background tab's
    /// make it stale), loads running, the newest snapshot applied.
    refreshes: HashMap<String, RepoRefresh>,
    churn_asked: HashMap<String, HashSet<String>>,
    /// The running churn load of each repository.
    churn_loads: HashMap<String, ChurnLoad>,
    /// The commits whose size was asked for because they were near the view, by repository. They
    /// do not count for [`CHURN_BUDGET`].
    sizes_asked: HashMap<String, HashSet<String>>,
    /// The running load of sizes near the view.
    sizes: Option<sizes::NearSizes>,
    /// Cancelled by [`AppStore::dispose`]: the token of every bridge call that no newer call
    /// supersedes.
    root: CancellationToken,
    /// The token of the latest diff load.
    diff_token: Option<CancellationToken>,
    /// The token of the latest commit-details load.
    details_token: Option<CancellationToken>,
    /// The token of the latest load of the working copy's line counts.
    wip_stats_token: Option<CancellationToken>,
    /// The token of the latest analysis plan being prepared.
    analysis_prepare_token: Option<CancellationToken>,
    /// The token of the running analysis (Cancel cancels it).
    analysis_run_token: Option<CancellationToken>,
    /// The token of the latest cached-analysis lookup.
    analysis_cached_token: Option<CancellationToken>,
    /// Counts the debounced working-copy lookups: only the latest runs.
    analysis_wip_lookup: u64,
    /// Bumped when a profile save starts and when it succeeds: a profile load that started
    /// before (and may have read the profile before the save) drops its answer.
    profile_generation: u64,
    bridge_subscription: Option<Release>,
    /// The window has focus ([`AppStore::set_window_active`]): the safety-net poll runs.
    window_active: bool,
    /// The armed safety-net poll.
    live_poll: Option<live::LivePoll>,
    /// A safety-net check is running.
    checking: bool,
    disposed: bool,
    /// Where the saved session stands (Rust addition, F-020).
    session: session::SessionPhase,
    /// Whether the session is restored and saved.
    session_options: crate::session::SessionOptions,
    /// The session saved last (or restored): a capture equal to it writes nothing.
    last_saved: Option<crate::session::SessionState>,
    /// A save timer is armed.
    save_armed: bool,
    /// The armed save timer (dropping it cancels it).
    save_timer: Option<Release>,
    /// A save is running.
    saving: bool,
    /// Something changed while a save ran: save again when it ends.
    save_again: bool,
    /// What each Imagination tab shows, by tab id (restored, then as the window reports it).
    tab_views: HashMap<String, crate::session::ImaginationTabState>,
    /// The window's bounds as the window reports them.
    window_geometry: Option<crate::session::WindowGeometry>,
    /// The desktop applied the saved layout before the window opened.
    layout_preloaded: bool,
    /// The restore running.
    restore: Option<session::RestoreRun>,
    /// Restored background repository tabs whose diff and line counts load when first shown.
    restored_unshown: HashSet<String>,
    /// Saves the session after each published change.
    session_listener: Option<Release>,
    /// The release notes built into this binary and the build (Rust addition, F-148).
    release_notes: Option<(
        Arc<crate::whats_new::ReleaseNotes>,
        crate::whats_new::BuildInfo,
    )>,
    /// "What's new" is checked and recorded automatically (a bridge, the session not off).
    whats_new_enabled: bool,
    /// The dialog of an update waiting for the open overlay to close, with its record.
    whats_new_pending: Option<(
        Arc<crate::whats_new::WhatsNewView>,
        crate::whats_new::SeenNotes,
    )>,
    /// The record written when the open dialog closes (none when the palette opened it).
    whats_new_record: Option<crate::whats_new::SeenNotes>,
    /// The record last read or written (the palette reopens its last shown entries).
    whats_new_seen: Option<crate::whats_new::SeenNotes>,
    /// Watches the store while the dialog is open or waiting: sends a replaced dialog back to
    /// waiting and opens the waiting one once no overlay is open.
    whats_new_listener: Option<Release>,
    /// The running scan of each folder tab's folder, by folder path (Rust addition, F-195): one
    /// token per folder, so a scan never cancels another folder's.
    folder_scans: HashMap<String, CancellationToken>,
    /// The summary loads of each folder tab's repositories, by folder path.
    folder_summaries: HashMap<String, folder_repos::SummaryLoad>,
    /// The bulk open running ("Open all" in a folder home): its own queue and failures, apart
    /// from a session restore.
    bulk_open: folder_repos::BulkOpen,
    arch: architecture::ArchInner,
    /// The running read of each repository's worktrees, by repository id (Rust addition,
    /// F-066): it stops when the tab closes.
    worktree_loads: HashMap<String, worktrees::WorktreeLoad>,
    /// The running count of the changes in each repository's worktrees, by repository id: a list
    /// that is read again only adds to it.
    worktree_counts: HashMap<String, worktrees::WorktreeCount>,
    /// The repositories in background tabs whose worktrees changed: read again when shown.
    worktrees_stale: HashSet<String>,
}

impl Inner {
    fn slot(&mut self, slot: Slot) -> &mut Option<Interval> {
        match slot {
            Slot::Op => &mut self.op_timer,
            Slot::Clone => &mut self.clone_timer,
        }
    }

    fn load_slot(&mut self, kind: Load) -> &mut Option<CancellationToken> {
        match kind {
            Load::Diff => &mut self.diff_token,
            Load::Details => &mut self.details_token,
            Load::WipStats => &mut self.wip_stats_token,
            Load::AnalysisPrepare => &mut self.analysis_prepare_token,
            Load::AnalysisRun => &mut self.analysis_run_token,
            Load::AnalysisCached => &mut self.analysis_cached_token,
        }
    }
}

/// A load a newer one of the same kind supersedes (rust-coding-standards.md §15.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    /// The diff of the selected file (TS `loadDiff`).
    Diff,
    /// The details of the selected commit (TS `loadDetails`).
    Details,
    /// The working copy's line counts (Rust addition: the changed-files trees).
    WipStats,
    /// An analysis plan (Rust addition, ADR-0007).
    AnalysisPrepare,
    /// The running analysis.
    AnalysisRun,
    /// A cached analysis lookup.
    AnalysisCached,
}

/// Snapshot bookkeeping of one real repository (Rust addition: TS debounced every change by
/// 250 ms behind one flag for all tabs and dropped the refresh while an operation ran).
///
/// Sequence numbers come from the store's counter: a load asked for after a change arrived
/// shows it, and a result older than the one applied is dropped.
#[derive(Debug, Default)]
struct RepoRefresh {
    /// A change no applied snapshot shows yet.
    pending: Option<PendingChange>,
    /// Snapshot loads of the repository running: background refreshes and operations.
    running: usize,
    /// The order of the newest snapshot applied.
    applied: u64,
    /// The core's counters the newest snapshot applied started at: changes they cover are
    /// echoes (the operation's own `repo.changed`).
    covered: Option<RepoGenerations>,
    /// Background refreshes failed in a row; the first failure is retried silently.
    failures: u8,
}

/// Changes reported but not shown yet, merged.
#[derive(Debug, Clone, Copy)]
struct PendingChange {
    /// The sequence number when the latest one arrived.
    seq: u64,
    /// The largest counters they reported; `None` when one did not report them.
    generations: Option<RepoGenerations>,
    /// Every area they changed: a change of the working copy alone loads only its status.
    areas: ChangedAreas,
}

/// A running churn load of one repository (TS `loadChurn`).
struct ChurnLoad {
    token: CancellationToken,
    /// The commits of the chunk being loaded: marked as asked, so a load that supersedes this
    /// one asks for them again.
    in_flight: Vec<String>,
}

/// What a failed operation does instead of the error toast (TS `RunOptions.onFail`).
type FailHandler = Box<dyn FnOnce(&AppStore, BridgeError) + Send>;
/// The body of a repeating timer.
type Tick = Arc<dyn Fn(&AppStore) + Send + Sync>;
/// What runs when a simulated operation completes.
type Done = Box<dyn FnOnce(&AppStore) + Send>;

/// What [`AppStore::run`] shows around a repository operation (TS `RunOptions`).
struct RunOptions {
    /// Status-bar text while it runs.
    progress: String,
    /// Toast on success (none when `None`).
    done: Option<String>,
    icon: Option<&'static str>,
    /// The success toast offers Undo.
    undoable: bool,
    on_fail: Option<FailHandler>,
}

impl RunOptions {
    fn new(progress: impl Into<String>) -> Self {
        Self {
            progress: progress.into(),
            done: None,
            icon: None,
            undoable: false,
            on_fail: None,
        }
    }

    fn done(mut self, done: impl Into<String>) -> Self {
        self.done = Some(done.into());
        self
    }

    fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    fn undoable(mut self) -> Self {
        self.undoable = true;
        self
    }
}

/// A ready future, for the paths of an async action that end before any `await`.
fn ready<T: Send + 'static>(value: T) -> BoxFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

/// The application store (TS `AppStore`). Shared as `Arc<AppStore>`; `Send + Sync`.
pub struct AppStore {
    me: Weak<AppStore>,
    state: Mutex<Arc<AppState>>,
    changed: EventBus<StoreChanged>,
    deps: StoreDeps,
    inner: Mutex<Inner>,
    seq: AtomicU64,
}

impl std::fmt::Debug for AppStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStore")
            .field("deps", &self.deps)
            .finish_non_exhaustive()
    }
}

impl AppStore {
    /// A store in its initial state (TS `new AppStore(clock, {}, bridge)`): the demo
    /// repository without a bridge, the start screen with one ([`initial_state`]).
    pub fn new(deps: StoreDeps) -> Arc<Self> {
        let state = initial_state(deps.bridge.is_some());
        Self::with_state(state, deps)
    }

    /// A store over `state` (TS `new AppStore(clock, initial, bridge)` with the initial state
    /// already merged). With a bridge, the store subscribes to its events (repository changed
    /// on disk, credential prompts, progress) until [`dispose`](Self::dispose) or drop.
    pub fn with_state(state: AppState, deps: StoreDeps) -> Arc<Self> {
        let store = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            state: Mutex::new(Arc::new(state)),
            changed: EventBus::new(),
            deps,
            inner: Mutex::new(Inner::default()),
            seq: AtomicU64::new(0),
        });
        if let Some(bridge) = store.deps.bridge.clone() {
            let me = Arc::downgrade(&store);
            let subscription = bridge.subscribe(Box::new(move |event| {
                if let Some(store) = me.upgrade() {
                    store.on_bridge_event(event);
                }
            }));
            store.inner().bridge_subscription = Some(subscription);
        }
        store
    }

    // ------------------------------------------------------------------ store plumbing

    /// The current state (TS `getState`): a snapshot that later changes do not touch.
    pub fn state(&self) -> Arc<AppState> {
        Arc::clone(&self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Changes the state (TS `set`): `f` edits a copy and returns whether it changed anything
    /// (TS: an updater returning `null` changes nothing; edits made before returning `false`
    /// are discarded). Listeners run after the new state is published and the lock is
    /// released, so they may call back into the store. `f` must not call the store.
    pub fn update(&self, f: impl FnOnce(&mut AppState) -> bool) -> bool {
        let changed = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut next = Arc::clone(&guard);
            let changed = f(Arc::make_mut(&mut next));
            if changed {
                *guard = next;
            }
            changed
        };
        if changed {
            self.changed.emit(&StoreChanged);
        }
        changed
    }

    /// Calls `listener` after every change (TS `subscribe`); dropping the guard unsubscribes.
    pub fn subscribe(&self, listener: impl Fn() + Send + Sync + 'static) -> Release {
        self.changed.on(move |_| listener())
    }

    /// True when a real-repository backend is present (TS `hasBridge`).
    pub fn has_bridge(&self) -> bool {
        self.deps.bridge.is_some()
    }

    /// Runs `future` on the store's spawner and drops its output (TS `void promise`).
    pub fn spawn<T: 'static>(&self, future: impl Future<Output = T> + Send + 'static) {
        (self.deps.spawn)(Box::pin(async move {
            future.await;
        }));
    }

    /// Stops the store's timers and bridge subscription and removes every listener (TS
    /// `dispose`). The store keeps working for direct calls but notifies nobody.
    ///
    /// It also cancels the store's bridge calls still running (rust-coding-standards.md §15.4);
    /// bridge calls made afterwards start cancelled.
    pub fn dispose(&self) {
        let (dropped, tokens) = {
            let mut inner = self.inner();
            inner.disposed = true;
            let mut tokens = vec![inner.root.clone()];
            tokens.extend(inner.diff_token.take());
            tokens.extend(inner.details_token.take());
            tokens.extend(inner.wip_stats_token.take());
            tokens.extend(inner.churn_loads.drain().map(|(_, l)| l.token));
            tokens.extend(inner.take_sizes_token());
            tokens.extend(Self::take_folder_tokens(&mut inner));
            tokens.extend(inner.arch.take_tokens());
            tokens.extend(inner.worktree_loads.drain().map(|(_, l)| l.token));
            tokens.extend(inner.worktree_counts.drain().map(|(_, c)| c.token));
            (
                (
                    inner.op_timer.take(),
                    inner.clone_timer.take(),
                    inner.live_poll.take(),
                    std::mem::take(&mut inner.timers),
                    inner.bridge_subscription.take(),
                    inner.save_timer.take(),
                    inner.session_listener.take(),
                    inner.whats_new_listener.take(),
                    inner.arch.take_timers(),
                ),
                tokens,
            )
        };
        drop(dropped);
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        for token in tokens {
            token.cancel();
        }
        self.changed.clear();
    }

    /// The options of a bridge call no newer call supersedes: cancelled by
    /// [`dispose`](Self::dispose).
    fn call_options(&self) -> CallOptions {
        CallOptions::with_cancel(self.inner().root.clone())
    }

    /// Cancels the running load of `kind`, if any.
    fn cancel_load(&self, kind: Load) {
        let previous = self.inner().load_slot(kind).take();
        if let Some(previous) = previous {
            previous.cancel();
        }
    }

    /// The options of a load of `kind`: a fresh token that replaces (and cancels) the one of the
    /// previous load of that kind. Already cancelled after [`dispose`](Self::dispose).
    fn superseding(&self, kind: Load) -> CallOptions {
        let token = CancellationToken::new();
        let (previous, disposed) = {
            let mut inner = self.inner();
            if inner.disposed {
                (None, true)
            } else {
                (inner.load_slot(kind).replace(token.clone()), false)
            }
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(previous) = previous {
            previous.cancel();
        }
        if disposed {
            token.cancel();
        }
        CallOptions::with_cancel(token)
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`update`](Self::update) with the store's private state; the state lock is taken first.
    fn update_with_inner(&self, f: impl FnOnce(&mut AppState, &mut Inner) -> bool) -> bool {
        self.update(|s| {
            let mut inner = self.inner();
            f(s, &mut inner)
        })
    }

    /// Sets a field (TS `set(patch)`): always publishes.
    fn set(&self, f: impl FnOnce(&mut AppState)) {
        self.update(|s| {
            f(s);
            true
        });
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The clock's time in milliseconds since the Unix epoch (TS `clock.now()`).
    pub fn now_ms(&self) -> i64 {
        i64::try_from(self.deps.clock.now().as_millis()).unwrap_or(i64::MAX)
    }

    /// A fresh demo commit id (TS `newId`): `n` + time and sequence in base 36.
    fn new_id(&self) -> String {
        let seq = self.next_seq();
        format!(
            "n{}{}",
            base36(u64::try_from(self.now_ms()).unwrap_or(0)),
            base36(seq)
        )
    }

    /// A closure over this store for state callbacks (toast buttons, confirmations, palette
    /// items); it does nothing once the store is gone.
    fn callback(&self, f: impl Fn(&AppStore) + Send + Sync + 'static) -> Callback {
        let me = self.me.clone();
        Callback::new(move || {
            if let Some(store) = me.upgrade() {
                f(&store);
            }
        })
    }

    // ------------------------------------------------------------------ timers

    /// Runs `f` once after `ms` (TS `clock.setTimeout`); the store keeps the timer until it
    /// fires.
    fn after(&self, ms: u64, f: impl FnOnce(&AppStore) + Send + 'static) {
        let id = self.next_seq();
        let me = self.me.clone();
        let release = self.deps.clock.set_timeout(
            Duration::from_millis(ms),
            Box::new(move || {
                let Some(store) = me.upgrade() else {
                    return;
                };
                let fired = store.inner().timers.remove(&id);
                drop(fired);
                f(&store);
            }),
        );
        let replaced = {
            let mut inner = self.inner();
            if inner.disposed {
                Some(release)
            } else {
                inner.timers.insert(id, release)
            }
        };
        drop(replaced);
    }

    /// Starts a repeating timer in `slot`, replacing the one there (TS `setInterval`).
    fn start_interval(&self, slot: Slot, tick: &Tick) {
        let generation = self.next_seq();
        let old = {
            let mut inner = self.inner();
            if inner.disposed {
                return;
            }
            inner.slot(slot).replace(Interval {
                generation,
                release: None,
            })
        };
        drop(old);
        self.arm_interval(slot, generation, tick);
    }

    fn arm_interval(&self, slot: Slot, generation: u64, tick: &Tick) {
        let me = self.me.clone();
        let next = Arc::clone(tick);
        let release = self.deps.clock.set_timeout(
            Duration::from_millis(PROGRESS_TICK_MS),
            Box::new(move || {
                let Some(store) = me.upgrade() else {
                    return;
                };
                let live = store
                    .inner()
                    .slot(slot)
                    .as_ref()
                    .is_some_and(|i| i.generation == generation);
                if !live {
                    return;
                }
                // Re-arm first, as TS schedules the next run before calling the function, so
                // the tick can stop the interval.
                store.arm_interval(slot, generation, &next);
                next(&store);
            }),
        );
        let stale = {
            let mut inner = self.inner();
            match inner.slot(slot) {
                Some(interval) if interval.generation == generation => {
                    interval.release.replace(release)
                }
                _ => Some(release),
            }
        };
        drop(stale);
    }

    /// Stops the repeating timer in `slot` (TS `clearInterval`).
    fn clear_interval(&self, slot: Slot) {
        let old = self.inner().slot(slot).take();
        drop(old);
    }

    // ------------------------------------------------------------------ demo history

    /// Applies a demo repository change and records it for Undo (TS `mut`). `f` returns
    /// `false` to change nothing.
    fn mutate(&self, label: &str, f: impl FnOnce(&mut AppState) -> bool) -> bool {
        self.update(|s| {
            let entry = crate::state::HistoryEntry {
                label: label.to_owned(),
                snap: Some(Box::new(snapshot_of(s))),
            };
            if !f(s) {
                return false;
            }
            s.hist.push(entry);
            if s.hist.len() > HISTORY_LIMIT {
                let excess = s.hist.len() - HISTORY_LIMIT;
                s.hist.drain(..excess);
            }
            s.fut.clear();
            true
        })
    }

    // ------------------------------------------------------------------ toasts

    /// Shows a toast (TS `toast`). Ordinary toasts leave after `o.ms` (default [`TOAST_MS`]);
    /// errors stay until closed. At most [`MAX_TOASTS`] are kept, the oldest go first.
    pub fn toast(&self, msg: impl Into<String>, o: ToastOptions) {
        let id = format!("t{}", self.next_seq());
        let error = o.kind == Some(ToastKind::Error);
        let ms = o.ms.unwrap_or(TOAST_MS);
        let toast = Toast {
            id: id.clone(),
            msg: msg.into(),
            icon: o.icon,
            kind: o.kind,
            undo: o.undo,
            fix: o.fix,
            actions: o.actions,
        };
        self.set(|s| {
            s.toasts.push(toast);
            if s.toasts.len() > MAX_TOASTS {
                let excess = s.toasts.len() - MAX_TOASTS;
                s.toasts.drain(..excess);
            }
        });
        if !error {
            self.after(ms, move |store| store.dismiss_toast(&id));
        }
    }

    /// Removes a toast (TS `dismissToast`).
    pub fn dismiss_toast(&self, id: &str) {
        self.update(|s| {
            let before = s.toasts.len();
            s.toasts.retain(|t| t.id != id);
            s.toasts.len() != before
        });
    }

    /// An error toast (TS private `error`).
    fn error(&self, message: impl Into<String>, o: ToastOptions) {
        self.toast(
            message,
            ToastOptions {
                kind: Some(ToastKind::Error),
                icon: o.icon.or_else(|| Some("error".to_owned())),
                ..o
            },
        );
    }

    fn info(&self, message: impl Into<String>) {
        self.toast(message, ToastOptions::default());
    }

    // ------------------------------------------------------------------ simulated operations

    /// A simulated long-running demo operation with progress in the status bar (TS `runOp`).
    fn run_op(&self, label: String, ms: u64, done: impl FnOnce(&AppStore) + Send + 'static) {
        self.clear_interval(Slot::Op);
        let t0 = self.now_ms();
        let first = label.clone();
        self.set(|s| {
            s.op = Some(Operation {
                label: first,
                pct: 0,
            });
        });
        let done: Mutex<Option<Done>> = Mutex::new(Some(Box::new(done)));
        self.start_interval(
            Slot::Op,
            &(Arc::new(move |store: &AppStore| {
                let p = percent(store.now_ms() - t0, ms);
                if p >= 100 {
                    store.clear_interval(Slot::Op);
                    store.set(|s| s.op = None);
                    let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
                    if let Some(done) = done {
                        done(store);
                    }
                } else {
                    let label = label.clone();
                    store.set(|s| s.op = Some(Operation { label, pct: p }));
                }
            }) as Tick),
        );
    }

    /// Cancels the running demo operation (TS `cancelOp`); real operations cannot be
    /// cancelled from the status bar.
    pub fn cancel_op(&self) {
        if self.real().is_some() {
            return;
        }
        self.clear_interval(Slot::Op);
        self.set(|s| s.op = None);
        self.toast(
            "Operation cancelled — nothing changed",
            ToastOptions::with_icon("block"),
        );
    }

    // ------------------------------------------------------------------ view hooks

    /// Lets the views receive scroll, focus and clipboard requests (TS `registerView`);
    /// dropping the guard unregisters them, unless other hooks were registered since.
    pub fn register_view(&self, hooks: ViewHooks) -> Release {
        let id = self.next_seq();
        let old = std::mem::replace(&mut self.inner().view, (id, hooks));
        drop(old);
        let me = self.me.clone();
        Release::new(move || {
            if let Some(store) = me.upgrade() {
                let old = {
                    let mut inner = store.inner();
                    (inner.view.0 == id).then(|| std::mem::take(&mut inner.view))
                };
                drop(old);
            }
        })
    }

    /// Focuses the commit search (TS `focusSearch`).
    pub fn focus_search(&self) {
        let hook = self.inner().view.1.focus_search.clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn scroll_to(&self, target: &Selection) {
        let hook = self.inner().view.1.scroll_to.clone();
        if let Some(hook) = hook {
            hook(target);
        }
    }

    fn write_clipboard(&self, text: &str) {
        let hook = self.inner().view.1.copy_text.clone();
        if let Some(hook) = hook {
            hook(text);
        }
    }

    // ------------------------------------------------------------------ tabs and real repositories

    /// The active tab (TS `activeTab`).
    pub fn active_tab(&self) -> Option<Tab> {
        self.state().active_tab().cloned()
    }

    /// The active tab's real repository; `None` for the demo, start and loading tabs (TS
    /// `real`).
    pub fn real(&self) -> Option<RealRepo> {
        self.deps.bridge.as_ref()?;
        let s = self.state();
        let t = s.active_tab()?;
        Some(RealRepo {
            repo_id: t.repo_id.clone()?,
            path: t.path.clone()?,
        })
    }

    /// The real-repository backend, when the window has one (Rust addition: the window hands
    /// it to Imagination's history of a repository's drawings).
    pub fn bridge(&self) -> Option<Arc<dyn GitBridge>> {
        self.deps.bridge.clone()
    }

    fn real_bridge(&self) -> Option<(RealRepo, Arc<dyn GitBridge>)> {
        let real = self.real()?;
        Some((real, Arc::clone(self.deps.bridge.as_ref()?)))
    }

    fn not_connected(&self, what: &str) {
        self.toast(
            format!("{what} isn't connected to real repositories yet."),
            ToastOptions::with_icon("construction"),
        );
    }

    fn on_bridge_event(&self, event: &BridgeEvent) {
        match event {
            BridgeEvent::Changed {
                repo_id,
                generations,
                areas,
            } => {
                self.repo_changed(repo_id, *generations, *areas);
                self.worktrees_changed(repo_id, *areas);
                self.folder_repo_changed(repo_id);
                self.architecture_repo_changed(repo_id, *areas);
            }
            BridgeEvent::Degraded { repo_id, reason } => self.repo_degraded(repo_id, reason),
            BridgeEvent::Credential(prompt) => {
                let prompt = prompt.clone();
                self.set(|s| {
                    s.credential = Some(prompt);
                    s.modal = Some(crate::state::Modal::Credential);
                });
            }
            BridgeEvent::AnalysisProgress {
                repo_id,
                plan_id,
                phase,
            } => self.analysis_progress(repo_id, plan_id, *phase),
            BridgeEvent::AnalysisCacheOffer { .. } => self.analysis_cache_offered(),
            BridgeEvent::ProfileChanged => self.spawn(self.load_profile()),
            BridgeEvent::FolderScanProgress {
                scan_id,
                directories,
                found,
            } => self.folder_scan_progress(scan_id, *directories, found),
            BridgeEvent::ArchitectureProgress { root, phase, files } => {
                self.architecture_progress(root, *phase, *files);
            }
            BridgeEvent::ArchitectureFlowsProgress { plan_id, phase } => {
                self.architecture_flows_progress(plan_id, *phase);
            }
            BridgeEvent::Progress {
                repo_id,
                label,
                pct,
            } => {
                self.update(|s| {
                    let active = s
                        .active_tab()
                        .and_then(|t| t.repo_id.as_deref())
                        .is_some_and(|r| r == repo_id);
                    let Some(op) = s.op.as_mut().filter(|_| active) else {
                        return false;
                    };
                    if !label.is_empty() {
                        op.label.clone_from(label);
                    }
                    op.pct = *pct;
                    true
                });
            }
        }
    }

    /// Runs a repository operation through the core and shows the result (TS private `run`).
    /// The status bar shows `o.progress` until the core answers; then the snapshot is applied
    /// and the outcome toasted. Resolves to `None` when nothing ran or the operation failed.
    fn run(&self, op: RepoOp, o: RunOptions) -> BoxFuture<'static, Option<OpOutcome>> {
        match self.real() {
            Some(real) => self.run_in(real.repo_id, op, o),
            None => ready(None),
        }
    }

    /// [`run`](Self::run) in the open repository `repo_id`, whichever tab is in front.
    fn run_in(
        &self,
        repo_id: String,
        op: RepoOp,
        o: RunOptions,
    ) -> BoxFuture<'static, Option<OpOutcome>> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(None);
        };
        let label = o.progress.clone();
        let before = self.stopped_on(&repo_id);
        self.set(|s| s.op = Some(Operation { label, pct: -1 }));
        // The operation's snapshot is the refresh: changes meanwhile wait for it.
        let asked = self.begin_load(&repo_id);
        let worktrees = op.touches_worktrees();
        let pending = bridge.run(repo_id.clone(), op, self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let mut result = pending.await;
            if let Err(e) = &mut result {
                let removed = me.upgrade()?.notice_removed(&repo_id);
                if removed.await {
                    let list = me.upgrade()?.state().worktrees.get(&repo_id).cloned();
                    if let Some(w) = list.and_then(|l| l.removed.clone()) {
                        e.message = w.removed_words();
                    }
                }
            }
            let store = me.upgrade()?;
            let outcome = store.finish_run(&repo_id, asked, before, result, o);
            if worktrees {
                // Also when it failed: git may have stopped half way.
                store.load_worktrees(&repo_id, worktrees::Counts::All);
            }
            outcome
        })
    }

    fn finish_run(
        &self,
        repo_id: &str,
        asked: u64,
        before: Option<(RepoOperation, Vec<String>)>,
        result: BridgeResult<OpOutcome>,
        o: RunOptions,
    ) -> Option<OpOutcome> {
        self.set(|s| s.op = None);
        // Read after the operation: newer than any refresh asked for while it ran.
        let order = self.next_seq();
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(e) => {
                self.end_load(repo_id, asked, order, None, ChangedAreas::ALL);
                tracing::debug!(code = %e.code, "ui.store.operationFailed");
                if let Some(on_fail) = o.on_fail {
                    on_fail(self, e);
                } else {
                    self.error(e.message, ToastOptions::default());
                }
                return None;
            }
        };
        self.end_load(
            repo_id,
            asked,
            order,
            Some(Loaded::Full(&outcome.snapshot)),
            ChangedAreas::ALL,
        );
        // Conflicts that were there before are not what this operation did: a lock, a new
        // branch or a fetch while a merge waits says its own words.
        let known = before.is_some_and(|(operation, files)| {
            let now = &outcome.snapshot;
            operation == now.operation && now.conflicted.iter().all(|p| files.contains(p))
        });
        if outcome.conflicts && !known {
            // A merge, rebase, cherry-pick or revert waits for Continue; a re-applied stash
            // does not.
            let sequenced = outcome.snapshot.operation.kind != OperationKind::None;
            self.toast(
                if sequenced {
                    "Stopped on conflicts. Resolve the files marked C, stage them, then press Continue."
                } else {
                    "Your changes conflict here. Resolve the files marked C, then stage them."
                },
                ToastOptions::with_icon("warning").and_ms(9000),
            );
        } else if let Some(done) = o.done {
            let mut options = ToastOptions::with_icon(o.icon.unwrap_or("check_circle"));
            options.undo = o.undoable;
            self.toast(done, options);
        }
        if let Some(w) = outcome.warnings.first() {
            self.toast(w.clone(), ToastOptions::with_icon("info"));
        }
        Some(outcome)
    }

    /// Runs a repository operation and forgets the result (TS `void this.run(..)`).
    fn run_detached(&self, op: RepoOp, o: RunOptions) {
        self.spawn(self.run(op, o));
    }
}

/// `n` in base 36 (TS `n.toString(36)`).
fn base36(mut n: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[usize::try_from(n % 36).unwrap_or(0)]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// `min(100, round(elapsed / total * 100))` (the simulated progress of TS `runOp` and
/// `startClone`).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "TS number arithmetic on millisecond spans"
)]
fn percent(elapsed_ms: i64, total_ms: u64) -> i32 {
    let p = crate::demo::js_round(elapsed_ms as f64 / total_ms.max(1) as f64 * 100.0);
    p.min(100.0) as i32
}

/// The file name of a path (TS `fileName`).
fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_analysis;
#[cfg(test)]
mod tests_arch_motion;
#[cfg(test)]
mod tests_architecture;
#[cfg(test)]
mod tests_architecture_curation;
#[cfg(test)]
mod tests_architecture_decisions;
#[cfg(test)]
mod tests_architecture_export;
#[cfg(test)]
mod tests_architecture_flows;
#[cfg(test)]
mod tests_architecture_since;
#[cfg(test)]
mod tests_changes;
#[cfg(test)]
mod tests_demo;
#[cfg(test)]
mod tests_folder_repos;
#[cfg(test)]
mod tests_folders;
#[cfg(test)]
mod tests_merged;
#[cfg(test)]
mod tests_panels;
#[cfg(test)]
mod tests_profile;
#[cfg(test)]
mod tests_real;
#[cfg(test)]
mod tests_session;
#[cfg(test)]
mod tests_sizes;
#[cfg(test)]
mod tests_whats_new;
#[cfg(test)]
mod tests_window;
#[cfg(test)]
mod tests_worktrees;

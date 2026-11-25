//! The app-state service: recents, favourites, tabs and per-repository UI state over a
//! `DocumentStorePort`. Port of `appstate/service.ts`.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};

use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, EventBus, Message, MessageParam, Release,
    Result,
};
use gitaverse_ports::{ClockPort, DocumentStorePort};
use serde_json::Value;

use crate::migrations::migrate_document;
use crate::model::{
    APP_STATE_KEYS, AppStateDocs, AppStateDocument, AppStateKey, FAVOURITES_CAP, FavouriteRepo,
    FavouritesDoc, OpenTab, OpenTabKind, PerRepoUiState, PerRepoUiStatePatch, RECENTS_CAP,
    REPO_UI_CAP, RecentRepo, RecentsDoc, RepoUiDoc, RepoUiEntry, TABS_CAP, TabsDoc, Validate,
    WhatsNewDoc, WhatsNewSeen, WindowDoc, WindowGeometry, WindowLayout, default_per_repo_ui_state,
    invalid, invalid_value, path_key, tabs_issue, trim_trailing_separators,
};

const KEYS: usize = APP_STATE_KEYS.len();

/// Optimistic-concurrency retries before a write gives up with `Stale`.
const MAX_WRITE_ATTEMPTS: usize = 6;

/// Events of [`AppStateService`] (TS `AppStateEvents`; the TS event names are in the variant
/// docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppStateEvent {
    /// `appstate.changed`: fires after every state change, local or external.
    Changed {
        /// The keys whose state changed.
        keys: Vec<AppStateKey>,
    },
}

impl AppStateEvent {
    /// The TypeScript event name (`appstate.changed`).
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Changed { .. } => "appstate.changed",
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds since the Unix epoch (the TS `clock.now()` unit).
fn now_ms(clock: &dyn ClockPort) -> u64 {
    u64::try_from(clock.now().as_millis()).unwrap_or(u64::MAX)
}

/// JavaScript `String.prototype.trim` whitespace: Unicode white space plus the BOM.
fn is_blank(s: &str) -> bool {
    s.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
}

fn valid_path(path: &str) -> Result<String> {
    if is_blank(path) {
        return Err(invalid(Message::new(
            "error.appstate.invalid",
            "A repository path must not be empty.",
        )));
    }
    Ok(trim_trailing_separators(path).to_owned())
}

/// A document kind the service mutates (static dispatch over the keys).
trait DocKind: Clone + PartialEq + Validate + Send + Sync + 'static {
    const KEY: AppStateKey;
    fn get(docs: &AppStateDocs) -> &Self;
    fn wrap(self) -> AppStateDocument;
}

impl DocKind for RecentsDoc {
    const KEY: AppStateKey = AppStateKey::Recents;
    fn get(docs: &AppStateDocs) -> &Self {
        &docs.recents
    }
    fn wrap(self) -> AppStateDocument {
        AppStateDocument::Recents(self)
    }
}

impl DocKind for FavouritesDoc {
    const KEY: AppStateKey = AppStateKey::Favourites;
    fn get(docs: &AppStateDocs) -> &Self {
        &docs.favourites
    }
    fn wrap(self) -> AppStateDocument {
        AppStateDocument::Favourites(self)
    }
}

impl DocKind for TabsDoc {
    const KEY: AppStateKey = AppStateKey::Tabs;
    fn get(docs: &AppStateDocs) -> &Self {
        &docs.tabs
    }
    fn wrap(self) -> AppStateDocument {
        AppStateDocument::Tabs(self)
    }
}

impl DocKind for WindowDoc {
    const KEY: AppStateKey = AppStateKey::Window;
    fn get(docs: &AppStateDocs) -> &Self {
        &docs.window
    }
    fn wrap(self) -> AppStateDocument {
        AppStateDocument::Window(self)
    }
}

impl DocKind for WhatsNewDoc {
    const KEY: AppStateKey = AppStateKey::WhatsNew;
    fn get(docs: &AppStateDocs) -> &Self {
        &docs.whats_new
    }
    fn wrap(self) -> AppStateDocument {
        AppStateDocument::WhatsNew(self)
    }
}

impl DocKind for RepoUiDoc {
    const KEY: AppStateKey = AppStateKey::RepoUi;
    fn get(docs: &AppStateDocs) -> &Self {
        &docs.repo_ui
    }
    fn wrap(self) -> AppStateDocument {
        AppStateDocument::RepoUi(self)
    }
}

/// The in-memory copy and the bookkeeping of each key.
struct State {
    docs: AppStateDocs,
    /// The stored version each in-memory document corresponds to (`None`: not stored).
    versions: [Option<u64>; KEYS],
    /// The next read must not trust `versions` (TS stored `-1` for this after a `Stale`).
    forced: [bool; KEYS],
    /// Keys whose stored document must not be overwritten, with the reason.
    blocked: [Option<AppError>; KEYS],
}

impl State {
    fn set_version(&mut self, key: AppStateKey, version: Option<u64>) {
        let i = key.index();
        if let Some(v) = self.versions.get_mut(i) {
            *v = version;
        }
        if let Some(f) = self.forced.get_mut(i) {
            *f = false;
        }
    }

    fn version(&self, key: AppStateKey) -> Option<u64> {
        self.versions.get(key.index()).copied().flatten()
    }

    fn blocked_slot(&mut self, key: AppStateKey) -> Option<&mut Option<AppError>> {
        self.blocked.get_mut(key.index())
    }

    fn blocked(&self, key: AppStateKey) -> Option<&AppError> {
        self.blocked.get(key.index()).and_then(Option::as_ref)
    }
}

/// Store changes reported by the watchers and not yet reloaded; shared with the watch
/// callbacks (which only record the key and wake [`AppStateService::run`]).
#[derive(Default)]
struct Pending {
    keys: Vec<AppStateKey>,
    wakers: Vec<Waker>,
    closed: bool,
}

/// Change events collected inside the serialised section and emitted after it.
type Emits = Vec<Vec<AppStateKey>>;

/// Persisted application state over a [`DocumentStorePort`]: recent and favourite
/// repositories, open tabs and per-repository UI state (Repository + Memento patterns), TS
/// `AppStateService`.
///
/// - Each key is its own versioned document ([`AppStateKey::document_name`]). The in-memory
///   copy is replaced only after a successful write, so a failed write leaves state unchanged.
/// - Writes are serialised per service and use the store's optimistic concurrency: on `Stale`
///   the key is re-read (picking up another instance's change) and the mutation is re-applied.
/// - Other instances' changes (store `watch`) are reloaded by [`run`](Self::run) (or
///   [`reload_pending`](Self::reload_pending)), which emits [`AppStateEvent::Changed`]. TS
///   reloaded from the watch callback itself; Rust libraries do not spawn, so the host spawns
///   `run`.
/// - Documents are validated and upgraded through numbered migrations. A document that fails
///   validation is copied to `<name>.corrupt-<time>`, the key falls back to defaults and
///   [`load`](Self::load) reports `ParseError` (the service remains usable). A document
///   written by a newer build is left untouched (`Unsupported`) and writes to that key are
///   refused. A document the store cannot even parse as JSON is reported as `ParseError` and
///   also blocks writes to that key: `DocumentStorePort` offers no way to replace a document
///   whose version is unknown.
///
/// Mutations made before `load` work on defaults and reconcile through the retry on `Stale`.
/// Call [`dispose`](Self::dispose) (or drop the service) to stop watching the store.
pub struct AppStateService {
    events: EventBus<AppStateEvent>,
    store: Arc<dyn DocumentStorePort>,
    clock: Arc<dyn ClockPort>,
    state: Mutex<State>,
    /// Serialises loads, mutations and reloads (the TS promise queue).
    queue: async_lock::Mutex<()>,
    pending: Arc<Mutex<Pending>>,
    watchers: Mutex<Vec<Release>>,
    disposed: AtomicBool,
}

impl std::fmt::Debug for AppStateService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStateService")
            .field("disposed", &self.disposed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl AppStateService {
    /// A service over `store`, timestamping with `clock`. Nothing is read until
    /// [`load`](Self::load).
    pub fn new(store: Arc<dyn DocumentStorePort>, clock: Arc<dyn ClockPort>) -> Self {
        Self {
            events: EventBus::new(),
            store,
            clock,
            state: Mutex::new(State {
                docs: AppStateDocs::empty(),
                versions: [None; KEYS],
                forced: [false; KEYS],
                blocked: std::array::from_fn(|_| None),
            }),
            queue: async_lock::Mutex::new(()),
            pending: Arc::default(),
            watchers: Mutex::new(Vec::new()),
            disposed: AtomicBool::new(false),
        }
    }

    /// The change events: [`AppStateEvent::Changed`] fires after every state change, local or
    /// external.
    pub fn events(&self) -> &EventBus<AppStateEvent> {
        &self.events
    }

    /// Reads every document (migrating and validating it) and starts watching the store.
    ///
    /// # Errors
    ///
    /// `Cancelled` when `opts.cancel` fires before a document is read; `Io` (or another store
    /// code) on read failures; `ParseError` / `Unsupported` (the first one) when some
    /// documents were unusable: the other keys are loaded and the service works.
    pub async fn load(&self, opts: &CallOptions) -> Result<()> {
        let mut emits = Emits::new();
        let result = {
            let _queue = self.queue.lock().await;
            self.load_locked(opts, &mut emits).await
        };
        self.emit_all(emits);
        result
    }

    async fn load_locked(&self, opts: &CallOptions, emits: &mut Emits) -> Result<()> {
        let mut changed = Vec::new();
        let mut first_problem: Option<AppError> = None;
        for key in APP_STATE_KEYS {
            opts.cancel.check()?;
            match self.read_key(key, opts).await {
                Ok(true) => changed.push(key),
                Ok(false) => {}
                Err(e) if matches!(e.code(), ErrorCode::ParseError | ErrorCode::Unsupported) => {
                    first_problem.get_or_insert(e);
                    changed.push(key);
                }
                Err(e) => return Err(e),
            }
        }
        self.start_watching();
        emits.push(changed);
        first_problem.map_or(Ok(()), Err)
    }

    /// Stops watching the store, drops the listeners and ends [`run`](Self::run). Idempotent.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        let watchers = std::mem::take(&mut *lock(&self.watchers));
        drop(watchers);
        self.events.clear();
        let wakers = {
            let mut p = lock(&self.pending);
            p.closed = true;
            p.keys.clear();
            std::mem::take(&mut p.wakers)
        };
        wakers.into_iter().for_each(Waker::wake);
    }

    /// Reloads the keys whose store documents changed, whenever the store reports a change,
    /// until `cancel` fires or the service is disposed. The host spawns this future after
    /// [`load`](Self::load) (TS reloaded inside the watch callback).
    pub async fn run(&self, cancel: CancellationToken) {
        loop {
            let woke = futures_lite::future::or(
                async {
                    self.wait_pending().await;
                    true
                },
                async {
                    cancel.cancelled().await;
                    false
                },
            )
            .await;
            if !woke || self.disposed.load(Ordering::SeqCst) {
                return;
            }
            self.reload_pending().await;
        }
    }

    fn wait_pending(&self) -> impl Future<Output = ()> + Send + '_ {
        futures_lite::future::poll_fn(move |cx| {
            let mut p = lock(&self.pending);
            if p.closed || !p.keys.is_empty() {
                return Poll::Ready(());
            }
            if !p.wakers.iter().any(|w| w.will_wake(cx.waker())) {
                p.wakers.push(cx.waker().clone());
            }
            Poll::Pending
        })
    }

    /// Reloads every key the store reported as changed since the last reload (one step of
    /// [`run`](Self::run)), emitting [`AppStateEvent::Changed`] for each key whose state
    /// changed. A failed reload is logged (`appstate reload failed`), the key is reset as
    /// [`load`](Self::load) would and the event is emitted.
    pub async fn reload_pending(&self) {
        loop {
            let key = {
                let mut p = lock(&self.pending);
                if p.keys.is_empty() {
                    return;
                }
                p.keys.remove(0)
            };
            let changed = {
                let _queue = self.queue.lock().await;
                match self.read_key(key, &CallOptions::default()).await {
                    Ok(changed) => changed,
                    Err(e) => {
                        tracing::warn!(
                            module = "appstate",
                            key = key.as_str(),
                            code = e.code().as_str(),
                            "appstate reload failed"
                        );
                        true
                    }
                }
            };
            if changed {
                self.emit(vec![key]);
            }
        }
    }

    /// Recently opened repositories, most recent first (F-019, F-021).
    pub fn recents(&self) -> Recents<'_> {
        Recents { service: self }
    }

    /// Favourite repositories in the order they were added (F-021).
    pub fn favourites(&self) -> Favourites<'_> {
        Favourites { service: self }
    }

    /// Open repository tabs in display order (F-020).
    pub fn tabs(&self) -> Tabs<'_> {
        Tabs { service: self }
    }

    /// Per-repository UI state keyed by repository id or path (F-003/5/6/7).
    pub fn repo_ui(&self) -> RepoUi<'_> {
        RepoUi { service: self }
    }

    /// The window's bounds and layout (Rust addition, F-020).
    pub fn window(&self) -> WindowState<'_> {
        WindowState { service: self }
    }

    /// The release notes the user has seen (Rust addition, F-148 "What's new").
    pub fn whats_new(&self) -> WhatsNew<'_> {
        WhatsNew { service: self }
    }

    /// A copy of every in-memory document (what the lists and `get` read).
    pub fn snapshot(&self) -> AppStateDocs {
        lock(&self.state).docs.clone()
    }

    fn emit(&self, keys: Vec<AppStateKey>) {
        if keys.is_empty() || self.disposed.load(Ordering::SeqCst) {
            return;
        }
        // A panicking listener is a defect and propagates (kernel `EventBus`); the state
        // change it reports is already stored and visible.
        self.events.emit(&AppStateEvent::Changed { keys });
    }

    fn emit_all(&self, emits: Emits) {
        for keys in emits {
            self.emit(keys);
        }
    }

    fn start_watching(&self) {
        let mut watchers = lock(&self.watchers);
        if !watchers.is_empty() || self.disposed.load(Ordering::SeqCst) {
            return;
        }
        for key in APP_STATE_KEYS {
            let pending = Arc::clone(&self.pending);
            let callback = move || {
                let wakers = {
                    let mut p = lock(&pending);
                    if p.closed {
                        return;
                    }
                    if !p.keys.contains(&key) {
                        p.keys.push(key);
                    }
                    std::mem::take(&mut p.wakers)
                };
                wakers.into_iter().for_each(Waker::wake);
            };
            watchers.push(self.store.watch(key.document_name(), Box::new(callback)));
        }
    }

    /// Reads `key` from the store into memory.
    ///
    /// Returns whether the in-memory state changed; `Err` for read failures and unusable
    /// documents.
    async fn read_key(&self, key: AppStateKey, opts: &CallOptions) -> Result<bool> {
        let name = key.document_name();
        let stored = match self.store.read(name, opts).await {
            Ok(stored) => stored,
            Err(e) => {
                if e.code() == ErrorCode::ParseError {
                    let mut s = lock(&self.state);
                    if let Some(slot) = s.blocked_slot(key) {
                        *slot = Some(e.clone());
                    }
                }
                return Err(e);
            }
        };
        let Some(stored) = stored else {
            let mut s = lock(&self.state);
            let was_blocked = s.blocked_slot(key).and_then(Option::take).is_some();
            let empty = AppStateDocs::empty().get(key);
            let changed = was_blocked || s.docs.get(key) != empty;
            s.docs.set(empty);
            s.set_version(key, None);
            return Ok(changed);
        };
        {
            let mut s = lock(&self.state);
            let forced = s.forced.get(key.index()).copied().unwrap_or(true);
            if !forced && s.version(key) == Some(stored.version) && s.blocked(key).is_none() {
                return Ok(false);
            }
            if let Some(slot) = s.blocked_slot(key) {
                *slot = None;
            }
        }

        let migrated = match migrate_document(key, stored.doc.clone()) {
            Ok(m) => m,
            Err(e) => {
                if e.code() == ErrorCode::Unsupported {
                    let mut s = lock(&self.state);
                    if let Some(slot) = s.blocked_slot(key) {
                        *slot = Some(e.clone());
                    }
                } else {
                    self.quarantine(key, &stored.doc, stored.version, &e, opts)
                        .await;
                }
                return Err(e);
            }
        };
        let doc = match AppStateDocument::parse(key, &migrated.doc) {
            Ok(doc) => doc,
            Err(e) => {
                self.quarantine(key, &stored.doc, stored.version, &e, opts)
                    .await;
                return Err(e);
            }
        };
        {
            let mut s = lock(&self.state);
            s.docs.set(doc);
            s.set_version(key, Some(stored.version));
        }
        if migrated.migrated {
            self.persist_upgrade(key, &stored.doc, migrated.from_version, opts)
                .await;
        }
        Ok(true)
    }

    /// Copies an unusable document aside and resets the key to defaults (writes then replace
    /// it).
    async fn quarantine(
        &self,
        key: AppStateKey,
        raw: &Value,
        version: u64,
        reason: &AppError,
        opts: &CallOptions,
    ) {
        let backup = format!(
            "{}.corrupt-{}",
            key.document_name(),
            now_ms(self.clock.as_ref())
        );
        let written = self.store.write(&backup, raw, None, opts).await;
        let detail = match reason.message().param("reason") {
            Some(MessageParam::Text(s)) => s.clone(),
            Some(MessageParam::Number(n)) => n.to_string(),
            None => reason.message().fallback.to_string(),
        };
        match written {
            Ok(_) => tracing::warn!(
                module = "appstate",
                key = key.as_str(),
                backup = backup.as_str(),
                code = reason.code().as_str(),
                reason = detail.as_str(),
                "appstate document corrupt; using defaults"
            ),
            Err(e) => tracing::warn!(
                module = "appstate",
                key = key.as_str(),
                backupFailed = e.code().as_str(),
                code = reason.code().as_str(),
                reason = detail.as_str(),
                "appstate document corrupt; using defaults"
            ),
        }
        let mut s = lock(&self.state);
        s.docs.set(AppStateDocs::empty().get(key));
        s.set_version(key, Some(version));
    }

    /// Keeps the pre-migration document as a backup, then stores the upgraded one. Best
    /// effort.
    async fn persist_upgrade(
        &self,
        key: AppStateKey,
        original: &Value,
        from_version: u64,
        opts: &CallOptions,
    ) {
        let name = key.document_name();
        let backup = format!("{name}.v{from_version}.bak");
        if let Err(e) = self.store.write(&backup, original, None, opts).await
            && e.code() != ErrorCode::Stale
        {
            tracing::warn!(
                module = "appstate",
                key = key.as_str(),
                code = e.code().as_str(),
                "appstate pre-migration backup failed"
            );
        }
        let (doc, version) = {
            let s = lock(&self.state);
            (s.docs.get(key), s.version(key))
        };
        let written = match doc.to_value() {
            Ok(value) => self.store.write(name, &value, version, opts).await,
            Err(e) => Err(e),
        };
        match written {
            Ok(v) => lock(&self.state).set_version(key, Some(v)),
            Err(e) => tracing::warn!(
                module = "appstate",
                key = key.as_str(),
                code = e.code().as_str(),
                "appstate migration not persisted"
            ),
        }
    }

    async fn mutate<D: DocKind>(
        &self,
        f: impl Fn(&D) -> Result<D> + Send + Sync,
        opts: &CallOptions,
    ) -> Result<()> {
        let mut emits = Emits::new();
        let result = {
            let _queue = self.queue.lock().await;
            self.mutate_locked(&f, opts, &mut emits).await
        };
        self.emit_all(emits);
        result
    }

    async fn mutate_locked<D: DocKind>(
        &self,
        f: &(impl Fn(&D) -> Result<D> + Send + Sync),
        opts: &CallOptions,
        emits: &mut Emits,
    ) -> Result<()> {
        let key = D::KEY;
        let name = key.document_name();
        for attempt in 0..MAX_WRITE_ATTEMPTS {
            opts.cancel.check()?;
            let (current, version) = {
                let s = lock(&self.state);
                if let Some(blocked) = s.blocked(key) {
                    return Err(blocked.clone());
                }
                (D::get(&s.docs).clone(), s.version(key))
            };
            let proposed = f(&current)?;
            if proposed == current {
                return Ok(());
            }
            if let Some(reason) = proposed.issue() {
                return Err(invalid_value(&reason));
            }
            let doc = proposed.wrap();
            let value = doc.to_value()?;
            match self.store.write(name, &value, version, opts).await {
                Ok(v) => {
                    let mut s = lock(&self.state);
                    s.docs.set(doc);
                    s.set_version(key, Some(v));
                    drop(s);
                    emits.push(vec![key]);
                    return Ok(());
                }
                Err(e) if e.code() != ErrorCode::Stale => return Err(e),
                Err(_) => {}
            }
            tracing::debug!(
                module = "appstate",
                key = key.as_str(),
                attempt,
                "appstate write stale; reloading"
            );
            // Force a re-read even when the version we hold looks current.
            if let Some(f) = lock(&self.state).forced.get_mut(key.index()) {
                *f = true;
            }
            if self.read_key(key, opts).await? {
                emits.push(vec![key]);
            }
        }
        Err(AppError::new(
            ErrorCode::Stale,
            Message::new(
                "error.appstate.stale",
                "The saved {key} keeps changing; try again.",
            )
            .with_param("key", key.as_str()),
        )
        .with_detail("key", key.as_str()))
    }
}

/// The recents of an [`AppStateService`] (TS `service.recents`).
#[derive(Debug, Clone, Copy)]
pub struct Recents<'a> {
    service: &'a AppStateService,
}

impl Recents<'_> {
    /// Recently opened repositories, most recent first.
    pub fn list(self) -> Vec<RecentRepo> {
        lock(&self.service.state).docs.recents.items.clone()
    }

    /// Moves (or adds) `path` to the front and stamps the time; clears `missing`. The previous
    /// alias is kept unless `alias` is given (an empty string clears it). Capped at
    /// [`RECENTS_CAP`].
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a blank path or an invalid alias (nothing is written);
    /// `Cancelled`; `ParseError` / `Unsupported` while the stored document is blocked; `Stale`
    /// after repeated races; the store's write errors.
    pub async fn touch(self, path: &str, alias: Option<&str>, opts: &CallOptions) -> Result<()> {
        let path = valid_path(path)?;
        let key = path_key(&path);
        let service = self.service;
        service
            .mutate(
                |doc: &RecentsDoc| {
                    let existing = doc.items.iter().find(|r| path_key(&r.path) == key);
                    let next_alias = alias
                        .map(str::to_owned)
                        .or_else(|| existing.and_then(|r| r.alias.clone()))
                        .filter(|a| !a.is_empty());
                    let entry = RecentRepo {
                        path: path.clone(),
                        alias: next_alias,
                        last_opened_at: now_ms(service.clock.as_ref()),
                        missing: false,
                    };
                    let items = std::iter::once(entry)
                        .chain(
                            doc.items
                                .iter()
                                .filter(|r| path_key(&r.path) != key)
                                .cloned(),
                        )
                        .take(RECENTS_CAP)
                        .collect();
                    Ok(RecentsDoc {
                        schema_version: doc.schema_version,
                        items,
                    })
                },
                opts,
            )
            .await
    }

    /// Removes `path` (any spelling with the same [`path_key`]); unknown paths are ignored.
    ///
    /// # Errors
    ///
    /// As [`touch`](Self::touch), without `InvalidArgument`.
    pub async fn remove(self, path: &str, opts: &CallOptions) -> Result<()> {
        let key = path_key(path);
        self.service
            .mutate(
                |doc: &RecentsDoc| {
                    let mut doc = doc.clone();
                    doc.items.retain(|r| path_key(&r.path) != key);
                    Ok(doc)
                },
                opts,
            )
            .await
    }

    /// Flags `path` as not found on disk; unknown paths are ignored.
    ///
    /// # Errors
    ///
    /// As [`remove`](Self::remove).
    pub async fn mark_missing(self, path: &str, opts: &CallOptions) -> Result<()> {
        let key = path_key(path);
        self.service
            .mutate(
                |doc: &RecentsDoc| {
                    let mut doc = doc.clone();
                    for r in &mut doc.items {
                        if path_key(&r.path) == key {
                            r.missing = true;
                        }
                    }
                    Ok(doc)
                },
                opts,
            )
            .await
    }
}

/// The favourites of an [`AppStateService`] (TS `service.favourites`).
#[derive(Debug, Clone, Copy)]
pub struct Favourites<'a> {
    service: &'a AppStateService,
}

impl Favourites<'_> {
    /// Favourite repositories in the order they were added.
    pub fn list(self) -> Vec<FavouriteRepo> {
        lock(&self.service.state).docs.favourites.items.clone()
    }

    /// Adds `path`; adding an existing favourite keeps its position.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a blank path or when [`FAVOURITES_CAP`] favourites exist;
    /// `Cancelled`; `ParseError` / `Unsupported` while the stored document is blocked; `Stale`
    /// after repeated races; the store's write errors.
    pub async fn add(self, path: &str, opts: &CallOptions) -> Result<()> {
        let path = valid_path(path)?;
        let key = path_key(&path);
        let service = self.service;
        service
            .mutate(
                |doc: &FavouritesDoc| {
                    if doc.items.iter().any(|f| path_key(&f.path) == key) {
                        return Ok(doc.clone());
                    }
                    if doc.items.len() >= FAVOURITES_CAP {
                        return Err(invalid(
                            Message::new(
                                "error.appstate.invalid",
                                "At most {max} favourites are supported.",
                            )
                            .with_param("max", FAVOURITES_CAP),
                        ));
                    }
                    let mut doc = doc.clone();
                    doc.items.push(FavouriteRepo {
                        path: path.clone(),
                        added_at: now_ms(service.clock.as_ref()),
                    });
                    Ok(doc)
                },
                opts,
            )
            .await
    }

    /// Removes `path` (any spelling with the same [`path_key`]).
    ///
    /// # Errors
    ///
    /// As [`add`](Self::add), without `InvalidArgument`.
    pub async fn remove(self, path: &str, opts: &CallOptions) -> Result<()> {
        let key = path_key(path);
        self.service
            .mutate(
                |doc: &FavouritesDoc| {
                    let mut doc = doc.clone();
                    doc.items.retain(|f| path_key(&f.path) != key);
                    Ok(doc)
                },
                opts,
            )
            .await
    }
}

/// The open tabs of an [`AppStateService`] (TS `service.tabs`).
#[derive(Debug, Clone, Copy)]
pub struct Tabs<'a> {
    service: &'a AppStateService,
}

impl Tabs<'_> {
    /// Open tabs in display order.
    pub fn list(self) -> Vec<OpenTab> {
        lock(&self.service.state).docs.tabs.items.clone()
    }

    /// The active tab, an index into [`list`](Self::list) (Rust addition).
    pub fn active(self) -> Option<usize> {
        lock(&self.service.state)
            .docs
            .tabs
            .active
            .and_then(|a| usize::try_from(a).ok())
    }

    /// Replaces all tabs. They are sorted by `order` (stable) and renumbered `0..n-1`; no tab
    /// is active afterwards (the profile switch path).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for two tabs of the same kind and path (any spelling), a blank path
    /// on a repository or folder tab, a path on a start or demo tab, an invalid alias, group or
    /// view, or more than [`TABS_CAP`] tabs (nothing is written); `Cancelled`; `ParseError` /
    /// `Unsupported` while the stored document is blocked; `Stale` after repeated races; the
    /// store's write errors.
    pub async fn set(self, tabs: &[OpenTab], opts: &CallOptions) -> Result<()> {
        let mut normalised = normalise_tabs(tabs)?;
        normalised.sort_by_key(|t| t.order);
        self.write(normalised, None, opts).await
    }

    /// Replaces all tabs, given in display order, and the active one (an index into `tabs`),
    /// Rust addition. The tabs are renumbered `0..n-1` in the given order.
    ///
    /// # Errors
    ///
    /// As [`set`](Self::set), and `InvalidArgument` when `active` is not an index into `tabs`.
    pub async fn set_with_active(
        self,
        tabs: &[OpenTab],
        active: Option<usize>,
        opts: &CallOptions,
    ) -> Result<()> {
        let normalised = normalise_tabs(tabs)?;
        let active = active.map(|a| u64::try_from(a).unwrap_or(u64::MAX));
        if let Some(reason) = tabs_issue(&normalised, active) {
            return Err(invalid_value(&reason));
        }
        self.write(normalised, active, opts).await
    }

    async fn write(
        self,
        mut items: Vec<OpenTab>,
        active: Option<u64>,
        opts: &CallOptions,
    ) -> Result<()> {
        for (order, t) in items.iter_mut().enumerate() {
            t.order = u64::try_from(order).unwrap_or(u64::MAX);
        }
        self.service
            .mutate(
                |doc: &TabsDoc| {
                    Ok(TabsDoc {
                        schema_version: doc.schema_version,
                        items: items.clone(),
                        active,
                    })
                },
                opts,
            )
            .await
    }
}

/// Checks the tabs' count and paths and trims their trailing separators.
fn normalise_tabs(tabs: &[OpenTab]) -> Result<Vec<OpenTab>> {
    if tabs.len() > TABS_CAP {
        return Err(invalid(
            Message::new(
                "error.appstate.invalid",
                "At most {max} tabs are supported.",
            )
            .with_param("max", TABS_CAP),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut normalised = Vec::with_capacity(tabs.len());
    for t in tabs {
        // The demo's sketchbook is an Imagination tab without a path; start and demo tabs
        // have none (validation refuses one).
        let path = match t.kind {
            OpenTabKind::Repo | OpenTabKind::Folder => valid_path(&t.repo_path)?,
            OpenTabKind::Imagination if !t.repo_path.is_empty() => valid_path(&t.repo_path)?,
            OpenTabKind::Imagination | OpenTabKind::Start | OpenTabKind::Demo => {
                t.repo_path.clone()
            }
        };
        if t.kind.has_path() && !seen.insert((t.kind, path_key(&path))) {
            return Err(invalid(
                Message::new(
                    "error.appstate.invalid",
                    "The tab for {path} appears twice.",
                )
                .with_param("path", path),
            ));
        }
        normalised.push(OpenTab {
            repo_path: path,
            ..t.clone()
        });
    }
    Ok(normalised)
}

/// The window state of an [`AppStateService`] (Rust addition, F-020).
#[derive(Debug, Clone, Copy)]
pub struct WindowState<'a> {
    service: &'a AppStateService,
}

impl WindowState<'_> {
    /// The saved bounds (`None` until saved once) and layout.
    pub fn get(self) -> (Option<WindowGeometry>, WindowLayout) {
        let s = lock(&self.service.state);
        (s.docs.window.geometry.clone(), s.docs.window.layout.clone())
    }

    /// Replaces the bounds and the layout.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for values out of range (nothing is written); `Cancelled`;
    /// `ParseError` / `Unsupported` while the stored document is blocked; `Stale` after
    /// repeated races; the store's write errors.
    pub async fn set(
        self,
        geometry: Option<&WindowGeometry>,
        layout: &WindowLayout,
        opts: &CallOptions,
    ) -> Result<()> {
        self.service
            .mutate(
                |doc: &WindowDoc| {
                    Ok(WindowDoc {
                        schema_version: doc.schema_version,
                        geometry: geometry.cloned(),
                        layout: layout.clone(),
                    })
                },
                opts,
            )
            .await
    }
}

/// The "What's new" record of an [`AppStateService`] (Rust addition, F-148).
#[derive(Debug, Clone, Copy)]
pub struct WhatsNew<'a> {
    service: &'a AppStateService,
}

impl WhatsNew<'_> {
    /// What was seen; `None` until something was recorded once.
    ///
    /// # Errors
    ///
    /// `Unsupported` or `ParseError` while the stored document is blocked (written by a newer
    /// build, or not readable): "nothing recorded" would then be wrong, and the record could
    /// not be written either.
    pub fn get(self) -> Result<Option<WhatsNewSeen>> {
        let s = lock(&self.service.state);
        if let Some(blocked) = s.blocked(AppStateKey::WhatsNew) {
            return Err(blocked.clone());
        }
        Ok(s.docs.whats_new.seen.clone())
    }

    /// Records what was seen (replacing the previous record).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a record that breaks a rule (nothing is written); `Cancelled`;
    /// `ParseError` / `Unsupported` while the stored document is blocked; `Stale` after
    /// repeated races; the store's write errors.
    pub async fn record(self, seen: &WhatsNewSeen, opts: &CallOptions) -> Result<()> {
        self.service
            .mutate(
                |doc: &WhatsNewDoc| {
                    Ok(WhatsNewDoc {
                        schema_version: doc.schema_version,
                        seen: Some(seen.clone()),
                    })
                },
                opts,
            )
            .await
    }
}

/// The per-repository UI state of an [`AppStateService`] (TS `service.repoUi`).
#[derive(Debug, Clone, Copy)]
pub struct RepoUi<'a> {
    service: &'a AppStateService,
}

impl RepoUi<'_> {
    /// The saved state of `repo_key`, or the defaults for an unknown repository.
    pub fn get(self, repo_key: &str) -> PerRepoUiState {
        lock(&self.service.state)
            .docs
            .repo_ui
            .repos
            .iter()
            .find(|r| r.key == repo_key)
            .map_or_else(default_per_repo_ui_state, |r| r.state.clone())
    }

    /// Merges `patch` (its `None` fields keep the saved values) into the saved state of
    /// `repo_key`. At most [`REPO_UI_CAP`] repositories are remembered: the oldest-inserted
    /// one is dropped.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an empty key or a merged state that breaks a rule (for example an
    /// initial commit limit out of range); `Cancelled`; `ParseError` / `Unsupported` while the
    /// stored document is blocked; `Stale` after repeated races; the store's write errors.
    pub async fn update(
        self,
        repo_key: &str,
        patch: &PerRepoUiStatePatch,
        opts: &CallOptions,
    ) -> Result<()> {
        if repo_key.is_empty() {
            return Err(invalid(Message::new(
                "error.appstate.invalid",
                "A repository key must not be empty.",
            )));
        }
        self.service
            .mutate(
                |doc: &RepoUiDoc| {
                    let index = doc.repos.iter().position(|r| r.key == repo_key);
                    let current = index
                        .and_then(|i| doc.repos.get(i))
                        .map_or_else(default_per_repo_ui_state, |r| r.state.clone());
                    let state = patch.apply_to(&current);
                    if let Some(reason) = state.issue() {
                        return Err(invalid_value(&reason));
                    }
                    let entry = RepoUiEntry {
                        key: repo_key.to_owned(),
                        state,
                    };
                    let mut repos = doc.repos.clone();
                    match index.and_then(|i| repos.get_mut(i)) {
                        Some(slot) => *slot = entry,
                        None => repos.push(entry),
                    }
                    let excess = repos.len().saturating_sub(REPO_UI_CAP);
                    repos.drain(..excess);
                    Ok(RepoUiDoc {
                        schema_version: doc.schema_version,
                        repos,
                    })
                },
                opts,
            )
            .await
    }
}

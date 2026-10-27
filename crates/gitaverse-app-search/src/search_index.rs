//! `SearchIndex`: the in-memory fuzzy index behind the command palette (F-134). Port of
//! `search/search-index.ts`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use futures_lite::FutureExt;
use gitaverse_app_session::{BackgroundTasks, RepoEvent};
use gitaverse_domain::{ChangeArea, RepoId};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Priority, Release, Result,
    SingleFlight, SingleFlightCall, TimerSource, invariant,
};

use crate::fuzzy::{MatchRange, QueryToken, fold16, fuzzy_match16, query_tokens};
use crate::join::join_all;
use crate::text::{cmp_utf16, nfc};
use crate::types::{
    SearchEntry, SearchHit, SearchKind, SearchProvider, SearchQueryOptions, SearchScope,
    SearchSession,
};

/// The default and the maximum number of hits of one query (TS `searchLimit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchLimit {
    /// Hits of a query without a limit.
    pub default: usize,
    /// The ceiling of any limit.
    pub max: usize,
}

/// Default and maximum number of hits of one query (TS `searchLimit`).
pub const SEARCH_LIMIT: SearchLimit = SearchLimit {
    default: 50,
    max: 1000,
};

/// Score subtracted from a token that only matches the detail or keywords, not the label.
const AUX_PENALTY: i32 = 20;

/// Default of [`SearchIndexOptions::max_entries_per_segment`].
const DEFAULT_MAX_ENTRIES: usize = 1_000_000;

/// Construction options of [`SearchIndex`] (TS `SearchIndexOptions`; the logger is `tracing`).
#[derive(Clone, Default)]
pub struct SearchIndexOptions {
    /// Providers registered from the start (see also [`SearchIndex::register`]).
    pub providers: Vec<Arc<dyn SearchProvider>>,
    /// Turns `CallOptions::timeout` of [`SearchIndex::rebuild`] into one deadline.
    pub clock: Option<Arc<dyn TimerSource>>,
    /// Most entries kept per provider and repository (default 1 000 000); the rest is dropped.
    pub max_entries_per_segment: Option<usize>,
}

impl fmt::Debug for SearchIndexOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchIndexOptions")
            .field("providers", &self.providers.len())
            .field("clock", &self.clock.is_some())
            .field("max_entries_per_segment", &self.max_entries_per_segment)
            .finish()
    }
}

/// A provider that failed during a [`SearchIndex::rebuild`]; its previous entries are kept (TS
/// `ProviderFailure`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderFailure {
    /// The provider's name.
    pub provider: String,
    /// Its failure.
    pub error: AppError,
}

/// The outcome of [`SearchIndex::rebuild`] (TS `RebuildReport`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RebuildReport {
    /// Entries of the refreshed providers after the rebuild.
    pub entries: usize,
    /// The providers that failed, in registration order.
    pub failures: Vec<ProviderFailure>,
}

/// An entry with its matching forms (UTF-16, as in TypeScript).
struct Stored {
    entry: SearchEntry,
    label: Vec<u16>,
    folded: Vec<u16>,
    aux: Vec<u16>,
    aux_folded: Vec<u16>,
}

fn store(mut entry: SearchEntry) -> Stored {
    // Labels and search words are compared in NFC (file names from some file systems are NFD).
    entry.label = nfc(&entry.label);
    let words: Vec<&str> = entry
        .detail
        .iter()
        .chain(entry.keywords.iter().flatten())
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    let aux = nfc(&words.join(" "));
    Stored {
        label: entry.label.encode_utf16().collect(),
        folded: fold16(&entry.label),
        aux_folded: if aux.is_empty() {
            Vec::new()
        } else {
            fold16(&aux)
        },
        aux: aux.encode_utf16().collect(),
        entry,
    }
}

/// The entries of one provider (and one repository, for repository scope).
struct Segment {
    key: String,
    registration: u64,
    kind: SearchKind,
    repo: Option<RepoId>,
    items: Arc<Vec<Stored>>,
}

/// One refresh of one segment.
#[derive(Clone)]
struct Job {
    key: String,
    provider: Arc<dyn SearchProvider>,
    registration: u64,
    session: Option<SearchSession>,
}

impl Job {
    fn new(
        registration: u64,
        provider: Arc<dyn SearchProvider>,
        session: Option<&SearchSession>,
    ) -> Self {
        Self {
            key: segment_key(provider.as_ref(), session.map(|s| &s.id)),
            provider,
            registration,
            session: session.cloned(),
        }
    }
}

struct Registered {
    id: u64,
    provider: Arc<dyn SearchProvider>,
    subscription: Option<Release>,
}

struct Followed {
    session: SearchSession,
    attachment: u64,
    subscription: Option<Release>,
}

#[derive(Default)]
struct State {
    providers: Vec<Registered>,
    segments: Vec<Segment>,
    sessions: HashMap<RepoId, Followed>,
    dirty: HashSet<String>,
    disposed: bool,
}

struct Inner {
    clock: Option<Arc<dyn TimerSource>>,
    max_entries: usize,
    state: Mutex<State>,
    flights: SingleFlight<String, usize>,
    tasks: BackgroundTasks,
    /// Cancelled by `dispose`: cancels background listings.
    life: CancellationToken,
    next_id: AtomicU64,
}

fn segment_key(provider: &dyn SearchProvider, repo: Option<&RepoId>) -> String {
    match repo {
        None => format!("g|{}", provider.name()),
        Some(r) => format!("r|{}|{r}", provider.name()),
    }
}

fn internal(provider: &str) -> AppError {
    AppError::new(
        ErrorCode::Internal,
        Message::new(
            "error.search.provider",
            "A search source failed unexpectedly.",
        )
        .with_param("provider", provider.to_owned()),
    )
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn id(&self) -> u64 {
        self.next_id.fetch_add(1, AtomicOrdering::Relaxed)
    }

    /// The jobs of a rebuild: every global provider, and with `session` its repository
    /// providers, in registration order.
    fn jobs(&self, session: Option<&SearchSession>) -> Vec<Job> {
        let state = self.state();
        state
            .providers
            .iter()
            .filter_map(|r| match r.provider.scope() {
                SearchScope::Global => Some(Job::new(r.id, Arc::clone(&r.provider), None)),
                SearchScope::Repo => {
                    session.map(|s| Job::new(r.id, Arc::clone(&r.provider), Some(s)))
                }
            })
            .collect()
    }

    /// Marks the segment stale and refreshes it in the background (errors are logged).
    fn trigger(self: &Arc<Self>, job: Job) {
        {
            let mut state = self.state();
            if state.disposed {
                return;
            }
            state.dirty.insert(job.key.clone());
        }
        let weak = Arc::downgrade(self);
        let opts = CallOptions::with_cancel(self.life.clone());
        // Joined now, as TS joins the shared refresh synchronously: a change during a running
        // refresh then adds one more run to it instead of starting a refresh of its own.
        let first = self.refresh(&job, &opts);
        self.tasks.spawn(async move {
            let name = job.provider.name().to_owned();
            if let Err(e) = settle(weak, job, opts, first).await
                && e.code() != ErrorCode::Cancelled
            {
                tracing::warn!(provider = %name, code = ?e.code(), "search refresh failed");
            }
        });
    }

    /// The shared refresh of `job`'s segment (concurrent refreshes of one segment share one
    /// run).
    fn refresh(self: &Arc<Self>, job: &Job, opts: &CallOptions) -> SingleFlightCall<String, usize> {
        let weak = Arc::downgrade(self);
        let shared = job.clone();
        self.flights.run(job.key.clone(), opts, move |token| {
            run_job(weak, shared, token)
        })
    }

    /// `repo.changed` of followed session `repo` (attachment `attachment`).
    fn on_repo_changed(self: &Arc<Self>, repo: &RepoId, attachment: u64, areas: &[ChangeArea]) {
        let jobs: Vec<Job> = {
            let state = self.state();
            let Some(followed) = state
                .sessions
                .get(repo)
                .filter(|f| f.attachment == attachment)
            else {
                return;
            };
            state
                .providers
                .iter()
                .filter(|r| r.provider.scope() == SearchScope::Repo)
                .filter(|r| {
                    r.provider
                        .areas()
                        .is_none_or(|own| own.iter().any(|a| areas.contains(a)))
                })
                .map(|r| Job::new(r.id, Arc::clone(&r.provider), Some(&followed.session)))
                .collect()
        };
        for job in jobs {
            self.trigger(job);
        }
    }

    /// The `subscribe` callback of global provider `registration` fired.
    fn on_provider_changed(self: &Arc<Self>, registration: u64) {
        let job = self
            .state()
            .providers
            .iter()
            .find(|r| r.id == registration)
            .map(|r| Job::new(r.id, Arc::clone(&r.provider), None));
        if let Some(job) = job {
            self.trigger(job);
        }
    }

    /// Stops following attachment `attachment` of `repo` (when it is still the current one).
    fn detach(&self, repo: &RepoId, attachment: u64) {
        let taken = {
            let mut state = self.state();
            if state
                .sessions
                .get(repo)
                .is_some_and(|f| f.attachment == attachment)
            {
                state.sessions.remove(repo)
            } else {
                None
            }
        };
        drop(taken);
    }

    fn unregister(&self, registration: u64) {
        let taken = {
            let mut state = self.state();
            let Some(at) = state.providers.iter().position(|r| r.id == registration) else {
                return;
            };
            let reg = state.providers.remove(at);
            state.segments.retain(|s| s.registration != registration);
            reg
        };
        drop(taken.subscription);
    }

    /// Whether `job` still belongs to the index (provider registered, session followed).
    fn current(state: &State, job: &Job) -> bool {
        if state.disposed || !state.providers.iter().any(|r| r.id == job.registration) {
            return false;
        }
        job.session.as_ref().is_none_or(|s| {
            state
                .sessions
                .get(&s.id)
                .is_some_and(|f| f.session.same_session(s))
        })
    }

    /// Replaces `job`'s segment with `entries`; returns the number kept.
    fn apply(&self, job: &Job, entries: Vec<SearchEntry>) -> usize {
        if !Self::current(&self.state(), job) {
            return 0;
        }
        let kind = job.provider.kind();
        let mut seen: HashSet<String> = HashSet::new();
        let mut items: Vec<Stored> = Vec::new();
        for mut e in entries {
            if items.len() >= self.max_entries {
                tracing::warn!(provider = %job.provider.name(), "search segment truncated");
                break;
            }
            if !seen.insert(e.id.clone()) {
                continue;
            }
            // A provider's entries carry its kind and, for repository scope, the session's id.
            e.kind = kind;
            if let Some(s) = &job.session {
                e.repo = Some(s.id.clone());
            }
            items.push(store(e));
        }
        let count = items.len();
        let mut state = self.state();
        if !Self::current(&state, job) {
            return 0;
        }
        let segment = Segment {
            key: job.key.clone(),
            registration: job.registration,
            kind,
            repo: job.session.as_ref().map(|s| s.id.clone()),
            items: Arc::new(items),
        };
        match state.segments.iter_mut().find(|s| s.key == job.key) {
            Some(slot) => *slot = segment,
            None => state.segments.push(segment),
        }
        count
    }
}

/// Refreshes and, when a change slipped in as the shared run was finishing, once more (the run
/// only re-checks the dirty flag before it settles).
///
/// `call` is the first refresh, already joined by the caller.
async fn settle(
    weak: Weak<Inner>,
    job: Job,
    opts: CallOptions,
    mut call: SingleFlightCall<String, usize>,
) -> Result<usize> {
    loop {
        let r = call.await;
        let Some(inner) = weak.upgrade() else {
            return r;
        };
        {
            let state = inner.state();
            if r.is_err()
                || !state.dirty.contains(&job.key)
                || state.disposed
                || opts.cancel.is_cancelled()
            {
                return r;
            }
        }
        call = inner.refresh(&job, &opts);
    }
}

/// One shared run: lists until no change arrived during the listing.
async fn run_job(weak: Weak<Inner>, job: Job, token: CancellationToken) -> Result<usize> {
    let opts = CallOptions {
        cancel: token.clone(),
        priority: Some(Priority::Background),
        ..CallOptions::default()
    };
    loop {
        {
            let Some(inner) = weak.upgrade() else {
                return Err(AppError::cancelled());
            };
            inner.state().dirty.remove(&job.key);
        }
        let listed = AssertUnwindSafe(job.provider.list(job.session.as_ref(), &opts))
            .catch_unwind()
            .await;
        let listed = match listed {
            Ok(r) => r,
            Err(payload) => {
                tracing::error!(
                    provider = %job.provider.name(),
                    error = %panic_text(payload.as_ref()),
                    "search provider threw"
                );
                return Err(internal(job.provider.name()));
            }
        };
        if let Some(reason) = token.reason() {
            return Err(reason);
        }
        let entries = listed?;
        let Some(inner) = weak.upgrade() else {
            return Err(AppError::cancelled());
        };
        let count = inner.apply(&job, entries);
        let state = inner.state();
        if !state.dirty.contains(&job.key) || state.disposed {
            return Ok(count);
        }
    }
}

/// A matched candidate of a query.
struct Candidate<'a> {
    stored: &'a Stored,
    score: i32,
}

/// Orders candidates: higher score first, then kind order, shorter label, label, id and
/// repository, so equal scores never depend on insertion order (deterministic ranking).
fn compare_candidates(a: &Candidate<'_>, b: &Candidate<'_>, scored: bool) -> Ordering {
    let (x, y) = (a.stored, b.stored);
    if scored && a.score != b.score {
        return b.score.cmp(&a.score);
    }
    x.entry
        .kind
        .rank()
        .cmp(&y.entry.kind.rank())
        .then_with(|| {
            if scored {
                x.label.len().cmp(&y.label.len())
            } else {
                Ordering::Equal
            }
        })
        .then_with(|| x.label.cmp(&y.label))
        .then_with(|| cmp_utf16(&x.entry.id, &y.entry.id))
        .then_with(|| {
            cmp_utf16(
                x.entry.repo.as_ref().map_or("", RepoId::as_str),
                y.entry.repo.as_ref().map_or("", RepoId::as_str),
            )
        })
}

fn match_stored(
    s: &Stored,
    tokens: &[QueryToken],
    with_ranges: bool,
) -> Option<(i32, Vec<MatchRange>)> {
    if let Some(whole) = fuzzy_match16(&s.label, &s.folded, tokens, with_ranges) {
        return Some((whole.score, whole.ranges));
    }
    if s.aux.is_empty() {
        return None;
    }
    // Tokens may be split between label and aux: label hits keep ranges, aux hits are penalised.
    let mut score = 0;
    let mut ranges: Vec<MatchRange> = Vec::new();
    for t in tokens {
        if let Some(in_label) = fuzzy_match16(&s.label, &s.folded, slice::from_ref(t), with_ranges)
        {
            score += in_label.score;
            ranges.extend(in_label.ranges);
            continue;
        }
        let in_aux = fuzzy_match16(&s.aux, &s.aux_folded, slice::from_ref(t), false)?;
        score += in_aux.score - AUX_PENALTY;
    }
    Some((score, merge_ranges(ranges)))
}

fn merge_ranges(mut ranges: Vec<MatchRange>) -> Vec<MatchRange> {
    ranges.sort_unstable();
    let mut out: Vec<MatchRange> = Vec::new();
    for (s, e) in ranges {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// A fuzzy index over what the command palette offers: branches, tags, files, commands,
/// repositories, worktrees, profiles and settings (TS `SearchIndex`).
///
/// - **Registry**: entries come from [`SearchProvider`]s ([`register`](Self::register)). Global
///   providers list once and report changes through `subscribe`; repository providers list per
///   session and are refreshed incrementally when `repo.changed` reports one of their `areas`
///   (the session must be known to the index: [`rebuild`](Self::rebuild) or
///   [`attach`](Self::attach)).
/// - **Specification**: [`query`](Self::query) takes a `filter` built from the combinators of
///   [`search_spec`](crate::search_spec).
/// - Refreshes of one provider and session never overlap: a change that arrives during a
///   refresh triggers exactly one more run after it (so the last state always wins). A failing
///   provider keeps its previous entries; other providers are unaffected.
/// - `query` is synchronous, reads the current entries and ranks deterministically.
///
/// Background refreshes (registration, `subscribe` callbacks, `repo.changed`) run on the
/// index's task set: a host spawns [`run`](Self::run); [`when_idle`](Self::when_idle) drives
/// them until none is left (libraries never spawn, rust-coding-standards.md §13.2). Dropping the
/// index disposes it.
pub struct SearchIndex {
    inner: Arc<Inner>,
}

impl fmt::Debug for SearchIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchIndex")
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

impl Default for SearchIndex {
    fn default() -> Self {
        Self::with_limits(None, None)
    }
}

impl Drop for SearchIndex {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl SearchIndex {
    fn with_limits(clock: Option<Arc<dyn TimerSource>>, max: Option<usize>) -> Self {
        Self {
            inner: Arc::new(Inner {
                clock,
                max_entries: max.unwrap_or(DEFAULT_MAX_ENTRIES).max(1),
                state: Mutex::new(State::default()),
                flights: SingleFlight::new(),
                tasks: BackgroundTasks::new(),
                life: CancellationToken::new(),
                next_id: AtomicU64::new(1),
            }),
        }
    }

    /// An index with `opts.providers` registered (listed in the background).
    ///
    /// # Errors
    ///
    /// `Internal` (a defect) when two providers have the same name.
    pub fn new(opts: SearchIndexOptions) -> Result<Self> {
        let index = Self::with_limits(opts.clock, opts.max_entries_per_segment);
        for p in opts.providers {
            index.register(p)?.detach();
        }
        Ok(index)
    }

    /// Number of indexed entries.
    pub fn size(&self) -> usize {
        self.inner
            .state()
            .segments
            .iter()
            .map(|s| s.items.len())
            .sum()
    }

    /// Number of indexed entries of `kind`.
    pub fn size_of(&self, kind: SearchKind) -> usize {
        self.inner
            .state()
            .segments
            .iter()
            .filter(|s| s.kind == kind)
            .map(|s| s.items.len())
            .sum()
    }

    /// Adds a provider. A global provider is listed in the background right away and again
    /// whenever its `subscribe` callback fires; a repository provider is listed for every
    /// followed session. Releasing (or dropping) the returned guard removes the provider and
    /// its entries; call `detach()` on it to keep the provider for the index's lifetime.
    ///
    /// # Errors
    ///
    /// `Internal` (a defect) when a provider with the same name is registered.
    pub fn register(&self, provider: Arc<dyn SearchProvider>) -> Result<Release> {
        let id = self.inner.id();
        {
            let mut state = self.inner.state();
            let exists = state
                .providers
                .iter()
                .any(|r| r.provider.name() == provider.name());
            invariant(
                !exists,
                &format!("search provider {} exists", provider.name()),
            )?;
            state.providers.push(Registered {
                id,
                provider: Arc::clone(&provider),
                subscription: None,
            });
        }
        match provider.scope() {
            SearchScope::Global => {
                let weak = Arc::downgrade(&self.inner);
                let subscription = provider.subscribe(Arc::new(move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.on_provider_changed(id);
                    }
                }));
                let unused = {
                    let mut state = self.inner.state();
                    match state.providers.iter_mut().find(|r| r.id == id) {
                        Some(reg) => {
                            reg.subscription = subscription;
                            None
                        }
                        None => subscription,
                    }
                };
                drop(unused);
                self.inner.trigger(Job::new(id, provider, None));
            }
            SearchScope::Repo => {
                let sessions: Vec<SearchSession> = self
                    .inner
                    .state()
                    .sessions
                    .values()
                    .map(|f| f.session.clone())
                    .collect();
                for s in &sessions {
                    self.inner
                        .trigger(Job::new(id, Arc::clone(&provider), Some(s)));
                }
            }
        }
        let weak = Arc::downgrade(&self.inner);
        Ok(Release::new(move || {
            if let Some(inner) = weak.upgrade() {
                inner.unregister(id);
            }
        }))
    }

    /// Refreshes the global providers and, with `session`, that session's repository providers
    /// (and keeps the session up to date from then on, see [`attach`](Self::attach)). Providers
    /// are listed concurrently; one that fails keeps its previous entries and is reported.
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout` from `o` (entries refreshed before stay). A failing provider is
    /// not an error: it is reported in [`RebuildReport::failures`].
    pub async fn rebuild(
        &self,
        session: Option<&SearchSession>,
        o: &CallOptions,
    ) -> Result<RebuildReport> {
        if let Some(reason) = o.cancel.reason() {
            return Err(reason);
        }
        if let Some(s) = session {
            self.attach(s).detach();
        }
        let deadline = match (o.timeout, &self.inner.clock) {
            (Some(t), Some(clock)) => Some(CancellationToken::with_timeout(clock.as_ref(), t)),
            _ => None,
        };
        let link = match &deadline {
            Some(d) => CancellationToken::linked(&[&o.cancel, d.token()]),
            None => CancellationToken::linked(&[&o.cancel]),
        };
        let opts = CallOptions::with_cancel(link.token().clone());
        let jobs = self.inner.jobs(session);
        {
            // A rebuild asks for a fresh listing: changes seen before it must be included.
            let mut state = self.inner.state();
            for job in &jobs {
                state.dirty.insert(job.key.clone());
            }
        }
        let weak = Arc::downgrade(&self.inner);
        // Every job joins its shared refresh before any of them runs (TS `Promise.all` over
        // async callbacks).
        let results = join_all(
            jobs.iter()
                .map(|job| {
                    let first = self.inner.refresh(job, &opts);
                    settle(weak.clone(), job.clone(), opts.clone(), first)
                })
                .collect(),
        )
        .await;
        if let Some(reason) = link.reason() {
            return Err(reason);
        }
        let mut report = RebuildReport::default();
        for (job, result) in jobs.iter().zip(results) {
            match result {
                Ok(n) => report.entries += n,
                Err(error) => report.failures.push(ProviderFailure {
                    provider: job.provider.name().to_owned(),
                    error,
                }),
            }
        }
        Ok(report)
    }

    /// Keeps `session`'s repository entries current: its `repo.changed` events refresh the
    /// providers whose `areas` they touch. Entries are not listed until
    /// [`rebuild`](Self::rebuild). Idempotent per session: attaching the same session again returns a
    /// guard of the same attachment. Releasing (or dropping) the guard stops following
    /// (entries stay, see [`forget`](Self::forget)); call `detach()` on it to follow until
    /// `forget`.
    pub fn attach(&self, session: &SearchSession) -> Release {
        let repo = session.id.clone();
        let known = self
            .inner
            .state()
            .sessions
            .get(&repo)
            .filter(|f| f.session.same_session(session))
            .map(|f| f.attachment);
        let attachment = if let Some(a) = known {
            a
        } else {
            let attachment = self.inner.id();
            let prior = self.inner.state().sessions.insert(
                repo.clone(),
                Followed {
                    session: session.clone(),
                    attachment,
                    subscription: None,
                },
            );
            drop(prior);
            let weak = Arc::downgrade(&self.inner);
            let on_repo = repo.clone();
            let subscription = session.events.on(move |e| {
                if let RepoEvent::Changed(c) = e
                    && let Some(inner) = weak.upgrade()
                {
                    inner.on_repo_changed(&on_repo, attachment, &c.areas);
                }
            });
            let unused = {
                let mut state = self.inner.state();
                match state
                    .sessions
                    .get_mut(&repo)
                    .filter(|f| f.attachment == attachment)
                {
                    Some(f) => {
                        f.subscription = Some(subscription);
                        None
                    }
                    None => Some(subscription),
                }
            };
            drop(unused);
            attachment
        };
        let weak = Arc::downgrade(&self.inner);
        Release::new(move || {
            if let Some(inner) = weak.upgrade() {
                inner.detach(&repo, attachment);
            }
        })
    }

    /// Stops following a repository and drops its entries (call when its session closes).
    pub fn forget(&self, id: &RepoId) {
        let taken = {
            let mut state = self.inner.state();
            state.segments.retain(|s| s.repo.as_ref() != Some(id));
            state.sessions.remove(id)
        };
        drop(taken);
    }

    /// Drives the background refreshes until none is left (TS `whenIdle`, for hosts and tests).
    pub async fn when_idle(&self) {
        self.inner.tasks.run_until_idle().await;
    }

    /// Drives the background refreshes until `cancel` is cancelled (what a host spawns).
    pub async fn run(&self, cancel: CancellationToken) {
        self.inner.tasks.run(cancel).await;
    }

    /// Drives the background refreshes while `fut` is pending; returns `fut`'s output.
    pub async fn drive_until<F: Future>(&self, fut: F) -> F::Output {
        self.inner.tasks.drive_until(fut).await
    }

    /// Stops following sessions and providers and drops all entries. Idempotent.
    pub fn dispose(&self) {
        let (sessions, providers) = {
            let mut state = self.inner.state();
            state.disposed = true;
            state.segments.clear();
            (
                std::mem::take(&mut state.sessions),
                std::mem::take(&mut state.providers),
            )
        };
        self.inner.life.cancel();
        drop(sessions);
        drop(providers);
    }

    /// Fuzzy search. `text` is split at white space; every word must match (in the label, or
    /// with a penalty in the detail and keywords), case-insensitively. An empty `text` lists
    /// entries in kind then alphabetical order. Hits are ordered by score, then kind, label
    /// length, label, id: the same index and query always give the same list.
    pub fn query(&self, text: &str, o: &SearchQueryOptions) -> Vec<SearchHit> {
        let limit = o
            .limit
            .unwrap_or(SEARCH_LIMIT.default)
            .clamp(1, SEARCH_LIMIT.max);
        let tokens = query_tokens(text);
        let scored = !tokens.is_empty();
        let kinds: Option<HashSet<SearchKind>> =
            o.kinds.as_ref().map(|k| k.iter().copied().collect());
        // The segments are shared: matching (and the caller's filter) runs without the lock.
        let segments: Vec<Arc<Vec<Stored>>> = self
            .inner
            .state()
            .segments
            .iter()
            .filter(|s| kinds.as_ref().is_none_or(|k| k.contains(&s.kind)))
            .filter(|s| match (&s.repo, &o.repo) {
                (Some(own), Some(wanted)) => own == wanted,
                _ => true,
            })
            .map(|s| Arc::clone(&s.items))
            .collect();
        let mut best: Vec<Candidate<'_>> = Vec::new();
        for stored in segments.iter().flat_map(|s| s.iter()) {
            if o.filter
                .as_ref()
                .is_some_and(|f| !f.is_satisfied_by(&stored.entry))
            {
                continue;
            }
            let score = if scored {
                match match_stored(stored, &tokens, false) {
                    Some((score, _)) => score,
                    None => continue,
                }
            } else {
                0
            };
            let candidate = Candidate { stored, score };
            if best.get(limit - 1).is_some_and(|worst| {
                compare_candidates(&candidate, worst, scored) != Ordering::Less
            }) {
                continue;
            }
            let at = best.partition_point(|c| {
                compare_candidates(c, &candidate, scored) != Ordering::Greater
            });
            best.insert(at, candidate);
            best.truncate(limit);
        }
        // Ranges are computed only for the hits that are returned.
        best.into_iter()
            .map(|c| SearchHit {
                entry: c.stored.entry.clone(),
                score: c.score,
                ranges: if scored {
                    match_stored(c.stored, &tokens, true)
                        .map(|(_, r)| r)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                },
            })
            .collect()
    }
}

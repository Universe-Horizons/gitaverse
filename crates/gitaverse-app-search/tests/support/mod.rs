//! Port of `search/__fixtures__/fakes.ts` (a scripted provider and entry builders) plus the
//! helpers the integration tests of this crate share.

#![allow(dead_code, reason = "each test file uses a subset")]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use futures_lite::future::{self, yield_now};
use gitaverse_app_search::{
    ChangeCallback, SearchEntry, SearchKind, SearchProvider, SearchScope, SearchSession,
};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Release, Result,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Options whose token is already cancelled.
pub(crate) fn cancelled() -> CallOptions {
    let c = CancellationToken::new();
    c.cancel();
    CallOptions::with_cancel(c)
}

/// The error code of a failed result (panics on success).
pub(crate) fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected an error").code()
}

/// The value of a successful result (panics with the error otherwise).
pub(crate) fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code(), e.message().fallback))
}

/// Runs a test body to completion.
pub(crate) fn run<F: Future<Output = ()>>(f: F) {
    smol::block_on(f);
}

/// Yields until `cond` holds (polled by a driver such as `SearchIndex::drive_until`).
pub(crate) async fn until(cond: impl Fn() -> bool) {
    while !cond() {
        yield_now().await;
    }
}

/// Polls `fut` and, once it is pending, runs `then` (TS: start a promise, `await
/// Promise.resolve()`, act, then await the promise).
pub(crate) async fn while_pending<T>(
    fut: impl Future<Output = T>,
    then: impl Future<Output = ()>,
) -> T {
    let (out, ()) = future::zip(fut, async {
        yield_now().await;
        then.await;
    })
    .await;
    out
}

/// An entry of `kind` whose label is its id (TS `entry`).
pub(crate) fn entry(kind: SearchKind, id: &str) -> SearchEntry {
    SearchEntry::new(kind, id, id)
}

/// An entry of `kind` with its own label.
pub(crate) fn labelled(kind: SearchKind, id: &str, label: &str) -> SearchEntry {
    SearchEntry::new(kind, id, label)
}

/// A scripted failure (TS `failure`).
pub(crate) fn failure() -> AppError {
    AppError::new(ErrorCode::GitFailed, Message::new("test.fail", "boom"))
}

/// A promise gate (TS `gate`): `wait` resolves once `open` was called.
#[derive(Debug, Default)]
pub(crate) struct Gate {
    opened: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

impl Gate {
    /// A closed gate.
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Opens the gate (TS `g.resolve(undefined)`).
    pub(crate) fn open(&self) {
        self.opened.store(true, Ordering::SeqCst);
        let wakers = std::mem::take(&mut *lock(&self.wakers));
        for w in wakers {
            w.wake();
        }
    }

    /// Resolves once the gate is open.
    pub(crate) fn wait(self: &Arc<Self>) -> GateWait {
        GateWait {
            gate: Arc::clone(self),
        }
    }
}

/// The future of [`Gate::wait`].
#[derive(Debug)]
pub(crate) struct GateWait {
    gate: Arc<Gate>,
}

impl Future for GateWait {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.gate.opened.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        lock(&self.gate.wakers).push(cx.waker().clone());
        if self.gate.opened.load(Ordering::SeqCst) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[derive(Default)]
struct Script {
    entries: Vec<SearchEntry>,
    calls: Vec<Option<SearchSession>>,
    fail_with: Option<AppError>,
    throw_with: Option<String>,
    gate: Option<Arc<Gate>>,
}

/// A provider whose entries, failures and timing the test controls (TS `FakeProvider`).
pub(crate) struct FakeProvider {
    name: String,
    kind: SearchKind,
    scope: SearchScope,
    areas: Option<Vec<ChangeArea>>,
    script: Mutex<Script>,
    aborted: Arc<AtomicUsize>,
    listeners: Arc<Mutex<Vec<(u64, ChangeCallback)>>>,
    next_listener: AtomicU64,
}

impl std::fmt::Debug for FakeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeProvider")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl FakeProvider {
    /// A global provider of `kind` named `name` with `entries`.
    pub(crate) fn new(name: &str, kind: SearchKind, entries: Vec<SearchEntry>) -> Arc<Self> {
        Self::with(name, kind, SearchScope::Global, None, entries)
    }

    /// A repository-scoped provider (`areas: None` refreshes on every change).
    pub(crate) fn repo(
        name: &str,
        kind: SearchKind,
        areas: Option<&[ChangeArea]>,
        entries: Vec<SearchEntry>,
    ) -> Arc<Self> {
        Self::with(name, kind, SearchScope::Repo, areas, entries)
    }

    fn with(
        name: &str,
        kind: SearchKind,
        scope: SearchScope,
        areas: Option<&[ChangeArea]>,
        entries: Vec<SearchEntry>,
    ) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            kind,
            scope,
            areas: areas.map(<[ChangeArea]>::to_vec),
            script: Mutex::new(Script {
                entries,
                ..Script::default()
            }),
            aborted: Arc::default(),
            listeners: Arc::default(),
            next_listener: AtomicU64::new(0),
        })
    }

    /// This provider as the index takes it.
    pub(crate) fn dyn_(self: &Arc<Self>) -> Arc<dyn SearchProvider> {
        Arc::clone(self) as Arc<dyn SearchProvider>
    }

    /// Replaces the entries.
    pub(crate) fn set_entries(&self, entries: Vec<SearchEntry>) {
        lock(&self.script).entries = entries;
    }

    /// When set, `list` fails with this error.
    pub(crate) fn fail_with(&self, e: Option<AppError>) {
        lock(&self.script).fail_with = e;
    }

    /// When set, `list` panics with this message (TS `throwWith`, a defect).
    pub(crate) fn throw_with(&self, msg: Option<&str>) {
        lock(&self.script).throw_with = msg.map(str::to_owned);
    }

    /// When set, `list` waits for the gate before answering (entries are read after the wait).
    pub(crate) fn set_gate(&self, gate: Option<Arc<Gate>>) {
        lock(&self.script).gate = gate;
    }

    /// Sessions `list` was called with, in order.
    pub(crate) fn calls(&self) -> Vec<Option<SearchSession>> {
        lock(&self.script).calls.clone()
    }

    /// Number of `list` calls.
    pub(crate) fn call_count(&self) -> usize {
        lock(&self.script).calls.len()
    }

    /// Aborts seen by `list` while waiting at the gate.
    pub(crate) fn aborted(&self) -> usize {
        self.aborted.load(Ordering::SeqCst)
    }

    /// Number of active `subscribe` callbacks.
    pub(crate) fn listeners(&self) -> usize {
        lock(&self.listeners).len()
    }

    /// Simulates a change of the provider's data.
    pub(crate) fn fire(&self) {
        let callbacks: Vec<ChangeCallback> = lock(&self.listeners)
            .iter()
            .map(|(_, f)| Arc::clone(f))
            .collect();
        for f in callbacks {
            f();
        }
    }
}

impl SearchProvider for FakeProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> SearchKind {
        self.kind
    }

    fn scope(&self) -> SearchScope {
        self.scope
    }

    fn areas(&self) -> Option<&[ChangeArea]> {
        self.areas.as_deref()
    }

    fn list<'a>(
        &'a self,
        session: Option<&'a SearchSession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        Box::pin(async move {
            let (throw, gate) = {
                let mut s = lock(&self.script);
                s.calls.push(session.cloned());
                (s.throw_with.clone(), s.gate.clone())
            };
            if let Some(msg) = throw {
                panic!("{msg}");
            }
            if let Some(gate) = gate {
                if !opts.cancel.is_cancelled() {
                    // TS: an `abort` listener counts the abort as it happens (the index may drop
                    // this listing right after cancelling it).
                    let counter = Arc::clone(&self.aborted);
                    let registration = opts.cancel.on_cancel(move |_| {
                        counter.fetch_add(1, Ordering::SeqCst);
                    });
                    let cancel = opts.cancel.clone();
                    future::or(gate.wait(), async move {
                        cancel.cancelled().await;
                    })
                    .await;
                    drop(registration);
                }
                if let Some(reason) = opts.cancel.reason() {
                    return Err(reason);
                }
            }
            let s = lock(&self.script);
            match &s.fail_with {
                Some(e) => Err(e.clone()),
                None => Ok(s.entries.clone()),
            }
        })
    }

    fn subscribe(&self, on_change: ChangeCallback) -> Option<Release> {
        let id = self.next_listener.fetch_add(1, Ordering::Relaxed);
        lock(&self.listeners).push((id, on_change));
        let listeners = Arc::clone(&self.listeners);
        Some(Release::new(move || {
            lock(&listeners).retain(|(l, _)| *l != id);
        }))
    }
}

/// The ids of hits (TS `ids`).
pub(crate) fn ids(hits: &[gitaverse_app_search::SearchHit]) -> Vec<String> {
    hits.iter().map(|h| h.entry.id.clone()).collect()
}

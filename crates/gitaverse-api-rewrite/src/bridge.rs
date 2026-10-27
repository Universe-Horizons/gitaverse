//! The banner bridge (TS `bridgeBanner`): watches the banner of every open repository (those
//! open now and those opened later; the watch of a closed one stops) and emits
//! `operation.changed` to the connections watching it.
//!
//! TS started each watch and let it read in the background. Libraries never spawn here
//! (rust-coding-standards.md §14.2), so the bridge runs every watch inside one future,
//! [`BannerBridge::run`], which the group hands to the server as a task (the server spawns it on
//! the host's spawner and cancels it on dispose).

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Poll, Waker};

use futures_lite::future;
use gitaverse_api::{EventScope, EventSink};
use gitaverse_application::{BannerListener, OperationBanner, RegistryEvent, RewriteOperation};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{BoxFuture, CancellationToken, Release};

use crate::dto;
use crate::dtos::OperationChangedPayload;
use crate::events::OperationChanged;
use crate::services::{BannerWatchHandle, RewriteApiServices, RewriteSessions};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct BridgeState {
    sink: Option<EventSink>,
    started: bool,
    released: bool,
    /// The watch of each repository, by id.
    watches: Vec<(String, Arc<dyn BannerWatchHandle>)>,
    /// Watches created but not yet run.
    to_run: Vec<Arc<dyn BannerWatchHandle>>,
    subscriptions: Vec<Release>,
    /// The task running [`BannerBridge::run`].
    waker: Option<Waker>,
}

struct BridgeInner {
    services: Arc<dyn RewriteApiServices>,
    sessions: Arc<dyn RewriteSessions>,
    state: Mutex<BridgeState>,
}

/// The banner bridge of a rewrite group: [`start`](Self::start) subscribes, [`run`](Self::run)
/// does the reading, [`release`](Self::release) stops everything. Cheap to clone (clones share
/// the bridge).
#[derive(Clone)]
pub struct BannerBridge {
    inner: Arc<BridgeInner>,
}

impl fmt::Debug for BannerBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = lock(&self.inner.state);
        f.debug_struct("BannerBridge")
            .field("watching", &st.watches.len())
            .field("released", &st.released)
            .finish_non_exhaustive()
    }
}

/// Starts a bridge emitting into `sink` (TS `bridgeBanner(deps, sink)`): the caller runs
/// [`BannerBridge::run`] on its executor and calls [`BannerBridge::release`] to stop.
pub fn bridge_banner(
    services: Arc<dyn RewriteApiServices>,
    sessions: Arc<dyn RewriteSessions>,
    sink: EventSink,
) -> BannerBridge {
    let bridge = BannerBridge::new(services, sessions);
    bridge.start(sink);
    bridge
}

impl BannerBridge {
    /// A bridge that has not started.
    pub fn new(services: Arc<dyn RewriteApiServices>, sessions: Arc<dyn RewriteSessions>) -> Self {
        Self {
            inner: Arc::new(BridgeInner {
                services,
                sessions,
                state: Mutex::new(BridgeState::default()),
            }),
        }
    }

    /// Watches every open repository and subscribes to `repo.opened` and `repo.closed`; events
    /// go to `sink`. Only the first call does something, and none after
    /// [`release`](Self::release).
    pub fn start(&self, sink: EventSink) {
        {
            let mut st = lock(&self.inner.state);
            if st.started || st.released {
                return;
            }
            st.started = true;
            st.sink = Some(sink);
        }
        let weak: Weak<BridgeInner> = Arc::downgrade(&self.inner);
        let subscription = self.inner.sessions.events().on(move |e| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            match e {
                RegistryEvent::Opened { summary } => inner.watch(&summary.id),
                RegistryEvent::Closed { id } => inner.unwatch(id.as_str()),
            }
        });
        {
            let mut st = lock(&self.inner.state);
            if st.released {
                drop(st);
                drop(subscription);
                return;
            }
            st.subscriptions.push(subscription);
        }
        for summary in self.inner.sessions.list() {
            self.inner.watch(&summary.id);
        }
    }

    /// Runs the watches (those created now and later) until the bridge is released or `cancel`
    /// is cancelled. A cancelled run leaves the watches subscribed; another run resumes them.
    pub async fn run(&self, cancel: CancellationToken) {
        let inner = Arc::clone(&self.inner);
        let token = cancel.clone();
        let mut running: Vec<BoxFuture<'static, ()>> = Vec::new();
        let drive = future::poll_fn(move |cx| {
            let pending = {
                let mut st = lock(&inner.state);
                if st.released {
                    return Poll::Ready(());
                }
                st.waker = Some(cx.waker().clone());
                std::mem::take(&mut st.to_run)
            };
            for watch in pending {
                let token = token.clone();
                running.push(Box::pin(async move { watch.run(token).await }));
            }
            running.retain_mut(|f| Pin::new(f).poll(cx).is_pending());
            Poll::Pending
        });
        future::or(drive, async {
            cancel.cancelled().await;
        })
        .await;
    }

    /// Stops every watch and unsubscribes (idempotent); [`run`](Self::run) returns.
    pub fn release(&self) {
        let (watches, subscriptions, waker) = {
            let mut st = lock(&self.inner.state);
            if st.released {
                return;
            }
            st.released = true;
            st.to_run.clear();
            st.sink = None;
            (
                std::mem::take(&mut st.watches),
                std::mem::take(&mut st.subscriptions),
                st.waker.take(),
            )
        };
        drop(subscriptions);
        for (_, watch) in watches {
            watch.release();
        }
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// The number of repositories watched.
    pub fn watching(&self) -> usize {
        lock(&self.inner.state).watches.len()
    }
}

impl BridgeInner {
    /// The listener of one repository: the first banner is only sent when an operation is in
    /// progress (a client asks `operation.state` when it opens a repository); every later
    /// change is sent, the return to `none` included.
    fn listener(id: &str, sink: EventSink) -> BannerListener {
        let id = id.to_owned();
        let first = AtomicBool::new(true);
        Arc::new(move |banner: &OperationBanner| {
            let initial = first.swap(false, Ordering::SeqCst);
            if initial && banner.kind == RewriteOperation::None {
                return;
            }
            sink.emit::<OperationChanged>(
                OperationChangedPayload {
                    repo_id: id.clone(),
                    banner: dto::banner(banner),
                },
                EventScope::repo(id.clone()),
            );
        })
    }

    fn watch(&self, id: &RepoId) {
        let key = id.as_str();
        let sink = {
            let st = lock(&self.state);
            if st.released || st.watches.iter().any(|(k, _)| k == key) {
                return;
            }
            match &st.sink {
                Some(sink) => sink.clone(),
                None => return,
            }
        };
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        // Created outside the lock: a watch may call its listener at once.
        let watch = self
            .services
            .watch_banner(&session, Self::listener(key, sink));
        let mut st = lock(&self.state);
        if st.released || st.watches.iter().any(|(k, _)| k == key) {
            drop(st);
            watch.release();
            return;
        }
        st.watches.push((key.to_owned(), Arc::clone(&watch)));
        st.to_run.push(watch);
        if let Some(waker) = &st.waker {
            waker.wake_by_ref();
        }
    }

    fn unwatch(&self, id: &str) {
        let watch = {
            let mut st = lock(&self.state);
            let Some(at) = st.watches.iter().position(|(k, _)| k == id) else {
                return;
            };
            let (_, watch) = st.watches.remove(at);
            st.to_run.retain(|w| !Arc::ptr_eq(w, &watch));
            watch
        };
        watch.release();
    }
}

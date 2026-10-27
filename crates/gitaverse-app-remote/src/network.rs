//! Running one network command: per-repository serialisation ([`NetworkGate`]), an askpass
//! session bound to the credential flow, proxy settings, progress forwarding and the
//! auth-failure hook (port of `remote/internal/network.ts`).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};

use futures_lite::StreamExt;
use futures_lite::future::{or, poll_fn};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    AskpassStarterPort, NetworkOperation, NetworkOptions, ProgressEvent, ProxySettings,
    StallTimeout,
};

use crate::credential_flow::{CredentialContext, CredentialRequestFlow};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Receives git's progress meters and messages (TS `onProgress`).
pub type ProgressListener = Arc<dyn Fn(&ProgressEvent) + Send + Sync>;

/// App-level proxy and CA settings read before every command (TS `proxy?: () => ...`).
pub type ProxySource = Arc<dyn Fn() -> Option<ProxySettings> + Send + Sync>;

#[derive(Default)]
struct GateState {
    /// Per key: the holder first, then the waiters in arrival order, each with its waker.
    queues: HashMap<String, VecDeque<(u64, Option<Waker>)>>,
}

#[derive(Default)]
struct GateInner {
    state: Mutex<GateState>,
    next: AtomicU64,
}

/// Serialises network commands per repository (two `git fetch` runs on one repository race for
/// the same ref locks and fail). FIFO; a waiter whose token is cancelled leaves the queue.
///
/// Deadlock rule: a gate holder never waits for the repository write lock (the fetch service
/// releases the gate before recording its journal entry), while command handlers that hold
/// the write lock may wait for the gate. Cloning shares the gate.
#[derive(Clone, Default)]
pub struct NetworkGate {
    inner: Arc<GateInner>,
}

impl fmt::Debug for NetworkGate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkGate")
            .field("keys", &lock(&self.inner.state).queues.len())
            .finish()
    }
}

/// One place in a key's queue; dropping it leaves the queue and wakes the next holder.
struct Ticket {
    inner: Arc<GateInner>,
    key: String,
    id: u64,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let waker = {
            let mut state = lock(&self.inner.state);
            let Some(queue) = state.queues.get_mut(&self.key) else {
                return;
            };
            queue.retain(|(i, _)| *i != self.id);
            let next = queue.front_mut().and_then(|(_, w)| w.take());
            if queue.is_empty() {
                state.queues.remove(&self.key);
            }
            next
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl NetworkGate {
    /// An empty gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `body` once every earlier holder of `key` is done.
    ///
    /// # Errors
    ///
    /// `body`'s error, or `Cancelled`/`Timeout` (the token's reason) when `opts.cancel` is
    /// cancelled before `body` starts (then `body` never runs).
    pub async fn run<T, F, Fut>(&self, key: &str, body: F, opts: &CallOptions) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        opts.cancel.check()?;
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.inner.state)
            .queues
            .entry(key.to_owned())
            .or_default()
            .push_back((id, None));
        let _ticket = Ticket {
            inner: Arc::clone(&self.inner),
            key: key.to_owned(),
            id,
        };
        let inner = Arc::clone(&self.inner);
        let turn = poll_fn(move |cx| {
            let mut state = lock(&inner.state);
            let Some(queue) = state.queues.get_mut(key) else {
                return Poll::Ready(());
            };
            if queue.front().is_some_and(|(i, _)| *i == id) {
                return Poll::Ready(());
            }
            if let Some((_, w)) = queue.iter_mut().find(|(i, _)| *i == id) {
                *w = Some(cx.waker().clone());
            }
            Poll::Pending
        });
        let cancel = opts.cancel.clone();
        or(
            async move {
                turn.await;
                Ok(())
            },
            async move { Err(cancel.cancelled().await) },
        )
        .await?;
        body().await
    }

    /// Whether `key` has a running or queued holder.
    pub fn busy(&self, key: &str) -> bool {
        lock(&self.inner.state).queues.contains_key(key)
    }
}

/// What every network command of this module shares (TS `NetworkRuntime`; the logger is the
/// `tracing` facade).
#[derive(Clone, Default)]
pub struct NetworkRuntime {
    /// Per-repository serialisation.
    pub gate: NetworkGate,
    /// Starts askpass sessions; none: prompts fail (`AuthFailed`).
    pub askpass: Option<Arc<dyn AskpassStarterPort>>,
    /// Where prompts go; none: no askpass session is started.
    pub credentials: Option<CredentialRequestFlow>,
    /// App-level proxy and CA settings for every command (F-084).
    pub proxy: Option<ProxySource>,
    /// The network watchdog.
    pub stall_timeout: StallTimeout,
}

impl fmt::Debug for NetworkRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkRuntime")
            .field("gate", &self.gate)
            .field("askpass", &self.askpass.is_some())
            .field("credentials", &self.credentials.is_some())
            .field("proxy", &self.proxy.is_some())
            .field("stall_timeout", &self.stall_timeout)
            .finish()
    }
}

/// Per-call input of [`run_network`] and [`with_network_options`].
#[derive(Clone, Default)]
pub struct NetworkCall {
    /// `fetch`, `pull`, `push`, `clone`, ... (credential events, logs).
    pub operation: String,
    /// The repository.
    pub repo_id: Option<String>,
    /// Cancellation and priority of the command.
    pub opts: CallOptions,
    /// Receives the progress events.
    pub on_progress: Option<ProgressListener>,
}

impl fmt::Debug for NetworkCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkCall")
            .field("operation", &self.operation)
            .field("repo_id", &self.repo_id)
            .field("opts", &self.opts)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

/// Runs `body` with askpass, proxy and watchdog options (and the call's cancellation and
/// priority as its `CallOptions`). Askpass is best effort: when the bridge cannot start, the
/// command runs without it (public remotes and SSH agents still work; a prompt then fails as
/// `AuthFailed`). On `AuthFailed` the answers this operation took from the remembered session
/// are forgotten, so the next attempt asks again. The askpass session and the credential scope
/// are released when `body` ends.
///
/// # Errors
///
/// `Cancelled`/`Timeout` when the call is already cancelled (nothing starts); otherwise
/// `body`'s error.
pub async fn with_network_options<R, F, Fut>(
    rt: &NetworkRuntime,
    call: &NetworkCall,
    body: F,
) -> Result<R>
where
    F: FnOnce(NetworkOptions, CallOptions) -> Fut,
    Fut: Future<Output = Result<R>>,
{
    call.opts.cancel.check()?;
    let scope = rt.credentials.as_ref().map(|c| {
        c.scope(CredentialContext {
            operation: call.operation.clone(),
            repo_id: call.repo_id.clone(),
        })
    });
    let mut session = None;
    if let (Some(scope), Some(askpass)) = (&scope, &rt.askpass) {
        match askpass.start(scope.handler(), &call.opts).await {
            Ok(s) => session = Some(s),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                op = call.operation.as_str(),
                "askpass unavailable"
            ),
        }
    }
    let network = NetworkOptions {
        askpass: session,
        stall_timeout: rt.stall_timeout,
        proxy: rt.proxy.as_ref().and_then(|p| p()),
    };
    let opts = CallOptions {
        cancel: call.opts.cancel.clone(),
        priority: call.opts.priority,
        ..CallOptions::default()
    };
    let result = body(network, opts).await;
    if let (Err(e), Some(scope)) = (&result, &scope)
        && e.code() == ErrorCode::AuthFailed
    {
        scope.auth_failed();
    }
    drop(scope);
    result
}

/// Starts a network operation through [`with_network_options`], forwarding its progress to
/// `call.on_progress` (a panicking listener is logged and git keeps running). The progress
/// stream is kept until the result settled: dropping it would kill the command.
///
/// # Errors
///
/// See [`with_network_options`]; otherwise the operation's error.
pub async fn run_network<R, F>(rt: &NetworkRuntime, call: &NetworkCall, start: F) -> Result<R>
where
    F: FnOnce(&NetworkOptions, &CallOptions) -> NetworkOperation<R>,
{
    with_network_options(rt, call, |network, opts| async move {
        let NetworkOperation {
            mut progress,
            result,
        } = start(&network, &opts);
        if let Some(forward) = &call.on_progress {
            while let Some(event) = progress.next().await {
                if catch_unwind(AssertUnwindSafe(|| forward(&event))).is_err() {
                    // Listener boundary (rust-coding-standards.md §5.6): a panicking progress
                    // listener is a defect of the caller; git keeps running.
                    tracing::error!(op = call.operation.as_str(), "progress listener threw");
                }
            }
        }
        let r = result.await;
        drop(progress);
        drop(network);
        r
    })
    .await
}

#[cfg(test)]
#[path = "network_tests.rs"]
mod tests;

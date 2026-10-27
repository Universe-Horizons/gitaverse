//! Call scoping (cancellation + deadline), error constructors, bounded concurrency and
//! per-session state (port of `queries/internal/call.ts`).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;

use futures_lite::future::poll_fn;
use gitaverse_app_session::GenerationClock;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, LinkedToken, Message, MessageParam,
    Priority, Result, TimeoutToken, TimerSource,
};
use serde::Serialize;

use crate::session_view::QuerySession;

/// Locks a std mutex, recovering from poisoning (rust-coding-standards.md §13.2).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The options handed to child calls plus what was allocated for them (released on drop).
pub(crate) struct CallScope {
    /// Options for child calls: the scoped token (the caller's, or linked with the deadline) and
    /// the effective priority.
    pub(crate) options: CallOptions,
    _link: Option<LinkedToken>,
    _deadline: Option<TimeoutToken>,
}

impl CallScope {
    /// Cancelled on the caller's cancellation or when the deadline elapses.
    pub(crate) fn cancel(&self) -> &CancellationToken {
        &self.options.cancel
    }
}

/// Scopes a public call. With a clock, `o.timeout` becomes one deadline for the whole call (a
/// timeout token linked with `o.cancel`); without one it is passed through to child calls,
/// which honour it individually.
pub(crate) fn call_scope(
    o: &CallOptions,
    clock: Option<&dyn TimerSource>,
    default_priority: Priority,
) -> CallScope {
    let priority = o.priority.unwrap_or(default_priority);
    let (Some(timeout), Some(clock)) = (o.timeout, clock) else {
        return CallScope {
            options: CallOptions {
                cancel: o.cancel.clone(),
                priority: Some(priority),
                timeout: o.timeout,
                correlation_id: o.correlation_id.clone(),
            },
            _link: None,
            _deadline: None,
        };
    };
    let deadline = CancellationToken::with_timeout(clock, timeout);
    let link = CancellationToken::linked(&[&o.cancel, deadline.token()]);
    CallScope {
        options: CallOptions {
            cancel: link.token().clone(),
            priority: Some(priority),
            timeout: None,
            correlation_id: o.correlation_id.clone(),
        },
        _link: Some(link),
        _deadline: Some(deadline),
    }
}

/// Runs `f` inside a [`call_scope`] with the scoped child options, releasing the scope however
/// `f` ends. An already cancelled call returns its reason without running `f`.
pub(crate) async fn scoped<T, Fut>(
    o: &CallOptions,
    clock: Option<&Arc<dyn TimerSource>>,
    default_priority: Priority,
    f: impl FnOnce(CallOptions) -> Fut,
) -> Result<T>
where
    Fut: Future<Output = Result<T>>,
{
    let scope = call_scope(o, clock.map(|c| &**c), default_priority);
    scope.cancel().check()?;
    let out = f(scope.options.clone()).await;
    drop(scope);
    out
}

/// `Some(reason)` when `token` is cancelled (TS `abortedResult`).
#[cfg(test)]
pub(crate) fn aborted(token: &CancellationToken) -> Option<AppError> {
    token.reason()
}

/// An error of `code` with a translatable message and parameters.
pub(crate) fn app_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    let mut message = Message::new(key, fallback);
    for (name, value) in params {
        message = message.with_param(name, value.clone());
    }
    AppError::new(code, message)
}

/// An `InvalidArgument` error.
pub(crate) fn invalid_argument(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    app_error(ErrorCode::InvalidArgument, key, fallback, params)
}

/// A numeric message parameter.
pub(crate) fn num(n: impl TryInto<i64>) -> MessageParam {
    MessageParam::Number(n.try_into().unwrap_or(i64::MAX))
}

type Worker<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Maps `items` through `f` with at most `limit` calls in flight; stops at the first `Err`
/// (in-flight calls finish, no new ones start) and returns it. The output keeps input order.
pub(crate) async fn map_limit<T, U, F, Fut>(items: &[T], limit: usize, f: F) -> Result<Vec<U>>
where
    T: Clone + Sync,
    U: Send,
    F: Fn(T, usize) -> Fut + Sync,
    Fut: Future<Output = Result<U>> + Send,
{
    let next = AtomicUsize::new(0);
    let failure: Mutex<Option<AppError>> = Mutex::new(None);
    let out: Mutex<Vec<Option<U>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    let worker = || async {
        loop {
            if lock(&failure).is_some() {
                return;
            }
            let index = next.fetch_add(1, Ordering::SeqCst);
            let Some(item) = items.get(index) else {
                return;
            };
            match f(item.clone(), index).await {
                Ok(value) => {
                    if let Some(slot) = lock(&out).get_mut(index) {
                        *slot = Some(value);
                    }
                }
                Err(e) => {
                    lock(&failure).get_or_insert(e);
                    return;
                }
            }
        }
    };
    let n = limit.min(items.len()).max(1);
    let mut workers: Vec<Worker<'_>> = (0..n).map(|_| Box::pin(worker()) as Worker<'_>).collect();
    poll_fn(|cx| {
        workers.retain_mut(|w| w.as_mut().poll(cx).is_pending());
        if workers.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    drop(workers);
    if let Some(e) = lock(&failure).take() {
        return Err(e);
    }
    let values = std::mem::take(&mut *lock(&out));
    values
        .into_iter()
        .map(|v| v.ok_or_else(|| AppError::internal("mapLimit: a slot was not filled")))
        .collect()
}

/// A process-unique number for a session (TS `tokenOf`): the address of its generation clock,
/// which lives as long as the session (keys of single-flight maps never collide between two
/// sessions that report the same id).
pub(crate) fn session_token(session: &QuerySession) -> usize {
    Arc::as_ptr(&session.generations).addr()
}

/// A stable cache-key text of a serialisable options record (keys sorted, absent fields
/// dropped), TS `stableKey`.
pub(crate) fn stable_key(value: &impl Serialize) -> String {
    let entries: BTreeMap<String, serde_json::Value> = match serde_json::to_value(value) {
        Ok(serde_json::Value::Object(map)) => {
            map.into_iter().filter(|(_, v)| !v.is_null()).collect()
        }
        _ => BTreeMap::new(),
    };
    let pairs: Vec<(String, serde_json::Value)> = entries.into_iter().collect();
    serde_json::to_string(&pairs).unwrap_or_default()
}

/// State kept per session without keeping the session alive (TS `WeakMap<QuerySession, S>`).
pub(crate) struct PerSession<S> {
    map: Mutex<HashMap<usize, (Weak<GenerationClock>, S)>>,
}

impl<S> Default for PerSession<S> {
    fn default() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
        }
    }
}

impl<S> PerSession<S> {
    /// Runs `f` on the state of `session`, creating it with `init` first (or replacing the state
    /// of a dead session whose address was reused).
    pub(crate) fn with<R>(
        &self,
        session: &QuerySession,
        init: impl FnOnce() -> S,
        f: impl FnOnce(&mut S) -> R,
    ) -> R {
        let key = session_token(session);
        let mut map = lock(&self.map);
        let alive = map
            .get(&key)
            .is_some_and(|(weak, _)| weak.as_ptr() == Arc::as_ptr(&session.generations));
        if !alive {
            map.retain(|_, (weak, _)| weak.strong_count() > 0);
        }
        let (_, state) = map
            .entry(key)
            .or_insert_with(|| (Arc::downgrade(&session.generations), init()));
        f(state)
    }

    /// Runs `f` on the state of `session` when it has one.
    pub(crate) fn existing<R>(
        &self,
        session: &QuerySession,
        f: impl FnOnce(&mut S) -> R,
    ) -> Option<R> {
        let key = session_token(session);
        let mut map = lock(&self.map);
        match map.get_mut(&key) {
            Some((weak, state)) if weak.as_ptr() == Arc::as_ptr(&session.generations) => {
                Some(f(state))
            }
            _ => None,
        }
    }
}

/// JavaScript's string order (UTF-16 code units), used where TS sorts with `<`.
pub(crate) fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

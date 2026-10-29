//! Single-flight with subscriber-counted cancellation (architecture.md §5): concurrent calls
//! with the same key share one underlying call, which is cancelled only when every caller has
//! left. Port of `packages/kernel/src/single-flight.ts`.
//!
//! No task is spawned: whichever caller polls drives the shared call, and wakes the others
//! when it completes.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};

use crate::call_options::{BoxFuture, CallOptions};
use crate::cancel::CancellationToken;
use crate::error::AppError;
use crate::release::Release;
use crate::result::Result;
use crate::wake::{WakerSet, lock};

static NEXT_WAITER: AtomicU64 = AtomicU64::new(0);

type FlightMap<K, T> = Mutex<HashMap<K, Arc<Flight<K, T>>>>;

struct FlightState<T> {
    future: Option<BoxFuture<'static, Result<T>>>,
    result: Option<Result<T>>,
    /// Callers still waiting.
    subscribers: usize,
    /// A caller is polling `future` right now (it is taken out of the state meanwhile).
    polling: bool,
    /// The future panicked while being polled.
    poisoned: bool,
}

struct Flight<K, T> {
    key: K,
    flights: Weak<FlightMap<K, T>>,
    token: CancellationToken,
    state: Mutex<FlightState<T>>,
    wakers: Arc<WakerSet>,
}

impl<K: Hash + Eq, T> Flight<K, T> {
    /// Removes this flight from the map if it is still the current flight of its key, so the
    /// next caller starts a new one. A superseded flight never evicts its successor.
    fn forget(&self) {
        let Some(flights) = self.flights.upgrade() else {
            return;
        };
        let removed = {
            let mut map = lock(&flights);
            let current = map
                .get(&self.key)
                .is_some_and(|f| std::ptr::eq(Arc::as_ptr(f), self));
            if current { map.remove(&self.key) } else { None }
        };
        // Dropped outside the lock: dropping a flight may drop arbitrary futures.
        drop(removed);
    }

    /// A caller leaves; the last one to leave before completion cancels the call.
    fn leave(&self, reason: AppError) {
        let last = {
            let mut state = lock(&self.state);
            state.subscribers = state.subscribers.saturating_sub(1);
            state.subscribers == 0 && state.result.is_none() && !state.poisoned
        };
        if last {
            self.forget();
            self.token.cancel_with(reason);
        }
    }
}

impl<K: Hash + Eq, T: Clone> Flight<K, T> {
    fn poll_shared(&self, waiter: u64, cx: &mut Context<'_>) -> Poll<Result<T>> {
        self.wakers.register(waiter, cx.waker());
        let future = {
            let mut state = lock(&self.state);
            if let Some(result) = &state.result {
                return Poll::Ready(result.clone());
            }
            if state.poisoned {
                return Poll::Ready(Err(poisoned()));
            }
            if state.polling {
                return Poll::Pending;
            }
            let Some(future) = state.future.take() else {
                return Poll::Pending;
            };
            state.polling = true;
            future
        };
        let mut future = future;
        let mut guard = PollGuard {
            flight: self,
            armed: true,
        };
        let waker = self.wakers.waker();
        let mut inner_cx = Context::from_waker(&waker);
        let poll = future.as_mut().poll(&mut inner_cx);
        guard.armed = false;
        drop(guard);
        match poll {
            Poll::Ready(result) => {
                {
                    let mut state = lock(&self.state);
                    state.result = Some(result.clone());
                    state.polling = false;
                }
                drop(future);
                self.forget();
                self.wakers.wake_all();
                Poll::Ready(result)
            }
            Poll::Pending => {
                let mut state = lock(&self.state);
                state.future = Some(future);
                state.polling = false;
                Poll::Pending
            }
        }
    }
}

fn poisoned() -> AppError {
    AppError::internal("the shared single-flight call panicked")
}

/// Marks the flight poisoned if polling its future unwinds, so the other callers get `Internal`
/// instead of waiting forever. Disarmed on the normal path.
struct PollGuard<'a, K: Hash + Eq, T> {
    flight: &'a Flight<K, T>,
    armed: bool,
}

impl<K: Hash + Eq, T> Drop for PollGuard<'_, K, T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        {
            let mut state = lock(&self.flight.state);
            state.poisoned = true;
            state.polling = false;
        }
        self.flight.forget();
        self.flight.wakers.wake_all();
    }
}

enum Status {
    Waiting(Option<Waker>),
    Left(AppError),
    Done,
}

struct Waiter<K, T> {
    id: u64,
    flight: Arc<Flight<K, T>>,
    status: Mutex<Status>,
}

impl<K: Hash + Eq, T> Waiter<K, T> {
    /// The caller's token was cancelled: it gets `reason` now and leaves the flight.
    fn cancel(&self, reason: &AppError) {
        let waker = {
            let mut status = lock(&self.status);
            let Status::Waiting(waker) = &mut *status else {
                return;
            };
            let waker = waker.take();
            *status = Status::Left(reason.clone());
            waker
        };
        self.flight.leave(reason.clone());
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Wraps a call so that concurrent calls with an equal key share one execution.
///
/// - The first caller of [`run`](Self::run) starts its call; later callers with the same key
///   join it until it completes (results are not cached afterwards).
/// - A caller whose `opts.cancel` is cancelled gets that reason (`Cancelled`, `Timeout`, ...)
///   immediately and leaves the flight; so does a caller that drops its future. The token passed
///   to the call is cancelled only when the last remaining caller leaves. A caller whose token
///   is never cancelled keeps the flight alive.
/// - Once a flight is cancelled, the next caller with that key starts a new one.
/// - A panic of the shared call (a defect) propagates to the caller that was polling it; the
///   other waiting callers get `Internal`.
///
/// `opts.timeout` and `opts.priority` are not interpreted here; pass a timeout token as
/// `opts.cancel`.
pub struct SingleFlight<K, T> {
    flights: Arc<FlightMap<K, T>>,
}

impl<K, T> Default for SingleFlight<K, T> {
    fn default() -> Self {
        Self {
            flights: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl<K, T> SingleFlight<K, T>
where
    K: Hash + Eq + Clone + Send + Sync + 'static,
    T: Clone + Send + 'static,
{
    /// An empty single-flight group.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of calls in flight.
    pub fn in_flight(&self) -> usize {
        lock(&self.flights).len()
    }

    /// Joins the call in flight for `key`, or starts `call(token)` (synchronously creating its
    /// future) when there is none. `call` is not invoked when `opts.cancel` is already
    /// cancelled.
    ///
    /// The returned future resolves with the shared result, or with the cancellation reason
    /// when `opts.cancel` is cancelled first.
    pub fn run<F, Fut>(&self, key: K, opts: &CallOptions, call: F) -> SingleFlightCall<K, T>
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        if let Some(reason) = opts.cancel.reason() {
            return SingleFlightCall {
                ready: Some(Err(reason)),
                waiter: None,
                registration: None,
            };
        }
        let existing = lock(&self.flights).get(&key).cloned();
        let flight = if let Some(flight) = existing {
            flight
        } else {
            let token = CancellationToken::new();
            let future: BoxFuture<'static, Result<T>> = Box::pin(call(token.clone()));
            let flight = Arc::new(Flight {
                key: key.clone(),
                flights: Arc::downgrade(&self.flights),
                token,
                state: Mutex::new(FlightState {
                    future: Some(future),
                    result: None,
                    subscribers: 0,
                    polling: false,
                    poisoned: false,
                }),
                wakers: Arc::default(),
            });
            let mut map = lock(&self.flights);
            Arc::clone(map.entry(key).or_insert(flight))
        };
        lock(&flight.state).subscribers += 1;
        let waiter = Arc::new(Waiter {
            id: NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
            flight,
            status: Mutex::new(Status::Waiting(None)),
        });
        let weak = Arc::downgrade(&waiter);
        let registration = opts.cancel.on_cancel(move |reason| {
            if let Some(waiter) = weak.upgrade() {
                waiter.cancel(reason);
            }
        });
        SingleFlightCall {
            ready: None,
            waiter: Some(waiter),
            registration: Some(registration),
        }
    }
}

impl<K, T> fmt::Debug for SingleFlight<K, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SingleFlight")
            .field("in_flight", &lock(&self.flights).len())
            .finish()
    }
}

/// One caller's view of a [`SingleFlight`] call. Dropping it before completion leaves the
/// flight (the last caller to leave cancels the shared call).
#[must_use = "futures do nothing unless polled; dropping the call leaves the flight"]
pub struct SingleFlightCall<K: Hash + Eq, T> {
    ready: Option<Result<T>>,
    waiter: Option<Arc<Waiter<K, T>>>,
    registration: Option<Release>,
}

// Only `Pin<&mut Self>` is handed out to poll; no field is structurally pinned.
impl<K: Hash + Eq, T> Unpin for SingleFlightCall<K, T> {}

impl<K: Hash + Eq, T: Clone> Future for SingleFlightCall<K, T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<T>> {
        if let Some(result) = self.ready.take() {
            return Poll::Ready(result);
        }
        let Some(waiter) = self.waiter.clone() else {
            return Poll::Ready(Err(AppError::internal(
                "single-flight call polled after completion",
            )));
        };
        {
            let mut status = lock(&waiter.status);
            match &mut *status {
                Status::Left(reason) => {
                    let reason = reason.clone();
                    *status = Status::Done;
                    drop(status);
                    self.finish();
                    return Poll::Ready(Err(reason));
                }
                Status::Done => {
                    return Poll::Ready(Err(AppError::internal(
                        "single-flight call polled after completion",
                    )));
                }
                Status::Waiting(waker) => *waker = Some(cx.waker().clone()),
            }
        }
        match waiter.flight.poll_shared(waiter.id, cx) {
            Poll::Ready(result) => {
                *lock(&waiter.status) = Status::Done;
                self.finish();
                Poll::Ready(result)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<K: Hash + Eq, T> SingleFlightCall<K, T> {
    fn finish(&mut self) {
        self.registration = None;
        if let Some(waiter) = self.waiter.take() {
            waiter.flight.wakers.remove(waiter.id);
        }
    }
}

impl<K: Hash + Eq, T> Drop for SingleFlightCall<K, T> {
    fn drop(&mut self) {
        self.registration = None;
        if let Some(waiter) = self.waiter.take() {
            let was_waiting = {
                let mut status = lock(&waiter.status);
                let waiting = matches!(*status, Status::Waiting(_));
                *status = Status::Done;
                waiting
            };
            waiter.flight.wakers.remove(waiter.id);
            if was_waiting {
                waiter.flight.leave(AppError::cancelled());
            }
        }
    }
}

impl<K: Hash + Eq, T> fmt::Debug for SingleFlightCall<K, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SingleFlightCall")
            .field("waiting", &self.waiter.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deferred::{Resolver, deferred};
    use crate::error::{ErrorCode, Message};
    use crate::test_util::poll_once;
    use proptest::prelude::*;
    use std::time::Duration;

    struct Call {
        token: CancellationToken,
        resolver: Resolver<Result<String>>,
    }

    #[derive(Default)]
    struct Harness {
        calls: Arc<Mutex<Vec<Call>>>,
        flight: SingleFlight<String, String>,
    }

    impl Harness {
        fn call(&self, key: &str, opts: &CallOptions) -> SingleFlightCall<String, String> {
            let calls = Arc::clone(&self.calls);
            self.flight.run(key.to_owned(), opts, move |token| {
                let (resolver, d) = deferred();
                calls.lock().unwrap().push(Call { token, resolver });
                async move {
                    d.await
                        .unwrap_or_else(|| Err(AppError::internal("dropped")))
                }
            })
        }

        fn plain(&self, key: &str) -> SingleFlightCall<String, String> {
            self.call(key, &CallOptions::default())
        }

        fn with(&self, key: &str, token: &CancellationToken) -> SingleFlightCall<String, String> {
            self.call(key, &CallOptions::with_cancel(token.clone()))
        }

        fn count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }

        fn resolve(&self, i: usize, r: Result<String>) {
            self.calls.lock().unwrap()[i].resolver.resolve(r);
        }

        fn token(&self, i: usize) -> CancellationToken {
            self.calls.lock().unwrap()[i].token.clone()
        }
    }

    #[expect(clippy::unnecessary_wraps, reason = "builds the expected Ok outcome")]
    fn ok(s: &str) -> Result<String> {
        Ok(s.to_owned())
    }

    fn code(r: &Result<String>) -> Option<ErrorCode> {
        r.as_ref().err().map(AppError::code)
    }

    #[test]
    fn dedupes_concurrent_calls_with_the_same_key() {
        let h = Harness::default();
        let a = h.plain("status");
        let b = h.plain("status");
        let c = h.plain("other");
        assert_eq!(h.count(), 2);
        assert_eq!(h.flight.in_flight(), 2);
        assert_eq!(format!("{:?}", h.flight), "SingleFlight { in_flight: 2 }");
        assert_eq!(format!("{a:?}"), "SingleFlightCall { waiting: true, .. }");
        h.resolve(0, ok("S"));
        h.resolve(1, ok("O"));
        assert_eq!(smol::block_on(a), ok("S"));
        assert_eq!(smol::block_on(b), ok("S"));
        assert_eq!(smol::block_on(c), ok("O"));
    }

    #[test]
    fn does_not_cache_after_settling() {
        let h = Harness::default();
        let a = h.plain("k");
        h.resolve(0, ok("1"));
        assert_eq!(smol::block_on(a), ok("1"));
        let b = h.plain("k");
        assert_eq!(h.count(), 2);
        h.resolve(1, ok("2"));
        assert_eq!(smol::block_on(b), ok("2"));
        assert_eq!(h.flight.in_flight(), 0);
    }

    #[test]
    fn shares_err_results_too() {
        let h = Harness::default();
        let a = h.plain("k");
        let b = h.plain("k");
        let failure = AppError::new(ErrorCode::IndexLocked, Message::new("l", "l"));
        h.resolve(0, Err(failure.clone()));
        assert_eq!(smol::block_on(a), Err(failure.clone()));
        assert_eq!(smol::block_on(b), Err(failure));
    }

    #[test]
    fn an_aborting_subscriber_gets_cancelled_the_call_continues_for_the_others() {
        let h = Harness::default();
        let (c1, c2) = (CancellationToken::new(), CancellationToken::new());
        let a = h.with("k", &c1);
        let b = h.with("k", &c2);
        c1.cancel();
        assert_eq!(code(&smol::block_on(a)), Some(ErrorCode::Cancelled));
        assert!(!h.token(0).is_cancelled());
        h.resolve(0, ok("done"));
        assert_eq!(smol::block_on(b), ok("done"));
    }

    #[test]
    fn aborts_the_underlying_call_only_when_every_subscriber_aborted() {
        let h = Harness::default();
        let tokens = [
            CancellationToken::new(),
            CancellationToken::new(),
            CancellationToken::new(),
        ];
        let results: Vec<_> = tokens.iter().map(|t| h.with("k", t)).collect();
        tokens[0].cancel();
        tokens[1].cancel();
        assert!(!h.token(0).is_cancelled());
        tokens[2].cancel_with(AppError::timeout(Duration::from_millis(10)));
        assert!(h.token(0).is_cancelled());
        let codes: Vec<_> = results
            .into_iter()
            .map(|r| code(&smol::block_on(r)))
            .collect();
        assert_eq!(
            codes,
            [
                Some(ErrorCode::Cancelled),
                Some(ErrorCode::Cancelled),
                Some(ErrorCode::Timeout)
            ]
        );
        // The aborted flight is forgotten: the next caller starts a fresh call.
        let _next = h.plain("k");
        assert_eq!(h.count(), 2);
        assert!(!h.token(1).is_cancelled());
    }

    #[test]
    fn a_subscriber_without_a_signal_keeps_the_flight_alive() {
        let h = Harness::default();
        let c = CancellationToken::new();
        let with_signal = h.with("k", &c);
        let without = h.plain("k");
        c.cancel();
        assert!(!h.token(0).is_cancelled());
        h.resolve(0, ok("v"));
        assert!(smol::block_on(with_signal).is_err());
        assert_eq!(smol::block_on(without), ok("v"));
    }

    #[test]
    fn returns_cancelled_immediately_for_an_already_aborted_signal_without_calling_fn() {
        let h = Harness::default();
        let c = CancellationToken::new();
        c.cancel();
        let r = smol::block_on(h.with("k", &c));
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        assert_eq!(h.count(), 0);
    }

    #[test]
    fn a_late_joiner_after_partial_aborts_still_shares_the_running_call() {
        let h = Harness::default();
        let (c1, c2) = (CancellationToken::new(), CancellationToken::new());
        let a = h.with("k", &c1);
        let _b = h.with("k", &c2);
        c1.cancel();
        let late = h.plain("k");
        assert_eq!(h.count(), 1);
        c2.cancel();
        assert!(!h.token(0).is_cancelled()); // `late` has no signal
        h.resolve(0, ok("x"));
        assert_eq!(smol::block_on(late), ok("x"));
        assert!(smol::block_on(a).is_err());
    }

    #[test]
    fn releases_abort_listeners_after_the_call_settles() {
        let h = Harness::default();
        let c = CancellationToken::new();
        let mut a = h.with("k", &c);
        assert_eq!(c.registration_count(), 1);
        h.resolve(0, ok("v"));
        assert_eq!(smol::block_on(&mut a), ok("v"));
        assert_eq!(c.registration_count(), 0);
        c.cancel();
    }

    #[test]
    fn propagates_a_panic_defect_to_the_polling_caller_and_internal_to_the_other_waiters() {
        let flight: SingleFlight<u32, u32> = SingleFlight::new();
        let c = CancellationToken::new();
        let (resolver, d) = deferred::<bool>();
        let start = |_| async move {
            assert!(d.await != Some(true), "defect");
            Ok(1)
        };
        let aborted = flight.run(1, &CallOptions::with_cancel(c.clone()), start);
        let mut waiting = flight.run(
            1,
            &CallOptions::with_cancel(CancellationToken::new()),
            |_| async { Ok(2) },
        );
        let plain = flight.run(1, &CallOptions::default(), |_| async { Ok(3) });
        c.cancel();
        resolver.resolve(true);
        assert!(smol::block_on(aborted).is_err());
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            smol::block_on(&mut waiting)
        }));
        assert!(polled.is_err());
        assert_eq!(
            smol::block_on(plain).unwrap_err().code(),
            ErrorCode::Internal
        );
    }

    #[test]
    fn a_defect_with_no_remaining_caller_is_dropped_with_the_call() {
        let h = Harness::default();
        let c = CancellationToken::new();
        let a = h.with("k", &c);
        c.cancel();
        assert!(smol::block_on(a).is_err());
        h.resolve(0, Err(AppError::internal("nobody listens")));
        assert_eq!(h.flight.in_flight(), 0);
    }

    #[test]
    fn passes_the_argument_and_an_abortable_signal_to_fn() {
        let flight: SingleFlight<(String, bool), String> = SingleFlight::new();
        let seen: Arc<Mutex<Option<CancellationToken>>> = Arc::default();
        let start = |repo: String, untracked: bool, seen: Arc<Mutex<Option<CancellationToken>>>| {
            move |token: CancellationToken| {
                *seen.lock().unwrap() = Some(token.clone());
                async move {
                    if !untracked {
                        return Ok(repo);
                    }
                    Err(token.cancelled().await)
                }
            }
        };
        let key = (String::from("r"), false);
        let r = smol::block_on(flight.run(
            key,
            &CallOptions::default(),
            start("r".to_owned(), false, Arc::clone(&seen)),
        ));
        assert_eq!(r, ok("r"));
        let c = CancellationToken::new();
        let mut p = flight.run(
            (String::from("r"), true),
            &CallOptions::with_cancel(c.clone()),
            start("r".to_owned(), true, Arc::clone(&seen)),
        );
        assert!(poll_once(&mut p).is_pending());
        c.cancel();
        assert!(smol::block_on(p).is_err());
        assert!(seen.lock().unwrap().as_ref().unwrap().is_cancelled());
    }

    #[test]
    fn a_superseded_flight_settling_late_does_not_evict_the_newer_flight() {
        let h = Harness::default();
        let c = CancellationToken::new();
        let first = h.with("k", &c);
        c.cancel(); // flight 1 is abandoned and forgotten
        assert!(smol::block_on(first).is_err());
        let second = h.plain("k");
        assert_eq!(h.count(), 2);
        h.resolve(0, ok("stale"));
        let third = h.plain("k");
        assert_eq!(h.count(), 2); // still joins flight 2
        h.resolve(1, ok("fresh"));
        assert_eq!(smol::block_on(second), ok("fresh"));
        assert_eq!(smol::block_on(third), ok("fresh"));
    }

    #[test]
    fn dropping_every_caller_cancels_the_call() {
        let h = Harness::default();
        let a = h.plain("k");
        let b = h.plain("k");
        drop(a);
        assert!(!h.token(0).is_cancelled());
        drop(b);
        assert!(h.token(0).is_cancelled());
        assert_eq!(h.flight.in_flight(), 0);
    }

    type StartedCall = (CancellationToken, Resolver<Result<u32>>);

    #[derive(Debug, Clone, Copy)]
    struct Subscriber {
        has_signal: bool,
        aborts: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Step {
        Abort(usize),
        Settle,
    }

    fn arb_case() -> impl Strategy<Value = (Vec<Subscriber>, Vec<Step>)> {
        prop::collection::vec(
            (any::<bool>(), any::<bool>())
                .prop_map(|(has_signal, aborts)| Subscriber { has_signal, aborts }),
            1..=6,
        )
        .prop_flat_map(|subs| {
            let mut steps: Vec<Step> = subs
                .iter()
                .enumerate()
                .filter(|(_, s)| s.aborts)
                .map(|(i, _)| Step::Abort(i))
                .collect();
            steps.push(Step::Settle);
            (Just(subs), Just(steps).prop_shuffle())
        })
    }

    proptest! {
        #[test]
        fn the_underlying_call_is_aborted_iff_every_subscriber_aborted_before_it_settled(
            (subscribers, steps) in arb_case(),
        ) {
            let calls: Arc<Mutex<Vec<StartedCall>>> = Arc::default();
            let flight: SingleFlight<&str, u32> = SingleFlight::new();
            let tokens: Vec<_> = subscribers.iter().map(|_| CancellationToken::new()).collect();
            let mut outcomes: Vec<_> = subscribers
                .iter()
                .zip(&tokens)
                .map(|(sub, token)| {
                    let opts = if sub.has_signal {
                        CallOptions::with_cancel(token.clone())
                    } else {
                        CallOptions::default()
                    };
                    let calls = Arc::clone(&calls);
                    Some(flight.run("k", &opts, move |t| {
                        let (resolver, d) = deferred();
                        calls.lock().unwrap().push((t, resolver));
                        async move { d.await.unwrap_or_else(|| Err(AppError::internal("dropped"))) }
                    }))
                })
                .collect();
            prop_assert_eq!(calls.lock().unwrap().len(), 1);
            let (call_token, resolver) = calls.lock().unwrap().remove(0);
            let mut results: Vec<Option<Result<u32>>> = vec![None; subscribers.len()];
            let mut settled = false;
            let mut aborted_before_settle = vec![false; subscribers.len()];
            for step in steps {
                match step {
                    Step::Abort(i) => {
                        if !settled && subscribers[i].has_signal {
                            aborted_before_settle[i] = true;
                        }
                        tokens[i].cancel();
                    }
                    Step::Settle => {
                        settled = true;
                        resolver.resolve(Ok(42));
                    }
                }
                for (i, outcome) in outcomes.iter_mut().enumerate() {
                    if let Some(call) = outcome
                        && let Poll::Ready(r) = poll_once(call)
                    {
                        results[i] = Some(r);
                        *outcome = None;
                    }
                }
            }
            let everyone_left = aborted_before_settle.iter().all(|a| *a);
            prop_assert_eq!(call_token.is_cancelled(), everyone_left);
            for (i, r) in results.iter().enumerate() {
                if aborted_before_settle[i] {
                    prop_assert!(matches!(r, Some(Err(_))));
                } else {
                    prop_assert_eq!(r, &Some(Ok(42)));
                }
            }
        }
    }
}

//! [`CancellationToken`]: the port of `AbortSignal` and the kernel signal helpers
//! (`onAbort`, `linkSignals`, `timeoutSignal`, `abortReason`, `throwIfAborted`) of
//! `packages/kernel/src/signals.ts`.
//!
//! A token carries its reason as an [`AppError`]: `Cancelled` for a plain [`cancel`], `Timeout`
//! for a deadline, so a consumer can tell the two apart.
//!
//! [`cancel`]: CancellationToken::cancel

use std::fmt;
use std::future::Future;
use std::ops::Deref;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use event_listener::Event;

use crate::call_options::TimerSource;
use crate::error::AppError;
use crate::release::Release;
use crate::result::Result;
use crate::wake::lock;

type Callback = Box<dyn FnOnce(&AppError) + Send>;

#[derive(Default)]
struct TokenState {
    reason: Option<AppError>,
    callbacks: Vec<(u64, Callback)>,
    next_id: u64,
}

#[derive(Default)]
struct TokenInner {
    state: Mutex<TokenState>,
    event: Event,
}

/// A cancellation signal shared by clones: once cancelled (with a reason) it stays cancelled.
///
/// Callbacks registered with [`on_cancel`](Self::on_cancel) run synchronously, in registration
/// order, on the thread that cancels; [`cancelled`](Self::cancelled) is the async way to wait.
#[derive(Clone, Default)]
pub struct CancellationToken {
    inner: Arc<TokenInner>,
}

impl CancellationToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels with reason [`AppError::cancelled`]. Later calls have no effect.
    pub fn cancel(&self) {
        self.cancel_with(AppError::cancelled());
    }

    /// Cancels with `reason` (for example [`AppError::timeout`]); returns `false` when the token
    /// was already cancelled, in which case the first reason is kept.
    pub fn cancel_with(&self, reason: AppError) -> bool {
        let (callbacks, reason) = {
            let mut state = lock(&self.inner.state);
            if state.reason.is_some() {
                return false;
            }
            let callbacks = std::mem::take(&mut state.callbacks);
            (callbacks, state.reason.insert(reason).clone())
        };
        self.inner.event.notify(usize::MAX);
        for (_, callback) in callbacks {
            callback(&reason);
        }
        true
    }

    /// Whether the token has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        lock(&self.inner.state).reason.is_some()
    }

    /// Why the token was cancelled (`Cancelled`, `Timeout`, ...), or `None` while it is not.
    pub fn reason(&self) -> Option<AppError> {
        lock(&self.inner.state).reason.clone()
    }

    /// `Ok(())` while not cancelled; the reason otherwise. Use at loop boundaries with `?`.
    ///
    /// # Errors
    ///
    /// The cancellation reason, `Cancelled` or `Timeout`.
    pub fn check(&self) -> Result<()> {
        match self.reason() {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    /// Resolves with the reason once the token is cancelled (immediately if it already is).
    pub fn cancelled(&self) -> impl Future<Output = AppError> + Send + 'static {
        let token = self.clone();
        async move {
            loop {
                if let Some(reason) = token.reason() {
                    return reason;
                }
                let listener = token.inner.event.listen();
                if let Some(reason) = token.reason() {
                    return reason;
                }
                listener.await;
            }
        }
    }

    /// Runs `callback` once when the token is cancelled; immediately (synchronously) if it
    /// already is. Dropping the returned handle detaches the callback.
    pub fn on_cancel(&self, callback: impl FnOnce(&AppError) + Send + 'static) -> Release {
        let id = {
            let mut state = lock(&self.inner.state);
            if let Some(reason) = state.reason.clone() {
                drop(state);
                callback(&reason);
                return Release::noop();
            }
            let id = state.next_id;
            state.next_id += 1;
            state.callbacks.push((id, Box::new(callback)));
            id
        };
        let weak = Arc::downgrade(&self.inner);
        Release::new(move || {
            if let Some(inner) = weak.upgrade() {
                // Dropped outside the lock: a callback may own handles of this token.
                let removed: Vec<(u64, Callback)> = {
                    let mut state = lock(&inner.state);
                    let (removed, kept) = std::mem::take(&mut state.callbacks)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    state.callbacks = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    /// Number of callbacks currently registered (diagnostics: long-lived tokens must not
    /// accumulate registrations).
    pub fn registration_count(&self) -> usize {
        lock(&self.inner.state).callbacks.len()
    }

    /// Whether `self` and `other` are clones of the same token.
    pub fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// A token cancelled when `self` is, with the same reason (it can also be cancelled on its
    /// own). See [`CancellationToken::linked`].
    pub fn child(&self) -> LinkedToken {
        Self::linked(&[self])
    }

    /// A token cancelled as soon as any source is, with that source's reason; already cancelled
    /// when a source is. With no sources it is only cancelled explicitly.
    ///
    /// Dropping the returned [`LinkedToken`] detaches it from the sources (it does not cancel
    /// it). The registrations are also removed once the linked token is cancelled, so
    /// long-lived sources do not accumulate them.
    pub fn linked(sources: &[&CancellationToken]) -> LinkedToken {
        let token = Self::new();
        let links: Arc<Mutex<Vec<Release>>> = Arc::default();
        for source in sources {
            if let Some(reason) = source.reason() {
                drop(std::mem::take(&mut *lock(&links)));
                token.cancel_with(reason);
                break;
            }
            let target = Arc::downgrade(&token.inner);
            let registration = source.on_cancel(move |reason| {
                if let Some(inner) = target.upgrade() {
                    CancellationToken { inner }.cancel_with(reason.clone());
                }
            });
            lock(&links).push(registration);
        }
        if !token.is_cancelled() {
            let detach = Arc::downgrade(&links);
            token
                .on_cancel(move |_| {
                    if let Some(links) = detach.upgrade() {
                        let registrations = std::mem::take(&mut *lock(&links));
                        drop(registrations);
                    }
                })
                .detach();
        }
        LinkedToken { token, links }
    }

    /// A token cancelled with [`AppError::timeout`] after `timeout` of `clock` time; already
    /// cancelled for a zero timeout. Dropping the returned [`TimeoutToken`] cancels the timer.
    pub fn with_timeout(clock: &dyn TimerSource, timeout: Duration) -> TimeoutToken {
        let token = Self::new();
        if timeout.is_zero() {
            token.cancel_with(AppError::timeout(Duration::ZERO));
            return TimeoutToken { token, timer: None };
        }
        let target: Weak<TokenInner> = Arc::downgrade(&token.inner);
        let timer = clock.set_timeout(
            timeout,
            Box::new(move || {
                if let Some(inner) = target.upgrade() {
                    CancellationToken { inner }.cancel_with(AppError::timeout(timeout));
                }
            }),
        );
        TimeoutToken {
            token,
            timer: Some(timer),
        }
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("reason", &self.reason().map(|r| r.code()))
            .finish()
    }
}

/// A token linked to sources (see [`CancellationToken::linked`]); a guard that detaches it from
/// them when dropped. Clones of the inner token stay valid but stop following the sources.
#[must_use = "dropping a LinkedToken detaches it from its sources"]
pub struct LinkedToken {
    token: CancellationToken,
    links: Arc<Mutex<Vec<Release>>>,
}

impl LinkedToken {
    /// The linked token.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Deref for LinkedToken {
    type Target = CancellationToken;

    fn deref(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for LinkedToken {
    fn drop(&mut self) {
        let registrations = std::mem::take(&mut *lock(&self.links));
        drop(registrations);
    }
}

impl fmt::Debug for LinkedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("LinkedToken").field(&self.token).finish()
    }
}

/// A token that times out (see [`CancellationToken::with_timeout`]); a guard that cancels the
/// timer when dropped.
#[must_use = "dropping a TimeoutToken cancels its timer"]
pub struct TimeoutToken {
    token: CancellationToken,
    timer: Option<Release>,
}

impl TimeoutToken {
    /// The token.
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Deref for TimeoutToken {
    type Target = CancellationToken;

    fn deref(&self) -> &CancellationToken {
        &self.token
    }
}

impl fmt::Debug for TimeoutToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeoutToken")
            .field("token", &self.token)
            .field("timer", &self.timer.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{ErrorCode, MessageParam};
    use crate::test_util::ManualClock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counter() -> (Arc<AtomicUsize>, impl FnOnce(&AppError) + Send + 'static) {
        let n = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&n);
        (n, move |_: &AppError| {
            c.fetch_add(1, Ordering::SeqCst);
        })
    }

    #[test]
    fn runs_once_on_abort() {
        let t = CancellationToken::new();
        let (n, f) = counter();
        let _h = t.on_cancel(f);
        t.cancel();
        t.cancel();
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn runs_synchronously_when_already_aborted() {
        let t = CancellationToken::new();
        t.cancel();
        let (n, f) = counter();
        let h = t.on_cancel(f);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(!h.is_armed());
        h.release();
    }

    #[test]
    fn release_detaches_and_is_idempotent() {
        let t = CancellationToken::new();
        let (n, f) = counter();
        let h = t.on_cancel(f);
        assert_eq!(t.registration_count(), 1);
        h.release();
        assert_eq!(t.registration_count(), 0);
        t.cancel();
        assert_eq!(n.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn release_after_the_abort_fired_is_a_no_op() {
        let t = CancellationToken::new();
        let h = t.on_cancel(|_| {});
        t.cancel();
        assert_eq!(t.registration_count(), 0);
        h.release();
        assert_eq!(t.registration_count(), 0);
    }

    #[test]
    fn aborts_when_any_source_aborts_with_that_reason() {
        let a = CancellationToken::new();
        let b = CancellationToken::new();
        let linked = CancellationToken::linked(&[&a, &b]);
        assert!(!linked.is_cancelled());
        let reason = AppError::timeout(Duration::from_millis(1));
        b.cancel_with(reason.clone());
        assert!(linked.is_cancelled());
        assert_eq!(linked.reason(), Some(reason.clone()));
        a.cancel_with(AppError::internal("later"));
        assert_eq!(linked.reason(), Some(reason));
    }

    #[test]
    fn is_already_aborted_when_a_source_is() {
        let a = CancellationToken::new();
        let b = CancellationToken::new();
        let first = AppError::internal("first");
        a.cancel_with(first.clone());
        let linked = CancellationToken::linked(&[&a, &b]);
        assert!(linked.is_cancelled());
        assert_eq!(linked.reason(), Some(first));
        assert_eq!(b.registration_count(), 0);
    }

    #[test]
    fn detaches_earlier_listeners_when_a_later_source_is_already_aborted() {
        let a = CancellationToken::new();
        let b = CancellationToken::new();
        b.cancel_with(AppError::internal("b"));
        let linked = CancellationToken::linked(&[&a, &b]);
        assert_eq!(linked.reason().unwrap().cause().unwrap().message, "b");
        assert_eq!(a.registration_count(), 0);
    }

    #[test]
    fn never_aborts_without_sources() {
        assert!(!CancellationToken::linked(&[]).is_cancelled());
    }

    #[test]
    fn release_removes_every_listener_from_the_sources_and_does_not_abort() {
        let a = CancellationToken::new();
        let b = CancellationToken::new();
        let linked = CancellationToken::linked(&[&a, &b]);
        let inner = linked.token().clone();
        assert_eq!(a.registration_count() + b.registration_count(), 2);
        drop(linked);
        assert_eq!(a.registration_count() + b.registration_count(), 0);
        a.cancel();
        assert!(!inner.is_cancelled());
    }

    #[test]
    fn detaches_the_other_sources_once_one_aborts() {
        let a = CancellationToken::new();
        let b = CancellationToken::new();
        let _linked = CancellationToken::linked(&[&a, &b]);
        a.cancel();
        assert_eq!(b.registration_count(), 0);
    }

    #[test]
    fn does_not_accumulate_listeners_on_a_long_lived_source() {
        let host = CancellationToken::new();
        for _ in 0..1000 {
            drop(CancellationToken::linked(&[&host]));
        }
        assert_eq!(host.registration_count(), 0);
    }

    #[test]
    fn child_follows_its_parent() {
        let parent = CancellationToken::new();
        let child = parent.child();
        child.cancel();
        assert!(!parent.is_cancelled());
        let other = parent.child();
        parent.cancel();
        assert_eq!(other.reason().map(|r| r.code()), Some(ErrorCode::Cancelled));
    }

    #[test]
    fn aborts_with_timeout_after_ms_of_clock_time() {
        let clock = ManualClock::new();
        let t = CancellationToken::with_timeout(&clock, Duration::from_millis(100));
        clock.advance(99);
        assert!(!t.is_cancelled());
        clock.advance(1);
        assert!(t.is_cancelled());
        let reason = t.reason().unwrap();
        assert_eq!(reason.code(), ErrorCode::Timeout);
        assert_eq!(
            reason.message().param("ms"),
            Some(&MessageParam::Number(100))
        );
    }

    #[test]
    fn release_cancels_the_timer() {
        let clock = ManualClock::new();
        let t = CancellationToken::with_timeout(&clock, Duration::from_millis(10));
        let inner = t.token().clone();
        assert_eq!(clock.pending_timers(), 1);
        drop(t);
        assert_eq!(clock.pending_timers(), 0);
        clock.advance(100);
        assert!(!inner.is_cancelled());
    }

    #[test]
    fn aborts_immediately_for_zero() {
        let clock = ManualClock::new();
        let t = CancellationToken::with_timeout(&clock, Duration::ZERO);
        assert!(t.is_cancelled());
        assert_eq!(t.reason().unwrap().code(), ErrorCode::Timeout);
        assert_eq!(clock.pending_timers(), 0);
    }

    #[test]
    fn reports_0_ms_for_a_zero_deadline() {
        let t = CancellationToken::with_timeout(&ManualClock::new(), Duration::ZERO);
        assert_eq!(
            t.reason().unwrap().message().param("ms"),
            Some(&MessageParam::Number(0))
        );
    }

    #[test]
    fn composes_with_linked_timeout_reason_propagates() {
        let clock = ManualClock::new();
        let user = CancellationToken::new();
        let t = CancellationToken::with_timeout(&clock, Duration::from_millis(5));
        let linked = CancellationToken::linked(&[&user, &t]);
        clock.advance(5);
        assert_eq!(linked.reason().unwrap().code(), ErrorCode::Timeout);
    }

    #[test]
    fn maps_a_plain_cancel_to_cancelled() {
        let c = CancellationToken::new();
        c.cancel();
        assert_eq!(c.reason().unwrap().code(), ErrorCode::Cancelled);
    }

    #[test]
    fn check_is_silent_before_abort() {
        assert!(CancellationToken::new().check().is_ok());
        let opts = crate::call_options::CallOptions::default();
        assert!(opts.cancel.check().is_ok());
    }

    #[test]
    fn check_returns_the_reason() {
        let c = CancellationToken::new();
        let reason = AppError::timeout(Duration::from_millis(3));
        c.cancel_with(reason.clone());
        assert_eq!(c.check(), Err(reason));
    }

    #[test]
    fn cancelled_resolves_with_the_reason() {
        let c = CancellationToken::new();
        let waiter = c.cancelled();
        let other = c.clone();
        let reason = smol::block_on(async move {
            let (r, ()) = futures_lite::future::zip(waiter, async move { other.cancel() }).await;
            r
        });
        assert_eq!(reason.code(), ErrorCode::Cancelled);
        assert_eq!(smol::block_on(c.cancelled()).code(), ErrorCode::Cancelled);
    }

    #[test]
    fn releasing_one_callback_keeps_the_others() {
        let token = CancellationToken::new();
        let (released_runs, released) = counter();
        let (kept_runs, kept) = counter();
        let first = token.on_cancel(released);
        let _second = token.on_cancel(kept);
        first.release();
        assert_eq!(token.registration_count(), 1);
        token.cancel();
        assert_eq!(released_runs.load(Ordering::SeqCst), 0);
        assert_eq!(kept_runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn same_as_is_true_only_for_clones() {
        let t = CancellationToken::new();
        assert!(t.same_as(&t.clone()));
        assert!(!t.same_as(&CancellationToken::new()));
    }

    #[test]
    fn the_guards_hand_out_the_token_they_follow() {
        let source = CancellationToken::new();
        let linked = source.child();
        assert!(linked.token().same_as(&linked));
        let clock = ManualClock::new();
        let timeout = CancellationToken::with_timeout(&clock, Duration::from_millis(1));
        assert!(timeout.token().same_as(&timeout));
        source.cancel();
        clock.advance(1);
        assert!(linked.token().is_cancelled());
        assert!(timeout.token().is_cancelled());
    }

    #[test]
    fn debug_shows_the_reason_code_only() {
        let t = CancellationToken::new();
        assert_eq!(format!("{t:?}"), "CancellationToken { reason: None }");
        let linked = t.child();
        let clock = ManualClock::new();
        let timeout = CancellationToken::with_timeout(&clock, Duration::from_millis(1));
        t.cancel_with(AppError::internal("secret detail"));
        assert_eq!(
            format!("{linked:?}"),
            "LinkedToken(CancellationToken { reason: Some(Internal) })"
        );
        assert_eq!(
            format!("{timeout:?}"),
            "TimeoutToken { token: CancellationToken { reason: None }, timer: true }"
        );
    }
}

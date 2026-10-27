//! Circuit breaker for hosting providers (port of `integrations/circuit-breaker.ts`): after
//! repeated transient failures (network errors, 5xx, timeouts, rate limits) calls fail fast for
//! a cool-down instead of hammering a provider that is down, then one probe call decides
//! whether to close again. Authentication and validation errors are answers, not outages, and
//! never trip it.

use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Result};
use gitaverse_ports::{
    ClockPort, HostedCiStatus, HostedForkSpec, HostedIssue, HostedIssuePatch, HostedIssueQuery,
    HostedIssueSpec, HostedMergeResult, HostedMergeSpec, HostedPage, HostedPageQuery,
    HostedPrQuery, HostedPrSpec, HostedPrTemplate, HostedPullRequest, HostedRepo, HostedRepoId,
    HostedRepoQuery, HostedRepoSpec, HostedReview, HostedReviewSpec, HostedSshKey, HostedUser,
    HostingForks, HostingIssues, HostingProviderPort, HostingPullRequests,
};
use serde::{Deserialize, Serialize};

use crate::support::{integration_error, millis};

/// `Closed`: calls pass; `Open`: calls fail fast; `HalfOpen`: one probe call passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CircuitState {
    /// Calls pass.
    Closed,
    /// Calls fail fast.
    Open,
    /// One probe call passes.
    HalfOpen,
}

/// Which errors count as failures.
pub type FailurePredicate = Arc<dyn Fn(&AppError) -> bool + Send + Sync>;

/// Options of [`CircuitBreaker`].
#[derive(Clone, Default)]
pub struct CircuitBreakerOptions {
    /// Consecutive transient failures that open the circuit (default 5, at least 1).
    pub failure_threshold: Option<u32>,
    /// Cool-down before a probe is allowed (default 30 s); doubles per failed probe.
    pub reset_timeout: Option<Duration>,
    /// Longest cool-down (default 10 minutes).
    pub max_reset_timeout: Option<Duration>,
    /// Which errors count as failures (default [`is_transient_failure`]).
    pub is_failure: Option<FailurePredicate>,
}

impl fmt::Debug for CircuitBreakerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircuitBreakerOptions")
            .field("failure_threshold", &self.failure_threshold)
            .field("reset_timeout", &self.reset_timeout)
            .field("max_reset_timeout", &self.max_reset_timeout)
            .field("is_failure", &self.is_failure.is_some())
            .finish()
    }
}

/// Events of a breaker (TS `CircuitEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CircuitEvent {
    /// `circuit.opened`: calls fail fast until `retry_at` (milliseconds since the epoch on the
    /// breaker's clock); `reason` is `failures`, `rateLimited` or `probeFailed`.
    Opened {
        /// The breaker's name (`providerId:host`).
        name: String,
        /// When a probe is allowed again.
        retry_at: u64,
        /// Why it opened.
        reason: String,
    },
    /// `circuit.halfOpened`: the cool-down elapsed; the next call is the probe.
    HalfOpened {
        /// The breaker's name.
        name: String,
    },
    /// `circuit.closed`: calls pass again.
    Closed {
        /// The breaker's name.
        name: String,
    },
}

impl CircuitEvent {
    /// The TS event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Opened { .. } => "circuit.opened",
            Self::HalfOpened { .. } => "circuit.halfOpened",
            Self::Closed { .. } => "circuit.closed",
        }
    }
}

/// Transient failures: retryable `Io`, `Timeout`, and rate limits.
pub fn is_transient_failure(e: &AppError) -> bool {
    match e.code() {
        ErrorCode::Timeout => true,
        ErrorCode::Io => e.is_retryable() || reason_of(e) == Some("rateLimited"),
        _ => false,
    }
}

/// Whether `e` is the fail-fast error of an open circuit.
pub fn is_circuit_open(e: &AppError) -> bool {
    e.code() == ErrorCode::Io && reason_of(e) == Some("circuitOpen")
}

fn reason_of(e: &AppError) -> Option<&str> {
    e.details().get("reason").and_then(|v| v.as_str())
}

fn retry_after_of(e: &AppError) -> Option<u64> {
    e.details()
        .get("retryAfterMs")
        .and_then(gitaverse_kernel::DetailValue::as_i64)
        .and_then(|v| u64::try_from(v).ok())
        .filter(|v| *v > 0)
}

#[derive(Debug)]
struct BreakerState {
    state: CircuitState,
    failures: u32,
    open_until: u64,
    reset: u64,
    probing: bool,
}

/// A circuit breaker over fallible async calls. Time comes from the injected clock.
pub struct CircuitBreaker {
    /// `providerId:host` for the registry's breakers.
    pub name: String,
    /// `circuit.opened`, `circuit.halfOpened`, `circuit.closed`.
    pub events: EventBus<CircuitEvent>,
    clock: Arc<dyn ClockPort>,
    threshold: u32,
    base_reset: u64,
    max_reset: u64,
    is_failure: FailurePredicate,
    state: Mutex<BreakerState>,
}

impl fmt::Debug for CircuitBreaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircuitBreaker")
            .field("name", &self.name)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

/// Clears the probe slot when the probe call ends, also when its future is dropped or panics
/// (TS `finally`).
struct ProbeSlot<'a> {
    breaker: &'a CircuitBreaker,
    armed: bool,
}

impl Drop for ProbeSlot<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.breaker.lock().probing = false;
        }
    }
}

impl CircuitBreaker {
    /// A closed breaker named `name`.
    pub fn new(
        name: impl Into<String>,
        clock: Arc<dyn ClockPort>,
        o: &CircuitBreakerOptions,
    ) -> Self {
        let base_reset = o.reset_timeout.map_or(30_000, millis).max(1);
        let max_reset = o.max_reset_timeout.map_or(600_000, millis).max(base_reset);
        Self {
            name: name.into(),
            events: EventBus::new(),
            clock,
            threshold: o.failure_threshold.unwrap_or(5).max(1),
            base_reset,
            max_reset,
            is_failure: o
                .is_failure
                .clone()
                .unwrap_or_else(|| Arc::new(is_transient_failure)),
            state: Mutex::new(BreakerState {
                state: CircuitState::Closed,
                failures: 0,
                open_until: 0,
                reset: base_reset,
                probing: false,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BreakerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> u64 {
        millis(self.clock.now())
    }

    /// The current state (an elapsed cool-down reads as `HalfOpen`).
    pub fn state(&self) -> CircuitState {
        let now = self.now();
        let s = self.lock();
        if s.state == CircuitState::Open && now >= s.open_until {
            CircuitState::HalfOpen
        } else {
            s.state
        }
    }

    /// Consecutive failures counted while closed.
    pub fn failures(&self) -> u32 {
        self.lock().failures
    }

    /// Runs `call` unless the circuit is open.
    ///
    /// # Errors
    ///
    /// `call`'s error; `Io` (`retryable`, `details.reason: circuitOpen`,
    /// `details.retryAfterMs`) while open or while another probe is running.
    pub async fn run<T, F, Fut>(&self, call: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let now = self.now();
        let (was_probe, half_opened) = {
            let mut s = self.lock();
            let mut half_opened = false;
            if s.state == CircuitState::Open {
                if now < s.open_until || s.probing {
                    return Err(self.open_error(now, s.open_until));
                }
                s.state = CircuitState::HalfOpen;
                half_opened = true;
            }
            if s.state == CircuitState::HalfOpen {
                if s.probing {
                    return Err(self.open_error(now, s.open_until));
                }
                s.probing = true;
            }
            (s.state == CircuitState::HalfOpen, half_opened)
        };
        if half_opened {
            self.emit(&CircuitEvent::HalfOpened {
                name: self.name.clone(),
            });
        }
        let slot = ProbeSlot {
            breaker: self,
            armed: was_probe,
        };
        let r = call().await;
        drop(slot);
        self.record(&r, was_probe);
        r
    }

    /// Forces the circuit closed (after the user fixed a setting, for example).
    pub fn reset(&self) {
        let was = {
            let mut s = self.lock();
            let was = s.state;
            s.state = CircuitState::Closed;
            s.failures = 0;
            s.reset = self.base_reset;
            s.probing = false;
            was
        };
        if was != CircuitState::Closed {
            self.emit(&CircuitEvent::Closed {
                name: self.name.clone(),
            });
        }
    }

    fn record<T>(&self, r: &Result<T>, was_probe: bool) {
        let failure = match r {
            Ok(_) => None,
            Err(e) => Some(e).filter(|e| (self.is_failure)(e)),
        };
        let Some(e) = failure else {
            // Cancellation says nothing about the provider: a probe that was cancelled
            // re-opens nothing and closes nothing.
            if let Err(e) = r
                && e.code() == ErrorCode::Cancelled
            {
                if was_probe {
                    self.lock().state = CircuitState::Open;
                }
                return;
            }
            let closed = {
                let mut s = self.lock();
                s.failures = 0;
                if s.state == CircuitState::Closed {
                    false
                } else {
                    s.state = CircuitState::Closed;
                    s.reset = self.base_reset;
                    true
                }
            };
            if closed {
                self.emit(&CircuitEvent::Closed {
                    name: self.name.clone(),
                });
            }
            return;
        };
        let retry_after = retry_after_of(e);
        let rate_limited = reason_of(e) == Some("rateLimited");
        let opened = {
            let mut s = self.lock();
            if was_probe {
                s.reset = self.max_reset.min(s.reset.saturating_mul(2));
                let reset = s.reset;
                Some(self.open(&mut s, retry_after.unwrap_or(reset), "probeFailed"))
            } else {
                s.failures += 1;
                let reset = s.reset;
                if rate_limited {
                    Some(self.open(&mut s, retry_after.unwrap_or(reset), "rateLimited"))
                } else if s.failures >= self.threshold {
                    Some(self.open(&mut s, retry_after.unwrap_or(reset), "failures"))
                } else {
                    None
                }
            }
        };
        if let Some(event) = opened {
            self.emit(&event);
        }
    }

    fn open(&self, s: &mut BreakerState, ms: u64, reason: &str) -> CircuitEvent {
        s.state = CircuitState::Open;
        s.open_until = self.now().saturating_add(ms);
        CircuitEvent::Opened {
            name: self.name.clone(),
            retry_at: s.open_until,
            reason: reason.to_owned(),
        }
    }

    fn open_error(&self, now: u64, open_until: u64) -> AppError {
        let retry_after_ms = open_until.saturating_sub(now);
        integration_error(
            ErrorCode::Io,
            "integration.circuitOpen",
            "The hosting service {name} is not responding; retrying later.",
        )
        .with_detail("reason", "circuitOpen")
        .with_detail("retryAfterMs", retry_after_ms)
        .with_detail("name", self.name.as_str())
        .retryable(true)
    }

    fn emit(&self, event: &CircuitEvent) {
        // Listener boundary (rust-coding-standards.md §5.6): listener defects must not break
        // the call path (TS swallows them: the bus has no logger of its own).
        if catch_unwind(AssertUnwindSafe(|| self.events.emit(event))).is_err() {
            tracing::debug!(event = event.name(), "circuit listener threw");
        }
    }
}

/// A provider whose every network call goes through a breaker (TS `withCircuitBreaker`).
struct GuardedProvider {
    port: Arc<dyn HostingProviderPort>,
    breaker: Arc<CircuitBreaker>,
}

/// Wraps every network call of `port` in `breaker` (Decorator). `id` and `matches` pass
/// through.
pub fn with_circuit_breaker(
    port: Arc<dyn HostingProviderPort>,
    breaker: Arc<CircuitBreaker>,
) -> Arc<dyn HostingProviderPort> {
    Arc::new(GuardedProvider { port, breaker })
}

impl HostingProviderPort for GuardedProvider {
    fn id(&self) -> &str {
        self.port.id()
    }

    fn matches(&self, host: &str) -> bool {
        self.port.matches(host)
    }

    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(self.breaker.run(move || self.port.current_user(opts)))
    }

    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.breaker.run(move || self.port.repos(query, opts)))
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.breaker.run(move || self.port.repo(id, opts)))
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.breaker.run(move || self.port.create_repo(spec, opts)))
    }

    fn pull_requests(&self) -> &dyn HostingPullRequests {
        self
    }

    fn issues(&self) -> &dyn HostingIssues {
        self
    }

    fn ci_status<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        reference: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedCiStatus>> {
        Box::pin(
            self.breaker
                .run(move || self.port.ci_status(repo, reference, opts)),
        )
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(self.breaker.run(move || self.port.templates(repo, opts)))
    }

    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(
            self.breaker
                .run(move || self.port.upload_ssh_key(title, public_key, opts)),
        )
    }
}

impl HostingForks for GuardedProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(
            self.breaker
                .run(move || self.port.forks().list(repo, page, opts)),
        )
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(
            self.breaker
                .run(move || self.port.forks().create(repo, spec, opts)),
        )
    }
}

impl HostingPullRequests for GuardedProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(
            self.breaker
                .run(move || self.port.pull_requests().list(repo, query, opts)),
        )
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(
            self.breaker
                .run(move || self.port.pull_requests().get(repo, number, opts)),
        )
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(
            self.breaker
                .run(move || self.port.pull_requests().create(repo, spec, opts)),
        )
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(
            self.breaker
                .run(move || self.port.pull_requests().merge(repo, number, spec, opts)),
        )
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(
            self.breaker
                .run(move || self.port.pull_requests().review(repo, number, spec, opts)),
        )
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(
            self.breaker
                .run(move || self.port.pull_requests().diff(repo, number, opts)),
        )
    }
}

impl HostingIssues for GuardedProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedIssueQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(
            self.breaker
                .run(move || self.port.issues().list(repo, query, opts)),
        )
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(
            self.breaker
                .run(move || self.port.issues().get(repo, number, opts)),
        )
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(
            self.breaker
                .run(move || self.port.issues().create(repo, spec, opts)),
        )
    }

    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(
            self.breaker
                .run(move || self.port.issues().update(repo, number, patch, opts)),
        )
    }
}

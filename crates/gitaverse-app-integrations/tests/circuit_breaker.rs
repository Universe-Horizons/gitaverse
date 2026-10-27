//! Port of `integrations/circuit-breaker.test.ts`: `CircuitBreaker` and
//! `with_circuit_breaker`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::poll_once;
use gitaverse_app_integrations::{
    CircuitBreaker, CircuitBreakerOptions, CircuitEvent, CircuitState, is_circuit_open,
    is_transient_failure, with_circuit_breaker,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, Secret, deferred,
};
use gitaverse_ports::{
    HostedForkSpec, HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedMergeMethod,
    HostedMergeSpec, HostedPageQuery, HostedPrHead, HostedPrQuery, HostedPrSpec, HostedRepoId,
    HostedRepoQuery, HostedRepoSpec, HostedReviewEvent, HostedReviewSpec, ProviderContext,
    TokenSource,
};
use gitaverse_testing::{FakeClock, FakeHttpClient};
use support::{FakeHostingWorld, block, code_of, fake_connection, lock};

fn io(retryable: bool) -> AppError {
    AppError::new(ErrorCode::Io, Message::new("k", "down")).retryable(retryable)
}

fn code(c: ErrorCode) -> AppError {
    AppError::new(c, Message::new("k", "x"))
}

struct Setup {
    clock: FakeClock,
    b: CircuitBreaker,
    events: Arc<Mutex<Vec<String>>>,
    calls: AtomicU32,
    _listener: gitaverse_kernel::Release,
}

impl Setup {
    fn call(&self, r: Result<u32>) -> Result<u32> {
        block(self.b.run(|| {
            self.calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(r)
        }))
    }

    fn events(&self) -> Vec<String> {
        lock(&self.events).clone()
    }
}

fn setup(o: CircuitBreakerOptions) -> Setup {
    let clock = FakeClock::new();
    let b = CircuitBreaker::new(
        "fake:host",
        Arc::new(clock.clone()),
        &CircuitBreakerOptions {
            failure_threshold: o.failure_threshold.or(Some(3)),
            reset_timeout: o.reset_timeout.or(Some(Duration::from_secs(1))),
            ..o
        },
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let listener = b.events.on(move |e| {
        let reason = match e {
            CircuitEvent::Opened { reason, .. } => reason.clone(),
            _ => String::new(),
        };
        lock(&sink).push(format!("{}:{reason}", e.name()));
    });
    Setup {
        clock,
        b,
        events,
        calls: AtomicU32::new(0),
        _listener: listener,
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn classifies_transient_failures() {
    assert!(is_transient_failure(&io(true)));
    assert!(!is_transient_failure(&io(false)));
    assert!(is_transient_failure(
        &io(false).with_detail("reason", "rateLimited")
    ));
    assert!(is_transient_failure(&code(ErrorCode::Timeout)));
    assert!(!is_transient_failure(&code(ErrorCode::AuthFailed)));
}

#[test]
fn opens_after_the_threshold_of_consecutive_transient_failures_and_fails_fast() {
    let s = setup(CircuitBreakerOptions::default());
    for _ in 0..3 {
        assert_eq!(code_of(&s.call(Err(io(true)))), ErrorCode::Io);
    }
    assert_eq!(s.b.state(), CircuitState::Open);
    let fast = s.call(Ok(1));
    let e = fast.unwrap_err();
    assert!(is_circuit_open(&e));
    assert!(e.is_retryable());
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(1000)
    );
    assert_eq!(s.calls.load(Ordering::SeqCst), 3);
    assert_eq!(s.events(), ["circuit.opened:failures"]);
}

#[test]
fn a_success_resets_the_failure_count_non_transient_errors_do_not_count() {
    let s = setup(CircuitBreakerOptions::default());
    let _ = s.call(Err(io(true)));
    let _ = s.call(Err(io(true)));
    let _ = s.call(Ok(1));
    assert_eq!(s.b.failures(), 0);
    let _ = s.call(Err(code(ErrorCode::AuthFailed)));
    let _ = s.call(Err(code(ErrorCode::NotFound)));
    let _ = s.call(Err(io(true)));
    let _ = s.call(Err(io(true)));
    assert_eq!(s.b.state(), CircuitState::Closed);
}

#[test]
fn half_opens_after_the_cool_down_a_successful_probe_closes_it() {
    let s = setup(CircuitBreakerOptions::default());
    for _ in 0..3 {
        let _ = s.call(Err(io(true)));
    }
    s.clock.advance(ms(999));
    assert_eq!(s.b.state(), CircuitState::Open);
    s.clock.advance(ms(1));
    assert_eq!(s.b.state(), CircuitState::HalfOpen);
    assert!(s.call(Ok(7)).is_ok());
    assert_eq!(s.b.state(), CircuitState::Closed);
    assert_eq!(
        s.events(),
        [
            "circuit.opened:failures",
            "circuit.halfOpened:",
            "circuit.closed:"
        ]
    );
}

#[test]
fn a_failed_probe_re_opens_with_a_doubled_cool_down_capped() {
    let s = setup(CircuitBreakerOptions {
        max_reset_timeout: Some(ms(3000)),
        ..CircuitBreakerOptions::default()
    });
    for _ in 0..3 {
        let _ = s.call(Err(io(true)));
    }
    s.clock.advance(ms(1000));
    let _ = s.call(Err(io(true)));
    assert_eq!(s.b.state(), CircuitState::Open);
    s.clock.advance(ms(1999));
    assert_eq!(s.b.state(), CircuitState::Open);
    s.clock.advance(ms(1));
    let _ = s.call(Err(io(true)));
    s.clock.advance(ms(2999));
    assert_eq!(s.b.state(), CircuitState::Open);
    s.clock.advance(ms(1));
    assert_eq!(s.b.state(), CircuitState::HalfOpen);
    assert_eq!(
        s.events()
            .iter()
            .filter(|e| *e == "circuit.opened:probeFailed")
            .count(),
        2
    );
}

#[test]
fn only_one_probe_runs_at_a_time_others_fail_fast() {
    let s = setup(CircuitBreakerOptions::default());
    for _ in 0..3 {
        let _ = s.call(Err(io(true)));
    }
    s.clock.advance(ms(1000));
    let (release, answer) = deferred::<Result<u32>>();
    let mut probe = Box::pin(s.b.run(|| async move { answer.await.unwrap() }));
    assert!(block(poll_once(&mut probe)).is_none());
    assert!(s.call(Ok(2)).is_err());
    release.resolve(Ok(1));
    assert!(block(probe).is_ok());
    assert_eq!(s.b.state(), CircuitState::Closed);
}

#[test]
fn a_cancelled_probe_neither_closes_nor_re_opens_for_longer() {
    let s = setup(CircuitBreakerOptions::default());
    for _ in 0..3 {
        let _ = s.call(Err(io(true)));
    }
    s.clock.advance(ms(1000));
    let _ = s.call(Err(code(ErrorCode::Cancelled)));
    assert_eq!(s.b.state(), CircuitState::HalfOpen);
    assert!(s.call(Ok(1)).is_ok());
    assert_eq!(s.b.state(), CircuitState::Closed);
}

#[test]
fn cancellation_while_closed_resets_nothing_and_counts_nothing() {
    let s = setup(CircuitBreakerOptions::default());
    let _ = s.call(Err(io(true)));
    let _ = s.call(Err(code(ErrorCode::Cancelled)));
    assert_eq!(s.b.failures(), 1);
    assert_eq!(s.b.state(), CircuitState::Closed);
}

#[test]
fn a_rate_limit_opens_at_once_until_retry_after_ms() {
    let s = setup(CircuitBreakerOptions::default());
    let _ = s.call(Err(io(true)
        .with_detail("reason", "rateLimited")
        .with_detail("retryAfterMs", 5000)));
    assert_eq!(s.b.state(), CircuitState::Open);
    s.clock.advance(ms(4999));
    assert_eq!(s.b.state(), CircuitState::Open);
    s.clock.advance(ms(1));
    assert_eq!(s.b.state(), CircuitState::HalfOpen);
    assert_eq!(s.events(), ["circuit.opened:rateLimited"]);
}

#[test]
fn a_rate_limit_without_retry_after_uses_the_cool_down() {
    let s = setup(CircuitBreakerOptions::default());
    let _ = s.call(Err(io(true)
        .with_detail("reason", "rateLimited")
        .with_detail("retryAfterMs", -3)));
    s.clock.advance(ms(1000));
    assert_eq!(s.b.state(), CircuitState::HalfOpen);
}

async fn defect() -> Result<u32> {
    panic!("defect")
}

#[test]
fn a_throwing_call_releases_the_probe_slot_and_rethrows() {
    let s = setup(CircuitBreakerOptions::default());
    for _ in 0..3 {
        let _ = s.call(Err(io(true)));
    }
    s.clock.advance(ms(1000));
    let thrown = catch_unwind(AssertUnwindSafe(|| block(s.b.run(defect))));
    assert!(thrown.is_err());
    assert!(s.call(Ok(1)).is_ok());
}

#[test]
fn reset_closes_a_throwing_listener_does_not_break_calls() {
    let s = setup(CircuitBreakerOptions::default());
    let _l = s.b.events.on(|e| {
        if matches!(e, CircuitEvent::Opened { .. }) {
            panic!("listener");
        }
    });
    for _ in 0..3 {
        let _ = s.call(Err(io(true)));
    }
    assert_eq!(s.b.state(), CircuitState::Open);
    s.b.reset();
    assert_eq!(s.b.state(), CircuitState::Closed);
    s.b.reset();
    assert_eq!(
        s.events()
            .iter()
            .filter(|e| *e == "circuit.closed:")
            .count(),
        1
    );
}

#[test]
fn a_custom_failure_predicate_and_defaults() {
    let clock = FakeClock::new();
    let b = CircuitBreaker::new(
        "x",
        Arc::new(clock.clone()),
        &CircuitBreakerOptions {
            is_failure: Some(Arc::new(|e: &AppError| e.code() == ErrorCode::NotFound)),
            failure_threshold: Some(1),
            ..CircuitBreakerOptions::default()
        },
    );
    let _ = block(b.run(|| std::future::ready(Err::<(), _>(code(ErrorCode::NotFound)))));
    assert_eq!(b.state(), CircuitState::Open);
    let d = CircuitBreaker::new("d", Arc::new(clock), &CircuitBreakerOptions::default());
    for _ in 0..4 {
        let _ = block(d.run(|| std::future::ready(Err::<(), _>(io(true)))));
    }
    assert_eq!(d.state(), CircuitState::Closed);
    let _ = block(d.run(|| std::future::ready(Err::<(), _>(io(true)))));
    assert_eq!(d.state(), CircuitState::Open);
}

struct FixedToken(&'static str);

impl TokenSource for FixedToken {
    fn token<'a>(&'a self, _o: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(Some(Secret::new(self.0)))))
    }
}

#[test]
fn guards_every_network_method_of_a_provider_and_passes_id_matches_through() {
    let world = FakeHostingWorld::new("h.example");
    world.add_user("ann", "fake-token-x", None);
    world.add_repo("acme", "app", |_| {});
    let ctx = ProviderContext {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(FakeClock::new()),
        host: "h.example".into(),
        base_url: None,
        token: Arc::new(FixedToken("fake-token-x")),
    };
    let breaker = Arc::new(CircuitBreaker::new(
        "t",
        Arc::new(FakeClock::new()),
        &CircuitBreakerOptions {
            failure_threshold: Some(1),
            ..CircuitBreakerOptions::default()
        },
    ));
    let p = with_circuit_breaker(fake_connection(&world, "fake", ctx), Arc::clone(&breaker));
    assert_eq!(p.id(), "fake");
    assert!(p.matches("h.example"));
    let repo = HostedRepoId {
        host: "h.example".into(),
        owner: "acme".into(),
        name: "app".into(),
    };
    let o = CallOptions::default();
    let page = HostedPageQuery::default();
    let fork = HostedForkSpec {
        owner: Some("z".into()),
        name: None,
    };
    let repo_spec = HostedRepoSpec {
        name: "n".into(),
        ..HostedRepoSpec::default()
    };
    let pr_spec = HostedPrSpec {
        title: "t".into(),
        head: HostedPrHead {
            branch: "b".into(),
            repo: None,
        },
        base: "main".into(),
        ..HostedPrSpec::default()
    };
    let merge = HostedMergeSpec::new(HostedMergeMethod::Merge);
    let review = HostedReviewSpec {
        event: HostedReviewEvent::Comment,
        body: String::new(),
        comments: vec![],
    };
    let issue_spec = HostedIssueSpec {
        title: "t".into(),
        ..HostedIssueSpec::default()
    };
    let patch = HostedIssuePatch::default();
    let rq = HostedRepoQuery::default();
    let pq = HostedPrQuery::default();
    let iq = HostedIssueQuery::default();
    let p = &*p;
    type Call<'a> = Box<dyn Fn() -> BoxFuture<'a, std::result::Result<(), AppError>> + 'a>;
    fn wrap<'a, T: 'a>(
        f: impl Fn() -> BoxFuture<'a, Result<T>> + 'a,
    ) -> Box<dyn Fn() -> BoxFuture<'a, Result<()>> + 'a> {
        Box::new(move || {
            let fut = f();
            Box::pin(async move { fut.await.map(|_| ()) })
        })
    }
    let calls: Vec<Call<'_>> = vec![
        wrap(|| p.current_user(&o)),
        wrap(|| p.repos(&rq, &o)),
        wrap(|| p.repo(&repo, &o)),
        wrap(|| p.forks().list(&repo, &page, &o)),
        wrap(|| p.forks().create(&repo, &fork, &o)),
        wrap(|| p.create_repo(&repo_spec, &o)),
        wrap(|| p.pull_requests().list(&repo, &pq, &o)),
        wrap(|| p.pull_requests().get(&repo, 1, &o)),
        wrap(|| p.pull_requests().create(&repo, &pr_spec, &o)),
        wrap(|| p.pull_requests().merge(&repo, 1, &merge, &o)),
        wrap(|| p.pull_requests().review(&repo, 1, &review, &o)),
        wrap(|| p.pull_requests().diff(&repo, 1, &o)),
        wrap(|| p.issues().list(&repo, &iq, &o)),
        wrap(|| p.issues().get(&repo, 1, &o)),
        wrap(|| p.issues().create(&repo, &issue_spec, &o)),
        wrap(|| p.issues().update(&repo, 1, &patch, &o)),
        wrap(|| p.ci_status(&repo, "main", &o)),
        wrap(|| p.templates(&repo, &o)),
        wrap(|| p.upload_ssh_key("k", "ssh-ed25519 AAAA", &o)),
    ];
    for c in &calls {
        world.fail_next("*", io(true), 1);
        assert_eq!(code_of(&block(c())), ErrorCode::Io);
        // Open now: the next call fails fast without reaching the world.
        let before = world.calls().len();
        assert!(block(c()).is_err());
        assert_eq!(world.calls().len(), before);
        breaker.reset();
    }
}

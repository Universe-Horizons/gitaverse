//! Port of `queries/status-service.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::{yield_now, zip};
use gitaverse_app_queries::{QueryServiceDeps, QuerySession, StatusService, StatusSession};
use gitaverse_application_testing::queries::{QueryTestSession, changed, linear, session_of};
use gitaverse_domain::{ChangeArea, StatusCode, UntrackedMode};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Priority};
use gitaverse_testing::FakeClock;
use gitaverse_testing::read_model::{
    ReadModelMethod, ScenarioBuilder, ScenarioBuilderOptions, ScenarioCommit, changes,
};
use serde_json::json;
use support::{code, o, run, wait_for};

async fn open() -> QueryTestSession {
    let b = linear(2, None).worktree(changes(&[
        ("f.txt", Some("edited\n")),
        ("new.txt", Some("n\n")),
    ]));
    session_of(b.build(), None).await
}

/// Holds status reads until released; records the token each read got.
fn gate_status(s: &QueryTestSession) -> (Arc<AtomicBool>, Arc<Mutex<Vec<CancellationToken>>>) {
    let gate = Arc::new(AtomicBool::new(false));
    let tokens: Arc<Mutex<Vec<CancellationToken>>> = Arc::default();
    let (g, t) = (Arc::clone(&gate), Arc::clone(&tokens));
    s.recorder.before("status.status", move |call| {
        t.lock().unwrap().push(call.cancel.clone());
        let g = Arc::clone(&g);
        async move { wait_for(&g).await }
    });
    (gate, tokens)
}

#[test]
fn reads_status_with_the_untracked_mode_of_the_refresh_scheduler_and_caches_it() {
    run(async {
        let s = open().await;
        let status = StatusService::default();
        let r = status.get(&*s.session, &o()).await.unwrap();
        assert_eq!(r.untracked_mode, UntrackedMode::All);
        let entries: Vec<(&str, StatusCode, StatusCode)> = r
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.index, e.worktree))
            .collect();
        assert_eq!(
            entries,
            [
                ("f.txt", StatusCode::Unmodified, StatusCode::Modified),
                ("new.txt", StatusCode::Untracked, StatusCode::Untracked)
            ]
        );
        status.get(&*s.session, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 1);
        changed(&s, &[ChangeArea::Worktree]);
        status.get(&*s.session, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 2);
        changed(&s, &[ChangeArea::Objects]);
        status.get(&*s.session, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 2);
        s.dispose().await;
    });
}

#[test]
fn single_flight_one_subscriber_cancelling_keeps_the_read_alive_for_the_other() {
    run(async {
        let s = open().await;
        let (gate, tokens) = gate_status(&s);
        let status = StatusService::default();
        let c = CancellationToken::new();
        let oa = CallOptions::with_cancel(c.clone());
        let ob = o();
        let a = status.get(&*s.session, &oa);
        let b = status.get(&*s.session, &ob);
        let driver = async {
            yield_now().await;
            c.cancel();
            yield_now().await;
            gate.store(true, Ordering::SeqCst);
        };
        let ((ra, rb), ()) = zip(zip(a, b), driver).await;
        assert_eq!(code(ra), ErrorCode::Cancelled);
        assert!(rb.is_ok());
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 1);
        assert!(tokens.lock().unwrap().iter().all(|t| !t.is_cancelled()));
        s.dispose().await;
    });
}

#[test]
fn the_read_is_cancelled_when_every_subscriber_cancelled_the_next_call_starts_a_new_one() {
    run(async {
        let s = open().await;
        let (gate, tokens) = gate_status(&s);
        let status = StatusService::default();
        let c1 = CancellationToken::new();
        let c2 = CancellationToken::new();
        let o1 = CallOptions::with_cancel(c1.clone());
        let o2 = CallOptions::with_cancel(c2.clone());
        let a = status.get(&*s.session, &o1);
        let b = status.get(&*s.session, &o2);
        let driver = async {
            yield_now().await;
            c1.cancel();
            c2.cancel();
        };
        let ((ra, rb), ()) = zip(zip(a, b), driver).await;
        assert_eq!(code(ra), ErrorCode::Cancelled);
        assert_eq!(code(rb), ErrorCode::Cancelled);
        gate.store(true, Ordering::SeqCst);
        assert!(
            tokens
                .lock()
                .unwrap()
                .iter()
                .any(CancellationToken::is_cancelled)
        );
        assert!(status.get(&*s.session, &o()).await.is_ok());
        // Two reads were started. TS lets the cancelled read reach the model (which counts it
        // and answers `Cancelled`); in Rust the abandoned flight is dropped at its await, so
        // only the new read reaches the model.
        assert_eq!(s.calls_of("status.status").len(), 2);
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 1);
        s.dispose().await;
    });
}

#[test]
fn a_bare_repository_is_unsupported_without_touching_the_engine() {
    run(async {
        let b = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/r.git".into()),
            bare: true,
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", ScenarioCommit::new());
        let s = session_of(b.build(), None).await;
        assert_eq!(
            code(StatusService::default().get(&*s.session, &o()).await),
            ErrorCode::Unsupported
        );
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 0);
        s.dispose().await;
    });
}

/// The session with the refresh scheduler's mode degraded to `No` (TS `{ ...s, refresh: {
/// untrackedMode: 'no' } }`).
struct Degraded<'a>(&'a QuerySession);

impl StatusSession for Degraded<'_> {
    fn query(&self) -> &QuerySession {
        self.0
    }

    fn untracked_mode(&self) -> UntrackedMode {
        UntrackedMode::No
    }
}

#[test]
fn a_status_cached_in_another_untracked_mode_is_not_served() {
    run(async {
        let s = open().await;
        let status = StatusService::default();
        status.get(&*s.session, &o()).await.unwrap();
        let r = status.get(&Degraded(s.core()), &o()).await.unwrap();
        assert_eq!(r.untracked_mode, UntrackedMode::No);
        let paths: Vec<&str> = r.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["f.txt"]);
        assert_eq!(s.call_count(ReadModelMethod::StatusStatus), 2);
        let last = s.calls().last().cloned().unwrap();
        assert_eq!(last.args[0]["untracked"], json!("no"));
        s.dispose().await;
    });
}

#[test]
fn propagates_errors_and_honours_the_timeout_on_the_injected_clock() {
    run(async {
        let s = open().await;
        s.model
            .fail_next(ReadModelMethod::StatusStatus, ErrorCode::IndexLocked);
        let status = StatusService::new(QueryServiceDeps {
            clock: Some(Arc::new(FakeClock::new())),
        });
        assert_eq!(
            code(status.get(&*s.session, &o()).await),
            ErrorCode::IndexLocked
        );
        let zero = CallOptions {
            timeout: Some(Duration::ZERO),
            ..CallOptions::default()
        };
        assert_eq!(
            code(status.get(&*s.session, &zero).await),
            ErrorCode::Timeout
        );
        // Without a clock the timeout and priority go to the child calls.
        let plain = StatusService::default();
        let opts = CallOptions {
            timeout: Some(Duration::from_secs(60)),
            priority: Some(Priority::Background),
            ..CallOptions::default()
        };
        assert!(plain.get(&*s.session, &opts).await.is_ok());
        let last = s.calls().last().cloned().unwrap();
        assert_eq!(last.timeout, Some(Duration::from_secs(60)));
        assert_eq!(last.priority, Some(Priority::Background));
        s.dispose().await;
    });
}

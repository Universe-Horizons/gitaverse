//! Port of `remote/auto-fetch.test.ts`: the `AutoFetchScheduler` with a scripted fetch.
//!
//! TS builds structural fakes of the session (`id`, `lock.state`, `lock.events`); Rust builds
//! real unregistered sessions over an in-memory engine and holds a real write to make the lock
//! busy. TS `await clock.advance(ms)` (timers plus microtasks) is
//! `scheduler.drive_until(clock.advance_and_settle(ms))`: the background fetches are driven while
//! the fake time moves.

#![allow(
    clippy::unnecessary_wraps,
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_lite::future::{or, poll_once};
use gitaverse_app_remote::{
    AutoFetchConfig, AutoFetchEvent, AutoFetchScheduler, AutoFetchSchedulerDeps, FetchCallOptions,
    FetchOutcome, FetchRequest, RemoteFetcher,
};
use gitaverse_app_session::{
    BackgroundTasks, GenerationClock, RefreshScheduler, RefreshSchedulerDeps,
    RefreshSchedulerOptions, RepoLock, RepoLockDeps, RepoWriteOptions, RepositorySession,
    SessionCaches, SessionCachesOptions, SessionCore, SessionCoreInit, SessionVisibility,
};
use gitaverse_domain::{ChangeArea, ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{
    AppError, BoxFuture, ByteBudget, CallOptions, CancellationToken, ErrorCode, LogLevel, Message,
    Priority, Release, Resolver, Result, deferred,
};
use gitaverse_ports::{ClockPort, FetchRemotes, GitEngine, NoopDisposer};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryFileSystem, RecordingLogger};
use support::block;

const MINUTE: Duration = Duration::from_mins(1);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A real session nobody registered, over an in-memory engine (TS `fakeSession(id)`).
fn fake_session(id: &str) -> Arc<RepositorySession> {
    let info = RepositoryInfo {
        id: RepoId::parse(id).unwrap(),
        worktree: Some(RepoPath::parse(&format!("/{id}")).unwrap()),
        git_dir: RepoPath::parse(&format!("/{id}/.git")).unwrap(),
        common_dir: RepoPath::parse(&format!("/{id}/.git")).unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    };
    let clock = FakeClock::new();
    let model = InMemoryReadModel::new(
        &ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n")]))
            .build(),
    );
    let engine = GitEngine::new(model.engine(), Arc::new(NoopDisposer));
    let generations = Arc::new(GenerationClock::new());
    let budget = ByteBudget::new(1_000_000);
    let caches = Arc::new(SessionCaches::new(
        Arc::clone(&generations),
        &budget.reserve("s", 1),
        SessionCachesOptions::default(),
    ));
    let lock = Arc::new(RepoLock::new(RepoLockDeps {
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
    }));
    let core = SessionCore::new(SessionCoreInit {
        id: info.id.clone(),
        info,
        engine,
        lock,
        caches,
        generations,
        visibility: SessionVisibility::Visible,
    });
    let refresh = RefreshScheduler::new(
        core.clone(),
        RefreshSchedulerDeps {
            clock: Arc::new(clock),
            fs: Arc::new(InMemoryFileSystem::new()),
            tasks: BackgroundTasks::new(),
        },
        &RefreshSchedulerOptions::default(),
    );
    Arc::new(RepositorySession::unregistered(core, refresh))
}

/// One fetch the scheduler started.
struct Call {
    req: FetchRequest,
    record: bool,
    priority: Option<Priority>,
    cancel: CancellationToken,
    done: Resolver<Result<FetchOutcome>>,
}

#[derive(Default)]
struct FetchState {
    calls: Vec<Call>,
    /// When set, every fetch settles at once with this result.
    auto: Option<Result<FetchOutcome>>,
    panics: bool,
}

#[derive(Default)]
struct FakeFetch {
    state: Mutex<FetchState>,
}

fn ok_outcome() -> Result<FetchOutcome> {
    Ok(FetchOutcome {
        remotes: FetchRemotes::All,
        updates: Vec::new(),
        journal_entry_id: None,
        warnings: Vec::new(),
    })
}

impl RemoteFetcher for FakeFetch {
    fn fetch<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        let (done, settled) = deferred::<Result<FetchOutcome>>();
        let cancel = o.network.run.call.cancel.clone();
        {
            let mut st = lock(&self.state);
            assert!(!st.panics, "defect");
            if let Some(auto) = &st.auto {
                done.resolve(auto.clone());
            }
            st.calls.push(Call {
                req: req.clone(),
                record: o.record,
                priority: o.network.run.call.priority,
                cancel: cancel.clone(),
                done,
            });
        }
        Box::pin(or(
            async move { settled.await.unwrap_or_else(|| Err(AppError::cancelled())) },
            async move { Err(cancel.cancelled().await) },
        ))
    }
}

struct T {
    clock: FakeClock,
    logs: RecordingLogger,
    fetch: Arc<FakeFetch>,
    scheduler: AutoFetchScheduler,
    events: Arc<Mutex<Vec<AutoFetchEvent>>>,
    _sub: Release,
    _log: tracing::subscriber::DefaultGuard,
}

fn setup_with(max_backoff: Option<Duration>) -> T {
    let clock = FakeClock::new();
    let logs = RecordingLogger::new();
    let log = logs.install();
    let fetch = Arc::new(FakeFetch::default());
    lock(&fetch.state).auto = Some(ok_outcome());
    let scheduler = AutoFetchScheduler::new(AutoFetchSchedulerDeps {
        fetch: Arc::clone(&fetch) as Arc<dyn RemoteFetcher>,
        clock: Arc::new(clock.clone()),
        max_backoff,
    });
    let events: Arc<Mutex<Vec<AutoFetchEvent>>> = Arc::default();
    let record = Arc::clone(&events);
    let sub = scheduler.events.on(move |e| lock(&record).push(e.clone()));
    T {
        clock,
        logs,
        fetch,
        scheduler,
        events,
        _sub: sub,
        _log: log,
    }
}

fn setup() -> T {
    setup_with(None)
}

fn failure(code: ErrorCode) -> Result<FetchOutcome> {
    Err(AppError::new(code, Message::new("x", "x")))
}

fn config(min: f64, immediate: bool) -> AutoFetchConfig {
    AutoFetchConfig {
        interval_min: min,
        immediate,
    }
}

impl T {
    /// TS `await clock.advance(by)`.
    fn advance(&self, by: Duration) {
        block(
            self.scheduler
                .drive_until(self.clock.advance_and_settle(by)),
        );
    }

    fn calls(&self) -> usize {
        lock(&self.fetch.state).calls.len()
    }

    fn set_auto(&self, r: Option<Result<FetchOutcome>>) {
        lock(&self.fetch.state).auto = r;
    }

    fn call_cancelled(&self, i: usize) -> bool {
        lock(&self.fetch.state).calls[i].cancel.is_cancelled()
    }

    fn names(&self) -> Vec<&'static str> {
        lock(&self.events)
            .iter()
            .map(AutoFetchEvent::name)
            .collect()
    }

    fn last(&self) -> Option<AutoFetchEvent> {
        lock(&self.events).last().cloned()
    }

    fn failed_events(&self) -> usize {
        lock(&self.events)
            .iter()
            .filter(|e| matches!(e, AutoFetchEvent::Failed { .. }))
            .count()
    }
}

fn retry_of(e: Option<AutoFetchEvent>) -> Option<Duration> {
    match e {
        Some(AutoFetchEvent::Failed { retry_in, .. }) => retry_in,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn fetches_every_remote_once_per_interval_in_the_background_and_without_journaling() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(5.0, false)).unwrap();
    t.advance((5 * MINUTE).saturating_sub(Duration::from_millis(1)));
    assert_eq!(t.calls(), 0);
    t.advance(Duration::from_millis(1));
    assert_eq!(t.calls(), 1);
    {
        let st = lock(&t.fetch.state);
        assert_eq!(
            st.calls[0].req,
            FetchRequest {
                remotes: Some(FetchRemotes::All),
                ..FetchRequest::default()
            }
        );
        assert!(!st.calls[0].record);
        assert_eq!(st.calls[0].priority, Some(Priority::Background));
    }
    t.advance(5 * MINUTE);
    assert_eq!(t.calls(), 2);
    assert_eq!(
        t.names(),
        [
            "autoFetch.started",
            "autoFetch.finished",
            "autoFetch.started",
            "autoFetch.finished"
        ]
    );
}

#[test]
fn fetches_at_once_with_immediate() {
    let t = setup();
    t.scheduler
        .configure(&fake_session("repo-1"), &config(10.0, true))
        .unwrap();
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 1);
}

#[test]
fn rejects_intervals_outside_0_to_60_minutes() {
    let t = setup();
    for min in [-1.0, 61.0, f64::NAN, f64::INFINITY] {
        let e = t
            .scheduler
            .configure(&fake_session("repo-1"), &config(min, false))
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{min}");
    }
}

#[test]
fn interval_0_turns_auto_fetch_off() {
    let t = setup();
    let s = fake_session("repo-1");
    let listeners = s.lock.events.len();
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    assert!(t.scheduler.status(&s.id).is_some());
    assert_eq!(s.lock.events.len(), listeners + 1);
    t.scheduler.configure(&s, &config(0.0, false)).unwrap();
    assert!(t.scheduler.status(&s.id).is_none());
    t.advance(10 * MINUTE);
    assert_eq!(t.calls(), 0);
    assert_eq!(s.lock.events.len(), listeners);
}

#[test]
fn reconfiguring_restarts_the_interval_from_now() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(10.0, false)).unwrap();
    t.advance(8 * MINUTE);
    t.scheduler.configure(&s, &config(5.0, false)).unwrap();
    t.advance(4 * MINUTE);
    assert_eq!(t.calls(), 0);
    t.advance(MINUTE);
    assert_eq!(t.calls(), 1);
    assert!((t.scheduler.status(&s.id).unwrap().interval_min - 5.0).abs() < f64::EPSILON);
}

#[test]
fn backs_off_exponentially_after_failures_capped_and_resets_after_a_success() {
    let t = setup_with(Some(8 * MINUTE));
    let s = fake_session("repo-1");
    t.set_auto(Some(failure(ErrorCode::Io)));
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(MINUTE); // fails (1)
    assert_eq!(retry_of(t.last()), Some(2 * MINUTE));
    t.advance(2 * MINUTE); // fails (2)
    assert_eq!(retry_of(t.last()), Some(4 * MINUTE));
    t.advance(4 * MINUTE); // fails (3) → 8 min
    t.advance(8 * MINUTE); // fails (4) → capped at 8
    assert_eq!(retry_of(t.last()), Some(8 * MINUTE));
    assert_eq!(t.scheduler.status(&s.id).unwrap().failures, 4);
    t.set_auto(Some(ok_outcome()));
    t.advance(8 * MINUTE);
    assert_eq!(t.scheduler.status(&s.id).unwrap().failures, 0);
    let before = t.calls();
    t.advance(MINUTE);
    assert_eq!(t.calls(), before + 1);
}

#[test]
fn stops_for_a_repository_that_is_gone_not_a_repository() {
    let t = setup();
    let s = fake_session("repo-1");
    t.set_auto(Some(failure(ErrorCode::NotARepository)));
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(MINUTE);
    assert!(t.scheduler.status(&s.id).is_none());
    assert_eq!(retry_of(t.last()), None);
    t.advance(60 * MINUTE);
    assert_eq!(t.calls(), 1);
}

#[test]
fn defers_a_due_fetch_while_a_write_runs_and_fetches_right_after_the_write() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    let (release, released) = deferred::<()>();
    let touches = RepoWriteOptions::touching(&[ChangeArea::Refs]);
    let opts = CallOptions::default();
    let mut write = Box::pin(s.lock.write(
        |_c| async move {
            released.await;
            Ok(())
        },
        &touches,
        &opts,
    ));
    assert!(block(poll_once(&mut write)).is_none());
    assert!(s.lock.state().writer);
    t.advance(MINUTE);
    assert_eq!(t.calls(), 0);
    assert!(t.scheduler.status(&s.id).unwrap().due);
    release.resolve(());
    block(write).unwrap();
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 1);
    assert!(!t.scheduler.status(&s.id).unwrap().due);
}

#[test]
fn a_write_ending_with_nothing_due_does_not_fetch() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    block(s.lock.write(
        |_c| async { Ok(()) },
        &RepoWriteOptions::touching(&[ChangeArea::Refs]),
        &CallOptions::default(),
    ))
    .unwrap();
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 0);
}

#[test]
fn pauses_offline_cancels_a_running_fetch_and_repeats_it_after_the_last_pause_ends() {
    let t = setup();
    let s = fake_session("repo-1");
    t.set_auto(None);
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(MINUTE);
    assert_eq!(t.calls(), 1);
    assert!(t.scheduler.status(&s.id).unwrap().running);
    t.scheduler.pause("offline");
    t.scheduler.pause("user");
    t.advance(Duration::ZERO);
    assert!(t.call_cancelled(0));
    assert_eq!(t.scheduler.pauses(), ["offline", "user"]);
    t.advance(10 * MINUTE);
    assert_eq!(t.calls(), 1);
    t.scheduler.resume(Some("offline"));
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 1);
    t.scheduler.resume(Some("user"));
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 2);
    // A cancellation caused by a pause is not a failure.
    assert_eq!(t.failed_events(), 0);
}

#[test]
fn a_resume_that_arrives_before_the_cancelled_fetch_has_ended_still_fetches_again() {
    let t = setup();
    let s = fake_session("repo-1");
    t.set_auto(None);
    t.scheduler.configure(&s, &config(1.0, true)).unwrap();
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 1);
    // Pause and resume in the same tick: the cancelled fetch is still running at resume time.
    t.scheduler.pause("offline");
    t.scheduler.resume(Some("offline"));
    assert!(t.scheduler.status(&s.id).unwrap().running);
    t.advance(Duration::ZERO);
    assert!(t.call_cancelled(0));
    assert_eq!(t.calls(), 2);
    assert!(t.scheduler.status(&s.id).unwrap().running);
}

#[test]
fn resume_without_a_reason_ends_every_pause() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.pause("a");
    t.scheduler.pause("b");
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(MINUTE);
    assert_eq!(t.calls(), 0);
    t.scheduler.resume(None);
    t.advance(Duration::ZERO);
    assert_eq!(t.calls(), 1);
    assert!(t.scheduler.pauses().is_empty());
}

#[test]
fn never_runs_two_fetches_of_one_repository_at_once() {
    let t = setup();
    let s = fake_session("repo-1");
    t.set_auto(None);
    t.scheduler.configure(&s, &config(1.0, true)).unwrap();
    t.advance(Duration::ZERO);
    t.scheduler.configure(&s, &config(1.0, true)).unwrap();
    t.advance(5 * MINUTE);
    assert_eq!(t.calls(), 1);
    lock(&t.fetch.state).calls[0].done.resolve(ok_outcome());
    t.advance(Duration::ZERO);
    t.advance(MINUTE);
    assert_eq!(t.calls(), 2);
}

#[test]
fn schedules_repositories_independently() {
    let t = setup();
    let a = fake_session("a");
    let b = fake_session("b");
    t.scheduler.configure(&a, &config(1.0, false)).unwrap();
    t.scheduler.configure(&b, &config(2.0, false)).unwrap();
    t.advance(2 * MINUTE);
    let started = |id: &str| {
        lock(&t.events)
            .iter()
            .filter(|e| matches!(e, AutoFetchEvent::Started { repo_id } if repo_id == id))
            .count()
    };
    assert_eq!(started("a"), 2);
    assert_eq!(started("b"), 1);
}

#[test]
fn unregister_cancels_a_running_fetch_and_stops_scheduling() {
    let t = setup();
    let s = fake_session("repo-1");
    t.set_auto(None);
    t.scheduler.configure(&s, &config(1.0, true)).unwrap();
    t.advance(Duration::ZERO);
    t.scheduler.unregister(&s.id);
    t.scheduler.unregister(&s.id);
    t.advance(Duration::ZERO);
    assert!(t.call_cancelled(0));
    t.advance(10 * MINUTE);
    assert_eq!(t.calls(), 1);
    assert_eq!(t.failed_events(), 0);
}

#[test]
fn dispose_stops_everything_and_ignores_later_configuration() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.scheduler.dispose();
    t.scheduler.dispose();
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(10 * MINUTE);
    assert_eq!(t.calls(), 0);
    assert!(t.scheduler.status(&s.id).is_none());
}

#[test]
fn treats_a_throwing_fetch_as_a_failure_defect_logged() {
    let t = setup();
    lock(&t.fetch.state).panics = true;
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(MINUTE);
    assert!(
        t.logs
            .messages(Some(LogLevel::Error))
            .contains(&"auto-fetch threw".to_owned())
    );
    assert_eq!(t.failed_events(), 1);
    assert_eq!(t.scheduler.status(&s.id).unwrap().failures, 1);
}

#[test]
fn survives_a_throwing_event_listener() {
    let t = setup();
    let _panicking = t.scheduler.events.on(|e| {
        assert!(
            !matches!(e, AutoFetchEvent::Started { .. }),
            "listener defect"
        );
    });
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(1.0, false)).unwrap();
    t.advance(2 * MINUTE);
    assert_eq!(t.calls(), 2);
    assert!(
        t.logs
            .messages(Some(LogLevel::Error))
            .contains(&"auto-fetch listener threw".to_owned())
    );
}

#[test]
fn reports_next_at_and_accepts_fractional_minutes() {
    let t = setup();
    let s = fake_session("repo-1");
    t.scheduler.configure(&s, &config(0.5, false)).unwrap();
    assert_eq!(
        t.scheduler.status(&s.id).unwrap().next_at,
        Some(t.clock.monotonic() + Duration::from_secs(30))
    );
    t.advance(Duration::from_secs(30));
    assert_eq!(t.calls(), 1);
    assert_eq!(t.scheduler.pending_tasks(), 0);
}

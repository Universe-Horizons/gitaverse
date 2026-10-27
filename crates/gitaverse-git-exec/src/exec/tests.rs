//! Port of `exec/text-queue.test.ts`, `exec/scheduler.test.ts`, `exec/executor.test.ts` and
//! `exec/decorators.test.ts`.
//!
//! The JavaScript event loop becomes [`TestEx`]: tasks are spawned on a single-threaded
//! executor and `settle()` runs them until nothing can progress. A stream's invocation starts
//! when one of its handles is first polled; `done.poke()` stands in for the event loop turn
//! after which TypeScript's `await spawner.next()` resolves.

use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt;
use gitaverse_domain::Revspec;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Metrics, Priority,
    Release, Result, StreamSummary,
};
use gitaverse_ports::{KillMode, Platform, ProcessStdin};
use smol::Task;
use tracing::Level;

use super::decorators::{LoggingGitExecutor, TimingGitExecutor};
use super::executor::{GitExecutor, GitOutput, GitRunner, GitStdout, GitStream, RunOptions};
use super::scheduler::{
    Acquire, ClassMax, PriorityCounts, ProcessScheduler, ProcessSchedulerOptions, SchedulerKey,
    default_max_concurrent,
};
use super::text_queue::{TextQueue, TextTail, concat_bytes};
use crate::command::{CancelMode, GitCommand, GitCommandBuilder};
use crate::test_support::{
    ControllableProcessSpawner, ExecOpts, FakeClock, FakeEnv, FakeMetrics, FakeProcessSpawner,
    InstOpts, LogRecord, TestEx, capture_logs, dec, fake_error, fake_installation, fake_repo,
    make_executor, unwrap_err,
};

// ---- TextQueue / TextTail / concatBytes ----

#[test]
fn hands_chunks_to_a_waiting_consumer_and_buffers_otherwise() {
    let mut q = TextQueue::new(100);
    q.push("a".to_owned());
    assert_eq!(q.pop().as_deref(), Some("a"));
    q.push("b".to_owned());
    q.push(String::new());
    q.push("c".to_owned());
    q.end();
    q.push("ignored".to_owned());
    assert_eq!(q.pop().as_deref(), Some("b"));
    assert_eq!(q.pop().as_deref(), Some("c"));
    assert!(q.pop().is_none());
    assert!(q.is_finished());
}

#[test]
fn drops_the_oldest_chunks_when_the_consumer_lags() {
    let mut q = TextQueue::new(5);
    for s in ["aaa", "bbb", "ccc"] {
        q.push(s.to_owned());
    }
    q.end();
    assert_eq!(q.dropped(), 2);
    assert_eq!(q.pop().as_deref(), Some("ccc"));
    assert!(q.pop().is_none());
}

#[test]
fn end_releases_waiting_consumers_and_return_discards_the_backlog() {
    let mut q = TextQueue::new(100);
    assert!(!q.is_finished());
    q.end();
    q.end();
    assert!(q.is_finished());
    let mut q2 = TextQueue::new(100);
    q2.push("x".to_owned());
    q2.discard();
    assert!(q2.pop().is_none());
    assert!(q2.is_finished());
}

#[test]
fn keeps_the_last_max_code_units_without_splitting_characters() {
    let mut t = TextTail::new(4);
    t.append("ab");
    assert_eq!(t.text(), "ab");
    assert!(!t.truncated());
    t.append("cdef");
    assert_eq!(t.text(), "cdef");
    assert!(t.truncated());
    let mut u = TextTail::new(3);
    u.append("a😀bc");
    assert_eq!(u.text(), "bc");
    let mut big = TextTail::new(2);
    for _ in 0..10 {
        big.append("xyz");
    }
    assert_eq!(big.text(), "yz");
}

#[test]
fn concatenates_and_truncates_to_total() {
    let chunks = vec![vec![1u8, 2], vec![3, 4, 5]];
    assert_eq!(concat_bytes(&chunks, None), [1, 2, 3, 4, 5]);
    assert_eq!(concat_bytes(&chunks, Some(3)), [1, 2, 3]);
    assert_eq!(concat_bytes(&chunks, Some(2)), [1, 2]);
    assert_eq!(concat_bytes(&[], None), Vec::<u8>::new());
}

// ---- ProcessScheduler ----

struct Sched {
    s: ProcessScheduler,
    clock: FakeClock,
    metrics: Arc<FakeMetrics>,
}

fn opts(clock: &FakeClock, metrics: &Arc<FakeMetrics>) -> ProcessSchedulerOptions {
    ProcessSchedulerOptions {
        max_concurrent: 2,
        reserved_interactive: 0,
        per_repo_max: 8,
        clock: Arc::new(clock.clone()),
        metrics: Arc::clone(metrics) as Arc<dyn Metrics>,
        aging: None,
        class_max: ClassMax::default(),
    }
}

fn make(patch: impl FnOnce(&mut ProcessSchedulerOptions)) -> Sched {
    let clock = FakeClock::new();
    let metrics = FakeMetrics::new();
    let mut o = opts(&clock, &metrics);
    patch(&mut o);
    Sched {
        s: ProcessScheduler::new(o).unwrap(),
        clock,
        metrics,
    }
}

fn key(priority: Priority, repo: Option<&str>) -> SchedulerKey {
    SchedulerKey {
        repo_id: repo.map(str::to_owned),
        priority,
    }
}

fn poll_acquire(a: &mut Acquire) -> Option<Result<Release>> {
    futures_lite::future::block_on(futures_lite::future::poll_once(a))
}

/// Takes a slot that must be granted at once.
fn take(s: &ProcessScheduler, priority: Priority) -> Release {
    let mut a = s.acquire(key(priority, None), &CancellationToken::new());
    poll_acquire(&mut a)
        .expect("granted at once")
        .expect("not cancelled")
}

/// Records the order in which acquisitions are granted.
#[derive(Default)]
struct Tracker {
    pending: Vec<(String, Acquire)>,
    order: Vec<String>,
    granted: Vec<(String, Release)>,
    rejected: Vec<(String, AppError)>,
}

impl Tracker {
    fn req(
        &mut self,
        s: &ProcessScheduler,
        name: &str,
        k: SchedulerKey,
        cancel: &CancellationToken,
    ) {
        self.pending.push((name.to_owned(), s.acquire(k, cancel)));
        self.poll();
    }

    fn poll(&mut self) {
        let mut still = Vec::new();
        for (name, mut a) in std::mem::take(&mut self.pending) {
            match poll_acquire(&mut a) {
                None => still.push((name, a)),
                Some(Ok(release)) => {
                    self.order.push(name.clone());
                    self.granted.push((name, release));
                }
                Some(Err(e)) => self.rejected.push((name, e)),
            }
        }
        self.pending = still;
    }

    fn release(&mut self, name: &str) {
        let at = self.granted.iter().position(|(n, _)| n == name).unwrap();
        self.granted.remove(at).1.release();
        self.poll();
    }
}

#[test]
fn grants_immediately_up_to_max_concurrent_then_queues() {
    let Sched { s, .. } = make(|_| {});
    let a = take(&s, Priority::Visible);
    let _b = take(&s, Priority::Visible);
    let mut c = s.acquire(key(Priority::Visible, None), &CancellationToken::new());
    assert!(poll_acquire(&mut c).is_none());
    assert_eq!((s.stats().running, s.stats().queued), (2, 1));
    a.release();
    let _c = poll_acquire(&mut c).unwrap().unwrap();
    let stats = s.stats();
    assert_eq!((stats.running, stats.queued, stats.granted), (2, 0, 3));
}

#[test]
fn release_is_idempotent() {
    let Sched { s, .. } = make(|o| o.max_concurrent = 1);
    let a = take(&s, Priority::Visible);
    // A `Release` runs at most once; dropping it is the release.
    a.release();
    assert_eq!(s.stats().running, 0);
    let _again = take(&s, Priority::Visible);
    assert_eq!(s.stats().running, 1);
}

#[test]
fn serves_queued_work_by_class_interactive_visible_background_maintenance() {
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 1;
        o.aging = Some(Duration::from_secs(1000));
    });
    let mut t = Tracker::default();
    let first = take(&s, Priority::Visible);
    let none = CancellationToken::new();
    t.req(&s, "m", key(Priority::Maintenance, None), &none);
    t.req(&s, "b", key(Priority::Background, None), &none);
    t.req(&s, "v", key(Priority::Visible, None), &none);
    t.req(&s, "i", key(Priority::Interactive, None), &none);
    first.release();
    for k in 0..4 {
        t.poll();
        assert_eq!(t.order.len(), k + 1);
        let name = t.order[k].clone();
        t.release(&name);
    }
    assert_eq!(t.order, ["i", "v", "b", "m"]);
}

#[test]
fn queued_background_work_is_preempted_by_interactive_work_that_arrives_later() {
    let Sched { s, .. } = make(|o| o.max_concurrent = 2);
    let mut t = Tracker::default();
    let none = CancellationToken::new();
    t.req(&s, "a", key(Priority::Background, None), &none);
    t.req(&s, "b", key(Priority::Background, None), &none);
    t.req(&s, "c", key(Priority::Background, None), &none);
    t.req(&s, "i", key(Priority::Interactive, None), &none);
    t.release("a");
    assert_eq!(t.order, ["a", "b", "i"]);
    t.release("b");
    assert_eq!(t.order, ["a", "b", "i", "c"]);
}

#[test]
fn keeps_reserved_slots_for_interactive_work_only() {
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 3;
        o.reserved_interactive = 1;
    });
    let _v = take(&s, Priority::Visible);
    let _b = take(&s, Priority::Background);
    let mut third = s.acquire(key(Priority::Visible, None), &CancellationToken::new());
    assert!(poll_acquire(&mut third).is_none());
    let i = take(&s, Priority::Interactive);
    assert_eq!(
        s.stats().running_by_priority,
        PriorityCounts {
            interactive: 1,
            visible: 1,
            background: 1,
            maintenance: 0
        }
    );
    i.release();
    assert!(poll_acquire(&mut third).is_none());
}

#[test]
fn interactive_work_can_use_every_slot() {
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 3;
        o.reserved_interactive = 1;
    });
    let _held: Vec<Release> = (0..3).map(|_| take(&s, Priority::Interactive)).collect();
    assert_eq!(s.stats().running, 3);
}

#[test]
fn ages_waiting_background_work_ahead_of_newer_visible_work_after_the_threshold() {
    let none = CancellationToken::new();
    let Sched { s, clock, .. } = make(|o| {
        o.max_concurrent = 1;
        o.aging = Some(Duration::from_millis(1000));
    });
    let mut t = Tracker::default();
    let hold = take(&s, Priority::Visible);
    t.req(&s, "bg", key(Priority::Background, None), &none);
    clock.advance(999);
    t.req(&s, "v1", key(Priority::Visible, None), &none);
    hold.release();
    t.poll();
    // Not aged yet (999 ms): visible first.
    assert_eq!(t.order, ["v1"]);
    assert_eq!(s.stats().promoted, 0);

    let Sched {
        s: s2,
        clock: clock2,
        ..
    } = make(|o| {
        o.max_concurrent = 1;
        o.aging = Some(Duration::from_millis(1000));
    });
    let mut t2 = Tracker::default();
    let hold2 = take(&s2, Priority::Visible);
    t2.req(&s2, "bg", key(Priority::Background, None), &none);
    clock2.advance(1000);
    t2.req(&s2, "v1", key(Priority::Visible, None), &none);
    hold2.release();
    t2.poll();
    // Aged one class (background → visible) and older: served first.
    assert_eq!(t2.order, ["bg"]);
    assert_eq!(s2.stats().promoted, 1);
}

#[test]
fn aging_never_lets_lower_classes_overtake_interactive_work_or_use_reserved_slots() {
    let none = CancellationToken::new();
    let Sched { s, clock, .. } = make(|o| {
        o.max_concurrent = 2;
        o.reserved_interactive = 1;
        o.aging = Some(Duration::from_millis(10));
    });
    let mut t = Tracker::default();
    let v = take(&s, Priority::Visible);
    let i0 = take(&s, Priority::Interactive);
    t.req(&s, "m", key(Priority::Maintenance, None), &none);
    clock.advance(10_000);
    t.req(&s, "i", key(Priority::Interactive, None), &none);
    i0.release();
    t.poll();
    assert_eq!(t.order, ["i"]);
    v.release();
    t.poll();
    assert_eq!(t.order, ["i", "m"]);
}

#[test]
fn enforces_the_per_repository_quota_without_blocking_other_repositories() {
    let none = CancellationToken::new();
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 4;
        o.per_repo_max = 1;
    });
    let mut t = Tracker::default();
    t.req(&s, "a1", key(Priority::Visible, Some("A")), &none);
    t.req(&s, "a2", key(Priority::Visible, Some("A")), &none);
    t.req(&s, "b1", key(Priority::Visible, Some("B")), &none);
    assert_eq!(t.order, ["a1", "b1"]);
    assert_eq!(t.pending.len(), 1);
    t.release("a1");
    assert_eq!(t.order, ["a1", "b1", "a2"]);
}

#[test]
fn caps_maintenance_by_its_class_quota() {
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 4;
        o.reserved_interactive = 0;
    });
    let _m1 = take(&s, Priority::Maintenance);
    let _m2 = take(&s, Priority::Maintenance);
    let mut third = s.acquire(key(Priority::Maintenance, None), &CancellationToken::new());
    assert!(poll_acquire(&mut third).is_none());
    let _bg = take(&s, Priority::Background);
    assert_eq!(s.stats().running_by_priority.maintenance, 2);
}

#[test]
fn honours_explicit_class_caps() {
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 4;
        o.class_max = ClassMax {
            background: Some(1),
            ..ClassMax::default()
        };
    });
    let _bg = take(&s, Priority::Background);
    let mut second = s.acquire(key(Priority::Background, None), &CancellationToken::new());
    assert!(poll_acquire(&mut second).is_none());
}

#[test]
fn cancel_while_queued_rejects_with_cancelled_and_never_grants() {
    let Sched { s, metrics, .. } = make(|o| o.max_concurrent = 1);
    let hold = take(&s, Priority::Visible);
    let token = CancellationToken::new();
    let mut p = s.acquire(key(Priority::Visible, None), &token);
    token.cancel();
    let e = poll_acquire(&mut p).unwrap().unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!((s.stats().queued, s.stats().cancelled), (0, 1));
    hold.release();
    assert_eq!(s.stats().running, 0);
    assert_eq!(
        metrics.counter_value("git.scheduler.cancelled", &[("priority", "visible")]),
        1
    );
}

#[test]
fn an_already_cancelled_token_is_rejected_without_queueing() {
    let Sched { s, .. } = make(|_| {});
    let token = CancellationToken::new();
    token.cancel();
    let mut p = s.acquire(key(Priority::Visible, None), &token);
    assert_eq!(
        poll_acquire(&mut p).unwrap().unwrap_err().code(),
        ErrorCode::Cancelled
    );
    let stats = s.stats();
    assert_eq!((stats.queued, stats.granted, stats.cancelled), (0, 0, 1));
}

#[test]
fn a_cancelled_waiter_frees_the_head_of_the_queue_for_others() {
    let none = CancellationToken::new();
    let Sched { s, .. } = make(|o| {
        o.max_concurrent = 2;
        o.per_repo_max = 1;
    });
    let mut t = Tracker::default();
    t.req(&s, "a1", key(Priority::Visible, Some("A")), &none);
    t.req(&s, "x", key(Priority::Visible, None), &none);
    let token = CancellationToken::new();
    t.req(&s, "a2", key(Priority::Visible, Some("A")), &token);
    t.req(&s, "b", key(Priority::Visible, Some("B")), &none);
    token.cancel();
    t.poll();
    assert_eq!(t.rejected.len(), 1);
    assert_eq!(t.rejected[0].1.code(), ErrorCode::Cancelled);
    t.release("a1");
    assert_eq!(t.order, ["a1", "x", "b"]);
}

#[test]
fn reports_stats_and_wait_time_metrics() {
    let Sched { s, clock, metrics } = make(|o| o.max_concurrent = 1);
    let a = take(&s, Priority::Visible);
    let mut q = s.acquire(key(Priority::Background, None), &CancellationToken::new());
    assert_eq!(
        s.stats().queued_by_priority,
        PriorityCounts {
            interactive: 0,
            visible: 0,
            background: 1,
            maintenance: 0
        }
    );
    clock.advance(250);
    a.release();
    assert!(poll_acquire(&mut q).unwrap().is_ok());
    assert_eq!(
        metrics.histogram_values("git.scheduler.wait_ms", &[("priority", "background")]),
        [250.0]
    );
    assert_eq!(s.stats().max_queue_depth, 1);
}

#[test]
fn validates_its_options() {
    let clock = FakeClock::new();
    let metrics = FakeMetrics::new();
    let base = || ProcessSchedulerOptions {
        per_repo_max: 1,
        ..opts(&clock, &metrics)
    };
    let bad: Vec<ProcessSchedulerOptions> = vec![
        ProcessSchedulerOptions {
            max_concurrent: 0,
            reserved_interactive: 0,
            ..base()
        },
        ProcessSchedulerOptions {
            max_concurrent: 2,
            reserved_interactive: 2,
            ..base()
        },
        ProcessSchedulerOptions {
            max_concurrent: 2,
            reserved_interactive: 0,
            per_repo_max: 0,
            ..base()
        },
        ProcessSchedulerOptions {
            max_concurrent: 2,
            reserved_interactive: 0,
            aging: Some(Duration::ZERO),
            ..base()
        },
        ProcessSchedulerOptions {
            max_concurrent: 2,
            reserved_interactive: 0,
            class_max: ClassMax {
                visible: Some(0),
                ..ClassMax::default()
            },
            ..base()
        },
    ];
    for o in bad {
        assert_eq!(
            ProcessScheduler::new(o).unwrap_err().code(),
            ErrorCode::Internal
        );
    }
}

#[test]
fn is_clamp_cpus_minus_1_2_8_on_posix() {
    assert_eq!(
        default_max_concurrent(&FakeEnv::with_cpus(Platform::Linux, 1)),
        2
    );
    assert_eq!(
        default_max_concurrent(&FakeEnv::with_cpus(Platform::Linux, 4)),
        3
    );
    assert_eq!(
        default_max_concurrent(&FakeEnv::with_cpus(Platform::Darwin, 32)),
        8
    );
}

#[test]
fn is_clamp_cpus_div_2_2_4_on_windows() {
    assert_eq!(
        default_max_concurrent(&FakeEnv::with_cpus(Platform::Win32, 2)),
        2
    );
    assert_eq!(
        default_max_concurrent(&FakeEnv::with_cpus(Platform::Win32, 7)),
        3
    );
    assert_eq!(
        default_max_concurrent(&FakeEnv::with_cpus(Platform::Win32, 64)),
        4
    );
}

// ---- GitExecutor.run ----

fn exec_inst() -> crate::locate::GitInstallation {
    fake_installation(InstOpts {
        env: Some(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/t"),
            ("GIT_DIR", "/evil"),
        ]),
        ..InstOpts::default()
    })
}

fn git() -> GitCommandBuilder {
    GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &exec_inst())
}

fn status() -> GitCommand {
    git()
        .sub("status")
        .flag("--porcelain=v2")
        .read_only()
        .build()
}

fn run_task(
    ex: &TestEx,
    exec: &GitExecutor,
    cmd: GitCommand,
    limits: RunOptions,
    opts: CallOptions,
) -> Task<Result<GitOutput>> {
    let exec = exec.clone();
    ex.spawn(async move { exec.run(&cmd, limits, &opts).await })
}

fn run_now(ex: &TestEx, exec: &GitExecutor, cmd: GitCommand) -> Result<GitOutput> {
    ex.finish(run_task(
        ex,
        exec,
        cmd,
        RunOptions::default(),
        CallOptions::default(),
    ))
}

fn cancelled_opts() -> (CancellationToken, CallOptions) {
    let token = CancellationToken::new();
    (token.clone(), CallOptions::with_cancel(token))
}

fn controllable(o: ExecOpts) -> (ControllableProcessSpawner, crate::test_support::Stack) {
    let spawner = ControllableProcessSpawner::new();
    let stack = make_executor(Arc::new(spawner.clone()), o);
    (spawner, stack)
}

fn find<'a>(records: &'a [LogRecord], message: &str) -> Vec<&'a LogRecord> {
    records.iter().filter(|r| r.message == message).collect()
}

#[test]
fn spawns_the_command_exactly_as_built_and_returns_its_output() {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["status", "--porcelain=v2"])
        .stdout_chunks(&["1 .M", " a\n"])
        .stderr("warning: x\n")
        .exit(0);
    let stack = make_executor(Arc::new(spawner.clone()), ExecOpts::default());
    let ex = TestEx::new();
    let cmd = status();
    let out = run_now(&ex, &stack.executor, cmd.clone()).unwrap();
    assert_eq!(dec(&out.stdout), "1 .M a\n");
    assert_eq!(out.stderr, "warning: x\n");
    assert_eq!(out.exit_code, 0);
    let spec = spawner.calls()[0].spec.clone();
    assert_eq!(spec.executable.to_string_lossy(), "/usr/bin/git");
    assert_eq!(spec.args, cmd.args);
    assert_eq!(spec.cwd.unwrap().to_string_lossy(), "/repo");
    assert_eq!(spec.stdin, ProcessStdin::Ignore);
    assert_eq!(spec.windows_hide, Some(true));
    assert_eq!(spec.env, cmd.env);
    assert!(!spec.env.contains_key("GIT_DIR"));
    assert_eq!(spec.env["GIT_OPTIONAL_LOCKS"], "0");
    assert_eq!(
        stack
            .metrics
            .counter_value("git.spawn", &[("subcommand", "status")]),
        1
    );
    spawner.verify_all_consumed();
}

#[test]
fn measures_the_duration_on_the_monotonic_clock() {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::with_clock(&clock);
    spawner.on(&["status"]).delay(300).exit(0);
    let stack = make_executor(
        Arc::new(spawner),
        ExecOpts {
            clock: Some(clock.clone()),
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    clock.advance(300);
    assert_eq!(ex.finish(p).unwrap().duration, Duration::from_millis(300));
}

#[test]
fn writes_stdin_bytes_secrets_travel_only_here() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["commit"]).await_stdin_close().exit(0);
    let stack = make_executor(Arc::new(spawner.clone()), ExecOpts::default());
    let ex = TestEx::new();
    let cmd = git()
        .sub("commit")
        .flag("-F")
        .arg("-")
        .stdin("message\n")
        .build();
    run_now(&ex, &stack.executor, cmd).unwrap();
    assert_eq!(dec(&spawner.calls()[0].stdin()), "message\n");
}

#[test]
fn treats_expected_non_zero_exits_as_success() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["diff"]).stdout("diff --git").exit(1);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let cmd = git()
        .sub("diff")
        .flag("--exit-code")
        .expect_exit(&[0, 1])
        .read_only()
        .build();
    assert_eq!(run_now(&ex, &stack.executor, cmd).unwrap().exit_code, 1);
}

#[test]
fn classifies_unexpected_exits_through_the_stderr_classifier() {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["status"])
        .stderr("fatal: not a git repository (or any of the parent directories): .git\n")
        .exit(128);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let (r, logs) = capture_logs(|| run_now(&ex, &stack.executor, status()));
    let e = unwrap_err(r);
    assert_eq!(e.code(), ErrorCode::NotARepository);
    assert_eq!(e.details().exit_code(), Some(128));
    assert_eq!(e.details().git_version(), Some("2.43.0"));
    assert_eq!(
        e.details().get("matcher").and_then(DetailValue::as_str),
        Some("notARepository")
    );
    assert_eq!(e.details().command().unwrap()[0], "git");
    assert!(
        e.details()
            .stderr_tail()
            .unwrap()
            .contains("not a git repository")
    );
    assert_eq!(
        stack
            .metrics
            .counter_value("git.failed", &[("code", "NotARepository")]),
        1
    );
    assert_eq!(find(&logs, "git.failed").len(), 1);
}

#[test]
fn unmatched_failures_are_git_failed_with_the_exit_code() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["log"]).stderr("something odd\n").exit(3);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let e = unwrap_err(run_now(&ex, &stack.executor, git().sub("log").build()));
    assert_eq!(e.code(), ErrorCode::GitFailed);
    assert_eq!(
        e.message(),
        &Message::new(
            "error.git.failed",
            "git {subcommand} failed with exit code {exitCode}."
        )
        .with_param("subcommand", "log")
        .with_param("exitCode", 3)
    );
}

#[test]
fn passes_the_stdout_tail_to_the_classifier_nothing_to_commit() {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["commit"])
        .stdout("On branch main\nnothing to commit, working tree clean\n")
        .exit(1);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    assert_eq!(
        unwrap_err(run_now(&ex, &stack.executor, git().sub("commit").build())).code(),
        ErrorCode::NothingToCommit
    );
}

#[test]
fn a_process_killed_by_someone_else_is_git_failed_with_the_signal() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["log"]).signal("SIGSEGV");
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let e = unwrap_err(run_now(&ex, &stack.executor, git().sub("log").build()));
    assert_eq!(e.code(), ErrorCode::GitFailed);
    assert_eq!(
        e.details().get("signal").and_then(DetailValue::as_str),
        Some("SIGSEGV")
    );
}

async fn collect(mut stdout: GitStdout) -> String {
    let mut s = String::new();
    while let Some(c) = stdout.next().await {
        s.push_str(&dec(&c));
    }
    s
}

#[test]
fn rejected_and_tampered_commands_fail_with_invalid_argument_without_spawning() {
    let spawner = FakeProcessSpawner::new();
    let stack = make_executor(Arc::new(spawner.clone()), ExecOpts::default());
    let ex = TestEx::new();
    assert_eq!(
        unwrap_err(run_now(
            &ex,
            &stack.executor,
            git().sub("log").flag("--").build()
        ))
        .code(),
        ErrorCode::InvalidArgument
    );
    let s = status();
    let mut env = s.env.clone();
    env.insert("GIT_DIR".to_owned(), "/evil".to_owned());
    let tampered = GitCommand { env, ..s };
    assert_eq!(
        unwrap_err(run_now(&ex, &stack.executor, tampered.clone())).code(),
        ErrorCode::InvalidArgument
    );
    let bad_config = GitCommand {
        args: ["-c", "core.pager=evil", "status"]
            .map(str::to_owned)
            .to_vec(),
        ..status()
    };
    assert_eq!(
        unwrap_err(run_now(&ex, &stack.executor, bad_config)).code(),
        ErrorCode::InvalidArgument
    );
    let GitStream { stdout, done, .. } = stack.executor.stream(&tampered, &CallOptions::default());
    assert_eq!(unwrap_err(ex.run(done)).code(), ErrorCode::InvalidArgument);
    let completion = stdout.completion();
    assert_eq!(ex.run(collect(stdout)), "");
    assert_eq!(
        unwrap_err(ex.run(completion)).code(),
        ErrorCode::InvalidArgument
    );
    assert!(spawner.calls().is_empty());
}

#[test]
fn maps_spawn_failures_missing_git_to_git_not_found_missing_cwd_to_not_found_others_kept() {
    let spawner = FakeProcessSpawner::new();
    let nf =
        |path: &str| AppError::new(ErrorCode::NotFound, Message::new("k", "f")).with_path(path);
    spawner.on(&["status"]).spawn_error(nf("/usr/bin/git"));
    spawner.on(&["log"]).spawn_error(nf("/gone"));
    spawner.on(&["diff"]).spawn_error(fake_error(ErrorCode::Io));
    spawner
        .on(&["show"])
        .spawn_error(fake_error(ErrorCode::NotFound));
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let e1 = unwrap_err(run_now(&ex, &stack.executor, status()));
    assert_eq!(e1.code(), ErrorCode::GitNotFound);
    assert_eq!(e1.details().path(), Some("/usr/bin/git"));
    let e2 = unwrap_err(run_now(&ex, &stack.executor, git().sub("log").build()));
    assert_eq!(e2.code(), ErrorCode::NotFound);
    assert!(e2.details().command().is_some());
    assert_eq!(
        unwrap_err(run_now(&ex, &stack.executor, git().sub("diff").build())).code(),
        ErrorCode::Io
    );
    assert_eq!(
        unwrap_err(run_now(&ex, &stack.executor, git().sub("show").build())).code(),
        ErrorCode::GitNotFound
    );
    assert_eq!(
        stack
            .metrics
            .counter_value("git.spawn.failed", &[("subcommand", "status")]),
        1
    );
}

#[test]
fn a_command_timeout_kills_the_process_tree_and_maps_to_timeout() {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::with_clock(&clock);
    spawner.on(&["commit"]).stderr("running hook...\n").hang();
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        git()
            .sub("commit")
            .timeout(Duration::from_millis(1000))
            .build(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    clock.advance(999);
    ex.assert_pending(&p);
    clock.advance(1);
    let e = unwrap_err(ex.finish(p));
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert!(e.is_retryable());
    assert_eq!(
        e.details().get("timeoutMs").and_then(DetailValue::as_i64),
        Some(1000)
    );
    assert!(e.details().stderr_tail().unwrap().contains("running hook"));
    assert_eq!(spawner.calls()[0].killed(), Some(KillMode::Tree));
    assert_eq!(stack.scheduler.stats().running, 0);
}

#[test]
fn a_call_deadline_covers_queueing_and_running() {
    let clock = FakeClock::new();
    let (spawner, stack) = controllable(ExecOpts {
        clock: Some(clock.clone()),
        max_concurrent: 1,
        reserved_interactive: 0,
        ..ExecOpts::default()
    });
    let ex = TestEx::new();
    let blocker = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    let first = spawner.next();
    let queued = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions {
            timeout: Some(Duration::from_millis(500)),
            ..CallOptions::default()
        },
    );
    ex.settle();
    clock.advance(500);
    assert_eq!(unwrap_err(ex.finish(queued)).code(), ErrorCode::Timeout);
    assert_eq!(spawner.processes().len(), 1);
    first.exit(0);
    ex.finish(blocker).unwrap();

    let running = run_task(
        &ex,
        &stack.executor,
        git().sub("commit").build(),
        RunOptions::default(),
        CallOptions {
            timeout: Some(Duration::from_millis(200)),
            ..CallOptions::default()
        },
    );
    ex.settle();
    let proc = spawner.next();
    clock.advance(200);
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    proc.exit_with_signal("SIGKILL");
    assert_eq!(unwrap_err(ex.finish(running)).code(), ErrorCode::Timeout);
}

#[test]
fn cancel_of_a_running_kill_class_command_kills_it_and_returns_cancelled() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let (token, o) = cancelled_opts();
    let p = run_task(&ex, &stack.executor, status(), RunOptions::default(), o);
    ex.settle();
    let proc = spawner.next();
    proc.emit_stdout("partial");
    token.cancel();
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    proc.exit_with_signal("SIGTERM");
    let e = unwrap_err(ex.finish(p));
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert!(e.details().command().is_some());
    assert_eq!(stack.scheduler.stats().running, 0);
}

#[test]
fn cancel_while_queued_never_spawns_and_returns_cancelled() {
    let (spawner, stack) = controllable(ExecOpts {
        max_concurrent: 1,
        reserved_interactive: 0,
        ..ExecOpts::default()
    });
    let ex = TestEx::new();
    let blocker = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    let first = spawner.next();
    let (token, o) = cancelled_opts();
    let queued = run_task(&ex, &stack.executor, status(), RunOptions::default(), o);
    ex.settle();
    assert_eq!(stack.scheduler.stats().queued, 1);
    token.cancel();
    assert_eq!(unwrap_err(ex.finish(queued)).code(), ErrorCode::Cancelled);
    assert_eq!(spawner.processes().len(), 1);
    first.exit(0);
    ex.finish(blocker).unwrap();
    let (token, o) = cancelled_opts();
    token.cancel();
    assert_eq!(
        unwrap_err(ex.finish(run_task(
            &ex,
            &stack.executor,
            status(),
            RunOptions::default(),
            o
        )))
        .code(),
        ErrorCode::Cancelled
    );
    assert_eq!(spawner.processes().len(), 1);
}

#[test]
fn cancel_of_a_running_queued_only_command_lets_it_finish_with_its_real_outcome() {
    let ((), logs) = capture_logs(|| {
        let (spawner, stack) = controllable(ExecOpts::default());
        let ex = TestEx::new();
        let (token, o) = cancelled_opts();
        let p = run_task(
            &ex,
            &stack.executor,
            git().sub("commit").build(),
            RunOptions::default(),
            o,
        );
        ex.settle();
        let proc = spawner.next();
        token.cancel();
        ex.settle();
        assert_eq!(proc.kill_mode(), None);
        proc.emit_stdout("[main abc123] msg\n");
        proc.exit(0);
        assert!(dec(&ex.finish(p).unwrap().stdout).contains("[main abc123]"));
    });
    assert_eq!(find(&logs, "git.cancel.ignored").len(), 1);
}

#[test]
fn cooperative_cancel_asks_git_to_stop_gracefully() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let cmd = git()
        .sub("fetch")
        .cancellable(CancelMode::Cooperative)
        .build();
    let (token, o) = cancelled_opts();
    let p = run_task(&ex, &stack.executor, cmd.clone(), RunOptions::default(), o);
    ex.settle();
    let proc = spawner.next();
    token.cancel();
    assert_eq!(proc.kill_mode(), Some(KillMode::Graceful));
    proc.exit_with_signal("SIGTERM");
    assert_eq!(unwrap_err(ex.finish(p)).code(), ErrorCode::Cancelled);

    let (token2, o2) = cancelled_opts();
    let p2 = run_task(&ex, &stack.executor, cmd, RunOptions::default(), o2);
    ex.settle();
    let proc2 = spawner.next();
    token2.cancel();
    proc2.exit(0);
    assert_eq!(ex.finish(p2).unwrap().exit_code, 0);
}

const LOCKED: &str = "fatal: Unable to create '/repo/.git/index.lock': File exists.\n";

#[test]
fn retries_a_read_only_command_once_on_index_locked() {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::with_clock(&clock);
    spawner.on(&["status"]).stderr(LOCKED).exit(128).times(2);
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock.clone()),
            retry_delay_ms: 100,
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    assert_eq!(spawner.calls().len(), 1);
    clock.advance(100);
    let e = unwrap_err(ex.finish(p));
    assert_eq!(e.code(), ErrorCode::IndexLocked);
    assert!(e.is_retryable());
    assert_eq!(spawner.calls().len(), 2);
    assert_eq!(
        stack
            .metrics
            .counter_value("git.retry", &[("reason", "indexLock")]),
        1
    );

    spawner.on(&["status"]).stderr(LOCKED).exit(128);
    spawner.on(&["status"]).stdout("ok").exit(0);
    let p2 = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    clock.advance(100);
    assert_eq!(dec(&ex.finish(p2).unwrap().stdout), "ok");
}

#[test]
fn does_not_retry_writes_on_index_locked_and_the_retry_wait_honours_cancellation() {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::with_clock(&clock);
    spawner.on(&["commit"]).stderr(LOCKED).exit(128);
    spawner.on(&["status"]).stderr(LOCKED).exit(128);
    let stack = make_executor(
        Arc::new(spawner.clone()),
        ExecOpts {
            clock: Some(clock),
            ..ExecOpts::default()
        },
    );
    let ex = TestEx::new();
    assert_eq!(
        unwrap_err(run_now(&ex, &stack.executor, git().sub("commit").build())).code(),
        ErrorCode::IndexLocked
    );
    assert_eq!(spawner.calls().len(), 1);
    let (token, o) = cancelled_opts();
    let p = run_task(&ex, &stack.executor, status(), RunOptions::default(), o);
    ex.settle();
    token.cancel();
    assert_eq!(unwrap_err(ex.finish(p)).code(), ErrorCode::Cancelled);
    assert_eq!(spawner.calls().len(), 2);
}

#[test]
fn kills_the_process_when_stdout_exceeds_max_stdout_bytes() {
    let spawner = ControllableProcessSpawner::exiting_on_kill();
    let stack = make_executor(Arc::new(spawner.clone()), ExecOpts::default());
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        git().sub("log").read_only().build(),
        RunOptions {
            max_stdout_bytes: Some(10),
        },
        CallOptions::default(),
    );
    ex.settle();
    let proc = spawner.next();
    proc.emit_stdout("12345678");
    proc.emit_stdout("90abc");
    let e = unwrap_err(ex.finish(p));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("outputTooLarge")
    );
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
}

#[test]
fn collects_large_output_exactly_and_decodes_multi_byte_stderr_split_across_chunks() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        git()
            .sub("cat-file")
            .arg("blob")
            .arg("HEAD:big")
            .read_only()
            .build(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    let proc = spawner.next();
    let chunk = vec![0x61u8; 64 * 1024];
    for _ in 0..80 {
        proc.emit_stdout(&chunk);
    }
    let euro = "€ünï".as_bytes();
    proc.emit_stderr(&euro[..2]);
    proc.emit_stderr(&euro[2..]);
    proc.exit(0);
    let out = ex.finish(p).unwrap();
    assert_eq!(out.stdout.len(), 80 * 64 * 1024);
    assert!(out.stdout.iter().all(|&b| b == 0x61));
    assert_eq!(out.stderr, "€ünï");
}

#[test]
fn passes_the_priority_and_repository_to_the_scheduler() {
    let (spawner, stack) = controllable(ExecOpts {
        max_concurrent: 2,
        reserved_interactive: 1,
        ..ExecOpts::default()
    });
    let ex = TestEx::new();
    let with = |p: Priority| CallOptions {
        priority: Some(p),
        ..CallOptions::default()
    };
    let bg = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        with(Priority::Background),
    );
    ex.settle();
    let bg_proc = spawner.next();
    let visible = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    assert_eq!(stack.scheduler.stats().queued_by_priority.visible, 1);
    let interactive = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        with(Priority::Interactive),
    );
    ex.settle();
    let i_proc = spawner.next();
    let running = stack.scheduler.stats().running_by_priority;
    assert_eq!((running.background, running.interactive), (1, 1));
    i_proc.exit(0);
    bg_proc.exit(0);
    ex.settle();
    spawner.next().exit(0);
    for t in [bg, visible, interactive] {
        ex.finish(t).unwrap();
    }
}

// ---- GitExecutor.stream ----

#[test]
fn streams_stdout_chunks_and_stderr_text_then_completes() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let GitStream {
        stdout,
        mut stderr,
        done,
        ..
    } = stack.executor.stream(
        &git().sub("log").flag("-z").read_only().build(),
        &CallOptions::default(),
    );
    let completion = stdout.completion();
    let out = ex.spawn(collect(stdout));
    let err = ex.spawn(async move {
        let mut t = String::new();
        while let Some(x) = stderr.next().await {
            t.push_str(&x);
        }
        t
    });
    ex.settle();
    let proc = spawner.next();
    proc.emit_stdout("a\0");
    ex.settle();
    proc.emit_stderr("hook: ok\n");
    ex.settle();
    proc.emit_stdout("b\0");
    ex.settle();
    proc.exit(0);
    assert_eq!(ex.finish(out), "a\0b\0");
    assert_eq!(ex.finish(err), "hook: ok\n");
    let meta = ex.run(done).unwrap();
    assert_eq!((meta.exit_code, meta.stderr.as_str()), (0, "hook: ok\n"));
    assert_eq!(
        ex.run(completion).unwrap(),
        StreamSummary {
            count: 2,
            partial: false
        }
    );
}

#[test]
fn a_failing_command_ends_the_stream_with_the_classified_error() {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["log"])
        .stdout("x")
        .stderr("fatal: bad revision 'nope'\n")
        .exit(128);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let GitStream { stdout, done, .. } = stack.executor.stream(
        &git()
            .sub("log")
            .rev(&Revspec::parse("nope").unwrap())
            .read_only()
            .build(),
        &CallOptions::default(),
    );
    let completion = stdout.completion();
    assert_eq!(ex.run(collect(stdout)), "x");
    let c = unwrap_err(ex.run(completion));
    assert_eq!(c.code(), ErrorCode::UnknownRevision);
    assert_eq!(
        c.details().get("partial").and_then(DetailValue::as_bool),
        Some(true)
    );
    assert_eq!(unwrap_err(ex.run(done)).code(), ErrorCode::UnknownRevision);
}

#[test]
fn done_settles_even_if_stdout_is_never_iterated() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["status"]).stdout("small").exit(0);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let s = stack.executor.stream(&status(), &CallOptions::default());
    assert_eq!(ex.run(s.done.clone()).unwrap().exit_code, 0);
}

/// Reads one chunk and hands the stream back.
fn next_chunk(ex: &TestEx, mut stdout: GitStdout) -> (GitStdout, Option<Vec<u8>>) {
    ex.run(async move {
        let c = stdout.next().await;
        (stdout, c)
    })
}

#[test]
fn cancelling_stdout_kills_a_kill_class_command() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let GitStream { stdout, done, .. } = stack.executor.stream(&status(), &CallOptions::default());
    done.poke();
    let proc = spawner.next();
    proc.emit_stdout("one");
    let (stdout, first) = next_chunk(&ex, stdout);
    assert_eq!(dec(&first.unwrap()), "one");
    stdout.cancel();
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    proc.exit_with_signal("SIGKILL");
    assert_eq!(unwrap_err(ex.run(done)).code(), ErrorCode::Cancelled);
    assert_eq!(
        unwrap_err(ex.run(stdout.completion())).code(),
        ErrorCode::Cancelled
    );
}

#[test]
fn cancelling_stdout_before_iterating_also_kills_and_breaking_out_of_the_loop_does_too() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let s = stack.executor.stream(&status(), &CallOptions::default());
    s.done.poke();
    let proc = spawner.next();
    s.stdout.cancel();
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    proc.exit_with_signal("SIGKILL");
    assert_eq!(
        unwrap_err(ex.run(s.done.clone())).code(),
        ErrorCode::Cancelled
    );

    let GitStream { stdout, done, .. } = stack.executor.stream(&status(), &CallOptions::default());
    done.poke();
    let proc2 = spawner.next();
    proc2.emit_stdout("x");
    let first = ex.run(async move {
        let mut stdout = stdout;
        let c = stdout.next().await;
        drop(stdout); // `break`
        c
    });
    assert_eq!(dec(&first.unwrap()), "x");
    assert_eq!(proc2.kill_mode(), Some(KillMode::Tree));
    proc2.exit_with_signal("SIGKILL");
    assert_eq!(unwrap_err(ex.run(done)).code(), ErrorCode::Cancelled);
}

#[test]
fn cancelling_stdout_of_a_queued_only_command_drains_it_and_keeps_the_real_outcome() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let s = stack
        .executor
        .stream(&git().sub("commit").build(), &CallOptions::default());
    s.done.poke();
    let proc = spawner.next();
    s.stdout.cancel();
    ex.settle();
    assert_eq!(proc.kill_mode(), None);
    proc.emit_stdout("more output nobody reads");
    proc.exit(0);
    assert_eq!(ex.run(s.done.clone()).unwrap().exit_code, 0);
    assert_eq!(
        unwrap_err(ex.run(s.stdout.completion())).code(),
        ErrorCode::Cancelled
    );
}

#[test]
fn an_external_cancellation_kills_a_running_kill_class_stream() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let (token, o) = cancelled_opts();
    let s = stack.executor.stream(&status(), &o);
    s.done.poke();
    let proc = spawner.next();
    token.cancel();
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    proc.exit_with_signal("SIGKILL");
    assert_eq!(
        unwrap_err(ex.run(s.done.clone())).code(),
        ErrorCode::Cancelled
    );
    assert_eq!(
        unwrap_err(ex.run(s.stdout.completion())).code(),
        ErrorCode::Cancelled
    );
}

#[test]
fn interactive_stdin_reaches_the_process_a_closed_stream_ignores_writes() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let s = Arc::new(
        stack.executor.stream(
            &git()
                .sub("cat-file")
                .flag("--batch-command")
                .read_only()
                .interactive_stdin()
                .build(),
            &CallOptions::default(),
        ),
    );
    s.done.poke();
    let proc = spawner.next();
    assert_eq!(proc.spec().stdin, ProcessStdin::Pipe);
    let writer = Arc::clone(&s);
    ex.run(async move {
        writer.stdin.write(b"info HEAD\n").await;
        writer.stdin.write(b"flush\n").await;
    });
    assert_eq!(proc.stdin_text(), "info HEAD\nflush\n");
    s.stdin.close();
    ex.settle();
    assert!(proc.stdin_closed());
    proc.exit(0);
    ex.run(s.done.clone()).unwrap();
    let failed = Arc::new(stack.executor.stream(
        &GitCommand {
            subcommand: "nope".to_owned(),
            ..status()
        },
        &CallOptions::default(),
    ));
    let writer = Arc::clone(&failed);
    ex.run(async move { writer.stdin.write(b"ignored").await });
    failed.stdin.close();
    assert_eq!(
        unwrap_err(ex.run(failed.done.clone())).code(),
        ErrorCode::InvalidArgument
    );
}

// ---- TimingGitExecutor / LoggingGitExecutor ----

fn plain_git() -> GitCommandBuilder {
    GitCommandBuilder::new(
        Some(&fake_repo("repo-1", false)),
        &fake_installation(InstOpts::default()),
    )
}

async fn drain_stream(runner: Arc<dyn GitRunner>, cmd: GitCommand) -> Result<()> {
    let GitStream {
        mut stdout, done, ..
    } = runner.stream(&cmd, &CallOptions::default());
    while let Some(chunk) = stdout.next().await {
        assert_eq!(chunk.len(), 1);
    }
    done.await.map(|_| ())
}

#[test]
fn records_duration_and_calls_per_subcommand_and_outcome_for_run_and_stream() {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::with_clock(&clock);
    spawner.on(&["status"]).delay(40).exit(0);
    spawner
        .on(&["log"])
        .stderr("fatal: bad revision 'x'\n")
        .exit(128);
    spawner.on(&["diff"]).stdout("d").exit(0);
    let stack = make_executor(
        Arc::new(spawner),
        ExecOpts {
            clock: Some(clock.clone()),
            ..ExecOpts::default()
        },
    );
    let metrics = FakeMetrics::new();
    let timed: Arc<dyn GitRunner> = Arc::new(TimingGitExecutor::new(
        Arc::new(stack.executor.clone()),
        Arc::new(clock.clone()),
        Arc::clone(&metrics) as Arc<dyn Metrics>,
    ));
    let ex = TestEx::new();
    let t = Arc::clone(&timed);
    let p = ex.spawn(async move {
        t.run(
            &plain_git().sub("status").build(),
            RunOptions::default(),
            &CallOptions::default(),
        )
        .await
    });
    ex.settle();
    clock.advance(40);
    ex.finish(p).unwrap();
    let t = Arc::clone(&timed);
    let _ = ex.run(async move {
        t.run(
            &plain_git().sub("log").build(),
            RunOptions::default(),
            &CallOptions::default(),
        )
        .await
    });
    ex.run(drain_stream(
        Arc::clone(&timed),
        plain_git().sub("diff").build(),
    ))
    .unwrap();
    assert_eq!(
        metrics.histogram_values(
            "git.duration_ms",
            &[("subcommand", "status"), ("outcome", "ok"), ("mode", "run")]
        ),
        [40.0]
    );
    assert_eq!(
        metrics.counter_value(
            "git.calls",
            &[
                ("subcommand", "log"),
                ("outcome", "UnknownRevision"),
                ("mode", "run")
            ]
        ),
        1
    );
    assert_eq!(
        metrics.counter_value(
            "git.calls",
            &[
                ("subcommand", "diff"),
                ("outcome", "ok"),
                ("mode", "stream")
            ]
        ),
        1
    );
}

/// The decorator's own records: the inner executor also logs `git.failed` (at `debug`) for
/// classified failures, which TypeScript sent to a different logger.
fn warn_or_ok<'a>(records: &'a [LogRecord], message: &str) -> Vec<&'a LogRecord> {
    records
        .iter()
        .filter(|r| r.message == message && (message != "git.failed" || r.level == Level::WARN))
        .collect()
}

#[test]
fn logs_successes_at_debug_and_failures_at_warn_with_the_redacted_argv_only() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["status"]).stdout("secret-ish output").exit(0);
    spawner
        .on(&["log"])
        .stderr("fatal: bad revision 'x'\n")
        .exit(128);
    spawner.on(&["diff"]).exit(0);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let logged: Arc<dyn GitRunner> =
        Arc::new(LoggingGitExecutor::new(Arc::new(stack.executor.clone())));
    let ((), records) = capture_logs(|| {
        let ex = TestEx::new();
        let l = Arc::clone(&logged);
        ex.run(async move {
            let opts = CallOptions {
                correlation_id: Some("c-1".to_owned()),
                ..CallOptions::default()
            };
            l.run(
                &plain_git().sub("status").build(),
                RunOptions::default(),
                &opts,
            )
            .await
            .unwrap();
            let _ = l
                .run(
                    &plain_git().sub("log").build(),
                    RunOptions::default(),
                    &CallOptions::default(),
                )
                .await;
        });
        ex.run(drain_stream(
            Arc::clone(&logged),
            plain_git().sub("diff").build(),
        ))
        .unwrap();
    });
    let ok = warn_or_ok(&records, "git.ok");
    assert_eq!(ok.len(), 2);
    assert_eq!(ok[0].level, Level::DEBUG);
    assert_eq!(ok[0].fields["correlation_id"], "c-1");
    assert_eq!(ok[0].fields["exit_code"], "0");
    assert!(!format!("{records:?}").contains("secret-ish output"));
    let failed = warn_or_ok(&records, "git.failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].level, Level::WARN);
    assert_eq!(failed[0].fields["code"], "UnknownRevision");
    assert_eq!(failed[0].fields["exit_code"], "128");
}

#[test]
fn never_logs_environment_values_proxy_credentials_askpass_ssh_command() {
    let values: &[(&str, &str)] = &[
        (
            "HTTPS_PROXY",
            "http://proxyuser:fake-proxy-pass@proxy.invalid:3128",
        ),
        ("GIT_SSH_COMMAND", "ssh -i /home/u/.ssh/fake_key_marker"),
        ("GIT_ASKPASS", "/opt/fake-askpass-marker"),
        ("GNUPGHOME", "/home/u/.fake-gnupg-marker"),
    ];
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["status"]).exit(0);
    spawner
        .on(&["fetch"])
        .stderr("fatal: unable to access remote\n")
        .exit(128);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let logged: Arc<dyn GitRunner> =
        Arc::new(LoggingGitExecutor::new(Arc::new(stack.executor.clone())));
    let mut env: Vec<(&str, &str)> = vec![("PATH", "/usr/bin")];
    env.extend_from_slice(values);
    let inst = fake_installation(InstOpts {
        env: Some(&env),
        ..InstOpts::default()
    });
    let status = GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
        .sub("status")
        .build();
    let fetch = GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
        .sub("fetch")
        .build();
    for (k, v) in values {
        assert_eq!(status.env[*k], *v);
    }
    let (failed, records) = capture_logs(|| {
        let ex = TestEx::new();
        let l = Arc::clone(&logged);
        ex.run(async move {
            l.run(&status, RunOptions::default(), &CallOptions::default())
                .await
                .unwrap();
            l.run(&fetch, RunOptions::default(), &CallOptions::default())
                .await
        })
    });
    let e = unwrap_err(failed);
    let text = format!("{records:?} {}", serde_json::to_string(&e).unwrap());
    for (_, v) in values {
        assert!(!text.contains(v), "{v}");
    }
    assert!(!text.contains("fake-proxy-pass"));
}

/// Records of the kernel's redacting subscriber (what a host installs).
#[derive(Default)]
struct KernelSink(std::sync::Mutex<Vec<gitaverse_kernel::LogRecord>>);

impl gitaverse_kernel::LogSink for KernelSink {
    fn write(&self, record: &gitaverse_kernel::LogRecord) -> Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

#[test]
fn under_the_host_redacting_subscriber_no_env_value_or_credential_reaches_a_log_record() {
    use gitaverse_kernel::{LogLevel, LogOptions, LogSink, RedactingSubscriber};
    let proxy = "http://proxyuser:fake-proxy-pass-2@proxy.invalid:3128";
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(&["fetch"])
        .stderr("fatal: unable to access 'https://bob:fake-url-pass@host.invalid/r'\n")
        .exit(128);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let logged: Arc<dyn GitRunner> =
        Arc::new(LoggingGitExecutor::new(Arc::new(stack.executor.clone())));
    let inst = fake_installation(InstOpts {
        env: Some(&[("PATH", "/usr/bin"), ("HTTPS_PROXY", proxy)]),
        ..InstOpts::default()
    });
    let fetch = GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
        .sub("fetch")
        .arg("https://bob:fake-url-pass@host.invalid/r")
        .build();
    let sink = Arc::new(KernelSink::default());
    let subscriber = RedactingSubscriber::new(
        &[Arc::clone(&sink) as Arc<dyn LogSink>],
        Some(LogLevel::Trace),
        LogOptions::default(),
    );
    let failed = tracing::subscriber::with_default(subscriber, || {
        let _span = tracing::info_span!("request", repo_id = "repo-1").entered();
        let ex = TestEx::new();
        let l = Arc::clone(&logged);
        ex.run(async move {
            l.run(&fetch, RunOptions::default(), &CallOptions::default())
                .await
        })
    });
    assert!(failed.is_err());
    let records = sink.0.lock().unwrap().clone();
    assert!(records.iter().any(|r| r.msg == "git.failed"));
    let text = serde_json::to_string(&records).unwrap();
    assert!(text.contains("repo-1"));
    for leak in ["fake-proxy-pass-2", "proxyuser", "fake-url-pass", proxy] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
}

#[test]
fn logs_cancellations_at_debug() {
    let spawner = FakeProcessSpawner::new();
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let logged = LoggingGitExecutor::new(Arc::new(stack.executor.clone()));
    let ((), records) = capture_logs(|| {
        let (token, o) = cancelled_opts();
        token.cancel();
        let ex = TestEx::new();
        let r = ex.run(async move {
            logged
                .run(
                    &plain_git().sub("status").build(),
                    RunOptions::default(),
                    &o,
                )
                .await
        });
        assert_eq!(unwrap_err(r).code(), ErrorCode::Cancelled);
    });
    let cancelled = warn_or_ok(&records, "git.cancelled");
    assert_eq!(cancelled[0].level, Level::DEBUG);
    assert!(warn_or_ok(&records, "git.failed").is_empty());
}

// ---- Rust-only: dropping the last handle ----

#[test]
fn dropping_a_run_future_kills_a_kill_class_process_and_frees_its_slot() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        status(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    let proc = spawner.next();
    assert_eq!(stack.scheduler.stats().running, 1);
    drop(p);
    ex.settle();
    assert_eq!(proc.kill_mode(), Some(KillMode::Tree));
    assert_eq!(stack.scheduler.stats().running, 0);
}

#[test]
fn dropping_a_run_future_leaves_a_queued_only_process_running() {
    let (spawner, stack) = controllable(ExecOpts::default());
    let ex = TestEx::new();
    let p = run_task(
        &ex,
        &stack.executor,
        git().sub("commit").build(),
        RunOptions::default(),
        CallOptions::default(),
    );
    ex.settle();
    let proc = spawner.next();
    drop(p);
    ex.settle();
    assert_eq!(proc.kill_mode(), None);
    assert_eq!(stack.scheduler.stats().running, 0);
}

#[test]
fn settle_hooks_see_the_outcome_once() {
    let spawner = FakeProcessSpawner::new();
    spawner.on(&["status"]).exit(0);
    let stack = make_executor(Arc::new(spawner), ExecOpts::default());
    let ex = TestEx::new();
    let s = stack.executor.stream(&status(), &CallOptions::default());
    let seen: Arc<std::sync::Mutex<Vec<i32>>> = Arc::default();
    let record = Arc::clone(&seen);
    s.done
        .on_settled(move |r| record.lock().unwrap().push(r.as_ref().unwrap().exit_code));
    ex.run(s.done.clone()).unwrap();
    let late = Arc::clone(&seen);
    s.done
        .on_settled(move |r| late.lock().unwrap().push(r.as_ref().unwrap().exit_code + 1));
    assert_eq!(*seen.lock().unwrap(), [0, 1]);
}

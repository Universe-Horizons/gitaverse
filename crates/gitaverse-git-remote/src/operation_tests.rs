//! Port of `remote/internal/operation.test.ts`.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::{FutureExt, StreamExt};
use gitaverse_kernel::{ErrorCode, Message, Resolver, deferred};
use gitaverse_ports::{ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate};

use super::*;

fn meter_event(phase: ProgressPhase, current: u64) -> ProgressEvent {
    ProgressEvent::Progress(ProgressUpdate {
        source: ProgressSource::Local,
        phase,
        title: format!("{phase:?}"),
        current,
        total: Some(100),
        percent: u8::try_from(current.min(100)).ok(),
        bytes: None,
        bytes_per_second: None,
        done: false,
    })
}

fn msg(text: &str) -> ProgressEvent {
    ProgressEvent::Message(ProgressMessage {
        source: ProgressSource::Local,
        text: text.to_owned(),
    })
}

fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

/// An operation whose runner the test finishes by hand.
struct Manual {
    op: NetworkOperation<String>,
    finish: Resolver<Result<String>>,
    control: Arc<Mutex<Option<OperationControl>>>,
}

impl Manual {
    fn new(external: &CancellationToken) -> Self {
        let (finish, done) = deferred::<Result<String>>();
        let control: Arc<Mutex<Option<OperationControl>>> = Arc::default();
        let slot = Arc::clone(&control);
        let op = start_operation(
            move |c| {
                *slot.lock().unwrap() = Some(c);
                async move { done.await.unwrap_or_else(|| Err(AppError::cancelled())) }
            },
            external,
            None,
        );
        Self {
            op,
            finish,
            control,
        }
    }

    fn ctl(&self) -> OperationControl {
        self.control.lock().unwrap().clone().expect("started")
    }
}

fn manual() -> Manual {
    Manual::new(&CancellationToken::new())
}

fn summary(count: u64) -> StreamSummary {
    StreamSummary {
        count,
        partial: false,
    }
}

#[test]
fn starts_eagerly_and_settles_result_and_completion_without_being_iterated() {
    let started = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&started);
    let op = start_operation(
        move |_| {
            flag.store(true, Ordering::SeqCst);
            async { Ok(42) }
        },
        &CancellationToken::new(),
        None,
    );
    assert!(started.load(Ordering::SeqCst));
    let completion = op.progress.completion();
    assert_eq!(run(op.result).ok(), Some(42));
    assert_eq!(run(completion).ok(), Some(summary(0)));
}

#[test]
fn delivers_events_in_order_and_ends_after_the_result() {
    let mut m = manual();
    m.ctl().emit(msg("a"));
    assert_eq!(run(m.op.progress.next()), Some(msg("a")));
    let ctl = m.ctl();
    let finish = m.finish.clone();
    let (next, ()) = run(futures_lite::future::zip(
        m.op.progress.next(),
        async move {
            ctl.emit(msg("b"));
        },
    ));
    assert_eq!(next, Some(msg("b")));
    let (end, ()) = run(futures_lite::future::zip(
        m.op.progress.next(),
        async move {
            finish.resolve(Ok("done".to_owned()));
        },
    ));
    assert_eq!(end, None);
    assert_eq!(run(m.op.progress.completion()).ok(), Some(summary(2)));
}

#[test]
fn keeps_queued_events_readable_after_the_result_settled() {
    let mut m = manual();
    m.ctl().emit(msg("a"));
    m.ctl().emit(msg("b"));
    m.finish.resolve(Ok("x".to_owned()));
    let result = std::mem::replace(&mut m.op.result, Box::pin(async { Ok(String::new()) }));
    assert!(run(result).is_ok());
    let got: Vec<ProgressEvent> = run((&mut m.op.progress).collect());
    assert_eq!(got, [msg("a"), msg("b")]);
    m.ctl().emit(msg("late"));
    assert_eq!(run(m.op.progress.next()), None);
}

#[test]
fn bounds_the_buffer_by_dropping_the_oldest_meter_updates_first() {
    let mut m = manual();
    m.ctl().emit(msg("first"));
    let n = u64::try_from(MAX_BUFFERED_EVENTS * 3).unwrap();
    for i in 0..n {
        m.ctl().emit(meter_event(ProgressPhase::Receiving, i));
    }
    m.ctl().emit(msg("last"));
    m.finish.resolve(Ok("x".to_owned()));
    let got: Vec<ProgressEvent> = run((&mut m.op.progress).collect());
    assert_eq!(got.len(), MAX_BUFFERED_EVENTS);
    assert_eq!(got.first(), Some(&msg("first")));
    assert_eq!(got.last(), Some(&msg("last")));
    match &got[got.len() - 2] {
        ProgressEvent::Progress(u) => assert_eq!(u.current, n - 1),
        other => panic!("{other:?}"),
    }
}

#[test]
fn drops_the_oldest_message_when_only_messages_are_buffered() {
    let mut m = manual();
    for i in 0..=MAX_BUFFERED_EVENTS {
        m.ctl().emit(msg(&i.to_string()));
    }
    m.finish.resolve(Ok("x".to_owned()));
    let got: Vec<ProgressEvent> = run((&mut m.op.progress).collect());
    assert_eq!(got.len(), MAX_BUFFERED_EVENTS);
    assert_eq!(got.first(), Some(&msg("1")));
}

#[test]
fn cancel_aborts_the_runner_ends_iteration_and_completes_with_cancelled() {
    let mut m = manual();
    let ctl = m.ctl();
    let completion = m.op.progress.completion();
    // A consumer waits for the next event (nothing yet).
    assert!(run(futures_lite::future::poll_once(m.op.progress.next())).is_none());
    m.op.progress.cancel();
    m.op.progress.cancel();
    assert!(ctl.token().is_cancelled());
    assert_eq!(run(m.op.progress.next()), None);
    m.finish.resolve(Err(AppError::cancelled()));
    assert!(run(m.op.result).is_err());
    assert_eq!(
        run(completion).err().map(|e| e.code()),
        Some(ErrorCode::Cancelled)
    );
}

#[test]
fn completion_is_cancelled_after_cancel_even_when_the_runner_then_succeeded() {
    let m = manual();
    let completion = m.op.progress.completion();
    m.op.progress.cancel();
    m.finish.resolve(Ok("raced".to_owned()));
    assert_eq!(run(m.op.result).ok().as_deref(), Some("raced"));
    assert_eq!(
        run(completion).err().map(|e| e.code()),
        Some(ErrorCode::Cancelled)
    );
}

#[test]
fn breaking_out_of_the_loop_cancels_the_operation() {
    let m = manual();
    m.ctl().emit(msg("a"));
    let ctl = m.ctl();
    {
        let NetworkOperation {
            mut progress,
            result,
        } = m.op;
        assert_eq!(run(progress.next()), Some(msg("a")));
        // `break`: the loop drops the stream before its end.
        drop(progress);
        assert!(ctl.token().is_cancelled());
        m.finish.resolve(Err(AppError::cancelled()));
        assert!(run(result).is_err());
    }
}

#[test]
fn return_after_the_end_does_not_cancel() {
    let m = manual();
    m.finish.resolve(Ok("x".to_owned()));
    let ctl = m.ctl();
    let NetworkOperation {
        mut progress,
        result,
    } = m.op;
    assert!(run(result).is_ok());
    assert_eq!(run(progress.next()), None);
    drop(progress);
    assert!(!ctl.token().is_cancelled());
}

#[test]
fn an_external_signal_cancels_with_its_reason_timeout_stays_timeout() {
    let external = CancellationToken::new();
    let m = Manual::new(&external);
    let completion = m.op.progress.completion();
    external.cancel_with(AppError::timeout(Duration::from_millis(5)));
    assert!(m.ctl().token().is_cancelled());
    m.finish
        .resolve(Err(AppError::timeout(Duration::from_millis(5))));
    assert!(run(m.op.result).is_err());
    assert_eq!(
        run(completion).err().map(|e| e.code()),
        Some(ErrorCode::Timeout)
    );
}

#[test]
fn an_external_plain_abort_becomes_cancelled_a_pre_aborted_signal_cancels_at_once() {
    let external = CancellationToken::new();
    external.cancel();
    let m = Manual::new(&external);
    assert!(m.ctl().token().is_cancelled());
    let completion = m.op.progress.completion();
    m.finish.resolve(Err(AppError::cancelled()));
    assert!(run(m.op.result).is_err());
    assert_eq!(
        run(completion).err().map(|e| e.code()),
        Some(ErrorCode::Cancelled)
    );
}

#[test]
fn forwards_an_err_result_to_completion() {
    let op = start_operation(
        |_| async { Err::<(), _>(AppError::new(ErrorCode::AuthFailed, Message::new("k", "f"))) },
        &CancellationToken::new(),
        None,
    );
    let completion = op.progress.completion();
    assert!(run(op.result).is_err());
    assert_eq!(
        run(completion).err().map(|e| e.code()),
        Some(ErrorCode::AuthFailed)
    );
}

// TS `a second iterator sees the end`: a Rust stream is one value with one owner, so a second
// iterator over the same stream cannot exist (waived in PARITY.md).

#[test]
fn a_defect_in_the_runner_rejects_result_and_completion_and_wakes_the_consumer() {
    let (gate, opened) = deferred::<()>();
    let op = start_operation(
        move |_| async move {
            opened.await;
            panic!("defect");
            #[allow(unreachable_code)]
            Ok::<(), AppError>(())
        },
        &CancellationToken::new(),
        None,
    );
    let NetworkOperation {
        mut progress,
        result,
    } = op;
    let completion = progress.completion();
    gate.resolve(());
    let outcome = run(AssertUnwindSafe(result).catch_unwind());
    assert!(outcome.is_err(), "the panic reaches the poller");
    assert_eq!(
        run(completion).err().map(|e| e.code()),
        Some(ErrorCode::Internal)
    );
    assert_eq!(run(progress.next()), None);
}

#[test]
fn an_operation_dropped_before_it_finished_leaves_no_registration_on_the_call_token() {
    // Rust-only: TS removes its abort listener when the run settles; a dropped Rust operation
    // never settles, so the registration must go with it.
    let external = CancellationToken::new();
    let op = start_operation(
        |_| futures_lite::future::pending::<Result<()>>(),
        &external,
        None,
    );
    assert_eq!(external.registration_count(), 1);
    drop(op);
    assert_eq!(external.registration_count(), 0);
    assert!(!external.is_cancelled());
}

/// A spawner that keeps the spawned futures for the test to drive.
fn collecting_spawner() -> (TaskSpawner, Arc<Mutex<Vec<BoxFuture<'static, ()>>>>) {
    let tasks: Arc<Mutex<Vec<BoxFuture<'static, ()>>>> = Arc::default();
    let sink = Arc::clone(&tasks);
    let spawn: TaskSpawner = Arc::new(move |f| sink.lock().unwrap().push(f));
    (spawn, tasks)
}

/// A run that finishes (sets the flag) once `done` resolves, ignoring cancellation, as the
/// post-kill cleanup of a network command does.
fn flagging_op(
    spawn: Option<&TaskSpawner>,
) -> (NetworkOperation<()>, Resolver<()>, Arc<AtomicBool>) {
    let (finish, done) = deferred::<()>();
    let flag = Arc::new(AtomicBool::new(false));
    let set = Arc::clone(&flag);
    let op = start_operation(
        move |_| async move {
            let _ = done.await;
            set.store(true, Ordering::SeqCst);
            Ok(())
        },
        &CancellationToken::new(),
        spawn,
    );
    (op, finish, flag)
}

/// Rust-only (TS promises always run to the end): with a task spawner, the background driver
/// finishes the run although the host dropped `progress` and `result`.
#[test]
fn with_a_spawner_the_run_finishes_after_both_handles_are_dropped() {
    let (spawn, tasks) = collecting_spawner();
    let (op, finish, flag) = flagging_op(Some(&spawn));
    drop(op);
    finish.resolve(());
    let spawned: Vec<_> = tasks.lock().unwrap().drain(..).collect();
    assert_eq!(spawned.len(), 1);
    for task in spawned {
        run(task);
    }
    assert!(flag.load(Ordering::SeqCst));
}

/// Rust-only: without a spawner nothing drives the run once both handles are gone, so it is
/// dropped unfinished (the documented deviation; the executor kills git's process tree).
#[test]
fn without_a_spawner_dropping_both_handles_drops_the_run() {
    let (op, finish, flag) = flagging_op(None);
    drop(op);
    finish.resolve(());
    assert!(!flag.load(Ordering::SeqCst));
}

/// Rust-only: with a spawner and an ignored `progress`, `result` still settles and the driver
/// ends with the run.
#[test]
fn with_a_spawner_result_settles_and_the_driver_ends() {
    let (spawn, tasks) = collecting_spawner();
    let (op, finish, flag) = flagging_op(Some(&spawn));
    let NetworkOperation { progress, result } = op;
    let driver = tasks.lock().unwrap().pop().unwrap();
    finish.resolve(());
    run(driver);
    assert!(flag.load(Ordering::SeqCst));
    assert!(run(result).is_ok());
    drop(progress);
}

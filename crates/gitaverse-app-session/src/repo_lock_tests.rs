//! Port of `session/repo-lock.test.ts`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use futures_lite::future::{self, block_on, yield_now};
use gitaverse_kernel::{BoxFuture, Release, Resolver};
use gitaverse_testing::{FakeClock, FakeMetrics};

use super::*;
use crate::test_harness::{ms, run_local, sleep};

/// A body that panics (a defect).
fn defect() -> Result<()> {
    panic!("defect")
}

fn make_lock() -> (FakeClock, Arc<FakeMetrics>, Arc<RepoLock>) {
    let clock = FakeClock::new();
    let metrics = Arc::new(FakeMetrics::new());
    let lock = Arc::new(RepoLock::new(RepoLockDeps {
        clock: Arc::new(clock.clone()),
        metrics: Arc::clone(&metrics) as Arc<dyn Metrics>,
    }));
    (clock, metrics, lock)
}

async fn flush() {
    for _ in 0..50 {
        yield_now().await;
    }
}

type Log = Arc<StdMutex<Vec<String>>>;

fn log() -> Log {
    Arc::default()
}

fn entries(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

fn push(log: &Log, s: &str) {
    log.lock().unwrap().push(s.to_owned());
}

type Body<T> = Box<dyn FnOnce(CancellationToken) -> BoxFuture<'static, Result<T>> + Send>;

/// A body that waits until the gate opens, recording when it ran.
fn gated<T: Send + 'static>(log: &Log, name: &str, value: T) -> (Body<T>, Resolver<()>) {
    let (open, gate) = gitaverse_kernel::deferred::<()>();
    let log = Arc::clone(log);
    let name = name.to_owned();
    let body: Body<T> = Box::new(move |_| {
        Box::pin(async move {
            push(&log, &format!("{name}:start"));
            let _ = gate.await;
            push(&log, &format!("{name}:end"));
            Ok(value)
        })
    });
    (body, open)
}

fn ok_body<T: Send + 'static>(value: T) -> Body<T> {
    Box::new(move |_| Box::pin(async move { Ok(value) }))
}

fn writes(touches: &[ChangeArea]) -> RepoWriteOptions {
    RepoWriteOptions::touching(touches)
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn cancel_opts(token: &CancellationToken) -> CallOptions {
    CallOptions::with_cancel(token.clone())
}

fn free() -> RepoLockState {
    RepoLockState {
        readers: 0,
        writer: false,
        queued: 0,
    }
}

// --- writer priority -------------------------------------------------------------------------

#[test]
fn a_queued_writer_goes_before_readers_that_arrived_after_it() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let l = log();
        let (w1, open_w1) = gated(&l, "w1", 1);
        let (r, open_r) = gated(&l, "r", 2);
        let (w2, open_w2) = gated(&l, "w2", 3);
        let lk = Arc::clone(&lock);
        let p1 = ex.spawn(async move { lk.write(w1, &writes(&[ChangeArea::Refs]), &none()).await });
        flush().await;
        let lk = Arc::clone(&lock);
        let pr = ex.spawn(async move { lk.snapshot_read(r, &none()).await });
        let lk = Arc::clone(&lock);
        let p2 = ex.spawn(async move { lk.write(w2, &writes(&[ChangeArea::Head]), &none()).await });
        flush().await;
        assert_eq!(
            lock.state(),
            RepoLockState {
                readers: 0,
                writer: true,
                queued: 2
            }
        );
        open_w1.resolve(());
        flush().await;
        assert_eq!(entries(&l), ["w1:start", "w1:end", "w2:start"]);
        open_w2.resolve(());
        flush().await;
        assert_eq!(
            entries(&l),
            ["w1:start", "w1:end", "w2:start", "w2:end", "r:start"]
        );
        open_r.resolve(());
        assert_eq!(p1.await.unwrap(), 1);
        assert_eq!(pr.await.unwrap(), 2);
        assert_eq!(p2.await.unwrap(), 3);
        assert_eq!(lock.state(), free());
    });
}

#[test]
fn writers_are_served_fifo() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let order: Arc<StdMutex<Vec<i32>>> = Arc::default();
        let (blocker, open) = gated(&log(), "b", 0);
        let lk = Arc::clone(&lock);
        let first = ex.spawn(async move { lk.write(blocker, &writes(&[]), &none()).await });
        let mut tasks = Vec::new();
        for n in [1, 2, 3] {
            let lk = Arc::clone(&lock);
            let order = Arc::clone(&order);
            tasks.push(ex.spawn(async move {
                lk.write(
                    move |_| async move {
                        order.lock().unwrap().push(n);
                        Ok(n)
                    },
                    &writes(&[]),
                    &none(),
                )
                .await
            }));
        }
        flush().await;
        open.resolve(());
        first.await.unwrap();
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), [1, 2, 3]);
    });
}

#[test]
fn a_writer_never_waits_for_a_snapshot_read() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let l = log();
        let (r, open_r) = gated(&l, "r", "tips");
        let lk = Arc::clone(&lock);
        let pr = ex.spawn(async move { lk.snapshot_read(r, &none()).await });
        flush().await;
        let l2 = Arc::clone(&l);
        let w = lock
            .write(
                move |_| async move {
                    push(&l2, "w");
                    Ok("done")
                },
                &writes(&[ChangeArea::Refs]),
                &none(),
            )
            .await;
        assert_eq!(w.unwrap(), "done");
        assert_eq!(entries(&l), ["r:start", "w"]);
        open_r.resolve(());
        assert_eq!(pr.await.unwrap(), "tips");
    });
}

#[test]
fn readers_that_arrive_while_a_writer_waits_for_preempted_reads_queue_behind_it() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let l = log();
        let attempts = Arc::new(AtomicUsize::new(0));
        let (release, stuck) = gitaverse_kernel::deferred::<()>();
        let stuck = Arc::new(StdMutex::new(Some(stuck)));
        let lk = Arc::clone(&lock);
        let (l1, a1) = (Arc::clone(&l), Arc::clone(&attempts));
        let wt = ex.spawn(async move {
            lk.worktree_read(
                move |signal| {
                    let (l1, a1, stuck) = (Arc::clone(&l1), Arc::clone(&a1), Arc::clone(&stuck));
                    async move {
                        if a1.fetch_add(1, Ordering::SeqCst) == 0 {
                            // Ignores the preemption until released, like a git process being
                            // killed slowly.
                            let gate = stuck.lock().unwrap().take();
                            if let Some(gate) = gate {
                                let _ = gate.await;
                            }
                            push(&l1, &format!("wt:aborted={}", signal.is_cancelled()));
                            return Ok("torn");
                        }
                        push(&l1, "wt:rerun");
                        Ok("fresh")
                    }
                },
                &none(),
            )
            .await
        });
        flush().await;
        let (lk, l2) = (Arc::clone(&lock), Arc::clone(&l));
        let w = ex.spawn(async move {
            lk.write(
                move |_| async move {
                    push(&l2, "w");
                    Ok(())
                },
                &writes(&[ChangeArea::Index]),
                &none(),
            )
            .await
        });
        let (lk, l3) = (Arc::clone(&lock), Arc::clone(&l));
        let s = ex.spawn(async move {
            lk.snapshot_read(
                move |_| async move {
                    push(&l3, "s");
                    Ok(())
                },
                &none(),
            )
            .await
        });
        flush().await;
        // The writer waits for the preempted read; the snapshot read waits for the writer.
        assert!(entries(&l).is_empty());
        release.resolve(());
        w.await.unwrap();
        s.await.unwrap();
        assert_eq!(wt.await.unwrap(), "fresh");
        assert_eq!(entries(&l), ["wt:aborted=true", "w", "s", "wt:rerun"]);
    });
}

// --- snapshot reads -------------------------------------------------------------------------

#[test]
fn hold_the_lock_only_while_resolving_not_while_the_caller_streams() {
    run_local(|ex| async move {
        let (clock, metrics, lock) = make_lock();
        let states: Arc<StdMutex<Vec<usize>>> = Arc::default();
        let (lk, c, st) = (Arc::clone(&lock), clock.clone(), Arc::clone(&states));
        let task = ex.spawn(async move {
            let c2 = c.clone();
            let tips = lk
                .snapshot_read(
                    move |_| async move {
                        sleep(&c2, ms(50)).await;
                        Ok(vec!["abc"])
                    },
                    &none(),
                )
                .await;
            // The caller now streams objects for 500 ms outside the lock.
            for _ in 0..5 {
                st.lock().unwrap().push(lk.state().readers);
                sleep(&c, ms(100)).await;
            }
            tips
        });
        flush().await;
        clock.advance_and_settle(ms(1000)).await;
        assert_eq!(task.await.unwrap(), ["abc"]);
        assert_eq!(
            metrics.histogram_values(LOCK_HOLD_METRIC, &[("class", "snapshot")]),
            [50.0]
        );
        assert_eq!(*states.lock().unwrap(), [0, 0, 0, 0, 0]);
    });
}

#[test]
fn several_snapshot_reads_run_concurrently() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let (a, open_a) = gated(&log(), "a", 1);
        let (b, open_b) = gated(&log(), "b", 2);
        let lk = Arc::clone(&lock);
        let pa = ex.spawn(async move { lk.snapshot_read(a, &none()).await });
        let lk = Arc::clone(&lock);
        let pb = ex.spawn(async move { lk.snapshot_read(b, &none()).await });
        flush().await;
        assert_eq!(lock.state().readers, 2);
        open_a.resolve(());
        open_b.resolve(());
        assert_eq!(pa.await.unwrap(), 1);
        assert_eq!(pb.await.unwrap(), 2);
    });
}

#[test]
fn a_rejection_releases_the_lock_and_propagates() {
    let (_, _, lock) = make_lock();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        block_on(lock.snapshot_read(|_| async { defect() }, &none()))
    }));
    assert!(outcome.is_err());
    assert_eq!(lock.state(), free());
}

// --- worktree reads -------------------------------------------------------------------------

#[test]
fn are_aborted_when_a_writer_arrives_and_re_run_after_it() {
    run_local(|ex| async move {
        let (_, metrics, lock) = make_lock();
        let l = log();
        let signals: Arc<StdMutex<Vec<CancellationToken>>> = Arc::default();
        let (lk, l1, sg) = (Arc::clone(&lock), Arc::clone(&l), Arc::clone(&signals));
        let read = ex.spawn(async move {
            lk.worktree_read(
                move |signal| {
                    let (l1, sg) = (Arc::clone(&l1), Arc::clone(&sg));
                    async move {
                        let n = {
                            let mut sg = sg.lock().unwrap();
                            sg.push(signal.clone());
                            sg.len()
                        };
                        push(&l1, &format!("read:{n}"));
                        if n == 1 {
                            signal.cancelled().await;
                            return Ok("torn");
                        }
                        Ok("fresh")
                    }
                },
                &none(),
            )
            .await
        });
        flush().await;
        let l2 = Arc::clone(&l);
        lock.write(
            move |_| async move {
                push(&l2, "write");
                Ok(())
            },
            &writes(&[ChangeArea::Index]),
            &none(),
        )
        .await
        .unwrap();
        assert_eq!(read.await.unwrap(), "fresh");
        assert_eq!(entries(&l), ["read:1", "write", "read:2"]);
        let reason = signals.lock().unwrap()[0].reason().unwrap();
        assert_eq!(reason.code(), ErrorCode::Stale);
        assert_eq!(metrics.counter_value(LOCK_PREEMPTED_METRIC, &[]), 1);
    });
}

#[test]
fn are_not_re_run_when_the_caller_itself_cancelled() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let controller = CancellationToken::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let (lk, c, opts) = (
            Arc::clone(&lock),
            Arc::clone(&calls),
            cancel_opts(&controller),
        );
        let read = ex.spawn(async move {
            lk.worktree_read(
                move |signal| {
                    c.fetch_add(1, Ordering::SeqCst);
                    async move {
                        signal.cancelled().await;
                        Ok("partial")
                    }
                },
                &opts,
            )
            .await
        });
        flush().await;
        controller.cancel();
        assert_eq!(read.await.unwrap(), "partial");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn a_writer_that_is_itself_cancelled_while_waiting_for_a_preempted_read_lets_readers_go() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let (release, stuck) = gitaverse_kernel::deferred::<()>();
        let stuck = Arc::new(StdMutex::new(Some(stuck)));
        let attempts = Arc::new(AtomicUsize::new(0));
        let (lk, a) = (Arc::clone(&lock), Arc::clone(&attempts));
        let wt = ex.spawn(async move {
            lk.worktree_read(
                move |_| {
                    let (a, stuck) = (Arc::clone(&a), Arc::clone(&stuck));
                    async move {
                        let n = a.fetch_add(1, Ordering::SeqCst) + 1;
                        if n == 1 {
                            let gate = stuck.lock().unwrap().take();
                            if let Some(gate) = gate {
                                let _ = gate.await;
                            }
                        }
                        Ok(n)
                    }
                },
                &none(),
            )
            .await
        });
        flush().await;
        let controller = CancellationToken::new();
        let (lk, opts) = (Arc::clone(&lock), cancel_opts(&controller));
        let w = ex.spawn(async move { lk.write(ok_body("never"), &writes(&[]), &opts).await });
        flush().await;
        controller.cancel();
        assert!(w.await.is_err());
        release.resolve(());
        // Preempted once (the writer arrived), so it re-ran.
        assert_eq!(wt.await.unwrap(), 2);
        assert_eq!(lock.state(), free());
    });
}

// --- cancellation ---------------------------------------------------------------------------

#[test]
fn cancelling_a_queued_reader_leaves_the_state_consistent() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let (w, open_w) = gated(&log(), "w", 0);
        let lk = Arc::clone(&lock);
        let pw = ex.spawn(async move { lk.write(w, &writes(&[]), &none()).await });
        let controller = CancellationToken::new();
        let ran = Arc::new(AtomicBool::new(false));
        let (lk, r, opts) = (
            Arc::clone(&lock),
            Arc::clone(&ran),
            cancel_opts(&controller),
        );
        let pr = ex.spawn(async move {
            lk.worktree_read(
                move |_| {
                    r.store(true, Ordering::SeqCst);
                    async { Ok(1) }
                },
                &opts,
            )
            .await
        });
        flush().await;
        assert_eq!(lock.state().queued, 1);
        controller.cancel();
        let r = pr.await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert_eq!(
            lock.state(),
            RepoLockState {
                readers: 0,
                writer: true,
                queued: 0
            }
        );
        open_w.resolve(());
        pw.await.unwrap();
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(
            lock.snapshot_read(ok_body("after"), &none()).await.unwrap(),
            "after"
        );
    });
}

#[test]
fn cancelling_a_queued_writer_releases_the_readers_behind_it() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let (release, stuck) = gitaverse_kernel::deferred::<()>();
        let stuck = Arc::new(StdMutex::new(Some(stuck)));
        let lk = Arc::clone(&lock);
        let wt = ex.spawn(async move {
            lk.worktree_read(
                move |_| {
                    let stuck = Arc::clone(&stuck);
                    async move {
                        let gate = stuck.lock().unwrap().take();
                        if let Some(gate) = gate {
                            let _ = gate.await;
                        }
                        Ok("x")
                    }
                },
                &none(),
            )
            .await
        });
        flush().await;
        let controller = CancellationToken::new();
        let (lk, opts) = (Arc::clone(&lock), cancel_opts(&controller));
        let pw = ex.spawn(async move { lk.write(ok_body("w"), &writes(&[]), &opts).await });
        let lk = Arc::clone(&lock);
        let ps = ex.spawn(async move { lk.snapshot_read(ok_body("s"), &none()).await });
        flush().await;
        assert_eq!(lock.state().queued, 2);
        controller.cancel();
        assert_eq!(ps.await.unwrap(), "s");
        assert!(pw.await.is_err());
        release.resolve(());
        wt.await.unwrap();
        assert_eq!(lock.state(), free());
    });
}

#[test]
fn an_already_aborted_signal_never_queues() {
    block_on(async {
        let (_, _, lock) = make_lock();
        let controller = CancellationToken::new();
        controller.cancel();
        let ran = Arc::new(AtomicBool::new(false));
        let body = |ran: Arc<AtomicBool>| {
            move |_| {
                ran.store(true, Ordering::SeqCst);
                async { Ok(1) }
            }
        };
        let opts = cancel_opts(&controller);
        let results = [
            lock.snapshot_read(body(Arc::clone(&ran)), &opts).await,
            lock.worktree_read(body(Arc::clone(&ran)), &opts).await,
            lock.write(body(Arc::clone(&ran)), &writes(&[]), &opts)
                .await,
        ];
        for r in results {
            assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        }
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(lock.state().queued, 0);
    });
}

#[test]
fn timeout_ms_while_queued_returns_timeout() {
    run_local(|ex| async move {
        let (clock, _, lock) = make_lock();
        let (w, open_w) = gated(&log(), "w", 0);
        let lk = Arc::clone(&lock);
        let pw = ex.spawn(async move { lk.write(w, &writes(&[]), &none()).await });
        let lk = Arc::clone(&lock);
        let opts = CallOptions {
            timeout: Some(ms(100)),
            ..CallOptions::default()
        };
        let pr = ex.spawn(async move { lk.snapshot_read(ok_body(1), &opts).await });
        flush().await;
        clock.advance_and_settle(ms(100)).await;
        assert_eq!(pr.await.unwrap_err().code(), ErrorCode::Timeout);
        assert_eq!(lock.state().queued, 0);
        open_w.resolve(());
        pw.await.unwrap();
    });
}

#[test]
fn timeout_ms_while_running_aborts_the_signal_handed_to_fn() {
    run_local(|ex| async move {
        let (clock, _, lock) = make_lock();
        let seen: Arc<StdMutex<Option<CancellationToken>>> = Arc::default();
        let (lk, c, s) = (Arc::clone(&lock), clock.clone(), Arc::clone(&seen));
        let opts = CallOptions {
            timeout: Some(ms(100)),
            ..CallOptions::default()
        };
        let p = ex.spawn(async move {
            lk.write(
                move |signal| async move {
                    *s.lock().unwrap() = Some(signal.clone());
                    sleep(&c, ms(500)).await;
                    Ok(signal.is_cancelled())
                },
                &writes(&[]),
                &opts,
            )
            .await
        });
        flush().await;
        clock.advance_and_settle(ms(500)).await;
        assert!(p.await.unwrap());
        assert!(seen.lock().unwrap().as_ref().unwrap().is_cancelled());
    });
}

// --- write events ---------------------------------------------------------------------------

fn record_events(lock: &RepoLock, l: &Log) -> Vec<Release> {
    let l = Arc::clone(l);
    vec![lock.events.on(move |e| {
        let (kind, touches) = match e {
            RepoLockEvent::WriteStart { touches } => ("start", touches),
            RepoLockEvent::WriteEnd { touches } => ("end", touches),
        };
        let names: Vec<&str> = touches.iter().map(|a| a.as_str()).collect();
        push(&l, &format!("{kind}:{}", names.join(",")));
    })]
}

#[test]
fn emits_write_start_and_write_end_in_order_with_the_touches() {
    block_on(async {
        let (_, _, lock) = make_lock();
        let l = log();
        let _subs = record_events(&lock, &l);
        let (lk, l2) = (Arc::clone(&lock), Arc::clone(&l));
        lock.write(
            move |_| async move {
                push(&l2, "fn");
                assert!(lk.state().writer);
                Ok(())
            },
            &writes(&[ChangeArea::Head, ChangeArea::Refs]),
            &none(),
        )
        .await
        .unwrap();
        assert_eq!(entries(&l), ["start:head,refs", "fn", "end:head,refs"]);
    });
}

#[test]
fn emits_write_end_when_fn_fails_or_throws_and_the_lock_is_free_afterwards() {
    let (_, _, lock) = make_lock();
    let l = log();
    let _subs = record_events(&lock, &l);
    let failed = block_on(lock.write(
        |_| async { Err::<(), _>(AppError::new(ErrorCode::GitFailed, Message::new("k", "f"))) },
        &writes(&[]),
        &none(),
    ));
    assert!(failed.is_err());
    let thrown = catch_unwind(AssertUnwindSafe(|| {
        block_on(lock.write(|_| async { defect() }, &writes(&[]), &none()))
    }));
    assert!(thrown.is_err());
    assert_eq!(entries(&l), ["start:", "end:", "start:", "end:"]);
    assert_eq!(lock.state(), free());
    assert_eq!(
        block_on(lock.write(ok_body("next"), &writes(&[]), &none())).unwrap(),
        "next"
    );
}

#[test]
fn write_end_is_emitted_before_the_next_writer_starts() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let l = log();
        let _subs = record_events(&lock, &l);
        let (a, open_a) = gated(&log(), "a", 0);
        let lk = Arc::clone(&lock);
        let pa = ex.spawn(async move { lk.write(a, &writes(&[ChangeArea::Refs]), &none()).await });
        let lk = Arc::clone(&lock);
        let pb = ex.spawn(async move {
            lk.write(ok_body(0), &writes(&[ChangeArea::Head]), &none())
                .await
        });
        flush().await;
        open_a.resolve(());
        pa.await.unwrap();
        pb.await.unwrap();
        assert_eq!(
            entries(&l),
            ["start:refs", "end:refs", "start:head", "end:head"]
        );
    });
}

#[test]
fn a_cancelled_queued_writer_emits_nothing() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let l = log();
        let l2 = Arc::clone(&l);
        let _sub = lock.events.on(move |e| {
            if matches!(e, RepoLockEvent::WriteStart { .. }) {
                push(&l2, "start");
            }
        });
        let (w, open_w) = gated(&log(), "w", 0);
        let lk = Arc::clone(&lock);
        let pw = ex.spawn(async move { lk.write(w, &writes(&[]), &none()).await });
        let controller = CancellationToken::new();
        let (lk, opts) = (Arc::clone(&lock), cancel_opts(&controller));
        let pc = ex.spawn(async move { lk.write(ok_body(1), &writes(&[]), &opts).await });
        flush().await;
        controller.cancel();
        assert!(pc.await.is_err());
        open_w.resolve(());
        pw.await.unwrap();
        assert_eq!(entries(&l), ["start"]);
    });
}

/// TS logs a throwing listener and carries on; Rust listener panics are defects that propagate
/// (rust-coding-standards.md §5.6), so what is checked is that the lock stays consistent.
#[test]
fn a_throwing_listener_is_logged_and_does_not_break_the_lock() {
    let (_, _, lock) = make_lock();
    let sub = lock.events.on(|e| {
        if matches!(e, RepoLockEvent::WriteStart { .. }) {
            panic!("listener defect");
        }
    });
    let thrown = catch_unwind(AssertUnwindSafe(|| {
        block_on(lock.write(ok_body(7), &writes(&[]), &none()))
    }));
    assert!(thrown.is_err());
    assert!(!lock.state().writer);
    drop(sub);
    assert_eq!(
        block_on(lock.write(ok_body(7), &writes(&[]), &none())).unwrap(),
        7
    );
}

/// Rust addition (audit): a panicking `WriteEnd` listener propagates, but the RAII hold still
/// releases the lock (it used to stay held, so every later read or write hung).
#[test]
fn a_panicking_write_end_listener_still_releases_the_lock() {
    let (_, _, lock) = make_lock();
    let sub = lock.events.on(|e| {
        if matches!(e, RepoLockEvent::WriteEnd { .. }) {
            panic!("listener defect");
        }
    });
    let thrown = catch_unwind(AssertUnwindSafe(|| {
        block_on(lock.write(ok_body(7), &writes(&[]), &none()))
    }));
    assert!(thrown.is_err());
    assert_eq!(lock.state(), free());
    drop(sub);
    assert_eq!(
        block_on(lock.write(ok_body(8), &writes(&[]), &none())).unwrap(),
        8
    );
    assert_eq!(
        block_on(lock.worktree_read(|_| async { Ok(9) }, &none())).unwrap(),
        9
    );
}

/// Rust addition (audit): when the body panics and a `WriteEnd` listener panics too, the second
/// panic is logged instead of aborting the process; the body's panic propagates and the lock is
/// released.
#[test]
fn a_write_end_listener_panic_while_the_body_unwinds_does_not_abort() {
    let (_, _, lock) = make_lock();
    let ends = Arc::new(AtomicUsize::new(0));
    let e2 = Arc::clone(&ends);
    let _sub = lock.events.on(move |e| {
        if matches!(e, RepoLockEvent::WriteEnd { .. }) {
            e2.fetch_add(1, Ordering::SeqCst);
            panic!("listener defect");
        }
    });
    let thrown = catch_unwind(AssertUnwindSafe(|| {
        block_on(lock.write(|_| async { defect() }, &writes(&[]), &none()))
    }));
    let payload = thrown.unwrap_err();
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"defect"));
    assert_eq!(ends.load(Ordering::SeqCst), 1);
    assert_eq!(lock.state(), free());
}

/// Rust addition (audit): a worktree read that was granted but has not started when a writer
/// queues is preempted before its body runs, so the writer does not wait for a whole read.
#[test]
fn a_granted_worktree_read_that_has_not_started_is_preempted_by_a_queued_writer() {
    let (_, metrics, lock) = make_lock();
    let l = log();
    let (no_touches, opts) = (writes(&[]), none());
    block_on(async {
        let (w1, open_w1) = gated(&l, "w1", 1);
        let mut first = Box::pin(lock.write(w1, &no_touches, &opts));
        assert!(future::poll_once(&mut first).await.is_none());
        let runs = Arc::new(AtomicUsize::new(0));
        let (lr, rr) = (Arc::clone(&l), Arc::clone(&runs));
        let mut read = Box::pin(lock.worktree_read(
            move |_| {
                let (lr, rr) = (Arc::clone(&lr), Arc::clone(&rr));
                async move {
                    rr.fetch_add(1, Ordering::SeqCst);
                    push(&lr, "r");
                    Ok(2)
                }
            },
            &opts,
        ));
        assert!(future::poll_once(&mut read).await.is_none());
        open_w1.resolve(());
        assert_eq!(first.await.unwrap(), 1);
        // The read is granted now but not polled yet; a writer queues in that window.
        let lw = Arc::clone(&l);
        let mut second = Box::pin(lock.write(
            move |_| async move {
                push(&lw, "w2");
                Ok(3)
            },
            &no_touches,
            &opts,
        ));
        assert!(future::poll_once(&mut second).await.is_none());
        assert!(future::poll_once(&mut read).await.is_none());
        assert_eq!(second.await.unwrap(), 3);
        assert_eq!(read.await.unwrap(), 2);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    });
    assert_eq!(entries(&l), ["w1:start", "w1:end", "w2", "r"]);
    assert_eq!(metrics.counter_value(LOCK_PREEMPTED_METRIC, &[]), 1);
    assert_eq!(lock.state(), free());
}

#[test]
fn records_hold_time_per_class() {
    run_local(|ex| async move {
        let (clock, metrics, lock) = make_lock();
        let (lk, c) = (Arc::clone(&lock), clock.clone());
        let p = ex.spawn(async move {
            lk.write(
                move |_| async move {
                    sleep(&c, ms(30)).await;
                    Ok(())
                },
                &writes(&[]),
                &none(),
            )
            .await
        });
        flush().await;
        clock.advance_and_settle(ms(30)).await;
        p.await.unwrap();
        lock.worktree_read(|_| async { Ok(()) }, &none())
            .await
            .unwrap();
        assert_eq!(
            metrics.histogram_values(LOCK_HOLD_METRIC, &[("class", "write")]),
            [30.0]
        );
        assert_eq!(
            metrics.histogram_values(LOCK_HOLD_METRIC, &[("class", "worktree")]),
            [0.0]
        );
    });
}

// --- Rust additions: dropped futures --------------------------------------------------------

#[test]
fn dropping_a_queued_or_running_future_releases_the_lock_and_ends_the_write_once() {
    run_local(|ex| async move {
        let (_, _, lock) = make_lock();
        let l = log();
        let _subs = record_events(&lock, &l);
        let (w, _never) = gated(&log(), "w", 0);
        let lk = Arc::clone(&lock);
        let running =
            ex.spawn(async move { lk.write(w, &writes(&[ChangeArea::Refs]), &none()).await });
        let lk = Arc::clone(&lock);
        let queued = ex.spawn(async move { lk.snapshot_read(ok_body(1), &none()).await });
        flush().await;
        assert_eq!(lock.state().queued, 1);
        drop(queued);
        flush().await;
        assert_eq!(lock.state().queued, 0);
        drop(running);
        flush().await;
        assert_eq!(lock.state(), free());
        assert_eq!(entries(&l), ["start:refs", "end:refs"]);
    });
}

//! Port of `session/session.prop.test.ts`: interleaving properties of `RepoLock` +
//! `SessionCaches` + `RefreshScheduler` (testing.md §6). After quiescence the cache equals a
//! fresh read; a preempted worktree read is re-run; no snapshot read holds the lock across its
//! stream; a writer never waits for a snapshot read; echo detection never hides a real change.
//!
//! `fc.scheduler()` becomes `gitaverse_testing::interleave` with a proptest-chosen
//! [`Scheduler`] (rust-coding-standards.md §13.2).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_domain::{ChangeArea, RefName, WorkingTreeStatus};
use gitaverse_kernel::{CallOptions, CancellationToken, Result};
use gitaverse_ports::StatusOptions;
use gitaverse_testing::{InterleavedTask, Scheduler, arb_scheduler, interleave};
use proptest::prelude::*;
use smol::LocalExecutor;

use crate::refresh_scheduler::{RefreshChange, RefreshSchedulerOptions};
use crate::repo_lock::RepoWriteOptions;
use crate::session_types::{RefreshCause, RepoEvent, RepoLockState};
use crate::test_harness::{Harness, HarnessOptions, run_local, untracked};

#[derive(Debug, Clone)]
enum Op {
    External(&'static str),
    Read,
    Write(&'static str, bool),
}

fn arb_file() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("a"), Just("b"), Just("c"), Just("d")]
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        arb_file().prop_map(Op::External),
        Just(Op::Read),
        (arb_file(), any::<bool>()).prop_map(|(f, force)| Op::Write(f, force)),
    ]
}

/// Toggles an untracked file in the fake repository.
fn toggle(h: &Harness, file: &str) {
    let file = file.to_owned();
    h.model.mutate(move |d| {
        let has = d.status.entries.iter().any(|e| e.path.as_str() == file);
        if has {
            d.status.entries.retain(|e| e.path.as_str() != file);
        } else {
            d.status.entries.push(untracked(&file));
        }
    });
}

/// Builds a harness without a background runner (the property drives the tasks).
fn quiet_harness(opts: HarnessOptions) -> Harness {
    let ex: &'static LocalExecutor<'static> = Box::leak(Box::new(LocalExecutor::new()));
    block_on(Harness::new(
        ex,
        HarnessOptions {
            runner: false,
            ..opts
        },
    ))
}

/// Fires every timer and runs every background task, until quiet (TS `quiesce`).
fn quiesce(h: &Harness) {
    for _ in 0..5 {
        h.clock.run_all();
        block_on(h.tasks.run_until_idle());
    }
}

fn fresh_status(h: &Harness) -> Result<WorkingTreeStatus> {
    block_on(h.model.status.status(
        &h.info,
        &StatusOptions {
            untracked: h.refresh.untracked_mode(),
            ignored: false,
            paths: Vec::new(),
        },
        &CallOptions::default(),
    ))
}

const FREE: RepoLockState = RepoLockState {
    readers: 0,
    writer: false,
    queued: 0,
};

#[derive(Debug, Default, Clone, Copy)]
struct ReadRecord {
    attempts: u32,
    preempted: u32,
}

fn check_cache_property(s: &Scheduler, ops: &[Op]) {
    let h = quiet_harness(HarnessOptions::default());
    let reads: Rc<RefCell<Vec<ReadRecord>>> = Rc::default();
    let results: Rc<RefCell<Vec<bool>>> = Rc::default();
    let remaining = Rc::new(Cell::new(ops.len()));
    let stop = CancellationToken::new();
    let mut tasks: Vec<InterleavedTask<'_, ()>> = Vec::new();
    for op in ops.iter().cloned() {
        let (h, reads, results, remaining, stop) = (
            &h,
            Rc::clone(&reads),
            Rc::clone(&results),
            Rc::clone(&remaining),
            stop.clone(),
        );
        tasks.push(Box::pin(async move {
            match op {
                Op::External(file) => {
                    toggle(h, file);
                    s.schedule("step").await;
                    h.refresh.notify(&[RefreshChange::area(ChangeArea::Worktree)
                        .with_path(format!("/repo/{file}"))]);
                }
                Op::Read => {
                    let result = h
                        .caches
                        .load_status(gitaverse_domain::UntrackedMode::All, || {
                            let index = {
                                let mut r = reads.borrow_mut();
                                r.push(ReadRecord::default());
                                r.len() - 1
                            };
                            let reads = Rc::clone(&reads);
                            async move {
                                let opts = CallOptions::default();
                                h.lock
                                    .worktree_read(
                                        move |signal| {
                                            let reads = Rc::clone(&reads);
                                            async move {
                                                reads.borrow_mut()[index].attempts += 1;
                                                s.schedule("step").await;
                                                let r = h
                                            .engine
                                            .status
                                            .status(
                                                &h.info,
                                                &StatusOptions {
                                                    untracked: gitaverse_domain::UntrackedMode::All,
                                                    ignored: false,
                                                    paths: Vec::new(),
                                                },
                                                &CallOptions::with_cancel(signal.clone()),
                                            )
                                            .await;
                                                s.schedule("step").await;
                                                if signal.is_cancelled() {
                                                    reads.borrow_mut()[index].preempted += 1;
                                                }
                                                r
                                            }
                                        },
                                        &opts,
                                    )
                                    .await
                            }
                        })
                        .await;
                    results.borrow_mut().push(result.is_ok());
                }
                Op::Write(file, force) => {
                    h.lock
                        .write(
                            |_| async move {
                                s.schedule("step").await;
                                toggle(h, file);
                                s.schedule("step").await;
                                if force {
                                    h.refresh
                                        .force_refresh(
                                            &[ChangeArea::Index, ChangeArea::Worktree],
                                            RefreshCause::Command,
                                        )
                                        .await;
                                }
                                Ok(())
                            },
                            &RepoWriteOptions::touching(&[ChangeArea::Index, ChangeArea::Worktree]),
                            &CallOptions::default(),
                        )
                        .await
                        .unwrap();
                }
            }
            remaining.set(remaining.get() - 1);
            if remaining.get() == 0 {
                stop.cancel();
            }
            Ok(())
        }));
    }
    // The background runner (status reloads, refreshes after writes) is interleaved too.
    let runner_tasks = h.tasks.clone();
    let runner_stop = stop.clone();
    tasks.push(Box::pin(async move {
        runner_tasks.run(runner_stop).await;
        Ok(())
    }));
    interleave(s, tasks).unwrap();
    quiesce(&h);

    // A preempted read was re-run and returned the re-run's result.
    for r in reads.borrow().iter() {
        assert_eq!(r.attempts, r.preempted + 1, "{:?}", s.trace());
    }
    assert!(results.borrow().iter().all(|ok| *ok));
    // Whatever is cached is current and equals a fresh read.
    if let Some(cached) = h.caches.status.get() {
        assert_eq!(cached.generations, h.generations.current());
        assert_eq!(cached.value, fresh_status(&h).unwrap());
    }
    let loaded = block_on(
        h.caches
            .load_status(h.refresh.untracked_mode(), || async { fresh_status(&h) }),
    )
    .unwrap();
    assert_eq!(loaded, fresh_status(&h).unwrap());
    assert_eq!(h.lock.state(), FREE);
    h.refresh.stop();
}

#[derive(Debug, Clone, Copy)]
enum LockOp {
    Snapshot,
    Write,
    Worktree,
}

fn arb_lock_op() -> impl Strategy<Value = LockOp> {
    prop_oneof![
        Just(LockOp::Snapshot),
        Just(LockOp::Write),
        Just(LockOp::Worktree)
    ]
}

fn check_lock_property(s: &Scheduler, ops: &[LockOp]) {
    let h = quiet_harness(HarnessOptions {
        start: false,
        ..HarnessOptions::default()
    });
    let resolving = Rc::new(Cell::new(0_usize));
    let in_worktree = Rc::new(Cell::new(0_usize));
    let writers_waiting = Rc::new(Cell::new(0_usize));
    let violations: Rc<RefCell<Vec<String>>> = Rc::default();
    let check = {
        let (resolving, in_worktree, writers_waiting, violations) = (
            Rc::clone(&resolving),
            Rc::clone(&in_worktree),
            Rc::clone(&writers_waiting),
            Rc::clone(&violations),
        );
        let lock = Arc::clone(&h.lock);
        Rc::new(move |place: &str| {
            let st = lock.state();
            // Streaming snapshot readers are not counted: only resolving and worktree readers are.
            if st.readers > resolving.get() + in_worktree.get() {
                violations
                    .borrow_mut()
                    .push(format!("{place}: readers {}", st.readers));
            }
            // A waiting writer is held back only by another writer or by (preempted) worktree
            // reads.
            if writers_waiting.get() > 0
                && !st.writer
                && in_worktree.get() == 0
                && st.readers > resolving.get()
            {
                violations
                    .borrow_mut()
                    .push(format!("{place}: writer waiting on snapshot"));
            }
        })
    };
    let mut tasks: Vec<InterleavedTask<'_, ()>> = Vec::new();
    for op in ops.iter().copied() {
        let (h, check, resolving, in_worktree, writers_waiting) = (
            &h,
            Rc::clone(&check),
            Rc::clone(&resolving),
            Rc::clone(&in_worktree),
            Rc::clone(&writers_waiting),
        );
        tasks.push(Box::pin(async move {
            match op {
                LockOp::Snapshot => {
                    let c = Rc::clone(&check);
                    h.lock
                        .snapshot_read(
                            |_| async move {
                                resolving.set(resolving.get() + 1);
                                s.schedule("step").await;
                                c("resolve");
                                resolving.set(resolving.get() - 1);
                                Ok(vec!["tip"])
                            },
                            &CallOptions::default(),
                        )
                        .await
                        .unwrap();
                    for _ in 0..3 {
                        s.schedule("step").await;
                        check("stream");
                    }
                }
                LockOp::Worktree => {
                    h.lock
                        .worktree_read(
                            |_| {
                                let (c, in_worktree) = (Rc::clone(&check), Rc::clone(&in_worktree));
                                async move {
                                    in_worktree.set(in_worktree.get() + 1);
                                    s.schedule("step").await;
                                    c("worktree");
                                    in_worktree.set(in_worktree.get() - 1);
                                    Ok(())
                                }
                            },
                            &CallOptions::default(),
                        )
                        .await
                        .unwrap();
                }
                LockOp::Write => {
                    writers_waiting.set(writers_waiting.get() + 1);
                    let c = Rc::clone(&check);
                    h.lock
                        .write(
                            |_| async move {
                                writers_waiting.set(writers_waiting.get() - 1);
                                c("write");
                                s.schedule("step").await;
                                Ok(())
                            },
                            &RepoWriteOptions::default(),
                            &CallOptions::default(),
                        )
                        .await
                        .unwrap();
                }
            }
            Ok(())
        }));
    }
    interleave(s, tasks).unwrap();
    assert!(violations.borrow().is_empty(), "{:?}", violations.borrow());
    assert_eq!(h.lock.state(), FREE);
}

#[derive(Debug, Clone)]
enum Step {
    Mutate(usize),
    Echo(usize),
    Wait(u64),
    Write(usize, bool),
}

const FILES: [(&str, ChangeArea, Option<&str>); 5] = [
    (
        "/repo/.git/refs/heads/main",
        ChangeArea::Refs,
        Some("refs/heads/main"),
    ),
    (
        "/repo/.git/refs/heads/x",
        ChangeArea::Refs,
        Some("refs/heads/x"),
    ),
    ("/repo/.git/index", ChangeArea::Index, None),
    ("/repo/.git/config", ChangeArea::Config, None),
    ("/repo/.git/MERGE_HEAD", ChangeArea::OpState, None),
];

fn arb_step() -> impl Strategy<Value = Step> {
    let file = 0..FILES.len();
    prop_oneof![
        file.clone().prop_map(Step::Mutate),
        file.clone().prop_map(Step::Echo),
        (0_u64..=400).prop_map(Step::Wait),
        (file, any::<bool>()).prop_map(|(f, force)| Step::Write(f, force)),
    ]
}

fn file_change(i: usize) -> (String, RefreshChange) {
    let (path, area, name) = FILES[i];
    let mut change = RefreshChange::area(area).with_path(path);
    if let Some(name) = name {
        change = change.with_ref(RefName::parse(name).unwrap());
    }
    (path.to_owned(), change)
}

/// Per area: sequence number of the last unrefreshed mutation.
type Owed = Arc<std::sync::Mutex<BTreeMap<ChangeArea, u64>>>;

fn check_echo_property(steps: Vec<Step>) {
    run_local(|ex| async move {
        let h = Harness::new(
            ex,
            HarnessOptions {
                refresh: RefreshSchedulerOptions {
                    prefetch_status: Some(false),
                    idle_refresh_index: Some(Duration::ZERO),
                    ..RefreshSchedulerOptions::default()
                },
                ..HarnessOptions::default()
            },
        )
        .await;
        let version = Rc::new(Cell::new(0_u32));
        let seq = Rc::new(Cell::new(0_u64));
        let owed: Owed = Arc::default();
        let refreshed = Arc::clone(&owed);
        let _sub = h.core.events.on(move |e| {
            if let RepoEvent::Changed(c) = e {
                let mut owed = refreshed.lock().unwrap();
                for a in &c.areas {
                    owed.remove(a);
                }
            }
        });
        let mutate = |i: usize| {
            let (path, change) = file_change(i);
            version.set(version.get() + 1);
            h.seed(&path, format!("v{}\n", version.get()));
            seq.set(seq.get() + 1);
            owed.lock().unwrap().insert(change.area, seq.get());
        };
        for step in steps {
            match step {
                Step::Mutate(i) => {
                    mutate(i);
                    h.refresh.notify(&[file_change(i).1]);
                }
                Step::Echo(i) => h.refresh.notify(&[file_change(i).1]),
                Step::Wait(n) => h.advance(n).await,
                Step::Write(i, force) => {
                    let area = file_change(i).1.area;
                    h.lock
                        .write(
                            |_| async {
                                mutate(i);
                                h.refresh.notify(&[file_change(i).1]);
                                if force {
                                    h.refresh
                                        .force_refresh(&[area], RefreshCause::Command)
                                        .await;
                                    h.refresh.record_fingerprint().await;
                                }
                                Ok(())
                            },
                            &RepoWriteOptions::touching(&[area]),
                            &CallOptions::default(),
                        )
                        .await
                        .unwrap();
                }
            }
        }
        h.quiesce().await;
        assert!(
            owed.lock().unwrap().is_empty(),
            "{:?}",
            owed.lock().unwrap()
        );
        h.refresh.stop();
    });
}

proptest! {
    #[test]
    fn after_quiescence_the_status_cache_equals_a_fresh_read_preempted_reads_are_re_run(
        s in arb_scheduler(),
        ops in proptest::collection::vec(arb_op(), 1..=8),
    ) {
        check_cache_property(&s, &ops);
    }

    #[test]
    fn no_snapshot_read_holds_the_lock_across_its_stream_and_writers_never_wait_for_one(
        s in arb_scheduler(),
        ops in proptest::collection::vec(arb_lock_op(), 1..=8),
    ) {
        check_lock_property(&s, &ops);
    }

    #[test]
    fn echo_detection_never_hides_a_real_change_every_mutation_is_followed_by_a_refresh_of_its_area(
        steps in proptest::collection::vec(arb_step(), 0..=25),
    ) {
        check_echo_property(steps);
    }
}

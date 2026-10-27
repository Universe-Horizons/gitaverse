//! Port of `maintenance/maintenance.int.test.ts`: maintenance on real repositories. `gc` and the
//! commit-graph write through the real pipeline and engine, results, shallow and bare
//! repositories, cancellation, history and worktree untouched, no undo entries.
//!
//! As TS, each test opens the local stack of `gitaverse-application-testing` (`open_local_stack`:
//! the local handlers, snapshots and journal on the real git engine) and registers the
//! maintenance handlers in its registry. TS shares one isolated environment across the file;
//! each Rust test makes its own (tests run in parallel).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests write the fixture repositories with std::fs \
              (the crate under test still does no I/O)"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future;
use gitaverse_app_commands::{CommandSpec, OpEvent, OpOutcome, RunOptions};
use gitaverse_app_maintenance::{
    MaintenanceCommitGraphOptions, MaintenanceGcOptions, MaintenanceReport, MaintenanceRunOptions,
    MaintenanceServices, MaintenanceServicesDeps, MaintenanceStatus, MaintenanceTask,
    MaintenanceTaskStatus, SkipReason, create_maintenance_services,
};
use gitaverse_app_session::{RepoWriteOptions, RepositorySession};
use gitaverse_application_testing::{LocalStack, open_local_stack, real_clock};
use gitaverse_domain::Oid;
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, GitCallOptions, InitOptions, IsolatedGitEnv, ObservableState,
    Repo, RepoFixture, RepoFixtureBuilder, TagOptions,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Priority, Release, Result};
use gitaverse_ports::{ClockPort, CommitGraphInfo, MaintenanceExtrasPort};
use serde_json::json;
use support::{FakeExtras, lock};

use MaintenanceTask::{CommitGraph, Gc, LfsPrune, Maintenance};

/// One test's stack (TS `Setup`): the local stack and the maintenance services registered in
/// its pipeline.
struct Setup {
    s: LocalStack,
    m: MaintenanceServices,
    extras: Option<Arc<FakeExtras>>,
    finished: Arc<Mutex<Vec<OpOutcome>>>,
    subscription: Release,
    _env: IsolatedGitEnv,
}

impl Setup {
    fn session(&self) -> &Arc<RepositorySession> {
        &self.s.session
    }

    fn repo(&self) -> &Repo {
        &self.s.repo
    }

    /// `git <args>` in the repository, stdout trimmed (TS `g.git`).
    fn git(&self, args: &[&str]) -> String {
        self.s.git(args).trim().to_owned()
    }

    /// The observable state without `refs/gitaverse/*` (TS `g.s.state()`).
    fn state(&self) -> ObservableState {
        self.s.state()
    }

    /// Loose objects and packs (`git count-objects -v`).
    fn count(&self) -> (u64, u64) {
        let out = self.git(&["count-objects", "-v"]);
        let n = |k: &str| -> u64 {
            out.lines()
                .find_map(|l| l.strip_prefix(&format!("{k}: ")))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or_else(|| panic!("count-objects has no {k}"))
        };
        (n("count"), n("packs"))
    }

    async fn run(&self, tasks: &[MaintenanceTask]) -> Result<MaintenanceReport> {
        self.m
            .maintenance
            .run(self.session(), tasks, &MaintenanceRunOptions::default())
            .await
    }

    async fn dispose(self) {
        drop(self.subscription);
        self.s.dispose().await;
    }
}

fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "expected Ok, got {}: {}",
            e.code().as_str(),
            e.message().fallback
        )
    })
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected an error").code()
}

/// TS `open`: commits `one` (a.txt, src/b.ts) and `two`, branch `feature`, tag `v1`; `build`
/// adds to it.
async fn open_with(
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
    with_extras: bool,
) -> Setup {
    let env = IsolatedGitEnv::new();
    let base = RepoFixture::in_env(&env)
        .commit(
            "one",
            CommitOptions::with_files([("a.txt", "a\n"), ("src/b.ts", "b\n")]),
        )
        .commit("two", CommitOptions::with_files([("a.txt", "a2\n")]))
        .branch("feature", BranchOptions::default())
        .tag("v1", TagOptions::default());
    let s = open_local_stack(build(base)).await;
    let extras = with_extras.then(FakeExtras::new);
    let m = create_maintenance_services(MaintenanceServicesDeps {
        executor: Arc::clone(&s.executor),
        clock: Arc::new(real_clock()) as Arc<dyn ClockPort>,
        extras: extras.clone().map(|x| x as Arc<dyn MaintenanceExtrasPort>),
        fs: Some(Arc::clone(&s.fs)),
    });
    for h in &m.handlers {
        s.registry
            .register(Arc::clone(h))
            .expect("register")
            .detach();
    }
    let finished: Arc<Mutex<Vec<OpOutcome>>> = Arc::default();
    let sink = Arc::clone(&finished);
    let subscription = s.executor.events.on(move |e: &OpEvent| {
        if let OpEvent::Finished { result, .. } = e {
            lock(&sink).push(*result);
        }
    });
    Setup {
        s,
        m,
        extras,
        finished,
        subscription,
        _env: env,
    }
}

async fn open() -> Setup {
    open_with(|b| b, false).await
}

fn object_exists(repo: &Repo, oid: &str) -> bool {
    repo.git_with(&["cat-file", "-e", oid], &GitCallOptions::expect_fail())
        .unwrap()
        .code
        == 0
}

fn statuses(r: &MaintenanceReport) -> Vec<(MaintenanceTask, MaintenanceTaskStatus)> {
    r.tasks.iter().map(|t| (t.task, t.status)).collect()
}

// --- gc ------------------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn gc_packs_loose_objects_reports_the_task_and_leaves_history_refs_and_worktree_alone() {
    smol::block_on(async {
        let g = open().await;
        assert!(g.count().0 > 0);
        let before = g.state();
        let rep = must(g.run(&[Gc]).await);
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        assert_eq!(statuses(&rep), [(Gc, MaintenanceTaskStatus::Done)]);
        let (loose, packs) = g.count();
        assert_eq!(loose, 0);
        assert!(packs >= 1);
        assert_eq!(g.state(), before);
        g.git(&["fsck", "--full", "--strict"]);
        assert!(rep.objects_bytes_before.unwrap() > 0);
        assert!(rep.objects_bytes_after.unwrap() > 0);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn gc_keeps_uncommitted_work_staged_changes_and_untracked_files() {
    smol::block_on(async {
        let g = open_with(
            |b| b.files([("a.txt", "dirty\n"), ("new.txt", "untracked\n")]),
            false,
        )
        .await;
        g.git(&["add", "a.txt"]);
        let before = g.state();
        must(g.run(&[Gc, CommitGraph]).await);
        assert_eq!(g.state(), before);
        assert!(g.git(&["status", "--porcelain"]).contains("new.txt"));
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn gc_prunes_unreachable_objects_only_with_prune_now() {
    smol::block_on(async {
        let g = open().await;
        let r = g
            .repo()
            .git_with(
                &["hash-object", "-w", "--stdin"],
                &GitCallOptions::stdin(b"orphan-object-content\n".to_vec()),
            )
            .unwrap();
        let orphan = String::from_utf8_lossy(&r.stdout).trim().to_owned();
        assert!(object_exists(g.repo(), &orphan));
        must(g.run(&[Gc]).await);
        assert!(
            object_exists(g.repo(), &orphan),
            "younger than the default expiry"
        );
        let now = MaintenanceRunOptions {
            gc: Some(MaintenanceGcOptions {
                prune: Some("now".to_owned()),
                auto: None,
            }),
            ..MaintenanceRunOptions::default()
        };
        must(g.m.maintenance.run(g.session(), &[Gc], &now).await);
        assert!(!object_exists(g.repo(), &orphan));
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn gc_works_after_the_object_readers_were_used_pools_disposed_first() {
    smol::block_on(async {
        let g = open().await;
        let head = Oid::parse(&g.git(&["rev-parse", "HEAD"])).unwrap();
        let info = &g.session().info;
        let o = CallOptions::default();
        must(g.session().engine.log.commit(info, &head, &o).await);
        must(
            g.session()
                .engine
                .log
                .commits(info, std::slice::from_ref(&head), &o)
                .await,
        );
        let rep = must(
            g.m.maintenance
                .gc(g.session(), &MaintenanceRunOptions::default())
                .await,
        );
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        // The readers reopen transparently afterwards.
        must(g.session().engine.log.commit(info, &head, &o).await);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn gc_survives_unicode_paths_and_crlf_content() {
    smol::block_on(async {
        let g = open_with(
            |b| {
                b.commit(
                    "uni",
                    CommitOptions::with_files([("ünï/コード.txt", "línea\r\nsegunda\r\n")]),
                )
            },
            false,
        )
        .await;
        let blob_before = g.git(&["rev-parse", "HEAD:ünï/コード.txt"]);
        must(g.run(&[Gc, CommitGraph]).await);
        assert_eq!(g.git(&["rev-parse", "HEAD:ünï/コード.txt"]), blob_before);
        g.git(&["fsck", "--full"]);
        g.dispose().await;
    });
}

// --- commit-graph --------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn commit_graph_writes_a_graph_with_changed_path_filters_and_says_so() {
    smol::block_on(async {
        let g = open().await;
        let rep = must(
            g.m.maintenance
                .commit_graph(g.session(), &MaintenanceRunOptions::default())
                .await,
        );
        let t = &rep.tasks[0];
        assert_eq!(
            (t.task, t.status),
            (CommitGraph, MaintenanceTaskStatus::Done)
        );
        assert_eq!(
            serde_json::to_value(&t.details).unwrap(),
            json!({ "present": true, "changedPaths": true })
        );
        let port = g
            .session()
            .engine
            .maintenance
            .as_ref()
            .expect("the real engine has a maintenance port");
        let has = must(
            port.has_commit_graph(&g.session().info, &CallOptions::default())
                .await,
        );
        assert_eq!(
            has,
            CommitGraphInfo {
                present: true,
                changed_paths: true,
            }
        );
        g.git(&["commit-graph", "verify"]);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn commit_graph_can_write_without_changed_path_filters() {
    smol::block_on(async {
        let g = open().await;
        let o = MaintenanceRunOptions {
            commit_graph: Some(MaintenanceCommitGraphOptions {
                changed_paths: Some(false),
            }),
            ..MaintenanceRunOptions::default()
        };
        let rep = must(g.m.maintenance.commit_graph(g.session(), &o).await);
        assert_eq!(
            serde_json::to_value(&rep.tasks[0].details).unwrap(),
            json!({ "present": true, "changedPaths": false })
        );
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn commit_graph_is_skipped_in_a_shallow_repository_while_gc_still_runs() {
    smol::block_on(async {
        let g = open_with(
            |b| {
                b.commit("three", CommitOptions::with_files([("c.txt", "c\n")]))
                    .shallow(1)
            },
            false,
        )
        .await;
        assert!(g.session().info.is_shallow);
        let rep = must(g.run(&[Gc, CommitGraph]).await);
        let rows: Vec<_> = rep
            .tasks
            .iter()
            .map(|t| (t.task, t.status, t.reason))
            .collect();
        assert_eq!(
            rows,
            [
                (Gc, MaintenanceTaskStatus::Done, None),
                (
                    CommitGraph,
                    MaintenanceTaskStatus::Skipped,
                    Some(SkipReason::Shallow)
                ),
            ]
        );
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        g.dispose().await;
    });
}

// --- bare repositories ---------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn bare_repositories_run_gc_and_the_commit_graph() {
    smol::block_on(async {
        let g = open_with(
            |b| {
                b.init(InitOptions {
                    bare: Some(true),
                    object_format: None,
                })
            },
            false,
        )
        .await;
        assert!(g.session().info.is_bare);
        let rep = must(g.run(&[Gc, CommitGraph]).await);
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        assert!(
            rep.tasks
                .iter()
                .all(|t| t.status == MaintenanceTaskStatus::Done)
        );
        g.dispose().await;
    });
}

// --- pipeline behaviour --------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn is_not_journaled_or_undoable_and_takes_no_undo_snapshot() {
    smol::block_on(async {
        let g = open().await;
        let before = g.git(&["for-each-ref", "refs/gitaverse"]);
        let rep = must(g.run(&[Gc, CommitGraph]).await);
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        assert_eq!(g.git(&["for-each-ref", "refs/gitaverse"]), before);
        let undone =
            g.s.journal
                .undo(g.session(), &*g.s.executor, &CallOptions::default())
                .await;
        assert!(undone.is_err());
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn emits_op_started_and_op_finished_for_maintenance_run() {
    smol::block_on(async {
        let g = open().await;
        let started: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = Arc::clone(&started);
        let sub = g.s.executor.events.on(move |e: &OpEvent| {
            if let OpEvent::Started { op_type, .. } = e {
                lock(&sink).push(op_type.clone());
            }
        });
        must(
            g.m.maintenance
                .gc(g.session(), &MaintenanceRunOptions::default())
                .await,
        );
        drop(sub);
        assert_eq!(*lock(&started), ["maintenance.run"]);
        assert_eq!(*lock(&g.finished), [OpOutcome::Ok]);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn rejects_bad_parameters_at_the_boundary_without_running_git() {
    smol::block_on(async {
        let g = open().await;
        let before = g.count();
        let r =
            g.s.executor
                .run(
                    g.session(),
                    &CommandSpec::new(
                        "maintenance.run",
                        json!({ "tasks": ["gc"], "gc": { "prune": "--aggressive" } }),
                    ),
                    &RunOptions::default(),
                )
                .await;
        assert_eq!(code(r), ErrorCode::InvalidArgument);
        let o = MaintenanceRunOptions {
            gc: Some(MaintenanceGcOptions {
                prune: Some("--now".to_owned()),
                auto: None,
            }),
            ..MaintenanceRunOptions::default()
        };
        let via_service = g.m.maintenance.run(g.session(), &[Gc], &o).await;
        assert_eq!(code(via_service), ErrorCode::InvalidArgument);
        assert_eq!(g.count(), before);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn is_cancelled_before_it_starts_nothing_runs() {
    smol::block_on(async {
        let g = open().await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let before = g.count();
        let r =
            g.m.maintenance
                .gc(
                    g.session(),
                    &MaintenanceRunOptions::with_call(CallOptions::with_cancel(cancel)),
                )
                .await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        assert_eq!(g.count(), before);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn can_be_cancelled_while_queued_behind_another_write() {
    smol::block_on(async {
        let g = open().await;
        let (held_tx, held_rx) = smol::channel::bounded::<()>(1);
        let (release_tx, release_rx) = smol::channel::bounded::<()>(1);
        let write_opts = RepoWriteOptions::touching(&[]);
        let interactive = CallOptions {
            priority: Some(Priority::Interactive),
            ..CallOptions::default()
        };
        let holder = g.session().lock.write(
            |_token| async move {
                held_tx.send(()).await.unwrap();
                release_rx.recv().await.unwrap();
                Ok(())
            },
            &write_opts,
            &interactive,
        );
        let cancel = CancellationToken::new();
        let queued_opts =
            MaintenanceRunOptions::with_call(CallOptions::with_cancel(cancel.clone()));
        let driver = async {
            held_rx.recv().await.unwrap();
            let queued = g.m.maintenance.gc(g.session(), &queued_opts);
            let abort = async {
                smol::Timer::after(Duration::from_millis(20)).await;
                cancel.cancel();
            };
            let (r, ()) = future::zip(queued, abort).await;
            release_tx.send(()).await.unwrap();
            r
        };
        let (held, r) = future::zip(holder, driver).await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        must(held);
        let rep = must(
            g.m.maintenance
                .gc(g.session(), &MaintenanceRunOptions::default())
                .await,
        );
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn serialises_with_other_writes_maintenance_holds_the_write_lock() {
    smol::block_on(async {
        let g = open().await;
        let order: Mutex<Vec<&str>> = Mutex::default();
        let a = async {
            let r =
                g.m.maintenance
                    .gc(g.session(), &MaintenanceRunOptions::default())
                    .await;
            lock(&order).push("gc");
            r
        };
        let b = async {
            let r =
                g.s.executor
                    .run(
                        g.session(),
                        &CommandSpec::new("branch.create", json!({ "name": "other" })),
                        &RunOptions::default(),
                    )
                    .await;
            lock(&order).push("branch");
            r
        };
        let (ra, rb) = future::zip(a, b).await;
        must(ra);
        must(rb);
        assert_eq!(*lock(&order), ["gc", "branch"]);
        g.git(&["rev-parse", "--verify", "other"]);
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_while_a_merge_is_in_progress_and_changes_nothing() {
    smol::block_on(async {
        let g = open_with(|b| b.branch("side", BranchOptions::at("one")), false).await;
        g.git(&["checkout", "-q", "side"]);
        g.git(&["commit", "--allow-empty", "-qm", "x"]);
        std::fs::write(g.repo().path().join("a.txt"), "side\n").unwrap();
        g.git(&["commit", "-qam", "side change"]);
        g.git(&["checkout", "-q", "feature"]);
        std::fs::write(g.repo().path().join("a.txt"), "feature\n").unwrap();
        g.git(&["commit", "-qam", "feature change"]);
        g.repo()
            .git_with(&["merge", "side"], &GitCallOptions::expect_fail())
            .unwrap();
        let before = g.count();
        let r =
            g.m.maintenance
                .gc(g.session(), &MaintenanceRunOptions::default())
                .await;
        assert_eq!(code(r), ErrorCode::OperationInProgress);
        assert_eq!(g.count(), before);
        g.dispose().await;
    });
}

// --- extra tasks ---------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn runs_injected_extras_after_gc_and_commit_graph_in_canonical_order() {
    smol::block_on(async {
        let g = open_with(|b| b, true).await;
        let rep = must(g.run(&[LfsPrune, CommitGraph, Maintenance, Gc]).await);
        let tasks: Vec<MaintenanceTask> = rep.tasks.iter().map(|t| t.task).collect();
        assert_eq!(tasks, [Maintenance, Gc, CommitGraph, LfsPrune]);
        assert!(
            rep.tasks
                .iter()
                .all(|t| t.status == MaintenanceTaskStatus::Done)
        );
        assert_eq!(
            g.extras.as_ref().unwrap().calls(),
            ["runMaintenance", "lfsPrune"]
        );
        g.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reports_lfs_prune_and_maintenance_as_unsupported_without_extras() {
    smol::block_on(async {
        let g = open().await;
        let rep = must(g.run(&[LfsPrune, Maintenance]).await);
        assert_eq!(rep.status, MaintenanceStatus::NothingToDo);
        let reasons: Vec<_> = rep.tasks.iter().map(|t| t.reason).collect();
        assert_eq!(
            reasons,
            [Some(SkipReason::Unsupported), Some(SkipReason::Unsupported)]
        );
        g.dispose().await;
    });
}

// --- capabilities --------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn capabilities_reflect_a_fresh_repository_then_one_with_a_graph() {
    smol::block_on(async {
        let g = open().await;
        let o = CallOptions::default();
        let first = must(g.m.maintenance.capabilities(g.session(), &o).await);
        assert_eq!(first.supported, [Gc, CommitGraph]);
        must(
            g.m.maintenance
                .commit_graph(g.session(), &MaintenanceRunOptions::default())
                .await,
        );
        let second = must(g.m.maintenance.capabilities(g.session(), &o).await);
        assert_eq!(
            second.commit_graph,
            Some(CommitGraphInfo {
                present: true,
                changed_paths: true,
            })
        );
        g.dispose().await;
    });
}

// --- report shape --------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn the_report_is_plain_json() {
    smol::block_on(async {
        let g = open().await;
        let rep = must(g.run(&[Gc, CommitGraph]).await);
        let text = serde_json::to_string(&rep).unwrap();
        let back: MaintenanceReport = serde_json::from_str(&text).unwrap();
        assert_eq!(back, rep);
        assert_eq!(serde_json::to_string(&back).unwrap(), text);
        g.dispose().await;
    });
}

//! Port of `maintenance/handler.test.ts`: `execute_maintenance` over a fake session and the
//! `maintenance.run` handler contract.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gitaverse_app_commands::{
    AnyCommandHandler, CancellationClass, CommandCategory, CommandHandler, RefsTouched,
};
use gitaverse_app_maintenance::{
    MaintenanceCommitGraphOptions, MaintenanceGcOptions, MaintenanceHandlerDeps, MaintenanceReport,
    MaintenanceRunHandler, MaintenanceRunParams, MaintenanceStatus, MaintenanceTask,
    MaintenanceTaskStatus, SkipReason, execute_maintenance, maintenance_run_handler,
};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{CancellationToken, ErrorCode, MessageParam, Priority};
use gitaverse_ports::{CommitGraphInfo, FileSystemPort, GcOptions, MaintenanceExtrasPort};
use gitaverse_testing::InMemoryFileSystem;
use serde_json::{Value, json};
use support::{
    ContextOptions, FakeExtras, FakeMaintenance, MaintenanceContext, SteppingClock, app_error,
    maintenance_context, run,
};

use MaintenanceTask::{CommitGraph, Gc, LfsPrune, Maintenance};

struct Setup {
    port: Option<Arc<FakeMaintenance>>,
    c: MaintenanceContext,
    deps: MaintenanceHandlerDeps,
}

#[derive(Default)]
struct SetupOptions {
    absent: bool,
    cancel: Option<CancellationToken>,
    shallow: bool,
    extras: Option<Arc<FakeExtras>>,
}

async fn setup(o: SetupOptions) -> Setup {
    let port = (!o.absent).then(FakeMaintenance::new);
    let c = maintenance_context(
        port.clone(),
        ContextOptions {
            cancel: o.cancel,
            shallow: o.shallow,
        },
    )
    .await;
    let deps = MaintenanceHandlerDeps {
        extras: o.extras.map(|x| x as Arc<dyn MaintenanceExtrasPort>),
        ..MaintenanceHandlerDeps::new(SteppingClock::new())
    };
    Setup { port, c, deps }
}

impl Setup {
    fn port(&self) -> &FakeMaintenance {
        self.port.as_deref().expect("a port")
    }

    async fn run(&self, p: MaintenanceRunParams) -> MaintenanceReport {
        execute_maintenance(&self.c.ctx, &self.deps, &p)
            .await
            .unwrap_or_else(|e| panic!("expected ok, got {:?}", e.code()))
    }
}

fn params(tasks: &[MaintenanceTask]) -> MaintenanceRunParams {
    MaintenanceRunParams::new(tasks.to_vec())
}

fn statuses(r: &MaintenanceReport) -> Vec<(MaintenanceTask, MaintenanceTaskStatus)> {
    r.tasks.iter().map(|t| (t.task, t.status)).collect()
}

fn graph_details(present: bool, changed_paths: bool) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("present".to_owned(), json!(present)),
        ("changedPaths".to_owned(), json!(changed_paths)),
    ])
}

// --- executeMaintenance --------------------------------------------------------------------------

#[test]
fn runs_gc_then_commit_graph_in_canonical_order_with_defaults() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        let rep = s.run(params(&[CommitGraph, Gc])).await;
        assert_eq!(
            s.port().methods(),
            ["gc", "writeCommitGraph", "hasCommitGraph"]
        );
        let calls = s.port().calls();
        assert_eq!(calls[0].gc, Some(GcOptions::default()));
        assert!(calls[1].write.unwrap().changed_paths);
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        assert_eq!(
            statuses(&rep),
            [
                (Gc, MaintenanceTaskStatus::Done),
                (CommitGraph, MaintenanceTaskStatus::Done)
            ]
        );
        assert_eq!(rep.tasks[1].details, Some(graph_details(true, true)));
        s.c.dispose().await;
    });
}

#[test]
fn passes_gc_and_commit_graph_options_and_the_maintenance_priority_and_signal() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.run(MaintenanceRunParams {
            tasks: vec![Gc, CommitGraph],
            gc: Some(MaintenanceGcOptions {
                prune: Some("2.weeks.ago".to_owned()),
                auto: Some(true),
            }),
            commit_graph: Some(MaintenanceCommitGraphOptions {
                changed_paths: Some(false),
            }),
        })
        .await;
        let calls = s.port().calls();
        assert_eq!(
            calls[0].gc,
            Some(GcOptions {
                prune: Some("2.weeks.ago".to_owned()),
                auto: true,
            })
        );
        assert!(!calls[1].write.unwrap().changed_paths);
        assert_eq!(calls[0].priority, Some(Priority::Maintenance));
        // The call's token is the context's: cancelling the context reaches the port.
        s.c.ctx.cancel.cancel();
        assert!(calls[0].cancel.is_cancelled());
        s.c.dispose().await;
    });
}

#[test]
fn reports_durations_from_the_clock() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        let rep = s.run(params(&[Gc])).await;
        assert_eq!(rep.tasks[0].duration_ms, 10);
        assert!(rep.duration_ms >= 10);
        s.c.dispose().await;
    });
}

#[test]
fn keeps_going_after_a_failing_task_and_reports_partial() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.port().fail(
            "gc",
            app_error(
                ErrorCode::Io,
                "git gc failed: https://user:hunter2secret@example.com/x.git",
            ),
        );
        let rep = s.run(params(&[Gc, CommitGraph])).await;
        assert_eq!(rep.status, MaintenanceStatus::Partial);
        assert_eq!(rep.tasks[0].task, Gc);
        assert_eq!(rep.tasks[0].status, MaintenanceTaskStatus::Failed);
        assert_eq!(rep.tasks[0].error.as_ref().unwrap().code, ErrorCode::Io);
        assert_eq!(rep.tasks[1].status, MaintenanceTaskStatus::Done);
        assert!(
            !serde_json::to_string(&rep)
                .unwrap()
                .contains("hunter2secret")
        );
        s.c.dispose().await;
    });
}

#[test]
fn is_failed_when_every_task_fails() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.port().fail("gc", app_error(ErrorCode::Io, "Io"));
        s.port()
            .fail("writeCommitGraph", app_error(ErrorCode::Io, "Io"));
        assert_eq!(
            s.run(params(&[Gc, CommitGraph])).await.status,
            MaintenanceStatus::Failed
        );
        s.c.dispose().await;
    });
}

#[test]
fn a_failing_has_commit_graph_after_a_good_write_still_counts_as_done() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.port()
            .fail("hasCommitGraph", app_error(ErrorCode::Io, "Io"));
        let rep = s.run(params(&[CommitGraph])).await;
        assert_eq!(rep.tasks[0].status, MaintenanceTaskStatus::Done);
        assert_eq!(rep.tasks[0].details, None);
        s.c.dispose().await;
    });
}

#[test]
fn skips_the_commit_graph_in_a_shallow_repository() {
    run(async {
        let s = setup(SetupOptions {
            shallow: true,
            ..SetupOptions::default()
        })
        .await;
        let rep = s.run(params(&[Gc, CommitGraph])).await;
        assert_eq!(s.port().methods(), ["gc"]);
        assert_eq!(rep.tasks[1].status, MaintenanceTaskStatus::Skipped);
        assert_eq!(rep.tasks[1].reason, Some(SkipReason::Shallow));
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        s.c.dispose().await;
    });
}

#[test]
fn skips_everything_the_engine_and_extras_do_not_provide() {
    run(async {
        let s = setup(SetupOptions {
            absent: true,
            ..SetupOptions::default()
        })
        .await;
        let rep = s
            .run(params(&[Maintenance, Gc, CommitGraph, LfsPrune]))
            .await;
        assert_eq!(rep.status, MaintenanceStatus::NothingToDo);
        assert!(
            rep.tasks
                .iter()
                .all(|t| t.status == MaintenanceTaskStatus::Skipped
                    && t.reason == Some(SkipReason::Unsupported))
        );
        s.c.dispose().await;
    });
}

#[test]
fn treats_the_executor_null_object_port_err_unsupported_as_absent_never_calling_it() {
    run(async {
        let s = setup(SetupOptions {
            absent: true,
            ..SetupOptions::default()
        })
        .await;
        let rep = execute_maintenance(
            &s.c.ctx,
            &MaintenanceHandlerDeps::new(SteppingClock::new()),
            &params(&[Gc]),
        )
        .await
        .unwrap();
        assert_eq!(rep.tasks[0].task, Gc);
        assert_eq!(rep.tasks[0].status, MaintenanceTaskStatus::Skipped);
        assert_eq!(rep.tasks[0].reason, Some(SkipReason::Unsupported));
        assert_eq!(rep.status, MaintenanceStatus::NothingToDo);
        s.c.dispose().await;
    });
}

#[test]
fn runs_injected_extras_with_their_details() {
    run(async {
        let extras = FakeExtras::new();
        let s = setup(SetupOptions {
            extras: Some(Arc::clone(&extras)),
            ..SetupOptions::default()
        })
        .await;
        let rep = s.run(params(&[LfsPrune, Maintenance])).await;
        assert_eq!(extras.calls(), ["runMaintenance", "lfsPrune"]);
        assert_eq!(rep.tasks[0].details, None);
        assert_eq!(
            rep.tasks[1].details,
            Some(BTreeMap::from([("pruned".to_owned(), json!(3))]))
        );
        assert_eq!(rep.status, MaintenanceStatus::Ok);
        s.c.dispose().await;
    });
}

#[test]
fn reports_a_failing_extra() {
    run(async {
        let extras = FakeExtras::new();
        extras.set_failure(app_error(
            ErrorCode::Unsupported,
            "git-lfs is not installed",
        ));
        let s = setup(SetupOptions {
            extras: Some(extras),
            ..SetupOptions::default()
        })
        .await;
        let rep = s.run(params(&[LfsPrune])).await;
        assert_eq!(rep.status, MaintenanceStatus::Failed);
        assert!(
            rep.tasks[0]
                .error
                .as_ref()
                .unwrap()
                .message
                .contains("git-lfs")
        );
        s.c.dispose().await;
    });
}

#[test]
fn turns_an_internal_port_failure_into_a_failed_task_not_an_error() {
    // TS `turns a throwing port into a failed task, not a rejection`: a Rust port cannot throw
    // (a panic is a defect the executor turns into `Internal`); a port answering `Internal`
    // is a failed task whose message is redacted.
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.port().fail(
            "gc",
            app_error(ErrorCode::Internal, "boom: password=hunter2 at /x"),
        );
        let rep = s.run(params(&[Gc])).await;
        assert_eq!(rep.tasks[0].status, MaintenanceTaskStatus::Failed);
        assert_eq!(
            rep.tasks[0].error.as_ref().unwrap().code,
            ErrorCode::Internal
        );
        assert!(!serde_json::to_string(&rep).unwrap().contains("hunter2"));
        s.c.dispose().await;
    });
}

#[test]
fn is_cancelled_before_starting_all_tasks_skipped_and_the_port_untouched() {
    run(async {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let s = setup(SetupOptions {
            cancel: Some(cancel),
            ..SetupOptions::default()
        })
        .await;
        let rep = s.run(params(&[Gc, CommitGraph])).await;
        assert_eq!(rep.status, MaintenanceStatus::Cancelled);
        assert_eq!(s.port().calls().len(), 0, "the port is untouched");
        assert_eq!(
            rep.tasks.iter().map(|t| t.reason).collect::<Vec<_>>(),
            [Some(SkipReason::Cancelled), Some(SkipReason::Cancelled)]
        );
        s.c.dispose().await;
    });
}

#[test]
fn cancelling_during_a_task_skips_the_rest_and_keeps_what_finished() {
    run(async {
        let cancel = CancellationToken::new();
        let s = setup(SetupOptions {
            cancel: Some(cancel.clone()),
            extras: Some(FakeExtras::new()),
            ..SetupOptions::default()
        })
        .await;
        s.port()
            .fail("gc", app_error(ErrorCode::Cancelled, "Cancelled"));
        s.port().set_gate(move || cancel.cancel());
        let rep = s
            .run(params(&[Maintenance, Gc, CommitGraph, LfsPrune]))
            .await;
        assert_eq!(rep.status, MaintenanceStatus::Cancelled);
        assert_eq!(
            statuses(&rep),
            [
                (Maintenance, MaintenanceTaskStatus::Done),
                (Gc, MaintenanceTaskStatus::Skipped),
                (CommitGraph, MaintenanceTaskStatus::Skipped),
                (LfsPrune, MaintenanceTaskStatus::Skipped),
            ]
        );
        assert_eq!(rep.objects_bytes_after, None);
        s.c.dispose().await;
    });
}

#[test]
fn a_task_answering_cancelled_marks_the_run_cancelled_even_without_an_aborted_signal() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.port()
            .fail("gc", app_error(ErrorCode::Cancelled, "Cancelled"));
        let rep = s.run(params(&[Gc, CommitGraph])).await;
        assert_eq!(rep.status, MaintenanceStatus::Cancelled);
        assert_eq!(s.port().methods(), ["gc"]);
        s.c.dispose().await;
    });
}

#[test]
fn rejects_unknown_tasks_and_empty_selections() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        let bad = execute_maintenance(&s.c.ctx, &s.deps, &params(&[]))
            .await
            .unwrap_err();
        assert_eq!(bad.code(), ErrorCode::InvalidArgument);
        // Unknown names never reach the handler: they fail to parse.
        assert!("fsck".parse::<MaintenanceTask>().is_err());
        s.c.dispose().await;
    });
}

#[test]
fn emits_one_progress_event_per_task() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        s.run(params(&[Gc, CommitGraph])).await;
        assert_eq!(
            s.c.progress(),
            [
                ("gc".to_owned(), Some(0), Some(2)),
                ("commit-graph".to_owned(), Some(1), Some(2)),
            ]
        );
        s.c.dispose().await;
    });
}

#[test]
fn measures_the_object_store_before_and_after_when_a_file_system_is_given() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        let fs = InMemoryFileSystem::new();
        let objects = Path::new(s.c.ctx.info().common_dir.as_str()).join("objects");
        let objects = objects.to_str().unwrap();
        fs.seed([
            (format!("{objects}/ab/cdef"), "x".repeat(100)),
            (format!("{objects}/pack/p.pack"), "y".repeat(50)),
        ]);
        let deps = MaintenanceHandlerDeps {
            fs: Some(Arc::new(fs) as Arc<dyn FileSystemPort>),
            ..MaintenanceHandlerDeps::new(SteppingClock::new())
        };
        let r = execute_maintenance(&s.c.ctx, &deps, &params(&[Gc]))
            .await
            .unwrap();
        assert_eq!(r.objects_bytes_before, Some(150));
        assert_eq!(r.objects_bytes_after, Some(150));
        s.c.dispose().await;
    });
}

#[test]
fn omits_sizes_when_the_store_cannot_be_measured() {
    run(async {
        let s = setup(SetupOptions::default()).await;
        let deps = MaintenanceHandlerDeps {
            fs: Some(Arc::new(InMemoryFileSystem::new()) as Arc<dyn FileSystemPort>),
            ..MaintenanceHandlerDeps::new(SteppingClock::new())
        };
        let r = execute_maintenance(&s.c.ctx, &deps, &params(&[Gc]))
            .await
            .unwrap();
        assert_eq!(r.objects_bytes_before, None);
        let v = serde_json::to_value(&r).unwrap();
        assert!(v.get("objectsBytesBefore").is_none());
        assert!(v.get("objectsBytesAfter").is_none());
        s.c.dispose().await;
    });
}

// --- maintenanceRunHandler contract --------------------------------------------------------------

fn handler() -> MaintenanceRunHandler {
    MaintenanceRunHandler::new(MaintenanceHandlerDeps::new(SteppingClock::new()))
}

#[test]
fn is_a_non_undoable_maintenance_command_with_kill_cancellation() {
    let h = handler();
    assert_eq!(CommandHandler::command_type(&h), "maintenance.run");
    assert_eq!(CommandHandler::category(&h), CommandCategory::Maintenance);
    assert!(!CommandHandler::undoable(&h));
    assert_eq!(CommandHandler::cancellable(&h), CancellationClass::Kill);
    let erased = maintenance_run_handler(MaintenanceHandlerDeps::new(SteppingClock::new()));
    assert_eq!(erased.command_type(), "maintenance.run");
    assert!(!erased.undoable());
}

#[test]
fn has_its_undo_guarantee_row_which_promises_nothing() {
    // rust-coding-standards.md §13.4: the registered handler against the table.
    let registry = gitaverse_app_commands::CommandRegistry::new();
    registry
        .register(maintenance_run_handler(MaintenanceHandlerDeps::new(
            SteppingClock::new(),
        )))
        .unwrap()
        .detach();
    let gaps = gitaverse_app_commands::undo_guarantee_gaps(&registry);
    assert!(gaps.is_empty(), "{gaps:?}");
    let g = gitaverse_app_commands::undo_guarantee("maintenance.run").unwrap();
    assert!(!g.undoable && !g.refs && !g.head);
}

#[test]
fn declares_what_it_touches_and_that_it_never_discards_work() {
    let h = handler();
    let p = params(&[Gc]);
    let touches = h.touches(&p);
    assert!(touches.contains(&ChangeArea::Objects) && touches.contains(&ChangeArea::Refs));
    assert_eq!(h.refs_touched(&p), RefsTouched::Names(Vec::new()));
    assert_eq!(h.discards_worktree(&p), None);
    assert!(!h.discards_ignored(&p));
    let m = h.describe(&params(&[Gc, CommitGraph]));
    assert_eq!(m.key, "maintenance.run");
    assert_eq!(
        m.param("tasks"),
        Some(&MessageParam::Text("gc, commit-graph".to_owned()))
    );
}

#[test]
fn validates_parameters_through_its_schema() {
    let h = Arc::new(handler());
    assert!(Arc::clone(&h).prepare(&json!({ "tasks": ["gc"] })).is_ok());
    assert!(
        Arc::clone(&h)
            .prepare(&json!({ "tasks": ["gc"], "gc": { "prune": "-x" } }))
            .is_err()
    );
}

#[test]
fn has_no_preconditions_warnings() {
    run(async {
        let c = maintenance_context(Some(FakeMaintenance::new()), ContextOptions::default()).await;
        let warnings = handler()
            .preconditions(&c.ctx, &params(&[Gc]))
            .await
            .unwrap();
        assert_eq!(warnings.len(), 0, "no warnings");
        c.dispose().await;
    });
}

// --- Rust-only -----------------------------------------------------------------------------------

#[test]
fn the_report_survives_a_json_round_trip() {
    run(async {
        let extras = FakeExtras::new();
        let s = setup(SetupOptions {
            extras: Some(extras),
            ..SetupOptions::default()
        })
        .await;
        s.port().set_graph(CommitGraphInfo {
            present: true,
            changed_paths: false,
        });
        s.port().fail("gc", app_error(ErrorCode::Io, "Io"));
        let rep = s
            .run(params(&[Maintenance, Gc, CommitGraph, LfsPrune]))
            .await;
        let json = serde_json::to_value(&rep).unwrap();
        assert_eq!(json["tasks"][1]["error"]["code"], json!("Io"));
        assert_eq!(
            json["tasks"][2]["details"],
            json!({ "present": true, "changedPaths": false })
        );
        assert_eq!(
            serde_json::from_value::<MaintenanceReport>(json).unwrap(),
            rep
        );
        s.c.dispose().await;
    });
}

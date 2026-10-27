//! Port of `maintenance/maintenance-service.test.ts`: `MaintenanceService` submitting
//! `maintenance.run` to the pipeline, its capabilities, and `create_maintenance_services`.
//!
//! TS fakes the executor (`Pick<CommandExecutor, 'run'>`); the Rust service holds a real
//! `CommandExecutor`, so the fake is a recording `maintenance.run` handler registered on the
//! commands harness: it records the parameters it receives and answers a scripted result.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: assertions"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{
    AnyCommandHandler, CancellationClass, CommandCategory, CommandContext, CommandHandler, OpEvent,
    RefsTouched, Warning,
};
use gitaverse_app_maintenance::{
    MaintenanceCapabilities, MaintenanceCommitGraphOptions, MaintenanceGcOptions,
    MaintenanceReport, MaintenanceRunOptions, MaintenanceService, MaintenanceServicesDeps,
    MaintenanceStatus, MaintenanceTask, create_maintenance_services,
};
use gitaverse_application_testing::commands::{Harness, HarnessOptions, make_harness};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{CommitGraphInfo, MaintenanceExtrasPort, Pathspec};
use serde_json::{Value, json};
use support::{
    ContextOptions, FakeExtras, FakeMaintenance, SteppingClock, app_error, maintenance_context, run,
};

use MaintenanceTask::{CommitGraph, Gc, LfsPrune, Maintenance};

fn report() -> MaintenanceReport {
    MaintenanceReport {
        status: MaintenanceStatus::Ok,
        tasks: Vec::new(),
        duration_ms: 1,
        objects_bytes_before: None,
        objects_bytes_after: None,
    }
}

/// The recording `maintenance.run` handler (TS `FakeExecutor`).
#[derive(Default)]
struct Recorder {
    params: Mutex<Vec<Value>>,
    answer: Mutex<Option<AppError>>,
}

impl CommandHandler for Recorder {
    type Params = Value;
    type Output = MaintenanceReport;

    fn command_type(&self) -> &'static str {
        "maintenance.run"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Maintenance
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::Kill
    }

    fn describe(&self, _params: &Value) -> Message {
        Message::new("test.maintenance", "maintenance")
    }

    fn touches(&self, _params: &Value) -> Vec<ChangeArea> {
        Vec::new()
    }

    fn refs_touched(&self, _params: &Value) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _params: &Value) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _params: &'a Value,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        params: &'a Value,
    ) -> BoxFuture<'a, Result<MaintenanceReport>> {
        support::lock(&self.params).push(params.clone());
        let answer = support::lock(&self.answer).clone();
        Box::pin(std::future::ready(match answer {
            Some(e) => Err(e),
            None => Ok(report()),
        }))
    }
}

struct Setup {
    h: Harness,
    recorder: Arc<Recorder>,
    service: MaintenanceService,
}

impl Setup {
    fn params(&self) -> Vec<Value> {
        support::lock(&self.recorder.params).clone()
    }

    fn started_op_ids(&self) -> Vec<String> {
        self.h
            .events()
            .into_iter()
            .filter_map(|e| match e {
                OpEvent::Started { op_id, .. } => Some(op_id),
                _ => None,
            })
            .collect()
    }
}

async fn setup() -> Setup {
    let recorder = Arc::new(Recorder::default());
    let h = make_harness(HarnessOptions {
        handlers: vec![Arc::clone(&recorder) as Arc<dyn AnyCommandHandler>],
        samples: false,
        ..HarnessOptions::default()
    })
    .await;
    let service = MaintenanceService::new(Arc::clone(&h.executor), None);
    Setup {
        h,
        recorder,
        service,
    }
}

// --- MaintenanceService.run ----------------------------------------------------------------------

#[test]
fn submits_a_normalised_maintenance_run_command_and_unwraps_the_report() {
    run(async {
        let s = setup().await;
        let o = MaintenanceRunOptions {
            op_id: Some("mine".to_owned()),
            gc: Some(MaintenanceGcOptions {
                prune: Some("now".to_owned()),
                auto: None,
            }),
            ..MaintenanceRunOptions::default()
        };
        let r = s
            .service
            .run(&s.h.session, &[CommitGraph, Gc, Gc], &o)
            .await
            .unwrap();
        assert_eq!(r, report());
        assert_eq!(
            s.params(),
            [json!({ "tasks": ["gc", "commit-graph"], "gc": { "prune": "now" } })]
        );
        // The run options reach the pipeline: the operation carries the given id.
        assert_eq!(s.started_op_ids(), ["mine"]);
        s.h.dispose().await;
    });
}

#[test]
fn does_not_forward_task_options_as_run_options_and_omits_absent_ones() {
    run(async {
        let s = setup().await;
        s.service
            .run(&s.h.session, &[Gc], &MaintenanceRunOptions::default())
            .await
            .unwrap();
        assert_eq!(s.params(), [json!({ "tasks": ["gc"] })]);
        // No op id given: the executor generates one.
        let ids = s.started_op_ids();
        assert_eq!(ids.len(), 1);
        assert_ne!(ids[0], "");
        s.h.dispose().await;
    });
}

#[test]
fn rejects_bad_selections_before_touching_the_executor() {
    run(async {
        let s = setup().await;
        let empty = s
            .service
            .run(&s.h.session, &[], &MaintenanceRunOptions::default())
            .await;
        assert_eq!(empty.unwrap_err().code(), ErrorCode::InvalidArgument);
        // An unknown task cannot be named in Rust (the enum is closed); parsing one is rejected
        // with the same code before anything is submitted.
        let unknown = "rm".parse::<MaintenanceTask>();
        assert_eq!(unknown.unwrap_err().code(), ErrorCode::InvalidArgument);
        assert_eq!(s.params(), Vec::<Value>::new());
        assert_eq!(s.h.event_names(), Vec::<&str>::new());
        s.h.dispose().await;
    });
}

#[test]
fn passes_executor_errors_through() {
    run(async {
        let s = setup().await;
        *support::lock(&s.recorder.answer) = Some(AppError::cancelled());
        let r = s
            .service
            .run(&s.h.session, &[Gc], &MaintenanceRunOptions::default())
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        // A cancelled call is passed to the pipeline too.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = s
            .service
            .gc(
                &s.h.session,
                &MaintenanceRunOptions::with_call(CallOptions::with_cancel(cancel)),
            )
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        s.h.dispose().await;
    });
}

#[test]
fn has_single_task_shortcuts() {
    run(async {
        let s = setup().await;
        let none = MaintenanceRunOptions::default();
        s.service.gc(&s.h.session, &none).await.unwrap();
        let no_paths = MaintenanceRunOptions {
            commit_graph: Some(MaintenanceCommitGraphOptions {
                changed_paths: Some(false),
            }),
            ..MaintenanceRunOptions::default()
        };
        s.service
            .commit_graph(&s.h.session, &no_paths)
            .await
            .unwrap();
        s.service.lfs_prune(&s.h.session, &none).await.unwrap();
        assert_eq!(
            s.params(),
            [
                json!({ "tasks": ["gc"] }),
                json!({ "tasks": ["commit-graph"], "commitGraph": { "changedPaths": false } }),
                json!({ "tasks": ["lfs-prune"] }),
            ]
        );
        s.h.dispose().await;
    });
}

// --- MaintenanceService.capabilities -------------------------------------------------------------

async fn capabilities(
    service: &MaintenanceService,
    port: Option<Arc<FakeMaintenance>>,
    shallow: bool,
) -> Result<MaintenanceCapabilities> {
    let c = maintenance_context(
        port,
        ContextOptions {
            cancel: None,
            shallow,
        },
    )
    .await;
    let r = service
        .capabilities(&c.session, &CallOptions::default())
        .await;
    c.dispose().await;
    r
}

#[test]
fn lists_engine_tasks_and_the_commit_graph_state() {
    run(async {
        let s = setup().await;
        let port = FakeMaintenance::new();
        port.set_graph(CommitGraphInfo {
            present: false,
            changed_paths: false,
        });
        let r = capabilities(&s.service, Some(port), false).await.unwrap();
        assert_eq!(
            r,
            MaintenanceCapabilities {
                supported: vec![Gc, CommitGraph],
                commit_graph: Some(CommitGraphInfo {
                    present: false,
                    changed_paths: false,
                }),
            }
        );
        // Serialises as TS (`commitGraph`, `changedPaths`).
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({
                "supported": ["gc", "commit-graph"],
                "commitGraph": { "present": false, "changedPaths": false },
            })
        );
        s.h.dispose().await;
    });
}

#[test]
fn adds_extras_drops_the_commit_graph_for_shallow_clones_and_handles_a_missing_port() {
    run(async {
        let s = setup().await;
        let extras = FakeExtras::new();
        let svc = MaintenanceService::new(
            Arc::clone(&s.h.executor),
            Some(Arc::clone(&extras) as Arc<dyn MaintenanceExtrasPort>),
        );
        let shallow = capabilities(&svc, Some(FakeMaintenance::new()), true)
            .await
            .unwrap();
        assert_eq!(
            shallow,
            MaintenanceCapabilities {
                supported: vec![Maintenance, Gc, LfsPrune],
                commit_graph: None,
            }
        );
        let none = capabilities(&svc, None, false).await.unwrap();
        assert_eq!(
            none,
            MaintenanceCapabilities {
                supported: vec![Maintenance, LfsPrune],
                commit_graph: None,
            }
        );
        // Probing the extras does not run them.
        assert_eq!(extras.calls(), Vec::<&str>::new());
        let bare = capabilities(&s.service, None, false).await.unwrap();
        assert_eq!(
            bare,
            MaintenanceCapabilities {
                supported: Vec::new(),
                commit_graph: None,
            }
        );
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({ "supported": [], "commitGraph": null })
        );
        s.h.dispose().await;
    });
}

#[test]
fn returns_the_port_error() {
    run(async {
        let s = setup().await;
        let port = FakeMaintenance::new();
        port.fail(
            "hasCommitGraph",
            app_error(ErrorCode::Cancelled, "Cancelled"),
        );
        let r = capabilities(&s.service, Some(port), false).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        s.h.dispose().await;
    });
}

// --- createMaintenanceServices -------------------------------------------------------------------

#[test]
fn returns_the_service_and_exactly_one_handler() {
    run(async {
        let s = setup().await;
        let services = create_maintenance_services(MaintenanceServicesDeps {
            executor: Arc::clone(&s.h.executor),
            clock: SteppingClock::new(),
            extras: None,
            fs: None,
        });
        let types: Vec<&str> = services.handlers.iter().map(|h| h.command_type()).collect();
        assert_eq!(types, ["maintenance.run"]);
        // The service submits to the given executor.
        services
            .maintenance
            .gc(&s.h.session, &MaintenanceRunOptions::default())
            .await
            .unwrap();
        assert_eq!(s.params(), [json!({ "tasks": ["gc"] })]);
        s.h.dispose().await;
    });
}

//! Port of `maintenance/tasks.test.ts`.

use gitaverse_kernel::{DetailValue, ErrorCode};
use serde_json::json;

use crate::tasks::{ResolvedMaintenanceOptions, describe_failure, resolve_options};
use crate::{
    MaintenanceCommitGraphOptions, MaintenanceGcOptions, MaintenanceOptions, MaintenanceRunParams,
    MaintenanceStatus, MaintenanceTask, MaintenanceTaskStatus, TaskResult, is_valid_prune,
    normalize_tasks, overall_status, parse_maintenance_params, validate_maintenance_params,
};

use MaintenanceTask::{CommitGraph, Gc, LfsPrune, Maintenance};

fn r(status: MaintenanceTaskStatus) -> TaskResult {
    TaskResult::new(Gc, status, 0)
}

// --- normalizeTasks ------------------------------------------------------------------------------

#[test]
fn orders_canonically_and_removes_duplicates() {
    let v = normalize_tasks(&[LfsPrune, CommitGraph, Gc, Gc, Maintenance]).unwrap();
    assert_eq!(v, [Maintenance, Gc, CommitGraph, LfsPrune]);
}

#[test]
fn keeps_a_single_task() {
    assert_eq!(normalize_tasks(&[CommitGraph]).unwrap(), [CommitGraph]);
}

#[test]
fn rejects_an_empty_selection() {
    let e = normalize_tasks(&[]).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "maintenance.noTasks");
}

#[test]
fn rejects_unknown_tasks_also_hostile_strings() {
    // TS passes the unchecked strings to `normalizeTasks`; in Rust unknown names are rejected
    // where they are parsed into a `MaintenanceTask`.
    for bad in ["fsck", "--all", "gc;rm -rf /", ""] {
        let e = bad.parse::<MaintenanceTask>().unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "maintenance.unknownTask");
        assert_eq!(
            e.details().get("task"),
            Some(&DetailValue::from(serde_json::to_string(bad).unwrap()))
        );
    }
    for good in ["maintenance", "gc", "commit-graph", "lfs-prune"] {
        assert_eq!(good.parse::<MaintenanceTask>().unwrap().as_str(), good);
    }
}

// --- isValidPrune --------------------------------------------------------------------------------

#[test]
fn accepts_well_formed_expiries() {
    for s in [
        "now",
        "never",
        "2.weeks.ago",
        "1.day.ago",
        "30.minutes.ago",
        "999999.years.ago",
    ] {
        assert!(is_valid_prune(s), "{s}");
    }
}

#[test]
fn rejects_malformed_or_hostile_expiries() {
    for s in [
        "",
        "--all",
        "-1",
        "now ",
        " now",
        "NOW",
        "2.weeks",
        "weeks.ago",
        "2.fortnights.ago",
        "1234567.days.ago",
        "2.weeks.ago\n--aggressive",
        "1.day.ago;x",
        "１.day.ago",
    ] {
        assert!(!is_valid_prune(s), "{s:?}");
    }
}

// --- parameters ----------------------------------------------------------------------------------

#[test]
fn accepts_full_options() {
    let v = parse_maintenance_params(&json!({
        "tasks": ["gc"],
        "gc": { "prune": "now", "auto": true },
        "commitGraph": { "changedPaths": false },
    }))
    .unwrap();
    assert_eq!(
        v,
        MaintenanceRunParams {
            tasks: vec![Gc],
            gc: Some(MaintenanceGcOptions {
                prune: Some("now".to_owned()),
                auto: Some(true),
            }),
            commit_graph: Some(MaintenanceCommitGraphOptions {
                changed_paths: Some(false),
            }),
        }
    );
}

#[test]
fn rejects_invalid_parameters() {
    for p in [
        json!({}),
        json!({ "tasks": [] }),
        json!({ "tasks": ["nope"] }),
        json!({ "tasks": ["gc"], "extra": 1 }),
        json!({ "tasks": ["gc"], "gc": { "prune": "--x" } }),
        json!({ "tasks": ["gc"], "gc": { "unknown": true } }),
        json!({ "tasks": ["gc"], "commitGraph": { "changedPaths": "yes" } }),
        json!({ "tasks": "gc" }),
        json!(null),
        json!("gc"),
    ] {
        let e = parse_maintenance_params(&p).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{p}");
        assert_eq!(e.message().key, "maintenance.invalidParams");
        assert!(matches!(e.details().get("issues"), Some(DetailValue::List(l)) if !l.is_empty()));
    }
}

#[test]
fn limits_the_task_list_length() {
    let p = MaintenanceRunParams::new(vec![Gc; 100]);
    assert_ne!(validate_maintenance_params(&p).len(), 0, "issues expected");
    assert!(parse_maintenance_params(&json!({ "tasks": vec!["gc"; 100] })).is_err());
    assert_eq!(
        validate_maintenance_params(&MaintenanceRunParams::new(vec![Gc; 16])).len(),
        0
    );
}

#[test]
fn resolves_defaults() {
    assert_eq!(
        resolve_options(&MaintenanceOptions::default()),
        ResolvedMaintenanceOptions {
            prune: None,
            auto: false,
            changed_paths: true,
        }
    );
    assert_eq!(
        resolve_options(&MaintenanceOptions {
            gc: Some(MaintenanceGcOptions {
                prune: Some("now".to_owned()),
                auto: Some(true),
            }),
            commit_graph: Some(MaintenanceCommitGraphOptions {
                changed_paths: Some(false),
            }),
        }),
        ResolvedMaintenanceOptions {
            prune: Some("now".to_owned()),
            auto: true,
            changed_paths: false,
        }
    );
}

// --- overallStatus -------------------------------------------------------------------------------

#[test]
fn maps_result_mixes() {
    use MaintenanceTaskStatus::{Done, Failed, Skipped};
    assert_eq!(
        overall_status(&[r(Done), r(Done)], false),
        MaintenanceStatus::Ok
    );
    assert_eq!(
        overall_status(&[r(Done), r(Skipped)], false),
        MaintenanceStatus::Ok
    );
    assert_eq!(
        overall_status(&[r(Done), r(Failed)], false),
        MaintenanceStatus::Partial
    );
    assert_eq!(
        overall_status(&[r(Failed), r(Skipped)], false),
        MaintenanceStatus::Failed
    );
    assert_eq!(
        overall_status(&[r(Skipped)], false),
        MaintenanceStatus::NothingToDo
    );
    assert_eq!(overall_status(&[], false), MaintenanceStatus::NothingToDo);
    assert_eq!(
        overall_status(&[r(Done), r(Failed)], true),
        MaintenanceStatus::Cancelled
    );
}

// --- Rust-only -----------------------------------------------------------------------------------

#[test]
fn records_serialise_with_the_ts_names() {
    let p = MaintenanceRunParams {
        tasks: vec![Maintenance, Gc, CommitGraph, LfsPrune],
        gc: Some(MaintenanceGcOptions {
            prune: Some("now".to_owned()),
            auto: None,
        }),
        commit_graph: Some(MaintenanceCommitGraphOptions {
            changed_paths: Some(true),
        }),
    };
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(
        v,
        json!({
            "tasks": ["maintenance", "gc", "commit-graph", "lfs-prune"],
            "gc": { "prune": "now" },
            "commitGraph": { "changedPaths": true },
        })
    );
    assert_eq!(
        serde_json::from_value::<MaintenanceRunParams>(v).unwrap(),
        p
    );
    let statuses = [
        MaintenanceStatus::Ok,
        MaintenanceStatus::Partial,
        MaintenanceStatus::Failed,
        MaintenanceStatus::NothingToDo,
        MaintenanceStatus::Cancelled,
    ];
    assert_eq!(
        serde_json::to_value(statuses).unwrap(),
        json!(["ok", "partial", "failed", "nothingToDo", "cancelled"])
    );
    assert_eq!(Gc.to_string(), "gc");
}

#[test]
fn describe_failure_redacts_and_bounds_the_message() {
    let long = format!(
        "push https://u:hunter2secret@example.com/r.git {}",
        "x".repeat(600)
    );
    let e = gitaverse_kernel::AppError::new(
        ErrorCode::Io,
        gitaverse_kernel::Message::new("fake.Io", long),
    );
    let d = describe_failure(&e);
    assert_eq!(d.code, ErrorCode::Io);
    assert_eq!(d.key, "fake.Io");
    assert!(!d.message.contains("hunter2secret"));
    assert_eq!(d.message.encode_utf16().count(), 500);
}

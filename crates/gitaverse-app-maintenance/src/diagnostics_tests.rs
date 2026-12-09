//! Port of `maintenance/diagnostics.test.ts`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_app_session::SessionVisibility;
use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, LogLevel, LogRecord, Message,
    Result,
};
use gitaverse_testing::{FakeClock, RecordingLogger};
use serde_json::{Map, Value, json};

use crate::{
    DEFAULT_BUNDLE_MAX_BYTES, DIAGNOSTICS_SCHEMA_VERSION, DiagnosticSession, DiagnosticsBundle,
    DiagnosticsCheck, DiagnosticsDeps, DiagnosticsOptions, DiagnosticsService, DoctorSource,
    LogSnapshotSource, StatsSource, serialize_bundle,
};

const NOW_MS: u64 = 1_700_000_000_000;

fn rec(level: LogLevel, msg: &str, fields: &[(&str, DetailValue)], time: Option<u64>) -> LogRecord {
    LogRecord {
        level,
        msg: msg.to_owned(),
        time: time.map(Duration::from_millis),
        fields: fields
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
    }
}

fn deps() -> DiagnosticsDeps {
    DiagnosticsDeps::new(Arc::new(FakeClock::starting_at(
        Duration::from_millis(NOW_MS),
        Duration::ZERO,
    )))
}

fn logs_of(records: Vec<LogRecord>) -> LogSnapshotSource {
    Arc::new(move || Ok(records.clone()))
}

fn stats_of(v: Value) -> StatsSource {
    Arc::new(move || Ok(v.clone()))
}

fn doctor_of(r: Result<Vec<DiagnosticsCheck>>) -> DoctorSource {
    Arc::new(move |_o| {
        let r = r.clone();
        Box::pin(async move { r })
    })
}

fn export(d: DiagnosticsDeps, o: &DiagnosticsOptions) -> Result<DiagnosticsBundle> {
    smol::block_on(DiagnosticsService::new(d).export(o))
}

fn bundle(d: DiagnosticsDeps, o: &DiagnosticsOptions) -> DiagnosticsBundle {
    export(d, o).unwrap_or_else(|e| panic!("export failed: {:?}", e.code()))
}

fn msgs(b: &DiagnosticsBundle) -> Vec<String> {
    b.logs.records.iter().map(|r| r.msg.clone()).collect()
}

fn failing(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("k", "f"))
}

#[test]
fn produces_an_empty_versioned_bundle_with_no_sources() {
    let b = bundle(deps(), &DiagnosticsOptions::default());
    assert_eq!(
        serde_json::to_value(&b).unwrap(),
        json!({
            "schema": DIAGNOSTICS_SCHEMA_VERSION,
            "createdAt": NOW_MS,
            "app": {},
            "logs": { "available": 0, "included": 0, "records": [] },
            "doctor": [],
            "scheduler": null,
            "governor": null,
            "repositories": [],
            "warnings": [],
        })
    );
}

#[test]
fn includes_logs_oldest_first_filtered_by_level_keeping_the_newest_when_capped() {
    let records = vec![
        rec(LogLevel::Trace, "t", &[], None),
        rec(LogLevel::Debug, "d", &[], None),
        rec(LogLevel::Info, "i1", &[], Some(1)),
        rec(LogLevel::Warn, "w", &[], None),
        rec(LogLevel::Error, "e", &[], None),
    ];
    let with_logs = || DiagnosticsDeps {
        logs: Some(logs_of(records.clone())),
        ..deps()
    };
    let all = bundle(with_logs(), &DiagnosticsOptions::default());
    assert_eq!(msgs(&all), ["d", "i1", "w", "e"]);
    assert_eq!(all.logs.available, 5);
    assert_eq!(all.logs.records[1].time, Some(1));
    let warn = bundle(
        with_logs(),
        &DiagnosticsOptions {
            min_level: Some(LogLevel::Warn),
            ..DiagnosticsOptions::default()
        },
    );
    assert_eq!(msgs(&warn), ["w", "e"]);
    let capped = bundle(
        with_logs(),
        &DiagnosticsOptions {
            max_log_records: Some(2),
            ..DiagnosticsOptions::default()
        },
    );
    assert_eq!(msgs(&capped), ["w", "e"]);
    assert_eq!((capped.logs.available, capped.logs.included), (5, 2));
    let configured = bundle(
        DiagnosticsDeps {
            max_log_records: Some(1),
            ..with_logs()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(msgs(&configured), ["e"]);
    let zero = bundle(
        with_logs(),
        &DiagnosticsOptions {
            max_log_records: Some(0),
            ..DiagnosticsOptions::default()
        },
    );
    assert_eq!(zero.logs.records.len(), 0);
    let none = bundle(
        with_logs(),
        &DiagnosticsOptions {
            include_logs: Some(false),
            ..DiagnosticsOptions::default()
        },
    );
    assert_eq!((none.logs.available, none.logs.included), (0, 0));
    assert_eq!(none.logs.records.len(), 0);
}

#[test]
fn redacts_secrets_and_home_paths_in_logs_fields_doctor_stats_and_app_info() {
    let home = "/home/ana";
    // In GitHub's token format, built at run time so that the source holds no token (GitHub
    // reports tokens found in public repositories to their issuer).
    let leaky: &str = &format!("ghp_{}", "0123456789abcdefghijklmnopqrstuvwxyz");
    let mut app = Map::new();
    app.insert("name".to_owned(), json!("gitaverse"));
    app.insert("version".to_owned(), json!("1.0.0"));
    let b = bundle(
        DiagnosticsDeps {
            home_dir: Some(home.to_owned()),
            logs: Some(logs_of(vec![rec(
                LogLevel::Error,
                &format!("clone https://ana:p4ssw0rdp4ss@example.com/r.git in {home}/work failed"),
                &[
                    ("token", DetailValue::from(leaky)),
                    ("path", DetailValue::from(format!("{home}/work"))),
                    (
                        "err",
                        DetailValue::from(format!("cannot open {home}/x with {leaky}")),
                    ),
                ],
                None,
            )])),
            doctor: Some(doctor_of(Ok(vec![DiagnosticsCheck {
                id: "git".to_owned(),
                ok: true,
                message: None,
                details: Some(
                    json!({ "executable": format!("{home}/bin/git"), "password": "pw123456" }),
                ),
            }]))),
            scheduler: Some(stats_of(
                json!({ "running": 1, "note": format!("{home}/s") }),
            )),
            governor: Some(stats_of(json!({ "usedBytes": 5, "secret": "zzzzzzzz" }))),
            app: Some(app),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    let text = serde_json::to_string(&b).unwrap();
    for leak in ["p4ssw0rdp4ss", leaky, "pw123456", "zzzzzzzz", "/home/ana"] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
    assert!(text.contains("~/work"));
    assert!(text.contains("~/bin/git"));
    assert_eq!(b.app, json!({ "name": "gitaverse", "version": "1.0.0" }));
}

#[test]
fn reads_stats_from_their_sources() {
    // TS: `stats` as a property or as a method (with its receiver); Rust sources are closures,
    // which capture their receiver.
    struct Sched {
        n: u32,
    }
    impl Sched {
        fn stats(&self) -> Value {
            json!({ "n": self.n })
        }
    }
    let sched = Arc::new(Sched { n: 4 });
    let b = bundle(
        DiagnosticsDeps {
            scheduler: Some(Arc::new(move || Ok(sched.stats()))),
            governor: Some(stats_of(json!({ "x": 1 }))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(b.scheduler, json!({ "n": 4 }));
    assert_eq!(b.governor, json!({ "x": 1 }));
}

#[test]
fn summarises_sessions_without_leaking_worktree_paths_under_home() {
    let s = DiagnosticSession {
        id: "repo-1".to_owned(),
        info: RepositoryInfo {
            id: RepoId::parse("repo-1").unwrap(),
            worktree: Some(RepoPath::parse("/home/ana/code/x").unwrap()),
            git_dir: RepoPath::parse("/home/ana/code/x/.git").unwrap(),
            common_dir: RepoPath::parse("/home/ana/code/x/.git").unwrap(),
            is_bare: false,
            is_shallow: true,
            object_format: ObjectFormat::Sha1,
        },
        visibility: SessionVisibility::Visible,
        refresh: Some(json!({ "refreshes": 3 })),
        caches: Some(json!({ "bytes": 10 })),
    };
    let b = bundle(
        DiagnosticsDeps {
            home_dir: Some("/home/ana".to_owned()),
            sessions: Some(Arc::new(move || Ok(vec![s.clone()]))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(
        b.repositories,
        [json!({
            "id": "repo-1",
            "visibility": "visible",
            "bare": false,
            "shallow": true,
            "objectFormat": "sha1",
            "worktree": "~/code/x",
            "gitDir": "~/code/x/.git",
            "refresh": { "refreshes": 3 },
            "caches": { "bytes": 10 },
        })]
    );
}

#[test]
fn reports_a_failing_source_as_a_warning_and_still_exports_the_rest() {
    // TS sources throw plain errors (`failed`); Rust sources answer an `AppError`, whose code
    // is reported.
    let b = bundle(
        DiagnosticsDeps {
            logs: Some(Arc::new(|| Err(failing(ErrorCode::Internal)))),
            doctor: Some(doctor_of(Err(failing(ErrorCode::Io)))),
            scheduler: Some(Arc::new(|| Err(failing(ErrorCode::Internal)))),
            governor: Some(stats_of(json!({ "ok": true }))),
            sessions: Some(Arc::new(|| Err(failing(ErrorCode::Unsupported)))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(
        b.warnings,
        [
            "logs: Internal",
            "doctor: Io",
            "scheduler: Internal",
            "sessions: Unsupported",
        ]
    );
    assert_eq!(b.governor, json!({ "ok": true }));
}

#[test]
fn survives_a_failing_doctor() {
    // TS `survives a doctor that throws`: a Rust doctor cannot throw; an `Internal` answer is
    // the same warning path.
    let b = bundle(
        DiagnosticsDeps {
            doctor: Some(doctor_of(Err(failing(ErrorCode::Internal)))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(b.warnings, ["doctor: Internal"]);
    assert_eq!(b.doctor, json!([]));
}

#[test]
fn is_cancelled_when_the_signal_is_already_aborted() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = export(
        deps(),
        &DiagnosticsOptions {
            call: CallOptions::with_cancel(cancel),
            ..DiagnosticsOptions::default()
        },
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn is_cancelled_when_the_signal_aborts_while_the_doctor_runs() {
    let cancel = CancellationToken::new();
    let inner = cancel.clone();
    let doctor: DoctorSource = Arc::new(move |_o| {
        inner.cancel();
        Box::pin(async { Ok(Vec::new()) })
    });
    let r = export(
        DiagnosticsDeps {
            doctor: Some(doctor),
            ..deps()
        },
        &DiagnosticsOptions {
            call: CallOptions::with_cancel(cancel),
            ..DiagnosticsOptions::default()
        },
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn propagates_a_cancelled_answer_of_the_doctor() {
    let r = export(
        DiagnosticsDeps {
            doctor: Some(doctor_of(Err(AppError::cancelled()))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn copes_with_huge_log_fields_and_unicode_crlf_messages() {
    let big = "é😀".repeat(100_000);
    let arr = DetailValue::List(vec![DetailValue::Int(1); 10_000]);
    let b = bundle(
        DiagnosticsDeps {
            logs: Some(logs_of(vec![rec(
                LogLevel::Info,
                "línea\r\nsegunda 😀",
                &[("big", DetailValue::from(big)), ("arr", arr)],
                None,
            )])),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    let r = &b.logs.records[0];
    assert_eq!(r.msg, "línea\r\nsegunda 😀");
    assert!(serde_json::to_string(r).unwrap().len() < 10_000);
}

#[test]
fn works_end_to_end_with_a_real_logger_writing_to_the_ring_buffer_source() {
    let logger = RecordingLogger::with_level(LogLevel::Info);
    logger.with_default(|| {
        tracing::info!(url = "https://u:topsecretpw@h.example/r.git", "fetch");
        let span = tracing::info_span!("child", repoId = "r1");
        let _entered = span.enter();
        tracing::warn!("slow");
    });
    let source = logger.clone();
    let b = bundle(
        DiagnosticsDeps {
            logs: Some(Arc::new(move || Ok(source.records()))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    assert_eq!(msgs(&b), ["fetch", "slow"]);
    assert!(!serde_json::to_string(&b).unwrap().contains("topsecretpw"));
    assert_eq!(b.logs.records[1].fields, json!({ "repoId": "r1" }));
}

// --- serializeBundle -----------------------------------------------------------------------------

fn base(n: usize) -> DiagnosticsBundle {
    let records = (0..n)
        .map(|i| {
            let mut m = format!("m{i}");
            while m.len() < 200 {
                m.push('x');
            }
            rec(LogLevel::Info, &m, &[], None)
        })
        .collect();
    bundle(
        DiagnosticsDeps {
            logs: Some(logs_of(records)),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    )
}

#[test]
fn pretty_prints_within_the_limit_unchanged() {
    let b = base(3);
    let s = serialize_bundle(&b, DEFAULT_BUNDLE_MAX_BYTES).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&s).unwrap(),
        serde_json::to_value(&b).unwrap()
    );
    assert!(s.contains("\n  \"schema\": 1,"));
}

#[test]
fn drops_the_oldest_logs_until_it_fits_and_keeps_counts_truthful() {
    let b = base(500);
    let s = serialize_bundle(&b, 30_000).unwrap();
    assert!(s.len() <= 30_000);
    let parsed: Value = serde_json::from_str(&s).unwrap();
    let records = parsed["logs"]["records"].as_array().unwrap();
    assert_eq!(parsed["logs"]["available"], json!(500));
    assert_eq!(parsed["logs"]["included"], json!(records.len()));
    assert!(
        records.last().unwrap()["msg"]
            .as_str()
            .unwrap()
            .starts_with("m499")
    );
    assert!(records.len() < 500);
}

#[test]
fn fails_when_even_the_bundle_without_logs_is_too_large() {
    let b = base(2);
    let e = serialize_bundle(&b, 50).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "maintenance.bundleTooLarge");
}

// --- Rust-only -----------------------------------------------------------------------------------

#[test]
fn diagnostic_session_of_maps_a_session_without_statistics() {
    // `DiagnosticSession::of` needs a real session; its fields are covered by the integration
    // tests. Here: the bundle shape of a bare repository (no worktree → `null`) without stats.
    let s = DiagnosticSession {
        id: "bare".to_owned(),
        info: RepositoryInfo {
            id: RepoId::parse("bare").unwrap(),
            worktree: None,
            git_dir: RepoPath::parse("/srv/r.git").unwrap(),
            common_dir: RepoPath::parse("/srv/r.git").unwrap(),
            is_bare: true,
            is_shallow: false,
            object_format: ObjectFormat::Sha256,
        },
        visibility: SessionVisibility::Hidden,
        refresh: None,
        caches: None,
    };
    let b = bundle(
        DiagnosticsDeps {
            sessions: Some(Arc::new(move || Ok(vec![s.clone()]))),
            ..deps()
        },
        &DiagnosticsOptions::default(),
    );
    let expected: BTreeMap<&str, Value> = BTreeMap::from([
        ("id", json!("bare")),
        ("visibility", json!("hidden")),
        ("bare", json!(true)),
        ("shallow", json!(false)),
        ("objectFormat", json!("sha256")),
        ("worktree", Value::Null),
        ("gitDir", json!("/srv/r.git")),
        ("refresh", Value::Null),
        ("caches", Value::Null),
    ]);
    assert_eq!(b.repositories, [serde_json::to_value(expected).unwrap()]);
}

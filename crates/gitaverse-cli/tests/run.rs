//! Port of `cli/run.test.ts`: `run_cli` against a stub core (a client over a scripted
//! transport) and a stub worker; no git, no files.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "unit tests: assertions"
)]

mod support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::{ErrorDto, Spawner};
use gitaverse_cli::{
    CoreWorkerOptions, EXIT_CANCELLED, EXIT_USAGE, RunCliOptions, ServedWorker, WorkerSettings,
};
use gitaverse_host::{ASKPASS_HELPER_ARG, CORE_VERSION, LOG_LEVEL_ENV_VAR, LogThreshold};
use gitaverse_kernel::{BoxFuture, CancellationToken, ErrorCode, LogLevel, LogRecord};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use serde_json::{Value, json};
use smol::channel::{Receiver, Sender};
use support::{Answer, error, failure, lock, ok, rig, rig_with, rows_dto, run, with};

fn parse(text: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

fn status_dto() -> Value {
    json!({
        "head": { "kind": "branch", "ref": "refs/heads/main", "oid": "a".repeat(40) },
        "entries": [],
        "operation": { "kind": "none" },
        "untrackedMode": "all",
        "truncated": false,
    })
}

fn doctor_answer() -> Answer {
    ok(json!({ "version": "v", "protocol": 1, "sessions": [], "checks": [] }))
}

// --- usage ------------------------------------------------------------------------------------

#[test]
fn help_and_version_succeed_and_write_to_stdout() {
    let h = rig(vec![]);
    assert_eq!(h.run(&["--help"]), 0);
    assert!(h.out().contains("Usage: gitaverse-core"));
    assert!(h.out().contains("doctor"));
    assert!(h.out().contains("open"));
    assert!(h.out().contains("serve"));
    let v = rig(vec![]);
    assert_eq!(v.run(&["--version"]), 0);
    assert_eq!(v.out().trim(), CORE_VERSION);
    let o = rig(vec![]);
    assert_eq!(o.run(&["open", "--help"]), 0);
    assert!(o.out().contains("<path>"));
    assert_eq!(h.created_count(), 0);
}

const USAGE_ERRORS: &[&[&str]] = &[
    &[],
    &["frobnicate"],
    &["doctor", "--bogus"],
    &["open"],
    &["open", "."],
    &["open", ".", "status", "extra"],
    &["open", ".", "bogus"],
    &["open", ".", "history"],
    &["open", ".", "graph", "--limit", "0"],
    &["open", ".", "graph", "--limit", "abc"],
    &["open", ".", "graph", "--limit", "1.5"],
    &["open", ".", "graph", "--limit", "-3"],
    &["open", ".", "graph", "--order", "sideways"],
    &["open", ".", "diff", "--spec", "everything"],
    &["serve"],
    &["--log-level", "loud", "doctor"],
    &["--git"],
];

#[test]
fn argv_is_a_usage_error_exit_2_and_starts_no_core() {
    for argv in USAGE_ERRORS {
        let h = rig(vec![]);
        assert_eq!(h.run(argv), EXIT_USAGE, "{argv:?}");
        assert_eq!(h.created_count(), 0, "{argv:?}");
        assert!(h.stdout.writes().is_empty(), "{argv:?}");
        let err = h.err_text();
        assert!(
            err.contains("error:") || err.contains("Usage:"),
            "{argv:?}: {err}"
        );
    }
}

#[test]
fn usage_errors_use_the_commander_wording() {
    // Rust addition: the messages the TS program prints for the same argv.
    let cases: &[(&[&str], &str)] = &[
        (&["frobnicate"], "error: unknown command 'frobnicate'\n"),
        (&["doctor", "--bogus"], "error: unknown option '--bogus'\n"),
        (&["open"], "error: missing required argument 'path'\n"),
        (&["open", "."], "error: missing required argument 'view'\n"),
        (
            &["open", ".", "status", "extra"],
            "error: too many arguments for 'open'. Expected 2 arguments but got 3.\n",
        ),
        (
            &["doctor", "x"],
            "error: too many arguments for 'doctor'. Expected 0 arguments but got 1.\n",
        ),
        (
            &["open", ".", "graph", "--limit", "0"],
            "error: option '--limit <n>' argument '0' is invalid. must be a positive integer.\n",
        ),
        (
            &["open", ".", "graph", "--order", "sideways"],
            "error: option '--order <order>' argument 'sideways' is invalid. Allowed choices are topo, date, auto.\n",
        ),
        (
            &["open", ".", "diff", "--spec", "everything"],
            "error: option '--spec <spec>' argument 'everything' is invalid. Allowed choices are worktree, index, head.\n",
        ),
        (
            &["serve"],
            "error: required option '--message-port' not specified\n",
        ),
        (
            &["--log-level", "loud", "doctor"],
            "error: option '--log-level <level>' argument 'loud' is invalid. must be one of trace, debug, info, warn, error, silent.\n",
        ),
        (
            &["--git"],
            "error: option '--git <path>' argument missing\n",
        ),
        (
            &["open", ".", "history"],
            "error: the history view needs --file <path>\n",
        ),
    ];
    for (argv, expected) in cases {
        let h = rig(vec![]);
        assert_eq!(h.run(argv), EXIT_USAGE, "{argv:?}");
        assert_eq!(h.err_text(), *expected, "{argv:?}");
    }
    let none = rig(vec![]);
    assert_eq!(none.run(&[]), EXIT_USAGE);
    assert!(
        none.err_text()
            .starts_with("Usage: gitaverse-core [options] [command]")
    );
    let help = rig(vec![]);
    assert_eq!(help.run(&["help", "open"]), 0);
    assert!(
        help.out()
            .contains("gitaverse-core open [options] <path> <view>")
    );
}

#[test]
fn the_unknown_view_message_lists_the_views() {
    let h = rig(vec![]);
    h.run(&["open", ".", "bogus"]);
    assert!(h.err_text().contains("unknown view \"bogus\""));
    assert!(
        h.err_text()
            .contains("graph, refs, status, diff, history, details")
    );
}

#[test]
fn global_options_reach_create_core() {
    let h = rig(vec![("app.doctor", doctor_answer())]);
    assert_eq!(
        h.run(&[
            "--git",
            "/opt/my git/git",
            "--app-data",
            "/data dir",
            "--log-level",
            "DEBUG",
            "doctor",
        ]),
        0
    );
    let created = lock(&h.created);
    let o = &created[0];
    assert_eq!(o.git_path.as_deref(), Some("/opt/my git/git"));
    assert_eq!(
        o.app_data_dir.as_deref(),
        Some(std::path::Path::new("/data dir"))
    );
    assert_eq!(o.log_level, Some(LogThreshold::At(LogLevel::Debug)));
    assert_eq!(o.sinks.as_ref().map(Vec::len), Some(1));
}

/// Rust addition: the core runs the caller's askpass executable (the binary passes itself) in
/// helper mode; without one it keeps the host's default.
#[test]
fn the_askpass_helper_of_the_caller_reaches_the_core_in_helper_mode() {
    let h = rig_with(vec![("app.doctor", doctor_answer())], |o| {
        o.askpass_helper = Some(PathBuf::from("/opt/gitaverse/gitaverse-core"));
    });
    assert_eq!(h.run(&["doctor"]), 0);
    let created = lock(&h.created);
    assert_eq!(
        created[0].askpass_helper.as_deref(),
        Some(std::path::Path::new("/opt/gitaverse/gitaverse-core"))
    );
    assert_eq!(created[0].askpass_helper_args, [ASKPASS_HELPER_ARG]);
    let d = rig(vec![("app.doctor", doctor_answer())]);
    assert_eq!(d.run(&["doctor"]), 0);
    let created = lock(&d.created);
    assert_eq!(created[0].askpass_helper, None);
    assert_eq!(created[0].askpass_helper_args, Vec::<String>::new());
}

fn env_with(vars: &[(&str, &str)]) -> Arc<FakeEnv> {
    Arc::new(FakeEnv::with_options(FakeEnvOptions {
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    }))
}

#[test]
fn the_default_log_level_is_error_unless_gitaverse_log_is_set_in_the_environment_used() {
    // The process-environment half (TS `vi.stubEnv`) is `tests/run_int.rs`
    // `gitaverse_log_of_the_process_environment_turns_logs_on`: Rust tests may not set
    // process variables.
    let injected = rig_with(vec![("app.doctor", doctor_answer())], |o| {
        o.env = Some(env_with(&[]));
    });
    injected.run(&["doctor"]);
    assert_eq!(
        lock(&injected.created)[0].log_level,
        Some(LogThreshold::At(LogLevel::Error))
    );
    let injected_with_var = rig_with(vec![("app.doctor", doctor_answer())], |o| {
        o.env = Some(env_with(&[(LOG_LEVEL_ENV_VAR, "info")]));
    });
    injected_with_var.run(&["doctor"]);
    assert_eq!(lock(&injected_with_var.created)[0].log_level, None);
    // An empty variable counts as unset.
    let empty = rig_with(vec![("app.doctor", doctor_answer())], |o| {
        o.env = Some(env_with(&[(LOG_LEVEL_ENV_VAR, "")]));
    });
    empty.run(&["doctor"]);
    assert_eq!(
        lock(&empty.created)[0].log_level,
        Some(LogThreshold::At(LogLevel::Error))
    );
    if std::env::var_os(LOG_LEVEL_ENV_VAR).is_none() {
        let quiet = rig(vec![("app.doctor", doctor_answer())]);
        quiet.run(&["doctor"]);
        assert_eq!(
            lock(&quiet.created)[0].log_level,
            Some(LogThreshold::At(LogLevel::Error))
        );
    }
}

#[test]
fn log_lines_go_to_the_stderr_of_the_io_never_to_stdout() {
    let h = rig(vec![("app.doctor", doctor_answer())]);
    h.run(&["doctor"]);
    let sink = lock(&h.created)[0].sinks.as_ref().unwrap()[0].clone();
    sink.write(&LogRecord {
        level: LogLevel::Error,
        msg: "oops".to_owned(),
        time: None,
        fields: std::collections::BTreeMap::new(),
    })
    .unwrap();
    assert!(h.err_text().contains("oops"));
    assert!(!h.out().contains("oops"));
}

// --- doctor -----------------------------------------------------------------------------------

fn report(ok_: bool) -> Answer {
    ok(json!({
        "version": "0.1.0",
        "protocol": 1,
        "sessions": [],
        "checks": [{ "id": "git", "ok": ok_, "message": { "key": "k", "fallback": "git 2.43" } }],
    }))
}

#[test]
fn doctor_prints_the_checks_and_exits_0() {
    let h = rig(vec![("app.doctor", report(true))]);
    assert_eq!(h.run(&["doctor"]), 0);
    assert!(h.out().contains("ok   git"));
    assert_eq!(h.disposed_count(), 1);
}

#[test]
fn doctor_json_prints_one_json_document() {
    let h = rig(vec![("app.doctor", report(true))]);
    assert_eq!(h.run(&["doctor", "--json"]), 0);
    assert_eq!(h.stdout.writes().len(), 1);
    let out = parse(&h.out());
    assert_eq!(out["version"], "0.1.0");
    assert_eq!(out["checks"][0]["id"], "git");
}

#[test]
fn a_failing_check_exits_1_but_still_prints_the_report() {
    let h = rig(vec![("app.doctor", report(false))]);
    assert_eq!(h.run(&["doctor"]), 1);
    assert!(h.out().contains("FAIL git"));
}

#[test]
fn an_api_error_exits_1_with_the_redacted_message_on_stderr() {
    let h = rig(vec![(
        "app.doctor",
        failure(
            ErrorCode::GitFailed,
            "cannot reach https://user:pw999@host.example/r",
        ),
    )]);
    assert_eq!(h.run(&["doctor"]), 1);
    assert!(h.err_text().starts_with("error: GitFailed: cannot reach"));
    assert!(!h.err_text().contains("pw999"));
    assert_eq!(h.out(), "");
}

// --- create_core failures ---------------------------------------------------------------------

fn failing_create(e: ErrorDto) -> impl Fn(&mut RunCliOptions) + Send + Sync + 'static {
    move |o: &mut RunCliOptions| {
        let e = e.clone();
        o.create = Some(Arc::new(move |_| {
            let e = e.clone();
            Box::pin(async move { Err(e) })
        }));
    }
}

#[test]
fn prints_the_startup_error_exits_1_and_has_nothing_to_dispose() {
    let h = rig_with(
        vec![],
        failing_create(error(
            ErrorCode::GitNotFound,
            "Git was not found at https://a:b123@x.example",
        )),
    );
    assert_eq!(h.run(&["open", ".", "status"]), 1);
    assert!(
        h.err_text()
            .starts_with("error: GitNotFound: Git was not found at ")
    );
    assert!(!h.err_text().contains("b123"));
    assert_eq!(h.disposed_count(), 0);
}

#[test]
fn with_json_the_error_is_a_json_line_on_stderr() {
    let h = rig_with(
        vec![],
        failing_create(error(ErrorCode::GitNotFound, "no git")),
    );
    assert_eq!(h.run(&["open", ".", "status", "--json"]), 1);
    assert_eq!(parse(&h.err_text())["error"]["code"], "GitNotFound");
}

// --- open -------------------------------------------------------------------------------------

#[test]
fn status_json_opens_reads_closes_prints_exactly_one_json_line() {
    let h = rig(vec![("status.get", ok(status_dto()))]);
    assert_eq!(h.run(&["open", "/work/my repo", "status", "--json"]), 0);
    assert_eq!(h.methods(), ["repos.open", "status.get", "repos.close"]);
    // Made absolute natively: `/work/my repo` gains the current drive on Windows.
    let path = std::path::absolute("/work/my repo").unwrap();
    assert_eq!(h.call(0).params, json!({ "path": path.to_string_lossy() }));
    assert_eq!(h.call(1).params, json!({ "repoId": "repo-1" }));
    assert_eq!(h.stdout.writes().len(), 1);
    assert!(h.out().ends_with('\n'));
    assert_eq!(parse(&h.out()), status_dto());
    assert_eq!(h.err_text(), "");
    assert_eq!(h.disposed_count(), 1);
}

#[test]
fn relative_paths_are_resolved_against_the_working_directory_the_api_wants_absolute_ones() {
    let cwd = std::env::current_dir().unwrap();
    let h = rig(vec![("status.get", ok(status_dto()))]);
    assert_eq!(h.run(&["open", ".", "status"]), 0);
    assert_eq!(h.call(0).params, json!({ "path": cwd.to_string_lossy() }));
    let sub = rig(vec![("status.get", ok(status_dto()))]);
    sub.run(&["open", "some dir/../other dir", "status"]);
    assert_eq!(
        sub.call(0).params,
        json!({ "path": cwd.join("other dir").to_string_lossy() })
    );
}

#[test]
fn status_as_text() {
    let h = rig(vec![("status.get", ok(status_dto()))]);
    assert_eq!(h.run(&["open", ".", "status"]), 0);
    assert_eq!(h.out(), "## refs/heads/main\n");
}

#[test]
fn refs() {
    let view = json!({
        "head": { "kind": "unborn" },
        "local": [],
        "remotes": [],
        "tags": [],
        "stashes": [],
        "counts": { "local": 0, "remote": 0, "tags": 0, "stashes": 0 },
        "generations": { "refs": 0, "head": 0, "stash": 0 },
    });
    let h = rig(vec![("refs.list", ok(view.clone()))]);
    assert_eq!(h.run(&["open", ".", "refs", "--json"]), 0);
    assert_eq!(parse(&h.out()), view);
}

#[test]
fn a_failing_open_reports_the_error_exits_1_and_does_not_read_or_close_anything_else() {
    let h = rig(vec![(
        "repos.open",
        failure(ErrorCode::NotARepository, "/tmp/x is not a repository"),
    )]);
    assert_eq!(h.run(&["open", "/tmp/x", "status"]), 1);
    assert_eq!(
        h.err_text(),
        "error: NotARepository: /tmp/x is not a repository\n"
    );
    assert_eq!(h.out(), "");
    assert_eq!(h.methods(), ["repos.open"]);
    assert_eq!(h.disposed_count(), 1);
}

#[test]
fn a_failing_view_still_closes_the_repository_and_disposes_the_core() {
    let h = rig(vec![("status.get", failure(ErrorCode::GitFailed, "boom"))]);
    assert_eq!(h.run(&["open", ".", "status", "--json"]), 1);
    assert_eq!(parse(&h.err_text())["error"]["code"], "GitFailed");
    assert_eq!(h.methods(), ["repos.open", "status.get", "repos.close"]);
    assert_eq!(h.disposed_count(), 1);
}

#[test]
fn cancelled_maps_to_130() {
    let h = rig(vec![(
        "status.get",
        failure(ErrorCode::Cancelled, "cancelled"),
    )]);
    assert_eq!(h.run(&["open", ".", "status"]), EXIT_CANCELLED);
}

#[test]
fn a_pre_aborted_signal_exits_130_without_starting_a_core() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let h = rig_with(vec![], move |o| o.cancel = Some(cancel.clone()));
    assert_eq!(h.run(&["open", ".", "status"]), 130);
    assert_eq!(h.created_count(), 0);
}

/// Runs `args` with a token cancelled once `method` was requested (and left unanswered).
fn cancel_during(method: &'static str, args: &[&str]) -> (support::Rig, u8) {
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let h = rig_with(
        vec![("status.get", Answer::Pending), (method, Answer::Pending)],
        move |o| o.cancel = Some(token.clone()),
    );
    let code = run(|spawn: Spawner| {
        let calls = Arc::clone(&h.calls);
        spawn(Box::pin(async move {
            while !lock(&calls).iter().any(|c| c.method == method) {
                smol::Timer::after(Duration::from_millis(1)).await;
            }
            cancel.cancel();
        }));
        let h = &h;
        async move { h.run_on(spawn, args).await }
    });
    (h, code)
}

#[test]
fn the_signal_is_handed_to_every_api_call() {
    // TS compared the signal of each recorded call; here each call is left unanswered and
    // the token is cancelled while it waits: the call ends Cancelled and a `cancel` frame
    // reaches the core.
    for method in ["repos.open", "status.get"] {
        let (h, code) = cancel_during(method, &["open", ".", "status"]);
        assert_eq!(code, EXIT_CANCELLED, "{method}");
        let id = lock(&h.calls)
            .iter()
            .find(|c| c.method == method)
            .unwrap()
            .id
            .clone();
        assert!(lock(&h.cancels).contains(&id), "{method}");
        assert!(h.err_text().starts_with("error: Cancelled: "), "{method}");
        assert_eq!(h.disposed_count(), 1);
    }
}

#[test]
fn a_stub_that_throws_is_reported_as_internal_exit_1_not_as_a_crash() {
    let h = rig(vec![(
        "status.get",
        Answer::Panic("defect https://u:secretpw@h.example".to_owned()),
    )]);
    assert_eq!(h.run(&["open", ".", "status"]), 1);
    assert!(h.err_text().starts_with("error: Internal: "));
    assert!(!h.err_text().contains("secretpw"));
    assert_eq!(h.disposed_count(), 1);
}

// --- open graph -------------------------------------------------------------------------------

fn handle(total: u64) -> Answer {
    ok(json!({
        "id": "g1",
        "repoId": "repo-1",
        "refsGeneration": 0,
        "total": total,
        "complete": true,
        "order": "topo",
        "commitGraph": "absent",
    }))
}

fn rows_window() -> Answer {
    with(|p| {
        let from = p["from"].as_u64().unwrap();
        let to = p["to"].as_u64().unwrap();
        ok(rows_dto(from, to - from))
    })
}

#[test]
fn defaults_to_50_commits() {
    let h = rig(vec![
        ("graph.open", handle(1000)),
        ("graph.rows", rows_window()),
    ]);
    assert_eq!(h.run(&["open", ".", "graph", "--json"]), 0);
    assert_eq!(h.call(1).method, "graph.open");
    assert_eq!(
        h.call(1).params,
        json!({ "repoId": "repo-1", "initialLimit": 50 })
    );
    assert_eq!(h.call(2).method, "graph.rows");
    assert_eq!(
        h.call(2).params,
        json!({ "handle": "g1", "from": 0, "to": 50 })
    );
    let out = parse(&h.out());
    assert_eq!(out["handle"]["id"], "g1");
    let rows = out["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    assert_eq!(rows[49]["subject"], "commit 49");
    let methods = h.methods();
    assert_eq!(methods[methods.len() - 2..], ["graph.close", "repos.close"]);
}

#[test]
fn never_asks_for_more_rows_than_the_handle_has() {
    let h = rig(vec![
        ("graph.open", handle(3)),
        ("graph.rows", rows_window()),
    ]);
    assert_eq!(
        h.run(&["open", ".", "graph", "--json", "--limit", "500"]),
        0
    );
    let windows: Vec<Value> = lock(&h.calls)
        .iter()
        .filter(|c| c.method == "graph.rows")
        .map(|c| c.params.clone())
        .collect();
    assert_eq!(windows, [json!({ "handle": "g1", "from": 0, "to": 3 })]);
}

#[test]
fn reads_in_windows_of_at_most_1000_rows() {
    let h = rig(vec![
        ("graph.open", handle(2500)),
        ("graph.rows", rows_window()),
    ]);
    assert_eq!(
        h.run(&["open", ".", "graph", "--json", "--limit", "2500"]),
        0
    );
    let windows: Vec<(u64, u64)> = lock(&h.calls)
        .iter()
        .filter(|c| c.method == "graph.rows")
        .map(|c| {
            (
                c.params["from"].as_u64().unwrap(),
                c.params["to"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(windows, [(0, 1000), (1000, 2000), (2000, 2500)]);
    assert_eq!(parse(&h.out())["rows"].as_array().unwrap().len(), 2500);
}

#[test]
fn an_empty_repository_prints_an_empty_row_list() {
    let h = rig(vec![("graph.open", handle(0))]);
    assert_eq!(h.run(&["open", ".", "graph", "--json"]), 0);
    assert_eq!(parse(&h.out())["rows"], json!([]));
    assert!(!h.methods().iter().any(|m| m == "graph.rows"));
}

#[test]
fn order_is_passed_on() {
    let h = rig(vec![("graph.open", handle(0))]);
    h.run(&["open", ".", "graph", "--order", "date"]);
    assert_eq!(h.call(1).params["order"], "date");
}

#[test]
fn text_output_has_one_line_per_commit() {
    let h = rig(vec![
        ("graph.open", handle(2)),
        ("graph.rows", ok(rows_dto(0, 2))),
    ]);
    assert_eq!(h.run(&["open", ".", "graph", "--limit", "2"]), 0);
    assert_eq!(h.out().trim_end().split('\n').count(), 2);
    assert!(h.out().contains("commit 1"));
}

/// Rust addition: the wire field is a u32, so a `--limit` above `u32::MAX` (the option takes
/// up to `Number.MAX_SAFE_INTEGER`, as in TS) goes out as `u32::MAX` for the server to refuse
/// as `InvalidArgument` (`error.api.invalidParams`, above its 10,000,000 cap), as TS refused
/// the value itself; it is not an `Internal` error of the CLI.
#[test]
fn a_limit_above_u32_max_is_sent_as_u32_max_and_the_server_refusal_is_reported() {
    for limit in ["5000000000", "9007199254740991"] {
        let h = rig(vec![(
            "graph.open",
            failure(ErrorCode::InvalidArgument, "Invalid parameters"),
        )]);
        assert_eq!(h.run(&["open", ".", "graph", "--limit", limit]), 1);
        assert_eq!(h.call(1).method, "graph.open");
        assert_eq!(
            h.call(1).params,
            json!({ "repoId": "repo-1", "initialLimit": u32::MAX })
        );
        assert!(
            h.err_text().starts_with("error: InvalidArgument: "),
            "{}",
            h.err_text()
        );
        assert_eq!(h.methods().last().unwrap(), "repos.close");
    }
}

#[test]
fn a_failing_rows_window_stops_reports_and_still_closes_the_repository() {
    let h = rig(vec![
        ("graph.open", handle(5)),
        ("graph.rows", failure(ErrorCode::GitFailed, "rows broke")),
    ]);
    assert_eq!(h.run(&["open", ".", "graph"]), 1);
    assert!(h.err_text().contains("rows broke"));
    assert_eq!(h.methods().last().unwrap(), "repos.close");
}

// --- open diff, history, details --------------------------------------------------------------

fn diff() -> Answer {
    ok(json!({ "files": [], "truncated": false }))
}

#[test]
fn diff_defaults_to_the_worktree() {
    let h = rig(vec![("diff.summary", diff())]);
    assert_eq!(h.run(&["open", ".", "diff", "--json"]), 0);
    assert_eq!(h.call(1).method, "diff.summary");
    assert_eq!(h.call(1).params["spec"], json!({ "kind": "worktree" }));
}

#[test]
fn diff_spec_s() {
    for spec in ["worktree", "index", "head"] {
        let h = rig(vec![("diff.summary", diff())]);
        h.run(&["open", ".", "diff", "--spec", spec]);
        assert_eq!(h.call(1).params["spec"], json!({ "kind": spec }));
    }
}

/// A `commits.search` page holding the one commit `oid`.
fn found(oid: &str) -> Answer {
    let sig = json!({ "name": "n", "email": "e", "time": 0, "offsetMinutes": 0 });
    ok(json!({ "items": [{ "oid": oid, "parents": [], "author": sig, "subject": "s" }] }))
}

#[test]
fn diff_commit_resolves_the_revision_then_compares_it_with_its_parent() {
    let full = "a".repeat(40);
    let h = rig(vec![
        ("commits.search", found(&full)),
        ("diff.summary", diff()),
    ]);
    assert_eq!(h.run(&["open", ".", "diff", "--commit", "HEAD~1"]), 0);
    assert_eq!(
        h.methods(),
        [
            "repos.open",
            "commits.search",
            "diff.summary",
            "repos.close"
        ]
    );
    assert_eq!(
        h.call(1).params,
        json!({ "repoId": "repo-1", "query": { "refs": ["HEAD~1"] }, "limit": 1 })
    );
    assert_eq!(
        h.call(2).params["spec"],
        json!({ "kind": "commit", "oid": full })
    );
}

#[test]
fn a_commit_that_starts_with_a_dash_or_names_a_set_is_refused_before_any_git_call() {
    for rev in [
        "--output=x",
        "-1",
        "a..b",
        "a...b",
        "^a",
        "a^@",
        "a^!",
        "a^-",
        "a^-2",
    ] {
        for view in ["diff", "details"] {
            let h = rig(vec![]);
            let arg = format!("--commit={rev}");
            assert_eq!(h.run(&["open", ".", view, &arg]), 1, "{view} {rev}");
            assert_eq!(h.methods(), ["repos.open", "repos.close"], "{view} {rev}");
            assert_eq!(
                h.err_text(),
                format!("error: InvalidArgument: Not a single commit: {rev}\n")
            );
        }
    }
}

#[test]
fn a_revision_whose_walk_is_empty_is_not_found() {
    let h = rig(vec![("commits.search", ok(json!({ "items": [] })))]);
    assert_eq!(h.run(&["open", ".", "details", "--commit", "x"]), 1);
    assert_eq!(
        h.err_text(),
        "error: NotFound: The revision x names no commit.\n"
    );
}

fn file_diff(path: &str, hunks: &Value) -> Value {
    json!({
        "path": path,
        "status": "M",
        "binary": false,
        "hunks": hunks,
        "eol": "lf",
        "truncated": false,
        "noNewlineAtEof": { "old": false, "new": false },
    })
}

#[test]
fn diff_file_prints_that_file() {
    let file = file_diff(
        "a b.txt",
        &json!([{
            "header": { "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1, "section": "fn" },
            "lines": [
                { "kind": "del", "text": "old" },
                { "kind": "add", "text": "new" },
                { "kind": "context", "text": "same" },
            ],
        }]),
    );
    let h = rig(vec![("diff.file", ok(file))]);
    assert_eq!(h.run(&["open", ".", "diff", "--file", "a b.txt"]), 0);
    assert_eq!(h.call(1).method, "diff.file");
    assert_eq!(h.call(1).params["path"], "a b.txt");
    assert_eq!(h.call(1).params["spec"], json!({ "kind": "worktree" }));
    assert_eq!(h.out(), "@@ -1,1 +1,1 @@ fn\n-old\n+new\n same\n");
}

#[test]
fn diff_file_with_no_hunks_says_so() {
    let h = rig(vec![("diff.file", ok(file_diff("x", &json!([]))))]);
    h.run(&["open", ".", "diff", "--file", "x"]);
    assert_eq!(h.out(), "(no textual changes)\n");
}

#[test]
fn history_needs_a_file_paths_with_spaces_and_unicode_pass_through_limit_is_capped() {
    let h = rig(vec![("history.file", ok(json!({ "items": [] })))]);
    assert_eq!(
        h.run(&[
            "open",
            ".",
            "history",
            "--file",
            "dir with space/ñ ü.txt",
            "--limit",
            "5000",
        ]),
        0
    );
    assert_eq!(h.call(1).method, "history.file");
    assert_eq!(h.call(1).params["path"], "dir with space/ñ ü.txt");
    assert_eq!(h.call(1).params["limit"], 1000);
    assert_eq!(h.out(), "(no history)\n");
}

#[test]
fn history_without_limit_sends_none() {
    let h = rig(vec![("history.file", ok(json!({ "items": [] })))]);
    h.run(&["open", ".", "history", "--file", "a"]);
    assert_eq!(h.call(1).params, json!({ "repoId": "repo-1", "path": "a" }));
}

fn details() -> Answer {
    let sig = json!({ "name": "n", "email": "e", "time": 0, "offsetMinutes": 0 });
    ok(json!({
        "commit": {
            "oid": "a".repeat(40),
            "tree": "b".repeat(40),
            "parents": [],
            "author": sig,
            "committer": sig,
            "subject": "s",
            "body": "",
        },
        "parents": [],
        "refs": [],
        "files": { "files": [], "truncated": false },
        "trailers": [],
        "coAuthors": [],
    }))
}

#[test]
fn details_defaults_to_head_read_from_the_status() {
    let h = rig(vec![
        ("status.get", ok(status_dto())),
        ("commit.details", details()),
    ]);
    assert_eq!(h.run(&["open", ".", "details"]), 0);
    assert_eq!(
        h.methods(),
        ["repos.open", "status.get", "commit.details", "repos.close"]
    );
    assert_eq!(
        h.call(2).params,
        json!({ "repoId": "repo-1", "oid": "a".repeat(40) })
    );
    assert!(h.out().contains(&format!("commit {}", "a".repeat(40))));
}

#[test]
fn details_commit_resolves_the_revision_instead_of_reading_the_status() {
    let full = "c".repeat(40);
    let h = rig(vec![
        ("commits.search", found(&full)),
        ("commit.details", details()),
    ]);
    assert_eq!(h.run(&["open", ".", "details", "--commit", "cafe"]), 0);
    assert_eq!(
        h.methods(),
        [
            "repos.open",
            "commits.search",
            "commit.details",
            "repos.close"
        ]
    );
    assert_eq!(h.call(1).params["query"]["refs"], json!(["cafe"]));
    assert_eq!(h.call(2).params["oid"], full);
}

#[test]
fn details_of_an_unborn_branch_not_found_exit_1() {
    let mut unborn = status_dto();
    unborn["head"] = json!({ "kind": "unborn" });
    let h = rig(vec![("status.get", ok(unborn))]);
    assert_eq!(h.run(&["open", ".", "details"]), 1);
    assert_eq!(
        h.err_text(),
        "error: NotFound: The repository has no commits yet.\n"
    );
}

#[test]
fn details_whose_status_call_fails_reports_that_error() {
    let h = rig(vec![(
        "status.get",
        failure(ErrorCode::GitFailed, "no status"),
    )]);
    assert_eq!(h.run(&["open", ".", "details"]), 1);
    assert!(h.err_text().contains("no status"));
}

// --- serve ------------------------------------------------------------------------------------

/// A stand-in for a started worker (`serve` reads only version, protocol, `exited` and
/// `close`).
struct StubWorker {
    closes: Arc<AtomicUsize>,
    exited: Receiver<i32>,
}

impl ServedWorker for StubWorker {
    fn version(&self) -> &'static str {
        "9.9.9"
    }

    fn protocol(&self) -> u32 {
        3
    }

    fn exited(&self) -> BoxFuture<'_, i32> {
        Box::pin(async move {
            match self.exited.recv().await {
                Ok(code) => code,
                Err(_) => std::future::pending().await,
            }
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(()))
    }
}

/// A stub start: records the options, answers a [`StubWorker`] whose exit comes through
/// `exited`.
struct StubStart {
    started: Arc<Mutex<Vec<CoreWorkerOptions>>>,
    closes: Arc<AtomicUsize>,
    exit_tx: Sender<i32>,
    exit_rx: Receiver<i32>,
}

impl StubStart {
    fn new() -> Self {
        let (exit_tx, exit_rx) = smol::channel::unbounded();
        Self {
            started: Arc::default(),
            closes: Arc::default(),
            exit_tx,
            exit_rx,
        }
    }

    fn install(&self, o: &mut RunCliOptions) {
        let started = Arc::clone(&self.started);
        let closes = Arc::clone(&self.closes);
        let exited = self.exit_rx.clone();
        o.start_worker = Some(Arc::new(move |options, _spawn| {
            lock(&started).push(options);
            let worker: Box<dyn ServedWorker> = Box::new(StubWorker {
                closes: Arc::clone(&closes),
                exited: exited.clone(),
            });
            Box::pin(std::future::ready(Ok(worker)))
        }));
    }
}

fn stub_rig(stub: &Arc<StubStart>, cancel: Option<CancellationToken>) -> support::Rig {
    let s = Arc::clone(stub);
    rig_with(vec![], move |o| {
        s.install(o);
        o.cancel.clone_from(&cancel);
    })
}

#[test]
fn once_prints_one_ready_line_and_shuts_the_worker_down() {
    let stub = Arc::new(StubStart::new());
    let h = stub_rig(&stub, None);
    assert_eq!(
        h.run(&["--git", "/g/git", "serve", "--message-port", "--once"]),
        0
    );
    assert_eq!(
        parse(&h.out()),
        json!({ "serving": "message-port", "version": "9.9.9", "protocol": 3 })
    );
    assert_eq!(h.stdout.writes().len(), 1);
    assert_eq!(stub.closes.load(Ordering::SeqCst), 1);
    assert_eq!(
        lock(&stub.started)[0].core.git_path.as_deref(),
        Some("/g/git")
    );
}

#[test]
fn forwards_the_worker_options_of_the_caller() {
    let stub = Arc::new(StubStart::new());
    let s = Arc::clone(&stub);
    let h = rig_with(vec![], move |o| {
        s.install(o);
        o.worker = WorkerSettings {
            exit_timeout: Some(Duration::from_millis(1234)),
            helpers: Some(2),
        };
    });
    h.run(&["serve", "--message-port", "--once"]);
    let started = lock(&stub.started);
    assert_eq!(started[0].exit_timeout, Some(Duration::from_millis(1234)));
    assert_eq!(started[0].helpers, Some(2));
}

/// Rust addition: the worker's core gets the caller's askpass executable in helper mode too.
#[test]
fn forwards_the_askpass_helper_to_the_worker_core() {
    let stub = Arc::new(StubStart::new());
    let s = Arc::clone(&stub);
    let h = rig_with(vec![], move |o| {
        s.install(o);
        o.askpass_helper = Some(PathBuf::from("/opt/gitaverse/gitaverse-core"));
    });
    assert_eq!(h.run(&["serve", "--message-port", "--once"]), 0);
    let started = lock(&stub.started);
    let core = &started[0].core;
    assert_eq!(
        core.askpass_helper.as_deref(),
        Some(std::path::Path::new("/opt/gitaverse/gitaverse-core"))
    );
    let spawn: Spawner = Arc::new(|_| {});
    let options = core.core_options(spawn);
    assert_eq!(
        options.askpass_helper.as_deref(),
        Some(std::path::Path::new("/opt/gitaverse/gitaverse-core"))
    );
    assert_eq!(options.askpass_helper_args, [ASKPASS_HELPER_ARG]);
}

/// Runs `serve` until `act` (called once the ready line is out) ends it.
fn serving(h: &support::Rig, act: impl FnOnce() + Send + 'static) -> u8 {
    run(|spawn: Spawner| {
        let stdout = Arc::clone(&h.stdout);
        spawn(Box::pin(async move {
            while stdout.writes().is_empty() {
                smol::Timer::after(Duration::from_millis(1)).await;
            }
            act();
        }));
        async move { h.run_on(spawn, &["serve", "--message-port"]).await }
    })
}

#[test]
fn without_once_it_serves_until_aborted_then_closes_and_exits_130() {
    let stub = Arc::new(StubStart::new());
    let cancel = CancellationToken::new();
    let h = stub_rig(&stub, Some(cancel.clone()));
    let closes = Arc::clone(&stub.closes);
    let code = serving(&h, move || {
        assert_eq!(closes.load(Ordering::SeqCst), 0);
        cancel.cancel();
    });
    assert_eq!(code, 130);
    assert_eq!(stub.closes.load(Ordering::SeqCst), 1);
}

#[test]
fn a_worker_that_dies_while_serving_json_error_on_stderr_exit_1_not_130() {
    let stub = Arc::new(StubStart::new());
    let h = stub_rig(&stub, Some(CancellationToken::new()));
    let died = stub.exit_tx.clone();
    let code = serving(&h, move || {
        died.try_send(7).unwrap();
    });
    assert_eq!(code, 1);
    assert_eq!(stub.closes.load(Ordering::SeqCst), 1);
    let e = parse(&h.err_text());
    assert_eq!(e["error"]["code"], "Internal");
    assert_eq!(e["error"]["message"]["params"]["exitCode"], 7);
}

#[test]
fn once_ignores_a_worker_that_exits_during_the_shutdown() {
    let stub = Arc::new(StubStart::new());
    stub.exit_tx.try_send(0).unwrap();
    let h = stub_rig(&stub, None);
    assert_eq!(h.run(&["serve", "--message-port", "--once"]), 0);
    assert_eq!(h.err_text(), "");
}

#[test]
fn a_worker_that_cannot_start_json_error_on_stderr_exit_1() {
    let h = rig_with(vec![], |o| {
        o.start_worker = Some(Arc::new(|_, _| {
            Box::pin(std::future::ready(Err(error(
                ErrorCode::GitNotFound,
                "no git",
            ))))
        }));
    });
    assert_eq!(h.run(&["serve", "--message-port", "--once"]), 1);
    assert_eq!(parse(&h.err_text())["error"]["code"], "GitNotFound");
    assert_eq!(h.out(), "");
}

#[test]
fn must_err_helper_is_exercised_for_type_narrowing() {
    let e = gitaverse_host::test_support::must_err::<(), _>(Err(
        gitaverse_kernel::AppError::cancelled(),
    ));
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

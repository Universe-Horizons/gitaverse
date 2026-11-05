//! Port of `cli/run.int.test.ts`: the developer CLI against real repositories, in process
//! through `run_cli`, and as a real process (the `gitaverse-core` binary) for exit codes,
//! streams and signals; plus `start_core_worker` (the TS worker thread is a thread with its own
//! executor over the channel transport). Every test runs real git.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git tests: assertions"
)]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::dto::{GraphRowDto, graph_rows_from_dto};
use gitaverse_api::methods::{AppVersion, GraphOpen, GraphRows, ReposOpen, StatusGet};
use gitaverse_api::{
    ApiCallOptions, AppDoctorResult, CommitDetailsDto, DiffDto, FileDiffDto, GraphHandleDto,
    GraphOpenParams, GraphRowsParams, HistoryFileResult, NoParams, RefsViewDto, RepoIdParams,
    ReposOpenParams, Spawner, StatusDto,
};
use gitaverse_cli::{
    CliIo, CoreWorkerOptions, EXIT_USAGE, RunCliOptions, ServedWorker as _, TextSink,
    WorkerCoreOptions, WorkerReport, WorkerStart, run_cli, start_core_worker,
};
use gitaverse_git_fixtures::{CommitOptions, Repo, RepoFixture, ScenarioName};
use gitaverse_host::test_support::{git_path_of, isolated_os_env};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::Value;
use support::{Capture, run};
use tempfile::TempDir;

fn data_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("ga-cli-data-")
        .tempdir()
        .unwrap()
}

fn plain_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("ga-plain-")
        .tempdir()
        .unwrap()
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// What one run printed.
struct Output {
    code: u8,
    stdout: String,
    stderr: String,
}

/// `run_cli` in process with the isolated environment (TS `cli`).
fn cli(iso: &IsolatedGitEnv, args: &[&str]) -> Output {
    let stdout = Arc::new(Capture::default());
    let stderr = Arc::new(Capture::default());
    let io = CliIo {
        stdout: Arc::clone(&stdout) as Arc<dyn TextSink>,
        stderr: Arc::clone(&stderr) as Arc<dyn TextSink>,
    };
    let code = run(|spawn| async move {
        let mut options = RunCliOptions::new(spawn);
        options.env = Some(isolated_os_env(iso.env(), iso.home()));
        run_cli(args.iter().copied(), &io, options).await
    });
    Output {
        code,
        stdout: stdout.text(),
        stderr: stderr.text(),
    }
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> T {
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("does not decode ({e}): {text}"))
}

fn basic(iso: &IsolatedGitEnv) -> Repo {
    ScenarioName::Basic
        .apply(RepoFixture::in_env(iso))
        .build()
        .unwrap()
}

// --- run_cli in process -------------------------------------------------------------------------

#[test]
fn doctor_json_git_path_version_capabilities_scheduler_defaults_watcher_backend() {
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let r = cli(
        &iso,
        &["--app-data", &text(data.path()), "doctor", "--json"],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stderr, "");
    let parsed: AppDoctorResult = parse(&r.stdout);
    let by_id = |id: &str| {
        parsed
            .checks
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.details.clone())
            .map_or(Value::Null, Value::Object)
    };
    let git = by_id("git");
    assert!(git["version"].as_str().unwrap().starts_with("2."));
    assert!(git["capabilities"]["aheadBehindFormat"].is_boolean());
    let exe = git["executable"].as_str().unwrap();
    assert!(exe.ends_with("git") || exe.ends_with("git.exe"), "{exe}");
    let scheduler = by_id("scheduler");
    assert!(scheduler["maxConcurrent"].is_number());
    assert!(scheduler["reservedInteractive"].is_number());
    assert!(["parcel", "fs"].contains(&by_id("watcher")["backend"].as_str().unwrap()));
    assert!(parsed.checks.iter().all(|c| c.ok));
}

#[test]
fn doctor_as_text_prints_one_line_per_check() {
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let r = cli(&iso, &["--app-data", &text(data.path()), "doctor"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let first = r.stdout.lines().next().unwrap();
    assert!(first.starts_with("gitaverse-core ") && first.contains(" (protocol "));
    for id in ["git", "scheduler", "watcher", "platform", "appData"] {
        assert!(
            r.stdout.contains(&format!("ok   {id}")),
            "{id}: {}",
            r.stdout
        );
    }
}

#[test]
fn open_path_status_json_is_schema_valid() {
    let iso = IsolatedGitEnv::new();
    let repo = ScenarioName::Basic
        .apply(RepoFixture::in_env(&iso))
        .commit(
            "u",
            CommitOptions::with_files([("dir with space/ñ ü.txt", "x\n")]),
        )
        .build()
        .unwrap();
    repo.write_file("dir with space/ñ ü.txt", "changed\n")
        .unwrap();
    repo.write_file("new file.txt", "n\n").unwrap();
    let data = data_dir();
    let r = cli(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "open",
            &text(repo.path()),
            "status",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stderr, "");
    let status: StatusDto = parse(&r.stdout);
    let mut paths: Vec<&str> = status.entries.iter().map(|e| e.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["dir with space/ñ ü.txt", "new file.txt"]);
    let json: Value = parse(&r.stdout);
    assert_eq!(json["head"]["kind"], "branch");
    assert_eq!(json["head"]["ref"], "refs/heads/main");
}

#[derive(serde::Deserialize)]
struct GraphOutput {
    handle: GraphHandleDto,
    rows: Vec<GraphRowDto>,
}

#[test]
fn open_path_graph_json_limit_50_is_schema_valid_and_bounded() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    let r = cli(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "open",
            &text(repo.path()),
            "graph",
            "--json",
            "--limit",
            "50",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out: GraphOutput = parse(&r.stdout);
    assert!(!out.rows.is_empty());
    assert!(out.rows.len() <= 50);
    assert!(out.rows.len() as u64 <= out.handle.total);
    assert!(out.rows.iter().any(|x| x.oid == repo.oid("c")));
    for row in &out.rows {
        assert_eq!(row.oid.len(), 40);
        assert!(row.oid.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

#[test]
fn limit_really_limits() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    let r = cli(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "open",
            &text(repo.path()),
            "graph",
            "--json",
            "--limit",
            "2",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out: GraphOutput = parse(&r.stdout);
    assert!(out.rows.len() <= 2);
}

/// Rust addition: a `--limit` above `u32::MAX` is refused by the server as TS refused it
/// (`InvalidArgument` `error.api.invalidParams` on `initialLimit`, `too_big`), not as an
/// `Internal` error of the CLI.
#[test]
fn a_limit_above_u32_max_is_invalid_params_as_in_ts() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    for limit in ["5000000000", "9007199254740991"] {
        let r = cli(
            &iso,
            &[
                "--app-data",
                &text(data.path()),
                "open",
                &text(repo.path()),
                "graph",
                "--json",
                "--limit",
                limit,
            ],
        );
        assert_eq!(r.code, 1, "{}", r.stderr);
        assert_eq!(r.stdout, "");
        let e: Value = parse(&r.stderr);
        assert_eq!(e["error"]["code"], "InvalidArgument", "{}", r.stderr);
        assert_eq!(e["error"]["message"]["key"], "error.api.invalidParams");
        assert_eq!(
            e["error"]["details"]["fields"],
            serde_json::json!(["initialLimit"])
        );
        assert_eq!(e["error"]["details"]["issues"][0]["code"], "too_big");
        let plain = cli(
            &iso,
            &[
                "--app-data",
                &text(data.path()),
                "open",
                &text(repo.path()),
                "graph",
                "--limit",
                limit,
            ],
        );
        assert_eq!(plain.code, 1);
        assert_eq!(
            plain.stderr,
            "error: InvalidArgument: Invalid parameters for graph.open: initialLimit.\n"
        );
    }
}

#[test]
fn refs_diff_history_and_details_views_are_schema_valid() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    let (d, p) = (text(data.path()), text(repo.path()));
    let base = ["--app-data", d.as_str(), "open", p.as_str()];
    let with = |rest: &[&str]| {
        let args: Vec<&str> = base.iter().chain(rest).copied().collect();
        cli(&iso, &args)
    };
    let refs = with(&["refs", "--json"]);
    assert_eq!(refs.code, 0, "{}", refs.stderr);
    let view: RefsViewDto = parse(&refs.stdout);
    let names: Vec<&str> = view.local.iter().map(|x| x.name.as_str()).collect();
    assert!(names.contains(&"refs/heads/main") && names.contains(&"refs/heads/feature"));

    let c = repo.oid("c").to_owned();
    let diff = with(&["diff", "--commit", &c, "--json"]);
    assert_eq!(diff.code, 0, "{}", diff.stderr);
    let parsed_diff: DiffDto = parse(&diff.stdout);
    assert!(!parsed_diff.files.is_empty());
    let first_path = parsed_diff.files[0].path.clone();
    let file_diff = with(&["diff", "--commit", &c, "--file", &first_path, "--json"]);
    assert_eq!(file_diff.code, 0, "{}", file_diff.stderr);
    let _: FileDiffDto = parse(&file_diff.stdout);

    let history = with(&["history", "--file", "README.md", "--json"]);
    assert_eq!(history.code, 0, "{}", history.stderr);
    let entries: HistoryFileResult = parse(&history.stdout);
    assert!(!entries.items.is_empty());

    let details = with(&["details", "--json"]);
    assert_eq!(details.code, 0, "{}", details.stderr);
    let d: CommitDetailsDto = parse(&details.stdout);
    assert_eq!(d.commit.oid, c);
    let a = repo.oid("a").to_owned();
    let by_oid = with(&["details", "--commit", &a, "--json"]);
    let d: CommitDetailsDto = parse(&by_oid.stdout);
    assert_eq!(d.commit.oid, a);
}

#[test]
fn commit_takes_any_revision_for_diff_and_details_and_an_unknown_one_is_a_clear_error() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    let (d, p) = (text(data.path()), text(repo.path()));
    let base = ["--app-data", d.as_str(), "open", p.as_str()];
    let with = |rest: &[&str]| {
        let args: Vec<&str> = base.iter().chain(rest).copied().collect();
        cli(&iso, &args)
    };
    // HEAD is `c` on `main`; its parent `b` is `feature`.
    let (c, b) = (repo.oid("c").to_owned(), repo.oid("b").to_owned());
    let by_full = with(&["diff", "--commit", &c, "--json"]);
    assert_eq!(by_full.code, 0, "{}", by_full.stderr);
    for (rev, oid) in [
        ("HEAD", &c),
        (&c[..7], &c),
        ("main", &c),
        ("feature", &b),
        ("HEAD~1", &b),
    ] {
        let details = with(&["details", "--commit", rev, "--json"]);
        assert_eq!(details.code, 0, "details {rev}: {}", details.stderr);
        let parsed: CommitDetailsDto = parse(&details.stdout);
        assert_eq!(&parsed.commit.oid, oid, "details {rev}");
        let diff = with(&["diff", "--commit", rev, "--json"]);
        assert_eq!(diff.code, 0, "diff {rev}: {}", diff.stderr);
        let expected = with(&["diff", "--commit", oid, "--json"]);
        assert_eq!(diff.stdout, expected.stdout, "diff {rev}");
    }
    assert_eq!(
        with(&["diff", "--commit", "HEAD"]).stdout,
        with(&["diff", "--commit", &c]).stdout
    );

    for view in ["diff", "details"] {
        let unknown = with(&[view, "--commit", "no-such-rev"]);
        assert_eq!(unknown.code, 1, "{view}");
        assert!(
            unknown
                .stderr
                .starts_with("error: UnknownRevision: The revision does not exist."),
            "{view}: {}",
            unknown.stderr
        );
        assert!(unknown.stderr.contains("no-such-rev"), "{view}");
        let dashed = with(&[view, "--commit=--output=x"]);
        assert_eq!(dashed.code, 1, "{view}");
        assert_eq!(
            dashed.stderr,
            "error: InvalidArgument: Not a single commit: --output=x\n"
        );
    }
}

#[test]
fn text_output_of_every_view_is_non_empty_and_free_of_json() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    repo.write_file("README.md", "edited\n").unwrap();
    let data = data_dir();
    let (d, p) = (text(data.path()), text(repo.path()));
    for view in [
        &["graph"][..],
        &["refs"],
        &["status"],
        &["diff"],
        &["history", "--file", "README.md"],
        &["details"],
    ] {
        let args: Vec<&str> = ["--app-data", d.as_str(), "open", p.as_str()]
            .into_iter()
            .chain(view.iter().copied())
            .collect();
        let r = cli(&iso, &args);
        assert_eq!(r.code, 0, "{}: {}", view.join(" "), r.stderr);
        assert!(!r.stdout.is_empty(), "{}", view.join(" "));
        assert!(!r.stdout.starts_with('{'), "{}", view.join(" "));
    }
}

#[test]
fn works_with_a_repository_path_with_spaces_unicode_and_crlf_content() {
    let iso = IsolatedGitEnv::new();
    let repo = ScenarioName::UnicodePaths
        .apply(RepoFixture::in_env(&iso))
        .build()
        .unwrap();
    let data = data_dir();
    let r = cli(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "open",
            &text(repo.path()),
            "status",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let _: StatusDto = parse(&r.stdout);
    let crlf = ScenarioName::Crlf
        .apply(RepoFixture::in_env(&iso))
        .build()
        .unwrap();
    let data = data_dir();
    let g = cli(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "open",
            &text(crlf.path()),
            "graph",
            "--json",
        ],
    );
    assert_eq!(g.code, 0, "{}", g.stderr);
}

#[test]
fn an_empty_repository_graph_and_status_work_details_says_there_are_no_commits() {
    let iso = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&iso).build().unwrap();
    let data = data_dir();
    let (d, p) = (text(data.path()), text(repo.path()));
    let status = cli(&iso, &["--app-data", &d, "open", &p, "status"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    assert!(status.stdout.contains("no commits yet"));
    let graph = cli(&iso, &["--app-data", &d, "open", &p, "graph", "--json"]);
    assert_eq!(graph.code, 0, "{}", graph.stderr);
    let details = cli(&iso, &["--app-data", &d, "open", &p, "details"]);
    assert_eq!(details.code, 1);
    assert!(details.stderr.contains("NotFound"));
}

#[test]
fn errors_not_a_repository_missing_path_wrong_git() {
    let iso = IsolatedGitEnv::new();
    let plain = plain_dir();
    let data = data_dir();
    let d = text(data.path());
    let not_repo = cli(
        &iso,
        &["--app-data", &d, "open", &text(plain.path()), "status"],
    );
    assert_eq!(not_repo.code, 1);
    assert_eq!(not_repo.stdout, "");
    assert!(
        not_repo.stderr.starts_with("error: NotARepository: "),
        "{}",
        not_repo.stderr
    );
    let missing = cli(
        &iso,
        &[
            "--app-data",
            &d,
            "open",
            &text(&plain.path().join("nope")),
            "status",
            "--json",
        ],
    );
    assert_eq!(missing.code, 1);
    let e: Value = parse(&missing.stderr);
    assert_eq!(e["error"]["code"], "NotFound");
    let wrong_git = cli(
        &iso,
        &[
            "--app-data",
            &d,
            "--git",
            &text(&plain.path().join("no-git")),
            "doctor",
        ],
    );
    assert_eq!(wrong_git.code, 1);
    assert!(
        wrong_git.stderr.starts_with("error: GitNotFound: "),
        "{}",
        wrong_git.stderr
    );
}

#[test]
fn usage_errors_exit_2() {
    let iso = IsolatedGitEnv::new();
    let r = cli(&iso, &["open", "."]);
    assert_eq!(r.code, EXIT_USAGE);
    assert!(r.stderr.contains("missing required argument 'view'"));
}

// --- gitaverse-core as a process (CLI smoke) ------------------------------------------------------

/// The repository root (the TS tests ran the binary from it).
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

fn command(iso: &IsolatedGitEnv, args: &[&str], cwd: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gitaverse-core"));
    c.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(iso.env())
        .stdin(Stdio::null());
    c
}

/// Runs the binary to its end (TS `runBin` awaited).
fn run_bin(iso: &IsolatedGitEnv, args: &[&str], cwd: &Path) -> (i32, String, String) {
    let out = command(iso, args, cwd).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Kills the child when dropped (TS `cleanup` with `SIGKILL`).
#[cfg(unix)]
struct Killed(std::process::Child);

#[cfg(unix)]
impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn doctor() {
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let (code, stdout, stderr) = run_bin(
        &iso,
        &["--app-data", &text(data.path()), "doctor", "--json"],
        &root(),
    );
    assert_eq!(code, 0, "{stderr}");
    let parsed: AppDoctorResult = parse(&stdout);
    assert_eq!(parsed.checks.len(), 5);
}

#[test]
fn open_status_json_and_open_graph_json_limit_50_from_inside_the_repository() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    let d = text(data.path());
    let (code, stdout, stderr) = run_bin(
        &iso,
        &["--app-data", &d, "open", ".", "status", "--json"],
        repo.path(),
    );
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr, "");
    let _: StatusDto = parse(&stdout);
    let (code, stdout, stderr) = run_bin(
        &iso,
        &[
            "--app-data",
            &d,
            "open",
            ".",
            "graph",
            "--json",
            "--limit",
            "50",
        ],
        repo.path(),
    );
    assert_eq!(code, 0, "{stderr}");
    let out: GraphOutput = parse(&stdout);
    assert!(!out.rows.is_empty());
    assert!(out.rows.len() <= 50);
}

#[test]
fn exit_codes_1_for_a_failure_with_a_redacted_message_on_stderr_2_for_usage() {
    let iso = IsolatedGitEnv::new();
    let plain = plain_dir();
    let data = data_dir();
    let (code, stdout, stderr) = run_bin(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "open",
            &text(plain.path()),
            "status",
        ],
        &root(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(stderr.starts_with("error: NotARepository: "), "{stderr}");
    let (code, _, _) = run_bin(&iso, &["open"], &root());
    assert_eq!(code, 2);
    let (code, stdout, _) = run_bin(&iso, &["--help"], &root());
    assert_eq!(code, 0);
    assert!(stdout.contains("gitaverse-core"));
}

#[test]
fn serve_message_port_once_starts_the_worker_reports_and_exits_0() {
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let (code, stdout, stderr) = run_bin(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "serve",
            "--message-port",
            "--once",
        ],
        &root(),
    );
    assert_eq!(code, 0, "{stderr}");
    let line: Value = parse(&stdout);
    assert_eq!(line["serving"], "message-port");
    assert_eq!(line["protocol"], 1);
}

#[cfg(unix)]
#[test]
fn sigint_stops_a_serving_process_with_130_after_shutting_the_worker_down() {
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::time::Instant;

    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let mut child = Killed(
        command(
            &iso,
            &["--app-data", &text(data.path()), "serve", "--message-port"],
            &root(),
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap(),
    );
    let mut stdout = BufReader::new(child.0.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert!(line.contains("serving"), "{line}");
    let pid = child.0.id().to_string();
    let killed = Command::new("kill").args(["-INT", &pid]).status().unwrap();
    assert!(killed.success());
    let deadline = Instant::now() + Duration::from_secs(40);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the process did not stop");
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    let _ = child.0.stderr.take().unwrap().read_to_string(&mut stderr);
    assert_eq!(status.code(), Some(130), "{stderr}");
}

#[test]
fn serve_with_a_git_that_does_not_exist_fails_with_the_worker_error() {
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let (code, _, stderr) = run_bin(
        &iso,
        &[
            "--app-data",
            &text(data.path()),
            "--git",
            "/definitely/not/git",
            "serve",
            "--message-port",
            "--once",
        ],
        &root(),
    );
    assert_eq!(code, 1);
    let last: Value = parse(stderr.trim().lines().last().unwrap_or(""));
    assert_eq!(last["error"]["code"], "GitNotFound");
}

#[test]
fn gitaverse_log_of_the_process_environment_turns_logs_on() {
    // The process-environment half of `run.test.ts` › "the default log level is error, unless
    // GITAVERSE_LOG is set in the environment used" (TS `vi.stubEnv`): without the variable the
    // CLI is quiet, with it the core logs on stderr.
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    let d = text(data.path());
    let (code, _, quiet) = run_bin(&iso, &["--app-data", &d, "doctor"], &root());
    assert_eq!(code, 0, "{quiet}");
    assert_eq!(quiet, "");
    let mut loud = command(&iso, &["--app-data", &d, "doctor"], &root());
    loud.env("GITAVERSE_LOG", "debug");
    let out = loud.output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        !out.stderr.is_empty(),
        "GITAVERSE_LOG=debug should log on stderr"
    );
}

// --- start_core_worker ----------------------------------------------------------------------------

fn worker_core(iso: &IsolatedGitEnv, data: &TempDir) -> WorkerCoreOptions {
    WorkerCoreOptions {
        git_path: git_path_of(iso.git_program()),
        app_data_dir: Some(data.path().to_path_buf()),
        log_level: None,
        env: Some(isolated_os_env(iso.env(), iso.home())),
        askpass_helper: None,
    }
}

fn opts() -> ApiCallOptions {
    ApiCallOptions::default()
}

#[test]
fn an_api_client_over_the_channel_transport_drives_the_core_in_the_worker() {
    let iso = IsolatedGitEnv::new();
    let repo = basic(&iso);
    let data = data_dir();
    run(|spawn: Spawner| async move {
        let options = CoreWorkerOptions {
            core: worker_core(&iso, &data),
            ..CoreWorkerOptions::default()
        };
        let w = start_core_worker(options, spawn).await.unwrap_or_else(|e| {
            panic!("worker failed: {} {}", e.code.as_str(), e.message.fallback)
        });
        assert_eq!(w.protocol(), 1);
        let client = w.client().clone();
        let version = client
            .call::<AppVersion>(NoParams {}, &opts())
            .await
            .unwrap();
        assert_eq!(version.name, "gitaverse");
        let opened = client
            .call::<ReposOpen>(
                ReposOpenParams {
                    path: text(repo.path()),
                    visibility: None,
                },
                &opts(),
            )
            .await
            .unwrap();
        let handle = client
            .call::<GraphOpen>(
                GraphOpenParams {
                    repo_id: opened.repo_id.clone(),
                    initial_limit: None,
                    filters: None,
                    order: None,
                    layout: None,
                },
                &opts(),
            )
            .await
            .unwrap();
        let rows = client
            .call::<GraphRows>(
                GraphRowsParams {
                    handle: handle.id.clone(),
                    from: 0,
                    to: 20,
                },
                &opts(),
            )
            .await
            .unwrap();
        // The binary columns cross the channel as JSON markers and arrive as vectors.
        assert_eq!(rows.lanes.len() as u64, rows.count);
        assert!(
            graph_rows_from_dto(&rows)
                .iter()
                .any(|r| r.oid == repo.oid("c"))
        );
        let status = client
            .call::<StatusGet>(
                RepoIdParams {
                    repo_id: opened.repo_id.clone(),
                },
                &opts(),
            )
            .await;
        assert!(status.is_ok());
        w.close().await;
        // The worker is gone: calls fail instead of hanging.
        assert!(
            client
                .call::<AppVersion>(NoParams {}, &opts())
                .await
                .is_err()
        );
    });
}

#[test]
fn reports_the_worker_startup_error_as_a_value() {
    let iso = IsolatedGitEnv::new();
    let data = data_dir();
    run(|spawn: Spawner| async move {
        let mut core = worker_core(&iso, &data);
        core.git_path = Some("/definitely/not/git".to_owned());
        let r = start_core_worker(
            CoreWorkerOptions {
                core,
                ..CoreWorkerOptions::default()
            },
            spawn,
        )
        .await;
        assert_eq!(r.unwrap_err().code.as_str(), "GitNotFound");
    });
}

#[test]
fn a_worker_that_crashes_after_it_is_ready_ends_exited_and_does_not_crash_the_host() {
    run(|spawn: Spawner| async move {
        let main = Arc::new(|start: WorkerStart| {
            start.report.report(WorkerReport::Ready {
                version: "test".to_owned(),
                protocol: 1,
            });
            std::thread::sleep(Duration::from_millis(20));
            panic!("worker exploded");
        });
        let w = start_core_worker(
            CoreWorkerOptions {
                main: Some(main),
                ..CoreWorkerOptions::default()
            },
            spawn,
        )
        .await
        .unwrap();
        assert_eq!(w.exited().await, 1);
        // Pending calls fail once the worker is gone instead of hanging.
        assert!(
            w.client()
                .call::<AppVersion>(NoParams {}, &opts())
                .await
                .is_err()
        );
        w.close().await;
    });
}

#[test]
fn a_worker_that_ends_before_it_is_ready_is_an_err_not_an_exception() {
    // TS: a worker file that does not exist. A Rust worker is a function: one that returns
    // without reporting is the same failure.
    let seen = Arc::new(Mutex::new(false));
    let ran = Arc::clone(&seen);
    run(|spawn: Spawner| async move {
        let main = Arc::new(move |_start: WorkerStart| {
            *ran.lock().unwrap() = true;
        });
        let r = start_core_worker(
            CoreWorkerOptions {
                main: Some(main),
                ..CoreWorkerOptions::default()
            },
            spawn,
        )
        .await;
        let e = r.unwrap_err();
        assert_eq!(e.code.as_str(), "Internal");
        assert_eq!(e.message.key, "error.host.workerStartup");
    });
    assert!(*seen.lock().unwrap());
}

//! The mutation scope, the outcome parsing, the score and the command line.

use super::*;

/// The shape of a cargo-mutants 27 `outcomes.json`, trimmed to one scenario of each kind.
const OUTCOMES: &str = r#"{
  "outcomes": [
    {"scenario": "Baseline", "summary": "Success", "log_path": "log/baseline.log"},
    {"scenario": {"Mutant": {"package": "gitaverse-patch"}}, "summary": "CaughtMutant"},
    {"scenario": {"Mutant": {"package": "gitaverse-patch"}}, "summary": "MissedMutant"}
  ],
  "total_mutants": 42,
  "missed": 6,
  "caught": 30,
  "timeout": 2,
  "unviable": 4,
  "success": 0,
  "start_time": "2026-10-28T10:00:00Z",
  "end_time": "2026-10-28T10:30:00Z",
  "cargo_mutants_version": "27.1.0"
}"#;

#[test]
fn the_totals_of_outcomes_json_are_read() {
    assert_eq!(
        parse_outcomes(OUTCOMES).unwrap(),
        Counts {
            caught: 30,
            missed: 6,
            timeout: 2,
            unviable: 4
        }
    );
    let err = parse_outcomes(r#"{"outcomes": []}"#).unwrap_err();
    assert_eq!(err.code(), ErrorCode::ParseError);
    assert!(parse_outcomes("").is_err());
}

#[test]
fn timeouts_count_as_caught_unviable_mutants_are_left_out_and_the_score_rounds_down() {
    // (30 + 2) * 100 / 38 = 84.2
    assert_eq!(parse_outcomes(OUTCOMES).unwrap().score(), 84);
    let counts = |caught, missed, timeout, unviable| Counts {
        caught,
        missed,
        timeout,
        unviable,
    };
    assert_eq!(counts(0, 0, 0, 9).score(), 100);
    assert_eq!(counts(0, 0, 5, 0).score(), 100);
    assert_eq!(counts(0, 3, 0, 0).score(), 0);
    assert_eq!(counts(799, 201, 0, 0).score(), 79);
    assert_eq!(counts(800, 200, 0, 50).score(), 80);
}

#[test]
fn the_score_line_says_whether_the_crate_meets_its_minimum() {
    let counts = parse_outcomes(OUTCOMES).unwrap();
    assert_eq!(
        score_line("gitaverse-patch", counts, 80),
        "  ok   gitaverse-patch: caught 30, timeout 2, missed 6, unviable 4: score 84% \
         (minimum 80%)"
    );
    assert!(score_line("gitaverse-patch", counts, 85).starts_with("  FAIL gitaverse-patch"));
    assert!(score_line("gitaverse-patch", counts, 84).starts_with("  ok"));
}

#[test]
fn the_scope_is_that_of_the_retired_workflow() {
    assert_eq!(
        SCOPE,
        &[
            ("gitaverse-git-parsers", 80),
            ("gitaverse-patch", 80),
            ("gitaverse-graph", 75),
            ("gitaverse-kernel", 80),
            ("gitaverse-app-commands", 75),
        ]
    );
    assert_eq!(select(&[]).unwrap(), SCOPE.to_vec());
    assert_eq!(
        select(&["gitaverse-graph".to_owned()]).unwrap(),
        vec![("gitaverse-graph", 75)]
    );
    let err = select(&["gitaverse-api".to_owned()]).unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
    assert!(
        err.to_string()
            .contains("gitaverse-api is not under mutation testing")
    );
}

#[test]
fn each_crate_is_tested_with_its_own_tests_in_a_fixed_order() {
    let cmd = mutants_command(Path::new("/r"), "gitaverse-kernel", 2, None);
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "mutants",
            "--package",
            "gitaverse-kernel",
            "--test-workspace=false",
            "--no-shuffle",
            "--jobs",
            "2",
            "--output",
            "/r/target/mutants/gitaverse-kernel",
        ]
    );
}

#[test]
fn a_memory_cap_runs_cargo_mutants_in_a_capped_scope_that_survives_an_oom_kill() {
    let cmd = mutants_command(Path::new("/r"), "gitaverse-graph", 3, Some(12));
    assert_eq!(cmd.get_program(), "systemd-run");
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args[..10],
        [
            "--user",
            "--scope",
            "--quiet",
            "-p",
            "MemoryMax=12G",
            "-p",
            "MemorySwapMax=0",
            "-p",
            "OOMPolicy=continue",
            "--",
        ]
    );
    assert_eq!(args[11..14], ["mutants", "--package", "gitaverse-graph"]);
    assert_eq!(args[16..18], ["--jobs", "3"]);
}

#[test]
fn each_mutant_build_runs_with_few_cargo_jobs_capped_or_not() {
    for cap in [None, Some(12)] {
        let cmd = mutants_command(Path::new("/r"), "gitaverse-graph", 2, cap);
        let jobs = cmd
            .get_envs()
            .find(|(k, _)| *k == "CARGO_BUILD_JOBS")
            .and_then(|(_, v)| v);
        assert_eq!(jobs, Some("2".as_ref()), "{cap:?}");
    }
}

#[test]
fn builds_killed_by_the_memory_cap_are_told_apart_from_unviable_mutants() {
    let json = r#"{"outcomes": [
      {"scenario": "Baseline", "summary": "Success", "log_path": "log/baseline.log"},
      {"scenario": {"Mutant": {}}, "summary": "Unviable", "log_path": "log/a.log"},
      {"scenario": {"Mutant": {}}, "summary": "CaughtMutant", "log_path": "log/b.log"},
      {"scenario": {"Mutant": {}}, "summary": "Unviable", "log_path": "log/c.log"}
    ]}"#;
    assert_eq!(unviable_logs(json).unwrap(), ["log/a.log", "log/c.log"]);
    assert_eq!(unviable_logs(OUTCOMES).unwrap(), Vec::<String>::new());
    assert_eq!(
        unviable_logs("{}").unwrap_err().code(),
        ErrorCode::ParseError
    );
    assert!(build_was_killed(
        "error: could not compile `gitaverse-graph` (lib)\n\nCaused by:\n  process didn't exit \
         successfully: `rustc --crate-name gitaverse_graph` (signal: 9, SIGKILL: kill)"
    ));
    assert!(!build_was_killed(
        "error[E0277]: the trait bound `W: Default` is not satisfied"
    ));
}

fn run(list: &[&str]) -> Result<(u8, String)> {
    let mut out = Vec::new();
    let mut args = Args::new(list.iter().map(|s| (*s).to_owned()).collect());
    let code = command(&mut args, Path::new("/nonexistent"), &mut out)?;
    Ok((code, String::from_utf8(out).unwrap()))
}

#[test]
fn list_prints_the_selected_crates_without_running_anything() {
    let (code, text) = run(&["--list"]).unwrap();
    assert_eq!(code, 0);
    assert_eq!(text.lines().count(), SCOPE.len());
    let (_, text) = run(&[
        "--list",
        "-p",
        "gitaverse-patch",
        "--package=gitaverse-kernel",
    ])
    .unwrap();
    assert_eq!(text, "gitaverse-patch 80\ngitaverse-kernel 80\n");
}

#[test]
fn bad_options_are_usage_errors() {
    for list in [
        &["--jobs", "0"][..],
        &["--jobs", "many"],
        &["--memory-max", "-1"],
        &["--memory-max", "lots"],
        &["--package"],
        &["--bogus"],
        &["--list", "-p", "gitaverse-cli"],
    ] {
        assert_eq!(
            run(list).unwrap_err().code(),
            ErrorCode::InvalidArgument,
            "{list:?}"
        );
    }
}

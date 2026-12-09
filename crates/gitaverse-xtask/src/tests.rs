//! Argument handling and task dispatch.

use super::*;

fn args(list: &[&str]) -> Args {
    Args::new(list.iter().map(|s| (*s).to_owned()).collect())
}

#[test]
fn flags_and_options_are_consumed_wherever_they_are() {
    let mut a = args(&["x", "--strict", "--max", "3", "--out=dir", "y"]);
    assert!(a.flag("--strict"));
    assert!(!a.flag("--strict"));
    assert_eq!(a.option("--max").unwrap().as_deref(), Some("3"));
    assert_eq!(a.option("--out").unwrap().as_deref(), Some("dir"));
    assert_eq!(a.option("--none").unwrap(), None);
    assert_eq!(a.positionals().unwrap(), vec!["x", "y"]);
    a.finish().unwrap();
}

#[test]
fn repeated_options_are_all_returned_and_the_last_wins_for_option() {
    let mut a = args(&["-p", "a", "-p=b", "--git", "1", "--git", "2"]);
    assert_eq!(a.options("-p").unwrap(), vec!["a", "b"]);
    assert_eq!(a.option("--git").unwrap().as_deref(), Some("2"));
}

#[test]
fn an_option_without_a_value_is_a_usage_error_unless_bare_is_allowed() {
    assert_eq!(
        args(&["--git"]).option("--git").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        args(&["--max-version"])
            .option_or_bare("--max-version")
            .unwrap(),
        None
    );
}

#[test]
fn arguments_after_double_dash_are_kept_apart() {
    let mut a = args(&["case", "--", "--nocapture", "--git"]);
    assert_eq!(a.option("--git").unwrap(), None);
    assert_eq!(a.positionals().unwrap(), vec!["case"]);
    assert_eq!(a.trailing(), vec!["--nocapture", "--git"]);
}

#[test]
fn leftovers_are_usage_errors() {
    let err = args(&["--nope"]).finish().unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
    assert!(err.to_string().contains("unknown option `--nope`"));
    let err = args(&["stray"]).finish().unwrap_err();
    assert!(err.to_string().contains("unexpected argument `stray`"));
    assert!(args(&["--", "x"]).finish().is_err());
    assert!(args(&["--odd"]).positionals().is_err());
}

fn run_task(argv: &[&str], root: &Path) -> (u8, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run(
        argv.iter().map(|s| (*s).to_owned()).collect(),
        root,
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn help_lists_every_task() {
    let (code, out, _) = run_task(&[], Path::new("."));
    assert_eq!(code, 0);
    for task in [
        "check",
        "check-docs",
        "golden-record",
        "check-traceability",
        "check-crate-graph",
        "bench",
        "coverage",
        "mutants",
        "notices",
    ] {
        assert!(out.contains(task), "{task} missing from:\n{out}");
    }
    assert_eq!(run_task(&["--help"], Path::new(".")).1, out);
}

#[test]
fn an_unknown_task_exits_2_with_the_usage() {
    let (code, _, err) = run_task(&["nope"], Path::new("."));
    assert_eq!(code, 2);
    assert!(err.starts_with("xtask: unknown task `nope`"));
    assert!(err.contains("check-crate-graph"));
}

#[test]
fn a_task_error_exits_2_and_a_usage_error_prints_the_task_usage() {
    let dir = tempfile::tempdir().unwrap();
    let (code, _, err) = run_task(&["check-traceability"], dir.path());
    assert_eq!(code, 2);
    assert!(err.starts_with("xtask check-traceability: Io: cannot read"));
    let (code, _, err) = run_task(&["crate-graph", "--bogus"], dir.path());
    assert_eq!(code, 2);
    assert!(
        err.contains("usage: cargo xtask crate-graph [--strict]"),
        "{err}"
    );
}

#[test]
fn the_repository_root_holds_the_workspace_manifest() {
    assert!(repo_root().join("Cargo.toml").is_file());
    assert!(repo_root().join("crates/gitaverse-xtask").is_dir());
}

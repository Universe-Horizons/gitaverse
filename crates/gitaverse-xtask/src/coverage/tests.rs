//! The coverage thresholds, the llvm-cov export parsing and the evaluation.

use std::path::PathBuf;

use super::*;

fn file(name: &str, covered: u64, count: u64) -> String {
    format!(
        r#"{{"filename":"{name}","summary":{{"lines":{{"count":{count},"covered":{covered},"percent":0}},"functions":{{"count":1,"covered":1,"percent":100}}}}}}"#
    )
}

fn export(files: &[String]) -> String {
    format!(
        r#"{{"type":"llvm.coverage.json.export","version":"2.0.1","data":[{{"files":[{}],"totals":{{}}}}]}}"#,
        files.join(",")
    )
}

#[test]
fn lines_are_summed_per_crate_directory_and_other_files_are_ignored() {
    let root = PathBuf::from("/work/gitaverse");
    let json = export(&[
        file(
            "/work/gitaverse/crates/gitaverse-kernel/src/lib.rs",
            90,
            100,
        ),
        file(
            "/work/gitaverse/crates/gitaverse-kernel/src/error.rs",
            8,
            10,
        ),
        file("/work/gitaverse/crates/gitaverse-patch/src/lib.rs", 5, 5),
        file(
            "/home/u/.cargo/git/checkouts/zed/crates/gpui/src/lib.rs",
            1,
            9,
        ),
        file("/work/gitaverse/build.rs", 0, 3),
    ]);
    let lines = lines_per_crate(&json, &root).unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines["gitaverse-kernel"],
        Lines {
            covered: 98,
            count: 110
        }
    );
    assert_eq!(
        lines["gitaverse-patch"],
        Lines {
            covered: 5,
            count: 5
        }
    );
}

#[test]
fn a_report_that_is_not_an_export_is_a_parse_error() {
    let err = lines_per_crate("{\"data\":1}", Path::new("/")).unwrap_err();
    assert_eq!(err.code(), ErrorCode::ParseError);
    assert!(lines_per_crate("not json", Path::new("/")).is_err());
}

#[test]
fn a_crate_passes_at_its_minimum_and_fails_below_it_or_without_lines() {
    let mut lines = BTreeMap::new();
    lines.insert(
        "a".to_owned(),
        Lines {
            covered: 95,
            count: 100,
        },
    );
    lines.insert(
        "b".to_owned(),
        Lines {
            covered: 949,
            count: 1000,
        },
    );
    lines.insert(
        "c".to_owned(),
        Lines {
            covered: 0,
            count: 0,
        },
    );
    let outcomes = evaluate(&[("a", 95), ("b", 95), ("c", 70), ("d", 70)], &lines);
    let passed: Vec<bool> = outcomes.iter().map(Outcome::passed).collect();
    assert_eq!(passed, vec![true, false, false, false]);

    let mut out = Vec::new();
    write_summary(&outcomes, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("ok   a: 95.00% lines (95/100), minimum 95%"),
        "{text}"
    );
    assert!(text.contains("FAIL b: 94.90% lines (949/1000)"), "{text}");
    assert!(
        text.contains("FAIL d: no measured lines, minimum 70%"),
        "{text}"
    );
    assert!(text.ends_with("coverage: 3 failed\n"), "{text}");
}

#[test]
fn the_thresholds_are_those_of_the_retired_ci_job() {
    assert_eq!(THRESHOLDS.len(), 55);
    let min = |name: &str| THRESHOLDS.iter().find(|(c, _)| *c == name).unwrap().1;
    assert_eq!(min("gitaverse-kernel"), 95);
    assert_eq!(min("gitaverse-git-parsers"), 95);
    assert_eq!(min("gitaverse-git-blame"), 85);
    assert_eq!(min("gitaverse-adapter-hosting-gitea"), 85);
    assert_eq!(min("gitaverse-app-workspaces"), 90);
    assert_eq!(min("gitaverse-host"), 90);
    assert_eq!(min("gitaverse-cli"), 85);
    assert_eq!(min("gitaverse-ui-repo"), 90);
    assert_eq!(min("gitaverse-desktop"), 70);
    // Every gated crate is a member of the workspace.
    for (krate, _) in THRESHOLDS {
        assert!(
            crate::repo_root()
                .join("crates")
                .join(krate)
                .join("Cargo.toml")
                .is_file(),
            "{krate}"
        );
    }
}

#[test]
fn the_ignore_pattern_leaves_out_test_modules_only() {
    let ignore = regex::Regex::new(IGNORE).unwrap();
    for path in [
        "crates/gitaverse-kernel/src/tests.rs",
        "crates/gitaverse-graph/src/layout_tests.rs",
        "crates/gitaverse-patch/src/props.rs",
        "crates/gitaverse-git-read/src/test_support/mod.rs",
        "crates/gitaverse-app-commands/src/engine/stub.rs",
        "crates/gitaverse-test-support/src/lib.rs",
    ] {
        assert!(ignore.is_match(path), "{path}");
    }
    for path in [
        "crates/gitaverse-kernel/src/lib.rs",
        "crates/gitaverse-graph/src/layout.rs",
        "crates/gitaverse-api/src/contests.rs",
    ] {
        assert!(!ignore.is_match(path), "{path}");
    }
}

#[test]
fn the_commands_are_those_of_the_retired_ci_job() {
    let root = Path::new("/r");
    let args = |cmd: &Command| -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(
        args(&test_command(root)),
        vec![
            "llvm-cov",
            "--workspace",
            "--all-features",
            "--no-report",
            "--no-fail-fast"
        ]
    );
    let report = args(&report_command(root));
    assert_eq!(
        report[..4],
        ["llvm-cov", "report", "--json", "--summary-only"]
    );
    assert_eq!(report[5], IGNORE);
}

#[test]
fn list_prints_the_thresholds_without_running_anything() {
    let mut out = Vec::new();
    let mut args = Args::new(vec!["--list".to_owned()]);
    assert_eq!(
        command(&mut args, Path::new("/nonexistent"), &mut out).unwrap(),
        0
    );
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.lines().count(), THRESHOLDS.len());
    assert!(text.starts_with("gitaverse-kernel 95\n"));
    let mut bad = Args::new(vec!["--bogus".to_owned()]);
    assert_eq!(
        command(&mut bad, Path::new("/"), &mut Vec::new())
            .unwrap_err()
            .code(),
        ErrorCode::InvalidArgument
    );
}

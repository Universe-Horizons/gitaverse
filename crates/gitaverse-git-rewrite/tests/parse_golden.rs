//! Golden corpus of the conflict listing (`git ls-files -u -z`) and merge preview
//! (`git merge-tree --write-tree -z`) parsers, one input per conflict type (port of
//! `rewrite/parse.golden.test.ts`). The corpus is in `tests/golden/rewrite/` of this crate
//! (`git-<version>/<command>/<case>.input` and `.expected.json`). With `GOLDEN_RECORD=1`
//! (`cargo xtask golden-record`) the inputs are re-recorded from the conflict scenarios with
//! the git under test (`GITAVERSE_TEST_GIT`) and the expectations rewritten, as TS
//! `recordGolden`/`verifyGolden` do; review the diff before committing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]

mod support;

use std::path::PathBuf;

use gitaverse_git_fixtures::{GitCallOptions, IsolatedGitEnv};
use gitaverse_git_rewrite::{parse_merge_tree_output, parse_unmerged_entries};
use gitaverse_test_support::golden::DEFAULT_GIT_VERSION;
use gitaverse_testing::golden::{
    GoldenOptions, chunked_variants, golden_dir, is_recording_golden, record_golden, verify_golden,
};
use support::build_scenario;

/// The conflict types of the corpus (TS `conflictScenarioNames`).
const SCENARIOS: [&str; 9] = [
    "content",
    "add-add",
    "delete-modify",
    "modify-delete",
    "rename-rename",
    "rename-delete",
    "binary",
    "submodule",
    "unicode-path",
];

/// The corpus root, `tests/golden/rewrite/`.
fn corpus_dir() -> PathBuf {
    golden_dir(env!("CARGO_MANIFEST_DIR"), "rewrite")
}

fn options() -> GoldenOptions {
    GoldenOptions::from_env(corpus_dir())
}

/// The output of `args` (which may fail, as the merge does) in conflict scenario `name`, built
/// with real git; only called when recording.
fn record(name: &str, before: &[&str], args: &[&str]) -> Vec<u8> {
    let env = IsolatedGitEnv::new();
    let repo = build_scenario(&env, name);
    if !before.is_empty() {
        repo.git_with(before, &GitCallOptions::expect_fail())
            .unwrap();
    }
    repo.git_with(args, &GitCallOptions::expect_fail())
        .unwrap()
        .stdout
}

#[test]
fn the_corpus_has_exactly_one_case_per_conflict_type() {
    for command in ["ls-files-u", "merge-tree"] {
        let dir: PathBuf = corpus_dir()
            .join(format!("git-{DEFAULT_GIT_VERSION}"))
            .join(command);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let name = e.unwrap().file_name().to_string_lossy().into_owned();
                name.strip_suffix(".input").map(str::to_owned)
            })
            .collect();
        names.sort();
        let mut expected: Vec<String> = SCENARIOS.iter().map(|s| (*s).to_owned()).collect();
        expected.sort();
        assert_eq!(names, expected, "{command}");
    }
}

#[test]
fn ls_files_u_z_parses_to_the_recorded_conflict_entries() {
    let opts = options();
    for name in SCENARIOS {
        let golden = format!("ls-files-u/{name}");
        let input = record_golden(
            &golden,
            || record(name, &["merge", "theirs"], &["ls-files", "-u", "-z"]),
            &opts,
        );
        let parsed = parse_unmerged_entries(&input).unwrap();
        assert!(!parsed.is_empty(), "{name}");
        verify_golden(&golden, &parsed, &opts);
        // Chunking the input never changes the result (the parser sees whole bytes; this
        // guards the corpus itself against accidental truncation).
        for variant in chunked_variants(&input, 7) {
            assert_eq!(parse_unmerged_entries(&variant.concat()).unwrap(), parsed);
        }
    }
}

#[test]
fn merge_tree_write_tree_z_parses_to_the_recorded_preview() {
    let opts = options();
    for name in SCENARIOS {
        let golden = format!("merge-tree/{name}");
        let input = record_golden(
            &golden,
            || {
                record(
                    name,
                    &[],
                    &["merge-tree", "--write-tree", "-z", "main", "theirs"],
                )
            },
            &opts,
        );
        let parsed = parse_merge_tree_output(&input).unwrap();
        assert!(!parsed.conflicts.is_empty(), "{name}");
        assert!(!parsed.messages.is_empty(), "{name}");
        verify_golden(&golden, &parsed, &opts);
    }
}

#[test]
fn records_only_on_request() {
    // `GOLDEN_RECORD=1` is the only switch; without it nothing is written.
    assert_eq!(
        is_recording_golden(),
        std::env::var("GOLDEN_RECORD").is_ok_and(|v| v == "1")
    );
}

/// Rust-only: the recording path rebuilds the corpus byte for byte with the git it was
/// recorded with (2.43.0), so `GOLDEN_RECORD=1` reproduces it instead of drifting. Other git
/// versions skip (their output may legitimately differ; they record into their own folder).
#[test]
fn the_recorder_reproduces_the_corpus_with_the_recorded_git_version() {
    let env = IsolatedGitEnv::new();
    let version = env.run_ok(env.root(), &["--version"]).stdout_text();
    if !version.contains(&format!(" {DEFAULT_GIT_VERSION}")) {
        return;
    }
    let dir: PathBuf = corpus_dir().join(format!("git-{DEFAULT_GIT_VERSION}"));
    for name in SCENARIOS {
        let ls = record(name, &["merge", "theirs"], &["ls-files", "-u", "-z"]);
        assert_eq!(
            ls,
            std::fs::read(dir.join(format!("ls-files-u/{name}.input"))).unwrap(),
            "ls-files-u/{name}"
        );
        let tree = record(
            name,
            &[],
            &["merge-tree", "--write-tree", "-z", "main", "theirs"],
        );
        assert_eq!(
            tree,
            std::fs::read(dir.join(format!("merge-tree/{name}.input"))).unwrap(),
            "merge-tree/{name}"
        );
    }
}

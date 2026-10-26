//! Port of `arb/arb.int.test.ts`: generated values are accepted by real git.
//!
//! - every `arb_unified_diff` patch applies with `git apply` and yields the new text;
//! - `cquote_path` quotes exactly as git does (`core.quotePath=true`);
//! - `arb_ref_name` names are accepted by `git check-ref-format`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::Fixture;
#[cfg(not(windows))]
use common::text;
use gitaverse_git_fixtures::{CommitOptions, GitCallOptions};
#[cfg(not(windows))]
use gitaverse_testing::arb::cquote_path;
use gitaverse_testing::arb::{UnifiedDiffOptions, arb_ref_name, arb_unified_diff};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

fn runner(cases: u32) -> TestRunner {
    TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    })
}

#[test]
#[ignore = "real-git"]
fn arb_unified_diff_patches_apply_with_git_apply_and_produce_the_new_text() {
    let repo = Fixture::build(|b| b.commit("init", CommitOptions::with_files([(".keep", "")])));
    let apply = |args: &[&str], patch: &str| {
        let o = GitCallOptions {
            stdin: Some(patch.as_bytes().to_vec()),
            expect_fail: true,
            ..GitCallOptions::default()
        };
        repo.git_with(args, &o).unwrap()
    };
    let options = UnifiedDiffOptions {
        max_lines: 12,
        ..UnifiedDiffOptions::default()
    };
    runner(40)
        .run(&arb_unified_diff(options), |d| {
            let path = d.path.as_str();
            let file = repo.path().join(path);
            repo.delete_file(path.split('/').next().unwrap()).unwrap();
            if !d.old_text.is_empty() {
                repo.write_file(path, &d.old_text).unwrap();
            }
            let check = apply(&["apply", "--check", "--whitespace=nowarn", "-"], &d.text);
            prop_assert_eq!(check.stderr.as_str(), "", "{}", d.text);
            prop_assert_eq!(check.code, 0);
            let applied = apply(&["apply", "--whitespace=nowarn", "-"], &d.text);
            prop_assert_eq!(applied.code, 0);
            if d.new_text.is_empty() {
                prop_assert!(std::fs::read(&file).is_err());
            } else {
                prop_assert_eq!(
                    String::from_utf8(std::fs::read(&file).unwrap()).unwrap(),
                    d.new_text.clone()
                );
            }
            // Reversing the patch restores the old text.
            let reversed = apply(&["apply", "-R", "--whitespace=nowarn", "-"], &d.text);
            prop_assert_eq!(reversed.code, 0);
            if !d.old_text.is_empty() {
                prop_assert_eq!(
                    String::from_utf8(std::fs::read(&file).unwrap()).unwrap(),
                    d.old_text.clone()
                );
            }
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "real-git"]
// TS skips this case on win32: these names are not valid Windows file names.
#[cfg(not(windows))]
fn cquote_path_quotes_exactly_like_git_ls_files() {
    let names = [
        "plain.txt",
        "with space.txt",
        "tab\there.txt",
        "new\nline.txt",
        "quote\"d.txt",
        "back\\slash.txt",
        "café.txt",
        "日本.txt",
        "emoji-😀.txt",
        "ctrl\u{1}.txt",
        "del\u{7f}.txt",
    ];
    let repo = Fixture::build(|b| {
        b.commit(
            "a",
            CommitOptions::with_files(names.iter().map(|n| (*n, *n))),
        )
    });
    let out = text(&repo.git(&["-c", "core.quotepath=true", "ls-files"]));
    let mut listed: Vec<String> = out
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let mut expected: Vec<String> = names.iter().map(cquote_path).collect();
    listed.sort();
    expected.sort();
    assert_eq!(listed, expected);
}

#[test]
#[ignore = "real-git"]
fn arb_ref_name_names_pass_git_check_ref_format() {
    let repo = Fixture::build(|b| b.commit("init", CommitOptions::with_files([(".keep", "")])));
    runner(60)
        .run(&arb_ref_name(), |name| {
            let res = repo
                .git_with(
                    &["check-ref-format", name.as_str()],
                    &GitCallOptions::expect_fail(),
                )
                .unwrap();
            prop_assert_eq!(res.code, 0, "{}", name);
            Ok(())
        })
        .unwrap();
}

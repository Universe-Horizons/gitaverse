//! Port of the parts of `packages/git-fixtures/src/skip.test.ts` that run git or look for
//! tools (environment predicates and skip helpers); the pure parts (`isOs`, `skipUnlessOs`)
//! are unit tests in `src/skip.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gitaverse_git_fixtures::{
    current_platform, git_satisfies, has_tool, installed_git_version, skip_unless_git,
    skip_unless_os, skip_unless_tool,
};

// ---- environment predicates ----

#[test]
#[ignore = "real-git"]
fn installed_git_version_finds_git_and_caches_the_result() {
    let v = installed_git_version(None);
    assert!(v.is_some());
    assert_eq!(installed_git_version(None), v);
}

#[test]
#[ignore = "real-git"]
fn installed_git_version_is_none_for_a_missing_binary() {
    assert_eq!(installed_git_version(Some("/nonexistent/git-binary")), None);
    assert!(!git_satisfies(">=1", Some("/nonexistent/git-binary")));
}

#[test]
#[ignore = "real-git"]
fn git_satisfies_agrees_with_version_satisfies() {
    assert!(git_satisfies(">=2.0", None));
    assert!(!git_satisfies(">=99", None));
}

#[test]
#[ignore = "real-git"]
fn has_tool_is_true_for_git_and_false_for_a_missing_tool() {
    // TypeScript checks `node`; git is the tool every real-git run has.
    assert!(has_tool("git"));
    assert!(!has_tool("definitely-not-a-tool-xyz"));
}

// ---- skip helpers ----

#[test]
#[ignore = "real-git"]
fn do_nothing_when_the_requirement_is_met() {
    assert_eq!(skip_unless_git(">=2.0"), None);
    assert_eq!(skip_unless_os(&[current_platform()]), None);
    assert_eq!(skip_unless_tool("git"), None);
}

#[test]
#[ignore = "real-git"]
fn skip_unless_git_skips_the_running_test_with_the_range_and_the_found_version() {
    let skip = skip_unless_git(">=99").unwrap();
    let found = installed_git_version(None).map_or_else(
        || "none".to_owned(),
        |v| format!("{}.{}.{}", v[0], v[1], v[2]),
    );
    assert_eq!(skip.reason(), format!("requires git >=99 (found {found})"));
}

#[test]
#[ignore = "real-git"]
fn skip_unless_tool_skips_when_the_tool_is_missing() {
    let skip = skip_unless_tool("definitely-not-a-tool-xyz").unwrap();
    assert_eq!(skip.reason(), "requires the definitely-not-a-tool-xyz tool");
}

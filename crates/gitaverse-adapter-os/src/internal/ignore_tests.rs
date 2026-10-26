//! Port of the `ignore matcher` cases of `internal/internal.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;
use proptest::prelude::*;

#[test]
fn normalises_relative_paths() {
    assert_eq!(normalise_relative("./a\\b/"), "a/b");
    assert_eq!(normalise_relative("/a"), "a");
    assert_eq!(normalise_relative(""), "");
}

#[test]
fn treats_plain_patterns_as_paths_covering_their_subtree() {
    let m = IgnoreMatcher::new(&["node_modules", ".git", "build/out"]);
    assert!(m.ignores("node_modules"));
    assert!(m.ignores("node_modules/x/y.js"));
    assert!(!m.ignores("src/node_modules"));
    assert!(m.ignores(".git/index"));
    assert!(!m.ignores(".github/workflows"));
    assert!(m.ignores("build/out/a"));
    assert!(!m.ignores("build/other"));
    assert!(!m.ignores(""));
}

#[test]
fn supports_star_question_mark_and_double_star_globs() {
    let m = IgnoreMatcher::new(&["*.log", "**/dist", "tmp?", "**/*.tmp", "a/**/z"]);
    assert!(m.ignores("x.log"));
    assert!(!m.ignores("sub/x.log"));
    assert!(m.ignores("pkg/dist/index.js"));
    assert!(m.ignores("dist"));
    assert!(m.ignores("tmp1"));
    assert!(!m.ignores("tmp12"));
    assert!(m.ignores("deep/er/f.tmp"));
    assert!(m.ignores("a/z"));
    assert!(m.ignores("a/b/c/z"));
}

#[test]
fn escapes_regex_metacharacters() {
    assert!(Glob::new("a+b(c).txt").is_match("a+b(c).txt"));
    assert!(!Glob::new("a+b(c).txt").is_match("aab(c)xtxt"));
    assert!(!IgnoreMatcher::new(&["", "/"]).ignores("anything"));
    // Brackets and braces mark a glob but match themselves (as the TS escaping did).
    assert!(IgnoreMatcher::new(&["a[1]"]).ignores("a[1]/x"));
    assert!(!IgnoreMatcher::new(&["a[1]"]).ignores("a1"));
    // A trailing `**` spans everything below.
    assert!(Glob::new("a/**").is_match("a/b/c"));
}

#[test]
fn handles_windows_separators_and_unicode_and_spaces() {
    let m = IgnoreMatcher::new(&["my dir", "ünï"]);
    assert!(m.ignores("my dir\\sub\\f.txt"));
    assert!(m.ignores("ünï/x"));
}

proptest! {
    #[test]
    fn property_a_plain_pattern_ignores_itself_and_everything_below_it_nothing_beside_it(
        base in proptest::collection::vec("[a-z0-9_-]{1,8}", 1..=4),
        rest in proptest::collection::vec("[a-z0-9_-]{1,8}", 0..=3),
    ) {
        let pattern = base.join("/");
        let m = IgnoreMatcher::new(&[pattern.as_str()]);
        let below: Vec<String> = base.iter().chain(rest.iter()).cloned().collect();
        prop_assert!(m.ignores(&below.join("/")));
        let beside = format!("{pattern}x");
        prop_assert!(!m.ignores(&beside));
    }
}

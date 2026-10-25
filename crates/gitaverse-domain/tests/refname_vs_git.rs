//! Port of `packages/domain/src/model/refname-vs-git.int.test.ts`.
//!
//! Oracle: real `git check-ref-format`, run in an [`IsolatedGitEnv`] so the user's global and
//! system git configuration and every inherited `GIT_*` variable are ignored.
//! `check-ref-format` needs no repository; an empty one is used as the working directory, as in
//! TypeScript.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use gitaverse_domain::{ParseRefNameOptions, RefName};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use proptest::prelude::*;
use proptest::test_runner::{TestCaseError, TestRunner};

struct Oracle {
    env: IsolatedGitEnv,
    repo: PathBuf,
}

impl Oracle {
    fn new() -> Self {
        let env = IsolatedGitEnv::new();
        let repo = env.init_repo("empty");
        Self { env, repo }
    }

    fn git_accepts(&self, name: &str, pattern: bool) -> bool {
        let mut args = vec!["check-ref-format"];
        if pattern {
            args.push("--refspec-pattern");
        }
        args.push(name);
        let r = self.env.run(&self.repo, &args);
        match r.code {
            0 => true,
            1 => false,
            // Any other status is a usage error: the oracle could not be asked, so the test is
            // wrong.
            code => panic!("git {args:?} exited with {code}: {}", r.stderr.trim()),
        }
    }
}

fn pattern() -> ParseRefNameOptions {
    ParseRefNameOptions {
        allow_pattern: true,
    }
}

/// Characters that matter to check-ref-format, over-represented so rules are hit often.
const ALPHABET: [&str; 31] = [
    "a", "b", "Z", "0", "-", "_", ".", "/", "/", ".", "@", "{", "}", "*", "?", "[", "]", "\\", " ",
    "~", "^", ":", "\t", "\u{1}", "\u{7f}", "é", "日", "l", "o", "c", "k",
];

fn arb_tail() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            prop::sample::select(ALPHABET.to_vec()),
            prop::sample::select(vec!["..", ".lock", "@{", "//", "/.", ".lock/"]),
        ],
        0..=12,
    )
    .prop_map(|parts| parts.concat())
}

fn arb_name() -> impl Strategy<Value = String> {
    prop_oneof![
        arb_tail().prop_map(|t| format!("refs/heads/{t}")),
        arb_tail().prop_map(|t| format!("refs/{t}")),
        arb_tail(),
    ]
}

#[test]
#[ignore = "real-git"]
fn parse_ref_name_agrees_with_git_check_ref_format_on_fixed_cases() {
    let oracle = Oracle::new();
    let fixed = [
        "refs/heads/main",
        "refs/heads/a..b",
        "refs/heads/a.lock",
        "refs/heads/.a",
        "refs/heads/a.",
        "refs/heads//a",
        "refs/heads/a/",
        "@",
        "a",
        "a/b",
        "refs/heads/a@{b",
        "refs/heads/@",
        "refs/heads/a b",
        "refs/heads/a~1",
        "refs/heads/a^",
        "refs/heads/a:b",
        "refs/heads/a?",
        "refs/heads/a*",
        "refs/heads/a[",
        "refs/heads/a\\b",
        "refs/heads/é",
        "refs/heads/a\u{7f}",
        "refs/heads/a\u{1}",
        "refs/heads/a/b.lock/c",
        "refs/heads/a.lock.b",
        "/refs/heads/a",
        "refs/heads/*",
        "refs/heads/*/*",
        "refs/*/a",
        "",
    ];
    for name in fixed {
        assert_eq!(
            RefName::parse(name).is_ok(),
            oracle.git_accepts(name, false),
            "strict {name:?}"
        );
        assert_eq!(
            RefName::parse_with(name, pattern()).is_ok(),
            oracle.git_accepts(name, true),
            "pattern {name:?}"
        );
    }
}

fn agree_on_generated_names(pattern_mode: bool) {
    let oracle = Oracle::new();
    let mut runner = TestRunner::default();
    runner
        .run(&arb_name(), |name| {
            if name.starts_with('-') {
                return Err(TestCaseError::reject(
                    "git parses a leading dash as an option",
                ));
            }
            let ours = if pattern_mode {
                RefName::parse_with(&name, pattern()).is_ok()
            } else {
                RefName::parse(&name).is_ok()
            };
            prop_assert_eq!(ours, oracle.git_accepts(&name, pattern_mode), "{:?}", name);
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "real-git"]
fn generated_names_strict() {
    agree_on_generated_names(false);
}

#[test]
#[ignore = "real-git"]
fn generated_names_refspec_pattern() {
    agree_on_generated_names(true);
}

#[test]
fn rejects_a_leading_dash_which_git_cannot_even_be_asked_about_it_parses_it_as_an_option() {
    assert!(RefName::parse("-a/b").is_err());
    assert!(RefName::parse("--x/y").is_err());
}

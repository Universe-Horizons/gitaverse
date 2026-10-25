//! Reference names. Port of `model/ref-name.ts`.

use std::borrow::Cow;

use gitaverse_kernel::{Message, Result};
use serde::{Deserialize, Serialize};

use super::errors::{has_control_char, invalid_argument};
use super::newtype::string_newtype;

/// A fully qualified, validated reference name such as `refs/heads/main`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RefName(String);

string_newtype!(RefName);

/// Options for [`RefName::parse_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParseRefNameOptions {
    /// Allow exactly one `*` (a refspec pattern, like `git check-ref-format --refspec-pattern`).
    pub allow_pattern: bool,
}

const FORBIDDEN_CHARS: [char; 7] = [' ', '~', '^', ':', '?', '[', '\\'];

/// Returns the reason `s` is not a valid ref name, or `None` when it is valid.
///
/// Implements `git check-ref-format` (git-check-ref-format(1), rules 1-9) without
/// `--allow-onelevel`, so a name needs at least one `/`. One deliberate addition: a name must
/// not start with `-`, so it can never be mistaken for an option when passed as argv.
fn ref_name_problem(s: &str, allow_pattern: bool) -> Option<Cow<'static, str>> {
    if s.is_empty() {
        return Some("empty".into());
    }
    if s == "@" {
        return Some("is \"@\"".into());
    }
    if s.starts_with('-') {
        return Some("starts with \"-\"".into());
    }
    if s.starts_with('/') || s.ends_with('/') {
        return Some("leading or trailing \"/\"".into());
    }
    if s.ends_with('.') {
        return Some("ends with \".\"".into());
    }
    if s.contains("..") {
        return Some("contains \"..\"".into());
    }
    if s.contains("@{") {
        return Some("contains \"@{\"".into());
    }
    if has_control_char(s) {
        return Some("contains a control character".into());
    }
    let mut stars = 0_usize;
    for ch in s.chars() {
        if FORBIDDEN_CHARS.contains(&ch) {
            return Some(format!("contains \"{ch}\"").into());
        }
        if ch == '*' {
            stars += 1;
        }
    }
    if stars > 0 && (!allow_pattern || stars > 1) {
        return Some("contains \"*\"".into());
    }
    if !s.contains('/') {
        return Some("needs at least one \"/\"".into());
    }
    for c in s.split('/') {
        if c.is_empty() {
            return Some("empty path component".into());
        }
        if c.starts_with('.') {
            return Some("component starts with \".\"".into());
        }
        #[expect(
            clippy::case_sensitive_file_extension_comparisons,
            reason = "git's `.lock` rule is case-sensitive"
        )]
        if c.ends_with(".lock") {
            return Some("component ends with \".lock\"".into());
        }
    }
    None
}

/// Coarse classification of a ref by namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefKind {
    /// `refs/heads/**`.
    Branch,
    /// `refs/remotes/**`.
    RemoteBranch,
    /// `refs/tags/**`.
    Tag,
    /// `refs/stash`.
    Stash,
    /// `refs/notes/**`.
    Note,
    /// Bookkeeping namespaces of git and Gitaverse, never shown as user refs.
    Internal,
    /// Anything else.
    Other,
}

/// Namespaces git (and Gitaverse: the `refs/gitaverse/undo` snapshot chain, ADR-0002) use for
/// their own bookkeeping; never shown as user refs.
const INTERNAL_PREFIXES: [&str; 8] = [
    "refs/bisect/",
    "refs/replace/",
    "refs/original/",
    "refs/rewritten/",
    "refs/worktree/",
    "refs/prefetch/",
    "refs/keep-around/",
    "refs/gitaverse/",
];

const SHORT_PREFIXES: [&str; 5] = [
    "refs/heads/",
    "refs/remotes/",
    "refs/tags/",
    "refs/notes/",
    "refs/",
];

impl RefName {
    /// Parses a ref name according to `git check-ref-format` (no pattern allowed).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (the `input` detail holds the name) when a rule is broken.
    pub fn parse(s: &str) -> Result<Self> {
        Self::parse_with(s, ParseRefNameOptions::default())
    }

    /// Parses a ref name according to `git check-ref-format`, with `--refspec-pattern` when
    /// `options.allow_pattern` is set.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (the `input` detail holds the name) when a rule is broken.
    pub fn parse_with(s: &str, options: ParseRefNameOptions) -> Result<Self> {
        if let Some(problem) = ref_name_problem(s, options.allow_pattern) {
            return Err(invalid_argument(
                Message::new(
                    "error.refName.invalid",
                    "Invalid reference name: {problem}.",
                )
                .with_param("problem", problem.into_owned()),
                s,
            ));
        }
        // ref_name_problem is the RefName invariant.
        Ok(Self(s.to_owned()))
    }

    /// Classifies the ref by its namespace. `refs/stash` is the stash ref; `refs/remotes/**` are
    /// remote branches.
    pub fn kind(&self) -> RefKind {
        let r = self.as_str();
        if r == "refs/stash" {
            RefKind::Stash
        } else if r.starts_with("refs/heads/") {
            RefKind::Branch
        } else if r.starts_with("refs/remotes/") {
            RefKind::RemoteBranch
        } else if r.starts_with("refs/tags/") {
            RefKind::Tag
        } else if r.starts_with("refs/notes/") {
            RefKind::Note
        } else if INTERNAL_PREFIXES.iter().any(|p| r.starts_with(p)) {
            RefKind::Internal
        } else {
            RefKind::Other
        }
    }

    /// The display name of the ref: `refs/heads/main` -> `main`, `refs/remotes/origin/main` ->
    /// `origin/main`, `refs/tags/v1` -> `v1`, `refs/stash` -> `stash`, other `refs/x/y` -> `x/y`.
    /// A name outside `refs/` is returned unchanged.
    pub fn short(&self) -> &str {
        let r = self.as_str();
        SHORT_PREFIXES
            .iter()
            .find_map(|p| r.strip_prefix(p).filter(|rest| !rest.is_empty()))
            .unwrap_or(r)
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;

    const VALID: [&str; 15] = [
        "refs/heads/main",
        "refs/heads/feature/x",
        "refs/tags/v1.0.0",
        "refs/remotes/origin/main",
        "refs/stash",
        "refs/heads/\u{00fc}nic\u{00f8}de",
        "refs/heads/a-b_c+d=e,f",
        "refs/heads/foo.bar",
        "refs/heads/a@b",
        "refs/heads/@",
        "refs/heads/a.lockx",
        "refs/heads/a{b",
        "refs/heads/-x",
        "a/b",
        "refs/heads/\u{1f600}",
    ];

    const INVALID: [(&str, &str); 30] = [
        ("", "empty"),
        ("@", "single @"),
        ("main", "one level"),
        ("refs//heads/x", "double slash"),
        ("/refs/heads/x", "leading slash"),
        ("refs/heads/x/", "trailing slash"),
        ("refs/heads/x.", "trailing dot"),
        ("refs/heads/a..b", "consecutive dots"),
        ("refs/heads/..", "dotdot component"),
        ("refs/heads/.hidden", "component starting with dot"),
        ("refs/.heads/x", "middle component starting with dot"),
        ("refs/heads/x.lock", "component ending .lock"),
        ("refs/heads.lock/x", "middle component ending .lock"),
        ("refs/heads/a@{b", "@{"),
        ("refs/heads/a@{0}", "@{0}"),
        ("refs/heads/a b", "space"),
        ("refs/heads/a\tb", "tab"),
        ("refs/heads/a\nb", "newline"),
        ("refs/heads/a\0b", "NUL"),
        ("refs/heads/a\x1fb", "control 0x1f"),
        ("refs/heads/a\x7fb", "DEL"),
        ("refs/heads/a~b", "tilde"),
        ("refs/heads/a^b", "caret"),
        ("refs/heads/a:b", "colon"),
        ("refs/heads/a?b", "question"),
        ("refs/heads/a[b", "bracket"),
        ("refs/heads/a\\b", "backslash"),
        ("refs/heads/a*b", "star"),
        ("-refs/heads/x", "leading dash (argv safety)"),
        ("--force/x", "option lookalike"),
    ];

    fn r(s: &str) -> RefName {
        RefName::parse(s).unwrap()
    }

    #[test]
    fn accepts_valid_names() {
        for s in VALID {
            assert_eq!(RefName::parse(s).unwrap().as_str(), s, "{s:?}");
        }
    }

    #[test]
    fn rejects_invalid_names() {
        for (s, label) in INVALID {
            let err = RefName::parse(s).expect_err(label);
            assert_eq!(err.code(), ErrorCode::InvalidArgument, "{label}");
        }
    }

    #[test]
    fn allows_exactly_one_star_with_allow_pattern() {
        let pattern = ParseRefNameOptions {
            allow_pattern: true,
        };
        assert!(RefName::parse_with("refs/heads/*", pattern).is_ok());
        assert!(RefName::parse_with("refs/heads/feat*", pattern).is_ok());
        assert!(RefName::parse_with("refs/*/x", pattern).is_ok());
        assert!(RefName::parse_with("refs/heads/*/*", pattern).is_err());
        assert!(RefName::parse_with("refs/heads/*", ParseRefNameOptions::default()).is_err());
    }

    #[test]
    fn handles_very_long_names() {
        assert!(RefName::parse(&format!("refs/heads/{}", "a".repeat(100_000))).is_ok());
    }

    #[test]
    fn names_the_problem_in_the_message() {
        let err = RefName::parse("refs/heads/a~b").unwrap_err();
        assert_eq!(err.message().key, "error.refName.invalid");
        assert_eq!(
            err.message().param("problem"),
            Some(&gitaverse_kernel::MessageParam::Text(
                "contains \"~\"".to_owned()
            ))
        );
    }

    #[test]
    fn ref_kind_classifies_by_namespace() {
        let cases = [
            ("refs/heads/main", RefKind::Branch),
            ("refs/heads/refs/tags/x", RefKind::Branch),
            ("refs/remotes/origin/main", RefKind::RemoteBranch),
            ("refs/remotes/origin/HEAD", RefKind::RemoteBranch),
            ("refs/tags/v1", RefKind::Tag),
            ("refs/stash", RefKind::Stash),
            ("refs/stash/x", RefKind::Other),
            ("refs/notes/commits", RefKind::Note),
            ("refs/bisect/bad", RefKind::Internal),
            ("refs/replace/abc", RefKind::Internal),
            ("refs/original/refs/heads/main", RefKind::Internal),
            ("refs/worktree/x", RefKind::Internal),
            ("refs/gitaverse/undo", RefKind::Internal),
            ("refs/pull/1/head", RefKind::Other),
            ("refs/changes/1", RefKind::Other),
            ("foo/bar", RefKind::Other),
            ("refs/headsx/y", RefKind::Other),
        ];
        for (name, kind) in cases {
            assert_eq!(r(name).kind(), kind, "{name}");
        }
    }

    #[test]
    fn short_ref_strips_the_namespace() {
        let cases = [
            ("refs/heads/main", "main"),
            ("refs/heads/feature/x", "feature/x"),
            ("refs/remotes/origin/main", "origin/main"),
            ("refs/tags/v1", "v1"),
            ("refs/notes/commits", "commits"),
            ("refs/stash", "stash"),
            ("refs/pull/1/head", "pull/1/head"),
            ("foo/bar", "foo/bar"),
        ];
        for (name, short) in cases {
            assert_eq!(r(name).short(), short, "{name}");
        }
    }

    #[test]
    fn ref_kind_serialises_as_the_ts_strings() {
        assert_eq!(
            serde_json::to_value(RefKind::RemoteBranch).unwrap(),
            serde_json::json!("remoteBranch")
        );
    }
}

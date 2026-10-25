//! `git --version` parsing. Port of `format/git-version.ts`.

use gitaverse_kernel::Result;
use serde::{Deserialize, Serialize};

use crate::internal::errors::{Near, parse_fail};

/// A git version (`git version 2.43.0.windows.1` -> 2, 43, 0, raw `2.43.0.windows.1`).
/// Structurally identical to `GitVersion` of `gitaverse-ports` (this crate may not depend on
/// ports).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GitVersion {
    /// Major version.
    pub major: u32,
    /// Minor version.
    pub minor: u32,
    /// Patch version (0 when git printed none).
    pub patch: u32,
    /// The full version text after `git version `.
    pub raw: String,
}

/// 1 to 6 ASCII digits.
fn number(s: &str) -> Option<u32> {
    if (1..=6).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

/// Length of the leading run of ASCII digits of `s`, at most 6 (the pattern's `\d{1,6}` is
/// greedy but bounded; further digits belong to what follows).
fn digit_run(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).take(6).count()
}

/// Parses the output of `git --version`: `git version 2.43.0`, `git version 2.39.2 (Apple
/// Git-143)`, `git version 2.43.0.windows.1`, `git version 2.45.0.rc1`, `git version 2.40`
/// (patch 0). Leading and trailing whitespace (and a CRLF) is ignored; extra lines are not.
///
/// # Errors
///
/// `ParseError` for anything else.
pub fn parse_git_version(stdout: &str) -> Result<GitVersion> {
    let fail = || {
        parse_fail(
            "git --version",
            "not a git version line",
            None,
            Some(Near::Text(stdout)),
        )
    };
    // TS `String.trim` and the `^git version (\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?([^\r\n]*)$`
    // pattern.
    let line = stdout.trim();
    let Some(rest) = line.strip_prefix("git version ") else {
        return fail();
    };
    if rest.contains(['\r', '\n']) {
        return fail();
    }
    let major_len = digit_run(rest);
    let Some(major) = rest.get(..major_len).and_then(number) else {
        return fail();
    };
    let Some(after_major) = rest.get(major_len..).and_then(|s| s.strip_prefix('.')) else {
        return fail();
    };
    let minor_len = digit_run(after_major);
    let Some(minor) = after_major.get(..minor_len).and_then(number) else {
        return fail();
    };
    let mut tail = after_major.get(minor_len..).unwrap_or_default();
    let mut patch = None;
    if let Some(after_dot) = tail.strip_prefix('.') {
        let patch_len = digit_run(after_dot);
        // The optional group takes 1 to 6 digits; anything else stays in the free-text tail.
        if let Some(p) = after_dot.get(..patch_len).and_then(number) {
            patch = Some(p);
            tail = after_dot.get(patch_len..).unwrap_or_default();
        }
    }
    let raw = match patch {
        Some(p) => format!("{major}.{minor}.{p}{tail}"),
        None => format!("{major}.{minor}{tail}"),
    };
    Ok(GitVersion {
        major,
        minor,
        patch: patch.unwrap_or(0),
        raw: raw.trim().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::expect_parse_error;

    #[test]
    fn parses_git_version_lines() {
        let cases = [
            ("git version 2.43.0\n", 2, 43, 0, "2.43.0"),
            (
                "git version 2.39.2 (Apple Git-143)",
                2,
                39,
                2,
                "2.39.2 (Apple Git-143)",
            ),
            (
                "git version 2.43.0.windows.1\r\n",
                2,
                43,
                0,
                "2.43.0.windows.1",
            ),
            ("git version 2.45.0.rc1", 2, 45, 0, "2.45.0.rc1"),
            ("git version 2.40", 2, 40, 0, "2.40"),
            ("  git version 3.0.1  ", 3, 0, 1, "3.0.1"),
        ];
        for (text, major, minor, patch, raw) in cases {
            assert_eq!(
                parse_git_version(text).unwrap(),
                GitVersion {
                    major,
                    minor,
                    patch,
                    raw: raw.to_owned()
                },
                "{text:?}"
            );
        }
    }

    #[test]
    fn rejects_non_version_text() {
        for text in [
            "",
            "git version",
            "git version x.y",
            "hub version 2.43.0",
            "git version 2.43.0\nextra",
        ] {
            expect_parse_error(parse_git_version(text), "not a git version");
        }
    }
}

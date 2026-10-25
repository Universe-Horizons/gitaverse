//! Native repository paths, worktree-relative paths and repository ids. Port of
//! `model/paths.ts`.

use gitaverse_kernel::{Message, Result};
use unicode_normalization::UnicodeNormalization;

use super::errors::{has_control_char, invalid_argument};
use super::newtype::string_newtype;
use crate::js;

/// A native, absolute file system path (POSIX or Windows style).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoPath(String);

string_newtype!(RepoPath);

/// A path relative to a worktree root: forward slashes, no `.`/`..` segments, never absolute.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoRelativePath(String);

string_newtype!(RepoRelativePath);

/// Opaque identifier of an open repository (stable per common git dir).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoId(String);

string_newtype!(RepoId);

fn is_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

/// `^[A-Za-z]:[\\/]`
fn has_windows_drive(p: &str) -> bool {
    let mut chars = p.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(d), Some(':'), Some(s)) if d.is_ascii_alphabetic() && is_separator(s)
    )
}

/// `^\\\\[^\\/]+[\\/][^\\/]+`
fn is_unc_path(p: &str) -> bool {
    let Some(rest) = p.strip_prefix("\\\\") else {
        return false;
    };
    match rest.find(is_separator) {
        Some(server_len) if server_len > 0 => rest
            .get(server_len + 1..)
            .and_then(|share| share.chars().next())
            .is_some_and(|c| !is_separator(c)),
        _ => false,
    }
}

fn is_windows_style(p: &str) -> bool {
    has_windows_drive(p) || is_unc_path(p)
}

impl RepoPath {
    /// Parses an absolute native path. Accepts POSIX (`/a/b`), drive (`C:\a`, `C:/a`) and UNC
    /// (`\\server\share`) forms.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when empty, relative, or containing NUL.
    pub fn parse(s: &str) -> Result<Self> {
        if s.contains('\0') {
            return Err(invalid_argument(
                Message::new("error.repoPath.nul", "A path must not contain NUL."),
                s,
            ));
        }
        if !s.starts_with('/') && !is_windows_style(s) {
            return Err(invalid_argument(
                Message::new(
                    "error.repoPath.notAbsolute",
                    "A repository path must be absolute.",
                ),
                s,
            ));
        }
        // Absolute and NUL-free is the RepoPath invariant.
        Ok(Self(s.to_owned()))
    }

    /// Joins this worktree root and a relative path into a native path, using the root's own
    /// separator: `\` when the root contains one (`C:\repo`, `\\server\share`), otherwise `/`
    /// (POSIX roots and the forward-slash form git itself reports on Windows, e.g. `C:/repo`
    /// from `rev-parse --show-toplevel`), so the result never mixes separator styles. Never
    /// produces a doubled separator.
    #[must_use]
    pub fn join(&self, rel: &RepoRelativePath) -> Self {
        let base = self.as_str();
        let win = is_windows_style(base);
        let backslash = win && base.contains('\\');
        let trimmed = if win {
            base.trim_end_matches(is_separator)
        } else {
            base.trim_end_matches('/')
        };
        let (sep, tail) = if backslash {
            ('\\', rel.as_str().replace('/', "\\"))
        } else {
            ('/', rel.as_str().to_owned())
        };
        // A '/' root trims to '' and still yields '/<rel>'; otherwise the base stays absolute.
        // Both parts are NUL-free, so the result satisfies the RepoPath invariant.
        Self(format!("{trimmed}{sep}{tail}"))
    }
}

/// Options for [`RepoRelativePath::parse_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParseRepoRelativePathOptions {
    /// Input comes from a Windows path: `\` is a separator and a drive prefix (`C:`) is
    /// rejected. On POSIX a backslash is an ordinary file name character and is kept as is.
    pub windows: bool,
    /// Apply Unicode NFC normalisation (file names read from a file system, e.g. macOS NFD).
    pub nfc: bool,
}

impl RepoRelativePath {
    /// Normalises and validates a worktree-relative path with POSIX rules and no
    /// normalisation; see [`RepoRelativePath::parse_with`].
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when the path is empty (or only `.`), absolute, has a `..` segment, or
    /// contains NUL.
    pub fn parse(s: &str) -> Result<Self> {
        Self::parse_with(s, ParseRepoRelativePathOptions::default())
    }

    /// Normalises and validates a worktree-relative path: converts separators (Windows input),
    /// drops `.` segments, empty segments and a trailing `/`. Idempotent: parsing a result
    /// returns it.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when the path is empty (or only `.`), absolute, has a `..` segment, or
    /// contains NUL.
    pub fn parse_with(s: &str, options: ParseRepoRelativePathOptions) -> Result<Self> {
        if s.contains('\0') {
            return Err(invalid_argument(
                Message::new("error.repoRelativePath.nul", "A path must not contain NUL."),
                s,
            ));
        }
        let absolute = || {
            invalid_argument(
                Message::new(
                    "error.repoRelativePath.absolute",
                    "A path must be relative.",
                ),
                s,
            )
        };
        let mut text = if options.windows {
            s.replace('\\', "/")
        } else {
            s.to_owned()
        };
        let drive = |t: &str| {
            let mut chars = t.chars();
            matches!((chars.next(), chars.next()), (Some(d), Some(':')) if d.is_ascii_alphabetic())
        };
        if options.windows && drive(&text) {
            return Err(absolute());
        }
        if text.starts_with('/') {
            return Err(absolute());
        }
        if options.nfc {
            text = text.nfc().collect();
        }
        let mut segments: Vec<&str> = Vec::new();
        for seg in text.split('/') {
            if seg == ".." {
                return Err(invalid_argument(
                    Message::new(
                        "error.repoRelativePath.dotdot",
                        "A path must not contain \"..\" segments.",
                    ),
                    s,
                ));
            }
            if !seg.is_empty() && seg != "." {
                segments.push(seg);
            }
        }
        if segments.is_empty() {
            return Err(invalid_argument(
                Message::new("error.repoRelativePath.empty", "A path must not be empty."),
                s,
            ));
        }
        // Deviation from TS (PARITY.md): `./C:x` would normalise to `C:x`, which Windows reads
        // as drive-relative and which a second parse rejects. Rejecting it keeps the function
        // idempotent (the ported property found it).
        if options.windows && segments.first().is_some_and(|first| drive(first)) {
            return Err(absolute());
        }
        // Segments are non-empty, free of '.', '..' and NUL, joined with '/': the
        // RepoRelativePath invariant.
        Ok(Self(segments.join("/")))
    }
}

impl RepoId {
    /// Parses a repository id: non-empty, no control characters, no whitespace.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` otherwise.
    pub fn parse(s: &str) -> Result<Self> {
        if s.is_empty() || s.chars().any(js::is_js_whitespace) || has_control_char(s) {
            return Err(invalid_argument(
                Message::new(
                    "error.repoId.invalid",
                    "A repository id must be non-empty without whitespace.",
                ),
                s,
            ));
        }
        // Checked above: the RepoId invariant.
        Ok(Self(s.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;

    const WINDOWS: ParseRepoRelativePathOptions = ParseRepoRelativePathOptions {
        windows: true,
        nfc: false,
    };

    #[test]
    fn normalises_relative_paths_on_posix() {
        let cases = [
            ("a", "a"),
            ("a/b/c.txt", "a/b/c.txt"),
            ("./a", "a"),
            ("a/./b", "a/b"),
            ("a//b", "a/b"),
            ("a/b/", "a/b"),
            ("././a/", "a"),
            (
                "with space/\u{00e9} file.txt",
                "with space/\u{00e9} file.txt",
            ),
            (
                "\u{65e5}\u{672c}\u{8a9e}/\u{30d5}\u{30a1}\u{30a4}\u{30eb}",
                "\u{65e5}\u{672c}\u{8a9e}/\u{30d5}\u{30a1}\u{30a4}\u{30eb}",
            ),
            ("a\\b", "a\\b"),
            (".hidden/.git", ".hidden/.git"),
            ("...", "..."),
            ("a/..b", "a/..b"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                RepoRelativePath::parse(input).unwrap().as_str(),
                expected,
                "{input:?}"
            );
        }
    }

    #[test]
    fn converts_backslashes_for_windows_input() {
        assert_eq!(
            RepoRelativePath::parse_with("a\\b\\c.txt", WINDOWS).unwrap(),
            "a/b/c.txt"
        );
        assert_eq!(
            RepoRelativePath::parse_with("a\\\\b\\", WINDOWS).unwrap(),
            "a/b"
        );
    }

    #[test]
    fn rejects_dotdot_segments_both_separators_on_windows() {
        for s in ["..", "../a", "a/..", "a/../b", "a/b/../../.."] {
            assert!(RepoRelativePath::parse(s).is_err(), "{s}");
        }
        assert!(RepoRelativePath::parse_with("a\\..\\b", WINDOWS).is_err());
        assert!(RepoRelativePath::parse("a\\..\\b").is_ok());
    }

    #[test]
    fn rejects_absolute_paths() {
        assert!(RepoRelativePath::parse("/etc/passwd").is_err());
        assert!(RepoRelativePath::parse_with("\\\\server\\share", WINDOWS).is_err());
        assert!(RepoRelativePath::parse_with("C:\\x", WINDOWS).is_err());
        assert!(RepoRelativePath::parse_with("C:/x", WINDOWS).is_err());
        assert!(RepoRelativePath::parse_with("\\x", WINDOWS).is_err());
        // On POSIX a colon is an ordinary character.
        assert!(RepoRelativePath::parse("C:/x").is_ok());
    }

    #[test]
    fn rejects_a_drive_prefix_that_only_appears_after_normalisation() {
        // Rust-only (found by `parse_repo_relative_path_is_idempotent`): TS accepts these as
        // `A:` / `C:x`, which a second parse rejects.
        for s in ["./A:", ".\\C:x", "//./C:\\x"] {
            let err = RepoRelativePath::parse_with(s, WINDOWS).unwrap_err();
            assert_eq!(
                err.message().key,
                "error.repoRelativePath.absolute",
                "{s:?}"
            );
        }
        assert_eq!(RepoRelativePath::parse("./A:").unwrap().as_str(), "A:");
        assert_eq!(
            RepoRelativePath::parse_with("./a/C:", WINDOWS)
                .unwrap()
                .as_str(),
            "a/C:"
        );
    }

    #[test]
    fn rejects_empty_paths() {
        for s in ["", ".", "./", "//", "./."] {
            let err = RepoRelativePath::parse(s).unwrap_err();
            assert_eq!(err.code(), ErrorCode::InvalidArgument, "{s:?}");
        }
    }

    #[test]
    fn rejects_nul() {
        assert!(RepoRelativePath::parse("a\0b").is_err());
    }

    #[test]
    fn applies_nfc_only_on_request() {
        let nfd = "e\u{0301}.txt";
        assert_eq!(RepoRelativePath::parse(nfd).unwrap(), nfd);
        let nfc = ParseRepoRelativePathOptions {
            windows: false,
            nfc: true,
        };
        assert_eq!(
            RepoRelativePath::parse_with(nfd, nfc).unwrap(),
            "\u{00e9}.txt"
        );
    }

    #[test]
    fn handles_very_deep_paths() {
        let deep = vec!["d"; 5000].join("/");
        assert_eq!(RepoRelativePath::parse(&deep).unwrap(), deep.as_str());
    }

    #[test]
    fn accepts_absolute_repo_paths() {
        for s in [
            "/",
            "/home/u/repo",
            "/with space/r",
            "C:\\Users\\u\\repo",
            "C:/Users/u",
            "\\\\srv\\share\\r",
        ] {
            assert_eq!(RepoPath::parse(s).unwrap(), s);
        }
    }

    #[test]
    fn rejects_relative_or_broken_repo_paths() {
        for s in [
            "",
            "relative/path",
            "./x",
            "~/x",
            "C:",
            "C:x",
            "\\\\",
            "/a\0b",
        ] {
            assert!(RepoPath::parse(s).is_err(), "{s:?}");
        }
    }

    #[test]
    fn join_repo_path_joins() {
        let rel = RepoRelativePath::parse("src/a b.ts").unwrap();
        let cases = [
            ("/repo", "/repo/src/a b.ts"),
            ("/repo/", "/repo/src/a b.ts"),
            ("/repo///", "/repo/src/a b.ts"),
            ("/", "/src/a b.ts"),
            ("C:\\repo", "C:\\repo\\src\\a b.ts"),
            ("C:\\repo\\", "C:\\repo\\src\\a b.ts"),
            ("C:\\", "C:\\src\\a b.ts"),
            // git on Windows reports roots with forward slashes; the join keeps that style.
            ("C:/repo", "C:/repo/src/a b.ts"),
            ("C:/repo/", "C:/repo/src/a b.ts"),
            ("C:/", "C:/src/a b.ts"),
            ("\\\\srv\\share\\r", "\\\\srv\\share\\r\\src\\a b.ts"),
        ];
        for (base, expected) in cases {
            assert_eq!(
                RepoPath::parse(base).unwrap().join(&rel),
                expected,
                "{base:?}"
            );
        }
    }

    #[test]
    fn parse_repo_id_accepts_opaque_tokens() {
        assert_eq!(RepoId::parse("repo-1").unwrap(), "repo-1");
        assert_eq!(RepoId::parse("a1b2").unwrap(), "a1b2");
    }

    #[test]
    fn parse_repo_id_rejects_empty_whitespace_and_control() {
        for s in ["", " ", "a b", "a\nb", "a\0b", "a\u{3000}b"] {
            assert!(RepoId::parse(s).is_err(), "{s:?}");
        }
    }
}

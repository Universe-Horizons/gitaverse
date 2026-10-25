//! A located git installation, its version and capabilities (architecture.md §11, ADR-0002:
//! minimum git 2.39). Port of `locate/installation.ts`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::PathBuf;

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{GitCapabilities, GitVersion, Platform};
use serde::{Deserialize, Serialize};

use crate::command::EnvPolicy;

/// The oldest git the core supports (2.39.0).
pub fn minimum_git_version() -> GitVersion {
    GitVersion {
        major: 2,
        minor: 39,
        patch: 0,
        raw: "2.39.0".to_owned(),
    }
}

/// A git executable the core can run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitInstallation {
    /// Absolute path of the executable.
    pub executable: PathBuf,
    /// Its version.
    pub version: GitVersion,
    /// Static capabilities of that version on this platform.
    pub capabilities: GitCapabilities,
    /// The inherited environment a child may see, already filtered through the allowlist
    /// ([`filter_inherited_env`](crate::filter_inherited_env)). The builder adds pinned
    /// variables and extras to it.
    pub env: BTreeMap<String, String>,
    /// The host platform (environment names are case-insensitive on Windows).
    pub platform: Platform,
    /// How `env` was filtered (the builder re-applies it and pins `GIT_TRACE_REDACT=1` when the
    /// trace opt-in is on).
    pub env_policy: EnvPolicy,
}

/// Reference storage backend of a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefFormat {
    /// Loose files and `packed-refs`.
    Files,
    /// The reftable backend.
    Reftable,
}

/// Per-repository facts probed by [`GitLocator::probe_repo`](crate::GitLocator::probe_repo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoCapabilities {
    /// Hash algorithm.
    pub object_format: ObjectFormat,
    /// A commit-graph file or chain exists under `objects/info`.
    pub has_commit_graph: bool,
    /// The (tip) commit-graph carries changed-path Bloom filters (`BIDX`/`BDAT` chunks).
    pub changed_paths_bloom: bool,
    /// Reference storage backend.
    pub ref_format: RefFormat,
    /// The repository is shallow (`shallow` file present).
    pub is_shallow: bool,
}

fn version_parse_error(line: &str) -> AppError {
    let shown: String = line.chars().take(200).collect();
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.git.versionParse",
            "Cannot read the git version from \"{text}\".",
        )
        .with_param("text", shown),
    )
}

/// JavaScript's line terminators: `.` and `$` (without the `m` flag) stop at them.
fn is_js_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Splits leading ASCII digits off `s`.
fn leading_digits(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s.split_at(end)
}

/// Parses the first line of `git --version` output, e.g. `git version 2.43.0`,
/// `git version 2.39.3 (Apple Git-145)`, `git version 2.45.1.windows.1`,
/// `git version 2.44.0.rc1`.
///
/// # Errors
///
/// `ParseError` when the text is not a git version line.
pub fn parse_git_version(output: &str) -> Result<GitVersion> {
    let first = output.split('\n').next().unwrap_or("");
    let first = first.strip_suffix('\r').unwrap_or(first);
    let line = first.trim();
    let fail = || version_parse_error(line);
    let rest = line.strip_prefix("git version ").ok_or_else(fail)?;
    let (major, rest) = leading_digits(rest);
    let rest = rest.strip_prefix('.').ok_or_else(fail)?;
    let (minor, rest) = leading_digits(rest);
    if major.is_empty() || minor.is_empty() {
        return Err(fail());
    }
    let (patch, rest) = match rest.strip_prefix('.') {
        Some(after) => match leading_digits(after) {
            ("", _) => ("", rest),
            (digits, tail) => (digits, tail),
        },
        None => ("", rest),
    };
    // `(\S*)(.*)$` without the `m` flag: the rest of the line, which must hold no terminator.
    if rest.chars().any(is_js_line_terminator) {
        return Err(fail());
    }
    let number = |digits: &str| digits.parse::<u32>().map_err(|_| fail());
    Ok(GitVersion {
        major: number(major)?,
        minor: number(minor)?,
        patch: if patch.is_empty() { 0 } else { number(patch)? },
        raw: line["git version ".len()..].trim().to_owned(),
    })
}

/// Orders two versions by `major.minor.patch`.
pub fn compare_git_versions(a: &GitVersion, b: &GitVersion) -> Ordering {
    (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch))
}

/// True when `v >= major.minor.patch`.
pub fn git_at_least(v: &GitVersion, major: u32, minor: u32, patch: u32) -> bool {
    (v.major, v.minor, v.patch) >= (major, minor, patch)
}

/// Capability set of a git version on a platform (static facts only; no repository probes).
pub fn capabilities_for(
    version: &GitVersion,
    executable: impl Into<PathBuf>,
    platform: Platform,
) -> GitCapabilities {
    GitCapabilities {
        version: version.clone(),
        // %(ahead-behind:<ref>) in for-each-ref needs git 2.41.
        ahead_behind_format: git_at_least(version, 2, 41, 0),
        // --ref-format=reftable needs git 2.45.
        reftable: git_at_least(version, 2, 45, 0),
        // The built-in fsmonitor daemon exists on Windows and macOS since git 2.36.
        fsmonitor_builtin: platform != Platform::Linux && git_at_least(version, 2, 36, 0),
        // Cone-mode sparse checkout is stable since 2.27 (below our minimum, kept for
        // completeness).
        sparse_cone: git_at_least(version, 2, 27, 0),
        executable: executable.into(),
    }
}

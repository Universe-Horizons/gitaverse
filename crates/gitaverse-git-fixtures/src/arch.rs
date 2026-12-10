//! The shop of the architecture fixtures as a real repository (F-196, F-199, Rust addition):
//! the three versions under `crates/gitaverse-arch-detect/tests/fixtures/polyglot/{v1,v2,v3}`,
//! committed one after the other on `main`, for the change-over-time tests and the demos.
//!
//! Built with [`run_git_ok`] in a directory the caller owns, like [`crate::workspace_folder`]:
//! nothing is deleted when a value is dropped. The fixture's `truth.json` (the hand-written
//! expectations of its tests) is not committed. Dates come from the fixture counter, or from the
//! caller; these functions never read the clock, so the same dates give the same commit ids on
//! every machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gitaverse_kernel::Result;

use crate::dates::{DateSequence, format_fixture_date};
use crate::env::FixtureEnv;
use crate::error::{IoContext, invalid};
use crate::git_runner::{GitRun, GitRunOptions, run_git_ok, text};

/// The versions of the shop, oldest first.
const VERSIONS: [&str; 3] = ["v1", "v2", "v3"];

/// The file of a fixture that holds its expectations, never committed.
const TRUTH: &str = "truth.json";

/// The commits of [`polyglot_history`]: v1, v2 and v3, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchHistory {
    /// The commit ids of v1, v2 and v3 (tags `v1` and `v2` name the first two).
    pub commits: [String; 3],
}

/// `crates/gitaverse-arch-detect/tests/fixtures/polyglot/<version>` (`v1`, `v2` or `v3`) of
/// this workspace.
pub fn polyglot_dir(version: &str) -> PathBuf {
    gitaverse_test_support::workspace_root()
        .join("crates/gitaverse-arch-detect/tests/fixtures/polyglot")
        .join(version)
}

/// Copies the files and folders below `from` into `to` (created when missing), overwriting
/// files of the same name. Symbolic links are not followed or copied.
///
/// # Errors
///
/// `Io` when a folder cannot be read or a file cannot be copied.
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).ctx("create directory", to)?;
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(from)
        .ctx("read directory", from)?
        .filter_map(std::result::Result::ok)
        .collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let kind = entry.file_type().ctx("read file type", &entry.path())?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).ctx("copy", &target)?;
        }
    }
    Ok(())
}

/// Runs git in `root`, with `date` (Unix seconds) as author and committer date when given.
fn git(env: &FixtureEnv, root: &Path, args: &[&str], date: Option<i64>) -> Result<GitRun> {
    let mut vars: BTreeMap<String, String> = env.env().clone();
    if let Some(seconds) = date {
        let d = format_fixture_date(seconds);
        vars.insert("GIT_AUTHOR_DATE".to_owned(), d.clone());
        vars.insert("GIT_COMMITTER_DATE".to_owned(), d);
    }
    let options = GitRunOptions {
        cwd: Some(root),
        ..GitRunOptions::new(&vars)
    };
    run_git_ok(env.git(), args, &options)
}

/// An empty repository at `root` (absent or empty) on `main`.
fn init(env: &FixtureEnv, root: &Path) -> Result<()> {
    if root.exists() {
        let mut entries = std::fs::read_dir(root).ctx("read directory", root)?;
        if entries.next().is_some() {
            return Err(invalid(format!(
                "{} must be absent or an empty directory",
                root.display()
            )));
        }
    }
    std::fs::create_dir_all(root).ctx("create directory", root)?;
    git(env, root, &["init", "-q"], None)?;
    git(
        env,
        root,
        &["symbolic-ref", "HEAD", "refs/heads/main"],
        None,
    )?;
    Ok(())
}

/// Replaces the work tree of `root` (everything but `.git`) with the shop's `version` and commits
/// it at `date`; returns the commit id.
fn commit_version(env: &FixtureEnv, root: &Path, version: &str, date: i64) -> Result<String> {
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(root)
        .ctx("read directory", root)?
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_name() != ".git")
        .collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        let path = e.path();
        if e.file_type().ctx("read file type", &path)?.is_dir() {
            std::fs::remove_dir_all(&path).ctx("remove directory", &path)?;
        } else {
            std::fs::remove_file(&path).ctx("remove file", &path)?;
        }
    }
    copy_tree(&polyglot_dir(version), root)?;
    let truth = root.join(TRUTH);
    if truth.exists() {
        std::fs::remove_file(&truth).ctx("remove file", &truth)?;
    }
    git(env, root, &["add", "-A"], None)?;
    git(
        env,
        root,
        &["commit", "-q", "-m", &format!("Shop {version}")],
        Some(date),
    )?;
    Ok(text(&git(env, root, &["rev-parse", "HEAD"], None)?))
}

/// The shop's `version` (`v1`, `v2` or `v3`) committed once on `main` in `root`, which must be
/// absent or empty, at the fixture counter's first date.
///
/// # Errors
///
/// `InvalidArgument` when `root` is in use or `version` is not a version of the shop; `Io` when a
/// file cannot be copied; `GitFailed` when a git command fails.
pub fn polyglot_repo(env: impl Into<FixtureEnv>, root: &Path, version: &str) -> Result<()> {
    polyglot_repo_at(env, root, version, DateSequence::new().peek_seconds())
}

/// [`polyglot_repo`] with the commit dated at `date` (Unix seconds).
///
/// # Errors
///
/// As [`polyglot_repo`].
pub fn polyglot_repo_at(
    env: impl Into<FixtureEnv>,
    root: &Path,
    version: &str,
    date: i64,
) -> Result<()> {
    if !VERSIONS.contains(&version) {
        return Err(invalid(format!(
            "{version} is not a version of the shop (v1, v2 or v3)"
        )));
    }
    let env = env.into();
    init(&env, root)?;
    commit_version(&env, root, version, date)?;
    Ok(())
}

/// The shop's history in `root` (absent or empty): v1, v2 and v3 as three commits on `main`,
/// each replacing the tree, with tags `v1` and `v2` on the first two, dated by the fixture
/// counter, so the commit ids are the same on every machine.
///
/// # Errors
///
/// As [`polyglot_repo`].
pub fn polyglot_history(env: impl Into<FixtureEnv>, root: &Path) -> Result<ArchHistory> {
    let mut dates = DateSequence::new();
    let mut at = [0_i64; 3];
    for d in &mut at {
        *d = dates.peek_seconds();
        let _ = dates.next();
    }
    polyglot_history_at(env, root, at)
}

/// [`polyglot_history`] with the three commits dated at `dates` (Unix seconds, oldest first).
///
/// # Errors
///
/// As [`polyglot_repo`].
pub fn polyglot_history_at(
    env: impl Into<FixtureEnv>,
    root: &Path,
    dates: [i64; 3],
) -> Result<ArchHistory> {
    let env = env.into();
    init(&env, root)?;
    let mut commits: [String; 3] = Default::default();
    for (i, (version, date)) in VERSIONS.iter().zip(dates).enumerate() {
        let id = commit_version(&env, root, version, date)?;
        if i < 2 {
            git(&env, root, &["tag", version], None)?;
        }
        if let Some(slot) = commits.get_mut(i) {
            *slot = id;
        }
    }
    Ok(ArchHistory { commits })
}

//! A built repository (port of `repo.ts` and the `Repo` interface of `types.ts`).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::{AppError, Result};

use crate::dates::DateSequence;
use crate::env::FixtureEnv;
use crate::error::{IoContext as _, git_failed, invalid};
use crate::fs_utils::{keep_temporary_files, remove_with_retry};
use crate::git_runner::{GitRun, GitRunOptions, run_git, text};
use crate::state::{ObservableState, ScenarioData, observable_state, snapshot_of};

/// The result of [`Repo::git`] (TypeScript `GitCallResult`).
pub type GitCallResult = GitRun;

/// Options of [`Repo::git_with`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitCallOptions {
    /// Bytes written to git's stdin.
    pub stdin: Option<Vec<u8>>,
    /// Working directory instead of the repository path.
    pub cwd: Option<PathBuf>,
    /// Return the result instead of failing on a non-zero exit status. Use it when the command
    /// is expected to fail (or may fail) and the test inspects `code` and `stderr`.
    pub expect_fail: bool,
}

impl GitCallOptions {
    /// Options with `expect_fail` set.
    pub fn expect_fail() -> Self {
        Self {
            expect_fail: true,
            ..Self::default()
        }
    }

    /// Options with `stdin` set.
    pub fn stdin(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            stdin: Some(bytes.into()),
            ..Self::default()
        }
    }

    /// Options with `cwd` set.
    pub fn cwd(dir: impl Into<PathBuf>) -> Self {
        Self {
            cwd: Some(dir.into()),
            ..Self::default()
        }
    }
}

/// Internal options of [`Repo::run`].
#[derive(Debug, Default)]
pub(crate) struct RunOptions<'a> {
    pub(crate) cwd: Option<&'a Path>,
    pub(crate) stdin: Option<&'a [u8]>,
    /// Overrides of the fixture environment.
    pub(crate) extra_env: &'a [(&'a str, &'a str)],
    pub(crate) allow_fail: bool,
}

type Cleanup = Box<dyn FnOnce() -> Result<()> + Send + Sync>;

/// The parts a [`Repo`] is made of (the TypeScript `RepoImplInit`).
pub(crate) struct RepoParts {
    pub(crate) env: FixtureEnv,
    pub(crate) path: PathBuf,
    pub(crate) bare: bool,
    pub(crate) object_format: ObjectFormat,
    pub(crate) labels: BTreeMap<String, String>,
    pub(crate) dates: DateSequence,
    /// Directories removed by `dispose()` besides the repository itself.
    pub(crate) owned_dirs: Vec<PathBuf>,
    /// Repositories (submodule sources) disposed together with this one.
    pub(crate) children: Vec<Repo>,
    pub(crate) remotes: BTreeMap<String, PathBuf>,
}

/// A real-git repository built by [`RepoFixture`](crate::RepoFixture) (the worktree, or the bare
/// directory for bare repositories).
///
/// Dropping it removes the repository, its worktrees, bare remotes and submodule sources (as
/// TypeScript's `dispose()`), unless `GITAVERSE_TEST_KEEP_TMP=1`; [`Repo::dispose`] does the same
/// and reports failures.
pub struct Repo {
    env: FixtureEnv,
    path: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    object_format: ObjectFormat,
    bare: bool,
    remotes: BTreeMap<String, PathBuf>,
    labels: BTreeMap<String, String>,
    dates: Mutex<DateSequence>,
    owned_dirs: Vec<PathBuf>,
    children: Vec<Repo>,
    cleanups: Vec<Cleanup>,
    disposed: bool,
}

impl fmt::Debug for Repo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Repo")
            .field("path", &self.path)
            .field("git_dir", &self.git_dir)
            .field("object_format", &self.object_format)
            .field("bare", &self.bare)
            .field("labels", &self.labels)
            .field("remotes", &self.remotes)
            .finish_non_exhaustive()
    }
}

/// Resolves a repository-relative path, refusing anything that escapes the repository.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) for an empty or
/// absolute path, a drive-letter path, or a path that resolves outside `root` (or to `root`
/// itself).
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let drive =
        rel.len() >= 2 && rel.as_bytes()[0].is_ascii_alphabetic() && rel.as_bytes()[1] == b':';
    if rel.is_empty() || Path::new(rel).is_absolute() || rel.starts_with('/') || drive {
        return Err(invalid(format!(
            "path must be repository-relative: {rel:?}"
        )));
    }
    let mut abs = root.to_path_buf();
    let mut depth = 0usize;
    for segment in rel.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if depth == 0 {
                    return Err(invalid(format!("path escapes the repository: {rel}")));
                }
                abs.pop();
                depth -= 1;
            }
            s => {
                // A segment such as `a\..\..` would be one component on Unix and three on
                // Windows; refuse anything that is not a single normal component.
                let mut components = Path::new(s).components();
                if !matches!(
                    (components.next(), components.next()),
                    (Some(Component::Normal(_)), None)
                ) {
                    return Err(invalid(format!("path escapes the repository: {rel}")));
                }
                abs.push(s);
                depth += 1;
            }
        }
    }
    if depth == 0 {
        return Err(invalid(format!("path escapes the repository: {rel}")));
    }
    Ok(abs)
}

impl Repo {
    pub(crate) fn from_parts(parts: RepoParts) -> Self {
        Self {
            env: parts.env,
            git_dir: PathBuf::new(),
            common_dir: PathBuf::new(),
            path: parts.path,
            object_format: parts.object_format,
            bare: parts.bare,
            remotes: parts.remotes,
            labels: parts.labels,
            dates: Mutex::new(parts.dates),
            owned_dirs: parts.owned_dirs,
            children: parts.children,
            cleanups: Vec::new(),
            disposed: false,
        }
    }

    /// Takes the parts out without disposing anything (the stage repository of a bare build
    /// hands its directories to the bare repository).
    pub(crate) fn into_parts(mut self) -> (RepoParts, Vec<Cleanup>) {
        self.disposed = true;
        let dates = std::mem::take(self.dates.get_mut().unwrap_or_else(PoisonError::into_inner));
        let parts = RepoParts {
            env: self.env.clone(),
            path: std::mem::take(&mut self.path),
            bare: self.bare,
            object_format: self.object_format,
            labels: std::mem::take(&mut self.labels),
            dates,
            owned_dirs: std::mem::take(&mut self.owned_dirs),
            children: std::mem::take(&mut self.children),
            remotes: std::mem::take(&mut self.remotes),
        };
        (parts, std::mem::take(&mut self.cleanups))
    }

    /// Reads `git_dir` and `common_dir` from git; called once after `init`.
    pub(crate) fn resolve_dirs(&mut self) -> Result<()> {
        let gd = self.run(&["rev-parse", "--absolute-git-dir"], &RunOptions::default())?;
        let cd = self.run(
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            &RunOptions::default(),
        )?;
        self.git_dir = PathBuf::from(text(&gd));
        self.common_dir = PathBuf::from(text(&cd));
        Ok(())
    }

    /// Runs git with the fixture environment plus `o.extra_env`, failing on a non-zero exit
    /// status unless `o.allow_fail`.
    pub(crate) fn run(&self, args: &[&str], o: &RunOptions<'_>) -> Result<GitRun> {
        let env;
        let env_ref = if o.extra_env.is_empty() {
            self.env.env()
        } else {
            let mut merged = self.env.env().clone();
            for (k, v) in o.extra_env {
                merged.insert((*k).to_owned(), (*v).to_owned());
            }
            env = merged;
            &env
        };
        let cwd = o.cwd.unwrap_or(&self.path);
        let r = run_git(
            self.env.git(),
            args,
            &GitRunOptions {
                cwd: Some(cwd),
                env: env_ref,
                stdin: o.stdin,
                timeout: None,
            },
        )?;
        if r.code != 0 && !o.allow_fail {
            return Err(git_failed(
                format!(
                    "git {} failed with exit code {} in {}: {}",
                    args.join(" "),
                    r.code,
                    cwd.display(),
                    r.stderr.trim()
                ),
                args,
                r.code,
                &r.stderr,
            ));
        }
        Ok(r)
    }

    pub(crate) fn labels_mut(&mut self) -> &mut BTreeMap<String, String> {
        &mut self.labels
    }

    pub(crate) fn remotes_mut(&mut self) -> &mut BTreeMap<String, PathBuf> {
        &mut self.remotes
    }

    pub(crate) fn owned_dirs_mut(&mut self) -> &mut Vec<PathBuf> {
        &mut self.owned_dirs
    }

    pub(crate) fn children_mut(&mut self) -> &mut Vec<Repo> {
        &mut self.children
    }

    /// The worktree, or the repository directory itself when bare (native, absolute).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The git directory (`<path>/.git`, or `path` when bare).
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// The common git directory (shared by linked worktrees).
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// The exact environment git runs with (the fixture environment's).
    pub fn env(&self) -> &BTreeMap<String, String> {
        self.env.env()
    }

    /// The fixture environment this repository lives in.
    pub fn fixture_env(&self) -> &FixtureEnv {
        &self.env
    }

    /// The git executable the fixture environment uses.
    pub fn git_executable(&self) -> &OsStr {
        self.env.git()
    }

    /// Object format of this repository.
    pub fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    /// True for bare repositories.
    pub fn is_bare(&self) -> bool {
        self.bare
    }

    /// Remote name to the on-disk path of the bare repository created by
    /// [`RepoFixtureBuilder::remote`](crate::RepoFixtureBuilder::remote).
    pub fn remotes(&self) -> &BTreeMap<String, PathBuf> {
        &self.remotes
    }

    /// Every commit label (given to `commit`, `merge`, `conflict` or `submodule`) to its id.
    pub fn labels(&self) -> &BTreeMap<String, String> {
        &self.labels
    }

    /// Object id of a commit label.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) naming the
    /// known labels when `label` is unknown.
    pub fn try_oid(&self, label: &str) -> Result<&str> {
        self.labels.get(label).map(String::as_str).ok_or_else(|| {
            let known: Vec<&str> = self.labels.keys().map(String::as_str).collect();
            let known = if known.is_empty() {
                "none".to_owned()
            } else {
                known.join(", ")
            };
            invalid(format!("unknown label {label:?} (known: {known})"))
        })
    }

    /// Object id of a commit label. Panics, like a failed assertion, when the label is unknown
    /// (see [`Self::try_oid`]).
    pub fn oid(&self, label: &str) -> &str {
        match self.try_oid(label) {
            Ok(oid) => oid,
            Err(e) => panic!("{}", e.message().fallback),
        }
    }

    /// Runs `git <args>` in the repository with the fixture environment.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::GitFailed`](gitaverse_kernel::ErrorCode::GitFailed) (TypeScript
    /// `GitFixtureError`) when git exits non-zero; spawn errors as
    /// [`run_git`](crate::run_git).
    pub fn git(&self, args: &[&str]) -> Result<GitCallResult> {
        self.git_with(args, &GitCallOptions::default())
    }

    /// [`Self::git`] with stdin, another working directory, or `expect_fail` (return the
    /// result whatever the exit status).
    ///
    /// # Errors
    ///
    /// As [`Self::git`], except that a non-zero exit status is returned when `expect_fail`.
    pub fn git_with(&self, args: &[&str], o: &GitCallOptions) -> Result<GitCallResult> {
        self.run(
            args,
            &RunOptions {
                cwd: o.cwd.as_deref(),
                stdin: o.stdin.as_deref(),
                extra_env: &[],
                allow_fail: o.expect_fail,
            },
        )
    }

    /// Writes `content` to the repository-relative path `rel`, creating parent directories.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) when `rel`
    /// escapes the repository (see [`safe_join`]); [`ErrorCode::Io`](gitaverse_kernel::ErrorCode::Io)
    /// when writing fails.
    pub fn write_file(&self, rel: &str, content: impl AsRef<[u8]>) -> Result<()> {
        let abs = safe_join(&self.path, rel)?;
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent).ctx("create directory", parent)?;
        }
        std::fs::write(&abs, content).ctx("write", &abs)
    }

    /// Deletes the file or directory tree at `rel`; a missing path is not an error.
    ///
    /// # Errors
    ///
    /// As [`Self::write_file`].
    pub fn delete_file(&self, rel: &str) -> Result<()> {
        let abs = safe_join(&self.path, rel)?;
        crate::fs_utils::remove_tree(&abs).ctx("remove", &abs)
    }

    /// The observable state (see [`observable_state`]).
    ///
    /// # Errors
    ///
    /// As [`observable_state`].
    pub fn state(&self) -> Result<ObservableState> {
        observable_state(self)
    }

    /// The full plain-data description, with this repository's labels.
    ///
    /// # Errors
    ///
    /// As [`observable_state`].
    pub fn snapshot(&self) -> Result<ScenarioData> {
        snapshot_of(self, self.labels.clone())
    }

    /// Next date of this repository's counter (continuing the build's), for commits made
    /// outside the builder.
    pub fn next_date(&self) -> String {
        self.dates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next()
    }

    /// Additive: runs `cleanup` when the repository is disposed, together with its children
    /// (before its directories are removed). A failing cleanup does not stop the others; its
    /// error is reported by [`Self::dispose`].
    pub fn on_dispose(&mut self, cleanup: impl FnOnce() -> Result<()> + Send + Sync + 'static) {
        self.cleanups.push(Box::new(cleanup));
    }

    /// Removes the repository, its worktrees, bare remotes and submodule sources (retrying busy
    /// files). Best effort: every directory is attempted and the first failure is returned at the
    /// end. Idempotent; dropping the repository does the same and ignores failures. Nothing is
    /// removed when `GITAVERSE_TEST_KEEP_TMP=1`.
    ///
    /// # Errors
    ///
    /// The first failure: a child's or a cleanup's error, or
    /// [`ErrorCode::Io`](gitaverse_kernel::ErrorCode::Io) from a removal.
    pub fn dispose(&mut self) -> Result<()> {
        if self.disposed {
            return Ok(());
        }
        self.disposed = true;
        let mut failure: Option<AppError> = None;
        let mut attempt = |r: Result<()>| {
            if let Err(e) = r
                && failure.is_none()
            {
                failure = Some(e);
            }
        };
        for mut child in std::mem::take(&mut self.children) {
            attempt(child.dispose());
        }
        for cleanup in std::mem::take(&mut self.cleanups) {
            attempt(cleanup());
        }
        if !keep_temporary_files() {
            attempt(remove_with_retry(&self.path));
            for dir in &self.owned_dirs {
                attempt(remove_with_retry(dir));
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = self.dispose();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::ErrorCode;

    #[test]
    fn safe_join_accepts_nested_relative_paths() {
        let root = Path::new("/r/repo");
        assert_eq!(
            safe_join(root, "a/b.txt").unwrap(),
            Path::new("/r/repo/a/b.txt")
        );
        assert_eq!(safe_join(root, "a/../b").unwrap(), Path::new("/r/repo/b"));
        assert_eq!(safe_join(root, "./a").unwrap(), Path::new("/r/repo/a"));
    }

    #[test]
    fn safe_join_refuses_absolute_empty_and_escaping_paths() {
        let root = Path::new("/r/repo");
        for (rel, needle) in [
            ("", "relative"),
            ("/abs", "relative"),
            ("C:/x", "relative"),
            ("c:x", "relative"),
            ("../evil", "escapes"),
            ("a/../../evil", "escapes"),
            (".", "escapes"),
            ("a/..", "escapes"),
        ] {
            let e = safe_join(root, rel).unwrap_err();
            assert_eq!(e.code(), ErrorCode::InvalidArgument, "{rel}");
            assert!(e.to_string().contains(needle), "{rel}: {e}");
        }
    }

    #[test]
    fn git_call_options_constructors() {
        assert!(GitCallOptions::expect_fail().expect_fail);
        assert_eq!(GitCallOptions::stdin("x").stdin.as_deref(), Some(&b"x"[..]));
        assert_eq!(
            GitCallOptions::cwd("/w").cwd.as_deref(),
            Some(Path::new("/w"))
        );
    }

    fn fake_repo(labels: &[(&str, &str)]) -> Repo {
        let mut repo = Repo::from_parts(RepoParts {
            env: FixtureEnv::new("/nowhere", "/nowhere/home", "git", BTreeMap::new()),
            path: PathBuf::from("/nowhere/repos/x"),
            bare: false,
            object_format: ObjectFormat::Sha1,
            labels: labels
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            dates: DateSequence::new(),
            owned_dirs: Vec::new(),
            children: Vec::new(),
            remotes: BTreeMap::new(),
        });
        // Nothing on disk belongs to it.
        repo.disposed = true;
        repo
    }

    #[test]
    fn oid_names_the_known_labels_when_a_label_is_unknown() {
        let repo = fake_repo(&[("a", "1111")]);
        assert_eq!(repo.oid("a"), "1111");
        let e = repo.try_oid("zzz").unwrap_err();
        assert!(
            e.to_string().contains("unknown label \"zzz\" (known: a)"),
            "{e}"
        );
        let empty = fake_repo(&[]);
        assert!(
            empty
                .try_oid("a")
                .unwrap_err()
                .to_string()
                .contains("known: none")
        );
        let panic = std::panic::catch_unwind(|| fake_repo(&[]).oid("a").to_owned());
        assert!(panic.is_err());
    }

    #[test]
    fn next_date_continues_the_sequence_and_debug_names_the_path() {
        let repo = fake_repo(&[]);
        assert_eq!(repo.next_date(), "2024-01-01T00:00:00+0000");
        assert_eq!(repo.next_date(), "2024-01-01T00:01:00+0000");
        assert!(format!("{repo:?}").contains("/nowhere/repos/x"));
    }
}

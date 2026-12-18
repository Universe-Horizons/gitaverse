//! Repositories in a folder (F-195, Rust addition): a bounded, breadth-first scan of a folder
//! for the repositories below it, and a summary of each (branch, uncommitted changes, last
//! commit) read on short-lived background sessions. The folder home of the window lists them
//! through the `folders.scan` and `folders.repos` API methods.
//!
//! The scan follows the rules of the synced-folder scan ([`scan_for_repositories`], which keeps
//! its TypeScript shape and is not changed): breadth first, names in UTF-16 code-unit order, a
//! repository is never searched further, symbolic links are never followed. It adds what a
//! person browsing a folder needs: the kind of each repository (linked worktree, submodule
//! checkout, bare), the path relative to the folder, the skipping of generated folders and
//! macOS packages, one row per real folder, and progress while it runs.
//!
//! [`scan_for_repositories`]: crate::scan_for_repositories

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_app_session::{RepositorySession, SessionVisibility};
use gitaverse_domain::{HeadKind, WorkingTreeStatus};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Priority, Result};
use gitaverse_ports::{DirEntry, FileKind, FileSystemPort};
use serde::{Deserialize, Serialize};

use crate::call::call_of;
use crate::errors::{fail, js_cmp, ws_message};
use crate::paths::{
    base_name, is_absolute_path, is_windows_path, join_name, normalize_absolute, parent_of,
    path_key_of, resolve_against,
};
use crate::pool::{MAX_CONCURRENCY, Slot, clamp_option, map_pool};
use crate::repo_scan::{RepoKind, detect_repository};
use crate::sessions::{WithSessionOptions, WorkspaceSessions, with_session};
use crate::wip_service::{StatusCounts, StatusReader, WipOperation, WipUpstream, count_status};

/// Options of [`scan_folder`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderScanOptions {
    /// Directory levels below the root that are searched (the root is level 0): a directory at
    /// this level is read, so a repository there is found, but nothing below it is, neither its
    /// sub-directories nor its links (a link in it would be one level deeper) (default 5, 0 to
    /// 32).
    pub max_depth: u32,
    /// Most repositories listed; one more found stops the scan with [`ScanCut::Repos`] (default
    /// 500, 1 to 10 000).
    pub max_repos: u32,
    /// Most directories read; reaching it stops the scan with [`ScanCut::Directories`] (default
    /// 20 000, 1 to 200 000).
    pub max_directories: u32,
    /// Also search directories whose name starts with `.` (default false).
    pub include_hidden: bool,
    /// The user's home folder: its `Library` is never searched (default none).
    pub home: Option<String>,
}

impl Default for FolderScanOptions {
    fn default() -> Self {
        Self {
            max_depth: 5,
            max_repos: 500,
            max_directories: 20_000,
            include_hidden: false,
            home: None,
        }
    }
}

/// What kind of repository a scan found.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FolderRepoKind {
    /// A working tree with its own `.git` directory (or a `.git` file that names neither a
    /// linked worktree nor a submodule).
    Repository,
    /// A linked worktree (`.git` file: `gitdir: …/worktrees/<name>`).
    LinkedWorktree {
        /// The working tree of the main repository, when it can be derived from the `gitdir`
        /// line (the folder that holds the `.git` directory with `worktrees/`). When it lies
        /// inside the scanned folder (compared by real path) it is spelled as the scan spells
        /// its rows, `<root as scanned>/<path below it>`, though git names it by its real path;
        /// otherwise it is the path the `.git` file names.
        main: Option<String>,
    },
    /// A submodule checkout found outside its superproject's search (`.git` file:
    /// `gitdir: …/modules/…`).
    Submodule,
    /// A bare repository (`HEAD` file, `objects/` and `refs/` directories).
    Bare,
}

/// One repository found below the folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRepo {
    /// The repository's path (below the root as the scan reached it: a link stays a link).
    pub path: String,
    /// `path` relative to the scanned root, with `/` separators.
    pub rel: String,
    /// What it is.
    #[serde(flatten)]
    pub kind: FolderRepoKind,
    /// Found through a symbolic link (that the scan did not follow).
    pub via_symlink: bool,
    /// Levels below the root (a child of the root is 1).
    pub depth: u32,
}

/// Why a scan stopped before the whole tree was searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanCut {
    /// More repositories than `max_repos`.
    Repos,
    /// `max_directories` directories were read.
    Directories,
}

/// What a folder scan found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderScan {
    /// The scanned folder (normalised: no `.`, `..` or trailing separator).
    pub root: String,
    /// Breadth first, names in UTF-16 code-unit order (a link is listed while its parent is
    /// read): the same tree always gives the same list.
    pub repos: Vec<FolderRepo>,
    /// Set when the scan stopped at a budget.
    pub cut: Option<ScanCut>,
    /// Directories at `max_depth` had sub-directories that were not searched, or links to a
    /// repository that were not listed (a deeper scan finds them).
    pub depth_limited: bool,
    /// Directories (and links) that could not be read and were skipped.
    pub unreadable: u32,
    /// Directories read, the unreadable ones included (what `max_directories` counts).
    pub directories: u32,
}

/// The newest commit of a repository's HEAD.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastCommit {
    /// The commit id.
    pub oid: String,
    /// The first line of its message.
    pub summary: String,
    /// The author's name.
    pub author: String,
    /// The committer date, in Unix seconds.
    pub time: i64,
}

/// Branch, uncommitted changes and last commit of one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRepoSummary {
    /// The path as it was asked for.
    pub path: String,
    /// `branch`, `detached` or `unborn`.
    pub head: HeadKind,
    /// Short branch name; `None` for a detached HEAD.
    pub branch: Option<String>,
    /// Commits ahead of and behind the upstream, when the branch has one.
    pub upstream: Option<WipUpstream>,
    /// The status counts.
    pub counts: StatusCounts,
    /// Uncommitted changes, or an unfinished operation.
    pub dirty: bool,
    /// A merge, rebase, cherry-pick, revert or bisect in progress.
    pub operation: WipOperation,
    /// The status listing was cut at the engine's limit; the counts are lower bounds.
    pub truncated: bool,
    /// HEAD's commit; `None` for an unborn HEAD.
    pub last_commit: Option<LastCommit>,
}

/// A repository whose summary could not be read.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRepoFailure {
    /// The path as it was asked for.
    pub path: String,
    /// Why: `InvalidArgument` (not an absolute path), `NotFound` (no such folder),
    /// `Unsupported` (a bare repository), or the error of opening or reading it.
    pub error: AppError,
}

/// The summaries of several repositories: one failure never hides the others.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRepoSummaries {
    /// In the order of the paths asked for, without the failures.
    pub repos: Vec<FolderRepoSummary>,
    /// The paths that failed, in the order asked for.
    pub failures: Vec<FolderRepoFailure>,
}

// --- the scan -------------------------------------------------------------------------------

/// Directory names never searched (generated folders and dependency caches).
const SKIPPED_NAMES: [&str; 9] = [
    ".git",
    "node_modules",
    "target",
    "__pycache__",
    "site-packages",
    "venv",
    "Pods",
    "DerivedData",
    "bower_components",
];

/// Name endings of macOS packages, never searched.
const PACKAGE_SUFFIXES: [&str; 4] = [".app", ".framework", ".bundle", ".photoslibrary"];

/// Largest `.git` file that is read to classify a repository.
const MAX_GIT_FILE_BYTES: u64 = 4096;

/// How often progress is reported in a tree that yields no repository.
const PROGRESS_EVERY: u32 = 250;

/// A directory waiting to be read.
struct Pending {
    path: String,
    rel: String,
}

/// The rules of one scan.
struct Rules {
    include_hidden: bool,
    home_key: Option<String>,
}

impl Rules {
    /// Whether the entry `name` of the directory `dir` may be searched or listed.
    fn wanted(&self, dir: &str, name: &str) -> bool {
        if SKIPPED_NAMES.contains(&name) {
            return false;
        }
        if !self.include_hidden && name.starts_with('.') {
            return false;
        }
        if PACKAGE_SUFFIXES.iter().any(|s| name.ends_with(s)) {
            return false;
        }
        !(name == "Library" && self.home_key.as_deref() == Some(path_key_of(dir).as_str()))
    }
}

/// The repositories found so far, one per real path.
struct Found {
    repos: Vec<FolderRepo>,
    /// Real path key to the path listed for it and whether that row is a link.
    by_real: HashMap<String, (String, bool)>,
    max_repos: usize,
}

/// What [`Found::add`] did.
enum Added {
    /// The repository is listed (it may have replaced a link to it).
    Listed,
    /// Its real path is already listed.
    Duplicate,
    /// The list is full: the scan stops.
    Full,
}

impl Found {
    fn add(&mut self, repo: FolderRepo, real: Option<String>) -> Added {
        if let Some(key) = &real
            && let Some((listed, was_link)) = self.by_real.get(key).cloned()
        {
            // The real folder wins over a link to it; of two links the first stays.
            if repo.via_symlink || !was_link {
                return Added::Duplicate;
            }
            self.repos.retain(|r| r.path != listed);
            self.by_real
                .insert(key.clone(), (repo.path.clone(), repo.via_symlink));
            self.repos.push(repo);
            return Added::Listed;
        }
        if self.repos.len() >= self.max_repos {
            return Added::Full;
        }
        if let Some(key) = real {
            self.by_real
                .insert(key, (repo.path.clone(), repo.via_symlink));
        }
        self.repos.push(repo);
        Added::Listed
    }
}

fn name_of(e: &DirEntry) -> String {
    e.name.to_string_lossy().into_owned()
}

fn sorted_by_name(entries: &[DirEntry]) -> Vec<(String, FileKind)> {
    let mut named: Vec<(String, FileKind)> = entries.iter().map(|e| (name_of(e), e.kind)).collect();
    named.sort_by(|a, b| js_cmp(&a.0, &b.0));
    named
}

fn is_cancel(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout)
}

fn rel_join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

fn depth_of(rel: &str) -> u32 {
    u32::try_from(rel.split('/').count()).unwrap_or(u32::MAX)
}

/// What the `gitdir:` line of a `.git` file says about its repository.
fn kind_of_gitdir(dir: &str, text: &str) -> FolderRepoKind {
    let Some(line) = text.lines().next() else {
        return FolderRepoKind::Repository;
    };
    let Some(target) = line.trim().strip_prefix("gitdir:") else {
        return FolderRepoKind::Repository;
    };
    let target = target.trim().replace('\\', "/");
    let worktrees = target.rfind("/worktrees/");
    let modules = target.rfind("/modules/");
    match (worktrees, modules) {
        (Some(w), m) if m.is_none_or(|m| w > m) => {
            let holder = target.get(..w).unwrap_or_default();
            let main = resolve_against(dir, holder)
                .filter(|git_dir| base_name(git_dir) == ".git")
                .and_then(|git_dir| parent_of(&git_dir));
            FolderRepoKind::LinkedWorktree { main }
        }
        (_, Some(_)) => FolderRepoKind::Submodule,
        _ => FolderRepoKind::Repository,
    }
}

/// Classifies the repository at `dir` whose `.git` entry is a file: reads at most
/// [`MAX_GIT_FILE_BYTES`] of it. An unreadable or oversized file leaves it a plain repository.
async fn kind_of_git_file(
    fs: &dyn FileSystemPort,
    dir: &str,
    o: &CallOptions,
) -> Result<FolderRepoKind> {
    let file = join_name(dir, ".git");
    let size = match fs.stat(Path::new(&file), o).await {
        Ok(st) => st.filter(|st| st.kind == FileKind::File).map(|st| st.size),
        Err(e) if is_cancel(e.code()) => return Err(e),
        Err(_) => None,
    };
    if size.is_none_or(|size| size > MAX_GIT_FILE_BYTES) {
        return Ok(FolderRepoKind::Repository);
    }
    match fs.read_file(Path::new(&file), o).await {
        Ok(bytes) => Ok(kind_of_gitdir(dir, &String::from_utf8_lossy(&bytes))),
        Err(e) if is_cancel(e.code()) => Err(e),
        Err(_) => Ok(FolderRepoKind::Repository),
    }
}

/// The kind of the directory listed as `listing`, or `None` when it is not a repository.
async fn kind_of_listing(
    fs: &dyn FileSystemPort,
    dir: &str,
    listing: &[DirEntry],
    o: &CallOptions,
) -> Result<Option<FolderRepoKind>> {
    let kind_named = |n: &str| listing.iter().find(|e| name_of(e) == n).map(|e| e.kind);
    match kind_named(".git") {
        Some(FileKind::File) => return kind_of_git_file(fs, dir, o).await.map(Some),
        Some(_) => return Ok(Some(FolderRepoKind::Repository)),
        None => {}
    }
    let bare = kind_named("HEAD") == Some(FileKind::File)
        && kind_named("objects") == Some(FileKind::Directory)
        && kind_named("refs") == Some(FileKind::Directory);
    Ok(bare.then_some(FolderRepoKind::Bare))
}

/// The kind of the repository behind the link `path`, or `None` when it is not one.
async fn kind_of_link(
    fs: &dyn FileSystemPort,
    path: &str,
    o: &CallOptions,
) -> Result<Option<FolderRepoKind>> {
    match detect_repository(fs, path, o).await? {
        None => Ok(None),
        Some(RepoKind::Bare) => Ok(Some(FolderRepoKind::Bare)),
        Some(RepoKind::Worktree) => {
            let git = fs.stat(Path::new(&join_name(path, ".git")), o).await?;
            if git.is_some_and(|s| s.kind == FileKind::File) {
                kind_of_git_file(fs, path, o).await.map(Some)
            } else {
                Ok(Some(FolderRepoKind::Repository))
            }
        }
    }
}

/// The real path of `path`; `None` when it cannot be resolved.
async fn real_path(fs: &dyn FileSystemPort, path: &str, o: &CallOptions) -> Result<Option<String>> {
    match fs.realpath(Path::new(path), o).await {
        Ok(real) => Ok(Some(real.to_string_lossy().into_owned())),
        Err(e) if is_cancel(e.code()) => Err(e),
        Err(_) => Ok(None),
    }
}

/// The real path of `path` as a comparison key; `None` when it cannot be resolved.
async fn real_key(fs: &dyn FileSystemPort, path: &str, o: &CallOptions) -> Result<Option<String>> {
    Ok(real_path(fs, path, o).await?.map(|real| path_key_of(&real)))
}

/// The names of the path `inner` below the folder `outer` (empty when they are the same
/// folder), compared segment by segment (ignoring case on Windows); `None` when `inner` is not
/// inside `outer`.
fn names_below(outer: &str, inner: &str) -> Option<Vec<String>> {
    let windows = is_windows_path(outer);
    let names = |p: &str| -> Option<Vec<String>> {
        let n = normalize_absolute(p)?.replace('\\', "/");
        Some(
            n.split('/')
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    };
    let (outer, inner) = (names(outer)?, names(inner)?);
    let same = |a: &String, b: &String| {
        if windows {
            a.to_lowercase() == b.to_lowercase()
        } else {
            a == b
        }
    };
    let rest = inner.get(outer.len()..)?;
    outer
        .iter()
        .zip(&inner)
        .all(|(a, b)| same(a, b))
        .then(|| rest.to_vec())
}

fn invalid_limit(key: &'static str, fallback: &'static str) -> AppError {
    fail(
        ErrorCode::InvalidArgument,
        gitaverse_kernel::Message::new(key, fallback),
    )
}

fn check_options(options: &FolderScanOptions) -> Result<()> {
    if options.max_depth > 32 {
        return Err(invalid_limit(
            "error.workspaces.scan.depth",
            "The scan depth must be between 0 and 32.",
        ));
    }
    if !(1..=10_000).contains(&options.max_repos) {
        return Err(invalid_limit(
            "error.workspaces.folderScan.repos",
            "The repository limit must be between 1 and 10000.",
        ));
    }
    if !(1..=200_000).contains(&options.max_directories) {
        return Err(invalid_limit(
            "error.workspaces.folderScan.directories",
            "The directory limit must be between 1 and 200000.",
        ));
    }
    Ok(())
}

/// The normalised root, or why it cannot be scanned.
async fn checked_root(fs: &dyn FileSystemPort, root: &str, o: &CallOptions) -> Result<String> {
    let normal = if is_absolute_path(root) {
        normalize_absolute(root)
    } else {
        None
    };
    let Some(normal) = normal else {
        return Err(fail(
            ErrorCode::InvalidArgument,
            ws_message!("path.notAbsolute", "The path {path} is not absolute.")
                .with_param("path", root),
        ));
    };
    match fs.stat(Path::new(&normal), o).await?.map(|s| s.kind) {
        Some(FileKind::Directory) => Ok(normal),
        None => Err(fail(
            ErrorCode::NotFound,
            ws_message!("path.missing", "The folder {path} does not exist.")
                .with_param("path", root),
        )),
        Some(_) => Err(fail(
            ErrorCode::InvalidArgument,
            ws_message!("path.notDirectory", "The path {path} is not a folder.")
                .with_param("path", root),
        )),
    }
}

/// The running state of one scan.
struct Scan<'a> {
    fs: &'a dyn FileSystemPort,
    on_progress: &'a (dyn Fn(&[FolderRepo], u32) + Send + Sync),
    o: &'a CallOptions,
    rules: Rules,
    found: Found,
    /// Found since the last progress report.
    fresh: Vec<FolderRepo>,
    out: FolderScan,
    /// The root as scanned (normalised).
    root: String,
    /// The root's real path, once a linked worktree needed it (`None` until then, or when it
    /// could not be resolved).
    root_real: Option<String>,
    /// The root's real path was asked for (once per scan).
    root_resolved: bool,
    /// Each main repository named by a `.git` file, in the scan's spelling.
    mains: HashMap<String, String>,
}

impl Scan<'_> {
    /// `kind` with a linked worktree's main repository in the scan's own spelling: when its
    /// real path lies inside the root's real path, `<root as scanned>/<path below it>`;
    /// otherwise as the `.git` file names it (also when a real path cannot be resolved). The
    /// root and each main repository are resolved once per scan.
    async fn in_scan_spelling(&mut self, kind: FolderRepoKind) -> Result<FolderRepoKind> {
        let FolderRepoKind::LinkedWorktree { main: Some(main) } = kind else {
            return Ok(kind);
        };
        if let Some(spelled) = self.mains.get(&main) {
            return Ok(FolderRepoKind::LinkedWorktree {
                main: Some(spelled.clone()),
            });
        }
        if !self.root_resolved {
            self.root_real = real_path(self.fs, &self.root, self.o).await?;
            self.root_resolved = true;
        }
        let spelled = match self.root_real.clone() {
            Some(root_real) => real_path(self.fs, &main, self.o)
                .await?
                .and_then(|main_real| names_below(&root_real, &main_real))
                .map(|names| {
                    names
                        .iter()
                        .fold(self.root.clone(), |path, name| join_name(&path, name))
                }),
            None => None,
        }
        .unwrap_or_else(|| main.clone());
        self.mains.insert(main, spelled.clone());
        Ok(FolderRepoKind::LinkedWorktree {
            main: Some(spelled),
        })
    }

    /// Lists `repo` (found while reading `dir`). False when the list is full.
    async fn add(&mut self, repo: FolderRepo) -> Result<bool> {
        let real = real_key(self.fs, &repo.path, self.o).await?;
        match self.found.add(repo.clone(), real) {
            Added::Listed => {
                self.fresh.push(repo);
                Ok(true)
            }
            Added::Duplicate => Ok(true),
            Added::Full => {
                self.out.cut = Some(ScanCut::Repos);
                Ok(false)
            }
        }
    }

    /// Reports what was found since the last report: always when something was, and every
    /// [`PROGRESS_EVERY`] directories otherwise.
    fn report(&mut self, force_empty: bool) {
        if self.fresh.is_empty() && !force_empty {
            return;
        }
        (self.on_progress)(&self.fresh, self.out.directories);
        self.fresh.clear();
    }

    /// Notes whether a link of `dir`, a directory at `max_depth`, leads to a repository: such a
    /// link would be one level deeper than any folder listed, so it is not listed, but a deeper
    /// scan would list it ([`FolderScan::depth_limited`]). Stops at the first one.
    async fn links_past_the_limit(
        &mut self,
        dir: &Pending,
        entries: &[(String, FileKind)],
    ) -> Result<()> {
        for (name, kind) in entries {
            if self.out.depth_limited {
                return Ok(());
            }
            if *kind != FileKind::Symlink || !self.rules.wanted(&dir.path, name) {
                continue;
            }
            match kind_of_link(self.fs, &join_name(&dir.path, name), self.o).await {
                Ok(Some(_)) => self.out.depth_limited = true,
                Ok(None) => {}
                Err(e) if is_cancel(e.code()) => return Err(e),
                Err(_) => self.out.unreadable = self.out.unreadable.saturating_add(1),
            }
        }
        Ok(())
    }

    /// Lists the links of `dir` whose target is a repository. False when the list is full.
    async fn links(&mut self, dir: &Pending, entries: &[(String, FileKind)]) -> Result<bool> {
        for (name, kind) in entries {
            if *kind != FileKind::Symlink || !self.rules.wanted(&dir.path, name) {
                continue;
            }
            let path = join_name(&dir.path, name);
            let kind = match kind_of_link(self.fs, &path, self.o).await {
                Ok(Some(kind)) => kind,
                Ok(None) => continue,
                Err(e) if is_cancel(e.code()) => return Err(e),
                Err(_) => {
                    self.out.unreadable = self.out.unreadable.saturating_add(1);
                    continue;
                }
            };
            let kind = self.in_scan_spelling(kind).await?;
            let rel = rel_join(&dir.rel, name);
            let repo = FolderRepo {
                depth: depth_of(&rel),
                path,
                rel,
                kind,
                via_symlink: true,
            };
            if !self.add(repo).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Reads one directory, lists its links to repositories and queues its sub-directories into
    /// `next`; at `max_depth` (`at_limit`) it only notes whether anything was left below it.
    /// False when the scan must stop.
    async fn visit(
        &mut self,
        dir: &Pending,
        at_limit: bool,
        next: &mut Vec<Pending>,
    ) -> Result<bool> {
        let listing = match self.fs.read_dir(Path::new(&dir.path), self.o).await {
            Ok(listing) => listing,
            Err(e) => {
                if is_cancel(e.code()) || dir.rel.is_empty() {
                    return Err(e);
                }
                self.out.unreadable = self.out.unreadable.saturating_add(1);
                return Ok(true);
            }
        };
        if !dir.rel.is_empty()
            && let Some(kind) = kind_of_listing(self.fs, &dir.path, &listing, self.o).await?
        {
            let kind = self.in_scan_spelling(kind).await?;
            let repo = FolderRepo {
                path: dir.path.clone(),
                rel: dir.rel.clone(),
                kind,
                via_symlink: false,
                depth: depth_of(&dir.rel),
            };
            return self.add(repo).await;
        }
        let entries = sorted_by_name(&listing);
        if at_limit {
            // Nothing below this level is listed: a wanted sub-directory, or a link to a
            // repository, only says that a deeper scan would find more.
            self.out.depth_limited |= entries.iter().any(|(name, kind)| {
                *kind == FileKind::Directory && self.rules.wanted(&dir.path, name)
            });
            self.links_past_the_limit(dir, &entries).await?;
            return Ok(true);
        }
        if !self.links(dir, &entries).await? {
            return Ok(false);
        }
        for (name, kind) in &entries {
            if *kind != FileKind::Directory || !self.rules.wanted(&dir.path, name) {
                continue;
            }
            next.push(Pending {
                path: join_name(&dir.path, name),
                rel: rel_join(&dir.rel, name),
            });
        }
        Ok(true)
    }

    async fn run(&mut self, root: String, max_depth: u32, max_directories: u32) -> Result<()> {
        let mut level = vec![Pending {
            path: root,
            rel: String::new(),
        }];
        let mut depth = 0_u32;
        while !level.is_empty() {
            let mut next = Vec::new();
            for dir in &level {
                self.o.cancel.check()?;
                if self.out.directories >= max_directories {
                    self.out.cut = Some(ScanCut::Directories);
                    self.report(false);
                    return Ok(());
                }
                self.out.directories += 1;
                let go_on = self.visit(dir, depth >= max_depth, &mut next).await?;
                self.report(self.out.directories.is_multiple_of(PROGRESS_EVERY));
                if !go_on {
                    return Ok(());
                }
            }
            level = next;
            depth += 1;
        }
        Ok(())
    }
}

/// Scans `root` for the repositories below it (the root itself is never listed).
///
/// - Breadth first, names in UTF-16 code-unit order (as [`scan_for_repositories`]), so the
///   same tree always gives the same list. A directory with a `.git` entry, or a bare
///   repository, is listed and never searched further.
/// - Symbolic links are never followed; a link whose target is a repository is listed with
///   `via_symlink`, within the levels searched: a link in a directory at `max_depth` is not
///   listed and sets `depth_limited`. Two rows with the same real path are listed once: the
///   real folder wins over a link to it (whatever the order they were found in), and of two
///   links the first stays.
/// - Generated folders (`node_modules`, `target`, …), macOS packages (`*.app`, …), hidden
///   directories (unless `include_hidden`) and `Library` directly under `home` are skipped.
/// - A sub-directory that cannot be read is counted in `unreadable` and skipped.
/// - A linked worktree's main repository is given in the scan's own spelling when it lies
///   inside the root (compared by real path): git names it by its real path, which differs
///   from the root as scanned when the root's path goes through a link (`/var` and
///   `/private/var` on macOS). The root and each main repository are resolved once per scan.
/// - `on_progress(found, directories)` receives the repositories found since its previous
///   call, after each directory that yields some and every 250 directories read even when
///   there are none. Every repository is passed once, in list order. A link passed there may
///   still be dropped from the result when the scan reaches its real folder later: the result
///   is the authority.
///
/// # Errors
///
/// `InvalidArgument` for a root that is not an absolute path or not a folder, and for limits
/// outside `max_depth` 0..=32, `max_repos` 1..=10 000, `max_directories` 1..=200 000;
/// `NotFound` for a missing root; the file system's error (`Io`, …) when the root cannot be
/// read; `Cancelled` / `Timeout` when the call is cancelled.
///
/// [`scan_for_repositories`]: crate::scan_for_repositories
pub async fn scan_folder(
    fs: &dyn FileSystemPort,
    root: &str,
    options: &FolderScanOptions,
    on_progress: &(dyn Fn(&[FolderRepo], u32) + Send + Sync),
    o: &CallOptions,
) -> Result<FolderScan> {
    check_options(options)?;
    o.cancel.check()?;
    let root = checked_root(fs, root, o).await?;
    let mut scan = Scan {
        fs,
        on_progress,
        o,
        rules: Rules {
            include_hidden: options.include_hidden,
            home_key: options.home.as_deref().map(path_key_of),
        },
        found: Found {
            repos: Vec::new(),
            by_real: HashMap::new(),
            max_repos: usize::try_from(options.max_repos).unwrap_or(usize::MAX),
        },
        fresh: Vec::new(),
        out: FolderScan {
            root: root.clone(),
            repos: Vec::new(),
            cut: None,
            depth_limited: false,
            unreadable: 0,
            directories: 0,
        },
        root: root.clone(),
        root_real: None,
        root_resolved: false,
        mains: HashMap::new(),
    };
    scan.run(root, options.max_depth, options.max_directories)
        .await?;
    let mut out = scan.out;
    out.repos = scan.found.repos;
    Ok(out)
}

// --- the summaries ----------------------------------------------------------------------------

/// Dependencies of [`FolderReposService`].
#[derive(Clone)]
pub struct FolderReposDeps {
    /// The file system the scan reads.
    pub fs: Arc<dyn FileSystemPort>,
    /// The session registry and its leases (shared with the other workspace services).
    pub sessions: WorkspaceSessions,
    /// The shared status reader.
    pub status: Arc<dyn StatusReader>,
    /// The user's home folder (its `Library` is never scanned).
    pub home: Option<String>,
    /// Default concurrency of the summaries (4).
    pub concurrency: Option<u32>,
}

impl fmt::Debug for FolderReposDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderReposDeps")
            .field("sessions", &self.sessions)
            .field("home", &self.home)
            .field("concurrency", &self.concurrency)
            .finish_non_exhaustive()
    }
}

/// Repositories in a folder: the scan and the summaries.
pub struct FolderReposService {
    deps: FolderReposDeps,
}

impl fmt::Debug for FolderReposService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderReposService")
            .field("deps", &self.deps)
            .finish()
    }
}

const HEADS_PREFIX: &str = "refs/heads/";

fn branch_of(status: &WorkingTreeStatus) -> Option<String> {
    match (&status.head.kind, &status.head.ref_name) {
        (HeadKind::Detached, _) | (_, None) => None,
        (_, Some(r)) => {
            let r = r.as_str();
            Some(r.strip_prefix(HEADS_PREFIX).unwrap_or(r).to_owned())
        }
    }
}

/// The summary of one repository from its status and HEAD's commit (the same mapping as
/// [`wip_repo_of`](crate::wip_repo_of)).
fn summary_of(
    path: &str,
    status: &WorkingTreeStatus,
    last_commit: Option<LastCommit>,
) -> FolderRepoSummary {
    let counts = count_status(&status.entries);
    let operation = WipOperation::of(status);
    FolderRepoSummary {
        path: path.to_owned(),
        head: status.head.kind,
        branch: branch_of(status),
        upstream: status.upstream.as_ref().map(|u| WipUpstream {
            ahead: u.ahead,
            behind: u.behind,
        }),
        counts,
        dirty: counts.changed > 0 || operation != WipOperation::None,
        operation,
        truncated: status.truncated,
        last_commit,
    }
}

/// Reads the status and HEAD's commit on an open session.
async fn read_summary(
    status: &dyn StatusReader,
    session: &Arc<RepositorySession>,
    path: &str,
    o: &CallOptions,
) -> Result<FolderRepoSummary> {
    if session.info.is_bare {
        return Err(fail(
            ErrorCode::Unsupported,
            ws_message!(
                "folderRepos.bare",
                "{path} is a bare repository: it has no working folder."
            )
            .with_param("path", path),
        ));
    }
    let s = status.get(session, o).await?;
    let last_commit = match &s.head.oid {
        Some(oid) => {
            let c = session.engine.log.commit(&session.info, oid, o).await?;
            Some(LastCommit {
                oid: c.oid.to_string(),
                summary: c.subject,
                author: c.author.name,
                time: c.committer.time,
            })
        }
        None => None,
    };
    Ok(summary_of(path, &s, last_commit))
}

impl FolderReposService {
    /// The service over `deps`.
    pub fn new(deps: FolderReposDeps) -> Self {
        Self { deps }
    }

    /// Scans `root` (see [`scan_folder`]); `options.home` falls back to the service's home.
    ///
    /// # Errors
    ///
    /// See [`scan_folder`]: `InvalidArgument`, `NotFound`, `Io`, `Cancelled` / `Timeout`.
    pub async fn scan(
        &self,
        root: &str,
        options: &FolderScanOptions,
        on_progress: &(dyn Fn(&[FolderRepo], u32) + Send + Sync),
        o: &CallOptions,
    ) -> Result<FolderScan> {
        if options.home.is_some() || self.deps.home.is_none() {
            return scan_folder(self.deps.fs.as_ref(), root, options, on_progress, o).await;
        }
        let options = FolderScanOptions {
            home: self.deps.home.clone(),
            ..options.clone()
        };
        scan_folder(self.deps.fs.as_ref(), root, &options, on_progress, o).await
    }

    /// Branch, uncommitted changes and last commit of each of `paths`, at most `concurrency`
    /// at a time (default the service's, else 4; at most 16), each on a short-lived background
    /// session that is closed again unless it was open before. A path that is not absolute, a
    /// missing folder, a bare repository or any error is a failure of that path only.
    ///
    /// # Errors
    ///
    /// `Cancelled` / `Timeout` when the call is cancelled.
    pub async fn summaries(
        &self,
        paths: &[String],
        concurrency: Option<u32>,
        o: &CallOptions,
    ) -> Result<FolderRepoSummaries> {
        o.cancel.check()?;
        let call = call_of(o, Some(Priority::Background));
        let limit = clamp_option(
            concurrency,
            self.deps.concurrency.map_or(4, |c| c as usize),
            MAX_CONCURRENCY,
        );
        let slots = map_pool(
            paths,
            limit,
            |path, _| self.read(path, &call),
            Some(&o.cancel),
        )
        .await;
        if o.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        let mut out = FolderRepoSummaries {
            repos: Vec::new(),
            failures: Vec::new(),
        };
        for (path, slot) in paths.iter().zip(slots) {
            match slot {
                Slot::Ran(Ok(summary)) => out.repos.push(summary),
                Slot::Ran(Err(error)) => out.failures.push(FolderRepoFailure {
                    path: path.clone(),
                    error,
                }),
                Slot::NotRan => {}
            }
        }
        Ok(out)
    }

    async fn read(&self, path: &str, call: &CallOptions) -> Result<FolderRepoSummary> {
        if !is_absolute_path(path) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                ws_message!("path.notAbsolute", "The path {path} is not absolute.")
                    .with_param("path", path),
            ));
        }
        let kind = self
            .deps
            .fs
            .stat(Path::new(path), call)
            .await?
            .map(|s| s.kind);
        if kind != Some(FileKind::Directory) {
            return Err(fail(
                ErrorCode::NotFound,
                ws_message!("path.missing", "The folder {path} does not exist.")
                    .with_param("path", path),
            ));
        }
        let status = &self.deps.status;
        with_session(
            &self.deps.sessions,
            path,
            WithSessionOptions {
                visibility: Some(SessionVisibility::Background),
                keep_open: false,
            },
            call,
            |session, _| async move { read_summary(status.as_ref(), &session, path, call).await },
        )
        .await
    }
}

#[cfg(test)]
#[path = "folder_repos_tests.rs"]
mod tests;

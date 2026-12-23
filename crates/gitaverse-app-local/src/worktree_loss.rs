//! What removing a worktree would delete (F-066). `git worktree remove` protects changed and new
//! files only: ignored files, an operation in progress, commits of a detached HEAD and
//! repositories below an ignored folder go without a word. The interface reads all of it before
//! it asks, the removal reads it once more right before it deletes the folder, and undo and redo
//! read it before they remove one again. Rust addition.

use std::collections::{BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Component, Path, PathBuf};

use gitaverse_domain::{
    DiffOptions, Oid, RefName, RepositoryInfo, StatusCode, StatusEntry, UntrackedMode,
    WorkingTreeStatus, Worktree,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    CommitLogPort, DiffPort, DiffSpec, FileKind, FileSystemPort, RepositoryDiscoveryPort,
    StatusOptions, StatusPort,
};

use crate::handlers::worktree::same_path;
use crate::support::local_error;
use crate::types::{LostFile, SetAside, WorktreeChanges, WorktreeLockInfo, WorktreeLoss};

/// Entries of ignored folders that are looked at, so that a folder of photos can't hold up the
/// question: a folder that is not read to its end is told as such.
const LOOKED_AT: usize = 20_000;

/// Folders that a tool fills with what it can make again.
const BUILD_FOLDERS: [&str; 30] = [
    ".angular",
    ".build",
    ".cache",
    ".dart_tool",
    ".expo",
    ".gradle",
    ".mypy_cache",
    ".next",
    ".nuxt",
    ".nyc_output",
    ".output",
    ".parcel-cache",
    ".pytest_cache",
    ".ruff_cache",
    ".svelte-kit",
    ".tox",
    ".turbo",
    ".venv",
    "__pycache__",
    "bower_components",
    "build",
    "coverage",
    "deriveddata",
    "dist",
    "node_modules",
    "obj",
    "out",
    "pods",
    "target",
    "venv",
];

/// Those of [`BUILD_FOLDERS`] with a name so general that people keep files of their own in them
/// too. The others belong to one tool: a package manager, a cache.
const SHARED_FOLDERS: [&str; 7] = [
    "build", "coverage", "dist", "obj", "out", ".output", "target",
];

/// Folders inside build output that packages and tools fill, with test keys and databases that
/// are nobody's settings.
const PACKAGE_FOLDERS: [&str; 3] = ["_deps", "site-packages", "xcbuilddata"];

/// How many folders deep build output is searched for settings.
const BUILD_LEVELS: usize = 3;

/// The ports a worktree is read with. They belong to the repository; `info` below is the
/// worktree's own.
#[derive(Clone, Copy)]
pub(crate) struct WorktreeReader<'a> {
    /// The repository of the caller, which the worktrees belong to.
    pub repo: &'a RepositoryInfo,
    pub discovery: &'a dyn RepositoryDiscoveryPort,
    pub status: &'a dyn StatusPort,
    pub log: &'a dyn CommitLogPort,
    pub diff: &'a dyn DiffPort,
}

/// Where git keeps the changes that `--autostash` took out of a worktree, relative to the
/// worktree's git directory. No stash list names them until the operation ends.
const SET_ASIDE: [&str; 3] = [
    "rebase-merge/autostash",
    "rebase-apply/autostash",
    "MERGE_AUTOSTASH",
];

fn unlinked(path: &str) -> AppError {
    local_error(
        ErrorCode::PreconditionFailed,
        "local.worktree.unlinked",
        "The folder is no longer connected to this repository.",
    )
    .with_detail("path", path)
}

impl WorktreeReader<'_> {
    /// The repository of the worktree at `path`. A folder whose `.git` file is gone can lie in
    /// another repository, which is what git would find, and another repository can stand in its
    /// place: both are refused.
    pub(crate) async fn info(&self, path: &str, o: &CallOptions) -> Result<RepositoryInfo> {
        let info = self.info_at(path, o).await?;
        if same_path(info.common_dir.as_str(), self.repo.common_dir.as_str()) {
            return Ok(info);
        }
        Err(local_error(
            ErrorCode::PreconditionFailed,
            "local.worktree.foreign",
            "The folder belongs to another repository now.",
        )
        .with_detail("path", path))
    }

    /// The repository whose top folder is `path`.
    async fn info_at(&self, path: &str, o: &CallOptions) -> Result<RepositoryInfo> {
        let info = self.discovery.discover(Path::new(path), o).await?;
        match &info.worktree {
            Some(root) if same_path(root.as_str(), path) => Ok(info),
            _ => Err(unlinked(path)),
        }
    }

    async fn read_status(
        &self,
        info: &RepositoryInfo,
        o: &CallOptions,
    ) -> Result<WorkingTreeStatus> {
        let all = StatusOptions {
            untracked: UntrackedMode::All,
            ignored: false,
            paths: Vec::new(),
        };
        self.status.status(info, &all, o).await
    }

    /// The number of changed files of the worktree at `path`, and its operation in progress.
    pub(crate) async fn changes(&self, path: &str, o: &CallOptions) -> Result<WorktreeChanges> {
        let info = self.info(path, o).await?;
        let status = self.read_status(&info, o).await?;
        Ok(WorktreeChanges {
            changed: u32::try_from(status.entries.len()).unwrap_or(u32::MAX),
            operation: status.operation,
        })
    }

    /// Commits of `oid` that no branch, remote or tag holds; `without` is about to be deleted.
    pub(crate) async fn lost_commits(
        &self,
        oid: &Oid,
        without: Option<&RefName>,
        o: &CallOptions,
    ) -> Result<u32> {
        self.log
            .count_unreferenced(self.repo, oid, without, o)
            .await
    }

    /// The changes that `--autostash` took out of a worktree and keeps in its git directory
    /// `git_dir`; `repo` has their commits.
    pub(crate) async fn set_aside(
        &self,
        fs: &dyn FileSystemPort,
        repo: &RepositoryInfo,
        git_dir: &Path,
        o: &CallOptions,
    ) -> Result<Vec<SetAside>> {
        let mut out: Vec<SetAside> = Vec::new();
        for file in SET_ASIDE {
            let file = git_dir.join(file);
            let Some(commit) = read_if_there(fs, &file, o).await? else {
                continue;
            };
            let commit = commit.trim();
            if commit.is_empty() || out.iter().any(|s| s.commit == commit) {
                continue;
            }
            let oid = Oid::parse(commit).map_err(|_| unlinked(&file.to_string_lossy()))?;
            let spec = DiffSpec::Commit { oid, parent: None };
            let changed = self
                .diff
                .summary(repo, &spec, &DiffOptions::default(), o)
                .await?;
            out.push(SetAside {
                commit: commit.to_owned(),
                files: changed
                    .files
                    .iter()
                    .map(|f| f.path.as_str().to_owned())
                    .collect(),
            });
        }
        Ok(out)
    }

    /// Everything that goes with `wt`, one of `listed`. The repository of the caller also
    /// answers for a worktree whose folder is missing.
    pub(crate) async fn loss(
        &self,
        fs: &dyn FileSystemPort,
        listed: &[Worktree],
        wt: &Worktree,
        o: &CallOptions,
    ) -> Result<WorktreeLoss> {
        let mut loss = self.read_loss(fs, listed, wt, o).await?;
        loss.written = written(fs, &loss, o).await?;
        loss.fingerprint = loss.mark();
        Ok(loss)
    }

    async fn read_loss(
        &self,
        fs: &dyn FileSystemPort,
        listed: &[Worktree],
        wt: &Worktree,
        o: &CallOptions,
    ) -> Result<WorktreeLoss> {
        let path = wt.path.as_str();
        let mut loss = WorktreeLoss::new(wt);
        loss.missing = fs.stat(Path::new(path), o).await?.is_none();
        if let Some(head) = &wt.head {
            loss.commits = match wt.branch {
                Some(_) => 0,
                None => self.lost_commits(head, None, o).await?,
            };
            if let Some(branch) = &wt.branch {
                loss.branch_commits = self.lost_commits(head, Some(branch), o).await?;
            }
        }
        if loss.missing {
            if let Some(git_dir) = self.git_dir_of_missing(fs, wt, o).await? {
                loss.set_aside = self.set_aside(fs, self.repo, &git_dir, o).await?;
                loss.own_config = self.has_own_config(fs, &git_dir, o).await?;
            }
            return Ok(loss);
        }
        // A folder that was replaced by a link to another worktree: what is in it is not its own.
        let real = fs.realpath(Path::new(path), o).await?;
        let real = real.to_string_lossy();
        if !same_path(&real, path) && listed.iter().any(|w| same_path(w.path.as_str(), &real)) {
            return Err(unlinked(path));
        }
        let own = self.info(path, o).await?;
        let git_dir = Path::new(own.git_dir.as_str());
        loss.own_config = self.has_own_config(fs, git_dir, o).await?;
        loss.submodule_data = fs.exists(&git_dir.join("modules"), o).await;
        loss.operation = self.read_files(fs, &own, &mut loss, o).await?;
        loss.worktrees = worktrees_inside(listed, wt);
        look_inside(fs, path, &mut loss, o).await?;
        Ok(loss)
    }

    /// Adds what git says about the files of the worktree `own` and of the submodules that are
    /// checked out in it, however git was told to report those. The operation in progress is the
    /// worktree's own.
    async fn read_files(
        &self,
        fs: &dyn FileSystemPort,
        own: &RepositoryInfo,
        loss: &mut WorktreeLoss,
        o: &CallOptions,
    ) -> Result<gitaverse_domain::RepositoryOperationState> {
        let mut operation = None;
        // Each with its folder in the worktree, "" or one with a `/` at its end.
        let mut left = vec![(String::new(), own.clone())];
        while let Some((at, repo)) = left.pop() {
            let submodules = self.status.submodule_paths(&repo, o).await?;
            if at.is_empty() {
                loss.has_submodules = loss.submodule_data || !submodules.is_empty();
            }
            let mut read = Vec::new();
            for path in submodules {
                let inner = format!("{at}{path}");
                let folder = Path::new(&loss.path).join(&inner);
                match fs.stat(&folder.join(".git"), o).await? {
                    // Not checked out.
                    None => {}
                    // Its history is in the folder itself, not with the repository's.
                    Some(dot_git) if dot_git.kind == FileKind::Directory => loss.nested.push(inner),
                    Some(_) => {
                        let folder = fs.realpath(&folder, o).await?;
                        let info = self.info_at(&folder.to_string_lossy(), o).await?;
                        left.push((format!("{inner}/"), info));
                        read.push(path);
                    }
                }
            }
            let status = self.read_status(&repo, o).await?;
            for entry in &status.entries {
                // The changed files in it are named themselves.
                let only_files = entry.submodule.as_ref().is_some_and(|s| !s.commit_changed)
                    && entry.index == StatusCode::Unmodified
                    && read.iter().any(|p| p == entry.path.as_str());
                if !only_files {
                    loss.add(&at, entry);
                }
            }
            operation.get_or_insert(status.operation);
            let unwatched = self.status.unwatched_changes(&repo, o).await?;
            loss.unwatched
                .extend(unwatched.iter().map(|p| format!("{at}{p}")));
            for entry in self.status.ignored_entries(&repo, o).await? {
                let list = if looks_like_local_settings(&entry) {
                    &mut loss.settings
                } else if is_build_output(&entry) {
                    &mut loss.build
                } else {
                    &mut loss.ignored
                };
                list.push(format!("{at}{entry}"));
            }
            let git_dir = Path::new(repo.git_dir.as_str());
            for mut set_aside in self.set_aside(fs, &repo, git_dir, o).await? {
                for file in &mut set_aside.files {
                    file.insert_str(0, &at);
                }
                loss.set_aside.push(set_aside);
            }
        }
        Ok(operation.unwrap_or(gitaverse_domain::RepositoryOperationState::None))
    }

    /// The git directory of a worktree whose folder is gone or lost its `.git` file, from the
    /// ones the repository keeps: each names its folder.
    pub(crate) async fn git_dir_of_missing(
        &self,
        fs: &dyn FileSystemPort,
        wt: &Worktree,
        o: &CallOptions,
    ) -> Result<Option<PathBuf>> {
        let all = Path::new(self.repo.common_dir.as_str()).join("worktrees");
        let entries = match fs.read_dir(&all, o).await {
            Ok(entries) => entries,
            Err(e) if e.code() == ErrorCode::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let git_dir = all.join(&entry.name);
            let Some(dot_git) = read_if_there(fs, &git_dir.join("gitdir"), o).await? else {
                continue;
            };
            let folder = plain_path(&git_dir.join(dot_git.trim_end_matches(['\r', '\n'])));
            let folder = folder.parent().unwrap_or(&folder).to_string_lossy();
            if same_path(&folder, wt.path.as_str()) {
                return Ok(Some(git_dir));
            }
        }
        Ok(None)
    }

    /// Whether the worktree with the git directory `git_dir` has settings that hold for it alone.
    /// Git gives a new worktree a copy of the main folder's: that is not one.
    async fn has_own_config(
        &self,
        fs: &dyn FileSystemPort,
        git_dir: &Path,
        o: &CallOptions,
    ) -> Result<bool> {
        const FILE: &str = "config.worktree";
        let Some(own) = read_if_there(fs, &git_dir.join(FILE), o).await? else {
            return Ok(false);
        };
        let main = Path::new(self.repo.common_dir.as_str()).join(FILE);
        let main = read_if_there(fs, &main, o).await?.unwrap_or_default();
        Ok(own.trim() != main.trim())
    }
}

/// The text of `path`, or `None` when there is no such file.
async fn read_if_there(
    fs: &dyn FileSystemPort,
    path: &Path,
    o: &CallOptions,
) -> Result<Option<String>> {
    if fs.stat(path, o).await?.is_none() {
        return Ok(None);
    }
    fs.read_text(path, o).await.map(Some)
}

/// `path` without `.` and `..`: git may keep the folder of a worktree as a relative path.
fn plain_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// Whether another repository stands in the folder of the linked worktree `wt` of `repo` by now;
/// `false` when that can't be told. Git itself notices it only when the worktree is removed.
pub(crate) async fn is_foreign(
    fs: &dyn FileSystemPort,
    repo: &RepositoryInfo,
    wt: &Worktree,
    o: &CallOptions,
) -> bool {
    if wt.is_main || wt.is_bare || wt.prunable.is_some() {
        return false;
    }
    let root = Path::new(wt.path.as_str());
    let dot_git = root.join(".git");
    match fs.stat(&dot_git, o).await {
        // A linked worktree has a file there.
        Ok(Some(there)) if there.kind == FileKind::Directory => return true,
        Ok(Some(_)) => {}
        Ok(None) | Err(_) => return false,
    }
    let Ok(text) = fs.read_text(&dot_git, o).await else {
        return false;
    };
    let Some(git_dir) = text.strip_prefix("gitdir:") else {
        return false;
    };
    let git_dir = fs.realpath(&root.join(git_dir.trim()), o).await;
    let own = Path::new(repo.common_dir.as_str()).join("worktrees");
    match (git_dir, fs.realpath(&own, o).await) {
        (Ok(git_dir), Ok(own)) => !git_dir.starts_with(own),
        _ => false,
    }
}

/// The branch that a rebase or a bisect in the detached `wt` goes back to, from the files git
/// keeps for it; `None` when there is none or they can't be read.
pub(crate) async fn held_branch(
    fs: &dyn FileSystemPort,
    wt: &Worktree,
    o: &CallOptions,
) -> Option<RefName> {
    if !wt.is_detached || wt.prunable.is_some() {
        return None;
    }
    let root = Path::new(wt.path.as_str());
    let dot_git = root.join(".git");
    // A linked worktree has a file there that names its git directory, from the worktree when
    // the path is relative.
    let dir = match fs.read_text(&dot_git, o).await {
        Ok(text) => root.join(text.strip_prefix("gitdir:")?.trim()),
        Err(_) => dot_git,
    };
    for file in ["rebase-merge/head-name", "rebase-apply/head-name"] {
        if let Ok(text) = fs.read_text(&dir.join(file), o).await {
            // "detached HEAD" when it did not start at a branch.
            return RefName::parse(text.trim()).ok();
        }
    }
    let start = fs.read_text(&dir.join("BISECT_START"), o).await.ok()?;
    let start = start.trim();
    let short = start.strip_prefix("refs/heads/").unwrap_or(start);
    if short.is_empty() || Oid::parse(short).is_ok() {
        return None;
    }
    RefName::parse(&format!("refs/heads/{short}")).ok()
}

impl WorktreeLoss {
    fn new(wt: &Worktree) -> Self {
        Self {
            path: wt.path.as_str().to_owned(),
            head: wt.head.as_ref().map(|h| h.as_str().to_owned()),
            branch: wt.branch.as_ref().map(|b| b.as_str().to_owned()),
            locked: wt.locked.as_ref().map(|l| WorktreeLockInfo {
                reason: l.reason.clone(),
            }),
            missing: false,
            staged: Vec::new(),
            unstaged: Vec::new(),
            untracked: Vec::new(),
            conflicted: Vec::new(),
            unwatched: Vec::new(),
            operation: gitaverse_domain::RepositoryOperationState::None,
            commits: 0,
            branch_commits: 0,
            settings: Vec::new(),
            ignored: Vec::new(),
            unread: Vec::new(),
            build: Vec::new(),
            nested: Vec::new(),
            worktrees: Vec::new(),
            has_submodules: false,
            submodule_data: false,
            set_aside: Vec::new(),
            own_config: false,
            written: Vec::new(),
            fingerprint: String::new(),
        }
    }

    /// The changed, staged, new and conflicted files.
    pub(crate) fn files(&self) -> impl Iterator<Item = &String> {
        [
            &self.staged,
            &self.unstaged,
            &self.untracked,
            &self.conflicted,
            &self.unwatched,
        ]
        .into_iter()
        .flatten()
    }

    /// A short mark of everything this names, build output apart (it comes and goes and can be
    /// made again): two reads with the same mark lose the same things. It is compared within
    /// one run of the program and never stored.
    fn mark(&self) -> String {
        let mut h = DefaultHasher::new();
        (&self.path, &self.branch, self.missing).hash(&mut h);
        self.locked.is_some().hash(&mut h);
        for list in [
            &self.staged,
            &self.unstaged,
            &self.untracked,
            &self.conflicted,
            &self.unwatched,
            &self.settings,
            &self.ignored,
            &self.unread,
            &self.nested,
            &self.worktrees,
        ] {
            let mut sorted: Vec<&String> = list.iter().collect();
            sorted.sort_unstable();
            sorted.hash(&mut h);
        }
        std::mem::discriminant(&self.operation).hash(&mut h);
        (self.commits, self.branch_commits).hash(&mut h);
        // Which commits, only when some would be lost: the branch keeps the others.
        if self.commits > 0 || self.branch_commits > 0 {
            self.head.hash(&mut h);
        }
        (self.has_submodules, self.submodule_data, self.own_config).hash(&mut h);
        for set_aside in &self.set_aside {
            set_aside.commit.hash(&mut h);
        }
        self.written.hash(&mut h);
        format!("{:016x}", h.finish())
    }

    /// Files a path under each kind of change it has: a file can be staged and changed again.
    /// `at` is the folder of the repository that names it.
    fn add(&mut self, at: &str, e: &StatusEntry) {
        let path = format!("{at}{}", e.path.as_str());
        if e.conflict.is_some()
            || e.index == StatusCode::Unmerged
            || e.worktree == StatusCode::Unmerged
        {
            self.conflicted.push(path);
        } else if e.index == StatusCode::Untracked || e.worktree == StatusCode::Untracked {
            self.untracked.push(path);
        } else {
            if e.index != StatusCode::Unmodified {
                self.staged.push(path.clone());
            }
            if e.worktree != StatusCode::Unmodified {
                self.unstaged.push(path);
            }
        }
    }
}

/// The files that `loss` names, as they are now: one that somebody goes on writing keeps its
/// name. A file that is deleted has no state.
async fn written(
    fs: &dyn FileSystemPort,
    loss: &WorktreeLoss,
    o: &CallOptions,
) -> Result<Vec<LostFile>> {
    let named: BTreeSet<&String> = loss
        .files()
        .chain(&loss.settings)
        .chain(&loss.ignored)
        .collect();
    let root = Path::new(&loss.path);
    let mut out = Vec::new();
    for path in named {
        match fs.stat(&root.join(path), o).await {
            Ok(Some(now)) if now.kind == FileKind::File => out.push(LostFile {
                path: path.clone(),
                size: now.size,
                modified: now.mtime_ms,
            }),
            Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                return Err(e);
            }
            // A folder, or a file that is not there.
            _ => {}
        }
    }
    Ok(out)
}

/// The folder `inner` is inside `outer`.
fn is_inside(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer.trim_end_matches(['/', '\\']))
        .is_some_and(|rest| rest.starts_with(['/', '\\']))
}

/// The other worktrees whose folder is inside the folder of `wt`, relative to it: they would be
/// deleted with it. One whose folder is gone is not there to lose.
pub(crate) fn worktrees_inside(listed: &[Worktree], wt: &Worktree) -> Vec<String> {
    let outer = wt.path.as_str().trim_end_matches(['/', '\\']);
    listed
        .iter()
        .filter(|w| w.prunable.is_none() && is_inside(outer, w.path.as_str()))
        .map(|w| {
            w.path.as_str()[outer.len()..]
                .trim_start_matches(['/', '\\'])
                .to_owned()
        })
        .collect()
}

/// An ignored folder to look into.
struct Visit {
    /// The ignored entry of git's list it belongs to.
    top: String,
    /// Its path, relative to the worktree.
    path: String,
    /// For build output, how many folders deeper it is searched.
    build: Option<usize>,
}

impl Visit {
    /// The ignored folder `top` (`build/`) itself.
    fn of(top: &str, build: bool) -> Option<Self> {
        let path = top.strip_suffix('/')?;
        let shared = !path.split('/').any(is_brought);
        Some(Self {
            top: top.to_owned(),
            path: path.to_owned(),
            build: build.then_some(if shared { BUILD_LEVELS } else { 0 }),
        })
    }

    /// The shared build folder `path` inside this one, which is not build output.
    fn build_below(&self, path: String) -> Self {
        Self {
            top: self.top.clone(),
            path,
            build: Some(BUILD_LEVELS),
        }
    }

    fn is_top(&self) -> bool {
        self.top.len() == self.path.len() + 1
    }

    /// The folder `path` inside this one.
    fn below(&self, path: String) -> Self {
        Self {
            top: self.top.clone(),
            path,
            build: self.build.map(|levels| levels.saturating_sub(1)),
        }
    }
}

/// Looks for what git does not name: repositories below new and ignored folders, and settings
/// files below ignored ones. The folders are read level by level, [`LOOKED_AT`] entries in all;
/// one that is not read to its end goes to `unread`. The folders inside build output come last
/// and are never `unread`: nobody expects work of their own there. What packages and tools bring
/// along ([`is_brought`]) is not looked into.
async fn look_inside(
    fs: &dyn FileSystemPort,
    root: &str,
    loss: &mut WorktreeLoss,
    o: &CallOptions,
) -> Result<()> {
    let root = Path::new(root);
    let worktrees = loss.worktrees.clone();
    let is_worktree = |path: &str| worktrees.iter().any(|w| w == path);
    // Git lists every new file, and a new repository as one path.
    for path in &loss.untracked {
        if !is_worktree(path) && fs.exists(&root.join(path).join(".git"), o).await {
            loss.nested.push(path.clone());
        }
    }
    let ignored = loss.ignored.iter().filter_map(|p| Visit::of(p, false));
    let build = loss.build.iter().filter_map(|p| Visit::of(p, true));
    let mut queue: VecDeque<Visit> = ignored.chain(build).collect();
    let mut in_build = VecDeque::new();
    let mut left = LOOKED_AT;
    while let Some(visit) = queue.pop_front().or_else(|| in_build.pop_front()) {
        if loss.unread.contains(&visit.top) {
            continue;
        }
        let entries = match fs.read_dir(&root.join(&visit.path), o).await {
            Ok(entries) if entries.len() <= left => entries,
            Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                return Err(e);
            }
            // It went away since git named it.
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Ok(_) | Err(_) => {
                if visit.build.is_none() {
                    loss.unread.push(visit.top);
                }
                continue;
            }
        };
        left -= entries.len();
        if entries.iter().any(|e| e.name == ".git") {
            if !is_worktree(&visit.path) {
                loss.nested.push(visit.path);
            }
            continue;
        }
        for entry in entries {
            let name = entry.name.to_string_lossy();
            let path = format!("{}/{name}", visit.path);
            if entry.kind != FileKind::Directory {
                if looks_like_local_settings(&path) {
                    loss.settings.push(path);
                }
                continue;
            }
            match visit.build {
                None if !is_build_folder(&name) => queue.push_back(visit.below(path)),
                None if !is_brought(&name) => in_build.push_back(visit.build_below(path)),
                // A folder of clones.
                Some(_) if visit.is_top() && fs.exists(&root.join(&path).join(".git"), o).await => {
                    if !is_worktree(&path) {
                        loss.nested.push(path);
                    }
                }
                Some(levels) if levels > 0 && !is_brought(&name) => {
                    in_build.push_back(visit.below(path));
                }
                None | Some(_) => {}
            }
        }
    }
    Ok(())
}

fn is_build_folder(name: &str) -> bool {
    BUILD_FOLDERS.contains(&name.to_lowercase().as_str())
}

/// The folder `name` is filled by a tool or by packages alone.
fn is_brought(name: &str) -> bool {
    let name = name.to_lowercase();
    let name = name.as_str();
    PACKAGE_FOLDERS.contains(&name)
        || (BUILD_FOLDERS.contains(&name) && !SHARED_FOLDERS.contains(&name))
}

/// Whether an ignored entry is what a build, a package manager or the system can make again: it
/// is in a folder known for that (`target/`, `node_modules/`), or a log or cache file.
pub(crate) fn is_build_output(entry: &str) -> bool {
    const NAMES: [&str; 4] = [".ds_store", "thumbs.db", ".eslintcache", "npm-debug.log"];
    const ENDINGS: [&str; 7] = [
        ".log",
        ".o",
        ".obj",
        ".pyc",
        ".class",
        ".tsbuildinfo",
        ".tmp",
    ];
    let (folders, name) = entry.rsplit_once('/').unwrap_or(("", entry));
    let name = name.to_lowercase();
    folders.split('/').any(is_build_folder)
        || NAMES.contains(&name.as_str())
        || ENDINGS.iter().any(|e| name.ends_with(e))
}

/// Whether an ignored file is one that nobody can build again: local settings, keys and small
/// databases (`.env`, `settings.local.json`, `server.pem`, `dev.sqlite`).
pub(crate) fn looks_like_local_settings(path: &str) -> bool {
    const NAMES: [&str; 6] = [
        ".envrc",
        ".npmrc",
        ".netrc",
        ".pypirc",
        "local.properties",
        "id_rsa",
    ];
    const ENDINGS: [&str; 13] = [
        ".env",
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        ".jks",
        ".keystore",
        ".tfvars",
        ".sqlite",
        ".sqlite3",
        ".db",
        ".local",
        ".secret",
    ];
    const STARTS: [&str; 4] = [".env.", "secrets.", "credentials.", ".secrets"];
    if path.ends_with('/') {
        return false;
    }
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    NAMES.contains(&name.as_str())
        || ENDINGS.iter().any(|e| name.ends_with(e))
        || STARTS.iter().any(|s| name.starts_with(s))
        || name.contains(".local.")
}

#[cfg(test)]
mod tests {
    use super::{is_build_output, is_inside, looks_like_local_settings};

    #[test]
    fn build_output_is_told_from_other_ignored_folders() {
        for p in [
            "target/",
            "apps/web/node_modules/",
            "dist/main.js",
            "run.log",
            "src/.DS_Store",
        ] {
            assert!(is_build_output(p), "{p}");
        }
        for p in ["vendor/", ".claude/", "notes.txt", "targets/", "build.txt"] {
            assert!(!is_build_output(p), "{p}");
        }
    }

    #[test]
    fn a_folder_is_inside_another_only_below_it() {
        assert!(is_inside("/code/shop", "/code/shop/.claude/one"));
        assert!(is_inside("C:\\code\\", "C:\\code\\shop"));
        assert!(!is_inside("/code/shop", "/code/shop-login"));
        assert!(!is_inside("/code/shop", "/code/shop"));
    }

    #[test]
    fn local_settings_keys_and_databases_are_told_from_build_output() {
        for p in [
            ".env",
            "apps/web/.env.local",
            "config/prod.env",
            ".claude/settings.local.json",
            "certs/dev.pem",
            "local.properties",
            "data/dev.sqlite3",
            "infra/live.tfvars",
            "Secrets.toml",
        ] {
            assert!(looks_like_local_settings(p), "{p}");
        }
        for p in [
            "target/",
            ".env/",
            "app.log",
            "dist/main.js",
            ".DS_Store",
            "environment.o",
        ] {
            assert!(!looks_like_local_settings(p), "{p}");
        }
    }
}

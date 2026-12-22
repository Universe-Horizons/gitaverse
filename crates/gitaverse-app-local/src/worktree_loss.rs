//! What removing a worktree would delete (F-066). `git worktree remove` protects changed and new
//! files only: ignored files, an operation in progress, commits of a detached HEAD and
//! repositories below an ignored folder go without a word. The interface reads all of it before
//! it asks, the removal reads it once more right before it deletes the folder, and undo and redo
//! read it before they remove one again. Rust addition.

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use gitaverse_domain::{
    Oid, RefName, RepositoryInfo, StatusCode, StatusEntry, UntrackedMode, WorkingTreeStatus,
    Worktree,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    CommitLogPort, FileKind, FileSystemPort, RepositoryDiscoveryPort, StatusOptions, StatusPort,
};

use crate::handlers::worktree::same_path;
use crate::support::local_error;
use crate::types::{WorktreeChanges, WorktreeLockInfo, WorktreeLoss};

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

/// The ports a worktree is read with. They belong to the repository; `info` below is the
/// worktree's own.
#[derive(Clone, Copy)]
pub(crate) struct WorktreeReader<'a> {
    pub discovery: &'a dyn RepositoryDiscoveryPort,
    pub status: &'a dyn StatusPort,
    pub log: &'a dyn CommitLogPort,
}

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
    /// another repository, which is what git would find: that is refused.
    pub(crate) async fn info(&self, path: &str, o: &CallOptions) -> Result<RepositoryInfo> {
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
        info: &RepositoryInfo,
        oid: &Oid,
        without: Option<&RefName>,
        o: &CallOptions,
    ) -> Result<u32> {
        self.log.count_unreferenced(info, oid, without, o).await
    }

    /// Everything that goes with `wt`, one of `listed`. `info` is the repository of the caller,
    /// which also answers for a worktree whose folder is missing.
    pub(crate) async fn loss(
        &self,
        fs: &dyn FileSystemPort,
        info: &RepositoryInfo,
        listed: &[Worktree],
        wt: &Worktree,
        o: &CallOptions,
    ) -> Result<WorktreeLoss> {
        let mut loss = self.read_loss(fs, info, listed, wt, o).await?;
        loss.fingerprint = loss.mark();
        Ok(loss)
    }

    async fn read_loss(
        &self,
        fs: &dyn FileSystemPort,
        info: &RepositoryInfo,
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
                None => self.lost_commits(info, head, None, o).await?,
            };
            if let Some(branch) = &wt.branch {
                loss.branch_commits = self.lost_commits(info, head, Some(branch), o).await?;
            }
        }
        if loss.missing {
            return Ok(loss);
        }
        // A folder that was replaced by a link to another worktree: what is in it is not its own.
        let real = fs.realpath(Path::new(path), o).await?;
        let real = real.to_string_lossy();
        if !same_path(&real, path) && listed.iter().any(|w| same_path(w.path.as_str(), &real)) {
            return Err(unlinked(path));
        }
        let own = self.info(path, o).await?;
        let status = self.read_status(&own, o).await?;
        for entry in status.entries {
            loss.add(&entry);
        }
        loss.operation = status.operation;
        loss.unwatched = self.status.unwatched_changes(&own, o).await?;
        for entry in self.status.ignored_entries(&own, o).await? {
            if looks_like_local_settings(&entry) {
                loss.settings.push(entry);
            } else if is_build_output(&entry) {
                loss.build.push(entry);
            } else {
                loss.ignored.push(entry);
            }
        }
        loss.worktrees = worktrees_inside(listed, wt);
        look_inside(fs, path, &mut loss, o).await?;
        loss.has_submodules = fs.exists(&Path::new(path).join(".gitmodules"), o).await;
        loss.submodule_data = fs
            .exists(&Path::new(own.git_dir.as_str()).join("modules"), o)
            .await;
        Ok(loss)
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
        (self.has_submodules, self.submodule_data).hash(&mut h);
        format!("{:016x}", h.finish())
    }

    /// Files a path under each kind of change it has: a file can be staged and changed again.
    fn add(&mut self, e: &StatusEntry) {
        let path = e.path.as_str().to_owned();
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
    /// Build output: only the folders right below it are looked at (a folder of clones).
    build: bool,
}

/// Looks for what git does not name: repositories below new and ignored folders, and settings
/// files below ignored ones. The folders are read level by level, [`LOOKED_AT`] entries in all;
/// one that is not read to its end goes to `unread`.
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
    let folders = |list: &[String], build: bool| -> Vec<Visit> {
        list.iter()
            .filter_map(|p| p.strip_suffix('/'))
            .map(|p| Visit {
                top: format!("{p}/"),
                path: p.to_owned(),
                build,
            })
            .collect()
    };
    let mut queue = VecDeque::from(folders(&loss.ignored, false));
    queue.extend(folders(&loss.build, true));
    let mut left = LOOKED_AT;
    while let Some(visit) = queue.pop_front() {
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
                // Nobody expects work of their own in build output.
                if !visit.build {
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
            let path = format!("{}/{}", visit.path, entry.name.to_string_lossy());
            if entry.kind != FileKind::Directory {
                if looks_like_local_settings(&path) {
                    loss.settings.push(path);
                }
            } else if visit.build {
                if !is_worktree(&path) && fs.exists(&root.join(&path).join(".git"), o).await {
                    loss.nested.push(path);
                }
            } else if !is_build_folder(&entry.name.to_string_lossy()) {
                queue.push_back(Visit {
                    top: visit.top.clone(),
                    path,
                    build: false,
                });
            }
        }
    }
    Ok(())
}

fn is_build_folder(name: &str) -> bool {
    BUILD_FOLDERS.contains(&name.to_lowercase().as_str())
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

//! What removing a worktree would delete (F-066). `git worktree remove` protects changed and new
//! files only: ignored files, an operation in progress, commits of a detached HEAD and
//! repositories below an ignored folder go without a word. The interface reads all of it before
//! it asks, and undo and redo read it before they remove a folder again. Rust addition.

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

    /// Everything that goes with `wt`. `info` is the repository of the caller, which also
    /// answers for a worktree whose folder is missing.
    pub(crate) async fn loss(
        &self,
        fs: &dyn FileSystemPort,
        info: &RepositoryInfo,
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
        let own = self.info(path, o).await?;
        let status = self.read_status(&own, o).await?;
        for entry in status.entries {
            loss.add(&entry);
        }
        loss.operation = status.operation;
        let (settings, ignored) = self
            .status
            .ignored_entries(&own, o)
            .await?
            .into_iter()
            .partition(|p| looks_like_local_settings(p));
        loss.settings = settings;
        loss.ignored = ignored;
        loss.nested = nested_repositories(fs, path, &loss, o).await?;
        loss.has_submodules = fs.exists(&Path::new(path).join(".gitmodules"), o).await;
        loss.submodule_data = fs
            .exists(&Path::new(own.git_dir.as_str()).join("modules"), o)
            .await;
        Ok(loss)
    }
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
            operation: gitaverse_domain::RepositoryOperationState::None,
            commits: 0,
            branch_commits: 0,
            settings: Vec::new(),
            ignored: Vec::new(),
            nested: Vec::new(),
            has_submodules: false,
            submodule_data: false,
        }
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

/// Repositories inside the worktree that git does not look into: a new or ignored folder with a
/// `.git` of its own, or one directly below such a folder (a folder of clones).
async fn nested_repositories(
    fs: &dyn FileSystemPort,
    root: &str,
    loss: &WorktreeLoss,
    o: &CallOptions,
) -> Result<Vec<String>> {
    let mut found = Vec::new();
    // Git lists every new file, and a new repository as one path.
    for path in &loss.untracked {
        if fs.exists(&Path::new(root).join(path).join(".git"), o).await {
            found.push(path.clone());
        }
    }
    for folder in loss.ignored.iter().filter_map(|p| p.strip_suffix('/')) {
        let path = Path::new(root).join(folder);
        if fs.exists(&path.join(".git"), o).await {
            found.push(folder.to_owned());
            continue;
        }
        for child in fs.read_dir(&path, o).await? {
            if child.kind == FileKind::Directory
                && fs.exists(&path.join(&child.name).join(".git"), o).await
            {
                found.push(format!("{folder}/{}", child.name.to_string_lossy()));
            }
        }
    }
    Ok(found)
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
    use super::looks_like_local_settings;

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

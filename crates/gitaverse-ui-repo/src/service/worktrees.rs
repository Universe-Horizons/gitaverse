//! The worktrees of a repository (Rust addition, F-066): the list, the changes in each and what
//! removing one loses. The calls are the core's own (`worktree.*`); this module maps their
//! records to the view model's.

use std::path::Path;
use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_api::{ApiCallOptions, ErrorDto, RepoIdParams};
use gitaverse_api_local::methods::{
    WorktreeAdd, WorktreeChanges, WorktreeList, WorktreeLoss as WorktreeLossRead, WorktreeRemove,
};
use gitaverse_api_local::{
    WorktreeAddParams, WorktreeDto, WorktreeLossDto, WorktreeRemoveParams, WorktreeUnlockParams,
};
use gitaverse_domain::RepositoryOperationState;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::FileSystemPort;
use gitaverse_ui_model::{
    BridgeError, BridgeResult, LostFile, Missing, OperationKind, Worktree, WorktreeLoss,
    WorktreeSource,
};

use super::{RepoService, bridge_error, lock, warnings};

/// The name of a local branch from its full ref name.
fn branch_name(full: &str) -> String {
    full.strip_prefix("refs/heads/").unwrap_or(full).to_owned()
}

/// `path` without trailing separators, with `/` between folders.
fn plain(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_owned()
}

/// A row of the core's list; `current` is the folder of the tab's own worktree.
fn to_worktree(w: &WorktreeDto, current: &str) -> Worktree {
    Worktree {
        path: w.path.clone(),
        branch: w.branch.as_deref().map(branch_name),
        held_branch: w.held_branch.as_deref().map(branch_name),
        head: w.head.clone(),
        is_current: plain(&w.path) == plain(current),
        is_main: w.is_main,
        is_bare: w.is_bare,
        locked: w.locked.is_some(),
        lock_reason: w.locked.as_ref().and_then(|l| l.reason.clone()),
        missing: w.prunable.as_ref().map(|_| Missing::NoFolder),
        loose_commits: w.loose_commits,
        changes: None,
    }
}

/// Why the folder of `w` can't be used, as the disk says it; `others` are the paths of the
/// repository's other worktrees. git calls neither a locked worktree without its folder nor a
/// folder replaced by a link missing.
async fn missing_on_disk(
    files: &dyn FileSystemPort,
    w: &Worktree,
    others: &[String],
    o: &CallOptions,
) -> Option<Missing> {
    let path = Path::new(&w.path);
    match files.stat(path, o).await {
        Ok(None) => return Some(Missing::NoFolder),
        // A disk that can't answer: what git said stays.
        Err(_) => return w.missing,
        Ok(Some(_)) => {}
    }
    if w.is_main || w.is_bare {
        return None;
    }
    if let Ok(real) = files.realpath(path, o).await {
        let real = plain(&real.to_string_lossy());
        if real != plain(&w.path) && others.iter().any(|other| plain(other) == real) {
            return Some(Missing::Link);
        }
    }
    let connected = files.stat(&path.join(".git"), o).await;
    matches!(connected, Ok(None))
        .then_some(Missing::Unlinked)
        .or(w.missing.map(|_| Missing::Unlinked))
}

fn operation_kind(state: &RepositoryOperationState) -> OperationKind {
    match state {
        RepositoryOperationState::None => OperationKind::None,
        RepositoryOperationState::Merge { .. } => OperationKind::Merge,
        RepositoryOperationState::Rebase { .. } => OperationKind::Rebase,
        RepositoryOperationState::CherryPick { .. } => OperationKind::CherryPick,
        RepositoryOperationState::Revert { .. } => OperationKind::Revert,
        RepositoryOperationState::Bisect => OperationKind::Bisect,
    }
}

fn to_loss(l: WorktreeLossDto) -> WorktreeLoss {
    WorktreeLoss {
        head: l.head,
        branch: l.branch.as_deref().map(branch_name),
        locked: l.locked.is_some(),
        missing: l.missing,
        staged: l.staged,
        unstaged: l.unstaged,
        untracked: l.untracked,
        conflicted: l.conflicted,
        unwatched: l.unwatched,
        operation: operation_kind(&l.operation),
        commits: l.commits,
        branch_commits: l.branch_commits,
        settings: l.settings,
        ignored: l.ignored,
        unread: l.unread,
        build: l.build,
        nested: l.nested,
        worktrees: l.worktrees,
        has_submodules: l.has_submodules,
        submodule_data: l.submodule_data,
        written: l
            .written
            .into_iter()
            .map(|f| LostFile {
                path: f.path,
                size: f.size,
                modified: f.modified,
            })
            .collect(),
        fingerprint: l.fingerprint,
    }
}

/// The first of `path`, `path-2`, `path-3`, ... where nothing is and that is not in `taken`.
///
/// # Errors
///
/// The file system's error when a place can't be looked at.
pub async fn free_folder(
    fs: &dyn FileSystemPort,
    path: &str,
    taken: &[String],
    o: &CallOptions,
) -> BridgeResult<String> {
    let mut n = 1_u32;
    loop {
        let candidate = match n {
            1 => path.to_owned(),
            n => format!("{path}-{n}"),
        };
        let there = fs
            .stat(Path::new(&candidate), o)
            .await
            .map_err(|e| BridgeError {
                code: e.code().as_str().to_owned(),
                message: e.to_string(),
            })?;
        if there.is_none() && !taken.iter().any(|t| plain(t) == plain(&candidate)) {
            return Ok(candidate);
        }
        n += 1;
    }
}

impl RepoService {
    /// The worktrees of the repository (`worktree.list`), without their changes. With `files`,
    /// the disk says which ones can't be used, also when git does not.
    ///
    /// # Errors
    ///
    /// The core's error when git can't list them.
    pub async fn worktrees(
        &self,
        repo_id: &str,
        files: Option<Arc<dyn FileSystemPort>>,
        o: &CallOptions,
    ) -> BridgeResult<Vec<Worktree>> {
        let s = self.scoped(Some(repo_id), o);
        let mut current = lock(&self.sessions)
            .paths
            .get(repo_id)
            .cloned()
            .unwrap_or_default();
        // A repository keeps the spelling it was opened with (`/tmp/x`); git lists real paths
        // (`/private/tmp/x`).
        if let Some(files) = &files
            && let Ok(real) = files.realpath(Path::new(&current), o).await
        {
            current = real.to_string_lossy().into_owned();
        }
        let read = self
            .client
            .call::<WorktreeList>(
                RepoIdParams {
                    repo_id: repo_id.to_owned(),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        let mut list: Vec<Worktree> = read
            .worktrees
            .iter()
            .map(|w| to_worktree(w, &current))
            .collect();
        if let Some(files) = files {
            let paths: Vec<String> = list.iter().map(|w| w.path.clone()).collect();
            for w in &mut list {
                w.missing = missing_on_disk(files.as_ref(), w, &paths, o).await;
            }
        }
        Ok(list)
    }

    /// The number of changed files in each of `paths` (`worktree.changes`), two at a time;
    /// `None` for one that can't be read.
    pub async fn worktree_changes(
        &self,
        repo_id: &str,
        paths: &[String],
        o: &CallOptions,
    ) -> Vec<Option<u32>> {
        let s = self.scoped(Some(repo_id), o);
        let count = |path: String| {
            let read = self.client.call::<WorktreeChanges>(
                WorktreeUnlockParams {
                    repo_id: repo_id.to_owned(),
                    path,
                },
                &s.opts,
            );
            async move {
                match read.await {
                    Ok(r) => Some(r.changed),
                    Err(e) => {
                        tracing::debug!(code = e.code.as_str(), "ui.repo.worktreeUnreadable");
                        None
                    }
                }
            }
        };
        let mut out = Vec::with_capacity(paths.len());
        for pair in paths.chunks(2) {
            match pair {
                [a, b] => {
                    let (a, b) = zip(count(a.clone()), count(b.clone())).await;
                    out.extend([a, b]);
                }
                rest => {
                    for path in rest {
                        out.push(count(path.clone()).await);
                    }
                }
            }
        }
        out
    }

    /// What removing the worktree `path` loses (`worktree.loss`).
    ///
    /// # Errors
    ///
    /// The core's error when any part of it can't be read: nothing may be removed then.
    pub async fn worktree_loss(
        &self,
        repo_id: &str,
        path: &str,
        o: &CallOptions,
    ) -> BridgeResult<WorktreeLoss> {
        let s = self.scoped(Some(repo_id), o);
        self.client
            .call::<WorktreeLossRead>(
                WorktreeUnlockParams {
                    repo_id: repo_id.to_owned(),
                    path: path.to_owned(),
                },
                &s.opts,
            )
            .await
            .map(to_loss)
            .map_err(|e| bridge_error(&e))
    }

    /// `worktree.add` as the window means it: never with force. What git said when a hook
    /// failed after the worktree was made is a warning.
    pub(super) async fn add_worktree(
        &self,
        repo_id: &str,
        path: &str,
        source: &WorktreeSource,
        opts: &ApiCallOptions,
    ) -> Result<Vec<String>, ErrorDto> {
        let (branch, new_branch, commitish, track) = match source {
            WorktreeSource::Branch(name) => (Some(name.clone()), None, None, None),
            WorktreeSource::Remote { branch, name } => {
                (None, Some(name.clone()), Some(branch.clone()), Some(true))
            }
            // A branch made from `origin/main` is new work, not a copy of `main`.
            WorktreeSource::New { name, at } => {
                (None, Some(name.clone()), Some(at.clone()), Some(false))
            }
        };
        self.client
            .call::<WorktreeAdd>(
                WorktreeAddParams {
                    repo_id: repo_id.to_owned(),
                    path: path.to_owned(),
                    branch,
                    new_branch,
                    commitish,
                    track,
                    detach: None,
                    force: None,
                    outside: Some(true),
                },
                opts,
            )
            .await
            .map(|r| {
                let mut out = warnings(r.warnings.iter().map(|w| &w.message));
                if let Some(problem) = r.value.get("problem").and_then(|v| v.as_str()) {
                    out.push(format!("The worktree is made, but git reported: {problem}"));
                }
                out
            })
    }

    /// `worktree.remove`; a branch that could not be deleted with it is a warning.
    pub(super) async fn remove_worktree(
        &self,
        params: WorktreeRemoveParams,
        opts: &ApiCallOptions,
    ) -> Result<Vec<String>, ErrorDto> {
        let r = self.client.call::<WorktreeRemove>(params, opts).await?;
        let mut out = warnings(r.warnings.iter().map(|w| &w.message));
        if let Some(kept) = r.value.get("keptBranch").and_then(|v| v.as_str()) {
            out.push(format!(
                "The worktree is gone, but its branch {} could not be deleted.",
                branch_name(kept)
            ));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_adapter_os::OsFileSystem;

    use super::*;

    #[test]
    fn a_taken_folder_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        std::fs::create_dir(path("shop-login")).unwrap();
        std::fs::write(path("shop-login-2"), "a file").unwrap();
        let free = |path: String, taken: Vec<String>| {
            smol::block_on(async move {
                free_folder(&OsFileSystem::new(), &path, &taken, &CallOptions::default())
                    .await
                    .unwrap()
            })
        };
        assert_eq!(free(path("shop-new"), Vec::new()), path("shop-new"));
        assert_eq!(free(path("shop-login"), Vec::new()), path("shop-login-3"));
        // A worktree that is registered there but whose folder is gone.
        assert_eq!(
            free(path("shop-login"), vec![path("shop-login-3")]),
            path("shop-login-4")
        );
    }

    #[test]
    fn paths_are_compared_without_their_trailing_separator() {
        assert_eq!(plain("C:\\code\\shop\\"), "C:/code/shop");
        assert_eq!(plain("/code/shop/"), "/code/shop");
    }
}

//! The repositories below a folder (Rust addition, F-195): the folder home's scan and its rows'
//! summaries. The calls are the core's own: `folders.scan` and `folders.repos`; this module
//! only maps their records to the view model's.

use gitaverse_api_productivity::methods::{FoldersRepos, FoldersScan};
use gitaverse_api_productivity::{
    FolderRepoDto, FolderRepoSummariesDto, FolderRepoSummaryDto, FolderScanDto, FoldersReposParams,
    FoldersScanParams, LastCommitDto, MAX_FOLDER_REPO_PATHS,
};
use gitaverse_application::WipOperation;
use gitaverse_domain::HeadKind;
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::folder_repos::{
    LastCommit, RepoHead, SCAN_DEPTH_MAX, SCAN_DIRECTORIES_MAX, ScanCut, scan_depth,
    scan_directories,
};
use gitaverse_ui_model::{
    BridgeResult, FolderRepo, FolderRepoKind, FolderRepoSummaries, FolderRepoSummary, FolderScan,
};

use super::{RepoService, bridge_error, render_message};

/// The most repositories a scan lists.
const SCAN_MAX_REPOS: u32 = 500;

impl RepoService {
    /// Looks for the git repositories below `path` (`folders.scan`). `scan_id` names the scan in
    /// its `folders.scanProgress` events; `deeper` is how many times "Scan deeper" was pressed.
    ///
    /// # Errors
    ///
    /// The core's error: `InvalidArgument` (not an absolute folder), `NotFound`, `Io`, and
    /// `Cancelled` when `o` is cancelled.
    pub async fn scan_folder_repos(
        &self,
        path: &str,
        scan_id: &str,
        deeper: u8,
        o: &CallOptions,
    ) -> BridgeResult<FolderScan> {
        let s = self.scoped(None, o);
        let dto = self
            .client
            .call::<FoldersScan>(
                FoldersScanParams {
                    path: path.to_owned(),
                    scan_id: Some(scan_id.to_owned()),
                    max_depth: Some(scan_depth(deeper).min(SCAN_DEPTH_MAX)),
                    max_repos: Some(SCAN_MAX_REPOS),
                    max_directories: Some(scan_directories(deeper).min(SCAN_DIRECTORIES_MAX)),
                    include_hidden: None,
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(to_scan(&dto))
    }

    /// The branch, changes and last commit of each of `paths` (`folders.repos`), asked for in
    /// requests of at most 64 paths. A repository that cannot be read is one of the answer's
    /// failures, with the rendered message of its error.
    ///
    /// # Errors
    ///
    /// The core's error of a whole request, `Cancelled` when `o` is cancelled.
    pub async fn folder_repo_summaries(
        &self,
        paths: &[String],
        o: &CallOptions,
    ) -> BridgeResult<FolderRepoSummaries> {
        let s = self.scoped(None, o);
        let mut out = FolderRepoSummaries::default();
        for chunk in paths.chunks(MAX_FOLDER_REPO_PATHS) {
            let dto = self
                .client
                .call::<FoldersRepos>(
                    FoldersReposParams {
                        paths: chunk.to_vec(),
                        concurrency: None,
                    },
                    &s.opts,
                )
                .await
                .map_err(|e| bridge_error(&e))?;
            let part = to_summaries(&dto);
            out.repos.extend(part.repos);
            out.failures.extend(part.failures);
        }
        Ok(out)
    }
}

/// A linked worktree's main repository as the row names it: its path relative to the scanned
/// folder, with `/` separators, when it lies inside that folder; otherwise the core's absolute
/// path. The scanned folder, in the scan's spelling, is the row's `path` without its trailing
/// `rel` (`path` is `<folder>/<rel>`). When `path` does not end in `rel`, or `main` does not
/// lie below the folder, `main` is left as it is.
fn main_as_named(r: &FolderRepoDto, main: &str) -> String {
    let rel = r.rel.trim_matches('/');
    let path = r.path.replace('\\', "/");
    let below = (!rel.is_empty())
        .then(|| path.strip_suffix(rel))
        .flatten()
        .filter(|folder| folder.ends_with('/'))
        .and_then(|folder| {
            main.replace('\\', "/")
                .strip_prefix(folder)
                .map(str::to_owned)
        })
        .map(|rest| rest.trim_end_matches('/').to_owned())
        .filter(|rest| !rest.is_empty());
    below.unwrap_or_else(|| main.to_owned())
}

/// The view model's repository of a scan's (also of a `folders.scanProgress` event's): a linked
/// worktree's main repository inside the scanned folder is named relative to it
/// ([`main_as_named`]).
pub(crate) fn to_repo(r: &FolderRepoDto) -> FolderRepo {
    let kind = match r.kind.as_str() {
        "linkedWorktree" => FolderRepoKind::LinkedWorktree {
            main: r.main.as_deref().map(|main| main_as_named(r, main)),
        },
        "submodule" => FolderRepoKind::Submodule,
        "bare" => FolderRepoKind::Bare,
        _ => FolderRepoKind::Repository,
    };
    FolderRepo {
        path: r.path.clone(),
        rel: r.rel.clone(),
        kind,
        via_symlink: r.via_symlink,
        depth: r.depth,
    }
}

/// The view model's scan of the core's.
pub(super) fn to_scan(d: &FolderScanDto) -> FolderScan {
    FolderScan {
        root: d.root.clone(),
        repos: d.repos.iter().map(to_repo).collect(),
        cut: match d.cut.as_deref() {
            Some("repos") => Some(ScanCut::Repos),
            Some("directories") => Some(ScanCut::Directories),
            _ => None,
        },
        depth_limited: d.depth_limited,
        unreadable: d.unreadable,
        directories: d.directories,
    }
}

fn count(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn operation(op: WipOperation) -> Option<String> {
    let word = match op {
        WipOperation::None => return None,
        WipOperation::Merge => "merge",
        WipOperation::Rebase => "rebase",
        WipOperation::CherryPick => "cherry-pick",
        WipOperation::Revert => "revert",
        WipOperation::Bisect => "bisect",
    };
    Some(word.to_owned())
}

fn last_commit(c: &LastCommitDto) -> LastCommit {
    LastCommit {
        oid: c.oid.clone(),
        summary: c.summary.clone(),
        author: c.author.clone(),
        time_ms: c.time.saturating_mul(1000),
    }
}

/// The view model's summary of one repository's.
pub(super) fn to_summary(d: &FolderRepoSummaryDto) -> FolderRepoSummary {
    FolderRepoSummary {
        path: d.path.clone(),
        head: match d.head {
            HeadKind::Branch => RepoHead::Branch,
            HeadKind::Detached => RepoHead::Detached,
            HeadKind::Unborn => RepoHead::Unborn,
        },
        branch: d.branch.clone(),
        ahead: d.upstream.as_ref().map(|u| u.ahead),
        behind: d.upstream.as_ref().map(|u| u.behind),
        changed: count(d.changed),
        conflicted: count(d.conflicted),
        dirty: d.dirty,
        operation: operation(d.operation),
        truncated: d.truncated,
        last_commit: d.last_commit.as_ref().map(last_commit),
    }
}

/// The view model's summaries of the core's.
pub(super) fn to_summaries(d: &FolderRepoSummariesDto) -> FolderRepoSummaries {
    FolderRepoSummaries {
        repos: d.repos.iter().map(to_summary).collect(),
        failures: d
            .failures
            .iter()
            .map(|f| (f.path.clone(), render_message(&f.error.message)))
            .collect(),
    }
}

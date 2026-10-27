//! Finding repositories on disk: single-path detection (is this folder a repository, which
//! repository contains it) and the synced-folder scan (F-030). Port of
//! `workspaces/repo-scan.ts`.

use std::path::Path;

use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{DirEntry, FileKind, FileSystemPort};
use serde::{Deserialize, Serialize};

use crate::errors::{fail, js_cmp, ws_message};
use crate::paths::{join_name, parent_of};

/// A work tree (`.git` entry) or a bare repository (TS `RepoKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepoKind {
    /// A folder with a `.git` directory or file.
    Worktree,
    /// A bare repository (`HEAD`, `objects/`, `refs/`).
    Bare,
}

async fn kind_of(fs: &dyn FileSystemPort, path: &str, o: &CallOptions) -> Result<Option<FileKind>> {
    Ok(fs.stat(Path::new(path), o).await?.map(|s| s.kind))
}

/// Whether `path` is the root of a repository: it contains a `.git` entry (directory, or file
/// for linked work trees and submodules), or it looks bare (`HEAD`, `objects/`, `refs/`).
///
/// `None` when it is not (also for a file or a missing path).
///
/// # Errors
///
/// `Io`/`Cancelled` from the file system.
pub async fn detect_repository(
    fs: &dyn FileSystemPort,
    path: &str,
    o: &CallOptions,
) -> Result<Option<RepoKind>> {
    if kind_of(fs, path, o).await? != Some(FileKind::Directory) {
        return Ok(None);
    }
    if kind_of(fs, &join_name(path, ".git"), o).await?.is_some() {
        return Ok(Some(RepoKind::Worktree));
    }
    if kind_of(fs, &join_name(path, "HEAD"), o).await? != Some(FileKind::File) {
        return Ok(None);
    }
    if kind_of(fs, &join_name(path, "objects"), o).await? != Some(FileKind::Directory) {
        return Ok(None);
    }
    let refs = kind_of(fs, &join_name(path, "refs"), o).await?;
    Ok((refs == Some(FileKind::Directory)).then_some(RepoKind::Bare))
}

/// Most parent directories examined by [`find_repository_root`].
pub const MAX_ROOT_SEARCH_DEPTH: usize = 8;

/// One repository found by a scan or a root search (TS `FoundRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundRepo {
    /// The repository root.
    pub path: String,
    /// What it is.
    pub kind: RepoKind,
}

/// The repository containing `folder` (the folder itself, else the nearest ancestor within
/// [`MAX_ROOT_SEARCH_DEPTH`] levels): multi-root workspaces often list sub-folders of one
/// repository.
///
/// # Errors
///
/// `NotFound` when `folder` does not exist, `NotARepository` when no repository is found, and
/// the file system's errors.
pub async fn find_repository_root(
    fs: &dyn FileSystemPort,
    folder: &str,
    o: &CallOptions,
) -> Result<FoundRepo> {
    if kind_of(fs, folder, o).await?.is_none() {
        return Err(fail(
            ErrorCode::NotFound,
            ws_message!("path.missing", "The folder {path} does not exist.")
                .with_param("path", folder),
        ));
    }
    let mut current = Some(folder.to_owned());
    let mut up = 0;
    while let Some(dir) = current {
        if up > MAX_ROOT_SEARCH_DEPTH {
            break;
        }
        if let Some(kind) = detect_repository(fs, &dir, o).await? {
            return Ok(FoundRepo { path: dir, kind });
        }
        current = parent_of(&dir);
        up += 1;
    }
    Err(fail(
        ErrorCode::NotARepository,
        ws_message!(
            "path.notRepository",
            "The folder {path} is not in a repository."
        )
        .with_param("path", folder),
    ))
}

/// Options of [`scan_for_repositories`] (TS `ScanOptions` without its `CallOptions` half).
///
/// The limits are signed so that a negative TS value can be refused as TS refuses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanOptions {
    /// Directory levels below the root that are searched (the root is level 0; default 4, at
    /// most 32).
    pub max_depth: Option<i64>,
    /// Stop after this many repositories (default 2000); `truncated` is then set.
    pub max_repos: Option<i64>,
    /// Also descend into directories starting with `.` (default false).
    pub include_hidden: bool,
    /// Stop after reading this many directories (default 20 000); `truncated` is then set.
    pub max_directories: Option<i64>,
}

/// What a scan found (TS `ScanResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    /// Breadth-first, names in code-unit order: the same tree always gives the same list.
    pub repos: Vec<FoundRepo>,
    /// The scan stopped early at `max_repos` or `max_directories`.
    pub truncated: bool,
    /// Directories that could not be read (permissions, races) and were skipped.
    pub unreadable: usize,
}

/// Directories never searched.
const SKIPPED_NAMES: [&str; 2] = ["node_modules", ".git"];
const BARE_NAMES: [&str; 3] = ["HEAD", "objects", "refs"];

fn name_of(e: &DirEntry) -> String {
    e.name.to_string_lossy().into_owned()
}

fn wanted_name(name: &str, include_hidden: bool) -> bool {
    if SKIPPED_NAMES.contains(&name) {
        return false;
    }
    include_hidden || !name.starts_with('.')
}

fn sorted_by_name(entries: &[DirEntry]) -> Vec<(String, FileKind)> {
    let mut named: Vec<(String, FileKind)> = entries.iter().map(|e| (name_of(e), e.kind)).collect();
    named.sort_by(|a, b| js_cmp(&a.0, &b.0));
    named
}

fn queue_children(entries: &[DirEntry], dir: &str, into: &mut Vec<String>, include_hidden: bool) {
    for (name, kind) in sorted_by_name(entries) {
        if kind == FileKind::Directory && wanted_name(&name, include_hidden) {
            into.push(join_name(dir, &name));
        }
    }
}

fn is_cancel(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// Scans `root` for repositories. A repository is never searched further (no nested
/// repositories, submodules or linked work trees below it), symbolic links are not followed (a
/// link to a repository is listed, nothing below a link is searched), `node_modules` and, by
/// default, hidden directories are skipped.
///
/// # Errors
///
/// `NotFound` / `Io` when the root itself cannot be read, `Cancelled` / `Timeout` when
/// cancelled, `InvalidArgument` for a bad limit or a root that is not a folder.
pub async fn scan_for_repositories(
    fs: &dyn FileSystemPort,
    root: &str,
    opts: &ScanOptions,
    o: &CallOptions,
) -> Result<ScanResult> {
    let max_depth = opts.max_depth.unwrap_or(4);
    let max_repos = opts.max_repos.unwrap_or(2000);
    let max_directories = opts.max_directories.unwrap_or(20_000);
    if !(0..=32).contains(&max_depth) {
        return Err(fail(
            ErrorCode::InvalidArgument,
            ws_message!("scan.depth", "The scan depth must be between 0 and 32."),
        ));
    }
    let Ok(max_repos) = usize::try_from(max_repos) else {
        return Err(bad_repo_limit());
    };
    if max_repos < 1 {
        return Err(bad_repo_limit());
    }
    let max_directories = usize::try_from(max_directories)
        .ok()
        .filter(|d| *d >= 1)
        .ok_or_else(|| {
            fail(
                ErrorCode::InvalidArgument,
                ws_message!(
                    "scan.directories",
                    "The directory limit must be at least 1."
                ),
            )
        })?;
    match kind_of(fs, root, o).await? {
        Some(FileKind::Directory) => {}
        None => {
            return Err(fail(
                ErrorCode::NotFound,
                ws_message!("path.missing", "The folder {path} does not exist.")
                    .with_param("path", root),
            ));
        }
        Some(_) => {
            return Err(fail(
                ErrorCode::InvalidArgument,
                ws_message!("path.notDirectory", "The path {path} is not a folder.")
                    .with_param("path", root),
            ));
        }
    }
    let include_hidden = opts.include_hidden;
    let mut out = ScanResult::default();
    let mut visited = 0_usize;
    let mut level: Vec<String> = vec![root.to_owned()];
    let mut depth = 0;
    while !level.is_empty() && depth <= max_depth {
        let mut next: Vec<String> = Vec::new();
        for dir in &level {
            o.cancel.check()?;
            if visited >= max_directories {
                out.truncated = true;
                return Ok(out);
            }
            visited += 1;
            let listing = match fs.read_dir(Path::new(dir), o).await {
                Ok(listing) => listing,
                Err(e) => {
                    if is_cancel(e.code()) || dir == root {
                        return Err(e);
                    }
                    out.unreadable += 1;
                    continue;
                }
            };
            let kind_named = |n: &str| listing.iter().find(|e| name_of(e) == n).map(|e| e.kind);
            let kind = if kind_named(".git").is_some() {
                Some(RepoKind::Worktree)
            } else if BARE_NAMES.iter().all(|n| kind_named(n).is_some()) {
                Some(RepoKind::Bare)
            } else {
                None
            };
            if let Some(kind) = kind {
                // `HEAD`, `objects` and `refs` could be ordinary names; require the right kinds.
                let bare_ok = BARE_NAMES.iter().all(|n| {
                    let k = kind_named(n);
                    if *n == "HEAD" {
                        k == Some(FileKind::File)
                    } else {
                        k == Some(FileKind::Directory)
                    }
                });
                if kind == RepoKind::Worktree || bare_ok {
                    if out.repos.len() >= max_repos {
                        out.truncated = true;
                        return Ok(out);
                    }
                    out.repos.push(FoundRepo {
                        path: dir.clone(),
                        kind,
                    });
                    continue;
                }
                queue_children(&listing, dir, &mut next, include_hidden);
                continue;
            }
            // Symbolic links to repositories are listed (not followed any further).
            for (name, entry_kind) in sorted_by_name(&listing) {
                if entry_kind != FileKind::Symlink || !wanted_name(&name, include_hidden) {
                    continue;
                }
                let target = join_name(dir, &name);
                let detected = match detect_repository(fs, &target, o).await {
                    Ok(d) => d,
                    Err(e) => {
                        if is_cancel(e.code()) {
                            return Err(e);
                        }
                        out.unreadable += 1;
                        continue;
                    }
                };
                let Some(kind) = detected else {
                    continue;
                };
                if out.repos.len() >= max_repos {
                    out.truncated = true;
                    return Ok(out);
                }
                out.repos.push(FoundRepo { path: target, kind });
            }
            queue_children(&listing, dir, &mut next, include_hidden);
        }
        level = next;
        depth += 1;
    }
    Ok(out)
}

fn bad_repo_limit() -> gitaverse_kernel::AppError {
    fail(
        ErrorCode::InvalidArgument,
        ws_message!("scan.limit", "The repository limit must be at least 1."),
    )
}

#[cfg(test)]
#[path = "repo_scan_tests.rs"]
mod tests;

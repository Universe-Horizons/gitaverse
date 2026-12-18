//! A file's history and versions (Rust addition): Imagination's History panel and gallery
//! counts, and the diff pane's pictures of a drawing or an image.
//!
//! Imagination's tab has a repository path and no session, so [`RepoService::path_history`],
//! [`RepoService::read_at`] and [`RepoService::uncommitted_paths`] take the path and use the
//! core's session of that worktree (`repos.open` answers the open session, or opens one; the
//! recents are not touched). The calls are the core's own: `history.file` (`git log --follow`),
//! `blob.read` and `status.get`.

use std::path::Path;
use std::sync::Arc;

use gitaverse_api::methods::{BlobRead, CommitDetails, HistoryFile, ReposOpen, StatusGet};
use gitaverse_api::{
    ApiCallOptions, BlobReadParams, CommitDetailsParams, HistoryFileParams, RepoIdParams,
    ReposOpenParams,
};
use gitaverse_api_productivity::FilesReadParams;
use gitaverse_api_productivity::methods::FilesRead;
use gitaverse_domain::StatusCode;
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::FileSystemPort;
use gitaverse_ui_model::{BridgeError, BridgeResult, DiffTarget, FileVersions, PathCommit};

use super::{RepoService, bridge_error, lock};

/// The largest file version read (a drawing or an image).
const MAX_VERSION_BYTES: u64 = 64 * 1024 * 1024;
/// The page size of `history.file` (its maximum).
const HISTORY_PAGE: usize = 1000;

impl RepoService {
    /// The core's session of the worktree at `repo_path` (opened when none is).
    pub(super) async fn session_for(
        &self,
        repo_path: &str,
        opts: &ApiCallOptions,
    ) -> BridgeResult<String> {
        if !Path::new(repo_path).is_absolute() {
            return Err(BridgeError {
                code: ErrorCode::InvalidArgument.as_str().to_owned(),
                message: format!("Not an absolute path: {repo_path}"),
            });
        }
        let opened = self
            .client
            .call::<ReposOpen>(
                ReposOpenParams {
                    path: repo_path.to_owned(),
                    visibility: None,
                },
                opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(opened.repo_id)
    }

    /// The commits that changed `path`, newest first, following renames, at most `limit`.
    ///
    /// # Errors
    ///
    /// The core's error (not a repository, git failed).
    pub async fn path_history(
        &self,
        repo_path: &str,
        path: &str,
        limit: usize,
        o: &CallOptions,
    ) -> BridgeResult<Vec<PathCommit>> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let mut out = Vec::new();
        let mut cursor = None;
        while out.len() < limit {
            let page = self
                .client
                .call::<HistoryFile>(
                    HistoryFileParams {
                        repo_id: repo_id.clone(),
                        path: path.to_owned(),
                        cursor: cursor.take(),
                        limit: u32::try_from((limit - out.len()).min(HISTORY_PAGE)).ok(),
                    },
                    &s.opts,
                )
                .await
                .map_err(|e| bridge_error(&e))?;
            out.extend(page.items.into_iter().map(|e| PathCommit {
                oid: e.commit.oid,
                summary: e.commit.subject,
                author: e.commit.author.name,
                time_ms: e.commit.author.time.saturating_mul(1000),
                path: e.path,
            }));
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    /// The bytes of `path` at `rev` in the session `repo_id`; `None` when the file is not
    /// there.
    async fn blob(
        &self,
        repo_id: &str,
        rev: &str,
        path: &str,
        opts: &ApiCallOptions,
    ) -> BridgeResult<Option<Vec<u8>>> {
        let read = self
            .client
            .call::<BlobRead>(
                BlobReadParams {
                    repo_id: repo_id.to_owned(),
                    rev: rev.to_owned(),
                    path: path.to_owned(),
                    max_bytes: Some(MAX_VERSION_BYTES),
                },
                opts,
            )
            .await;
        match read {
            Ok(b) if b.truncated => Err(BridgeError {
                code: "TooLarge".to_owned(),
                message: format!("{path} is too large to show"),
            }),
            Ok(b) => Ok(Some(b.bytes)),
            Err(e) if e.code == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(bridge_error(&e)),
        }
    }

    /// The bytes of `path` at commit `rev` in the repository at `repo_path`; `None` when the
    /// file is not in that commit.
    ///
    /// # Errors
    ///
    /// The core's error (unknown revision, git failed).
    pub async fn read_at(
        &self,
        repo_path: &str,
        rev: &str,
        path: &str,
        o: &CallOptions,
    ) -> BridgeResult<Option<Vec<u8>>> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        self.blob(&repo_id, rev, path, &s.opts).await
    }

    /// The paths under `prefix` with uncommitted changes in the repository at `repo_path`
    /// (staged, unstaged or untracked; an untracked folder counts for the paths under it).
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn uncommitted_paths(
        &self,
        repo_path: &str,
        prefix: &str,
        o: &CallOptions,
    ) -> BridgeResult<Vec<String>> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let status = self
            .client
            .call::<StatusGet>(RepoIdParams { repo_id }, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(status
            .entries
            .into_iter()
            .filter(|e| e.index != StatusCode::Unmodified || e.worktree != StatusCode::Unmodified)
            .filter(|e| e.path.starts_with(prefix) || prefix.starts_with(e.path.as_str()))
            .map(|e| e.path)
            .collect())
    }

    /// Both sides of a file's diff as bytes: a commit against its first parent (the file's
    /// path there is the rename source when the commit moved it), or the working copy against HEAD (the
    /// file on disk read through `files`, or through the core's `files.read` for text when
    /// there is no file port).
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn file_versions(
        &self,
        repo_id: &str,
        target: &DiffTarget,
        path: &str,
        files: Option<Arc<dyn FileSystemPort>>,
        o: &CallOptions,
    ) -> BridgeResult<FileVersions> {
        let s = self.scoped(Some(repo_id), o);
        let (before, after) = match target {
            DiffTarget::Commit { oid } => {
                let after = self.blob(repo_id, oid, path, &s.opts).await?;
                // The path before a rename in this very commit, from its changed files.
                let old_path = self
                    .client
                    .call::<CommitDetails>(
                        CommitDetailsParams {
                            repo_id: repo_id.to_owned(),
                            oid: oid.clone(),
                        },
                        &s.opts,
                    )
                    .await
                    .ok()
                    .and_then(|d| d.files.files.into_iter().find(|f| f.path == path))
                    .and_then(|f| f.orig_path)
                    .unwrap_or_else(|| path.to_owned());
                // A root commit has no parent: nothing before it.
                let before = self
                    .blob(repo_id, &format!("{oid}^"), &old_path, &s.opts)
                    .await
                    .unwrap_or_default();
                (before, after)
            }
            DiffTarget::Staged | DiffTarget::Unstaged => {
                let before = self
                    .blob(repo_id, "HEAD", path, &s.opts)
                    .await
                    .unwrap_or(None);
                let root = lock(&self.sessions).paths.get(repo_id).cloned();
                let after = match (files, root) {
                    (Some(fs), Some(root)) => {
                        match fs.read_file(&Path::new(&root).join(path), o).await {
                            Ok(bytes) => Some(bytes),
                            Err(e) if e.code() == ErrorCode::NotFound => None,
                            Err(e) => {
                                return Err(BridgeError {
                                    code: e.code().as_str().to_owned(),
                                    message: e.to_string(),
                                });
                            }
                        }
                    }
                    _ => self
                        .client
                        .call::<FilesRead>(
                            FilesReadParams {
                                repo_id: repo_id.to_owned(),
                                path: path.to_owned(),
                                encoding: None,
                                max_bytes: Some(MAX_VERSION_BYTES),
                            },
                            &s.opts,
                        )
                        .await
                        .ok()
                        .filter(|f| !f.binary)
                        .map(|f| f.content.into_bytes()),
                };
                (before, after)
            }
        };
        Ok(FileVersions {
            before: before.map(Arc::from),
            after: after.map(Arc::from),
        })
    }
}

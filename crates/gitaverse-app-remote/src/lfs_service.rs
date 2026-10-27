//! `LfsService` (F-068 basics): whether Git LFS is configured and used, and which patterns the
//! root `.gitattributes` routes through LFS (track/untrack edit that file). Port of
//! `remote/lfs-service.ts`.
//!
//! `git lfs` itself (install, pull, prune, locks) cannot run yet: `lfs` is not in the
//! git-exec subcommand allowlist (M-25 limitation). Clones can leave LFS pointers in place with
//! `CloneOptions::lfs_skip_smudge`.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_app_session::{RepoWriteOptions, RepositorySession};
use gitaverse_domain::{ChangeArea, RepoRelativePath};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{FileSystemPort, LfsStatus, RemotePort};
use serde::{Deserialize, Serialize};

use crate::support::{has_control, js_is_space, js_len, remote_error};

/// The attributes `git lfs track` writes.
pub const LFS_ATTRIBUTES: &str = "filter=lfs diff=lfs merge=lfs -text";

const MAX_PATTERN_LENGTH: usize = 1024;

/// Whether `pattern` can be written to `.gitattributes` as one unquoted token.
pub fn is_valid_lfs_pattern(pattern: &str) -> bool {
    let len = js_len(pattern);
    if len == 0 || len > MAX_PATTERN_LENGTH {
        return false;
    }
    if pattern.starts_with(['#', '!', '"']) {
        return false;
    }
    // White space and control characters split tokens.
    !pattern.chars().any(js_is_space) && !has_control(pattern)
}

/// The white-space separated tokens of a line (JS `line.trim().split(/\s+/)`).
fn tokens_of(line: &str) -> Vec<&str> {
    line.split(js_is_space).filter(|t| !t.is_empty()).collect()
}

/// Whether an attributes line routes its pattern through LFS.
fn is_lfs_line(tokens: &[&str]) -> bool {
    tokens.iter().skip(1).any(|t| *t == "filter=lfs")
}

/// The outcome of [`add_lfs_patterns`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LfsPatternsAdded {
    /// The new `.gitattributes` text.
    pub text: String,
    /// The patterns that were added.
    pub added: Vec<String>,
}

/// The outcome of [`remove_lfs_patterns`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LfsPatternsRemoved {
    /// The new `.gitattributes` text.
    pub text: String,
    /// The patterns whose LFS lines were removed.
    pub removed: Vec<String>,
}

/// Adds LFS lines for `patterns` to `.gitattributes` text (patterns already routed through LFS
/// are skipped), keeping its line endings. Pure.
pub fn add_lfs_patterns(text: &str, patterns: &[String]) -> LfsPatternsAdded {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut present: HashSet<String> = HashSet::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let t = tokens_of(line);
        if let Some(first) = t.first()
            && is_lfs_line(&t)
        {
            present.insert((*first).to_owned());
        }
    }
    let mut added = Vec::new();
    let mut out = text.to_owned();
    for p in patterns {
        if !present.insert(p.clone()) {
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(p);
        out.push(' ');
        out.push_str(LFS_ATTRIBUTES);
        out.push_str(eol);
        added.push(p.clone());
    }
    LfsPatternsAdded { text: out, added }
}

/// Removes the LFS lines of `patterns` from `.gitattributes` text, keeping the rest
/// byte-identical. Pure.
pub fn remove_lfs_patterns(text: &str, patterns: &[String]) -> LfsPatternsRemoved {
    let wanted: HashSet<&str> = patterns.iter().map(String::as_str).collect();
    let mut removed: Vec<String> = Vec::new();
    // Split keeping each line's own ending so mixed files stay byte-identical elsewhere.
    let mut kept = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let t = tokens_of(line);
        if let Some(first) = t.first()
            && wanted.contains(first)
            && is_lfs_line(&t)
        {
            if !removed.iter().any(|r| r == first) {
                removed.push((*first).to_owned());
            }
            continue;
        }
        kept.push_str(line);
    }
    LfsPatternsRemoved {
        text: kept,
        removed,
    }
}

/// Dependencies of [`LfsService`].
#[derive(Clone)]
pub struct LfsServiceDeps {
    /// The remote engine (LFS status).
    pub remote: Arc<dyn RemotePort>,
    /// Reads and writes `.gitattributes`.
    pub fs: Arc<dyn FileSystemPort>,
}

impl fmt::Debug for LfsServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LfsServiceDeps").finish_non_exhaustive()
    }
}

/// Git LFS status and tracked patterns.
#[derive(Debug, Clone)]
pub struct LfsService {
    deps: LfsServiceDeps,
}

impl LfsService {
    /// The service over `deps`.
    pub fn new(deps: LfsServiceDeps) -> Self {
        Self { deps }
    }

    /// Whether LFS is installed (filter configured) and used (root `.gitattributes`).
    ///
    /// # Errors
    ///
    /// The engine's errors.
    pub async fn status(&self, session: &RepositorySession, o: &CallOptions) -> Result<LfsStatus> {
        self.deps.remote.lfs_status(&session.info, o).await
    }

    /// Routes `patterns` through LFS in the root `.gitattributes` (created when missing), under
    /// the repository write lock; returns the patterns added. Stage and commit the file to share
    /// it.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (no or a bad pattern), `Unsupported` (bare), file system errors.
    pub async fn track(
        &self,
        session: &RepositorySession,
        patterns: &[String],
        o: &CallOptions,
    ) -> Result<Vec<String>> {
        self.edit(session, patterns, o, |text| {
            let r = add_lfs_patterns(text, patterns);
            (r.text, r.added)
        })
        .await
    }

    /// Removes the LFS lines of `patterns` from the root `.gitattributes`; returns the patterns
    /// removed.
    ///
    /// # Errors
    ///
    /// See [`track`](Self::track).
    pub async fn untrack(
        &self,
        session: &RepositorySession,
        patterns: &[String],
        o: &CallOptions,
    ) -> Result<Vec<String>> {
        self.edit(session, patterns, o, |text| {
            let r = remove_lfs_patterns(text, patterns);
            (r.text, r.removed)
        })
        .await
    }

    async fn edit(
        &self,
        session: &RepositorySession,
        patterns: &[String],
        o: &CallOptions,
        change: impl FnOnce(&str) -> (String, Vec<String>),
    ) -> Result<Vec<String>> {
        if patterns.is_empty() {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.lfs.noPatterns",
                "Give at least one pattern.",
            ));
        }
        if let Some(bad) = patterns.iter().find(|p| !is_valid_lfs_pattern(p)) {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.lfs.invalidPattern",
                "This pattern cannot be tracked.",
            )
            .with_detail("pattern", bad.as_str()));
        }
        let Some(worktree) = &session.info.worktree else {
            return Err(remote_error(
                ErrorCode::Unsupported,
                "remote.lfs.bare",
                "A bare repository has no working tree.",
            ));
        };
        let path = worktree.join(&RepoRelativePath::parse(".gitattributes")?);
        let path = Path::new(path.as_str());
        let fs = &self.deps.fs;
        session
            .lock
            .write(
                |_cancel| async move {
                    let existing = match fs.read_text(path, o).await {
                        Ok(t) => t,
                        Err(e) if e.code() == ErrorCode::NotFound => String::new(),
                        Err(e) => return Err(e),
                    };
                    let (text, changed) = change(&existing);
                    if changed.is_empty() {
                        return Ok(Vec::new());
                    }
                    fs.write_file_atomic(path, text.as_bytes(), o).await?;
                    Ok(changed)
                },
                &RepoWriteOptions::touching(&[ChangeArea::Worktree]),
                o,
            )
            .await
    }
}

#[cfg(test)]
#[path = "lfs_service_tests.rs"]
mod tests;

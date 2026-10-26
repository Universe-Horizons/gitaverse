//! `ConflictCli`: unmerged paths (`ls-files -u -z`), their stage contents through the
//! `cat-file --batch-command` pool, quick resolve to one side and marking paths resolved
//! (F-090, F-091, F-092 backend). Port of `rewrite/conflicts.ts`.

use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::{ObjectFormat, RepoRelativePath, RepositoryInfo};
use gitaverse_git_exec::ObjectReadOptions;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, MessageParam, Result};
use gitaverse_ports::{
    ConflictEntry, ConflictPort, ConflictSide, ConflictStages, FileKind, Pathspec, RemoveOptions,
    StageContent, StageInfo, StageReadOptions,
};

use crate::context::{RewriteContext, bare_error, engine_error, invalid_argument};
use crate::paths::{dirname, is_inside};

/// Above this many paths, conflicts are listed whole and filtered (argv length).
pub(crate) const ENTRIES_PATHSPEC_LIMIT: usize = 64;

/// Default byte cap of one stage read by [`ConflictPort::stages`].
pub(crate) const DEFAULT_STAGE_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Validates a non-empty list of repository-relative paths (deduplicated, order kept). The
/// paths themselves are valid by type.
pub(crate) fn check_paths(paths: &[RepoRelativePath]) -> Result<Vec<RepoRelativePath>> {
    if paths.is_empty() {
        return Err(invalid_argument(
            "error.rewrite.pathsEmpty",
            "Choose at least one path.",
            &[],
        ));
    }
    let mut out: Vec<RepoRelativePath> = Vec::with_capacity(paths.len());
    for p in paths {
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    Ok(out)
}

/// `NotFound` (reason `notConflicted`) for `path`.
pub(crate) fn not_conflicted(path: &str, with_reason: bool) -> AppError {
    let details = if with_reason {
        vec![("reason", "notConflicted".into())]
    } else {
        Vec::new()
    };
    engine_error(
        ErrorCode::NotFound,
        "error.rewrite.notConflicted",
        "The path {path} has no conflict.",
        details,
        &[("path", MessageParam::from(path))],
    )
}

/// The `--index-info -z` records that remove every stage of `path` and, when `stage` is given,
/// set it as stage 0 (a removed path stays removed).
pub(crate) fn index_info_records(path: &str, stage: Option<&StageInfo>, null_oid: &str) -> String {
    // Mode 0 removes every stage of the path; a stage-0 entry then resolves it.
    let remove = format!("0 {null_oid}\t{path}\0");
    match stage {
        None => remove,
        Some(s) => format!("{remove}{} {} 0\t{path}\0", s.mode, s.oid),
    }
}

/// Git CLI implementation of [`ConflictPort`].
#[derive(Debug, Clone)]
pub(crate) struct ConflictCli {
    ctx: Arc<RewriteContext>,
}

impl ConflictCli {
    pub(crate) fn new(ctx: Arc<RewriteContext>) -> Self {
        Self { ctx }
    }

    /// The conflict entries of exactly `paths`; `NotFound` for the first one without conflict.
    async fn entries(
        &self,
        repo: &RepositoryInfo,
        paths: &[RepoRelativePath],
        opts: &CallOptions,
    ) -> Result<Vec<ConflictEntry>> {
        // `ls-files` cannot read pathspecs from stdin: long lists filter the full listing.
        let limit = (paths.len() <= ENTRIES_PATHSPEC_LIMIT).then_some(paths);
        let listed = self.ctx.conflicts(repo, limit, opts).await?;
        let mut out = Vec::with_capacity(paths.len());
        for p in paths {
            let Some(e) = listed.iter().find(|e| &e.path == p) else {
                return Err(not_conflicted(p.as_str(), true));
            };
            out.push(e.clone());
        }
        Ok(out)
    }

    async fn read_stage(
        &self,
        repo: &RepositoryInfo,
        stage: Option<&StageInfo>,
        max_bytes: u64,
        opts: &CallOptions,
    ) -> Result<Option<StageContent>> {
        let Some(stage) = stage else {
            return Ok(None);
        };
        if stage.mode == "160000" {
            // A gitlink names a commit of the submodule, not an object of this repository.
            return Ok(Some(StageContent {
                mode: stage.mode.clone(),
                oid: stage.oid.clone(),
                size: 0,
                bytes: Vec::new(),
                truncated: false,
            }));
        }
        let read = self
            .ctx
            .pool(repo)
            .read(
                stage.oid.as_str(),
                ObjectReadOptions {
                    max_bytes: Some(max_bytes),
                },
                opts,
            )
            .await?;
        let max = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        let mut body = read.body;
        let cut = body.len() > max;
        body.truncate(max);
        Ok(Some(StageContent {
            mode: stage.mode.clone(),
            oid: stage.oid.clone(),
            size: read.size,
            bytes: body,
            truncated: cut || read.truncated,
        }))
    }

    async fn stages_impl(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        read: &StageReadOptions,
        opts: &CallOptions,
    ) -> Result<ConflictStages> {
        let max_bytes = read.max_bytes.unwrap_or(DEFAULT_STAGE_MAX_BYTES);
        let entries = self.entries(repo, std::slice::from_ref(path), opts).await?;
        let Some(entry) = entries.into_iter().next() else {
            return Err(not_conflicted(path.as_str(), true));
        };
        let base = self
            .read_stage(repo, entry.base.as_ref(), max_bytes, opts)
            .await?;
        let ours = self
            .read_stage(repo, entry.ours.as_ref(), max_bytes, opts)
            .await?;
        let theirs = self
            .read_stage(repo, entry.theirs.as_ref(), max_bytes, opts)
            .await?;
        Ok(ConflictStages {
            path: entry.path,
            kind: entry.kind,
            entry_type: entry.entry_type,
            base,
            ours,
            theirs,
        })
    }

    /// 1. `git update-index -z --index-info` (stdin): every path loses its stages and gets the
    ///    chosen side as stage 0, or stays removed when that side deleted it;
    /// 2. `git checkout -- <paths>` rewrites the worktree files of the kept sides (submodules
    ///    excepted); files of deleted sides are removed from the worktree.
    async fn take_side_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &[RepoRelativePath],
        side: ConflictSide,
        opts: &CallOptions,
    ) -> Result<()> {
        let checked = check_paths(paths)?;
        let Some(worktree) = &repo.worktree else {
            return Err(bare_error());
        };
        let entries = self.entries(repo, &checked, opts).await?;
        let null_oid = "0".repeat(if repo.object_format == ObjectFormat::Sha256 {
            64
        } else {
            40
        });
        let mut records = String::new();
        let mut checkout: Vec<Pathspec> = Vec::new();
        let mut removed: Vec<&RepoRelativePath> = Vec::new();
        for e in &entries {
            let stage = match side {
                ConflictSide::Ours => e.ours.as_ref(),
                ConflictSide::Theirs => e.theirs.as_ref(),
            };
            records.push_str(&index_info_records(e.path.as_str(), stage, &null_oid));
            match stage {
                None => removed.push(&e.path),
                Some(s) if s.mode != "160000" => checkout.push(Pathspec::new(e.path.as_str())),
                Some(_) => {}
            }
        }
        self.ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("update-index")
                    .flag("-z")
                    .flag("--index-info")
                    .stdin(records),
                opts,
                &[],
            )
            .await?;
        // The index already changed: the remaining steps run to the end.
        let rest = CallOptions::default();
        if !checkout.is_empty() {
            self.ctx
                .run(
                    self.ctx.git(repo).sub("checkout").pathspecs(&checkout),
                    &rest,
                    &[],
                )
                .await?;
        }
        if removed.is_empty() {
            return Ok(());
        }
        let fs = self.ctx.fs();
        let root = fs.realpath(Path::new(worktree.as_str()), &rest).await?;
        let root = root.to_string_lossy().into_owned();
        let path_api = self.ctx.path();
        for p in removed {
            let mut parts: Vec<&str> = vec![worktree.as_str()];
            parts.extend(p.as_str().split('/'));
            let native = path_api.join(&parts);
            if !self.inside_worktree(&root, &native).await {
                continue;
            }
            let st = fs.stat(Path::new(&native), &rest).await;
            if let Ok(Some(st)) = &st
                && st.kind == FileKind::Directory
            {
                continue;
            }
            fs.remove(
                Path::new(&native),
                &RemoveOptions { recursive: false },
                &rest,
            )
            .await?;
        }
        Ok(())
    }

    /// True when the parent directory of `native` resolves inside the worktree: a leading
    /// symbolic link (e.g. a directory replaced by a link to elsewhere) must never make a
    /// deletion reach outside the repository. A missing parent means there is nothing to
    /// remove.
    async fn inside_worktree(&self, root: &str, native: &str) -> bool {
        let path_api = self.ctx.path();
        let parent = dirname(path_api, native);
        let Ok(resolved) = self
            .ctx
            .fs()
            .realpath(Path::new(&parent), &CallOptions::default())
            .await
        else {
            return false;
        };
        let inside = is_inside(path_api, root, &resolved.to_string_lossy());
        if !inside {
            tracing::warn!("rewrite.takeSide.outsideWorktree");
        }
        inside
    }

    /// `git add -A -- <paths>` (stages content, modes and deletions; resolves the paths).
    async fn mark_resolved_impl(
        &self,
        repo: &RepositoryInfo,
        paths: &[RepoRelativePath],
        opts: &CallOptions,
    ) -> Result<()> {
        let checked = check_paths(paths)?;
        if repo.worktree.is_none() {
            return Err(bare_error());
        }
        let specs: Vec<Pathspec> = checked.iter().map(|p| Pathspec::new(p.as_str())).collect();
        self.ctx
            .run(
                self.ctx.git(repo).sub("add").flag("-A").pathspecs(&specs),
                opts,
                &[],
            )
            .await
            .map(drop)
    }
}

impl ConflictPort for ConflictCli {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConflictEntry>>> {
        Box::pin(self.ctx.conflicts(repo, None, opts))
    }

    fn stages<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        read: &'a StageReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ConflictStages>> {
        Box::pin(self.stages_impl(repo, path, read, opts))
    }

    fn take_side<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [RepoRelativePath],
        side: ConflictSide,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.take_side_impl(repo, paths, side, opts))
    }

    fn mark_resolved<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [RepoRelativePath],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.mark_resolved_impl(repo, paths, opts))
    }
}

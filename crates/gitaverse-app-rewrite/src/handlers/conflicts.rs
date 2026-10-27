//! Resolving conflicted paths (F-091 to F-093): take a whole side, write a merged result (the
//! editable output pane) or a deletion, mark paths resolved. These commands are not journaled:
//! the unmerged index cannot be snapshotted, and undoing the operation (abort) discards them.
//! Port of `rewrite/handlers/conflicts.ts`.

use std::collections::HashMap;
use std::path::Path;

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, RefsTouched, Warning,
};
use gitaverse_domain::{ChangeArea, RepoPath, RepoRelativePath, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_patch::{DEFAULT_MARKER_SIZE, has_markers};
use gitaverse_ports::{
    ConflictEntry, ConflictEntryType, ConflictSide, FileSystemPort, Pathspec, RemoveOptions,
};

use super::common::{Issues, RewriteHandlerDeps, ports_for};
use crate::internal::support::{
    is_abort, is_rel_path_param, js_len, need_worktree, rel_path, rewrite_error, warning,
};
use crate::ports::RewritePorts;
use crate::types::{
    MarkResolvedParams, ResolveParams, ResolvedContent, ResolvedResult, TakeSideParams,
};

const CONFLICT_AREAS: [ChangeArea; 2] = [ChangeArea::Index, ChangeArea::Worktree];

/// Largest file the leftover-marker check reads.
const MARKER_CHECK_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Largest text a resolution may write (TS `z.string().max(256 MiB)`, in UTF-16 units).
const MAX_RESOLVED_TEXT: usize = 256 * 1024 * 1024;

fn paths_issues(paths: &[String], i: &mut Issues) {
    i.check(
        (1..=100_000).contains(&paths.len()),
        "paths",
        "1 to 100000 paths",
    );
    for (n, p) in paths.iter().enumerate() {
        i.check(
            is_rel_path_param(p),
            &format!("paths.{n}"),
            "a repository-relative path without `..`, NUL or a leading `/`",
        );
    }
}

async fn conflicted(
    ctx: &CommandContext,
    ports: &RewritePorts,
) -> Result<HashMap<String, ConflictEntry>> {
    let list = ports
        .conflicts
        .list(ctx.info(), &ctx.call_options())
        .await?;
    Ok(list
        .into_iter()
        .map(|e| (e.path.as_str().to_owned(), e))
        .collect())
}

fn not_conflicted(path: &str) -> gitaverse_kernel::AppError {
    rewrite_error(
        ErrorCode::NotFound,
        "rewrite.conflict.notConflicted",
        "The path is not conflicted.",
    )
    .with_detail("path", path)
}

/// `NotFound` unless every path is conflicted (nothing changes then).
fn require_conflicted(map: &HashMap<String, ConflictEntry>, paths: &[String]) -> Result<()> {
    match paths.iter().find(|p| !map.contains_key(p.as_str())) {
        Some(missing) => Err(not_conflicted(missing)),
        None => Ok(()),
    }
}

async fn remaining(ctx: &CommandContext, ports: &RewritePorts) -> Result<u32> {
    let list = ports
        .conflicts
        .list(ctx.info(), &ctx.call_options())
        .await?;
    Ok(u32::try_from(list.len()).unwrap_or(u32::MAX))
}

fn precheck(ctx: &CommandContext) -> BoxFuture<'_, Result<Vec<Warning>>> {
    Box::pin(std::future::ready(
        need_worktree(ctx.info()).map(|()| Vec::new()),
    ))
}

fn rel_paths(paths: &[String]) -> Result<Vec<RepoRelativePath>> {
    paths.iter().map(|p| rel_path(p)).collect()
}

/// The `conflict.takeSide` handler (F-091): the whole current or incoming version.
#[derive(Debug, Clone, Default)]
pub(crate) struct TakeSideHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for TakeSideHandler {
    type Params = TakeSideParams;
    type Output = ResolvedResult;

    fn command_type(&self) -> &'static str {
        "conflict.takeSide"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &TakeSideParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        paths_issues(&p.paths, &mut i);
        i.0
    }

    fn describe(&self, p: &TakeSideParams) -> Message {
        let n = p.paths.len();
        let m = match p.side {
            ConflictSide::Ours => Message::new(
                "rewrite.conflict.takeOurs",
                format!("Take current for {n} file(s)"),
            ),
            ConflictSide::Theirs => Message::new(
                "rewrite.conflict.takeTheirs",
                format!("Take incoming for {n} file(s)"),
            ),
        };
        m.with_param("count", n)
    }

    fn touches(&self, _p: &TakeSideParams) -> Vec<ChangeArea> {
        CONFLICT_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &TakeSideParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &TakeSideParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a TakeSideParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        precheck(ctx)
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TakeSideParams,
    ) -> BoxFuture<'a, Result<ResolvedResult>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            let map = conflicted(ctx, &ports).await?;
            require_conflicted(&map, &p.paths)?;
            ports
                .conflicts
                .take_side(
                    ctx.info(),
                    &rel_paths(&p.paths)?,
                    p.side,
                    &ctx.call_options(),
                )
                .await?;
            let left = remaining(ctx, &ports).await?;
            Ok(ResolvedResult {
                paths: p.paths.clone(),
                remaining: left,
            })
        })
    }
}

fn as_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The absolute path of `rel`, refused (`InvalidArgument`) when its closest existing parent
/// resolves outside the worktree (a symbolic link to elsewhere).
async fn inside_worktree(
    fs: &dyn FileSystemPort,
    info: &RepositoryInfo,
    rel: &RepoRelativePath,
    o: &CallOptions,
) -> Result<RepoPath> {
    let Some(root) = &info.worktree else {
        return Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.bareRepository",
            "No worktree.",
        ));
    };
    let abs = root.join(rel);
    let real_root = as_text(&fs.realpath(Path::new(root.as_str()), o).await?);
    let segments: Vec<&str> = rel.as_str().split('/').collect();
    // Walk up from the file's parent to the first directory that exists.
    for n in (0..segments.len()).rev() {
        let dir_rel = segments.get(..n).unwrap_or_default().join("/");
        let dir = if dir_rel.is_empty() {
            root.clone()
        } else {
            root.join(&rel_path(&dir_rel)?)
        };
        if !fs.exists(Path::new(dir.as_str()), o).await {
            continue;
        }
        let real = as_text(&fs.realpath(Path::new(dir.as_str()), o).await?);
        let base = real_root.trim_end_matches(['/', '\\']);
        let inside = real == base
            || real.starts_with(&format!("{base}/"))
            || real.starts_with(&format!("{base}\\"));
        if !inside {
            return Err(rewrite_error(
                ErrorCode::InvalidArgument,
                "rewrite.conflict.outside",
                "The path leads outside the worktree.",
            )
            .with_detail("path", rel.as_str()));
        }
        break;
    }
    Ok(abs)
}

/// The parent directory of a native path.
fn parent_of(abs: &str) -> &str {
    match abs.rfind(['/', '\\']) {
        Some(i) if i > 0 => abs.get(..i).unwrap_or(abs),
        _ => abs,
    }
}

/// The `conflict.resolve` handler (F-092, F-093): writes the merged result of one conflicted
/// file (UTF-8, exactly as given: line endings are the caller's) or deletes it, then marks it
/// resolved. Symbolic link and submodule conflicts are resolved by taking a side instead.
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolveHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for ResolveHandler {
    type Params = ResolveParams;
    type Output = ResolvedResult;

    fn command_type(&self) -> &'static str {
        "conflict.resolve"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &ResolveParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        i.check(
            is_rel_path_param(&p.path),
            "path",
            "a repository-relative path without `..`, NUL or a leading `/`",
        );
        if let ResolvedContent::Text { text } = &p.content {
            i.check(
                text.len() <= MAX_RESOLVED_TEXT || js_len(text) <= MAX_RESOLVED_TEXT,
                "content.text",
                "at most 256 MiB",
            );
        }
        i.0
    }

    fn describe(&self, p: &ResolveParams) -> Message {
        Message::new("rewrite.conflict.resolve", format!("Resolve {}", p.path))
            .with_param("path", p.path.clone())
    }

    fn touches(&self, _p: &ResolveParams) -> Vec<ChangeArea> {
        CONFLICT_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &ResolveParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &ResolveParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a ResolveParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        precheck(ctx)
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ResolveParams,
    ) -> BoxFuture<'a, Result<ResolvedResult>> {
        Box::pin(async move {
            let Some(fs) = &self.deps.fs else {
                return Err(rewrite_error(
                    ErrorCode::Unsupported,
                    "rewrite.conflict.noFileSystem",
                    "Writing files is not available.",
                ));
            };
            let ports = ports_for(ctx, &self.deps)?;
            let map = conflicted(ctx, &ports).await?;
            let Some(entry) = map.get(&p.path) else {
                return Err(not_conflicted(&p.path));
            };
            if entry.entry_type != ConflictEntryType::File
                && matches!(p.content, ResolvedContent::Text { .. })
            {
                return Err(rewrite_error(
                    ErrorCode::PreconditionFailed,
                    "rewrite.conflict.notText",
                    "Symbolic link and submodule conflicts are resolved by taking a side.",
                )
                .with_detail("path", p.path.as_str())
                .with_detail(
                    "type",
                    match entry.entry_type {
                        ConflictEntryType::File => "file",
                        ConflictEntryType::Symlink => "symlink",
                        ConflictEntryType::Submodule => "submodule",
                    },
                ));
            }
            let o = ctx.call_options();
            let rel = rel_path(&p.path)?;
            let abs = inside_worktree(&**fs, ctx.info(), &rel, &o).await?;
            match &p.content {
                ResolvedContent::Text { text } => {
                    if let Ok(parent) = RepoPath::parse(parent_of(abs.as_str())) {
                        fs.mkdirp(Path::new(parent.as_str()), &o).await?;
                    }
                    fs.write_file_atomic(Path::new(abs.as_str()), text.as_bytes(), &o)
                        .await?;
                }
                ResolvedContent::Delete => {
                    fs.remove(
                        Path::new(abs.as_str()),
                        &RemoveOptions { recursive: false },
                        &o,
                    )
                    .await?;
                }
            }
            ports
                .conflicts
                .mark_resolved(ctx.info(), std::slice::from_ref(&rel), &o)
                .await?;
            let left = remaining(ctx, &ports).await?;
            Ok(ResolvedResult {
                paths: vec![p.path.clone()],
                remaining: left,
            })
        })
    }
}

/// Warnings for text files that still hold conflict markers (best effort; only cancellation
/// fails it).
async fn marker_warnings(
    ctx: &CommandContext,
    fs: Option<&dyn FileSystemPort>,
    map: &HashMap<String, ConflictEntry>,
    paths: &[String],
) -> Result<Vec<Warning>> {
    let (Some(fs), Some(root)) = (fs, &ctx.info().worktree) else {
        return Ok(Vec::new());
    };
    let o = ctx.call_options();
    let mut left: Vec<&str> = Vec::new();
    for p in paths {
        if map.get(p).map(|e| e.entry_type) != Some(ConflictEntryType::File) {
            continue;
        }
        let abs = root.join(&rel_path(p)?);
        let path = Path::new(abs.as_str());
        let st = match fs.stat(path, &o).await {
            Ok(st) => st,
            Err(e) if is_abort(&e) => return Err(e),
            Err(_) => continue,
        };
        if st.is_none_or(|s| s.size > MARKER_CHECK_MAX_BYTES) {
            continue;
        }
        if let Ok(text) = fs.read_text(path, &o).await
            && has_markers(&text, DEFAULT_MARKER_SIZE)
        {
            left.push(p);
        }
    }
    if left.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![
        warning(
            "conflict.markersRemain",
            "Some resolved files still contain conflict markers.",
        )
        .with_detail("paths", left.join(",")),
    ])
}

/// The `conflict.markResolved` handler: stages the worktree state of the paths.
#[derive(Debug, Clone, Default)]
pub(crate) struct MarkResolvedHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for MarkResolvedHandler {
    type Params = MarkResolvedParams;
    type Output = ResolvedResult;

    fn command_type(&self) -> &'static str {
        "conflict.markResolved"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &MarkResolvedParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        paths_issues(&p.paths, &mut i);
        i.0
    }

    fn describe(&self, p: &MarkResolvedParams) -> Message {
        let n = p.paths.len();
        Message::new(
            "rewrite.conflict.markResolved",
            format!("Mark {n} file(s) resolved"),
        )
        .with_param("count", n)
    }

    fn touches(&self, _p: &MarkResolvedParams) -> Vec<ChangeArea> {
        CONFLICT_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &MarkResolvedParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &MarkResolvedParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a MarkResolvedParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            need_worktree(ctx.info())?;
            let ports = ports_for(ctx, &self.deps)?;
            let map = conflicted(ctx, &ports).await?;
            require_conflicted(&map, &p.paths)?;
            marker_warnings(ctx, self.deps.fs.as_deref(), &map, &p.paths).await
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a MarkResolvedParams,
    ) -> BoxFuture<'a, Result<ResolvedResult>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            ports
                .conflicts
                .mark_resolved(ctx.info(), &rel_paths(&p.paths)?, &ctx.call_options())
                .await?;
            let left = remaining(ctx, &ports).await?;
            Ok(ResolvedResult {
                paths: p.paths.clone(),
                remaining: left,
            })
        })
    }
}

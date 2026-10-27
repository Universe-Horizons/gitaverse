//! The `file.write` command: write one worktree file (optionally staging it) as one undoable
//! step. Port of `files/handler.ts`.
//!
//! Undo (custom, compare-and-swap, idempotent): HEAD must be where the snapshot left it, the
//! index must be the tree the save produced and the file must still hold what the save wrote
//! (otherwise `UndoConflict`, nothing changes); then the index is read back from the snapshot
//! and the file is restored, from the backup commit when it was dirty, deleted when the save
//! created it (with the directories it created, when empty) and checked out from the restored
//! index when it was clean. A repeated undo after a partial failure accepts the
//! already-restored state. Redo checks the same preconditions the other way round and writes
//! again without a new snapshot, so the original backup stays valid for the next undo.

use std::path::Path;
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, HeadKind, RepoPath, RepoRelativePath, Revspec};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    FileSystemPort, PathSelection, PathSides, Pathspec, ReadTreeOptions, RemoveOptions,
    WriteTreeOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codec::{EncodeSpec, encode_content};
use crate::fingerprint::fingerprint;
use crate::paths::{Located, WorktreePath, locate, resolve_worktree_path};
use crate::register::WorkingFileHandlerDeps;
use crate::support::{content_too_large, file_too_large, files_error, len64, not_a_file};
use crate::types::{
    DEFAULT_MAX_FILE_BYTES, ExpectedVersion, FILE_WRITE_KIND, FileVersion, WritableEncoding,
    WriteEol, WrittenFile,
};

/// Parameters of `file.write` (plain JSON; the journal stores them for redo; TS
/// `FileWriteParams`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWriteParams {
    /// Repository-relative path.
    pub path: String,
    /// The text to save.
    pub content: String,
    /// The encoding of the saved bytes.
    pub encoding: WritableEncoding,
    /// The line endings of the saved bytes.
    pub eol: WriteEol,
    /// Write a byte order mark (default false).
    #[serde(default)]
    pub bom: bool,
    /// Stage the file after writing it (default false).
    #[serde(default)]
    pub stage: bool,
    /// Stale-write check: absent no check, `null` the file must not exist, a version: the file
    /// must still have it.
    #[serde(default, skip_serializing_if = "ExpectedVersion::is_any")]
    pub expected: ExpectedVersion,
}

impl FileWriteParams {
    fn encode_spec(&self) -> EncodeSpec {
        EncodeSpec {
            encoding: self.encoding,
            eol: self.eol,
            bom: self.bom,
        }
    }
}

/// Length in UTF-16 code units (zod's `.min`/`.max` on strings).
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The checks of the zod schema beyond the structure (`path` 1..=4096 characters and a
/// repository-relative path without `..` or NUL, a finite `expected.mtimeMs`).
pub(crate) fn validate_params(p: &FileWriteParams) -> Vec<ParamIssue> {
    let mut issues = Vec::new();
    let len = js_len(&p.path);
    if len < 1 {
        issues.push(ParamIssue::new(
            "path",
            "String must contain at least 1 character(s)",
        ));
    } else if len > 4096 {
        issues.push(ParamIssue::new(
            "path",
            "String must contain at most 4096 character(s)",
        ));
    } else if RepoRelativePath::parse(&p.path).is_err() {
        issues.push(ParamIssue::new(
            "path",
            "a repository-relative path without `..` or NUL",
        ));
    }
    if let ExpectedVersion::Version(v) = &p.expected
        && !v.mtime_ms.is_finite()
    {
        issues.push(ParamIssue::new("expected.mtimeMs", "Number must be finite"));
    }
    issues
}

/// Parses and validates raw `file.write` parameters, filling the defaults (TS
/// `fileWriteSchema.safeParse`).
///
/// # Errors
///
/// The validation issues (a structural mismatch is one issue at the root).
pub fn parse_file_write_params(
    raw: &Value,
) -> std::result::Result<FileWriteParams, Vec<ParamIssue>> {
    let params: FileWriteParams = serde_json::from_value(raw.clone())
        .map_err(|e| vec![ParamIssue::new("", e.to_string())])?;
    let issues = validate_params(&params);
    if issues.is_empty() {
        Ok(params)
    } else {
        Err(issues)
    }
}

const MISSING_BACKUP_CODES: [&str; 2] = ["undo.backupTooLarge", "undo.backupUnavailable"];

/// `Stale` (a save over a changed file) with `details.what`.
fn stale(what: &str, path: &str) -> AppError {
    files_error(
        ErrorCode::Stale,
        "files.stale",
        "The file changed since it was loaded.",
    )
    .with_detail("what", what)
    .with_detail("path", path)
    .retryable(false)
}

/// `UndoConflict` (undo/redo over changed state) with `details.what`.
fn conflict(what: &str) -> AppError {
    files_error(
        ErrorCode::UndoConflict,
        "files.undo.conflict",
        "The repository changed since the save.",
    )
    .with_detail("what", what)
    .retryable(false)
}

/// The `file.write` handler, built over a file system (TS `fileWriteHandler`; it never touches
/// the disk itself).
pub struct FileWriteHandler {
    fs: Arc<dyn FileSystemPort>,
    max_bytes: u64,
}

impl std::fmt::Debug for FileWriteHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileWriteHandler")
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

/// Builds the handler (TS `fileWriteHandler(deps)`).
pub fn file_write_handler(deps: &WorkingFileHandlerDeps) -> FileWriteHandler {
    FileWriteHandler {
        fs: Arc::clone(&deps.fs),
        max_bytes: deps.max_file_bytes.unwrap_or(DEFAULT_MAX_FILE_BYTES),
    }
}

fn fs_path(p: &RepoPath) -> &Path {
    Path::new(p.as_str())
}

fn pathspecs(wp: &WorktreePath) -> Vec<Pathspec> {
    vec![Pathspec::new(wp.rel.as_str())]
}

const RESTORE_SIDES: PathSides = PathSides {
    staged: false,
    worktree: true,
};

impl FileWriteHandler {
    async fn resolve(
        &self,
        ctx: &CommandContext,
        p: &FileWriteParams,
    ) -> Result<(WorktreePath, Located)> {
        let wp = resolve_worktree_path(ctx.info().worktree.as_ref(), &p.path)?;
        let found = locate(&*self.fs, &wp, &ctx.call_options()).await?;
        Ok((wp, found))
    }

    /// Reads the current bytes (`None` when absent), refusing files over the cap.
    async fn current_bytes(
        &self,
        ctx: &CommandContext,
        wp: &WorktreePath,
    ) -> Result<Option<Vec<u8>>> {
        let o = ctx.call_options();
        let Some(st) = self.fs.stat(wp.abs_path(), &o).await? else {
            return Ok(None);
        };
        if st.kind != gitaverse_ports::FileKind::File {
            return Err(not_a_file(wp.rel.as_str()));
        }
        if st.size > self.max_bytes {
            return Err(file_too_large(wp.rel.as_str(), st.size, self.max_bytes));
        }
        match self.fs.read_file(wp.abs_path(), &o).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn head_matches(&self, ctx: &CommandContext, snap: &RepoSnapshot) -> Result<()> {
        let h = ctx
            .engine
            .discovery
            .head(ctx.info(), &ctx.call_options())
            .await?;
        let want = &snap.head;
        let same = h.kind == want.kind
            && h.oid == want.oid
            && (want.kind != HeadKind::Branch || h.ref_name == want.ref_name);
        if same { Ok(()) } else { Err(conflict("head")) }
    }

    fn encoded(&self, p: &FileWriteParams, wp: &WorktreePath) -> Result<Vec<u8>> {
        let bytes = encode_content(&p.content, &p.encode_spec())?;
        let size = len64(bytes.len());
        if size > self.max_bytes {
            return Err(content_too_large(wp.rel.as_str(), size, self.max_bytes));
        }
        Ok(bytes)
    }

    /// Writes (and stages) the file; rolls the file back when staging fails.
    async fn perform(
        &self,
        ctx: &CommandContext,
        p: &FileWriteParams,
        wp: &WorktreePath,
        missing_dirs: &[String],
        prior: Option<&[u8]>,
    ) -> Result<WrittenFile> {
        let bytes = self.encoded(p, wp)?;
        let o = ctx.call_options();
        let changed = prior.is_none_or(|prior| prior != bytes.as_slice());
        let mut created_dirs: Vec<String> = Vec::new();
        if changed {
            if !missing_dirs.is_empty() {
                self.fs.mkdirp(fs_path(&parent_dir(wp)), &o).await?;
                created_dirs.extend(missing_dirs.iter().cloned());
            }
            if let Err(e) = self.fs.write_file_atomic(wp.abs_path(), &bytes, &o).await {
                self.remove_dirs(wp, &created_dirs).await;
                return Err(e);
            }
        }
        let mut index_after = None;
        if p.stage {
            let staged = ctx
                .engine
                .working_tree
                .stage(ctx.info(), &PathSelection::Paths(pathspecs(wp)), &o)
                .await;
            if let Err(e) = staged {
                let rolled = self.rollback(wp, prior, changed, &created_dirs).await;
                return Err(files_error(
                    e.code(),
                    "files.stageFailed",
                    "The file was not staged, and the save was rolled back.",
                )
                .with_detail("path", wp.rel.as_str())
                .with_detail("rollback", if rolled { "ok" } else { "failed" })
                .with_detail("reason", e.message().key.as_ref())
                .retryable(e.is_retryable()));
            }
            let tree = ctx
                .engine
                .ref_update
                .write_tree(ctx.info(), &WriteTreeOptions::default(), &o)
                .await;
            index_after = tree.ok().map(|t| t.as_str().to_owned());
        }
        let version = self.version_of(ctx, wp, len64(bytes.len())).await;
        Ok(WrittenFile {
            path: wp.rel.as_str().to_owned(),
            created: prior.is_none(),
            changed,
            bytes: len64(bytes.len()),
            staged: p.stage,
            created_dirs,
            before: prior.map(fingerprint),
            after: fingerprint(&bytes),
            index_after,
            version,
        })
    }

    async fn version_of(&self, ctx: &CommandContext, wp: &WorktreePath, size: u64) -> FileVersion {
        match self.fs.stat(wp.abs_path(), &ctx.call_options()).await {
            Ok(Some(st)) => FileVersion::of(st.mtime_ms, st.size),
            _ => FileVersion {
                mtime_ms: 0.0,
                size,
            },
        }
    }

    async fn rollback(
        &self,
        wp: &WorktreePath,
        prior: Option<&[u8]>,
        changed: bool,
        created_dirs: &[String],
    ) -> bool {
        // Rolling back must work even when the command was cancelled meanwhile.
        let o = CallOptions::default();
        if changed {
            let r = match prior {
                None => {
                    self.fs
                        .remove(wp.abs_path(), &RemoveOptions { recursive: false }, &o)
                        .await
                }
                Some(prior) => self.fs.write_file_atomic(wp.abs_path(), prior, &o).await,
            };
            if r.is_err() {
                return false;
            }
        }
        self.remove_dirs(wp, created_dirs).await;
        true
    }

    async fn remove_dirs(&self, wp: &WorktreePath, dirs: &[String]) {
        for rel in dirs.iter().rev() {
            let Ok(parsed) = RepoRelativePath::parse(rel) else {
                continue;
            };
            // Non-recursive: a directory that is not empty (someone added a file) stays.
            let _kept = self
                .fs
                .remove(
                    fs_path(&wp.root.join(&parsed)),
                    &RemoveOptions { recursive: false },
                    &CallOptions::default(),
                )
                .await;
        }
    }

    async fn check_preconditions(
        &self,
        ctx: &CommandContext,
        p: &FileWriteParams,
    ) -> Result<Vec<Warning>> {
        let (wp, found) = self.resolve(ctx, p).await?;
        if found.symlink {
            return Err(files_error(
                ErrorCode::InvalidArgument,
                "files.symlink",
                "Symbolic links cannot be written.",
            )
            .with_detail("path", wp.rel.as_str()));
        }
        self.encoded(p, &wp)?;
        let now = self.fs.stat(wp.abs_path(), &ctx.call_options()).await?;
        if let Some(st) = &now
            && st.kind != gitaverse_ports::FileKind::File
        {
            return Err(not_a_file(wp.rel.as_str()));
        }
        match (&p.expected, now) {
            (ExpectedVersion::Absent, Some(_)) => return Err(stale("created", wp.rel.as_str())),
            (ExpectedVersion::Version(_), None) => {
                return Err(stale("deleted", wp.rel.as_str()));
            }
            (ExpectedVersion::Version(expected), Some(st))
                if FileVersion::of(st.mtime_ms, st.size) != *expected =>
            {
                return Err(stale("modified", wp.rel.as_str()));
            }
            _ => {}
        }
        Ok(Vec::new())
    }

    async fn run_undo(
        &self,
        ctx: &CommandContext,
        p: &FileWriteParams,
        snap: &RepoSnapshot,
        result: &WrittenFile,
    ) -> Result<()> {
        let (wp, _) = self.resolve(ctx, p).await?;
        let o = ctx.call_options();
        self.head_matches(ctx, snap).await?;
        // Everything that can refuse is checked before anything changes.
        if result.staged && (!snap.index_captured || snap.index_tree.is_none()) {
            return Err(files_error(
                ErrorCode::PreconditionFailed,
                "files.undo.noIndex",
                "The index could not be saved before staging, so this cannot be undone safely.",
            ));
        }
        let in_backup = snap.backup_paths.iter().any(|b| b == wp.rel.as_str());
        if result.changed
            && result.before.is_some()
            && !in_backup
            && snap
                .warnings
                .iter()
                .any(|w| MISSING_BACKUP_CODES.contains(&w.code.as_str()))
        {
            return Err(files_error(
                ErrorCode::PreconditionFailed,
                "files.undo.noBackup",
                "The file was not backed up before the save, so this cannot be undone safely.",
            ));
        }
        if result.staged {
            let tree = ctx
                .engine
                .ref_update
                .write_tree(ctx.info(), &WriteTreeOptions::default(), &o)
                .await?;
            let restored = snap.index_tree.as_ref() == Some(&tree);
            if !restored
                && result
                    .index_after
                    .as_deref()
                    .is_some_and(|after| after != tree.as_str())
            {
                return Err(conflict("index"));
            }
        }
        if result.changed {
            let now = self.current_bytes(ctx, &wp).await?;
            let fp = now.as_deref().map(fingerprint);
            if fp.as_deref() != Some(result.after.as_str()) && fp != result.before {
                return Err(conflict("file"));
            }
        }
        // Changes.
        if result.staged
            && let Some(index_tree) = &snap.index_tree
        {
            ctx.engine
                .ref_update
                .read_tree(
                    ctx.info(),
                    &Revspec::from(index_tree.clone()),
                    &ReadTreeOptions {
                        reset: true,
                        index_file: None,
                    },
                    &o,
                )
                .await?;
        }
        if !result.changed {
            return Ok(());
        }
        if result.before.is_none() {
            self.fs
                .remove(wp.abs_path(), &RemoveOptions { recursive: false }, &o)
                .await?;
            self.remove_dirs(&wp, &result.created_dirs).await;
            return Ok(());
        }
        if in_backup && let Some(backup) = &snap.backup {
            return ctx
                .engine
                .working_tree
                .restore(
                    ctx.info(),
                    &Revspec::from(backup.clone()),
                    &pathspecs(&wp),
                    &RESTORE_SIDES,
                    &o,
                )
                .await;
        }
        ctx.engine
            .working_tree
            .discard(ctx.info(), &pathspecs(&wp), &RESTORE_SIDES, &o)
            .await
    }

    async fn run_redo(
        &self,
        ctx: &CommandContext,
        p: &FileWriteParams,
        snap: &RepoSnapshot,
        result: &WrittenFile,
    ) -> Result<WrittenFile> {
        let (wp, found) = self.resolve(ctx, p).await?;
        self.head_matches(ctx, snap).await?;
        let now = self.current_bytes(ctx, &wp).await?;
        let fp = now.as_deref().map(fingerprint);
        if fp != result.before && fp.as_deref() != Some(result.after.as_str()) {
            return Err(conflict("file"));
        }
        if p.stage {
            let tree = ctx
                .engine
                .ref_update
                .write_tree(
                    ctx.info(),
                    &WriteTreeOptions::default(),
                    &ctx.call_options(),
                )
                .await?;
            let known = snap.index_tree.as_ref() == Some(&tree)
                || result.index_after.as_deref() == Some(tree.as_str());
            if snap.index_tree.is_some() && !known {
                return Err(conflict("index"));
            }
        }
        let redone = self
            .perform(ctx, p, &wp, &found.missing_dirs, now.as_deref())
            .await?;
        // `before` describes the state the save started from, which redo restored.
        Ok(WrittenFile {
            created: result.created,
            before: result.before.clone(),
            ..redone
        })
    }
}

/// The directory holding the file (the worktree root for a top-level file).
fn parent_dir(wp: &WorktreePath) -> RepoPath {
    match wp.rel.as_str().rfind('/') {
        None => wp.root.clone(),
        // A prefix of a validated relative path ending before a `/` is a valid relative path.
        Some(idx) => RepoRelativePath::parse(&wp.rel.as_str()[..idx])
            .map_or_else(|_| wp.root.clone(), |dir| wp.root.join(&dir)),
    }
}

impl CommandHandler for FileWriteHandler {
    type Params = FileWriteParams;
    type Output = WrittenFile;

    fn command_type(&self) -> &str {
        FILE_WRITE_KIND
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, params: &FileWriteParams) -> Vec<ParamIssue> {
        validate_params(params)
    }

    fn describe(&self, p: &FileWriteParams) -> Message {
        Message::new("files.write.describe", format!("Save {}", p.path))
            .with_param("path", p.path.as_str())
    }

    fn touches(&self, p: &FileWriteParams) -> Vec<ChangeArea> {
        if p.stage {
            vec![ChangeArea::Worktree, ChangeArea::Index]
        } else {
            vec![ChangeArea::Worktree]
        }
    }

    fn refs_touched(&self, _p: &FileWriteParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, p: &FileWriteParams) -> Option<Vec<Pathspec>> {
        Some(vec![Pathspec::new(p.path.as_str())])
    }

    fn discards_ignored(&self, _p: &FileWriteParams) -> bool {
        true
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a FileWriteParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(self.check_preconditions(ctx, params))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a FileWriteParams,
    ) -> BoxFuture<'a, Result<WrittenFile>> {
        Box::pin(async move {
            let (wp, found) = self.resolve(ctx, p).await?;
            let prior = self.current_bytes(ctx, &wp).await?;
            self.perform(ctx, p, &wp, &found.missing_dirs, prior.as_deref())
                .await
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a FileWriteParams,
        snapshot: &'a RepoSnapshot,
        result: &'a WrittenFile,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.run_undo(ctx, params, snapshot, result))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a FileWriteParams,
        snapshot: &'a RepoSnapshot,
        result: &'a WrittenFile,
    ) -> BoxFuture<'a, Result<WrittenFile>> {
        Box::pin(self.run_redo(ctx, params, snapshot, result))
    }
}

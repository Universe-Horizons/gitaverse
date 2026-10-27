//! `WorkingFileService`: the facade of the built-in editor's file backend (port of
//! `files/service.ts`).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{CommandExecutor, CommandResult, CommandSpec, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{AppError, ErrorCode, Result};
use gitaverse_ports::{FileKind, FileSystemPort};

use crate::codec::{EncodeSpec, decode_file, encode_content};
use crate::handler::FileWriteParams;
use crate::paths::{WorktreePath, locate, resolve_worktree_path};
use crate::support::{content_too_large, file_too_large, files_error, len64, not_a_file};
use crate::types::{
    DEFAULT_MAX_FILE_BYTES, ExternalChange, FILE_WRITE_KIND, FileVersion, ReadFileOptions,
    WorkingFile, WriteFileOptions, WrittenFile,
};

/// Dependencies of [`WorkingFileService`] (TS `WorkingFileServiceDeps`).
#[derive(Clone)]
pub struct WorkingFileServiceDeps {
    /// The executor the `file.write` handler is registered with (see
    /// [`register_working_file_handlers`](crate::register_working_file_handlers)).
    pub executor: Arc<CommandExecutor>,
    /// The file system reads go through.
    pub fs: Arc<dyn FileSystemPort>,
    /// Largest file read or written, in bytes (default 16 MiB).
    pub max_file_bytes: Option<u64>,
}

impl fmt::Debug for WorkingFileServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkingFileServiceDeps")
            .field("max_file_bytes", &self.max_file_bytes)
            .finish_non_exhaustive()
    }
}

/// Attempts to get a consistent (stat, read, stat) triple while a file is being rewritten.
const READ_ATTEMPTS: u32 = 3;

fn not_found(path: &str) -> AppError {
    files_error(
        ErrorCode::NotFound,
        "files.notFound",
        "The file does not exist.",
    )
    .with_detail("path", path)
}

/// Reads and saves worktree files for an editor: encoding and line endings are detected on read
/// and chosen on save, paths cannot leave the worktree (`..`, absolute paths elsewhere, links
/// resolving outside, anything inside `.git`), saving is atomic, can stage the file in the same
/// undo step and can refuse to overwrite a file that changed since it was loaded (Facade; TS
/// `WorkingFileService`).
pub struct WorkingFileService {
    executor: Arc<CommandExecutor>,
    fs: Arc<dyn FileSystemPort>,
    max_bytes: u64,
}

impl fmt::Debug for WorkingFileService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkingFileService")
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl WorkingFileService {
    /// A service over `deps`.
    pub fn new(deps: WorkingFileServiceDeps) -> Self {
        Self {
            executor: deps.executor,
            fs: deps.fs,
            max_bytes: deps.max_file_bytes.unwrap_or(DEFAULT_MAX_FILE_BYTES),
        }
    }

    fn resolve(session: &RepositorySession, path: &str) -> Result<WorktreePath> {
        resolve_worktree_path(session.info.worktree.as_ref(), path)
    }

    /// Reads a file for editing.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path outside the worktree, inside `.git`, a directory or a
    /// special file; `NotFound`; `PreconditionFailed` (`files.tooLarge`) over the size cap or
    /// (`files.bareRepository`) without a worktree; `Cancelled`/`Io` from the file system.
    pub async fn read(
        &self,
        session: &RepositorySession,
        path: &str,
        o: &ReadFileOptions,
    ) -> Result<WorkingFile> {
        let wp = Self::resolve(session, path)?;
        let limit = o.max_bytes.unwrap_or(self.max_bytes);
        let call = &o.call;
        let found = locate(&*self.fs, &wp, call).await?;
        if !found.exists {
            return Err(not_found(wp.rel.as_str()));
        }
        let mut attempt = 1;
        loop {
            let Some(before) = self.fs.stat(wp.abs_path(), call).await? else {
                return Err(not_found(wp.rel.as_str()));
            };
            if before.kind != FileKind::File {
                return Err(not_a_file(wp.rel.as_str()));
            }
            if before.size > limit {
                return Err(file_too_large(wp.rel.as_str(), before.size, limit));
            }
            let bytes = self.fs.read_file(wp.abs_path(), call).await?;
            let after = self.fs.stat(wp.abs_path(), call).await?;
            let version = FileVersion::of(before.mtime_ms, before.size);
            let stable = after
                .is_some_and(|a| a.mtime_ms == before.mtime_ms && a.size == before.size)
                && len64(bytes.len()) == before.size;
            if stable || attempt >= READ_ATTEMPTS {
                // An unstable last attempt keeps the older version: a later save then reports
                // `Stale` instead of silently overwriting what was written meanwhile.
                let d = decode_file(&bytes, o.encoding.as_deref());
                return Ok(WorkingFile {
                    path: wp.rel.as_str().to_owned(),
                    binary: d.binary,
                    content: d.content,
                    encoding: d.encoding,
                    bom: d.bom,
                    eol: d.eol,
                    lossy: d.lossy,
                    symlink: found.symlink,
                    version,
                });
            }
            attempt += 1;
        }
    }

    /// Saves `content` as one undoable command (`file.write`), optionally staging the file.
    ///
    /// Returns the written file's description (its new `version` feeds the next `expected`).
    /// When staging fails the file is restored and the staging error returned.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (path outside the worktree or in `.git`, a symbolic link, a directory,
    /// characters the encoding cannot hold, content over the cap), `Stale` when the file
    /// changed since `expected`, `PreconditionFailed` for a bare repository, and the
    /// executor's errors (unchanged).
    pub async fn write(
        &self,
        session: &Arc<RepositorySession>,
        path: &str,
        content: &str,
        options: &WriteFileOptions,
        o: &RunOptions,
    ) -> Result<CommandResult<WrittenFile>> {
        let wp = Self::resolve(session, path)?;
        let bom = options.bom.unwrap_or(false);
        let encoded = encode_content(
            content,
            &EncodeSpec {
                encoding: options.encoding,
                eol: options.eol,
                bom,
            },
        )?;
        let size = len64(encoded.len());
        if size > self.max_bytes {
            return Err(content_too_large(wp.rel.as_str(), size, self.max_bytes));
        }
        let params = FileWriteParams {
            path: wp.rel.as_str().to_owned(),
            content: content.to_owned(),
            encoding: options.encoding,
            eol: options.eol,
            bom,
            stage: options.stage.unwrap_or(false),
            expected: options.expected,
        };
        let params = serde_json::to_value(&params)
            .map_err(|e| AppError::internal(format!("file.write parameters: {e}")))?;
        tracing::debug!(path = %wp.rel, bytes = size, "saving a working file");
        let r = self
            .executor
            .run(session, &CommandSpec::new(FILE_WRITE_KIND, params), o)
            .await?;
        // The value was produced by the `file.write` handler, whose `execute` returns a
        // `WrittenFile`.
        let value: WrittenFile = serde_json::from_value(r.value).map_err(|e| {
            AppError::internal(format!(
                "the file.write result has an unexpected shape: {e}"
            ))
        })?;
        Ok(CommandResult {
            op_id: r.op_id,
            value,
            warnings: r.warnings,
            journal_entry_id: r.journal_entry_id,
        })
    }

    /// The current version of a file, or `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read) (a missing file is `Ok(None)`).
    pub async fn version(
        &self,
        session: &RepositorySession,
        path: &str,
        o: &ReadFileOptions,
    ) -> Result<Option<FileVersion>> {
        let wp = Self::resolve(session, path)?;
        let found = locate(&*self.fs, &wp, &o.call).await?;
        if !found.exists {
            return Ok(None);
        }
        let Some(st) = self.fs.stat(wp.abs_path(), &o.call).await? else {
            return Ok(None);
        };
        if st.kind != FileKind::File {
            return Err(not_a_file(wp.rel.as_str()));
        }
        Ok(Some(FileVersion::of(st.mtime_ms, st.size)))
    }

    /// Compares the file with a version seen earlier (`None`: it did not exist), for the
    /// editor's "changed on disk" prompt (TS `changedSince`).
    ///
    /// # Errors
    ///
    /// As [`version`](Self::version).
    pub async fn changed_since(
        &self,
        session: &RepositorySession,
        path: &str,
        seen: Option<&FileVersion>,
        o: &ReadFileOptions,
    ) -> Result<ExternalChange> {
        let now = self.version(session, path, o).await?;
        Ok(match (seen, now) {
            (None, None) => ExternalChange::Unchanged,
            (None, Some(_)) => ExternalChange::Created,
            (Some(_), None) => ExternalChange::Deleted,
            (Some(seen), Some(now)) if now == *seen => ExternalChange::Unchanged,
            (Some(_), Some(_)) => ExternalChange::Modified,
        })
    }
}

//! Imagination's file access over the OS port (Rust addition): [`PortImaginationFs`]
//! implements `gitaverse_ui_model::imagination::ImaginationFs` on
//! `gitaverse_ports::FileSystemPort`, the way [`RepoBridge`](crate::RepoBridge) implements the
//! `GitBridge`. `gitaverse-desktop` builds it over `gitaverse-adapter-os`'s `OsFileSystem`
//! (atomic writes through a synced temporary sibling, retries of transient errors, long paths
//! on Windows) and hands it to each Imagination tab.

use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_api::{ErrorDto, render_message};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode};
use gitaverse_ports::{FileKind, FileSystemPort, RemoveOptions};
use gitaverse_ui_model::imagination::{FsError, FsErrorKind, FsResult, ImaginationFs};

/// [`ImaginationFs`] over a [`FileSystemPort`].
#[derive(Clone)]
pub struct PortImaginationFs {
    fs: Arc<dyn FileSystemPort>,
}

impl std::fmt::Debug for PortImaginationFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PortImaginationFs").finish_non_exhaustive()
    }
}

impl PortImaginationFs {
    /// Imagination's file access over `fs`.
    pub fn new(fs: Arc<dyn FileSystemPort>) -> Self {
        Self { fs }
    }
}

/// The port's error as Imagination shows it: its kind and its rendered message.
fn fs_error(e: &AppError) -> FsError {
    let kind = if e.code() == ErrorCode::NotFound {
        FsErrorKind::NotFound
    } else {
        FsErrorKind::Other
    };
    FsError::new(kind, render_message(&ErrorDto::from(e).message))
}

impl ImaginationFs for PortImaginationFs {
    fn read(&self, path: PathBuf) -> BoxFuture<'static, FsResult<Vec<u8>>> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move {
            fs.read_file(&path, &CallOptions::default())
                .await
                .map_err(|e| fs_error(&e))
        })
    }

    fn write_atomic(&self, path: PathBuf, bytes: Vec<u8>) -> BoxFuture<'static, FsResult<()>> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move {
            fs.write_file_atomic(&path, &bytes, &CallOptions::default())
                .await
                .map_err(|e| fs_error(&e))
        })
    }

    fn list_dirs(&self, path: PathBuf) -> BoxFuture<'static, FsResult<Vec<String>>> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move {
            match fs.read_dir(&path, &CallOptions::default()).await {
                Ok(entries) => Ok(entries
                    .into_iter()
                    .filter(|e| e.kind == FileKind::Directory)
                    .filter_map(|e| e.name.into_string().ok())
                    .collect()),
                Err(e) if e.code() == ErrorCode::NotFound => Ok(Vec::new()),
                Err(e) => Err(fs_error(&e)),
            }
        })
    }

    fn exists(&self, path: PathBuf) -> BoxFuture<'static, bool> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move { fs.exists(&path, &CallOptions::default()).await })
    }

    fn create_dir_all(&self, path: PathBuf) -> BoxFuture<'static, FsResult<()>> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move {
            fs.mkdirp(&path, &CallOptions::default())
                .await
                .map_err(|e| fs_error(&e))
        })
    }

    fn rename(&self, from: PathBuf, to: PathBuf) -> BoxFuture<'static, FsResult<()>> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move {
            fs.rename(&from, &to, &CallOptions::default())
                .await
                .map_err(|e| fs_error(&e))
        })
    }

    fn remove_dir_all(&self, path: PathBuf) -> BoxFuture<'static, FsResult<()>> {
        let fs = Arc::clone(&self.fs);
        Box::pin(async move {
            fs.remove(
                &path,
                &RemoveOptions { recursive: true },
                &CallOptions::default(),
            )
            .await
            .map_err(|e| fs_error(&e))
        })
    }
}

#[cfg(test)]
mod tests;

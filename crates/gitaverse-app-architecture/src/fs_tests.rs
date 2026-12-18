//! A file system for the unit tests: an [`InMemoryFileSystem`] that records the folders and
//! files read, fails `read_dir` or `read_file` for chosen paths, and can cancel a token when a
//! chosen folder is listed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{DirEntry, FileStat, FileSystemPort, RemoveOptions};
use gitaverse_testing::InMemoryFileSystem;

/// See the module documentation.
#[derive(Default)]
pub(crate) struct Probe {
    pub(crate) inner: InMemoryFileSystem,
    pub(crate) unreadable: Mutex<Vec<PathBuf>>,
    pub(crate) cancel_on: Mutex<Option<(PathBuf, CancellationToken)>>,
    pub(crate) reads: Mutex<Vec<PathBuf>>,
}

impl Probe {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// `read_dir` and `read_file` of `path` fail with `Io`.
    pub(crate) fn unreadable(&self, path: &str) {
        self.unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(PathBuf::from(path));
    }

    /// Listing `path` cancels `token`.
    pub(crate) fn cancel_on(&self, path: &str, token: CancellationToken) {
        *self
            .cancel_on
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((PathBuf::from(path), token));
    }

    /// Every folder listed and file read, in order.
    pub(crate) fn reads(&self) -> Vec<PathBuf> {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn touch(&self, path: &Path) -> Result<()> {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(path.to_path_buf());
        if self
            .unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p == path)
        {
            return Err(AppError::new(
                ErrorCode::Io,
                Message::new("testing.probe.denied", "Permission denied."),
            ));
        }
        Ok(())
    }
}

impl FileSystemPort for Probe {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        if let Err(e) = self.touch(path) {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        if let Err(e) = self.touch(path) {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        if let Err(e) = self.touch(path) {
            return Box::pin(std::future::ready(Err(e)));
        }
        let listed = self.inner.read_dir(path, opts);
        let cancel = self
            .cancel_on
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move {
            let out = listed.await;
            if let Some((at, token)) = cancel
                && at == path
            {
                token.cancel();
            }
            out
        })
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

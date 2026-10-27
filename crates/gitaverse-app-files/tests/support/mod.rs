//! Test support of the working-file tests: a blocking runner, error helpers and a file system
//! wrapper whose `stat` and `write_file_atomic` can be intercepted (the TS tests replace
//! `fs.stat` and `fs.writeFileAtomic` on the in-memory file system).

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "each test binary uses a part of the shared test support"
)]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_domain::Oid;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{DirEntry, FileStat, FileSystemPort, RemoveOptions};
use gitaverse_testing::InMemoryFileSystem;

/// Runs `fut` to completion on the current thread.
pub fn block<T>(fut: impl Future<Output = T>) -> T {
    smol::block_on(fut)
}

/// An object id of 40 `c` characters.
pub fn o(c: &str) -> Oid {
    Oid::parse(&c.repeat(40)).unwrap()
}

/// An `AppError` with `code` and a `test.failure` key (TS `failure(code)`).
pub fn error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("test.failure", "failure"))
}

/// `Err(error(code))`.
pub fn failure<T>(code: ErrorCode) -> Result<T> {
    Err(error(code))
}

/// The value of an `Ok`, failing with the error's code, key and details otherwise.
pub fn value_of<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{:?} {} {:?}", e.code(), e.message().key, e.details()),
    }
}

/// The error of an `Err`.
pub fn error_of<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    r.expect_err("expected an error")
}

/// What a stat hook decides: run the real `stat` (`None`) or answer this.
pub type StatHook =
    dyn Fn(&InMemoryFileSystem, &Path, usize) -> Option<Result<Option<FileStat>>> + Send + Sync;
/// What a write hook decides: write (`None`) or fail with this error. It also gets the 1-based
/// call number.
pub type WriteHook = dyn Fn(&Path, usize) -> Option<AppError> + Send + Sync;
/// Runs after a successful write.
pub type AfterWrite = dyn Fn(&Path) + Send + Sync;

/// An [`InMemoryFileSystem`] whose `stat` and `write_file_atomic` can be intercepted.
pub struct HookedFs {
    pub inner: Arc<InMemoryFileSystem>,
    stat_hook: Mutex<Option<Arc<StatHook>>>,
    write_hook: Mutex<Option<Arc<WriteHook>>>,
    after_write: Mutex<Option<Arc<AfterWrite>>>,
    stats: AtomicUsize,
    writes: AtomicUsize,
}

impl HookedFs {
    /// A wrapper around `inner` without hooks.
    pub fn new(inner: Arc<InMemoryFileSystem>) -> Self {
        Self {
            inner,
            stat_hook: Mutex::new(None),
            write_hook: Mutex::new(None),
            after_write: Mutex::new(None),
            stats: AtomicUsize::new(0),
            writes: AtomicUsize::new(0),
        }
    }

    /// Intercepts every `stat` (gets the inner file system, the path and the 1-based call
    /// number over all paths).
    pub fn on_stat(
        &self,
        hook: impl Fn(&InMemoryFileSystem, &Path, usize) -> Option<Result<Option<FileStat>>>
        + Send
        + Sync
        + 'static,
    ) {
        *self
            .stat_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(hook));
    }

    /// Intercepts every `write_file_atomic`.
    pub fn on_write(
        &self,
        hook: impl Fn(&Path, usize) -> Option<AppError> + Send + Sync + 'static,
    ) {
        *self
            .write_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(hook));
    }

    /// Runs `hook` after each successful `write_file_atomic`.
    pub fn after_write(&self, hook: impl Fn(&Path) + Send + Sync + 'static) {
        *self
            .after_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(hook));
    }

    /// The number of `stat` calls so far.
    pub fn stat_calls(&self) -> usize {
        self.stats.load(Ordering::SeqCst)
    }
}

impl FileSystemPort for HookedFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let n = self.writes.fetch_add(1, Ordering::SeqCst) + 1;
            let hook = self
                .write_hook
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(e) = hook.and_then(|h| h(path, n)) {
                return Err(e);
            }
            self.inner.write_file_atomic(path, data, opts).await?;
            let after = self
                .after_write
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(after) = after {
                after(path);
            }
            Ok(())
        })
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        Box::pin(async move {
            let n = self.stats.fetch_add(1, Ordering::SeqCst) + 1;
            let hook = self
                .stat_hook
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(answer) = hook.and_then(|h| h(&self.inner, path, n)) {
                return answer;
            }
            self.inner.stat(path, opts).await
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        self.inner.read_dir(path, opts)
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

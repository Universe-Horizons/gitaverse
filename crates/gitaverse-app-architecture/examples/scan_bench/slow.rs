//! A file system that is slow the first time a file is read: the OS file system, with a fixed
//! wait before the first read of each file (and, when asked, before the first listing of each
//! folder), as a file whose content lives only in a cloud drive costs a download the first time
//! it is read while its stat stays fast. The wait blocks a thread of the blocking pool, as a
//! read that downloads does, and gives way at once to a cancelled call, as the OS adapter's
//! `read_file` does. Every call is recorded with its start and end.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_lock::Semaphore;
use gitaverse_adapter_os::OsFileSystem;
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{DirEntry, FileStat, FileSystemPort, RemoveOptions};

/// What a recorded call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    /// `read_dir`.
    List,
    /// `stat`.
    Stat,
    /// `read_file` or `read_text`.
    Read,
    /// `realpath`.
    Resolve,
    /// Anything else (`exists`, writes).
    Other,
}

/// One recorded call: its kind, its path, when it started and ended (since the file system was
/// made) and whether it waited.
#[derive(Debug, Clone)]
pub(crate) struct Call {
    pub(crate) op: Op,
    pub(crate) path: PathBuf,
    pub(crate) start: Duration,
    pub(crate) end: Duration,
    pub(crate) slow: bool,
}

/// How slow the file system is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slowness {
    /// The wait before the first read of a file.
    pub(crate) read: Duration,
    /// The wait before the first listing of a folder.
    pub(crate) list: Duration,
    /// At most this many waits at once (the cloud provider's own limit); `None`: no limit.
    pub(crate) slots: Option<usize>,
}

/// See the module documentation.
pub(crate) struct SlowFs {
    inner: OsFileSystem,
    origin: Instant,
    slowness: Slowness,
    slots: Option<Semaphore>,
    fetched: Mutex<HashSet<PathBuf>>,
    listed: Mutex<HashSet<PathBuf>>,
    calls: Mutex<Vec<Call>>,
    reading: AtomicUsize,
    most_reading: AtomicUsize,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SlowFs {
    /// The OS file system with `slowness`; nothing has been read or listed yet.
    pub(crate) fn new(slowness: Slowness) -> Self {
        Self {
            inner: OsFileSystem::new(),
            origin: Instant::now(),
            slowness,
            slots: slowness.slots.map(Semaphore::new),
            fetched: Mutex::default(),
            listed: Mutex::default(),
            calls: Mutex::default(),
            reading: AtomicUsize::new(0),
            most_reading: AtomicUsize::new(0),
        }
    }

    /// The time since the file system was made (the clock of [`Call`]).
    pub(crate) fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    /// Every file and folder is slow again, as if the cloud drive had evicted them.
    pub(crate) fn evict(&self) {
        lock(&self.fetched).clear();
        lock(&self.listed).clear();
    }

    /// The calls recorded since the last take, in the order they ended.
    pub(crate) fn take_calls(&self) -> Vec<Call> {
        std::mem::take(&mut *lock(&self.calls))
    }

    /// The most reads that were in flight at once since the last take (then starts again).
    pub(crate) fn take_most_reading(&self) -> usize {
        self.most_reading.swap(0, Ordering::SeqCst)
    }

    /// Whether this is the first time `path` is claimed in `set` (it is claimed now).
    fn first(set: &Mutex<HashSet<PathBuf>>, path: &Path) -> bool {
        lock(set).insert(path.to_path_buf())
    }

    fn record(&self, op: Op, path: &Path, start: Duration, slow: bool) {
        let end = self.now();
        lock(&self.calls).push(Call {
            op,
            path: path.to_path_buf(),
            start,
            end,
            slow,
        });
    }

    /// Waits `latency` on a thread of the blocking pool (within the slots), or until the call is
    /// cancelled.
    async fn wait(&self, latency: Duration, opts: &CallOptions) -> Result<()> {
        if latency.is_zero() {
            return Ok(());
        }
        let work = async {
            let _slot = match &self.slots {
                Some(slots) => Some(slots.acquire().await),
                None => None,
            };
            smol::unblock(move || std::thread::sleep(latency)).await;
            Ok(())
        };
        let cancelled = opts.cancel.cancelled();
        futures_lite::future::or(work, async move { Err(cancelled.await) }).await
    }

    async fn read(&self, path: &Path, opts: &CallOptions) -> Result<Vec<u8>> {
        let start = self.now();
        let now = self.reading.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_reading.fetch_max(now, Ordering::SeqCst);
        let slow = Self::first(&self.fetched, path);
        let latency = if slow {
            self.slowness.read
        } else {
            Duration::ZERO
        };
        let result = match self.wait(latency, opts).await {
            Ok(()) => self.inner.read_file(path, opts).await,
            Err(e) => Err(e),
        };
        self.reading.fetch_sub(1, Ordering::SeqCst);
        self.record(Op::Read, path, start, slow && !latency.is_zero());
        result
    }
}

impl FileSystemPort for SlowFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(self.read(path, opts))
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let bytes = self.read(path, opts).await?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        })
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.write_file_atomic(path, data, opts).await;
            self.record(Op::Other, path, start, false);
            result
        })
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.stat(path, opts).await;
            self.record(Op::Stat, path, start, false);
            result
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        Box::pin(async move {
            let start = self.now();
            let slow = !self.slowness.list.is_zero() && Self::first(&self.listed, path);
            let latency = if slow {
                self.slowness.list
            } else {
                Duration::ZERO
            };
            let result = match self.wait(latency, opts).await {
                Ok(()) => self.inner.read_dir(path, opts).await,
                Err(e) => Err(e),
            };
            self.record(Op::List, path, start, slow);
            result
        })
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.mkdirp(path, opts).await;
            self.record(Op::Other, path, start, false);
            result
        })
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.remove(path, remove, opts).await;
            self.record(Op::Other, path, start, false);
            result
        })
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.realpath(path, opts).await;
            self.record(Op::Resolve, path, start, false);
            result
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.rename(from, to, opts).await;
            self.record(Op::Other, from, start, false);
            result
        })
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let start = self.now();
            let result = self.inner.exists(path, opts).await;
            self.record(Op::Other, path, start, false);
            result
        })
    }
}

//! `FileSystemPort` on `std::fs`, run on the `blocking` thread pool (port of
//! `fs/node-file-system.ts`).

pub(crate) mod long_path;
mod ops;

use std::fmt;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, CancellationToken, Result, TimerSource};
use gitaverse_ports::{DirEntry, FileStat, FileSystemPort, Platform, RemoveOptions};

use crate::clock::SystemClock;
use crate::env::host_platform;
use crate::internal::errors::{FsOp, errno_name, fs_error, is_not_found};
use crate::internal::scope::{CallScope, sleep};

pub(crate) use ops::{FsOps, LiveOps};

use long_path::{from_native_path, is_verbatim, to_native_path};

/// Retry policy for transient errors: `attempts` in total, waiting `base × 2^(n-1)` (at most
/// 2 s) between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Attempts in total (at least 1).
    pub attempts: u32,
    /// The first back-off.
    pub base: Duration,
}

/// Options of [`OsFileSystem`].
#[derive(Clone, Default)]
pub struct OsFileSystemOptions {
    /// Defaults: 6 attempts from 20 ms on Windows, 3 attempts from 10 ms elsewhere.
    pub retry: Option<RetryPolicy>,
    /// Clock of the back-off waits and of `CallOptions::timeout` (default: a [`SystemClock`]).
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for OsFileSystemOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsFileSystemOptions")
            .field("retry", &self.retry)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

/// The back-off wait: resolves after the delay or when the token is cancelled.
pub(crate) type Delay =
    Arc<dyn Fn(Duration, CancellationToken) -> BoxFuture<'static, ()> + Send + Sync>;

/// Retried everywhere: the resource is temporarily unavailable.
const TRANSIENT_EVERYWHERE: [&str; 4] = ["EBUSY", "EAGAIN", "EMFILE", "ENFILE"];
/// Retried on Windows only: virus scanners, the search indexer and pending deletes make
/// `EPERM`/`EACCES`/`ENOTEMPTY` transient there (they are permanent on POSIX).
const TRANSIENT_WIN32: [&str; 3] = ["EPERM", "EACCES", "ENOTEMPTY"];
const MAX_BACKOFF: Duration = Duration::from_secs(2);

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Why a step stopped: an OS error, or the call's token (between steps).
enum Stop {
    Io(io::Error),
    Signalled,
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Asynchronous file system with atomic writes and Windows hardening.
///
/// - `write_file_atomic` writes a hidden sibling temporary file, syncs it, renames it over the
///   target (keeping the target's permission bits) and syncs the directory on POSIX; on any
///   failure the temporary file is removed, so no partial file remains.
/// - Transient errors (`EBUSY`, and on Windows `EPERM`/`EACCES`/`ENOTEMPTY`) are retried with
///   exponential back-off; the final error is `Io` with `retryable: true` when still transient.
/// - On Windows, absolute paths of 248 characters or more get the `\\?\` prefix.
///
/// Every operation runs on the `blocking` thread pool. Cancellation: `opts.cancel` and
/// `opts.timeout` are checked before each step and between retries (`Cancelled` / `Timeout`);
/// `read_file` returns at once when cancelled during the read (the read itself finishes on its
/// thread). A rename that has started is never interrupted.
#[derive(Clone)]
pub struct OsFileSystem {
    platform: Platform,
    ops: Arc<dyn FsOps>,
    retry: RetryPolicy,
    delay: Delay,
    clock: Arc<dyn TimerSource>,
}

impl fmt::Debug for OsFileSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsFileSystem")
            .field("platform", &self.platform)
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

impl Default for OsFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl OsFileSystem {
    /// A file system with the platform's default retry policy.
    pub fn new() -> Self {
        Self::with_options(OsFileSystemOptions::default())
    }

    /// A file system with `options`.
    pub fn with_options(options: OsFileSystemOptions) -> Self {
        Self::with_seams(options, host_platform(), Arc::new(LiveOps), None)
    }

    /// The test seams: the platform whose rules apply (long paths, retryable codes), the
    /// operations, and the back-off wait.
    pub(crate) fn with_seams(
        options: OsFileSystemOptions,
        platform: Platform,
        ops: Arc<dyn FsOps>,
        delay: Option<Delay>,
    ) -> Self {
        let fallback = if platform == Platform::Win32 {
            RetryPolicy {
                attempts: 6,
                base: Duration::from_millis(20),
            }
        } else {
            RetryPolicy {
                attempts: 3,
                base: Duration::from_millis(10),
            }
        };
        let retry = options.retry.unwrap_or(fallback);
        let clock: Arc<dyn TimerSource> = options
            .clock
            .unwrap_or_else(|| Arc::new(SystemClock::new()));
        let delay = delay.unwrap_or_else(|| {
            let clock = Arc::clone(&clock);
            Arc::new(move |wait, cancel: CancellationToken| {
                let clock = Arc::clone(&clock);
                Box::pin(async move { sleep(clock.as_ref(), wait, &cancel).await })
            })
        });
        Self {
            platform,
            ops,
            retry: RetryPolicy {
                attempts: retry.attempts.max(1),
                base: retry.base,
            },
            delay,
            clock,
        }
    }

    fn native(&self, path: &Path) -> PathBuf {
        if self.platform != Platform::Win32 {
            return path.to_path_buf();
        }
        path.to_str().map_or_else(
            || path.to_path_buf(),
            |s| PathBuf::from(to_native_path(s, self.platform)),
        )
    }

    fn is_transient(&self, e: &io::Error) -> bool {
        errno_name(e).is_some_and(|code| {
            TRANSIENT_EVERYWHERE.contains(&code)
                || (self.platform == Platform::Win32 && TRANSIENT_WIN32.contains(&code))
        })
    }

    fn convert(&self, e: &io::Error, op: FsOp, path: &Path) -> AppError {
        let transient = self.is_transient(e).then_some(true);
        fs_error(e, op, &path.to_string_lossy(), transient)
    }

    /// Runs one blocking step with retries on transient errors.
    async fn with_retry<T, F>(
        &self,
        cancel: &CancellationToken,
        f: F,
    ) -> std::result::Result<T, Stop>
    where
        T: Send + 'static,
        F: Fn() -> io::Result<T> + Send + Sync + 'static,
    {
        let f = Arc::new(f);
        let mut attempt: u32 = 1;
        loop {
            if cancel.is_cancelled() {
                return Err(Stop::Signalled);
            }
            let step = Arc::clone(&f);
            match blocking::unblock(move || step()).await {
                Ok(value) => return Ok(value),
                Err(e) => {
                    if attempt >= self.retry.attempts || !self.is_transient(&e) {
                        return Err(Stop::Io(e));
                    }
                    let exponent = attempt.saturating_sub(1).min(31);
                    let wait = self
                        .retry
                        .base
                        .saturating_mul(2u32.saturating_pow(exponent))
                        .min(MAX_BACKOFF);
                    (self.delay)(wait, cancel.clone()).await;
                    attempt += 1;
                }
            }
        }
    }

    fn finish<T>(
        &self,
        scope: &CallScope,
        op: FsOp,
        path: &Path,
        r: std::result::Result<T, Stop>,
    ) -> Result<T> {
        match r {
            Ok(value) => Ok(value),
            Err(Stop::Signalled) => Err(scope.aborted().unwrap_or_else(AppError::cancelled)),
            Err(Stop::Io(e)) => Err(self.convert(&e, op, path)),
        }
    }

    /// One operation retried as a whole.
    async fn run<T, F>(&self, op: FsOp, path: &Path, opts: &CallOptions, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: Fn(&dyn FsOps) -> io::Result<T> + Send + Sync + 'static,
    {
        let scope = CallScope::new(opts, self.clock.as_ref(), None);
        if let Some(reason) = scope.aborted() {
            return Err(reason);
        }
        let ops = Arc::clone(&self.ops);
        let r = self
            .with_retry(scope.token(), move || f(ops.as_ref()))
            .await;
        self.finish(&scope, op, path, r)
    }

    /// Appends `data` to a file (created when missing) and syncs it before resolving. Not part
    /// of `FileSystemPort`: [`JsonFileDocumentStore`](crate::JsonFileDocumentStore) uses it for
    /// durable line logs.
    ///
    /// # Errors
    ///
    /// `NotFound` when the parent directory does not exist, `Io`, `Cancelled`, `Timeout`.
    pub async fn append_file(&self, path: &Path, data: &[u8], opts: &CallOptions) -> Result<()> {
        let scope = CallScope::new(opts, self.clock.as_ref(), None);
        if let Some(reason) = scope.aborted() {
            return Err(reason);
        }
        let native = self.native(path);
        let ops = Arc::clone(&self.ops);
        let open = self
            .with_retry(scope.token(), move || ops.open_append(&native))
            .await;
        let r = match open {
            Ok(mut file) => {
                let data = data.to_vec();
                blocking::unblock(move || {
                    file.write_all(&data)?;
                    file.sync_data()
                })
                .await
                .map_err(Stop::Io)
            }
            Err(stop) => Err(stop),
        };
        self.finish(&scope, FsOp::Append, path, r)
    }

    async fn write_atomic(
        &self,
        path: &Path,
        data: &[u8],
        private: bool,
        opts: &CallOptions,
    ) -> Result<()> {
        let scope = CallScope::new(opts, self.clock.as_ref(), None);
        if let Some(reason) = scope.aborted() {
            return Err(reason);
        }
        let target = self.native(path);
        let dir = target
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst) + 1;
        let tmp = dir.join(format!(".{name}.{}.{n}.tmp", std::process::id()));
        let r = self
            .write_steps(&scope, &target, &tmp, &dir, data, private)
            .await;
        if r.is_err() {
            let ops = Arc::clone(&self.ops);
            let tmp = tmp.clone();
            let _ = blocking::unblock(move || ops.remove_file(&tmp)).await;
        }
        self.finish(&scope, FsOp::Write, path, r)
    }

    async fn write_steps(
        &self,
        scope: &CallScope,
        target: &Path,
        tmp: &Path,
        dir: &Path,
        data: &[u8],
        private: bool,
    ) -> std::result::Result<(), Stop> {
        let mode = if private {
            PRIVATE_MODE
        } else {
            let ops = Arc::clone(&self.ops);
            let target = target.to_path_buf();
            let platform = self.platform;
            blocking::unblock(move || existing_mode(ops.as_ref(), &target, platform)).await
        };
        let file = {
            let ops = Arc::clone(&self.ops);
            let tmp = tmp.to_path_buf();
            self.with_retry(scope.token(), move || ops.create_new(&tmp, mode))
                .await?
        };
        {
            let ops = Arc::clone(&self.ops);
            let data = data.to_vec();
            let mut file = file;
            blocking::unblock(move || {
                let r = ops.write_data(&mut file, &data);
                drop(file);
                r
            })
            .await?;
        }
        if scope.token().is_cancelled() {
            return Err(Stop::Signalled);
        }
        {
            let ops = Arc::clone(&self.ops);
            let (tmp, target) = (tmp.to_path_buf(), target.to_path_buf());
            self.with_retry(scope.token(), move || ops.rename(&tmp, &target))
                .await?;
        }
        if self.platform != Platform::Win32 {
            let ops = Arc::clone(&self.ops);
            let dir = dir.to_path_buf();
            // Durability of the directory entry is best effort (some file systems refuse
            // fsync on directories); the data itself was already synced.
            let _ = blocking::unblock(move || ops.sync_dir(&dir)).await;
        }
        Ok(())
    }
}

/// The permission bits of a private file (`write_file_atomic_private`): the user only.
const PRIVATE_MODE: u32 = 0o600;

/// The permission bits a replacement file gets: the target's, or `0o666` (before umask).
fn existing_mode(ops: &dyn FsOps, target: &Path, platform: Platform) -> u32 {
    if platform == Platform::Win32 {
        return 0o666;
    }
    ops.stat(target).map_or(0o666, |s| s.mode & 0o7777)
}

impl FileSystemPort for OsFileSystem {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let scope = CallScope::new(opts, self.clock.as_ref(), None);
            if let Some(reason) = scope.aborted() {
                return Err(reason);
            }
            let native = self.native(path);
            let ops = Arc::clone(&self.ops);
            let read = self.with_retry(scope.token(), move || ops.read_file(&native));
            let cancelled = scope.token().cancelled();
            let r = futures_lite::future::or(read, async {
                let _ = cancelled.await;
                Err(Stop::Signalled)
            })
            .await;
            self.finish(&scope, FsOp::Read, path, r)
        })
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let bytes = self.read_file(path, opts).await?;
            let text = String::from_utf8_lossy(&bytes);
            Ok(text
                .strip_prefix('\u{feff}')
                .map_or_else(|| text.to_string(), str::to_owned))
        })
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.write_atomic(path, data, false, opts))
    }

    fn write_file_atomic_private<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.write_atomic(path, data, true, opts))
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        let native = self.native(path);
        let platform = self.platform;
        Box::pin(
            self.run(FsOp::Stat, path, opts, move |ops| match ops.stat(&native) {
                Ok(mut stat) => {
                    if platform == Platform::Win32 {
                        stat.mode = 0;
                        stat.ino = 0;
                    }
                    Ok(Some(stat))
                }
                Err(e) if is_not_found(errno_name(&e)) => Ok(None),
                Err(e) => Err(e),
            }),
        )
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        let native = self.native(path);
        Box::pin(self.run(FsOp::ReadDir, path, opts, move |ops| ops.read_dir(&native)))
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        let native = self.native(path);
        Box::pin(self.run(FsOp::Mkdir, path, opts, move |ops| {
            ops.create_dir_all(&native)
        }))
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let native = self.native(path);
        let recursive = remove.recursive;
        Box::pin(self.run(FsOp::Remove, path, opts, move |ops| {
            let is_dir = match ops.lstat_is_dir(&native) {
                Ok(is_dir) => is_dir,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
            };
            let r = match (recursive, is_dir) {
                (true, true) => ops.remove_dir_all(&native),
                (false, true) => ops.remove_dir(&native),
                (_, false) => ops.remove_file(&native),
            };
            match r {
                // `force`: a path that vanished meanwhile is gone, which is what was asked.
                Err(e) if recursive && e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        }))
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        let native = self.native(path);
        let platform = self.platform;
        // Only strip a prefix the caller did not write: a caller-supplied `\\?\` path stays
        // verbatim (std's `canonicalize` adds the prefix on Windows, Node's `realpath` did not).
        let caller_verbatim = path.to_str().is_some_and(is_verbatim);
        Box::pin(self.run(FsOp::Realpath, path, opts, move |ops| {
            let resolved = ops.canonicalize(&native)?;
            if platform != Platform::Win32 || caller_verbatim {
                return Ok(resolved);
            }
            Ok(resolved.to_str().map_or_else(
                || resolved.clone(),
                |s| PathBuf::from(from_native_path(s, platform)),
            ))
        }))
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let (native_from, native_to) = (self.native(from), self.native(to));
        Box::pin(self.run(FsOp::Rename, from, opts, move |ops| {
            ops.rename(&native_from, &native_to)
        }))
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            if opts.cancel.is_cancelled() {
                return false;
            }
            let native = self.native(path);
            let ops = Arc::clone(&self.ops);
            blocking::unblock(move || ops.exists(&native)).await
        })
    }
}

#[cfg(test)]
mod tests;

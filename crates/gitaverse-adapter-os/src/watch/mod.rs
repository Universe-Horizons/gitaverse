//! Two-level `FileWatcherPort` on `notify` (port of `watch/node-file-watcher.ts`, ADR-0005).

mod backend;
mod coalescer;
mod dir_set;
mod shallow_tree;
#[cfg(test)]
mod test_fake;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use gitaverse_kernel::TimerSource;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use gitaverse_ports::{
    FileWatcherPort, Platform, WatchCallback, WatchWorktreeOptions, WatcherBackend,
};

use crate::clock::SystemClock;
use crate::env::host_platform;
use crate::internal::errors::{FsOp, fs_error_named};
use crate::internal::ignore::IgnoreMatcher;
use crate::internal::{current_dispatch, lock, with_dispatch};

use backend::{DirEventKind, FsWatch, NotifyFsWatch, WatchError, event_path};
use coalescer::BatchCoalescer;
use dir_set::DirWatchSet;
use shallow_tree::{ShallowTree, ShallowTreeOptions};

/// Loose ref directories watched per git dir at most (one inotify watch each); beyond it every
/// batch is flagged `overflow`. Packed refs need none, so only pathological repositories hit it.
const MAX_REF_DIRS: usize = 4096;

/// The state directories of a sequenced operation in a git dir, watched while they exist.
const OP_STATE_DIRS: [&str; 3] = ["rebase-merge", "rebase-apply", "sequencer"];

/// Options of [`OsFileWatcher`].
#[derive(Clone)]
pub struct OsFileWatcherOptions {
    /// Coalescing window (default 50 ms).
    pub coalesce: Duration,
    /// Distinct paths per batch before it is flagged `overflow` (default 10 000).
    pub max_batch_paths: usize,
    /// Directories one watch may hold before it reports `overflow` instead: the Linux worktree
    /// backend (default 20 000) and, capped at 4096, the `refs/` tree of a git dir.
    pub max_watched_dirs: usize,
    /// Timers of the coalescing window (default: a [`SystemClock`]).
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl Default for OsFileWatcherOptions {
    fn default() -> Self {
        Self {
            coalesce: Duration::from_millis(50),
            max_batch_paths: 10_000,
            max_watched_dirs: 20_000,
            clock: None,
        }
    }
}

impl fmt::Debug for OsFileWatcherOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsFileWatcherOptions")
            .field("coalesce", &self.coalesce)
            .field("max_batch_paths", &self.max_batch_paths)
            .field("max_watched_dirs", &self.max_watched_dirs)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

fn backend_code(b: WatcherBackend) -> u8 {
    match b {
        WatcherBackend::Parcel => 0,
        WatcherBackend::Fs => 1,
        WatcherBackend::Polling => 2,
        WatcherBackend::None => 3,
    }
}

fn backend_of(code: u8) -> WatcherBackend {
    match code {
        0 => WatcherBackend::Parcel,
        1 => WatcherBackend::Fs,
        2 => WatcherBackend::Polling,
        _ => WatcherBackend::None,
    }
}

struct Shared {
    coalesce: Duration,
    max_batch_paths: usize,
    max_watched_dirs: usize,
    clock: Arc<dyn TimerSource>,
    platform: Platform,
    fs_watch: OnceLock<Arc<dyn FsWatch>>,
    backend: AtomicU8,
}

impl Shared {
    fn fs_watch(&self) -> Arc<dyn FsWatch> {
        Arc::clone(
            self.fs_watch
                .get_or_init(|| Arc::new(NotifyFsWatch::new()) as Arc<dyn FsWatch>),
        )
    }

    fn coalescer(&self, callback: WatchCallback) -> BatchCoalescer {
        BatchCoalescer::new(
            callback,
            Arc::clone(&self.clock),
            self.coalesce,
            self.max_batch_paths,
        )
    }

    fn degrade(&self, path: &Path, error: &WatchError) {
        let previous = self
            .backend
            .swap(backend_code(WatcherBackend::None), Ordering::SeqCst);
        if backend_of(previous) != WatcherBackend::None {
            tracing::warn!(
                path = %path.display(),
                errno = error.errno.unwrap_or("unknown"),
                error = %error,
                "file watching is degraded: the OS refused more watches (on Linux raise fs.inotify.max_user_watches)"
            );
        }
    }

    /// The error of a refused watch: `Io` with `reason: watchLimit` (after degrading) for
    /// resource limits, the file system mapping otherwise.
    fn failed(&self, path: &Path, error: &WatchError) -> AppError {
        if error.is_watch_limit() {
            self.degrade(path, error);
            return watch_limit_error(path, error);
        }
        fs_error_named(error.errno, FsOp::Watch, &path.to_string_lossy(), None).with_cause(error)
    }
}

fn watch_limit_error(path: &Path, cause: &WatchError) -> AppError {
    let p = path.to_string_lossy();
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.watch.limit",
            "The system limit for file watchers was reached while watching {path}; changes are picked up on refresh instead.",
        )
        .with_param("path", p.as_ref()),
    )
    .with_path(p.as_ref())
    .with_detail("reason", "watchLimit")
    .with_cause(cause)
}

fn not_found(path: &Path) -> AppError {
    fs_error_named(Some("ENOENT"), FsOp::Watch, &path.to_string_lossy(), None)
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| dir.join(e.file_name()))
                .collect()
        })
        .unwrap_or_default()
}

/// Every directory below `root` (inclusive), breadth first, at most `limit`; `true` when
/// truncated.
fn walk_dirs(root: &Path, limit: usize) -> (Vec<PathBuf>, bool) {
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if out.len() >= limit {
            return (out, true);
        }
        queue.extend(subdirectories(&dir));
        out.push(dir);
    }
    (out, false)
}

fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

/// Runs `f` on the `blocking` pool with the caller's `tracing` dispatcher.
async fn unblock<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let dispatch = current_dispatch();
    blocking::unblock(move || with_dispatch(&dispatch, f)).await
}

/// Watches git directories and worktrees.
///
/// Git dir ([`watch_git_dir`](FileWatcherPort::watch_git_dir)): shallow watches on the git
/// dir, the common dir, every directory under `refs/`, `worktrees/` and its children,
/// `reftable/`, and `rebase-merge/`, `rebase-apply/` and `sequencer/` of each git dir while they
/// exist; `objects/` and `logs/` are not watched. Directories created or removed later
/// are picked up by a rescan of that layout, which only directory events trigger (loose ref and
/// lock files come and go with every git write).
///
/// Worktree ([`watch_worktree`](FileWatcherPort::watch_worktree)): on macOS and Windows one
/// recursive watch (`FSEvents`, `ReadDirectoryChangesW`) with `.git` and the ignore list applied
/// to its events, reported as [`WatcherBackend::Parcel`]; on Linux one shallow inotify watch
/// per non-ignored directory, following directories as they appear (their entries are reported,
/// because files written before their watch existed raised no event), reported as
/// [`WatcherBackend::Fs`]. notify's recursive inotify mode is not used: it would also watch
/// ignored trees and exhaust `max_user_watches`.
///
/// Batches are coalesced per watch on the injected clock and flagged `overflow` when the OS
/// reports lost events or a batch exceeds `max_batch_paths`. When the OS refuses more watches
/// (`ENOSPC`, `EMFILE`), [`backend`](FileWatcherPort::backend) becomes
/// [`WatcherBackend::None`], a warning is logged and the call fails with `Io` and
/// `details.reason: "watchLimit"`; callers fall back to refresh on focus or interval.
///
/// Callbacks run on the watcher's threads (event dispatch, clock) and must not panic.
#[derive(Clone)]
pub struct OsFileWatcher {
    shared: Arc<Shared>,
}

impl fmt::Debug for OsFileWatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsFileWatcher")
            .field("backend", &self.backend())
            .field("platform", &self.shared.platform)
            .finish_non_exhaustive()
    }
}

impl Default for OsFileWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl OsFileWatcher {
    /// A watcher with the default options.
    pub fn new() -> Self {
        Self::with_options(OsFileWatcherOptions::default())
    }

    /// A watcher with `options`.
    pub fn with_options(options: OsFileWatcherOptions) -> Self {
        Self::with_seams(options, host_platform(), None)
    }

    /// The test seams: the platform whose rules apply and the directory-watch backend.
    pub(crate) fn with_seams(
        options: OsFileWatcherOptions,
        platform: Platform,
        fs_watch: Option<Arc<dyn FsWatch>>,
    ) -> Self {
        let backend = if platform == Platform::Linux {
            WatcherBackend::Fs
        } else {
            WatcherBackend::Parcel
        };
        let slot = OnceLock::new();
        if let Some(fs_watch) = fs_watch {
            let _ = slot.set(fs_watch);
        }
        Self {
            shared: Arc::new(Shared {
                coalesce: options.coalesce,
                max_batch_paths: options.max_batch_paths,
                max_watched_dirs: options.max_watched_dirs,
                clock: options
                    .clock
                    .unwrap_or_else(|| Arc::new(SystemClock::new())),
                platform,
                fs_watch: slot,
                backend: AtomicU8::new(backend_code(backend)),
            }),
        }
    }
}

/// The rescan state of one git-dir watch.
struct GitDirWatch {
    shared: Arc<Shared>,
    git_dir: PathBuf,
    common_dir: PathBuf,
    coalescer: BatchCoalescer,
    set: DirWatchSet,
    /// `refs/` holds more directories than may be watched: changes in the unwatched ones would
    /// be missed, so every batch says "everything may have changed" instead.
    refs_truncated: AtomicBool,
    /// (a rescan is wanted, a rescan is running).
    rescan: Mutex<(bool, bool)>,
}

impl GitDirWatch {
    fn new(
        shared: Arc<Shared>,
        git_dir: PathBuf,
        common_dir: PathBuf,
        coalescer: BatchCoalescer,
    ) -> Arc<Self> {
        let fs_watch = shared.fs_watch();
        Arc::new_cyclic(|weak: &Weak<Self>| {
            let (entry_weak, lost_weak, overflow_weak) = (weak.clone(), weak.clone(), weak.clone());
            let set = DirWatchSet::new(
                fs_watch,
                Box::new(move |set, dir, kind, name| {
                    if let Some(this) = entry_weak.upgrade() {
                        this.on_entry(set, dir, kind, name);
                    }
                }),
                Box::new(move |_set, dir, error| {
                    tracing::debug!(dir = %dir.display(), error = %error, "git dir watcher lost");
                    if let Some(this) = lost_weak.upgrade() {
                        this.schedule_rescan();
                    }
                }),
                Box::new(move || {
                    if let Some(this) = overflow_weak.upgrade() {
                        this.coalescer.mark_overflow();
                    }
                }),
            );
            Self {
                shared,
                git_dir,
                common_dir,
                coalescer,
                set,
                refs_truncated: AtomicBool::new(false),
                rescan: Mutex::new((false, false)),
            }
        })
    }

    fn on_entry(&self, set: &DirWatchSet, dir: &Path, kind: DirEventKind, name: Option<&Path>) {
        // A shallow watch on Windows also reports writes inside a child directory as a change
        // of that child: `objects/` and `logs/` are not watched, so their own events are dropped.
        if (dir == self.git_dir || dir == self.common_dir)
            && name.is_some_and(|n| n == Path::new("objects") || n == Path::new("logs"))
        {
            return;
        }
        let path = event_path(dir, name);
        if self.refs_truncated.load(Ordering::SeqCst) {
            self.coalescer.mark_overflow();
        } else {
            self.coalescer.add(path.clone());
        }
        if kind != DirEventKind::Rename {
            return;
        }
        // An entry appeared or vanished. The layout changes only when it is a directory (or
        // was a watched one); loose refs and `*.lock` files churn with every git write.
        if name.is_none() || set.has(&path) || (is_dir(&path) && !set.has(&path)) {
            self.schedule_rescan();
        }
    }

    /// The directories to watch now.
    fn targets(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = vec![self.git_dir.clone()];
        let push = |d: PathBuf, out: &mut Vec<PathBuf>| {
            if !out.contains(&d) {
                out.push(d);
            }
        };
        push(self.common_dir.clone(), &mut out);
        let refs = self.common_dir.join("refs");
        if is_dir(&refs) {
            let limit = MAX_REF_DIRS.min(self.shared.max_watched_dirs);
            let (dirs, truncated) = walk_dirs(&refs, limit);
            for d in dirs {
                push(d, &mut out);
            }
            let was = self.refs_truncated.swap(truncated, Ordering::SeqCst);
            if truncated && !was {
                tracing::warn!(
                    git_dir = %self.git_dir.display(),
                    limit,
                    "too many loose ref directories to watch; reporting overflow"
                );
            }
        }
        let mut git_dirs = vec![self.git_dir.clone(), self.common_dir.clone()];
        let worktrees = self.common_dir.join("worktrees");
        if is_dir(&worktrees) {
            push(worktrees.clone(), &mut out);
            for d in subdirectories(&worktrees) {
                push(d.clone(), &mut out);
                git_dirs.push(d);
            }
        }
        let reftable = self.common_dir.join("reftable");
        if is_dir(&reftable) {
            push(reftable, &mut out);
        }
        // A stopped rebase, cherry-pick or revert rewrites its state files in place
        // (`msgnum`, `done`, `todo`): only a watch inside the directory sees them.
        for git_dir in git_dirs {
            for name in OP_STATE_DIRS {
                let d = git_dir.join(name);
                if is_dir(&d) {
                    push(d, &mut out);
                }
            }
        }
        out
    }

    fn apply(&self, wanted: &[PathBuf]) -> std::result::Result<(), WatchError> {
        for d in self.set.dirs() {
            if !wanted.contains(&d) {
                self.set.remove(&d);
            }
        }
        // A directory that vanished since the walk is simply skipped (`add` returns false).
        for d in wanted {
            self.set.add(d, false)?;
        }
        Ok(())
    }

    fn schedule_rescan(&self) {
        {
            let mut state = lock(&self.rescan);
            state.0 = true;
            if state.1 {
                return;
            }
            state.1 = true;
        }
        loop {
            {
                let mut state = lock(&self.rescan);
                if !state.0 {
                    state.1 = false;
                    return;
                }
                state.0 = false;
            }
            let wanted = self.targets();
            if let Err(error) = self.apply(&wanted) {
                if error.is_watch_limit() {
                    self.shared.degrade(&self.git_dir, &error);
                } else {
                    tracing::warn!(
                        git_dir = %self.git_dir.display(),
                        error = %error,
                        "could not watch a git directory"
                    );
                }
                self.coalescer.mark_overflow();
                lock(&self.rescan).1 = false;
                return;
            }
        }
    }

    fn close(&self) {
        self.set.close();
        self.coalescer.dispose();
    }
}

fn once_release(f: impl FnOnce() + Send + 'static) -> Release {
    Release::new(f)
}

impl OsFileWatcher {
    async fn git_dir_watch(
        &self,
        git_dir: &Path,
        common_dir: &Path,
        callback: WatchCallback,
        opts: &CallOptions,
    ) -> Result<Release> {
        if let Some(reason) = opts.cancel.reason() {
            return Err(reason);
        }
        let shared = Arc::clone(&self.shared);
        let (git_dir, common_dir) = (git_dir.to_path_buf(), common_dir.to_path_buf());
        // The `Release` is built on the pool thread: when this future is dropped before the
        // start finishes, the task's output is dropped there, which closes the watches.
        let release = unblock(move || {
            for dir in [&git_dir, &common_dir] {
                if !is_dir(dir) {
                    return Err(not_found(dir));
                }
            }
            let coalescer = shared.coalescer(callback);
            let watch =
                GitDirWatch::new(Arc::clone(&shared), git_dir.clone(), common_dir, coalescer);
            let wanted = watch.targets();
            if let Err(error) = watch.apply(&wanted) {
                watch.close();
                return Err(shared.failed(&git_dir, &error));
            }
            if watch.refs_truncated.load(Ordering::SeqCst) {
                watch.coalescer.mark_overflow();
            }
            Ok(once_release(move || watch.close()))
        })
        .await?;
        if let Some(reason) = opts.cancel.reason() {
            release.release();
            return Err(reason);
        }
        Ok(release)
    }

    async fn worktree_watch(
        &self,
        root: &Path,
        options: &WatchWorktreeOptions,
        callback: WatchCallback,
        opts: &CallOptions,
    ) -> Result<Release> {
        if let Some(reason) = opts.cancel.reason() {
            return Err(reason);
        }
        let shared = Arc::clone(&self.shared);
        let root = root.to_path_buf();
        let mut ignore = vec![".git".to_owned()];
        ignore.extend(options.ignore.iter().cloned());
        let matcher = IgnoreMatcher::new(&ignore);
        let ignore_root = root.clone();
        let is_ignored = Arc::new(move |path: &Path| -> bool {
            let Ok(rel) = path.strip_prefix(&ignore_root) else {
                return false;
            };
            let rel = rel.to_string_lossy();
            !rel.is_empty() && matcher.ignores(&rel)
        });
        // As for git dirs, the `Release` is built on the pool thread so that dropping this
        // future mid-start closes the watches.
        let release = unblock(move || -> Result<Release> {
            if !is_dir(&root) {
                return Err(not_found(&root));
            }
            let coalescer = shared.coalescer(callback);
            let fs_watch = shared.fs_watch();
            if shared.platform == Platform::Linux {
                let (on_path, on_created, on_overflow, on_error) = (
                    coalescer.clone(),
                    coalescer.clone(),
                    coalescer.clone(),
                    coalescer.clone(),
                );
                let error_shared = Arc::clone(&shared);
                let error_root = root.clone();
                let ignored = Arc::clone(&is_ignored);
                let tree = ShallowTree::new(
                    fs_watch,
                    ShallowTreeOptions {
                        is_ignored: Box::new(move |p| ignored(p)),
                        max_dirs: shared.max_watched_dirs,
                        on_path: Box::new(move |p| on_path.add(p)),
                        on_dir_created: Box::new(move |d| on_created.add_created_dir(d)),
                        on_overflow: Box::new(move || on_overflow.mark_overflow()),
                        on_error: Box::new(move |path, error| {
                            if error.is_watch_limit() {
                                error_shared.degrade(&error_root, error);
                            } else {
                                tracing::warn!(
                                    path = %path.display(),
                                    error = %error,
                                    "could not watch a new directory"
                                );
                            }
                            on_error.mark_overflow();
                        }),
                    },
                );
                if let Err(error) = tree.add_tree(&root, false) {
                    tree.close();
                    coalescer.dispose();
                    return Err(shared.failed(&root, &error));
                }
                return Ok(once_release(move || {
                    tree.close();
                    coalescer.dispose();
                }));
            }
            let (on_entry, on_overflow) = (coalescer.clone(), coalescer.clone());
            let ignored = Arc::clone(&is_ignored);
            let set = DirWatchSet::new(
                fs_watch,
                Box::new(move |_set, dir, kind, name| {
                    let path = event_path(dir, name);
                    if ignored(&path) {
                        return;
                    }
                    if kind == DirEventKind::Rename && path != dir && is_dir(&path) {
                        on_entry.add_created_dir(path);
                    } else {
                        on_entry.add(path);
                    }
                }),
                Box::new(|_set, dir, error| {
                    tracing::debug!(dir = %dir.display(), error = %error, "worktree directory watcher lost");
                }),
                Box::new(move || on_overflow.mark_overflow()),
            );
            if let Err(error) = set.add(&root, true) {
                set.close();
                coalescer.dispose();
                return Err(shared.failed(&root, &error));
            }
            Ok(once_release(move || {
                set.close();
                coalescer.dispose();
            }))
        })
        .await?;
        if let Some(reason) = opts.cancel.reason() {
            release.release();
            return Err(reason);
        }
        Ok(release)
    }
}

impl FileWatcherPort for OsFileWatcher {
    fn watch_git_dir<'a>(
        &'a self,
        git_dir: &'a Path,
        common_dir: &'a Path,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        Box::pin(self.git_dir_watch(git_dir, common_dir, callback, opts))
    }

    fn watch_worktree<'a>(
        &'a self,
        root: &'a Path,
        watch: &'a WatchWorktreeOptions,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        Box::pin(self.worktree_watch(root, watch, callback, opts))
    }

    /// The worktree mechanism: [`WatcherBackend::Parcel`] (recursive, macOS and Windows) or
    /// [`WatcherBackend::Fs`] (per directory, Linux); [`WatcherBackend::None`] after the OS
    /// refused watches.
    fn backend(&self) -> WatcherBackend {
        backend_of(self.shared.backend.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests;

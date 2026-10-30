//! File watching port (architecture.md §8). Port of `packages/ports/src/os/file-watcher.ts`.

use std::path::{Path, PathBuf};

use gitaverse_kernel::{BoxFuture, CallOptions, Release, Result};
use serde::{Deserialize, Serialize};

/// Changed paths, coalesced by the adapter. Paths are native absolute paths; `overflow` means
/// events were dropped and the consumer must treat everything under the watched roots as
/// changed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchBatch {
    /// Changed paths.
    pub paths: Vec<PathBuf>,
    /// Events were dropped.
    pub overflow: bool,
    /// Directories that appeared in a worktree after its watch started (Rust addition): a
    /// consumer that skips ignored directories checks them, since a new `target/` or
    /// `node_modules/` is watched until the ignore list is given again. The adapter may keep
    /// only the first few of a batch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_dirs: Vec<PathBuf>,
}

/// Which mechanism the adapter uses; `None` watches nothing (callers fall back to polling
/// refresh). The names are the TypeScript ones; the Rust OS adapter (wave 3) maps its
/// recursive native watcher to `Parcel` and its per-directory watcher to `Fs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WatcherBackend {
    /// Recursive native watching (`@parcel/watcher` in TypeScript).
    Parcel,
    /// Per-directory OS watching (`fs.watch` in TypeScript).
    Fs,
    /// Periodic polling.
    Polling,
    /// No watching.
    None,
}

/// Receives watch batches. Callbacks run on the adapter's thread and must not panic.
pub type WatchCallback = Box<dyn Fn(WatchBatch) + Send + Sync>;

/// Options of [`FileWatcherPort::watch_worktree`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WatchWorktreeOptions {
    /// Glob patterns relative to the root (the `.git` directory is always ignored).
    pub ignore: Vec<String>,
}

/// Watches repository directories. Dropping (or releasing) the returned handle stops
/// delivery.
pub trait FileWatcherPort: Send + Sync {
    /// Watches a git directory and, when different, the common directory of a linked
    /// worktree.
    ///
    /// # Errors
    ///
    /// `NotFound` when a directory does not exist, `Io` when the OS refuses (e.g. inotify
    /// limits), `Cancelled` when `opts.cancel` was cancelled before the watch started.
    fn watch_git_dir<'a>(
        &'a self,
        git_dir: &'a Path,
        common_dir: &'a Path,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>>;

    /// Watches a worktree recursively.
    ///
    /// # Errors
    ///
    /// As [`watch_git_dir`](Self::watch_git_dir).
    fn watch_worktree<'a>(
        &'a self,
        root: &'a Path,
        watch: &'a WatchWorktreeOptions,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>>;

    /// The mechanism in use.
    fn backend(&self) -> WatcherBackend;
}

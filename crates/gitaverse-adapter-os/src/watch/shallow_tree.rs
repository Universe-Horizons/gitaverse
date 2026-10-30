//! A tree of shallow (non-recursive) directory watches that follows directories as they appear
//! (port of `watch/shallow-tree.ts`), used by the Linux worktree backend.
//!
//! Every directory is watched *before* it is listed, so nothing created in it can fall between
//! the listing and the watch: an entry is either in the listing or raises an event. Directories
//! that appear at runtime are adopted the same way, and their entries are reported as changed,
//! because files written into them before their watch existed raised no event.
//!
//! TypeScript walked asynchronously; here the walk is synchronous on the thread that asks for
//! it (the watcher's dispatch thread, or the `blocking` pool for the initial walk).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use super::backend::{DirEventKind, FsWatch, WatchError, event_path};
use super::dir_set::DirWatchSet;

/// Called when watching a directory that appeared at runtime failed.
pub(crate) type OnError = Box<dyn Fn(&Path, &WatchError) + Send + Sync>;

/// The callbacks and limits of a [`ShallowTree`].
pub(crate) struct ShallowTreeOptions {
    /// True for (absolute) paths that must be neither watched nor reported.
    pub(crate) is_ignored: Box<dyn Fn(&Path) -> bool + Send + Sync>,
    /// Directories watched at most; beyond it `on_overflow` is called instead.
    pub(crate) max_dirs: usize,
    /// A changed path: from an event, or an entry of a newly adopted directory.
    pub(crate) on_path: Box<dyn Fn(PathBuf) + Send + Sync>,
    /// A directory appeared at runtime and is about to be adopted (Rust addition: the consumer
    /// may find it ignored and restart without it).
    pub(crate) on_dir_created: Box<dyn Fn(PathBuf) + Send + Sync>,
    /// Some directories are not watched because of `max_dirs`, or the OS dropped events.
    pub(crate) on_overflow: Box<dyn Fn() + Send + Sync>,
    /// Watching a directory that appeared at runtime failed with this OS error.
    pub(crate) on_error: OnError,
}

struct Inner {
    opts: ShallowTreeOptions,
    set: DirWatchSet,
    closed: AtomicBool,
}

/// See the module documentation.
#[derive(Clone)]
pub(crate) struct ShallowTree {
    inner: Arc<Inner>,
}

impl ShallowTree {
    pub(crate) fn new(fs_watch: Arc<dyn FsWatch>, opts: ShallowTreeOptions) -> Self {
        let inner = Arc::new_cyclic(|weak: &Weak<Inner>| {
            let on_entry_weak = weak.clone();
            let overflow_weak = weak.clone();
            let set = DirWatchSet::new(
                fs_watch,
                Box::new(move |_set, dir, kind, name| {
                    if let Some(inner) = on_entry_weak.upgrade() {
                        ShallowTree { inner }.on_entry(dir, kind, name);
                    }
                }),
                Box::new(|_set, dir, error| {
                    tracing::debug!(dir = %dir.display(), error = %error, "directory watcher lost");
                }),
                Box::new(move || {
                    if let Some(inner) = overflow_weak.upgrade() {
                        (inner.opts.on_overflow)();
                    }
                }),
            );
            Inner {
                opts,
                set,
                closed: AtomicBool::new(false),
            }
        });
        Self { inner }
    }

    fn on_entry(&self, dir: &Path, kind: DirEventKind, name: Option<&Path>) {
        let path = event_path(dir, name);
        if (self.inner.opts.is_ignored)(&path) {
            return;
        }
        (self.inner.opts.on_path)(path.clone());
        if kind == DirEventKind::Rename && path != dir {
            self.entry_renamed(&path);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner.set.len()
    }

    #[cfg(test)]
    pub(crate) fn has(&self, dir: &Path) -> bool {
        self.inner.set.has(dir)
    }

    #[cfg(test)]
    pub(crate) fn dirs(&self) -> Vec<PathBuf> {
        self.inner.set.dirs()
    }

    /// Stops watching `dir` and every watched directory below it.
    pub(crate) fn remove_tree(&self, dir: &Path) {
        for d in self.inner.set.dirs() {
            if d.starts_with(dir) {
                self.inner.set.remove(&d);
            }
        }
    }

    /// Watches `root` and every non-ignored directory below it, breadth first, each one before
    /// it is listed. Already watched directories are left as they are (with their subtree).
    ///
    /// Returns the OS error of a refused watch (for example `ENOSPC`); directories that vanish
    /// meanwhile are skipped.
    ///
    /// With `report`, every entry found is reported (they are new, so their creation may have
    /// raised no event).
    pub(crate) fn add_tree(&self, root: &Path, report: bool) -> Result<(), WatchError> {
        let opts = &self.inner.opts;
        let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
        while let Some(dir) = queue.pop_front() {
            if self.inner.closed.load(Ordering::SeqCst) {
                return Ok(());
            }
            if self.inner.set.has(&dir) {
                continue;
            }
            if self.inner.set.len() >= opts.max_dirs {
                tracing::warn!(
                    dir = %dir.display(),
                    limit = opts.max_dirs,
                    "too many directories to watch; reporting overflow"
                );
                (opts.on_overflow)();
                return Ok(());
            }
            if !self.inner.set.add(&dir, false)? {
                continue;
            }
            // Vanished or not a directory (a file event): nothing below it to watch.
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = dir.join(entry.file_name());
                if (opts.is_ignored)(&path) {
                    continue;
                }
                if report {
                    (opts.on_path)(path.clone());
                }
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    queue.push_back(path);
                }
            }
        }
        Ok(())
    }

    /// Closes every watch and stops pending walks; idempotent.
    pub(crate) fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.set.close();
    }

    /// An entry appeared or vanished in a watched directory.
    fn entry_renamed(&self, path: &Path) {
        match std::fs::metadata(path) {
            Ok(meta) => {
                if !meta.is_dir() || self.inner.set.has(path) {
                    return;
                }
                (self.inner.opts.on_dir_created)(path.to_path_buf());
                if let Err(e) = self.add_tree(path, true) {
                    (self.inner.opts.on_error)(path, &e);
                }
            }
            // Gone: drop the watches of a removed or renamed directory.
            Err(_) => self.remove_tree(path),
        }
    }
}

#[cfg(test)]
#[path = "shallow_tree_tests.rs"]
mod tests;

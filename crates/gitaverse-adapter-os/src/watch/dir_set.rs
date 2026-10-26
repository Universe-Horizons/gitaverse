//! A set of directory watches that can be adjusted at runtime (port of `DirWatchSet` in
//! `watch/fs-watch.ts`): directories appear and disappear under `refs/` and in worktrees.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use super::backend::{DirEvent, DirEventKind, DirListener, DirWatchHandle, FsWatch, WatchError};
use crate::internal::lock;

/// An entry event of a watched directory: the set, the directory, the event type and the entry
/// name (`None`: the directory itself).
pub(crate) type OnEntry =
    Box<dyn Fn(&DirWatchSet, &Path, DirEventKind, Option<&Path>) + Send + Sync>;
/// A watch was lost (it is already removed from the set).
pub(crate) type OnLost = Box<dyn Fn(&DirWatchSet, &Path, &WatchError) + Send + Sync>;
/// The OS dropped events.
pub(crate) type OnOverflow = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    watchers: HashMap<PathBuf, Box<dyn DirWatchHandle>>,
    closed: bool,
}

struct Inner {
    fs_watch: Arc<dyn FsWatch>,
    on_entry: OnEntry,
    on_lost: OnLost,
    on_overflow: OnOverflow,
    state: Mutex<State>,
}

/// Watches keyed by directory. `add` returns the OS error so callers can detect resource
/// limits; a watch whose directory vanished is removed. The callbacks run on the watcher's
/// thread with no lock held, so they may add and remove watches.
#[derive(Clone)]
pub(crate) struct DirWatchSet {
    inner: Arc<Inner>,
}

impl DirWatchSet {
    pub(crate) fn new(
        fs_watch: Arc<dyn FsWatch>,
        on_entry: OnEntry,
        on_lost: OnLost,
        on_overflow: OnOverflow,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                fs_watch,
                on_entry,
                on_lost,
                on_overflow,
                state: Mutex::new(State::default()),
            }),
        }
    }

    pub(crate) fn len(&self) -> usize {
        lock(&self.inner.state).watchers.len()
    }

    pub(crate) fn has(&self, dir: &Path) -> bool {
        lock(&self.inner.state).watchers.contains_key(dir)
    }

    pub(crate) fn dirs(&self) -> Vec<PathBuf> {
        lock(&self.inner.state).watchers.keys().cloned().collect()
    }

    fn is_closed(&self) -> bool {
        lock(&self.inner.state).closed
    }

    fn listener(&self, dir: &Path) -> DirListener {
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let dir = dir.to_path_buf();
        Arc::new(move |event| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let set = DirWatchSet { inner };
            match event {
                DirEvent::Entry { kind, name } => {
                    if !set.is_closed() {
                        (set.inner.on_entry)(&set, &dir, kind, name.as_deref());
                    }
                }
                DirEvent::Overflow => {
                    if !set.is_closed() {
                        (set.inner.on_overflow)();
                    }
                }
                DirEvent::Lost(error) => {
                    set.remove(&dir);
                    if !set.is_closed() {
                        (set.inner.on_lost)(&set, &dir, &error);
                    }
                }
            }
        })
    }

    /// Watches `dir` (no-op when already watched or closed).
    ///
    /// Returns `Ok(false)` when the directory no longer exists, and the OS error otherwise.
    pub(crate) fn add(&self, dir: &Path, recursive: bool) -> Result<bool, WatchError> {
        {
            let state = lock(&self.inner.state);
            if state.closed || state.watchers.contains_key(dir) {
                return Ok(true);
            }
        }
        let handle = match self
            .inner
            .fs_watch
            .watch(dir, recursive, self.listener(dir))
        {
            Ok(handle) => handle,
            Err(e) if e.is_vanished() => return Ok(false),
            Err(e) => return Err(e),
        };
        let surplus = {
            let mut state = lock(&self.inner.state);
            if state.closed || state.watchers.contains_key(dir) {
                Some(handle)
            } else {
                state.watchers.insert(dir.to_path_buf(), handle);
                None
            }
        };
        if let Some(handle) = surplus {
            close_logged(dir, handle.as_ref());
        }
        Ok(true)
    }

    /// Stops watching `dir`.
    pub(crate) fn remove(&self, dir: &Path) {
        let handle = lock(&self.inner.state).watchers.remove(dir);
        if let Some(handle) = handle {
            close_logged(dir, handle.as_ref());
        }
    }

    /// Closes every watch; idempotent. Later `add` calls do nothing.
    pub(crate) fn close(&self) {
        let handles: Vec<(PathBuf, Box<dyn DirWatchHandle>)> = {
            let mut state = lock(&self.inner.state);
            state.closed = true;
            state.watchers.drain().collect()
        };
        for (dir, handle) in handles {
            close_logged(&dir, handle.as_ref());
        }
    }
}

fn close_logged(dir: &Path, handle: &dyn DirWatchHandle) {
    if let Err(error) = handle.close() {
        tracing::debug!(dir = %dir.display(), error = %error, "closing a directory watcher failed");
    }
}

#[cfg(test)]
#[path = "dir_set_tests.rs"]
mod tests;

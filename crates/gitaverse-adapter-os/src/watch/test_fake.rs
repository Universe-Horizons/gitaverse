//! A scriptable [`FsWatch`] for the watcher tests (the TS tests' `FakeFsWatch`): records the
//! watched directories, fires events, and fails on demand.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::backend::{DirEvent, DirEventKind, DirListener, DirWatchHandle, FsWatch, WatchError};
use crate::internal::lock;

struct Entry {
    dir: PathBuf,
    listener: DirListener,
    recursive: bool,
    closed: Arc<AtomicBool>,
}

type ThrowFor = Box<dyn Fn(&Path) -> Option<WatchError> + Send + Sync>;

/// See the module documentation.
#[derive(Default)]
pub(crate) struct FakeFsWatch {
    /// Every watch started, in order (a directory watched again appears again).
    watched: Mutex<Vec<Entry>>,
    throw_for: Mutex<Option<ThrowFor>>,
    /// Directories passed to `watch`, in call order.
    pub(crate) order: Mutex<Vec<PathBuf>>,
    /// Make `close` fail.
    pub(crate) fail_close: AtomicBool,
}

struct Handle {
    closed: Arc<AtomicBool>,
    fail: bool,
}

impl DirWatchHandle for Handle {
    fn close(&self) -> Result<(), WatchError> {
        self.closed.store(true, Ordering::SeqCst);
        if self.fail {
            return Err(WatchError::new(None, "close failed"));
        }
        Ok(())
    }
}

pub(crate) fn errno(code: &'static str) -> WatchError {
    WatchError::new(Some(code), format!("{code}: simulated"))
}

impl FakeFsWatch {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Makes `watch` fail for the directories `f` returns an error for.
    pub(crate) fn throw_for(
        &self,
        f: impl Fn(&Path) -> Option<WatchError> + Send + Sync + 'static,
    ) {
        *lock(&self.throw_for) = Some(Box::new(f));
    }

    pub(crate) fn stop_throwing(&self) {
        *lock(&self.throw_for) = None;
    }

    /// Directories with an open watch, in watch order.
    pub(crate) fn open(&self) -> Vec<PathBuf> {
        lock(&self.watched)
            .iter()
            .filter(|e| !e.closed.load(Ordering::SeqCst))
            .map(|e| e.dir.clone())
            .collect()
    }

    pub(crate) fn watched_count(&self) -> usize {
        lock(&self.watched).len()
    }

    /// Whether the latest watch of `dir` is recursive.
    pub(crate) fn recursive(&self, dir: &Path) -> Option<bool> {
        lock(&self.watched)
            .iter()
            .rev()
            .find(|e| e.dir == dir)
            .map(|e| e.recursive)
    }

    pub(crate) fn all_shallow(&self) -> bool {
        lock(&self.watched).iter().all(|e| !e.recursive)
    }

    fn listener_of(&self, dir: &Path) -> DirListener {
        let watched = lock(&self.watched);
        let entry = watched
            .iter()
            .rev()
            .find(|e| e.dir == dir && !e.closed.load(Ordering::SeqCst));
        match entry {
            Some(e) => Arc::clone(&e.listener),
            None => panic!("not watching {}", dir.display()),
        }
    }

    /// An event of `kind` for entry `name` of the watched `dir` (fails when it is not watched).
    pub(crate) fn fire(&self, dir: &Path, kind: DirEventKind, name: Option<&str>) {
        let listener = self.listener_of(dir);
        listener(DirEvent::Entry {
            kind,
            name: name.map(PathBuf::from),
        });
    }

    /// The watch of `dir` reports an error (TS `watcher.on('error')`).
    pub(crate) fn error(&self, dir: &Path, error: WatchError) {
        let listener = self.listener_of(dir);
        listener(DirEvent::Lost(error));
    }

    /// The OS dropped events.
    pub(crate) fn overflow(&self, dir: &Path) {
        let listener = self.listener_of(dir);
        listener(DirEvent::Overflow);
    }
}

impl FsWatch for FakeFsWatch {
    fn watch(
        &self,
        dir: &Path,
        recursive: bool,
        listener: DirListener,
    ) -> Result<Box<dyn DirWatchHandle>, WatchError> {
        lock(&self.order).push(dir.to_path_buf());
        if let Some(error) = lock(&self.throw_for).as_ref().and_then(|f| f(dir)) {
            return Err(error);
        }
        let closed = Arc::new(AtomicBool::new(false));
        lock(&self.watched).push(Entry {
            dir: dir.to_path_buf(),
            listener,
            recursive,
            closed: Arc::clone(&closed),
        });
        Ok(Box::new(Handle {
            closed,
            fail: self.fail_close.load(Ordering::SeqCst),
        }))
    }
}

//! The directory-watch seam (TS `FsWatchFn`, `fs.watch`) and its `notify` implementation.
//!
//! [`FsWatch::watch`] watches one directory, shallowly or recursively, and reports entry events
//! by name relative to it, like `fs.watch`. The live implementation is a hub over a single
//! `notify` watcher (one inotify instance, whose per-user limit is 128, for any number of
//! directories): notify calls back on its own thread, which only queues the event; a dispatch
//! thread routes it to the registered listeners, so listeners may add and remove watches (a
//! notify call made from notify's own thread would deadlock).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};

use notify::event::{AccessKind, AccessMode, EventKind, ModifyKind, RenameMode};
use notify::{RecursiveMode, Watcher as _};

use crate::internal::errors::errno_name;
use crate::internal::{current_dispatch, lock, with_dispatch};

/// The `fs.watch` event types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirEventKind {
    /// An entry appeared, vanished or was renamed.
    Rename,
    /// An entry's content or metadata changed.
    Change,
}

/// What a directory watch reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DirEvent {
    /// An entry changed; `name` is relative to the watched directory (several segments for a
    /// recursive watch), `None` for the directory itself.
    Entry {
        kind: DirEventKind,
        name: Option<PathBuf>,
    },
    /// Events were lost (the OS queue overflowed): everything may have changed.
    Overflow,
    /// The watch ended: its directory vanished or the OS reported an error.
    Lost(WatchError),
}

/// Receives the events of one watch.
pub(crate) type DirListener = Arc<dyn Fn(DirEvent) + Send + Sync>;

/// An OS watch error, named like libuv (`ENOSPC`), plus its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchError {
    pub(crate) errno: Option<&'static str>,
    pub(crate) message: String,
}

impl WatchError {
    pub(crate) fn new(errno: Option<&'static str>, message: impl Into<String>) -> Self {
        Self {
            errno,
            message: message.into(),
        }
    }

    /// The directory is gone or is not a directory.
    pub(crate) fn is_vanished(&self) -> bool {
        matches!(self.errno, Some("ENOENT" | "ENOTDIR"))
    }

    /// The OS ran out of watch resources (inotify limits, descriptors).
    pub(crate) fn is_watch_limit(&self) -> bool {
        if matches!(self.errno, Some("ENOSPC" | "EMFILE" | "ENFILE")) {
            return true;
        }
        let m = self.message.to_lowercase();
        [
            "no space left on device",
            "max_user_watches",
            "too many open files",
            "enospc",
        ]
        .iter()
        .any(|needle| m.contains(needle))
    }
}

impl fmt::Display for WatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.errno {
            Some(errno) => write!(f, "{errno}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for WatchError {}

impl From<&std::io::Error> for WatchError {
    fn from(e: &std::io::Error) -> Self {
        Self::new(errno_name(e), e.to_string())
    }
}

impl From<&notify::Error> for WatchError {
    fn from(e: &notify::Error) -> Self {
        match &e.kind {
            notify::ErrorKind::PathNotFound => Self::new(Some("ENOENT"), e.to_string()),
            notify::ErrorKind::MaxFilesWatch => Self::new(Some("ENOSPC"), e.to_string()),
            notify::ErrorKind::Io(io) => Self::new(errno_name(io), io.to_string()),
            _ => Self::new(None, e.to_string()),
        }
    }
}

/// The error of a failed `watch(dir)`. notify's Windows backend reports a missing directory as a
/// generic error without an errno, so the directory itself tells `ENOENT`/`ENOTDIR` apart.
fn watch_failed(dir: &Path, e: &notify::Error) -> WatchError {
    let mut error = WatchError::from(e);
    if error.errno.is_none() {
        error.errno = match std::fs::metadata(dir) {
            Err(io) if io.kind() == std::io::ErrorKind::NotFound => Some("ENOENT"),
            Ok(meta) if !meta.is_dir() => Some("ENOTDIR"),
            _ => None,
        };
    }
    error
}

/// One live watch; closing it stops its events.
pub(crate) trait DirWatchHandle: Send + Sync {
    fn close(&self) -> Result<(), WatchError>;
}

/// Starts directory watches (TS `FsWatchFn`).
pub(crate) trait FsWatch: Send + Sync {
    /// Watches `dir`. Fails like `fs.watch` (`ENOENT` for a missing directory, `ENOSPC` /
    /// `EMFILE` when the OS runs out of watches).
    fn watch(
        &self,
        dir: &Path,
        recursive: bool,
        listener: DirListener,
    ) -> Result<Box<dyn DirWatchHandle>, WatchError>;
}

/// The `fs.watch` event type of a notify event; `None` for events that change nothing (opening
/// or reading a file, which inotify also reports).
fn kind_of(kind: EventKind) -> Option<DirEventKind> {
    match kind {
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => {
            Some(DirEventKind::Rename)
        }
        EventKind::Access(AccessKind::Close(AccessMode::Write))
        | EventKind::Modify(_)
        | EventKind::Any
        | EventKind::Other => Some(DirEventKind::Change),
        EventKind::Access(_) => None,
    }
}

/// Whether the event means its path itself vanished (deleted or moved away).
fn is_gone(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From))
    )
}

struct Registration {
    dir: PathBuf,
    recursive: bool,
    listener: DirListener,
}

#[derive(Default)]
struct Registry {
    next_id: u64,
    regs: HashMap<u64, Registration>,
    /// Registered directory to the ids watching it.
    by_dir: HashMap<PathBuf, Vec<u64>>,
    /// Canonical form of a registered directory (when it differs) to the registered form:
    /// `FSEvents` reports canonical paths (`/private/var/...` for `/var/...`).
    canonical: HashMap<PathBuf, PathBuf>,
    /// OS watches: reference count and whether the watch is recursive.
    os_watches: HashMap<PathBuf, (usize, bool)>,
    /// Watched directories that have no notify watch of their own because a recursive one
    /// above them covers them ([`COVER_NESTED`]).
    covered: HashSet<PathBuf>,
    /// Notify watches kept after their last registration closed, because directories they
    /// cover are still watched ([`COVER_NESTED`]).
    lingering: HashSet<PathBuf>,
    /// The resolved form of every directory in `os_watches` or `lingering`
    /// ([`COVER_NESTED`]): coverage is decided on these, since an `FSEvents` stream does not
    /// follow symlinks inside its tree, so a directory reached through one is not covered.
    real: HashMap<PathBuf, PathBuf>,
}

/// macOS: every notify watch is recursive and a directory under one gets no watch of its own.
/// notify's `FSEvents` watcher stops and restarts its stream (from "now") on every `watch` and
/// `unwatch`, so each adopted or dropped directory (`rebase-merge/` appearing, a new refs
/// directory) would lose the events written meanwhile. `FSEvents` streams are recursive anyway
/// (notify's non-recursive mode filters a recursive stream), and [`route`] filters by
/// registration, so listeners see the same events. A restart still happens when a directory
/// outside every watch is added or its last watch goes (another repository, a repository's
/// worktree after its git dir); a change in that moment can go unreported until the next one.
const COVER_NESTED: bool = cfg!(target_os = "macos");

impl Registry {
    /// The resolved form of a watched directory (itself when it was never resolved).
    fn real_of<'a>(&'a self, dir: &'a Path) -> &'a Path {
        self.real.get(dir).map_or(dir, PathBuf::as_path)
    }

    /// Whether a notify watch (recursive, as every one is with [`COVER_NESTED`]) already
    /// covers `dir`, whose resolved form is `real`.
    fn covering_watch(&self, dir: &Path, real: &Path) -> bool {
        self.os_watches
            .keys()
            .chain(&self.lingering)
            .any(|w| w != dir && !self.covered.contains(w) && real.starts_with(self.real_of(w)))
    }

    /// Whether a watched directory other than `dir` lies under it (resolved, like
    /// [`Self::covering_watch`], so a directory covered across an alias keeps `dir` alive).
    fn covers_others(&self, dir: &Path) -> bool {
        let real = self.real_of(dir);
        self.os_watches
            .keys()
            .any(|other| other != dir && self.real_of(other).starts_with(real))
    }
}

struct HubInner {
    registry: Mutex<Registry>,
    /// Created by the first watch; `None` again never (dropping the hub drops it).
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    dispatch: tracing::Dispatch,
}

/// The live [`FsWatch`]: one notify watcher shared by every watch of an
/// [`OsFileWatcher`](super::OsFileWatcher).
#[derive(Clone)]
pub(crate) struct NotifyFsWatch {
    inner: Arc<HubInner>,
}

impl NotifyFsWatch {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(HubInner {
                registry: Mutex::new(Registry::default()),
                watcher: Mutex::new(None),
                dispatch: current_dispatch(),
            }),
        }
    }

    fn ensure_watcher(&self) -> Result<(), WatchError> {
        let mut slot = lock(&self.inner.watcher);
        if slot.is_some() {
            return Ok(());
        }
        let (tx, rx) = mpsc::channel::<notify::Result<notify::Event>>();
        let watcher = notify::recommended_watcher(move |event| {
            let _ = tx.send(event);
        })
        .map_err(|e| WatchError::from(&e))?;
        let weak = Arc::downgrade(&self.inner);
        let dispatch = self.inner.dispatch.clone();
        std::thread::Builder::new()
            .name("gitaverse-watch".into())
            .spawn(move || with_dispatch(&dispatch, || dispatch_loop(&rx, &weak)))
            .map_err(|e| WatchError::from(&e))?;
        *slot = Some(watcher);
        Ok(())
    }
}

fn dispatch_loop(rx: &mpsc::Receiver<notify::Result<notify::Event>>, hub: &Weak<HubInner>) {
    while let Ok(event) = rx.recv() {
        let Some(hub) = hub.upgrade() else {
            return;
        };
        let deliveries = route(&lock(&hub.registry), &event);
        drop(hub);
        for (listener, event) in deliveries {
            listener(event);
        }
    }
}

/// Translates a reported path to the registered form of its directory.
fn registered_form(registry: &Registry, path: &Path) -> PathBuf {
    for (canonical, registered) in &registry.canonical {
        if let Ok(rest) = path.strip_prefix(canonical) {
            return if rest.as_os_str().is_empty() {
                registered.clone()
            } else {
                registered.join(rest)
            };
        }
    }
    path.to_path_buf()
}

fn all_listeners(registry: &Registry, event: &DirEvent) -> Vec<(DirListener, DirEvent)> {
    registry
        .regs
        .values()
        .map(|r| (Arc::clone(&r.listener), event.clone()))
        .collect()
}

fn route(
    registry: &Registry,
    event: &notify::Result<notify::Event>,
) -> Vec<(DirListener, DirEvent)> {
    let event = match event {
        Ok(event) => event,
        Err(e) if e.paths.is_empty() => {
            tracing::debug!(error = %e, "file watcher reported an error");
            return all_listeners(registry, &DirEvent::Overflow);
        }
        Err(e) => {
            let error = WatchError::from(e);
            let mut out = Vec::new();
            for path in &e.paths {
                let path = registered_form(registry, path);
                for id in registry.by_dir.get(&path).into_iter().flatten() {
                    if let Some(reg) = registry.regs.get(id) {
                        out.push((Arc::clone(&reg.listener), DirEvent::Lost(error.clone())));
                    }
                }
            }
            if out.is_empty() {
                return all_listeners(registry, &DirEvent::Overflow);
            }
            return out;
        }
    };
    if event.need_rescan() {
        return all_listeners(registry, &DirEvent::Overflow);
    }
    let Some(kind) = kind_of(event.kind) else {
        return Vec::new();
    };
    let gone = is_gone(event.kind);
    let mut out = Vec::new();
    for raw in &event.paths {
        let path = registered_form(registry, raw);
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            for id in registry.by_dir.get(parent).into_iter().flatten() {
                if let Some(reg) = registry.regs.get(id).filter(|r| !r.recursive) {
                    out.push((
                        Arc::clone(&reg.listener),
                        DirEvent::Entry {
                            kind,
                            name: Some(PathBuf::from(name)),
                        },
                    ));
                }
            }
        }
        for reg in registry.regs.values().filter(|r| r.recursive) {
            if let Ok(rest) = path.strip_prefix(&reg.dir)
                && !rest.as_os_str().is_empty()
            {
                out.push((
                    Arc::clone(&reg.listener),
                    DirEvent::Entry {
                        kind,
                        name: Some(rest.to_path_buf()),
                    },
                ));
            }
        }
        if gone {
            for id in registry.by_dir.get(&path).into_iter().flatten() {
                if let Some(reg) = registry.regs.get(id) {
                    out.push((
                        Arc::clone(&reg.listener),
                        DirEvent::Lost(WatchError::new(Some("ENOENT"), "the directory vanished")),
                    ));
                }
            }
        }
    }
    out
}

struct HubHandle {
    hub: Weak<HubInner>,
    id: u64,
}

impl DirWatchHandle for HubHandle {
    fn close(&self) -> Result<(), WatchError> {
        let Some(hub) = self.hub.upgrade() else {
            return Ok(());
        };
        let mut registry = lock(&hub.registry);
        let Some(reg) = registry.regs.remove(&self.id) else {
            return Ok(());
        };
        if let Some(ids) = registry.by_dir.get_mut(&reg.dir) {
            ids.retain(|id| *id != self.id);
            if ids.is_empty() {
                registry.by_dir.remove(&reg.dir);
                registry
                    .canonical
                    .retain(|_, registered| *registered != reg.dir);
            }
        }
        let last = match registry.os_watches.get_mut(&reg.dir) {
            Some((count, _)) if *count > 1 => {
                *count -= 1;
                false
            }
            Some(_) => {
                registry.os_watches.remove(&reg.dir);
                true
            }
            None => false,
        };
        let mut unwatch = Vec::new();
        if last && COVER_NESTED {
            if registry.covered.remove(&reg.dir) {
                // It never had a notify watch.
            } else if registry.covers_others(&reg.dir) {
                registry.lingering.insert(reg.dir.clone());
            } else {
                unwatch.push(reg.dir.clone());
            }
            // Lingering watches whose last covered directory just went.
            let idle: Vec<PathBuf> = registry
                .lingering
                .iter()
                .filter(|l| !registry.covers_others(l))
                .cloned()
                .collect();
            for l in idle {
                registry.lingering.remove(&l);
                registry.real.remove(&l);
                unwatch.push(l);
            }
            if !registry.lingering.contains(&reg.dir) {
                registry.real.remove(&reg.dir);
            }
        } else if last {
            unwatch.push(reg.dir.clone());
        }
        if let Some(watcher) = lock(&hub.watcher).as_mut() {
            for dir in &unwatch {
                match watcher.unwatch(dir) {
                    // Gone with its directory (inotify drops the watch itself).
                    Ok(())
                    | Err(notify::Error {
                        kind: notify::ErrorKind::WatchNotFound,
                        ..
                    }) => {}
                    Err(e) => return Err(WatchError::from(&e)),
                }
            }
        }
        drop(registry);
        drop(reg);
        Ok(())
    }
}

impl FsWatch for NotifyFsWatch {
    fn watch(
        &self,
        dir: &Path,
        recursive: bool,
        listener: DirListener,
    ) -> Result<Box<dyn DirWatchHandle>, WatchError> {
        self.ensure_watcher()?;
        let mut registry = lock(&self.inner.registry);
        let existing = registry.os_watches.get(dir).copied();
        if COVER_NESTED && existing.is_none() && !dir.is_dir() {
            // A covered directory never reaches notify: fail as its watch would have.
            return Err(watch_failed(dir, &notify::Error::path_not_found()));
        }
        let real = if COVER_NESTED && existing.is_none() && !registry.lingering.contains(dir) {
            Some(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
        } else {
            None
        };
        let needs_os_watch = if COVER_NESTED {
            // A lingering watch comes back into use; a covered directory needs none.
            existing.is_none() && !registry.lingering.remove(dir) && {
                let real = real.as_deref().unwrap_or(dir);
                let covered = registry.covering_watch(dir, real);
                if covered {
                    registry.covered.insert(dir.to_path_buf());
                }
                !covered
            }
        } else {
            match existing {
                None => true,
                Some((_, was_recursive)) => recursive && !was_recursive,
            }
        };
        if needs_os_watch {
            let mut slot = lock(&self.inner.watcher);
            if let Some(watcher) = slot.as_mut() {
                if existing.is_some() {
                    let _ = watcher.unwatch(dir);
                }
                let mode = if recursive || COVER_NESTED {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                if let Err(e) = watcher.watch(dir, mode) {
                    if existing.is_some() {
                        // Keep the shallow watch the other registrations rely on.
                        let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
                    }
                    return Err(watch_failed(dir, &e));
                }
            }
        }
        let count = existing.map_or(0, |(count, _)| count) + 1;
        let is_recursive = recursive || COVER_NESTED || existing.is_some_and(|(_, r)| r);
        registry
            .os_watches
            .insert(dir.to_path_buf(), (count, is_recursive));
        if let Some(real) = real {
            registry.real.insert(dir.to_path_buf(), real);
        }
        if let Ok(canonical) = std::fs::canonicalize(dir)
            && canonical != dir
        {
            registry.canonical.insert(canonical, dir.to_path_buf());
        }
        let id = registry.next_id;
        registry.next_id += 1;
        registry.regs.insert(
            id,
            Registration {
                dir: dir.to_path_buf(),
                recursive,
                listener,
            },
        );
        registry
            .by_dir
            .entry(dir.to_path_buf())
            .or_default()
            .push(id);
        Ok(Box::new(HubHandle {
            hub: Arc::downgrade(&self.inner),
            id,
        }))
    }
}

/// `join` that tolerates a missing name (the event concerns the directory itself).
pub(crate) fn event_path(dir: &Path, name: Option<&Path>) -> PathBuf {
    match name {
        Some(name) if !name.as_os_str().is_empty() => dir.join(name),
        _ => dir.to_path_buf(),
    }
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;

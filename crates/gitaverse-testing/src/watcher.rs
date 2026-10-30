//! [`FileWatcherPort`] whose events a test emits by hand (port of
//! `watcher/fake-file-watcher.ts`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Release, Result};
use gitaverse_ports::{
    FileWatcherPort, WatchBatch, WatchCallback, WatchWorktreeOptions, WatcherBackend,
};

use crate::fault::ErrorLike;
use crate::internal::lock;

/// Which kind of watch a [`FakeWatch`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WatchKind {
    /// `watch_git_dir`.
    GitDir,
    /// `watch_worktree`.
    Worktree,
}

/// One active (or released) watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeWatch {
    /// The kind.
    pub kind: WatchKind,
    /// `git_dir` (and a distinct `common_dir`) or the worktree root.
    pub roots: Vec<PathBuf>,
    /// Ignore globs of a worktree watch.
    pub ignore: Vec<String>,
    /// Not released yet.
    pub active: bool,
}

struct WatchState {
    kind: WatchKind,
    roots: Vec<PathBuf>,
    ignore: Vec<String>,
    callback: WatchCallback,
    active: AtomicBool,
}

#[derive(Default)]
struct State {
    watches: Vec<Arc<WatchState>>,
    /// Queued failures; `None` targets either kind.
    failures: Vec<(Option<WatchKind>, AppError)>,
}

/// Records watches and delivers batches synchronously to every active watch of a kind. Paths
/// are passed through as given (tests use native absolute paths, like the real adapter).
/// Callbacks run with no lock held, so they may release their own watch or start another.
pub struct FakeFileWatcher {
    backend: WatcherBackend,
    state: Mutex<State>,
}

impl Default for FakeFileWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FakeFileWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeFileWatcher")
            .field("backend", &self.backend)
            .field("active", &self.active())
            .finish_non_exhaustive()
    }
}

impl FakeFileWatcher {
    /// A watcher reporting [`WatcherBackend::Fs`].
    pub fn new() -> Self {
        Self::with_backend(WatcherBackend::Fs)
    }

    /// A watcher reporting `backend`.
    pub fn with_backend(backend: WatcherBackend) -> Self {
        Self {
            backend,
            state: Mutex::default(),
        }
    }

    /// Number of watches not released yet.
    pub fn active(&self) -> usize {
        lock(&self.state)
            .watches
            .iter()
            .filter(|w| w.active.load(Ordering::SeqCst))
            .count()
    }

    /// Every watch ever started, in order.
    pub fn watches(&self) -> Vec<FakeWatch> {
        lock(&self.state)
            .watches
            .iter()
            .map(|w| FakeWatch {
                kind: w.kind,
                roots: w.roots.clone(),
                ignore: w.ignore.clone(),
                active: w.active.load(Ordering::SeqCst),
            })
            .collect()
    }

    /// Makes the next watch call (of `kind`, or of either kind for `None`) fail with `error`.
    pub fn fail_next(&self, error: impl Into<ErrorLike>, kind: Option<WatchKind>) {
        let error = error.into().into_error("watcher");
        lock(&self.state).failures.push((kind, error));
    }

    /// Delivers a batch to every active git-dir watch.
    pub fn emit_git_dir<P: AsRef<Path>>(&self, paths: &[P], overflow: bool) {
        self.emit(WatchKind::GitDir, paths, overflow);
    }

    /// Delivers a batch to every active worktree watch.
    pub fn emit_worktree<P: AsRef<Path>>(&self, paths: &[P], overflow: bool) {
        self.emit(WatchKind::Worktree, paths, overflow);
    }

    /// Delivers a worktree batch reporting `created` as directories that appeared (and as
    /// changed paths, as the real adapter does).
    pub fn emit_worktree_created<P: AsRef<Path>>(&self, created: &[P]) {
        let created: Vec<PathBuf> = created.iter().map(|p| p.as_ref().to_path_buf()).collect();
        self.deliver(
            WatchKind::Worktree,
            &WatchBatch {
                paths: created.clone(),
                overflow: false,
                created_dirs: created,
            },
        );
    }

    fn emit<P: AsRef<Path>>(&self, kind: WatchKind, paths: &[P], overflow: bool) {
        let batch = WatchBatch {
            paths: paths.iter().map(|p| p.as_ref().to_path_buf()).collect(),
            overflow,
            created_dirs: Vec::new(),
        };
        self.deliver(kind, &batch);
    }

    fn deliver(&self, kind: WatchKind, batch: &WatchBatch) {
        let targets: Vec<Arc<WatchState>> = lock(&self.state).watches.clone();
        for w in targets {
            if w.kind == kind && w.active.load(Ordering::SeqCst) {
                (w.callback)(batch.clone());
            }
        }
    }

    fn start(
        &self,
        kind: WatchKind,
        roots: Vec<PathBuf>,
        ignore: Vec<String>,
        callback: WatchCallback,
        opts: &CallOptions,
    ) -> Result<Release> {
        opts.cancel.check()?;
        let mut state = lock(&self.state);
        if let Some(i) = state
            .failures
            .iter()
            .position(|(k, _)| k.is_none_or(|k| k == kind))
        {
            let (_, error) = state.failures.remove(i);
            return Err(error);
        }
        let watch = Arc::new(WatchState {
            kind,
            roots,
            ignore,
            callback,
            active: AtomicBool::new(true),
        });
        state.watches.push(Arc::clone(&watch));
        Ok(Release::new(move || {
            watch.active.store(false, Ordering::SeqCst);
        }))
    }
}

impl FileWatcherPort for FakeFileWatcher {
    fn watch_git_dir<'a>(
        &'a self,
        git_dir: &'a Path,
        common_dir: &'a Path,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        let roots = if git_dir == common_dir {
            vec![git_dir.to_path_buf()]
        } else {
            vec![git_dir.to_path_buf(), common_dir.to_path_buf()]
        };
        let result = self.start(WatchKind::GitDir, roots, Vec::new(), callback, opts);
        Box::pin(std::future::ready(result))
    }

    fn watch_worktree<'a>(
        &'a self,
        root: &'a Path,
        watch: &'a WatchWorktreeOptions,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        let result = self.start(
            WatchKind::Worktree,
            vec![root.to_path_buf()],
            watch.ignore.clone(),
            callback,
            opts,
        );
        Box::pin(std::future::ready(result))
    }

    fn backend(&self) -> WatcherBackend {
        self.backend
    }
}

#[cfg(test)]
mod tests {
    //! Port of `watcher/fake-file-watcher.test.ts`.

    use gitaverse_kernel::{CancellationToken, ErrorCode};
    use smol::block_on;

    use super::*;

    type Seen = Arc<Mutex<Vec<WatchBatch>>>;

    fn recorder(seen: &Seen) -> WatchCallback {
        let seen = Arc::clone(seen);
        Box::new(move |b| seen.lock().unwrap().push(b))
    }

    fn o() -> CallOptions {
        CallOptions::default()
    }

    fn noop() -> WatchCallback {
        Box::new(|_| {})
    }

    fn worktree(
        w: &FakeFileWatcher,
        root: &str,
        ignore: &[&str],
        cb: WatchCallback,
    ) -> Result<Release> {
        let opts = WatchWorktreeOptions {
            ignore: ignore.iter().map(|s| (*s).to_owned()).collect(),
        };
        block_on(w.watch_worktree(Path::new(root), &opts, cb, &o()))
    }

    fn git_dir(w: &FakeFileWatcher, dir: &str, common: &str, cb: WatchCallback) -> Result<Release> {
        block_on(w.watch_git_dir(Path::new(dir), Path::new(common), cb, &o()))
    }

    fn batch(paths: &[&str], overflow: bool) -> WatchBatch {
        WatchBatch {
            paths: paths.iter().map(PathBuf::from).collect(),
            overflow,
            created_dirs: Vec::new(),
        }
    }

    #[test]
    fn reports_the_backend_default_fs() {
        assert_eq!(FakeFileWatcher::new().backend(), WatcherBackend::Fs);
        assert_eq!(
            FakeFileWatcher::with_backend(WatcherBackend::None).backend(),
            WatcherBackend::None
        );
    }

    #[test]
    fn delivers_git_dir_batches_only_to_git_dir_watches_synchronously() {
        let w = FakeFileWatcher::new();
        let git: Seen = Arc::default();
        let wt: Seen = Arc::default();
        let _g = git_dir(&w, "/r/.git", "/r/.git", recorder(&git)).unwrap();
        let _t = worktree(&w, "/r", &["node_modules/**"], recorder(&wt)).unwrap();
        w.emit_git_dir(&["/r/.git/HEAD", "/r/.git/index"], false);
        assert_eq!(
            *git.lock().unwrap(),
            [batch(&["/r/.git/HEAD", "/r/.git/index"], false)]
        );
        assert!(wt.lock().unwrap().is_empty());
        w.emit_worktree::<&str>(&[], true);
        assert_eq!(*wt.lock().unwrap(), [batch(&[], true)]);
        assert_eq!(w.active(), 2);
    }

    #[test]
    fn records_roots_with_a_distinct_common_dir_and_ignore_globs() {
        let w = FakeFileWatcher::new();
        let _a = git_dir(&w, "/r/.git/worktrees/wt", "/r/.git", noop()).unwrap();
        let _b = git_dir(&w, "/s/.git", "/s/.git", noop()).unwrap();
        let _c = worktree(&w, "C:\\My Repo", &["dist"], noop()).unwrap();
        assert_eq!(
            w.watches(),
            [
                FakeWatch {
                    kind: WatchKind::GitDir,
                    roots: vec!["/r/.git/worktrees/wt".into(), "/r/.git".into()],
                    ignore: vec![],
                    active: true
                },
                FakeWatch {
                    kind: WatchKind::GitDir,
                    roots: vec!["/s/.git".into()],
                    ignore: vec![],
                    active: true
                },
                FakeWatch {
                    kind: WatchKind::Worktree,
                    roots: vec!["C:\\My Repo".into()],
                    ignore: vec!["dist".to_owned()],
                    active: true
                },
            ]
        );
    }

    #[test]
    fn release_stops_delivery_is_idempotent_and_updates_active() {
        let w = FakeFileWatcher::new();
        let seen: Seen = Arc::default();
        let r = git_dir(&w, "/g", "/g", recorder(&seen)).unwrap();
        r.release();
        w.emit_git_dir(&["/g/HEAD"], false);
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(w.active(), 0);
        assert!(!w.watches()[0].active);
    }

    #[test]
    #[expect(
        clippy::many_single_char_names,
        reason = "short clones of the shared handles moved into the callback"
    )]
    fn a_callback_may_release_its_own_watch_or_start_another_during_delivery() {
        let w = Arc::new(FakeFileWatcher::new());
        let seen: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let own: Arc<Mutex<Option<Release>>> = Arc::default();
        let late: Arc<Mutex<Vec<Release>>> = Arc::default();
        let (s, h, w2, l) = (
            Arc::clone(&seen),
            Arc::clone(&own),
            Arc::clone(&w),
            Arc::clone(&late),
        );
        let r = git_dir(
            &w,
            "/g",
            "/g",
            Box::new(move |_| {
                s.lock().unwrap().push("first");
                let mine = h.lock().unwrap().take();
                drop(mine);
                let s2 = Arc::clone(&s);
                let started = git_dir(
                    &w2,
                    "/g",
                    "/g",
                    Box::new(move |_| s2.lock().unwrap().push("late")),
                )
                .unwrap();
                l.lock().unwrap().push(started);
            }),
        )
        .unwrap();
        *own.lock().unwrap() = Some(r);
        w.emit_git_dir(&["/g/x"], false);
        assert_eq!(*seen.lock().unwrap(), ["first"]);
        w.emit_git_dir(&["/g/y"], false);
        assert_eq!(*seen.lock().unwrap(), ["first", "late"]);
    }

    #[test]
    fn copies_the_path_list_given_to_emit() {
        let w = FakeFileWatcher::new();
        let got: Seen = Arc::default();
        let _r = worktree(&w, "/r", &[], recorder(&got)).unwrap();
        let mut paths = vec!["/r/a"];
        w.emit_worktree(&paths, false);
        paths.push("/r/b");
        assert_eq!(got.lock().unwrap()[0].paths, [PathBuf::from("/r/a")]);
    }

    #[test]
    fn fail_next_fails_the_next_matching_watch_call() {
        let w = FakeFileWatcher::new();
        w.fail_next(ErrorCode::Io, Some(WatchKind::Worktree));
        w.fail_next(ErrorCode::NotFound, None);
        assert_eq!(
            git_dir(&w, "/g", "/g", noop()).unwrap_err().code(),
            ErrorCode::NotFound
        );
        assert_eq!(
            worktree(&w, "/r", &[], noop()).unwrap_err().code(),
            ErrorCode::Io
        );
        let _ok = worktree(&w, "/r", &[], noop()).unwrap();
        assert_eq!(w.active(), 1);
    }

    #[test]
    fn an_aborted_signal_is_cancelled_and_starts_nothing() {
        let w = FakeFileWatcher::new();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let opts = CallOptions::with_cancel(cancel);
        let r = block_on(w.watch_git_dir(Path::new("/g"), Path::new("/g"), noop(), &opts));
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert!(w.watches().is_empty());
    }

    #[test]
    fn emitting_with_no_watch_is_a_no_op() {
        let w = FakeFileWatcher::new();
        w.emit_git_dir(&["/x"], false);
        w.emit_worktree(&["/x"], true);
    }
}

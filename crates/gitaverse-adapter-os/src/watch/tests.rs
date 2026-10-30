//! Port of the `NodeFileWatcher with injected backends` and `parcel on Linux` cases of
//! `watch/node-file-watcher.test.ts`, on the scripted `FsWatch` fake and a `FakeClock`.
//!
//! The parcel backend does not exist in Rust (ADR-0005): macOS and Windows get one recursive
//! notify watch (reported as `Parcel`), Linux the shallow tree (reported as `Fs`). The parcel
//! cases are ported to the backend that now owns the behaviour; `PARITY.md` maps them.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{
    FileWatcherPort, Platform, WatchBatch, WatchWorktreeOptions, WatcherBackend,
};
use gitaverse_testing::FakeClock;

use super::OsFileWatcher;
use super::OsFileWatcherOptions;
use super::backend::{DirEventKind, FsWatch};
use super::test_fake::{FakeFsWatch, errno};
use crate::internal::lock;

type Batches = Arc<Mutex<Vec<WatchBatch>>>;

fn recorder() -> (gitaverse_ports::WatchCallback, Batches) {
    let batches: Batches = Arc::default();
    let sink = Arc::clone(&batches);
    (Box::new(move |b| lock(&sink).push(b)), batches)
}

struct Setup {
    clock: Arc<FakeClock>,
    fake: Arc<FakeFsWatch>,
}

fn watcher(
    platform: Platform,
    f: impl FnOnce(&mut OsFileWatcherOptions),
) -> (OsFileWatcher, Setup) {
    let clock = Arc::new(FakeClock::new());
    let fake = FakeFsWatch::new();
    let mut options = OsFileWatcherOptions {
        clock: Some(clock.clone()),
        ..OsFileWatcherOptions::default()
    };
    f(&mut options);
    let w = OsFileWatcher::with_seams(options, platform, Some(fake.clone() as Arc<dyn FsWatch>));
    (w, Setup { clock, fake })
}

/// Paths delivered so far, flushing the coalescing window first.
fn delivered(clock: &FakeClock, batches: &Batches) -> Vec<PathBuf> {
    clock.advance_ms(1000);
    lock(batches).iter().flat_map(|b| b.paths.clone()).collect()
}

fn rel(root: &Path, dirs: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = dirs
        .iter()
        .map(|d| {
            d.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .map(|s| if s.is_empty() { s } else { format!("/{s}") })
        .collect();
    out.sort();
    out
}

fn git_layout(root: &Path) -> PathBuf {
    let git_dir = root.join("repo").join(".git");
    for d in [
        "refs/heads/feature",
        "refs/tags",
        "refs/remotes/origin",
        "logs/refs",
        "objects/ab",
        "worktrees/wt1",
        "reftable",
    ] {
        std::fs::create_dir_all(git_dir.join(d)).unwrap();
    }
    git_dir
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn noop() -> gitaverse_ports::WatchCallback {
    Box::new(|_| {})
}

fn watch_git(
    w: &OsFileWatcher,
    git_dir: &Path,
    common: &Path,
    cb: gitaverse_ports::WatchCallback,
) -> gitaverse_kernel::Result<gitaverse_kernel::Release> {
    block_on(w.watch_git_dir(git_dir, common, cb, &o()))
}

fn watch_tree(
    w: &OsFileWatcher,
    root: &Path,
    ignore: &[&str],
    cb: gitaverse_ports::WatchCallback,
) -> gitaverse_kernel::Result<gitaverse_kernel::Release> {
    let options = WatchWorktreeOptions {
        ignore: ignore.iter().map(|s| (*s).to_owned()).collect(),
    };
    block_on(w.watch_worktree(root, &options, cb, &o()))
}

#[test]
fn watches_the_git_dir_shallowly_refs_subtree_worktrees_reftable_not_logs_or_objects() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let (w, s) = watcher(Platform::Linux, |_| {});
    let release = watch_git(&w, &git_dir, &git_dir, noop()).unwrap();
    assert_eq!(
        rel(&git_dir, &s.fake.open()),
        [
            "",
            "/refs",
            "/refs/heads",
            "/refs/heads/feature",
            "/refs/remotes",
            "/refs/remotes/origin",
            "/refs/tags",
            "/reftable",
            "/worktrees",
            "/worktrees/wt1",
        ]
    );
    assert!(s.fake.all_shallow());
    drop(release);
    assert!(s.fake.open().is_empty());
}

#[test]
fn coalesces_events_and_picks_up_directories_created_later() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let (w, s) = watcher(Platform::Linux, |o| o.coalesce = Duration::from_millis(20));
    let (cb, batches) = recorder();
    let _release = watch_git(&w, &git_dir, &git_dir, cb).unwrap();
    s.fake.fire(&git_dir, DirEventKind::Change, Some("index"));
    s.fake.fire(&git_dir, DirEventKind::Change, Some("index"));
    let heads = git_dir.join("refs").join("heads");
    s.fake.fire(&heads, DirEventKind::Change, Some("main"));
    s.clock.advance_ms(20);
    assert_eq!(
        *lock(&batches),
        [WatchBatch {
            paths: vec![git_dir.join("index"), heads.join("main")],
            overflow: false,
            created_dirs: Vec::new(),
        }]
    );
    std::fs::create_dir(heads.join("topic")).unwrap();
    s.fake.fire(&heads, DirEventKind::Rename, Some("topic"));
    assert!(s.fake.open().contains(&heads.join("topic")));
}

#[test]
fn rescans_the_layout_for_directory_events_only_not_for_loose_ref_or_lock_file_churn() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let (w, s) = watcher(Platform::Linux, |_| {});
    let _release = watch_git(&w, &git_dir, &git_dir, noop()).unwrap();
    let heads = git_dir.join("refs").join("heads");
    let silent = heads.join("silent");
    std::fs::create_dir(&silent).unwrap();
    // What every git write produces: lock files and loose refs appearing and vanishing.
    s.fake
        .fire(&git_dir, DirEventKind::Rename, Some("index.lock"));
    s.fake.fire(&heads, DirEventKind::Rename, Some("main.lock"));
    s.fake.fire(&heads, DirEventKind::Rename, Some("main"));
    assert!(!s.fake.open().contains(&silent));
    // A directory event (its own name) is what picks the new directory up.
    s.fake.fire(&heads, DirEventKind::Rename, Some("silent"));
    assert!(s.fake.open().contains(&silent));
    // A watcher that is lost triggers a rescan too, which watches the directory again.
    s.fake.error(&silent, errno("EPERM"));
    assert!(s.fake.open().contains(&silent));
    assert_eq!(s.fake.open().iter().filter(|d| **d == silent).count(), 1);
}

#[test]
fn watches_inside_the_op_state_directories_of_each_git_dir_while_they_exist() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let wt = git_dir.join("worktrees").join("wt1");
    std::fs::create_dir(wt.join("sequencer")).unwrap();
    let (w, s) = watcher(Platform::Linux, |_| {});
    let (cb, batches) = recorder();
    let _release = watch_git(&w, &git_dir, &git_dir, cb).unwrap();
    assert!(s.fake.open().contains(&wt.join("sequencer")));
    // A rebase stops: its directory is adopted on its own event, and the in-place rewrites of
    // its state files are reported.
    let state = git_dir.join("rebase-merge");
    std::fs::create_dir(&state).unwrap();
    s.fake
        .fire(&git_dir, DirEventKind::Rename, Some("rebase-merge"));
    assert!(s.fake.open().contains(&state));
    s.fake.fire(&state, DirEventKind::Rename, Some("msgnum"));
    assert!(delivered(&s.clock, &batches).contains(&state.join("msgnum")));
    // It finishes: the directory goes and its watch with it.
    std::fs::remove_dir_all(&state).unwrap();
    s.fake
        .fire(&git_dir, DirEventKind::Rename, Some("rebase-merge"));
    assert!(!s.fake.open().contains(&state));
    assert!(!s.fake.open().contains(&git_dir.join("rebase-apply")));
}

#[test]
fn flags_every_batch_as_overflow_when_refs_holds_more_directories_than_it_may_watch() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    for d in ["a", "b", "c", "d", "e"] {
        std::fs::create_dir(git_dir.join("refs").join("heads").join(d)).unwrap();
    }
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let (w, s) = watcher(Platform::Linux, |o| o.max_watched_dirs = 3);
    let (cb, batches) = recorder();
    let _release = watch_git(&w, &git_dir, &git_dir, cb).unwrap();
    s.clock.advance_ms(50);
    assert_eq!(
        *lock(&batches),
        [WatchBatch {
            paths: vec![],
            overflow: true,
            created_dirs: Vec::new(),
        }]
    );
    s.fake.fire(&git_dir, DirEventKind::Change, Some("index"));
    s.clock.advance_ms(50);
    assert_eq!(
        lock(&batches)[1],
        WatchBatch {
            paths: vec![],
            overflow: true,
            created_dirs: Vec::new(),
        }
    );
    let warnings: Vec<String> = logger
        .messages(Some(gitaverse_kernel::LogLevel::Warn))
        .into_iter()
        .filter(|m| m.contains("loose ref directories"))
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(w.backend(), WatcherBackend::Fs);
}

#[test]
fn watches_the_common_dir_as_well_for_a_linked_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let wt_git_dir = git_dir.join("worktrees").join("wt1");
    let (w, s) = watcher(Platform::Linux, |_| {});
    let _release = watch_git(&w, &wt_git_dir, &git_dir, noop()).unwrap();
    assert!(s.fake.open().contains(&wt_git_dir));
    assert!(s.fake.open().contains(&git_dir));
}

#[test]
fn returns_not_found_for_missing_directories_and_cancelled_for_an_aborted_signal() {
    let dir = tempfile::tempdir().unwrap();
    let (w, _s) = watcher(Platform::Linux, |_| {});
    let nope = dir.path().join("nope");
    assert_eq!(
        watch_git(&w, &nope, &nope, noop()).unwrap_err().code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        watch_tree(&w, &nope, &[], noop()).unwrap_err().code(),
        ErrorCode::NotFound
    );
    let cancelled = CallOptions::default();
    cancelled.cancel.cancel();
    let c1 = block_on(w.watch_git_dir(dir.path(), dir.path(), noop(), &cancelled)).unwrap_err();
    assert_eq!(c1.code(), ErrorCode::Cancelled);
    let c2 = block_on(w.watch_worktree(
        dir.path(),
        &WatchWorktreeOptions::default(),
        noop(),
        &cancelled,
    ))
    .unwrap_err();
    assert_eq!(c2.code(), ErrorCode::Cancelled);
}

#[test]
fn degrades_to_none_with_a_diagnostic_when_the_os_hits_the_watch_limit_on_the_git_dir() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let (w, s) = watcher(Platform::Linux, |_| {});
    s.fake
        .throw_for(|d| d.ends_with("tags").then(|| errno("ENOSPC")));
    assert_eq!(w.backend(), WatcherBackend::Fs);
    let e = watch_git(&w, &git_dir, &git_dir, noop()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("watchLimit")
    );
    assert_eq!(w.backend(), WatcherBackend::None);
    assert!(s.fake.open().is_empty());
    let degraded = logger
        .messages(Some(gitaverse_kernel::LogLevel::Warn))
        .into_iter()
        .filter(|m| m.contains("degraded"))
        .count();
    assert_eq!(degraded, 1);
}

#[test]
fn maps_other_watch_failures_on_the_git_dir_to_io_without_degrading() {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let (w, s) = watcher(Platform::Linux, |_| {});
    s.fake.throw_for(|_| Some(errno("EACCES")));
    let e = watch_git(&w, &git_dir, &git_dir, noop()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(w.backend(), WatcherBackend::Fs);
}

#[test]
fn recursive_backend_reports_none_and_a_diagnostic_on_the_watch_limit() {
    // TS: `reports none + diagnostic when parcel hits the inotify limit (simulated)`.
    let dir = tempfile::tempdir().unwrap();
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let (w, s) = watcher(Platform::Darwin, |_| {});
    s.fake.throw_for(|_| {
        Some(super::backend::WatchError::new(
            None,
            "inotify_add_watch on '/x' failed: No space left on device",
        ))
    });
    assert_eq!(w.backend(), WatcherBackend::Parcel);
    let e = watch_tree(&w, dir.path(), &[], noop()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("watchLimit")
    );
    assert_eq!(w.backend(), WatcherBackend::None);
    let warn = logger.messages(Some(gitaverse_kernel::LogLevel::Warn));
    assert!(warn.iter().any(|m| m.contains("max_user_watches")));
}

#[test]
fn recursive_backend_maps_other_failures_to_io() {
    // TS: `maps other parcel failures to Io`.
    let dir = tempfile::tempdir().unwrap();
    let (w, s) = watcher(Platform::Win32, |_| {});
    s.fake.throw_for(|_| Some(errno("EACCES")));
    assert_eq!(
        watch_tree(&w, dir.path(), &[], noop()).unwrap_err().code(),
        ErrorCode::Io
    );
    assert_eq!(w.backend(), WatcherBackend::Parcel);
}

#[test]
fn recursive_backend_ignores_dot_git_and_the_ignore_list_and_forwards_events() {
    // TS: `passes .git plus the ignore list to parcel and forwards events`; the ignore list is
    // applied by the adapter here (notify has no native ignore patterns).
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (w, s) = watcher(Platform::Darwin, |_| {});
    let (cb, batches) = recorder();
    let release = watch_tree(&w, root, &["node_modules", "**/*.log"], cb).unwrap();
    assert_eq!(s.fake.recursive(root), Some(true));
    for name in ["a", "b", "node_modules/x", "src/debug.log", ".git/index"] {
        s.fake.fire(root, DirEventKind::Rename, Some(name));
    }
    s.clock.advance_ms(50);
    assert_eq!(
        *lock(&batches),
        [WatchBatch {
            paths: vec![root.join("a"), root.join("b")],
            overflow: false,
            created_dirs: Vec::new(),
        }]
    );
    s.fake.overflow(root);
    s.clock.advance_ms(50);
    assert_eq!(
        lock(&batches)[1],
        WatchBatch {
            paths: vec![],
            overflow: true,
            created_dirs: Vec::new(),
        }
    );
    drop(release);
    assert!(s.fake.open().is_empty());
    s.clock.advance_ms(50);
    assert_eq!(lock(&batches).len(), 2);
}

#[test]
fn releases_the_watch_when_cancelled_while_starting() {
    // TS: `releases the subscription when cancelled while subscribing`.
    let dir = tempfile::tempdir().unwrap();
    let (w, s) = watcher(Platform::Darwin, |_| {});
    let opts = CallOptions::default();
    let canceller = opts.cancel.clone();
    let fake = Arc::clone(&s.fake);
    fake.throw_for(move |_| {
        canceller.cancel();
        None
    });
    let e = block_on(w.watch_worktree(dir.path(), &WatchWorktreeOptions::default(), noop(), &opts))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(s.fake.watched_count(), 1);
    assert!(s.fake.open().is_empty());
}

/// Starts a watch with `start`, holds the pool thread inside its first `FsWatch::watch` call,
/// drops the pending future (as `future::or(work, cancel.cancelled())` does) and expects every
/// watch it opened to be closed once the start finishes.
fn drop_while_starting(
    s: &Setup,
    start: impl FnOnce() -> gitaverse_kernel::BoxFuture<
        'static,
        gitaverse_kernel::Result<gitaverse_kernel::Release>,
    >,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new((started_tx, go_rx));
    let first = AtomicBool::new(true);
    s.fake.throw_for(move |_| {
        if first.swap(false, Ordering::SeqCst) {
            let gate = lock(&gate);
            let _ = gate.0.send(());
            let _ = gate.1.recv_timeout(Duration::from_secs(10));
        }
        None
    });
    let mut pending = start();
    assert!(block_on(futures_lite::future::poll_once(&mut pending)).is_none());
    started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(pending);
    go_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while s.fake.watched_count() == 0 || !s.fake.open().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "watches leaked: {:?}",
            s.fake.open()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn releases_the_watches_when_the_future_is_dropped_while_starting() {
    // Rust only: a future can be dropped (TS promises cannot); the watches must not leak in
    // the shared notify registry until the watcher itself is dropped.
    let dir = tempfile::tempdir().unwrap();
    let git_dir = git_layout(dir.path());
    let tree_root = dir.path().join("repo");
    for platform in [Platform::Linux, Platform::Darwin] {
        let (w, s) = watcher(platform, |_| {});
        let w = Arc::new(w);
        let (watcher_ref, gd) = (Arc::clone(&w), git_dir.clone());
        drop_while_starting(&s, move || {
            Box::pin(async move { watcher_ref.watch_git_dir(&gd, &gd, noop(), &o()).await })
        });
        assert!(
            s.fake.watched_count() > 1,
            "{platform:?}: the whole layout was watched"
        );

        let (w2, s2) = watcher(platform, |_| {});
        let (watcher_ref, root) = (Arc::new(w2), tree_root.clone());
        drop_while_starting(&s2, move || {
            Box::pin(async move {
                watcher_ref
                    .watch_worktree(&root, &WatchWorktreeOptions::default(), noop(), &o())
                    .await
            })
        });
        drop(w);
    }
}

#[test]
fn recursive_backend_on_macos_and_windows_one_recursive_watcher_with_ignore_filtering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (w, s) = watcher(Platform::Win32, |_| {});
    let (cb, batches) = recorder();
    let _release = watch_tree(&w, root, &["node_modules"], cb).unwrap();
    let sep = std::path::MAIN_SEPARATOR;
    s.fake
        .fire(root, DirEventKind::Change, Some(&format!("src{sep}a.ts")));
    s.fake.fire(
        root,
        DirEventKind::Change,
        Some(&format!("node_modules{sep}x{sep}y.js")),
    );
    s.fake
        .fire(root, DirEventKind::Change, Some(&format!(".git{sep}index")));
    s.clock.advance_ms(50);
    assert_eq!(
        *lock(&batches),
        [WatchBatch {
            paths: vec![root.join("src").join("a.ts")],
            overflow: false,
            created_dirs: Vec::new(),
        }]
    );
    assert_eq!(s.fake.open(), [root.to_path_buf()]);
}

#[test]
fn recursive_backend_watch_limit_degrades_other_errors_map_to_io_lost_watcher_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let (w, s) = watcher(Platform::Darwin, |_| {});
    s.fake.throw_for(|_| Some(errno("ENOSPC")));
    let e = watch_tree(&w, dir.path(), &[], noop()).unwrap_err();
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("watchLimit")
    );
    assert_eq!(w.backend(), WatcherBackend::None);
    let (w2, s2) = watcher(Platform::Win32, |_| {});
    s2.fake.throw_for(|_| Some(errno("EACCES")));
    assert_eq!(
        watch_tree(&w2, dir.path(), &[], noop()).unwrap_err().code(),
        ErrorCode::Io
    );
    assert_eq!(w2.backend(), WatcherBackend::Parcel);
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let (w3, s3) = watcher(Platform::Win32, |_| {});
    let _release = watch_tree(&w3, dir.path(), &[], noop()).unwrap();
    s3.fake.error(dir.path(), errno("EPERM"));
    assert!(s3.fake.open().is_empty());
    assert!(
        logger
            .messages(None)
            .iter()
            .any(|m| m.contains("watcher lost"))
    );
}

#[test]
fn recursive_backend_adds_no_shallow_watches_for_created_directories() {
    // TS: `is not used where parcel watches recursively in the kernel`.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("later").join("deeper")).unwrap();
    let (w, s) = watcher(Platform::Darwin, |_| {});
    let _release = watch_tree(&w, dir.path(), &[], noop()).unwrap();
    s.fake.fire(dir.path(), DirEventKind::Rename, Some("later"));
    assert_eq!(s.fake.watched_count(), 1);
}

#[test]
fn linux_backend_one_shallow_watcher_per_non_ignored_directory_new_dirs_added() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for d in ["src/deep", "node_modules/pkg", ".git/objects", "build"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let (w, s) = watcher(Platform::Linux, |_| {});
    let (cb, batches) = recorder();
    let release = watch_tree(&w, root, &["build", "node_modules"], cb).unwrap();
    assert_eq!(w.backend(), WatcherBackend::Fs);
    assert_eq!(rel(root, &s.fake.open()), ["", "/src", "/src/deep"]);
    // Nothing is reported for what existed when the watch started, nor for ignored entries.
    s.fake.fire(root, DirEventKind::Change, Some("build"));
    assert!(delivered(&s.clock, &batches).is_empty());
    let inner = root.join("src").join("new").join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    // Written before the new directories are watched: reported by listing them.
    std::fs::write(inner.join("early.txt"), "e").unwrap();
    s.fake
        .fire(&root.join("src"), DirEventKind::Rename, Some("new"));
    assert!(delivered(&s.clock, &batches).contains(&inner.join("early.txt")));
    assert!(s.fake.open().contains(&inner));
    drop(release);
    assert!(s.fake.open().is_empty());
}

#[test]
fn linux_backend_reports_overflow_beyond_max_watched_dirs_and_degrades_on_enospc() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..5 {
        std::fs::create_dir(dir.path().join(format!("d{i}"))).unwrap();
    }
    let (w, s) = watcher(Platform::Linux, |o| o.max_watched_dirs = 3);
    let (cb, batches) = recorder();
    let release = watch_tree(&w, dir.path(), &[], cb).unwrap();
    assert_eq!(s.fake.open().len(), 3);
    s.clock.advance_ms(50);
    assert_eq!(
        *lock(&batches),
        [WatchBatch {
            paths: vec![],
            overflow: true,
            created_dirs: Vec::new(),
        }]
    );
    drop(release);

    let (w2, s2) = watcher(Platform::Linux, |_| {});
    s2.fake
        .throw_for(|d| d.ends_with("d3").then(|| errno("ENOSPC")));
    let e = watch_tree(&w2, dir.path(), &[], noop()).unwrap_err();
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("watchLimit")
    );
    assert_eq!(w2.backend(), WatcherBackend::None);
    assert!(s2.fake.open().is_empty());

    let (w3, s3) = watcher(Platform::Linux, |_| {});
    s3.fake.throw_for(|_| Some(errno("EACCES")));
    assert_eq!(
        watch_tree(&w3, dir.path(), &[], noop()).unwrap_err().code(),
        ErrorCode::Io
    );
    assert_eq!(w3.backend(), WatcherBackend::Fs);
}

#[test]
fn linux_backend_reports_the_entries_of_a_created_directory_and_watches_its_subdirectories() {
    // TS: `reports the entries of a created directory and watches the subdirectories parcel
    // missed`, on the Linux backend that now does the covering itself.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (w, s) = watcher(Platform::Linux, |_| {});
    let (cb, batches) = recorder();
    let _release = watch_tree(&w, root, &[], cb).unwrap();
    let later = root.join("later");
    let deeper = later.join("deeper");
    let deepest = deeper.join("deepest");
    std::fs::create_dir_all(&deepest).unwrap();
    std::fs::write(later.join("a.txt"), "a").unwrap();
    std::fs::write(deepest.join("early.txt"), "e").unwrap();
    s.fake.fire(root, DirEventKind::Rename, Some("later"));
    let mut open = s.fake.open();
    open.sort();
    assert_eq!(
        open,
        [
            root.to_path_buf(),
            later.clone(),
            deeper.clone(),
            deepest.clone()
        ]
    );
    let mut seen = delivered(&s.clock, &batches);
    seen.sort();
    let mut expected = vec![
        later.clone(),
        later.join("a.txt"),
        deeper.clone(),
        deepest.clone(),
        deepest.join("early.txt"),
    ];
    expected.sort();
    assert_eq!(seen, expected);
    // The new watches report later writes.
    s.fake
        .fire(&deepest, DirEventKind::Change, Some("late.txt"));
    assert!(delivered(&s.clock, &batches).contains(&deepest.join("late.txt")));
    // Deleting the subtree drops its watches.
    std::fs::remove_dir_all(&later).unwrap();
    s.fake.fire(root, DirEventKind::Rename, Some("later"));
    assert_eq!(s.fake.open(), [root.to_path_buf()]);
    assert_eq!(w.backend(), WatcherBackend::Fs);
}

#[test]
fn linux_backend_follows_directories_created_inside_an_adopted_one_and_drops_one_that_vanishes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let deeper = root.join("later").join("deeper");
    std::fs::create_dir_all(&deeper).unwrap();
    let (w, s) = watcher(Platform::Linux, |_| {});
    let (cb, batches) = recorder();
    let release = watch_tree(&w, root, &[], cb).unwrap();
    let inner = deeper.join("inner");
    std::fs::create_dir_all(inner.join("leaf")).unwrap();
    std::fs::write(inner.join("leaf").join("f.txt"), "f").unwrap();
    s.fake.fire(&deeper, DirEventKind::Rename, Some("inner"));
    assert!(s.fake.open().contains(&inner.join("leaf")));
    assert!(delivered(&s.clock, &batches).contains(&inner.join("leaf").join("f.txt")));
    std::fs::remove_dir_all(&inner).unwrap();
    s.fake.fire(&deeper, DirEventKind::Rename, Some("inner"));
    assert!(!s.fake.open().iter().any(|d| d.starts_with(&inner)));
    drop(release);
    assert!(s.fake.open().is_empty());
}

#[test]
fn both_worktree_backends_report_directories_that_appear_as_created() {
    for platform in [Platform::Linux, Platform::Darwin] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        let (w, s) = watcher(platform, |_| {});
        let (cb, batches) = recorder();
        let _release = watch_tree(&w, root, &["node_modules"], cb).unwrap();
        std::fs::write(root.join("src").join("a.rs"), "a").unwrap();
        if platform == Platform::Linux {
            s.fake
                .fire(&root.join("src"), DirEventKind::Rename, Some("a.rs"));
        } else {
            s.fake.fire(root, DirEventKind::Rename, Some("src/a.rs"));
        }
        let build = root.join("build");
        std::fs::create_dir_all(build.join("sub")).unwrap();
        std::fs::create_dir(root.join("node_modules")).unwrap();
        s.fake.fire(root, DirEventKind::Rename, Some("build"));
        s.fake
            .fire(root, DirEventKind::Rename, Some("node_modules"));
        s.clock.advance_ms(50);
        let got = lock(&batches).clone();
        assert_eq!(got.len(), 1, "{platform:?}");
        // The new directory only, not what is below it or what is ignored.
        assert_eq!(
            got[0].created_dirs,
            std::slice::from_ref(&build),
            "{platform:?}"
        );
        assert!(got[0].paths.contains(&build), "{platform:?}");
    }
}

#[test]
fn linux_backend_neither_reports_nor_watches_ignored_entries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (w, s) = watcher(Platform::Linux, |_| {});
    let (cb, batches) = recorder();
    let _release = watch_tree(&w, root, &["later/node_modules"], cb).unwrap();
    let later = root.join("later");
    std::fs::create_dir_all(later.join("node_modules").join("pkg")).unwrap();
    std::fs::create_dir_all(later.join("src")).unwrap();
    s.fake.fire(root, DirEventKind::Rename, Some("later"));
    let open = s.fake.open();
    assert!(open.contains(&later.join("src")));
    assert!(
        !open
            .iter()
            .any(|d| d.to_string_lossy().contains("node_modules"))
    );
    assert!(
        !delivered(&s.clock, &batches)
            .iter()
            .any(|p| p.to_string_lossy().contains("node_modules"))
    );
}

#[test]
fn linux_backend_reports_overflow_beyond_max_watched_dirs_for_adopted_directories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let (w, s) = watcher(Platform::Linux, |o| o.max_watched_dirs = 2);
    let (cb, batches) = recorder();
    let _release = watch_tree(&w, root, &[], cb).unwrap();
    let later = root.join("later");
    for d in ["a", "b", "c"] {
        std::fs::create_dir_all(later.join(d)).unwrap();
    }
    s.fake.fire(root, DirEventKind::Rename, Some("later"));
    assert!(
        logger
            .messages(Some(gitaverse_kernel::LogLevel::Warn))
            .iter()
            .any(|m| m.contains("too many directories")),
        "{:?} {:?}",
        logger.records(),
        s.fake.open()
    );
    s.clock.advance_ms(1000);
    assert_eq!(s.fake.open().len(), 2);
    assert!(lock(&batches).iter().any(|b| b.overflow));
}

#[test]
fn linux_backend_degrades_on_a_watch_limit_and_flags_overflow_other_errors_only_warn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let logger = crate::internal::test_logs::logger();
    let _guard = logger.install();
    let (w, s) = watcher(Platform::Linux, |_| {});
    let (cb, batches) = recorder();
    let _release = watch_tree(&w, root, &[], cb).unwrap();
    std::fs::create_dir_all(root.join("later").join("full")).unwrap();
    std::fs::create_dir_all(root.join("denied").join("sub")).unwrap();
    s.fake.throw_for(|d| {
        if d.ends_with("full") {
            Some(errno("ENOSPC"))
        } else if d.ends_with("sub") {
            Some(errno("EACCES"))
        } else {
            None
        }
    });
    s.fake.fire(root, DirEventKind::Rename, Some("denied"));
    assert!(
        logger
            .messages(Some(gitaverse_kernel::LogLevel::Warn))
            .iter()
            .any(|m| m.contains("could not watch"))
    );
    assert_eq!(w.backend(), WatcherBackend::Fs);
    s.fake.fire(root, DirEventKind::Rename, Some("later"));
    assert_eq!(w.backend(), WatcherBackend::None);
    s.clock.advance_ms(1000);
    assert!(lock(&batches).iter().any(|b| b.overflow));
}

#[test]
fn the_debug_form_names_the_backend_and_options_have_defaults() {
    let (w, _s) = watcher(Platform::Linux, |_| {});
    assert!(format!("{w:?}").contains("Fs"));
    let options = OsFileWatcherOptions::default();
    assert_eq!(options.coalesce, Duration::from_millis(50));
    assert_eq!(options.max_batch_paths, 10_000);
    assert_eq!(options.max_watched_dirs, 20_000);
    assert!(format!("{options:?}").contains("coalesce"));
}

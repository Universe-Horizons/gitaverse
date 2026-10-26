//! Port of `watch/node-file-watcher.int.test.ts`: the watcher on the real OS (notify), with
//! real files and real git repositories in temporary directories.
//!
//! TypeScript ran the worktree cases for both its backends (`parcel` and `fs`). Rust has one
//! worktree backend per platform (ADR-0005): these cases run once, on the backend of the host.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use gitaverse_adapter_os::{OsFileWatcher, OsFileWatcherOptions, host_platform};
use gitaverse_kernel::{CallOptions, Release};
use gitaverse_ports::{
    FileWatcherPort, Platform, WatchBatch, WatchCallback, WatchWorktreeOptions, WatcherBackend,
};
use gitaverse_test_support::git_env::IsolatedGitEnv;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Default)]
struct Collector(Arc<Mutex<Vec<WatchBatch>>>);

impl Collector {
    fn cb(&self) -> WatchCallback {
        let sink = Arc::clone(&self.0);
        Box::new(move |b| lock(&sink).push(b))
    }

    fn has(&self, p: &Path) -> bool {
        lock(&self.0).iter().any(|b| b.paths.iter().any(|x| x == p))
    }

    fn all(&self) -> HashSet<PathBuf> {
        lock(&self.0).iter().flat_map(|b| b.paths.clone()).collect()
    }

    fn len(&self) -> usize {
        lock(&self.0).len()
    }

    fn any(&self, f: impl Fn(&WatchBatch) -> bool) -> bool {
        lock(&self.0).iter().any(f)
    }
}

fn eventually(mut pred: impl FnMut() -> bool, timeout: Duration, interval: Duration, what: &str) {
    let deadline = Instant::now() + timeout;
    loop {
        if pred() {
            return;
        }
        assert!(
            Instant::now() <= deadline,
            "condition not met in time: {what}"
        );
        std::thread::sleep(interval);
    }
}

/// Writes until the watcher reports it (the first write of a test, right after the watch
/// starts).
fn write_until_seen(path: &Path, c: &Collector) {
    let mut n = 0;
    eventually(
        || {
            if c.has(path) {
                return true;
            }
            std::fs::write(path, format!("v{n}\n")).unwrap();
            n += 1;
            false
        },
        Duration::from_secs(5),
        Duration::from_millis(100),
        &format!("no event for {}", path.display()),
    );
}

fn expected_backend() -> WatcherBackend {
    if host_platform() == Platform::Linux {
        WatcherBackend::Fs
    } else {
        WatcherBackend::Parcel
    }
}

/// A canonical temporary directory (`FSEvents` reports canonical paths).
fn tmp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

fn worktree(w: &OsFileWatcher, root: &Path, ignore: &[&str], c: &Collector) -> Release {
    let options = WatchWorktreeOptions {
        ignore: ignore.iter().map(|s| (*s).to_owned()).collect(),
    };
    block_on(w.watch_worktree(root, &options, c.cb(), &CallOptions::default())).unwrap()
}

#[test]
#[ignore = "real-git"]
fn a_file_write_produces_a_batch_containing_the_path() {
    let (_dir, root) = tmp();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    std::fs::create_dir(root.join("src dir ü")).unwrap();
    let _release = worktree(&w, &root, &[], &c);
    assert_eq!(w.backend(), expected_backend());
    write_until_seen(&root.join("src dir ü").join("naïve file.txt"), &c);
}

#[test]
#[ignore = "real-git"]
fn ignores_node_modules_and_dot_git() {
    let (_dir, root) = tmp();
    std::fs::create_dir_all(root.join("node_modules").join("pkg")).unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    let _release = worktree(&w, &root, &["node_modules"], &c);
    std::fs::write(root.join("node_modules").join("pkg").join("index.js"), "x").unwrap();
    std::fs::write(root.join(".git").join("index"), "x").unwrap();
    write_until_seen(&root.join("marker.txt"), &c);
    // Give ignored events (if any leaked) time to arrive after the marker batch.
    std::fs::write(root.join("node_modules").join("pkg").join("index.js"), "y").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let all = c.all();
    assert!(
        !all.iter()
            .any(|p| p.to_string_lossy().contains("node_modules"))
    );
    assert!(!all.iter().any(|p| p.starts_with(root.join(".git"))));
}

#[test]
#[ignore = "real-git"]
fn flags_overflow_on_a_burst_larger_than_max_batch_paths() {
    let (_dir, root) = tmp();
    let w = OsFileWatcher::with_options(OsFileWatcherOptions {
        max_batch_paths: 50,
        coalesce: Duration::from_millis(200),
        ..OsFileWatcherOptions::default()
    });
    let c = Collector::default();
    let _release = worktree(&w, &root, &[], &c);
    eventually(
        || {
            for i in 0..300 {
                std::fs::write(
                    root.join(format!("f{i}.txt")),
                    format!("{:?}", Instant::now()),
                )
                .unwrap();
            }
            std::thread::sleep(Duration::from_millis(250));
            c.any(|b| b.overflow && b.paths.is_empty())
        },
        Duration::from_secs(5),
        Duration::from_millis(1),
        "no overflow batch",
    );
}

#[test]
#[ignore = "real-git"]
fn stops_delivering_after_release() {
    let (_dir, root) = tmp();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    let release = worktree(&w, &root, &[], &c);
    write_until_seen(&root.join("first"), &c);
    drop(release);
    std::thread::sleep(Duration::from_millis(100));
    let count = c.len();
    std::fs::write(root.join("after"), "x").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(c.len(), count);
}

// Each round writes exactly once per file, so a missed directory or a lost event fails the
// test instead of being retried away (TS: the gap @parcel/watcher had on inotify).
#[test]
#[ignore = "real-git"]
fn sees_every_write_in_nested_directories_created_after_the_watch_started() {
    let (_dir, root) = tmp();
    let w = OsFileWatcher::with_options(OsFileWatcherOptions {
        coalesce: Duration::from_millis(10),
        ..OsFileWatcherOptions::default()
    });
    let c = Collector::default();
    let _release = worktree(&w, &root, &[], &c);
    assert_eq!(w.backend(), expected_backend());
    let wait = |p: &Path, round: usize| {
        eventually(
            || c.has(p),
            Duration::from_secs(3),
            Duration::from_millis(10),
            &format!("round {round}: no event for {}", p.display()),
        );
    };
    for i in 0..25 {
        let deepest = root
            .join(format!("later{i}"))
            .join("deeper")
            .join("deepest");
        std::fs::create_dir_all(&deepest).unwrap();
        // Written at once: it may land before any watch on `deepest` exists.
        let early = deepest.join("early.txt");
        std::fs::write(&early, "early\n").unwrap();
        wait(&early, i);
        // `deepest` must be watched for good now: a later write is reported too.
        let late = deepest.join("late.txt");
        std::fs::write(&late, "late\n").unwrap();
        wait(&late, i);
        // So is a directory created inside it afterwards.
        let inner = deepest.join("inner");
        std::fs::create_dir(&inner).unwrap();
        let inner_file = inner.join("f.txt");
        std::fs::write(&inner_file, "f\n").unwrap();
        wait(&inner_file, i);
    }
    assert_eq!(w.backend(), expected_backend());
}

// --- git dir watching on a real repository --------------------------------------------------

struct Repo {
    env: IsolatedGitEnv,
    work: PathBuf,
    git_dir: PathBuf,
}

fn repo() -> Repo {
    let env = IsolatedGitEnv::new();
    let work = std::fs::canonicalize(env.init_repo("repo")).unwrap();
    env.commit_files(&work, &[("README.md", b"hello\n")], "a");
    let git_dir = work.join(".git");
    Repo { env, work, git_dir }
}

fn git_dir_watch(w: &OsFileWatcher, git_dir: &Path, common: &Path, c: &Collector) -> Release {
    block_on(w.watch_git_dir(git_dir, common, c.cb(), &CallOptions::default())).unwrap()
}

#[test]
#[ignore = "real-git"]
fn reports_a_dot_git_index_change() {
    let r = repo();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    let _release = git_dir_watch(&w, &r.git_dir, &r.git_dir, &c);
    let index = r.git_dir.join("index");
    let mut n = 0;
    eventually(
        || {
            if c.has(&index) {
                return true;
            }
            std::fs::write(r.work.join("README.md"), format!("change {n}\n")).unwrap();
            n += 1;
            r.env.run_ok(&r.work, &["add", "README.md"]);
            false
        },
        Duration::from_secs(5),
        Duration::from_millis(100),
        "no index event",
    );
}

#[test]
#[ignore = "real-git"]
fn reports_new_branches_including_ones_in_new_subdirectories_and_head_moves() {
    let r = repo();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    let _release = git_dir_watch(&w, &r.git_dir, &r.git_dir, &c);
    let heads = r.git_dir.join("refs").join("heads");
    let wait = |pred: &dyn Fn() -> bool, what: &str| {
        eventually(
            pred,
            Duration::from_secs(5),
            Duration::from_millis(10),
            what,
        );
    };
    r.env.run_ok(&r.work, &["branch", "topic"]);
    wait(
        &|| c.all().contains(&heads.join("topic")),
        "no event for refs/heads/topic",
    );
    r.env.run_ok(&r.work, &["branch", "feature/deep"]);
    wait(
        &|| c.all().iter().any(|p| p.starts_with(heads.join("feature"))),
        "no event for refs/heads/feature",
    );
    // The new directory is watched now, so a second branch inside it is reported by name.
    let mut i = 0;
    eventually(
        || {
            let name = format!("next{i}");
            i += 1;
            r.env
                .run_ok(&r.work, &["branch", &format!("feature/{name}")]);
            std::thread::sleep(Duration::from_millis(100));
            c.all().contains(&heads.join("feature").join(&name))
        },
        Duration::from_secs(5),
        Duration::from_millis(1),
        "nested branch not reported",
    );
    r.env.run_ok(&r.work, &["checkout", "-q", "topic"]);
    wait(
        &|| c.all().contains(&r.git_dir.join("HEAD")),
        "no HEAD event",
    );
}

#[test]
#[ignore = "real-git"]
fn does_not_report_object_writes() {
    let r = repo();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    let _release = git_dir_watch(&w, &r.git_dir, &r.git_dir, &c);
    r.env.run_with_stdin(
        &r.work,
        &["hash-object", "-w", "--stdin"],
        Some(b"loose object\n"),
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !c.all()
            .iter()
            .any(|p| p.starts_with(r.git_dir.join("objects")))
    );
}

#[test]
#[ignore = "real-git"]
fn watches_a_linked_worktree_git_dir_together_with_the_common_dir() {
    let r = repo();
    let wt_path = r.env.root().join("wt");
    r.env.run_ok(
        &r.work,
        &[
            "worktree",
            "add",
            "-q",
            &wt_path.to_string_lossy(),
            "-b",
            "wt-branch",
        ],
    );
    let out = r
        .env
        .run_ok(&wt_path, &["rev-parse", "--git-dir"])
        .stdout_text();
    let wt_git_dir = std::fs::canonicalize(wt_path.join(out.trim())).unwrap();
    let w = OsFileWatcher::new();
    let c = Collector::default();
    let _release = git_dir_watch(&w, &wt_git_dir, &r.git_dir, &c);
    r.env.run_ok(&wt_path, &["checkout", "-q", "--detach"]);
    eventually(
        || c.all().contains(&wt_git_dir.join("HEAD")),
        Duration::from_secs(5),
        Duration::from_millis(10),
        "no worktree HEAD event",
    );
    r.env.run_ok(&r.work, &["branch", "from-main"]);
    eventually(
        || {
            c.all()
                .contains(&r.git_dir.join("refs").join("heads").join("from-main"))
        },
        Duration::from_secs(5),
        Duration::from_millis(10),
        "no common-dir ref event",
    );
}

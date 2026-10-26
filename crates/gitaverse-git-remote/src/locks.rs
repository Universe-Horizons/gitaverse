//! The stale lock policy for killed network commands (architecture.md §12, "Stale
//! `index.lock`"; port of `remote/internal/locks.ts`): a lock file is removed only when it
//! (a) did not exist before our spawn, (b) lies in the scope of files the command could lock,
//! (c) was modified after the spawn, and (d) the command's process tree is gone (the caller runs
//! the cleanup after the executor reported the exit of the killed process group). Everything
//! else is left for the user.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use gitaverse_git_write::internal::PathApi;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{FileKind, FileSystemPort, RemoveOptions};

/// Where a command may leave `*.lock` files when killed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct LockScope {
    /// Lock files checked individually (absolute): `packed-refs.lock`, `config.lock`, ...
    pub(crate) files: Vec<String>,
    /// Directories searched recursively for `*.lock` (absolute): `refs`, `refs/remotes`, ...
    pub(crate) dirs: Vec<String>,
}

/// Bound on directory entries visited per scan (a repository with huge loose-ref trees).
pub(crate) const LOCK_SCAN_BUDGET: usize = 20_000;

/// File-system timestamp slack (FAT and SMB round modification times to 2 s).
pub(crate) const MTIME_SLACK: Duration = Duration::from_secs(2);

/// Every existing lock file in `scope` (bounded walk; unreadable directories are skipped).
pub(crate) async fn scan_locks(
    fs: &dyn FileSystemPort,
    path: PathApi,
    scope: &LockScope,
    opts: &CallOptions,
) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for f in &scope.files {
        if fs.exists(Path::new(f), opts).await {
            found.insert(f.clone());
        }
    }
    let mut budget = LOCK_SCAN_BUDGET;
    let mut stack: Vec<String> = scope.dirs.clone();
    while budget > 0 {
        let Some(dir) = stack.pop() else { break };
        let Ok(entries) = fs.read_dir(Path::new(&dir), opts).await else {
            continue;
        };
        for e in entries {
            budget = budget.saturating_sub(1);
            if budget == 0 {
                break;
            }
            let name = e.name.to_string_lossy();
            let full = path.join(&[dir.as_str(), &name]);
            match e.kind {
                FileKind::Directory => stack.push(full),
                FileKind::File if name.ends_with(".lock") => {
                    found.insert(full);
                }
                _ => {}
            }
        }
    }
    found
}

/// Removes the locks that appeared since `before` and were written at or after `spawned_at`
/// (time since the Unix epoch, `ClockPort::now()`), allowing [`MTIME_SLACK`]. Never fails:
/// problems are logged (`remote.lock.removed`, `remote.lock.removeFailed`).
///
/// Returns the removed paths.
pub(crate) async fn remove_new_locks(
    fs: &dyn FileSystemPort,
    path: PathApi,
    scope: &LockScope,
    before: &BTreeSet<String>,
    spawned_at: Duration,
) -> Vec<String> {
    let opts = CallOptions::default();
    let after = scan_locks(fs, path, scope, &opts).await;
    let threshold =
        i64::try_from(spawned_at.saturating_sub(MTIME_SLACK).as_millis()).unwrap_or(i64::MAX);
    let mut removed = Vec::new();
    for lock in after {
        if before.contains(&lock) {
            continue;
        }
        let fresh = matches!(
            fs.stat(Path::new(&lock), &opts).await,
            Ok(Some(st)) if st.mtime_ms >= threshold
        );
        if !fresh {
            continue;
        }
        match fs
            .remove(Path::new(&lock), &RemoveOptions { recursive: false }, &opts)
            .await
        {
            Ok(()) => {
                tracing::warn!(path = lock.as_str(), "remote.lock.removed");
                removed.push(lock);
            }
            Err(e) => {
                tracing::warn!(
                    path = lock.as_str(),
                    code = e.code().as_str(),
                    "remote.lock.removeFailed"
                );
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    //! Port of `remote/internal/locks.test.ts`.

    use std::future::Future;
    use std::sync::Arc;

    use gitaverse_kernel::{ErrorCode, TimerSource};
    use gitaverse_ports::Platform;
    use gitaverse_testing::{
        FakeClock, FileSystemOp, InMemoryFileSystem, InMemoryFileSystemOptions, RecordingLogger,
    };

    use super::*;

    fn scope() -> LockScope {
        LockScope {
            files: vec![
                "/r/.git/packed-refs.lock".to_owned(),
                "/r/.git/config.lock".to_owned(),
            ],
            dirs: vec!["/r/.git/refs".to_owned()],
        }
    }

    fn setup() -> (Arc<FakeClock>, InMemoryFileSystem, RecordingLogger) {
        let clock = Arc::new(FakeClock::new());
        let fs = InMemoryFileSystem::with_options(InMemoryFileSystemOptions {
            windows: false,
            clock: Some(clock.clone()),
        });
        fs.seed_dir("/r/.git/refs/remotes/origin");
        (clock, fs, RecordingLogger::new())
    }

    fn posix() -> PathApi {
        PathApi::of(Platform::Linux)
    }

    fn run<F: Future>(f: F) -> F::Output {
        smol::block_on(f)
    }

    // scanLocks

    #[test]
    fn finds_lock_files_in_scope_files_and_recursive_dirs_and_nothing_else() {
        let (_, fs, _) = setup();
        fs.seed([
            ("/r/.git/packed-refs.lock", ""),
            ("/r/.git/refs/remotes/origin/main.lock", ""),
            ("/r/.git/refs/remotes/origin/main", "x"),
            ("/r/.git/refs/tags/deep/v1.lock", ""),
            ("/r/.git/index.lock", ""),
        ]);
        let found = run(scan_locks(&fs, posix(), &scope(), &CallOptions::default()));
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            [
                "/r/.git/packed-refs.lock",
                "/r/.git/refs/remotes/origin/main.lock",
                "/r/.git/refs/tags/deep/v1.lock",
            ]
        );
    }

    #[test]
    fn skips_missing_directories_and_stops_at_the_entry_budget() {
        let (_, fs, _) = setup();
        let missing = LockScope {
            files: Vec::new(),
            dirs: vec!["/missing".to_owned()],
        };
        assert!(run(scan_locks(&fs, posix(), &missing, &CallOptions::default())).is_empty());
        let many: Vec<(String, &str)> = (0..LOCK_SCAN_BUDGET + 10)
            .map(|i| (format!("/big/r{i}.lock"), ""))
            .collect();
        fs.seed(many);
        let big = LockScope {
            files: Vec::new(),
            dirs: vec!["/big".to_owned()],
        };
        let found = run(scan_locks(&fs, posix(), &big, &CallOptions::default()));
        assert!(found.len() < LOCK_SCAN_BUDGET);
    }

    // removeNewLocks

    #[test]
    fn removes_only_new_in_scope_locks_written_after_the_spawn_logs_each() {
        let (clock, fs, logger) = setup();
        let _g = logger.install();
        fs.seed([
            ("/r/.git/config.lock", "old"),
            ("/r/.git/refs/remotes/origin/old.lock", ""),
        ]);
        let before = run(scan_locks(&fs, posix(), &scope(), &CallOptions::default()));
        let spawned_at = clock.now();
        clock.advance(Duration::from_millis(10));
        fs.seed([
            ("/r/.git/packed-refs.lock", ""),
            ("/r/.git/refs/remotes/origin/main.lock", ""),
            ("/r/.git/index.lock", ""),
        ]);
        let removed = run(remove_new_locks(
            &fs,
            posix(),
            &scope(),
            &before,
            spawned_at,
        ));
        let mut sorted = removed.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            [
                "/r/.git/packed-refs.lock",
                "/r/.git/refs/remotes/origin/main.lock"
            ]
        );
        let o = CallOptions::default();
        assert!(run(fs.exists(Path::new("/r/.git/config.lock"), &o)));
        assert!(run(
            fs.exists(Path::new("/r/.git/refs/remotes/origin/old.lock"), &o)
        ));
        assert!(run(fs.exists(Path::new("/r/.git/index.lock"), &o)));
        assert_eq!(logger.find("remote.lock.removed").len(), 2);
    }

    #[test]
    fn keeps_a_new_lock_whose_mtime_predates_the_spawn_beyond_the_slack() {
        let (clock, fs, _) = setup();
        fs.seed([("/r/.git/packed-refs.lock", "")]);
        clock.advance(MTIME_SLACK + Duration::from_secs(1));
        let removed = run(remove_new_locks(
            &fs,
            posix(),
            &scope(),
            &BTreeSet::new(),
            clock.now(),
        ));
        assert!(removed.is_empty());
    }

    #[test]
    fn logs_and_keeps_going_when_a_removal_fails() {
        let (clock, fs, logger) = setup();
        let _g = logger.install();
        let spawned_at = clock.now();
        fs.seed([("/r/.git/packed-refs.lock", "")]);
        fs.fail_next(FileSystemOp::Remove, ErrorCode::Io);
        let removed = run(remove_new_locks(
            &fs,
            posix(),
            &scope(),
            &BTreeSet::new(),
            spawned_at,
        ));
        assert!(removed.is_empty());
        assert!(!logger.find("remote.lock.removeFailed").is_empty());
    }
}

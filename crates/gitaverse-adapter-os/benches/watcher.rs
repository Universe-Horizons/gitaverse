//! Benchmark (B) of the file watcher (port of `watch/node-file-watcher.bench.ts`): watcher
//! readiness on a generated tree, the time until `watch_worktree` (and `watch_git_dir`)
//! resolve. 100k files with `GITAVERSE_TEST_LARGE=1`, 10k otherwise. No targets (TS measured
//! only). Run with `cargo xtask bench -p gitaverse-adapter-os`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use futures_lite::future::block_on;
use gitaverse_adapter_os::OsFileWatcher;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{FileWatcherPort, WatchWorktreeOptions};
use gitaverse_test_support::bench::{Bench, args, selected};

const PER_DIR: usize = 100;

fn main() -> std::io::Result<()> {
    let filter = args();
    let large = std::env::var("GITAVERSE_TEST_LARGE").is_ok_and(|v| v == "1");
    let files = if large { 100_000 } else { 10_000 };
    let tmp = tempfile::tempdir()?;
    let root = std::fs::canonicalize(tmp.path())?;
    for d in 0..files / PER_DIR {
        let dir = root.join(format!("pkg{}", d % 50)).join(format!("dir{d}"));
        std::fs::create_dir_all(&dir)?;
        for f in 0..PER_DIR {
            std::fs::write(dir.join(format!("f{f}.ts")), "")?;
        }
    }
    std::fs::create_dir_all(root.join("node_modules").join("big"))?;
    let mut out = std::io::stdout().lock();
    let os = std::env::consts::OS;
    let worktree = format!("adapter-os/watch_worktree until ready ({files} files, {os})");
    if selected(&worktree, &filter) {
        let options = WatchWorktreeOptions {
            ignore: vec!["node_modules".to_owned()],
        };
        Bench::new(worktree).iterations(5).run(&mut out, || {
            let watcher = OsFileWatcher::new();
            let release = block_on(watcher.watch_worktree(
                &root,
                &options,
                Box::new(|_| {}),
                &CallOptions::default(),
            ))
            .unwrap();
            drop(release);
        })?;
    }
    let git_dir = format!("adapter-os/watch_git_dir until ready ({os})");
    if selected(&git_dir, &filter) {
        Bench::new(git_dir).iterations(20).run(&mut out, || {
            let watcher = OsFileWatcher::new();
            let release = block_on(watcher.watch_git_dir(
                &root,
                &root,
                Box::new(|_| {}),
                &CallOptions::default(),
            ))
            .unwrap();
            drop(release);
        })?;
    }
    Ok(())
}

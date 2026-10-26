//! Benchmark (B) of the process spawner (port of `process/node-process-spawner.bench.ts`):
//! spawn cost per OS, which feeds the `ProcessScheduler` defaults of `gitaverse-git-exec`. Time
//! from `spawn` to the exit of a trivial child, and the same with 1 MiB of stdout drained. No
//! targets (TS measured only). Run with `cargo xtask bench -p gitaverse-adapter-os`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use futures_lite::StreamExt as _;
use futures_lite::future::block_on;
use gitaverse_adapter_os::OsProcessSpawner;
use gitaverse_kernel::{BoxStream, CallOptions};
use gitaverse_ports::{ProcessSpawnerPort, ProcessSpec, ProcessStdin};
use gitaverse_test_support::bench::{Bench, args, selected};

const CHILD: &str = env!("CARGO_BIN_EXE_gitaverse-os-test-child");

async fn drain(mut stream: BoxStream<'static, Vec<u8>>) -> usize {
    let mut n = 0;
    while let Some(chunk) = stream.next().await {
        n += chunk.len();
    }
    n
}

fn run_child(spawner: &OsProcessSpawner, args: &[&str]) -> usize {
    let spec = ProcessSpec {
        executable: PathBuf::from(CHILD),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env: BTreeMap::new(),
        stdin: ProcessStdin::Ignore,
        ..ProcessSpec::default()
    };
    let handle = spawner.spawn(&spec, &CallOptions::default()).unwrap();
    let ((out, _), exit) = block_on(futures_lite::future::zip(
        futures_lite::future::zip(drain(handle.stdout), drain(handle.stderr)),
        handle.exit,
    ));
    assert_eq!(exit.code, Some(0));
    out
}

fn main() -> std::io::Result<()> {
    let filter = args();
    let spawner = OsProcessSpawner::new();
    let mut out = std::io::stdout().lock();
    let os = std::env::consts::OS;
    let trivial = format!("adapter-os/spawn + exit of a trivial child ({os})");
    if selected(&trivial, &filter) {
        Bench::new(trivial)
            .iterations(50)
            .run(&mut out, || run_child(&spawner, &["exit", "0"]))?;
    }
    let mib = format!("adapter-os/spawn + 1 MiB stdout ({os})");
    if selected(&mib, &filter) {
        Bench::new(mib).iterations(20).run(&mut out, || {
            assert_eq!(run_child(&spawner, &["pattern", "1"]), 1 << 20);
        })?;
    }
    Ok(())
}

//! Benchmark (B): the large-repository generator. Carries the time budget of
//! `large-repo.int.test.ts` "generates 10k commits in under 10 s", which the gating test no
//! longer asserts (ADR-0003, rust-coding-standards.md §10): a cold generation (empty cache) of
//! 10,000 commits in < 10 s. Prints one `gitaverse-bench` protocol line
//! (`cargo xtask bench -p gitaverse-git-fixtures`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use std::time::Duration;

use gitaverse_git_fixtures::{IsolatedGitEnv, LargeRepoGenerator, LargeRepoOptions};
use gitaverse_test_support::bench::{Bench, args, selected};

fn main() -> std::io::Result<()> {
    let filter = args();
    let mut out = std::io::stdout().lock();
    let name = "git-fixtures/large repo: generate 10k commits, cold cache (target < 10 s)";
    if selected(name, &filter) {
        let env = IsolatedGitEnv::new();
        Bench::new(name)
            .iterations(3)
            .warmup(0)
            .target(Duration::from_secs(10))
            .run(&mut out, || {
                // A fresh cache per iteration, so every generation is cold.
                let cache = tempfile::Builder::new()
                    .prefix("fx-bench-cache-")
                    .tempdir()
                    .unwrap();
                let info = LargeRepoGenerator::generate_with_info(
                    &LargeRepoOptions {
                        commits: 10_000,
                        branches: 20,
                        files: 500,
                        seed: 42,
                        cache_dir: cache.path().to_path_buf(),
                    },
                    &env,
                )
                .expect("generated");
                assert!(!info.cache_hit);
            })?;
    }
    Ok(())
}

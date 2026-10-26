//! Benchmarks (B) of the read engine on real git. Each prints `gitaverse-bench` protocol lines
//! (`cargo xtask bench -p gitaverse-git-read`).
//!
//! - Port of `read/graph-source.bench.ts`: the graph source streams a large history (100k
//!   commits; 1M with `GITAVERSE_TEST_LARGE=1`) from a repository with a commit-graph, as the
//!   graph service arranges. Targets: the first batch in < 100 ms, and flat memory while the
//!   records stream through (batches are dropped, as the graph service does after appending
//!   them to the store): the resident-set growth is reported as a metric (Linux). Generated
//!   repositories are cached under `.cache/repos/`, as in TypeScript.
//! - The time budget of `read-engine.int.test.ts` "lists 10k tags in under a second", which
//!   gating tests no longer assert (ADR-0003): `refs.list` over 10,001 refs in < 1 s.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use gitaverse_domain::{RepositoryInfo, Revspec};
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{
    CommitOptions, GitCallOptions, IsolatedGitEnv, LargeRepoGenerator, LargeRepoOptions, Repo,
    RepoFixture,
};
use gitaverse_git_read::GitCliReadEngine;
use gitaverse_git_read::test_support::{IntEngineOptions, IntStack, StackPorts};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{GraphQuery, RefListOptions};
use gitaverse_test_support::bench::{Bench, Metric, args, resident_bytes, selected};
use gitaverse_test_support::workspace_root;

fn stack(env: &IsolatedGitEnv) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let ports = StackPorts {
        env: Arc::new(RealEnv::new(env.env().clone())),
        fs: Arc::new(RealFileSystem),
        spawner: Arc::new(spawner),
        clock: Arc::new(clock),
    };
    let git = PathBuf::from(env.git_program());
    let preferred = git
        .is_absolute()
        .then(|| git.to_string_lossy().into_owned());
    smol::block_on(IntStack::locate(ports, preferred.as_deref(), env.env()))
}

fn engine_for(env: &IsolatedGitEnv, repo: &Repo) -> (GitCliReadEngine, RepositoryInfo) {
    let engine = stack(env).engine(IntEngineOptions::default());
    let info = smol::block_on(
        engine
            .discovery
            .discover(repo.path(), &CallOptions::default()),
    )
    .expect("discovered");
    (engine, info)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a byte count far below 2^52 reported as a metric"
)]
fn bytes_metric(name: &str, bytes: u64) -> Metric {
    Metric {
        name: name.to_owned(),
        value: bytes as f64,
        unit: "B".to_owned(),
        max: None,
    }
}

fn graph_source(out: &mut impl std::io::Write, filter: &[String]) -> std::io::Result<()> {
    let commits: u32 = if std::env::var("GITAVERSE_TEST_LARGE").is_ok_and(|v| v == "1") {
        1_000_000
    } else {
        100_000
    };
    let first_name = format!("git-read/graph source: stream {commits} commits, first batch");
    let total_name = format!("git-read/graph source: stream {commits} commits, whole stream");
    if !selected(&first_name, filter) && !selected(&total_name, filter) {
        return Ok(());
    }
    let env = IsolatedGitEnv::new();
    let repo = LargeRepoGenerator::generate(
        &LargeRepoOptions {
            commits,
            branches: 4,
            files: 200,
            seed: 1,
            cache_dir: workspace_root().join(".cache/repos"),
        },
        &env,
    )
    .expect("large repository");
    // With a commit-graph (generation numbers) git emits a topological walk incrementally;
    // without one it must walk the whole history before the first record.
    repo.git(&["commit-graph", "write", "--reachable"])
        .expect("commit-graph");
    let (engine, info) = engine_for(&env, &repo);
    let query = GraphQuery {
        include: vec![Revspec::parse("main").unwrap()],
        order: GraphOrder::Topo,
        ..GraphQuery::default()
    };
    let mut firsts = Vec::new();
    let mut totals = Vec::new();
    let mut growth = 0;
    for iteration in 0..4 {
        let before = resident_bytes().unwrap_or(0);
        let mut peak = before;
        let started = Instant::now();
        let mut first = None;
        let mut count = 0;
        let stream = engine.graph.stream(&info, &query, &CallOptions::default());
        let completion = stream.completion();
        smol::block_on(stream.for_each(|batch| {
            first.get_or_insert_with(|| started.elapsed());
            count += batch.count;
            peak = peak.max(resident_bytes().unwrap_or(0));
        }));
        smol::block_on(completion).expect("the stream completes");
        assert_eq!(count, commits as usize, "streamed {count} commits");
        // The first iteration warms up the pools and the page cache.
        if iteration > 0 {
            firsts.push(first.unwrap_or_default());
            totals.push(started.elapsed());
            growth = growth.max(peak.saturating_sub(before));
        }
    }
    let first = Bench::new(first_name)
        .target(Duration::from_millis(100))
        .record(&firsts);
    Bench::emit(out, &first)?;
    let mut total = Bench::new(total_name).record(&totals);
    if resident_bytes().is_some() {
        total
            .metrics
            .push(bytes_metric("peak resident growth", growth));
    }
    Bench::emit(out, &total)?;
    smol::block_on(engine.dispose());
    Ok(())
}

fn refs_10k_tags(out: &mut impl std::io::Write, filter: &[String]) -> std::io::Result<()> {
    let name = "git-read/refs: list 10k tags (target < 1 s)";
    if !selected(name, filter) {
        return Ok(());
    }
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .build()
        .expect("repository");
    let oid = repo.oid("a").to_owned();
    let mut lines = String::new();
    for i in 0..10_000 {
        writeln!(lines, "create refs/tags/t{i:05} {oid}").unwrap();
    }
    repo.git_with(&["update-ref", "--stdin"], &GitCallOptions::stdin(lines))
        .expect("tags");
    let (engine, info) = engine_for(&env, &repo);
    Bench::new(name)
        .iterations(5)
        .target(Duration::from_secs(1))
        .run(out, || {
            let refs = smol::block_on(engine.refs.list(
                &info,
                &RefListOptions::default(),
                &CallOptions::default(),
            ))
            .expect("refs");
            assert_eq!(refs.len(), 10_001);
        })?;
    smol::block_on(engine.dispose());
    Ok(())
}

fn main() -> std::io::Result<()> {
    let filter = args();
    let mut out = std::io::stdout().lock();
    refs_10k_tags(&mut out, &filter)?;
    graph_source(&mut out, &filter)
}

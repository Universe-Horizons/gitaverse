//! Benchmarks (B) of the blame engine. They carry the time budgets of two TypeScript tests that
//! the gating tests no longer assert (ADR-0003, rust-coding-standards.md §10). Each prints one
//! `gitaverse-bench` protocol line (`cargo xtask bench -p gitaverse-git-blame`).
//!
//! - `porcelain_parser.test.ts` "parses a 200k-line file in many small hunks quickly": 100,000
//!   two-line hunks of one commit, pushed in about 2,000 chunks, in < 5 s.
//! - `blame.int.test.ts` "large file: 30,000 lines alternating between two commits": blaming
//!   it with real git through the engine in < 30 s.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt;
use gitaverse_domain::{RepoRelativePath, Revspec};
use gitaverse_git_blame::{BlameOptions, BlamePorcelainParser, BlamePort, GitCliBlameDeps};
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RepoFixture};
use gitaverse_git_parsers::StreamingParser;
use gitaverse_git_read::CapabilitiesOverride;
use gitaverse_git_read::test_support::{IntStack, StackPorts};
use gitaverse_kernel::CallOptions;
use gitaverse_test_support::bench::{Bench, args, selected};

const OID: &str = "1111111111111111111111111111111111111111";

/// `git blame --porcelain` of 100,000 two-line hunks of one commit.
fn porcelain_200k_lines() -> String {
    let mut out = String::new();
    for i in 0..100_000u32 {
        let (start, a, b) = (1 + 2 * i, 2 * i, 2 * i + 1);
        writeln!(out, "{OID} {start} {start} 2").unwrap();
        if i == 0 {
            out.push_str(
                "author A U Thor\nauthor-mail <author@example.com>\nauthor-time 1700000000\n\
                 author-tz +0000\ncommitter C O Mitter\ncommitter-mail <committer@example.com>\n\
                 committer-time 1700000000\ncommitter-tz +0000\nsummary one\nfilename f.txt\n",
            );
        }
        writeln!(out, "\tline {a}").unwrap();
        writeln!(out, "{OID} {} {}", start + 1, start + 1).unwrap();
        writeln!(out, "\tline {b}").unwrap();
    }
    out
}

fn parse_200k(out: &mut impl std::io::Write, filter: &[String]) -> std::io::Result<()> {
    let name = "git-blame/porcelain parser: 200k lines in 100k hunks (target < 5 s)";
    if !selected(name, filter) {
        return Ok(());
    }
    let text = porcelain_200k_lines();
    let bytes = text.as_bytes();
    Bench::new(name)
        .iterations(3)
        .target(Duration::from_secs(5))
        .run(out, || {
            let mut p = BlamePorcelainParser::new();
            let mut n = 0;
            for chunk in bytes.chunks(997) {
                n += p.push(chunk).len();
            }
            n += p.end().unwrap().len();
            assert_eq!(n, 100_000);
        })?;
    Ok(())
}

fn blame_30k(out: &mut impl std::io::Write, filter: &[String]) -> std::io::Result<()> {
    let name = "git-blame/blame a 30k-line file alternating between two commits (target < 30 s)";
    if !selected(name, filter) {
        return Ok(());
    }
    let n = 30_000;
    let a: Vec<String> = (0..n).map(|i| format!("line {i} original")).collect();
    let b: Vec<String> = a
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i % 2 == 1 {
                format!("line {i} changed")
            } else {
                l.clone()
            }
        })
        .collect();
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit(
            "a",
            CommitOptions::with_files([("f.txt", format!("{}\n", a.join("\n")))]),
        )
        .commit(
            "b",
            CommitOptions::with_files([("f.txt", format!("{}\n", b.join("\n")))]),
        )
        .build()
        .expect("repository");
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
    let stack = smol::block_on(IntStack::locate(ports, preferred.as_deref(), env.env()));
    let read = stack.engine(gitaverse_git_read::test_support::IntEngineOptions::default());
    let info = smol::block_on(
        read.discovery
            .discover(repo.path(), &CallOptions::default()),
    )
    .expect("discovered");
    let blame = gitaverse_git_blame::create_git_cli_blame(GitCliBlameDeps {
        installation: stack.installation.clone(),
        executor: Arc::new(stack.executor.clone()),
        fs: Arc::clone(&stack.ports.fs),
        clock: Arc::clone(&stack.ports.clock),
        capabilities_override: CapabilitiesOverride::default(),
        // No cache: every iteration runs git.
        cache_max_bytes: Some(0),
    });
    let head = Revspec::parse("HEAD").unwrap();
    let path = RepoRelativePath::parse("f.txt").unwrap();
    Bench::new(name)
        .iterations(3)
        .target(Duration::from_secs(30))
        .run(out, || {
            let stream = blame.blame(
                &info,
                &head,
                &path,
                &BlameOptions::default(),
                &CallOptions::default(),
            );
            let completion = stream.completion();
            let hunks: Vec<_> = smol::block_on(stream.collect());
            smol::block_on(completion).expect("blamed");
            assert_eq!(hunks.len(), n);
        })?;
    smol::block_on(read.dispose());
    Ok(())
}

fn main() -> std::io::Result<()> {
    let filter = args();
    let mut out = std::io::stdout().lock();
    parse_200k(&mut out, &filter)?;
    blame_30k(&mut out, &filter)
}

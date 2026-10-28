//! Golden corpus (ADR-0003 layer G; port of `remote/progress-parser.golden.test.ts`) of
//! `--progress` stderr: real captures from git (clone, fetch, push over the file transport;
//! temporary paths rewritten to `/tmp/fx`) plus transcribed samples of what local git cannot
//! produce (a TERM-enabled sideband with `ESC[K`, Windows CRLF, the Git LFS filter meter). Every
//! input is also fed through `chunked_variants`.
//!
//! The corpus is in `tests/golden/remote/` of this crate.
//! `GOLDEN_RECORD=1` re-records it with real git (`cargo xtask golden-record`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

use std::path::Path;

use gitaverse_git_fixtures::{
    CommitOptions, GitCallOptions, IsolatedGitEnv, RemoteOptions, Repo, RepoFixture,
};
use gitaverse_git_parsers::StreamingParser;
use gitaverse_git_remote::ProgressParser;
use gitaverse_ports::ProgressEvent;
use gitaverse_testing::golden::{
    GoldenOptions, chunked_variants, golden_dir, record_golden, verify_golden,
};

fn files(n: usize, salt: &str) -> CommitOptions {
    let mut o = CommitOptions::default();
    for i in 0..n {
        o = o.file(
            format!("dir{}/f{i}.txt", i % 4),
            format!("{salt} {}\n", "x".repeat(i * 7)),
        );
    }
    o
}

/// Runs `produce` with a fresh isolated environment and normalises temporary paths.
fn capture(produce: impl FnOnce(&IsolatedGitEnv) -> String) -> Vec<u8> {
    let env = IsolatedGitEnv::new();
    let root = env.root().to_string_lossy().into_owned();
    produce(&env).replace(&root, "/tmp/fx").into_bytes()
}

fn source(env: &IsolatedGitEnv) -> Repo {
    RepoFixture::in_env(env)
        .commit("a", files(24, "one"))
        .commit("b", files(24, "two"))
        .remote("origin", RemoteOptions::default())
        .build()
        .expect("the source repository")
}

fn origin(repo: &Repo) -> String {
    repo.remotes()
        .get("origin")
        .expect("origin")
        .to_string_lossy()
        .into_owned()
}

fn parent(repo: &Repo) -> &Path {
    repo.path().parent().expect("a parent")
}

fn suffixed(repo: &Repo, suffix: &str) -> String {
    format!("{}{suffix}", repo.path().display())
}

fn produce(name: &str) -> Vec<u8> {
    match name {
        "clone-file-transport" => capture(|env| {
            let repo = source(env);
            let url = format!("file://{}", origin(&repo));
            let dest = suffixed(&repo, "-clone");
            repo.git_with(
                &["clone", "--progress", &url, &dest],
                &GitCallOptions::cwd(parent(&repo)),
            )
            .expect("clone")
            .stderr
        }),
        "fetch-unpacking" => capture(|env| {
            let repo = source(env);
            let other = suffixed(&repo, "-other");
            repo.git_with(
                &["clone", "-q", &origin(&repo), &other],
                &GitCallOptions::cwd(parent(&repo)),
            )
            .expect("clone");
            for i in 0..6 {
                repo.write_file(&format!("more/m{i}.txt"), format!("more {i}\n"))
                    .expect("write");
            }
            repo.git(&["add", "more"]).expect("add");
            repo.git(&["commit", "-q", "-m", "more"]).expect("commit");
            repo.git(&["push", "-q", "origin", "main"]).expect("push");
            repo.git_with(
                &["fetch", "--progress", "origin"],
                &GitCallOptions::cwd(&other),
            )
            .expect("fetch")
            .stderr
        }),
        "push-new-branch" => capture(|env| {
            let repo = source(env);
            repo.write_file("new.txt", "new\n").expect("write");
            repo.git(&["add", "new.txt"]).expect("add");
            repo.git(&["commit", "-q", "-m", "new"]).expect("commit");
            repo.git(&[
                "push",
                "--progress",
                "--porcelain",
                "origin",
                "HEAD:refs/heads/topic",
            ])
            .expect("push")
            .stderr
        }),
        "sideband-ansi-crlf" => concat!(
            "remote: Enumerating objects: 12, done.\u{1b}[K\r\n",
            "remote: Counting objects:  50% (6/12)\u{1b}[K\rremote: Counting objects: 100% (12/12)\u{1b}[K\rremote: Counting objects: 100% (12/12), done.\u{1b}[K\r\n",
            "remote: Compressing objects: 100% (8/8), done.\u{1b}[K\r\n",
            "remote: Total 12 (delta 2), reused 0 (delta 0), pack-reused 0\u{1b}[K\r\n",
            "Unpacking objects:  50% (6/12)\rUnpacking objects: 100% (12/12), 1.05 KiB | 538.00 KiB/s, done.\r\n",
            "From https://example.com/team/ünïcødé.git\r\n",
            " * [new branch]      main       -> origin/main\r\n",
        )
        .as_bytes()
        .to_vec(),
        "lfs-filtering" => concat!(
            "Updating files: 100% (3/3), done.\n",
            "Filtering content:  50% (1/2), 1.00 MiB | 512.00 KiB/s\r",
            "Filtering content: 100% (2/2), 2.00 MiB | 1.00 MiB/s\r",
            "Filtering content: 100% (2/2), 2.00 MiB | 1.00 MiB/s, done.\n",
        )
        .as_bytes()
        .to_vec(),
        other => panic!("unknown golden case {other}"),
    }
}

const CASES: [&str; 5] = [
    "clone-file-transport",
    "fetch-unpacking",
    "push-new-branch",
    "sideband-ansi-crlf",
    "lfs-filtering",
];

fn parse_chunks<C: AsRef<[u8]>>(chunks: &[C]) -> Vec<ProgressEvent> {
    let mut p = ProgressParser::new();
    let mut out = Vec::new();
    for c in chunks {
        out.extend(p.push(c.as_ref()));
    }
    out.extend(p.end().expect("never fails"));
    out
}

/// The corpus root, `tests/golden/remote/`.
fn corpus_dir() -> std::path::PathBuf {
    golden_dir(env!("CARGO_MANIFEST_DIR"), "remote")
}

fn check(name: &str) {
    let opts = GoldenOptions::from_env(corpus_dir());
    let golden = format!("progress/{name}");
    let input = record_golden(&golden, || produce(name), &opts);
    let events = parse_chunks(&[&input]);
    verify_golden(&golden, &events, &opts);
    for (i, chunks) in chunked_variants(&input, 1).iter().enumerate() {
        assert_eq!(parse_chunks(chunks), events, "{name}: chunking {i}");
    }
}

#[test]
fn clone_file_transport_matches_its_expectation_for_every_chunking() {
    check(CASES[0]);
}

#[test]
fn fetch_unpacking_matches_its_expectation_for_every_chunking() {
    check(CASES[1]);
}

#[test]
fn push_new_branch_matches_its_expectation_for_every_chunking() {
    check(CASES[2]);
}

#[test]
fn sideband_ansi_crlf_matches_its_expectation_for_every_chunking() {
    check(CASES[3]);
}

#[test]
fn lfs_filtering_matches_its_expectation_for_every_chunking() {
    check(CASES[4]);
}

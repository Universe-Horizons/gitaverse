//! Port of `pool/cat-file-pool.int.test.ts`: the `cat-file --batch-command` pool against real
//! git, for SHA-1 and SHA-256 repositories.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{IntStack, Repo, files, int_stack};
use gitaverse_domain::ObjectFormat;
use gitaverse_git_exec::{CatFileBatchPool, CatFileBatchPoolOptions, GitRunner, ObjectReadOptions};
use gitaverse_git_fixtures::TagOptions;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_test_support::git_env::IsolatedGitEnv;

fn pool(stack: &IntStack, repo: &Repo, max: usize, idle_ms: u64, inline: u64) -> CatFileBatchPool {
    let runner: Arc<dyn GitRunner> = Arc::new(stack.executor.clone());
    CatFileBatchPool::new(
        runner,
        &repo.info("fixture"),
        CatFileBatchPoolOptions {
            max,
            idle: Duration::from_millis(idle_ms),
            inline_max_bytes: inline,
            installation: stack.installation.clone(),
            clock: Arc::new(stack.clock.clone()),
            max_body_bytes: None,
        },
    )
    .unwrap()
}

fn default_pool(stack: &IntStack, repo: &Repo) -> CatFileBatchPool {
    pool(stack, repo, 2, 60_000, 1024 * 1024)
}

fn cat_file(repo: &Repo, args: &[&str]) -> Vec<u8> {
    let mut all = vec!["cat-file"];
    all.extend_from_slice(args);
    repo.git(&all).stdout
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim().to_owned()
}

fn objects_repo(env: &IsolatedGitEnv, format: ObjectFormat) -> Repo {
    let repo = Repo::build_with_format(env, format, |b| {
        b.commit(
            "a",
            files(&[
                ("a.txt", b"alpha\n"),
                ("dir/ünï code.txt", "ü\r\n".as_bytes()),
                ("empty.txt", b""),
            ]),
        )
        .commit("b", files(&[("b.txt", b"beta\n")]))
        .tag(
            "v1",
            TagOptions {
                at: Some("b".to_owned()),
                ..TagOptions::annotated("release")
            },
        )
    });
    // `binary()` of the TypeScript fixture writes without staging; committed separately.
    repo.write("bin.dat", [0u8, 10, 13, 255, 0, 1]);
    repo.git(&["add", "bin.dat"]);
    repo.git(&["commit", "-qm", "bin"]);
    repo
}

fn round_trips(format: ObjectFormat) {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = objects_repo(&env, format);
    let p = default_pool(&stack, &repo);
    for spec in [
        "HEAD",
        "HEAD^{tree}",
        "HEAD:a.txt",
        "HEAD:dir/ünï code.txt",
        "HEAD:empty.txt",
        "HEAD:bin.dat",
        "v1",
        "HEAD:dir",
    ] {
        let r = smol::block_on(p.read(spec, ObjectReadOptions::default(), &CallOptions::default()))
            .unwrap();
        let oid = text(&repo.git(&["rev-parse", "--verify", spec]).stdout);
        let kind = text(&cat_file(&repo, &["-t", spec]));
        let size: u64 = text(&cat_file(&repo, &["-s", spec])).parse().unwrap();
        let body = cat_file(&repo, &[&kind, spec]);
        assert_eq!(r.object_type, kind, "{spec}");
        assert_eq!(r.size, size, "{spec}");
        assert_eq!(r.body, body, "{spec}");
        assert!(!r.truncated);
        assert_eq!(r.oid.as_str(), oid);
        assert_eq!(
            r.oid.as_str().len(),
            if format == ObjectFormat::Sha1 { 40 } else { 64 }
        );
        let info = smol::block_on(p.info(spec, &CallOptions::default())).unwrap();
        assert_eq!(
            (info.oid, info.object_type, info.size),
            (r.oid, r.object_type, r.size)
        );
    }
    assert_eq!(
        smol::block_on(p.info("HEAD:missing.txt", &CallOptions::default()))
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    assert_eq!(p.stats().spawned, 1);
    smol::block_on(p.dispose());
}

#[test]
#[ignore = "real-git"]
fn round_trips_commits_trees_blobs_and_tags_sha1() {
    round_trips(ObjectFormat::Sha1);
}

#[test]
#[ignore = "real-git"]
fn round_trips_commits_trees_blobs_and_tags_sha256() {
    round_trips(ObjectFormat::Sha256);
}

fn concurrent(format: ObjectFormat) {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = objects_repo(&env, format);
    let p = pool(&stack, &repo, 2, 60_000, 1024 * 1024);
    let ex = smol::LocalExecutor::new();
    let tasks: Vec<_> = (0..30)
        .map(|i| {
            let spec = match i % 3 {
                0 => "HEAD:a.txt",
                1 => "HEAD:b.txt",
                _ => "HEAD",
            };
            let p = p.clone();
            ex.spawn(async move {
                p.read(spec, ObjectReadOptions::default(), &CallOptions::default())
                    .await
            })
        })
        .collect();
    let results = smol::block_on(ex.run(async {
        let mut out = Vec::new();
        for t in tasks {
            out.push(t.await);
        }
        out
    }));
    for r in results {
        assert!(r.is_ok(), "{r:?}");
    }
    assert!(p.stats().spawned <= 2);
    smol::block_on(p.dispose());
}

#[test]
#[ignore = "real-git"]
fn serves_concurrent_requests_with_at_most_max_processes_sha1() {
    concurrent(ObjectFormat::Sha1);
}

#[test]
#[ignore = "real-git"]
fn serves_concurrent_requests_with_at_most_max_processes_sha256() {
    concurrent(ObjectFormat::Sha256);
}

#[test]
#[ignore = "real-git"]
fn streams_objects_above_the_inline_threshold_capped() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| {
        b.commit("base", files(&[("x.txt", b"x\n")]))
            .large_file("big.bin", 200_000)
    });
    repo.git(&["add", "big.bin"]);
    repo.git(&["commit", "-qm", "big"]);
    let p = pool(&stack, &repo, 2, 60_000, 1000);
    let full = smol::block_on(p.read(
        "HEAD:big.bin",
        ObjectReadOptions {
            max_bytes: Some(1_000_000),
        },
        &CallOptions::default(),
    ))
    .unwrap();
    assert_eq!(full.body.len(), 200_000);
    assert_eq!(
        full.body[..64],
        cat_file(&repo, &["blob", "HEAD:big.bin"])[..64]
    );
    let capped = smol::block_on(p.read(
        "HEAD:big.bin",
        ObjectReadOptions {
            max_bytes: Some(5000),
        },
        &CallOptions::default(),
    ))
    .unwrap();
    assert_eq!(capped.body.len(), 5000);
    assert!(capped.truncated);
    smol::block_on(p.dispose());
}

#[test]
#[ignore = "real-git"]
fn idle_processes_exit_on_their_own() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| b.commit("base", files(&[("x.txt", b"x\n")])));
    let p = pool(&stack, &repo, 2, 50, 1024 * 1024);
    smol::block_on(p.info("HEAD", &CallOptions::default())).unwrap();
    assert_eq!(p.stats().processes, 1);
    assert!(common::eventually(Duration::from_secs(5), || {
        p.stats().processes == 0 && stack.scheduler.stats().running == 0
    }));
    smol::block_on(p.info("HEAD", &CallOptions::default())).unwrap();
    assert_eq!(p.stats().spawned, 2);
    smol::block_on(p.dispose());
}

// Rust-only: the pool's reap timer releases the scheduler slot of an idle-stopped process
// although nothing touches the pool again (no request, `stats()`, `dispose()` or `run`).
#[test]
#[ignore = "real-git"]
fn an_idle_stopped_process_frees_its_scheduler_slot_without_any_pool_call() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| b.commit("base", files(&[("x.txt", b"x\n")])));
    let p = pool(&stack, &repo, 1, 50, 1024 * 1024);
    smol::block_on(p.info("HEAD", &CallOptions::default())).unwrap();
    assert_eq!(stack.scheduler.stats().running, 1);
    assert!(common::eventually(Duration::from_secs(5), || {
        stack.scheduler.stats().running == 0
    }));
    smol::block_on(p.dispose());
}

#[test]
#[ignore = "real-git"]
fn cancel_mid_request_kills_and_evicts_the_pool_keeps_working() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| b.commit("base", files(&[("x.txt", b"x\n")])));
    let p = default_pool(&stack, &repo);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let r = smol::block_on(p.info("HEAD", &CallOptions::with_cancel(cancelled)));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    smol::block_on(p.info("HEAD", &CallOptions::default())).unwrap();
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let pending = p.read("HEAD:x.txt", ObjectReadOptions::default(), &opts);
    token.cancel();
    let res = smol::block_on(pending);
    assert!(
        res.as_ref()
            .map_or_else(|e| e.code() == ErrorCode::Cancelled, |_| true),
        "{res:?}"
    );
    smol::block_on(p.read(
        "HEAD:x.txt",
        ObjectReadOptions::default(),
        &CallOptions::default(),
    ))
    .unwrap();
    smol::block_on(p.dispose());
}

#[test]
#[ignore = "real-git"]
fn after_dispose_gc_prune_now_succeeds_pack_files_are_not_held_open() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| {
        b.commit("a", files(&[("a.txt", b"a\n")]))
            .commit("b", files(&[("b.txt", b"b\n")]))
    });
    repo.git(&["repack", "-adq"]);
    let p = pool(&stack, &repo, 3, 60_000, 1024 * 1024);
    let none = CallOptions::default();
    let (a, b) = smol::block_on(futures_lite::future::zip(
        p.read("HEAD:a.txt", ObjectReadOptions::default(), &none),
        futures_lite::future::zip(
            p.read("HEAD:b.txt", ObjectReadOptions::default(), &none),
            p.read("HEAD", ObjectReadOptions::default(), &none),
        ),
    ));
    a.unwrap();
    b.0.unwrap();
    b.1.unwrap();
    smol::block_on(p.dispose());
    assert_eq!(p.stats().processes, 0);
    repo.git(&["commit", "--allow-empty", "-qm", "c"]);
    let gc = repo.git_any(&["gc", "--prune=now", "--quiet"]);
    assert_eq!(gc.code, 0, "{}", gc.stderr);
    assert_eq!(
        smol::block_on(p.info("HEAD", &CallOptions::default()))
            .unwrap_err()
            .code(),
        ErrorCode::Cancelled
    );
}

//! Benchmark (B) of interactive reads during background fetches, port of
//! `remote/auto-fetch.bench.ts`: the latency of a working-tree status read (as a diff view does)
//! while 30 background fetches run against a local bare remote that holds every fetch for
//! 0.2 s. Fetches run outside the repository write lock, so the read's p95 should stay close to
//! an idle repository's. No target: `cargo xtask bench` compares it with the baseline. Prints
//! one `gitaverse-bench` protocol line (`cargo xtask bench -p gitaverse-app-remote`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "benchmark setup on a real fixture repository"
)]

use std::sync::Arc;

use gitaverse_app_commands::RunOptions;
use gitaverse_app_remote::{FetchCallOptions, FetchRequest, NetworkCallOptions};
use gitaverse_application_testing::remote::{RemoteStackOptions, open_remote_stack};
use gitaverse_domain::UntrackedMode;
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture};
use gitaverse_kernel::{CallOptions, Priority};
use gitaverse_ports::StatusOptions;
use gitaverse_test_support::bench::{Bench, selected};

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    let name = "remote/interactive reads during 30 auto-fetches: working-tree status read";
    if !selected(name, &args) {
        return Ok(());
    }
    let mut out = std::io::stdout().lock();
    let env = IsolatedGitEnv::new();
    let stack = smol::block_on(open_remote_stack(
        RepoFixture::in_env(&env)
            .commit(
                "a",
                CommitOptions::with_files([("a.txt", "a\n"), ("b.txt", "b\n")]),
            )
            .remote("origin", RemoteOptions::default()),
        RemoteStackOptions::default(),
    ));
    // Each fetch holds the remote for a moment, like a slow network.
    stack.git_in(
        &[
            "config",
            "remote.origin.uploadpack",
            "sleep 0.2; git upload-pack",
        ],
        None,
    );
    let fetching = {
        let (fetch, session) = (Arc::clone(&stack.remote.fetch), Arc::clone(&stack.session));
        std::thread::spawn(move || {
            let o = FetchCallOptions {
                network: NetworkCallOptions {
                    run: RunOptions::from(CallOptions {
                        priority: Some(Priority::Background),
                        ..CallOptions::default()
                    }),
                    on_progress: None,
                },
                record: false,
            };
            for _ in 0..30 {
                let _fetched = smol::block_on(fetch.fetch(&session, &FetchRequest::default(), &o));
            }
        })
    };
    let status = StatusOptions {
        untracked: UntrackedMode::Normal,
        ignored: false,
        paths: Vec::new(),
    };
    let interactive = CallOptions {
        priority: Some(Priority::Interactive),
        ..CallOptions::default()
    };
    Bench::new(name).iterations(60).run(&mut out, || {
        let session = &stack.session;
        smol::block_on(session.lock.worktree_read(
            |cancel| {
                let (status, session) = (&status, session);
                async move {
                    session
                        .engine
                        .status
                        .status(
                            &session.info,
                            status,
                            &CallOptions {
                                cancel,
                                priority: Some(Priority::Interactive),
                                ..CallOptions::default()
                            },
                        )
                        .await
                }
            },
            &interactive,
        ))
        .expect("a status read")
    })?;
    fetching.join().expect("the background fetches");
    smol::block_on(stack.dispose());
    drop(env);
    Ok(())
}

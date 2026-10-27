//! The real engines of `git-engine.ts`, `remote-engine.ts` and `rewrite-engine.ts` on fixture
//! repositories. TS has no test of its own for them (its consumers' integration tests cover
//! them); these Rust tests check the wiring the consumers rely on.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use futures_lite::StreamExt;
use gitaverse_app_session::EngineFactory;
use gitaverse_application_testing::{
    RealGitEngineOptions, RealRemoteEngineOptions, RealRewriteEngineOptions, RepoBuilder,
    real_blame, real_git_engine_factory, real_remote_engine, real_rewrite_engine,
};
use gitaverse_domain::{RepoRelativePath, Revspec};
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::BlameOptions;

#[test]
#[ignore = "real-git"]
fn the_factory_discovers_hands_out_tracked_engines_and_disposes_them() {
    let env = IsolatedGitEnv::new();
    // `RepoBuilder` (TS `RepoBuilder`) builds a `RepoFixtureBuilder`.
    let repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .build_repo()
        .unwrap();
    smol::block_on(async {
        let o = CallOptions::default();
        let factory = real_git_engine_factory(&repo, RealGitEngineOptions::default())
            .await
            .unwrap();
        assert_eq!(factory.installation.env, *repo.env());
        let info = factory.discover(repo.path(), &o).await.unwrap();
        assert_eq!(
            info.worktree.as_ref().unwrap().as_str(),
            repo.path().to_string_lossy()
        );
        let engine = factory.create(&info, &o).await.unwrap();
        assert!(engine.commit.is_some() && engine.ref_update.is_some());
        let head = engine
            .log
            .rev_parse(&info, &Revspec::parse("HEAD").unwrap(), &o)
            .await
            .unwrap();
        assert_eq!(head.as_str(), repo.oid("a"));
        let second = factory.engine();
        assert_eq!(factory.open_engines(), 2);
        engine.dispose().await;
        assert_eq!(factory.open_engines(), 1);
        factory.dispose().await;
        assert_eq!(factory.open_engines(), 0);
        drop(second);
        // The installation is located once per executable: a second factory reuses it.
        let again = real_git_engine_factory(&env, RealGitEngineOptions::default())
            .await
            .unwrap();
        assert_eq!(
            again.installation.executable,
            factory.installation.executable
        );
        again.dispose().await;
    });
}

/// An askpass starter that refuses every session.
struct RefusingStarter;

impl gitaverse_ports::AskpassStarterPort for RefusingStarter {
    fn start<'a>(
        &'a self,
        _handler: gitaverse_ports::AskpassHandler,
        _opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<
        'a,
        gitaverse_kernel::Result<std::sync::Arc<dyn gitaverse_ports::AskpassSession>>,
    > {
        Box::pin(std::future::ready(Err(
            gitaverse_kernel::AppError::cancelled(),
        )))
    }
}

#[test]
#[ignore = "real-git"]
fn the_remote_engine_runs_on_the_factory_and_has_no_askpass_unless_given() {
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    smol::block_on(async {
        let o = CallOptions::default();
        let factory = real_git_engine_factory(&repo, RealGitEngineOptions::default())
            .await
            .unwrap();
        let info = factory.discover(repo.path(), &o).await.unwrap();
        let remote = real_remote_engine(&factory, RealRemoteEngineOptions::default());
        let remotes = remote.remote.list(&info, &o).await.unwrap();
        assert_eq!(
            remotes.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["origin"]
        );
        assert!(remote.askpass().is_none());
        let handler: gitaverse_ports::AskpassHandler =
            std::sync::Arc::new(|_request, _cancel| Box::pin(std::future::ready(Ok(None))));
        let e = remote.start_askpass(handler, &o).await.err().unwrap();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        // A given starter receives the prompts' handler.
        let with = real_remote_engine(
            &factory,
            RealRemoteEngineOptions {
                askpass: Some(std::sync::Arc::new(RefusingStarter)),
                ..RealRemoteEngineOptions::default()
            },
        );
        assert!(with.askpass().is_some());
        let handler: gitaverse_ports::AskpassHandler =
            std::sync::Arc::new(|_request, _cancel| Box::pin(std::future::ready(Ok(None))));
        let e = with.start_askpass(handler, &o).await.err().unwrap();
        assert_eq!(e.code(), ErrorCode::Cancelled);
        factory.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn the_rewrite_engine_and_blame_run_on_the_factory() {
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "one\ntwo\n")]))
        .commit("b", CommitOptions::with_files([("a.txt", "one\nTWO\n")]))
        .build()
        .unwrap();
    smol::block_on(async {
        let o = CallOptions::default();
        let factory = real_git_engine_factory(&repo, RealGitEngineOptions::default())
            .await
            .unwrap();
        let info = factory.discover(repo.path(), &o).await.unwrap();
        let rewrite = real_rewrite_engine(&factory, RealRewriteEngineOptions::default());
        assert_eq!(rewrite.conflicts.list(&info, &o).await.unwrap(), Vec::new());
        rewrite.dispose().await;
        let blame = real_blame(&factory);
        let hunks: Vec<_> = gitaverse_ports::BlamePort::blame(
            &blame,
            &info,
            &Revspec::parse("HEAD").unwrap(),
            &RepoRelativePath::parse("a.txt").unwrap(),
            &BlameOptions::default(),
            &o,
        )
        .collect()
        .await;
        let lines: usize = hunks.iter().map(|h| h.lines.len()).sum();
        assert_eq!(lines, 2);
        assert_eq!(hunks.last().unwrap().oid.as_str(), repo.oid("b"));
        factory.dispose().await;
    });
}

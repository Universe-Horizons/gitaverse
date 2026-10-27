//! Port of `test-session.int.test.ts`: `create_test_session` over a real fixture repository
//! without a model or engine. The repository is snapshotted (with file contents) into an
//! in-memory model whose derived state matches git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::sync::Arc;

use gitaverse_application_testing::{
    SessionRepo, TestSessionOptions, create_test_session, read_model_of_repo,
};
use gitaverse_git_fixtures::{
    CommitOptions, HeadKind, IsolatedGitEnv, Repo, RepoFixture, with_external_git,
};

/// Fields drop in order: the repository before its environment.
struct Fixture {
    repo: Arc<Repo>,
    _env: IsolatedGitEnv,
}

fn fixture() -> Fixture {
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit(
            "a",
            CommitOptions::with_files([("a.txt", "a\n"), ("run.sh", "#!/bin/sh\n")]),
        )
        .commit(
            "same-tree",
            CommitOptions {
                allow_empty: true,
                ..CommitOptions::default()
            },
        )
        .commit("b", CommitOptions::with_files([("dir/b é.txt", "b\r\n")]))
        .build()
        .unwrap();
    // A non-default mode, made outside the builder (which has no mode option).
    with_external_git(&repo, |git| {
        git(&["update-index", "--chmod=+x", "run.sh"])?;
        git(&["commit", "-m", "exec"])
    })
    .unwrap();
    Fixture {
        repo: Arc::new(repo),
        _env: env,
    }
}

fn text(b: Option<&Vec<u8>>) -> String {
    String::from_utf8_lossy(b.map_or(&[][..], Vec::as_slice)).into_owned()
}

#[test]
#[ignore = "real-git"]
fn read_model_of_repo_loads_every_file_of_every_commit_sharing_listings_between_commits_with_one_tree()
 {
    let f = fixture();
    let repo = &f.repo;
    let model = read_model_of_repo(repo).unwrap();
    let data = model.data();
    let a = repo.oid("a");
    let same_tree = repo.oid("same-tree");
    let tree_of = |oid: &str| {
        data.commits
            .iter()
            .find(|c| c.oid.as_str() == oid)
            .map(|c| c.tree.clone())
    };
    assert_eq!(tree_of(same_tree), tree_of(a));
    assert_eq!(text(data.blobs.get(&format!("{a}:a.txt"))), "a\n");
    assert_eq!(text(data.blobs.get(&format!("{same_tree}:a.txt"))), "a\n");
    assert!(!data.blobs.contains_key(&format!("{a}:dir/b é.txt")));
    assert_eq!(
        text(data.blobs.get(&format!("{}:dir/b é.txt", repo.oid("b")))),
        "b\r\n"
    );
    let head = repo.state().unwrap().head.oid.unwrap();
    assert_eq!(
        data.modes
            .get(&format!("{head}:run.sh"))
            .map(String::as_str),
        Some("100755")
    );
    assert!(!data.modes.contains_key(&format!("{head}:a.txt")));
}

#[test]
#[ignore = "real-git"]
fn create_test_session_with_repo_derives_the_same_observable_state_as_the_real_repository() {
    let f = fixture();
    smol::block_on(async {
        let s = create_test_session(TestSessionOptions {
            repo: Some(Arc::clone(&f.repo) as Arc<dyn SessionRepo>),
            ..TestSessionOptions::default()
        })
        .await
        .unwrap();
        assert!(s.read_model.is_some());
        assert!(std::ptr::eq(s.fixture().unwrap(), Arc::as_ptr(&f.repo)));
        assert_eq!(
            s.info.worktree.as_ref().unwrap().as_str(),
            f.repo.path().to_string_lossy()
        );
        assert_eq!(s.state_before, f.repo.state().unwrap());
        assert!(
            s.state_before
                .index
                .iter()
                .any(|l| l.starts_with("100755 "))
        );
        s.dispose().await;
    });
    // The caller's repository is not disposed with the session.
    assert_eq!(f.repo.state().unwrap().head.kind, HeadKind::Branch);
}

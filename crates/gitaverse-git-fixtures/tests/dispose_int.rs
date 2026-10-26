//! Port of `packages/git-fixtures/src/dispose.int.test.ts`: disposing a repository while a file
//! handle is open.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RepoFixture, skip_unless_os};

#[test]
#[ignore = "real-git"]
fn on_windows_retries_ebusy_until_the_handle_is_released() {
    if let Some(skip) = skip_unless_os(&["win32"]) {
        skip.report();
        return;
    }
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("held.txt", "1")]))
        .build()
        .unwrap();
    let handle = std::fs::File::open(repo.path().join("held.txt")).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(handle);
    });
    repo.dispose().unwrap();
    release.join().unwrap();
    assert!(!repo.path().exists());
}

#[test]
#[ignore = "real-git"]
fn on_posix_an_open_handle_does_not_prevent_removal() {
    if let Some(skip) = skip_unless_os(&["linux", "darwin"]) {
        skip.report();
        return;
    }
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("held.txt", "1")]))
        .build()
        .unwrap();
    let handle = std::fs::File::open(repo.path().join("held.txt")).unwrap();
    repo.dispose().unwrap();
    assert!(!repo.path().exists());
    drop(handle);
}

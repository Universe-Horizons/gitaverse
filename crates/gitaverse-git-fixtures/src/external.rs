//! Another tool changing the repository behind the application's back (port of `external.ts`).

use gitaverse_kernel::Result;

use crate::git_runner::{GitRunOptions, run_git_ok};
use crate::repo::Repo;

/// Chaos helper: simulates another tool (a terminal, an IDE) changing the repository behind the
/// application's back. `f` receives a function that runs `git <args>` in the repository with the
/// repository's isolated environment and the next counter date ([`Repo::next_date`], so external
/// commits stay deterministic), failing on a non-zero exit.
///
/// # Errors
///
/// Whatever `f` returns; a failing git command inside `f` is
/// [`ErrorCode::GitFailed`](gitaverse_kernel::ErrorCode::GitFailed).
pub fn with_external_git<T>(
    repo: &Repo,
    f: impl FnOnce(&dyn Fn(&[&str]) -> Result<()>) -> Result<T>,
) -> Result<T> {
    let git = |args: &[&str]| -> Result<()> {
        let date = repo.next_date();
        let mut env = repo.env().clone();
        env.insert("GIT_AUTHOR_DATE".to_owned(), date.clone());
        env.insert("GIT_COMMITTER_DATE".to_owned(), date);
        run_git_ok(
            repo.git_executable(),
            args,
            &GitRunOptions {
                cwd: Some(repo.path()),
                ..GitRunOptions::new(&env)
            },
        )
        .map(drop)
    };
    f(&git)
}

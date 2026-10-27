//! Helpers of the real-git integration tests (`*_int.rs`, `#[ignore = "real-git"]`): an isolated
//! git environment per test (TS shares one per file; Rust tests run in parallel) and the local
//! stack on a fixture repository built in it.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git test support: the tests read and write the fixture repositories with std::fs"
)]

use std::ops::Deref;

use gitaverse_app_commands::RunOptions;
use gitaverse_application_testing::local::{LocalStack, open_local_stack};
use gitaverse_git_fixtures::{IsolatedGitEnv, RepoFixture, RepoFixtureBuilder};

/// A local stack and the isolated environment its repository lives in (dropped last).
pub struct Stack {
    pub stack: LocalStack,
    pub env: IsolatedGitEnv,
}

impl Deref for Stack {
    type Target = LocalStack;

    fn deref(&self) -> &LocalStack {
        &self.stack
    }
}

impl Stack {
    /// Closes the sessions.
    pub async fn dispose(self) {
        self.stack.dispose().await;
    }
}

/// Opens a stack on the repository `build` makes from a fresh builder.
pub async fn open_with(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    let env = IsolatedGitEnv::new();
    let stack = open_local_stack(build(RepoFixture::in_env(&env))).await;
    Stack { stack, env }
}

/// `n` numbered lines (`line 1\n...`; TS `lines(n, tag)`).
pub fn lines(n: usize, tag: &str) -> String {
    use std::fmt::Write as _;
    (1..=n).fold(String::new(), |mut out, i| {
        let _infallible = writeln!(out, "{tag} {i}");
        out
    })
}

/// Default run options.
pub fn ro() -> RunOptions {
    RunOptions::default()
}

//! Shared fixtures of the `remote` module (feature `remote`), ported from
//! `packages/application/src/remote/__fixtures__/real.ts`: [`open_remote_stack`],
//! [`RemoteStack`], [`RemoteStackOptions`], [`other_clone`]/[`OtherClone`]. Used by the tests of
//! `gitaverse-app-remote` and `-integrations`. Owner: the porter of `gitaverse-app-remote`.
//!
//! Differences from TypeScript:
//!
//! - TS builds the remote engine with the root `realRemoteEngine` of this crate; so does
//!   [`real_remote_engine`] (a shorthand for the root item over a factory for one fixture
//!   repository).
//! - TS passes `engine.startAskpass` (the engine's askpass bridge with the TS helper script).
//!   The Rust bridge needs the helper program (`gitaverse-askpass`), which only the tests of
//!   `gitaverse-git-remote` can locate; tests that need prompts pass their own bridge in
//!   [`RemoteStackOptions::askpass`].
//! - The TS `git(args, cwd)` helper is [`RemoteStack::git_in`] (synchronous, trimmed stdout).

#![allow(
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test fixtures: a broken fixture is a failed test; the helpers write fixture files \
              with std::fs"
)]

use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_app_remote::{RemoteServices, RemoteServicesDeps, create_remote_services};
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{GitCallOptions, Repo, RepoFixtureBuilder};
use gitaverse_ports::{AskpassStarterPort, RemotePort, StallTimeout};

use crate::local::{LocalStack, open_local_stack};

/// The real remote engine (git CLI) for `repo`: the root [`crate::real_remote_engine`] over a
/// [`crate::real_git_engine_factory`] for the fixture environment, with `stall_timeout` as the
/// network watchdog (TS `realRemoteEngine(await realGitEngineFactory(repo), ...)`).
pub async fn real_remote_engine(repo: &Repo, stall_timeout: StallTimeout) -> Arc<dyn RemotePort> {
    let factory = crate::real_git_engine_factory(repo, crate::RealGitEngineOptions::default())
        .await
        .unwrap_or_else(|e| panic!("real_remote_engine: locate git: {}", e.message().fallback));
    crate::real_remote_engine(
        &factory,
        crate::RealRemoteEngineOptions {
            stall_timeout,
            askpass: None,
        },
    )
    .remote
}

/// Options of [`open_remote_stack`] (TS `RemoteStackOptions`).
#[derive(Clone, Default)]
pub struct RemoteStackOptions {
    /// How long a credential prompt waits for an answer.
    pub credential_timeout: Option<Duration>,
    /// The network watchdog.
    pub stall_timeout: StallTimeout,
    /// The askpass bridge (none: prompts fail with `AuthFailed`).
    pub askpass: Option<Arc<dyn AskpassStarterPort>>,
    /// Gives pull the real merge and rebase ports, as the host wires them (default: none, so a
    /// diverged pull is `Unsupported`).
    pub integrate: bool,
}

impl fmt::Debug for RemoteStackOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteStackOptions")
            .field("credential_timeout", &self.credential_timeout)
            .field("stall_timeout", &self.stall_timeout)
            .field("askpass", &self.askpass.is_some())
            .field("integrate", &self.integrate)
            .finish()
    }
}

/// The local operations stack (real git, real pipeline) plus the real remote engine, with every
/// remote handler registered (TS `RemoteStack`).
pub struct RemoteStack {
    /// The local stack (repository, session, executor, journal, local services).
    pub local: LocalStack,
    /// The remote services.
    pub remote: RemoteServices,
    /// The real remote port.
    pub port: Arc<dyn RemotePort>,
}

impl fmt::Debug for RemoteStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteStack")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl Deref for RemoteStack {
    type Target = LocalStack;

    fn deref(&self) -> &LocalStack {
        &self.local
    }
}

impl RemoteStack {
    /// Runs git in the fixture environment in `cwd` (default the repository) and returns its
    /// trimmed standard output (TS `git(args, cwd)`); panics when git fails.
    pub fn git_in(&self, args: &[&str], cwd: Option<&Path>) -> String {
        let o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
        let r = self
            .local
            .repo
            .git_with(args, &o)
            .unwrap_or_else(|e| panic!("git {args:?}: {}", e.message().fallback));
        String::from_utf8_lossy(&r.stdout).trim().to_owned()
    }

    /// `git rev-parse --verify -q <rev>`, or an empty string when it does not resolve.
    pub fn rev(&self, rev: &str) -> String {
        let r = self
            .local
            .repo
            .git_with(
                &["rev-parse", "--verify", "-q", rev],
                &GitCallOptions::expect_fail(),
            )
            .unwrap_or_else(|e| panic!("git rev-parse: {}", e.message().fallback));
        if r.code == 0 {
            String::from_utf8_lossy(&r.stdout).trim().to_owned()
        } else {
            String::new()
        }
    }

    /// The bare repository of the remote `name` (built by `RepoFixtureBuilder::remote`).
    pub fn bare(&self, name: &str) -> PathBuf {
        self.local
            .repo
            .remotes()
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("no remote {name}"))
    }

    /// Stops the remote services and closes every session.
    pub async fn dispose(self) {
        self.remote.dispose();
        self.local.dispose().await;
    }
}

/// Opens the stack on the repository `builder` makes (TS `openRemoteStack`).
pub async fn open_remote_stack(builder: RepoFixtureBuilder, o: RemoteStackOptions) -> RemoteStack {
    let local = open_local_stack(builder).await;
    let port = real_remote_engine(&local.repo, o.stall_timeout).await;
    let mut deps = RemoteServicesDeps::new(
        Arc::clone(&local.executor),
        Arc::clone(&port),
        Arc::new(RealClock::new()),
        Arc::new(RealFileSystem),
    );
    deps.askpass = o.askpass;
    deps.credential_timeout = o.credential_timeout;
    deps.stall_timeout = o.stall_timeout;
    if o.integrate {
        let factory =
            crate::real_git_engine_factory(&local.repo, crate::RealGitEngineOptions::default())
                .await
                .unwrap_or_else(|e| {
                    panic!("open_remote_stack: locate git: {}", e.message().fallback)
                });
        let rewrite =
            crate::real_rewrite_engine(&factory, crate::RealRewriteEngineOptions::default());
        deps.merge = Some(Arc::clone(&rewrite.merge));
        deps.rebase = Some(Arc::clone(&rewrite.rebase));
    }
    let remote = create_remote_services(&deps);
    for h in &remote.handlers {
        local
            .registry
            .register(Arc::clone(h))
            .expect("register a remote handler")
            .detach();
    }
    RemoteStack {
        local,
        remote,
        port,
    }
}

static CLONES: AtomicUsize = AtomicUsize::new(0);

/// A second working clone of a bare remote (another developer), for moving the remote on
/// (TS `otherClone`).
#[derive(Debug)]
pub struct OtherClone<'a> {
    /// The clone's directory.
    pub dir: PathBuf,
    stack: &'a RemoteStack,
    commits: AtomicUsize,
}

impl OtherClone<'_> {
    /// Commits `files` and pushes `branch` (default the current branch); returns the new
    /// commit.
    pub fn commit_and_push(&self, files: &[(&str, &str)], branch: Option<&str>) -> String {
        let n = self.commits.fetch_add(1, Ordering::SeqCst) + 1;
        for (p, c) in files {
            let path = self.dir.join(p);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, c).unwrap();
            self.git(&["add", "--", p]);
        }
        self.git(&["commit", "-q", "-m", &format!("other {n}")]);
        let target = branch.map_or_else(|| "HEAD".to_owned(), |b| format!("HEAD:{b}"));
        self.git(&["push", "-q", "origin", &target]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Runs git in the clone.
    pub fn git(&self, args: &[&str]) -> String {
        self.stack.git_in(args, Some(&self.dir))
    }
}

/// A second working clone of `bare` named `<name>-<n>` next to the repository.
pub fn other_clone<'a>(s: &'a RemoteStack, bare: &Path, name: &str) -> OtherClone<'a> {
    let n = CLONES.fetch_add(1, Ordering::SeqCst) + 1;
    let dir = s
        .local
        .repo
        .path()
        .parent()
        .expect("the repository has a parent directory")
        .join(format!("{name}-{n}"));
    s.git_in(
        &[
            "clone",
            "-q",
            &bare.to_string_lossy(),
            &dir.to_string_lossy(),
        ],
        None,
    );
    OtherClone {
        dir,
        stack: s,
        commits: AtomicUsize::new(0),
    }
}

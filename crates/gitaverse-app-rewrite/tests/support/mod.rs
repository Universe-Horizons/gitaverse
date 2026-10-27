//! The integration stack of the rewrite services (port of `__fixtures__/rewrite-stack.ts` and
//! `checks.ts`): `open_local_stack` (real git engine, command pipeline, local handlers) plus
//! the real rewrite engine, the rewrite handlers and services.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::missing_panics_doc,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_commands::{CommandResult, JournalEntry};
use gitaverse_app_rewrite::{
    RewriteHandlerDeps, RewritePorts, RewriteServices, RewriteServicesDeps,
    create_rewrite_handlers, create_rewrite_services,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_application_testing::local::{LocalStack, open_local_stack};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, RealRewriteEngineOptions, real_git_engine_factory,
    real_rewrite_engine,
};
use gitaverse_git_engine::RewriteEngine;
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{GitCallOptions, ObservableState, RepoFixtureBuilder};
use gitaverse_kernel::{AppError, ErrorCode, Result};
use gitaverse_ports::FileSystemPort;

/// The value of an `Ok`, failing the test with the error otherwise (TS `expectOk`).
#[track_caller]
pub fn expect_ok<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got {:?} {}: {} {:?}",
            e.code(),
            e.message().key,
            e.message().fallback,
            e.details()
        ),
    }
}

/// The error of an `Err` with the expected code (TS `expectErr`).
#[track_caller]
pub fn expect_err<T>(r: Result<T>, code: ErrorCode) -> AppError {
    match r {
        Ok(_) => panic!("expected Err {code:?}, got Ok"),
        Err(e) => {
            assert_eq!(
                e.code(),
                code,
                "{} {} {:?}",
                e.message().key,
                e.message().fallback,
                e.details()
            );
            e
        }
    }
}

/// The error of an `Err` of any code.
#[track_caller]
pub fn expect_any_err<T>(r: Result<T>) -> AppError {
    match r {
        Ok(_) => panic!("expected Err, got Ok"),
        Err(e) => e,
    }
}

/// Runs a future on the current thread with the smol reactor (git processes).
pub fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

/// Waits (real time, up to `timeout`) until `cond` holds, failing the test otherwise (TS
/// `expect.poll`).
pub async fn poll_until(timeout: Duration, mut cond: impl FnMut() -> bool) {
    let step = Duration::from_millis(10);
    let mut waited = Duration::ZERO;
    while !cond() {
        assert!(waited < timeout, "condition not met within {timeout:?}");
        smol::Timer::after(step).await;
        waited += step;
    }
}

/// The real M-29 rewrite engine over a factory for the fixture environment of `local` (TS
/// `realRewriteEngine(engines)`): git located, the executor, `cat-file` pools and the real
/// spawner for merge tools.
pub fn real_rewrite_engine_for(local: &LocalStack) -> (RealGitEngineFactory, RewriteEngine) {
    let factory = run(real_git_engine_factory(
        &local.repo,
        RealGitEngineOptions::default(),
    ))
    .unwrap_or_else(|e| panic!("locate git: {}", e.message().fallback));
    let engine = real_rewrite_engine(&factory, RealRewriteEngineOptions { spawner: true });
    (factory, engine)
}

/// The ports of a rewrite engine.
pub fn ports_of(engine: &RewriteEngine) -> RewritePorts {
    RewritePorts {
        merge: Arc::clone(&engine.merge),
        rebase: Arc::clone(&engine.rebase),
        cherry_pick: Arc::clone(&engine.cherry_pick),
        sequencer: Arc::clone(&engine.sequencer),
        conflicts: Arc::clone(&engine.conflicts),
        merge_tool: Some(Arc::clone(&engine.merge_tool)),
    }
}

/// The local stack with the rewrite engine, handlers and services (TS `RewriteStack`).
pub struct RewriteStack {
    pub local: LocalStack,
    /// The factory the rewrite engine runs on (its installation, executor and OS ports).
    pub factory: RealGitEngineFactory,
    pub rewrite: RewriteEngine,
    pub rw: RewriteServices,
}

impl RewriteStack {
    /// The session.
    pub fn session(&self) -> &Arc<RepositorySession> {
        &self.local.session
    }

    /// Commit id of a fixture label.
    pub fn label(&self, label: &str) -> String {
        self.local.repo.oid(label).to_owned()
    }

    /// Observable state without our own refs.
    pub fn state(&self) -> ObservableState {
        self.local.state()
    }

    /// The journal's undo.
    pub fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        run(self.local.undo())
    }

    /// The journal's redo.
    pub fn redo(&self) -> Result<CommandResult<JournalEntry>> {
        run(self.local.redo())
    }

    /// The journal entries of the session.
    pub fn entries(&self) -> Vec<JournalEntry> {
        self.local.journal.entries(&self.local.session)
    }

    /// `git <args>` in the fixture repository, stdout trimmed.
    pub fn git(&self, args: &[&str]) -> String {
        self.local.git(args).trim().to_owned()
    }

    /// `git <args>` that may fail.
    pub fn git_with(&self, args: &[&str], o: &GitCallOptions) {
        self.local
            .repo
            .git_with(args, o)
            .unwrap_or_else(|e| panic!("git {args:?}: {}", e.message().fallback));
    }

    /// Commit id of a revision.
    pub fn oid(&self, rev: &str) -> String {
        self.git(&["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
    }

    /// The absolute path of `rel`.
    pub fn abs(&self, rel: &str) -> PathBuf {
        self.local.abs(rel)
    }

    /// The absolute path of `rel` as a string.
    pub fn abs_str(&self, rel: &str) -> String {
        self.local.abs_str(rel)
    }

    /// Reads a worktree file.
    pub fn read(&self, rel: &str) -> String {
        self.local.read(rel)
    }

    /// Writes a worktree file.
    pub fn write(&self, rel: &str, text: &str) {
        self.local.write(rel, text);
    }

    /// Closes the sessions and the engine's pools.
    pub fn dispose(self) {
        run(async {
            self.rewrite.dispose().await;
            self.factory.dispose().await;
            self.local.dispose().await;
        });
    }
}

/// Builds the repository and wires the full rewrite stack on it (TS `openRewriteStack`).
pub fn open_rewrite_stack(builder: RepoFixtureBuilder) -> RewriteStack {
    let local = run(open_local_stack(builder));
    let (factory, rewrite) = real_rewrite_engine_for(&local);
    let ports = ports_of(&rewrite);
    let fs: Arc<dyn FileSystemPort> = Arc::new(RealFileSystem);
    for h in create_rewrite_handlers(&RewriteHandlerDeps {
        ports: Some(ports.clone().into()),
        fs: Some(Arc::clone(&fs)),
        published: None,
    }) {
        local.registry.register(h).expect("register").detach();
    }
    let rw = create_rewrite_services(&RewriteServicesDeps {
        executor: Arc::clone(&local.executor),
        journal: Arc::clone(&local.journal),
        ports: Some(ports.into()),
        fs: Some(fs),
        clock: Some(Arc::new(RealClock::new())),
    });
    RewriteStack {
        local,
        factory,
        rewrite,
        rw,
    }
}

/// A list shared with a listener.
pub type Shared<T> = Arc<Mutex<Vec<T>>>;

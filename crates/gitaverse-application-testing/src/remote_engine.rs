//! The production remote engine over a [`RealGitEngineFactory`]'s executor (port of
//! `remote-engine.ts`), so the application's integration tests drive fetch, pull, push and
//! clone against real git and local bare remotes.
//!
//! Difference from TypeScript: TS builds an askpass bridge around the Node helper script. The
//! Rust bridge needs the helper program (`gitaverse-askpass`), which this crate cannot locate,
//! so the caller passes a ready [`AskpassStarterPort`] in
//! [`RealRemoteEngineOptions::askpass`]; without one, [`RealRemoteEngine::start_askpass`]
//! answers `Unsupported`.

use std::sync::Arc;

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_engine::PoolRegistry;
use gitaverse_git_engine::remote::{GitCliRemoteEngineDeps, create_git_cli_remote_engine};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    AskpassHandler, AskpassSession, AskpassStarterPort, RemotePort, StallTimeout,
};

use crate::git_engine::RealGitEngineFactory;

/// Options of [`real_remote_engine`] (TS `RealRemoteEngineOptions`).
#[derive(Clone, Default)]
pub struct RealRemoteEngineOptions {
    /// Network watchdog default (TS `stallTimeoutMs`; default the engine's 120 s).
    pub stall_timeout: StallTimeout,
    /// The askpass bridge prompts go through (TS builds one; see the module docs).
    pub askpass: Option<Arc<dyn AskpassStarterPort>>,
}

impl std::fmt::Debug for RealRemoteEngineOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealRemoteEngineOptions")
            .field("stall_timeout", &self.stall_timeout)
            .field("askpass", &self.askpass.is_some())
            .finish()
    }
}

/// The real remote port plus an askpass starter (TS `RealRemoteEngine`).
#[derive(Clone)]
pub struct RealRemoteEngine {
    /// The remote port.
    pub remote: Arc<dyn RemotePort>,
    askpass: Option<Arc<dyn AskpassStarterPort>>,
}

impl std::fmt::Debug for RealRemoteEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealRemoteEngine")
            .field("askpass", &self.askpass.is_some())
            .finish_non_exhaustive()
    }
}

impl RealRemoteEngine {
    /// The askpass starter, when one was given.
    pub fn askpass(&self) -> Option<Arc<dyn AskpassStarterPort>> {
        self.askpass.clone()
    }

    /// Starts an askpass session whose prompts go to `handler` (TS `startAskpass`).
    ///
    /// # Errors
    ///
    /// `Unsupported` without an askpass starter; the starter's error otherwise.
    pub async fn start_askpass(
        &self,
        handler: AskpassHandler,
        opts: &CallOptions,
    ) -> Result<Arc<dyn AskpassSession>> {
        match &self.askpass {
            Some(askpass) => askpass.start(handler, opts).await,
            None => Err(AppError::new(
                ErrorCode::Unsupported,
                Message::new(
                    "testing.remote.noAskpass",
                    "realRemoteEngine: no askpass bridge was given",
                ),
            )),
        }
    }
}

/// Read engines of the factory reopen their pools lazily; nothing to close.
struct NoPools;

impl PoolRegistry for NoPools {
    fn dispose_for<'a>(&'a self, _repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Builds the remote engine on `factory`'s installation, executor and OS ports (TS
/// `realRemoteEngine`).
pub fn real_remote_engine(
    factory: &RealGitEngineFactory,
    o: RealRemoteEngineOptions,
) -> RealRemoteEngine {
    let mut deps = GitCliRemoteEngineDeps::new(
        factory.installation.clone(),
        Arc::clone(&factory.executor),
        Arc::clone(&factory.fs),
        Arc::clone(&factory.clock),
        Arc::new(NoPools),
    );
    deps.stall_timeout = o.stall_timeout;
    RealRemoteEngine {
        remote: create_git_cli_remote_engine(deps).remote,
        askpass: o.askpass,
    }
}

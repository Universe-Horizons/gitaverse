//! `create_git_cli_read_engine`: the read side of the git CLI engine (Facade over the port
//! adapters). Port of `read/engine.ts`.

use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_exec::{GitInstallation, GitRunner};
use gitaverse_kernel::BoxFuture;
use gitaverse_ports::{
    ClockPort, CommitLogPort, EngineDisposer, FileSystemPort, GitCapabilities, GitEngine,
    GitVersion, ReadEngine,
};

use crate::blob::BlobCli;
use crate::commit_log::CommitLogCli;
use crate::config::ConfigCli;
use crate::diff::DiffCli;
use crate::discovery::DiscoveryCli;
use crate::file_history::FileHistoryCli;
use crate::graph_source::GraphSourceCli;
use crate::internal::{ReadContext, join_all};
use crate::pool::ObjectPool;
use crate::refs::RefsCli;
use crate::status::StatusCli;

/// Creates the object pool of a repository (TS `deps.pool`).
pub type PoolFactory = Arc<dyn Fn(&RepositoryInfo) -> Arc<dyn ObjectPool> + Send + Sync>;

/// Overrides of the installation's capabilities (TS `Partial<GitCapabilities>`); tests force
/// fallbacks with it. `None` keeps the installation's value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilitiesOverride {
    /// Overrides [`GitCapabilities::version`].
    pub version: Option<GitVersion>,
    /// Overrides [`GitCapabilities::ahead_behind_format`].
    pub ahead_behind_format: Option<bool>,
    /// Overrides [`GitCapabilities::reftable`].
    pub reftable: Option<bool>,
    /// Overrides [`GitCapabilities::fsmonitor_builtin`].
    pub fsmonitor_builtin: Option<bool>,
    /// Overrides [`GitCapabilities::sparse_cone`].
    pub sparse_cone: Option<bool>,
    /// Overrides [`GitCapabilities::executable`].
    pub executable: Option<PathBuf>,
}

impl CapabilitiesOverride {
    /// `base` with every set override applied.
    pub fn apply(&self, base: &GitCapabilities) -> GitCapabilities {
        GitCapabilities {
            version: self.version.clone().unwrap_or_else(|| base.version.clone()),
            ahead_behind_format: self.ahead_behind_format.unwrap_or(base.ahead_behind_format),
            reftable: self.reftable.unwrap_or(base.reftable),
            fsmonitor_builtin: self.fsmonitor_builtin.unwrap_or(base.fsmonitor_builtin),
            sparse_cone: self.sparse_cone.unwrap_or(base.sparse_cone),
            executable: self
                .executable
                .clone()
                .unwrap_or_else(|| base.executable.clone()),
        }
    }
}

/// Dependencies of [`create_git_cli_read_engine`].
#[derive(Clone)]
pub struct GitCliReadEngineDeps {
    /// The git installation commands are built for.
    pub installation: GitInstallation,
    /// A `GitExecutor` (or a decorated one: any [`GitRunner`]).
    pub executor: Arc<dyn GitRunner>,
    /// Creates the object pool of a repository. Called at most once per worktree (repository
    /// id and git directory: linked worktrees share objects but not `HEAD`, which the pool
    /// resolves in its own working directory); the engine owns the pools it obtained and
    /// disposes them in [`GitCliReadEngine::dispose`].
    pub pool: PoolFactory,
    /// Repository files (discovery, operation state).
    pub fs: Arc<dyn FileSystemPort>,
    /// The engine's clock.
    pub clock: Arc<dyn ClockPort>,
    /// Overrides of the installation's capabilities.
    pub capabilities_override: CapabilitiesOverride,
    /// Commits per graph batch (default: the parser's, 2048).
    pub graph_batch_size: Option<usize>,
}

impl std::fmt::Debug for GitCliReadEngineDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCliReadEngineDeps")
            .field("installation", &self.installation)
            .field("capabilities_override", &self.capabilities_override)
            .field("graph_batch_size", &self.graph_batch_size)
            .finish_non_exhaustive()
    }
}

/// The pools an engine obtained, one per worktree.
struct PoolRegistry {
    factory: PoolFactory,
    pools: Mutex<HashMap<String, Arc<dyn ObjectPool>>>,
}

impl PoolRegistry {
    fn pool(&self, repo: &RepositoryInfo) -> Arc<dyn ObjectPool> {
        // Linked worktrees share the repository id; `HEAD:path` must resolve in the right one.
        let key = format!("{}\0{}", repo.id, repo.git_dir);
        let mut pools = self.pools.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(pools.entry(key).or_insert_with(|| (self.factory)(repo)))
    }

    async fn dispose_all(&self) {
        let all: Vec<Arc<dyn ObjectPool>> = self
            .pools
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, p)| p)
            .collect();
        let stops: Vec<_> = all
            .iter()
            .map(|p| {
                Box::pin(async move {
                    if let Err(e) = p.dispose().await {
                        // dispose() never fails: a failing pool is logged and the others stop.
                        tracing::warn!(error = %e.message().fallback, code = %e.code(), "readEngine.pool.disposeFailed");
                    }
                })
            })
            .collect();
        join_all(stops).await;
    }
}

impl EngineDisposer for PoolRegistry {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.dispose_all())
    }
}

/// The engine returned by [`create_git_cli_read_engine`]: every read port (through
/// [`Deref`] to [`ReadEngine`]) plus [`dispose`](Self::dispose). Clones share the ports and the
/// pools.
#[derive(Clone)]
pub struct GitCliReadEngine {
    read: ReadEngine,
    pools: Arc<PoolRegistry>,
}

impl std::fmt::Debug for GitCliReadEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCliReadEngine")
            .field("read", &self.read)
            .finish_non_exhaustive()
    }
}

impl Deref for GitCliReadEngine {
    type Target = ReadEngine;

    fn deref(&self) -> &ReadEngine {
        &self.read
    }
}

impl GitCliReadEngine {
    /// The read ports (a cheap clone of the `Arc`s).
    pub fn read_engine(&self) -> ReadEngine {
        self.read.clone()
    }

    /// Stops every object pool the engine created. Idempotent and never fails (a failing pool
    /// is logged with `tracing::warn!` and the others still stop). Calls after `dispose` that
    /// need a pool get a new one.
    pub async fn dispose(&self) {
        self.pools.dispose_all().await;
    }

    /// The disposer of this engine's pools (for [`GitEngine::new`]).
    pub fn disposer(&self) -> Arc<dyn EngineDisposer> {
        Arc::clone(&self.pools) as Arc<dyn EngineDisposer>
    }

    /// A read-only [`GitEngine`] over these ports whose `dispose` stops the pools.
    pub fn into_git_engine(self) -> GitEngine {
        let disposer = self.disposer();
        GitEngine::new(self.read, disposer)
    }
}

/// Creates the read ports over the git CLI: discovery, graph source, commit log and search,
/// refs (cheap pass and lazy enrichment), status, two-phase diffs, blobs, file history and
/// config.
///
/// Every method follows [`CallOptions`](gitaverse_kernel::CallOptions) (`cancel`, `priority`,
/// `timeout`); read commands run with `GIT_OPTIONAL_LOCKS=0` and are killed on cancellation.
/// `capabilities` are the installation's with `capabilities_override` applied, and select
/// command variants (e.g. `%(ahead-behind:)` versus `rev-list` counting).
pub fn create_git_cli_read_engine(deps: GitCliReadEngineDeps) -> GitCliReadEngine {
    let caps = deps
        .capabilities_override
        .apply(&deps.installation.capabilities);
    let pools = Arc::new(PoolRegistry {
        factory: deps.pool,
        pools: Mutex::new(HashMap::new()),
    });
    let registry = Arc::clone(&pools);
    let ctx = Arc::new(ReadContext::new(
        deps.installation,
        caps.clone(),
        deps.executor,
        deps.fs,
        deps.clock,
        Arc::new(move |repo: &RepositoryInfo| registry.pool(repo)),
    ));
    let log: Arc<dyn CommitLogPort> = Arc::new(CommitLogCli::new(Arc::clone(&ctx)));
    let read = ReadEngine {
        capabilities: caps,
        discovery: Arc::new(DiscoveryCli::new(Arc::clone(&ctx))),
        graph: Arc::new(GraphSourceCli::new(Arc::clone(&ctx), deps.graph_batch_size)),
        log: Arc::clone(&log),
        refs: Arc::new(RefsCli::new(Arc::clone(&ctx))),
        status: Arc::new(StatusCli::new(Arc::clone(&ctx))),
        diff: Arc::new(DiffCli::new(Arc::clone(&ctx), log)),
        blob: Arc::new(BlobCli::new(Arc::clone(&ctx))),
        history: Arc::new(FileHistoryCli::new(Arc::clone(&ctx))),
        config: Arc::new(ConfigCli::new(ctx)),
    };
    GitCliReadEngine { read, pools }
}

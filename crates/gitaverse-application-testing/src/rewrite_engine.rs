//! The production rewrite engine and blame port over a [`RealGitEngineFactory`]'s executor
//! (port of `rewrite-engine.ts`), so integration tests drive merge, rebase, cherry-pick,
//! conflicts and blame against real git.

use std::sync::Arc;

use gitaverse_git_engine::read::CapabilitiesOverride;
use gitaverse_git_engine::{
    GitCliBlame, GitCliBlameDeps, GitCliRewriteEngineDeps, RewriteEngine, create_git_cli_blame,
    create_git_cli_rewrite_engine,
};

use crate::git_engine::RealGitEngineFactory;

/// Options of [`real_rewrite_engine`] (TS `RealRewriteEngineOptions`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RealRewriteEngineOptions {
    /// Starts external merge tools (`merge_tool.launch`) with the factory's process spawner;
    /// default: none (`Unsupported`).
    pub spawner: bool,
}

/// The rewrite engine on `factory`'s installation, executor and OS ports (TS
/// `realRewriteEngine`). Dispose it.
pub fn real_rewrite_engine(
    factory: &RealGitEngineFactory,
    o: RealRewriteEngineOptions,
) -> RewriteEngine {
    create_git_cli_rewrite_engine(GitCliRewriteEngineDeps {
        installation: factory.installation.clone(),
        executor: Arc::clone(&factory.executor),
        fs: Arc::clone(&factory.fs),
        clock: Arc::clone(&factory.clock),
        pool: factory.pool_factory(),
        spawner: o.spawner.then(|| Arc::clone(&factory.spawner)),
    })
}

/// The cached blame port on `factory`'s installation, executor and OS ports (TS `realBlame`).
pub fn real_blame(factory: &RealGitEngineFactory) -> GitCliBlame {
    create_git_cli_blame(GitCliBlameDeps {
        installation: factory.installation.clone(),
        executor: Arc::clone(&factory.executor),
        fs: Arc::clone(&factory.fs),
        clock: Arc::clone(&factory.clock),
        capabilities_override: CapabilitiesOverride::default(),
        cache_max_bytes: None,
    })
}

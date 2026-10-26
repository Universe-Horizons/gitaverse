//! [`create_git_cli_blame`]: the blame port over the git CLI with its cache (Facade). Port of
//! `blame/engine.ts`.

use std::sync::Arc;

use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_exec::{GitInstallation, GitRunner};
use gitaverse_git_read::CapabilitiesOverride;
use gitaverse_git_read::internal::ReadContext;
use gitaverse_kernel::{CallOptions, ResultStream};
use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, ClockPort, FileSystemPort};

use crate::blame_cli::BlameCli;
use crate::cache::{BlameCache, CachingBlamePort, DEFAULT_BLAME_CACHE_BYTES};

/// Dependencies of [`create_git_cli_blame`] (the same objects the read engine receives; the
/// TS `logger` is replaced by `tracing`).
#[derive(Clone)]
pub struct GitCliBlameDeps {
    /// The git installation commands are built for.
    pub installation: GitInstallation,
    /// A `GitExecutor` (or any decorated [`GitRunner`]).
    pub executor: Arc<dyn GitRunner>,
    /// The file system (part of the shared read context; blame does not use it).
    pub fs: Arc<dyn FileSystemPort>,
    /// The clock.
    pub clock: Arc<dyn ClockPort>,
    /// Overrides of the installation's capabilities.
    pub capabilities_override: CapabilitiesOverride,
    /// Cache capacity in estimated bytes; `Some(0)` disables caching. Default 32 MiB.
    pub cache_max_bytes: Option<usize>,
}

impl std::fmt::Debug for GitCliBlameDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCliBlameDeps")
            .field("installation", &self.installation)
            .field("capabilities_override", &self.capabilities_override)
            .field("cache_max_bytes", &self.cache_max_bytes)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
enum Port {
    Plain(Arc<BlameCli>),
    Cached(CachingBlamePort),
}

/// The blame port plus control of its cache (TS `GitCliBlame extends BlamePort { cache }`).
#[derive(Debug, Clone)]
pub struct GitCliBlame {
    cache: Arc<BlameCache>,
    port: Port,
}

impl GitCliBlame {
    /// The cache (unused, and of capacity 0, when caching is disabled).
    pub fn cache(&self) -> &Arc<BlameCache> {
        &self.cache
    }
}

impl BlamePort for GitCliBlame {
    fn blame(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        blame: &BlameOptions,
        opts: &CallOptions,
    ) -> ResultStream<BlameHunk> {
        match &self.port {
            Port::Plain(cli) => cli.blame(repo, rev, path, blame, opts),
            Port::Cached(cached) => cached.blame(repo, rev, path, blame, opts),
        }
    }
}

/// Creates the blame port: `git blame --porcelain` streamed through
/// [`BlamePorcelainParser`](crate::BlamePorcelainParser), wrapped in a (repository, commit,
/// path, options) cache unless `cache_max_bytes` is `Some(0)`. Cancelling a call kills git; a
/// failed or cancelled run is never cached.
pub fn create_git_cli_blame(deps: GitCliBlameDeps) -> GitCliBlame {
    let caps = deps
        .capabilities_override
        .apply(&deps.installation.capabilities);
    let ctx =
        ReadContext::without_pool(deps.installation, caps, deps.executor, deps.fs, deps.clock);
    let cli = Arc::new(BlameCli::new(ctx));
    let max = deps.cache_max_bytes.unwrap_or(DEFAULT_BLAME_CACHE_BYTES);
    let cache = Arc::new(BlameCache::new(max));
    let port = if max == 0 {
        Port::Plain(cli)
    } else {
        Port::Cached(CachingBlamePort::new(cli, Arc::clone(&cache)))
    };
    GitCliBlame { cache, port }
}

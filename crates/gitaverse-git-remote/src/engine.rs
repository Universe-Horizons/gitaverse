//! Composition of the remote engine (port of `remote/engine.ts`): the git CLI adapter for
//! [`RemotePort`].

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{
    CloneOptions, CloneResult, FetchOptions, FetchResult, LfsStatus, LsRemoteOptions,
    LsRemoteResult, NetworkOperation, NetworkOptions, PushOptions, PushResult, Remote,
    RemoteAddOptions, RemotePort, RemoteSetUrlOptions,
};

use crate::context::{GitCliRemoteEngineDeps, RemoteContext};

/// What [`create_git_cli_remote_engine`] returns (TS `RemoteEngine`, the shape
/// `Required<Pick<GitEngine, 'remote'>>`).
#[derive(Clone)]
pub struct RemoteEngine {
    /// The remote port.
    pub remote: Arc<dyn RemotePort>,
}

impl fmt::Debug for RemoteEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteEngine").finish_non_exhaustive()
    }
}

/// [`RemotePort`] over the git CLI.
struct RemoteCli {
    ctx: Arc<RemoteContext>,
}

impl RemotePort for RemoteCli {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        Box::pin(crate::remotes::list(&self.ctx, repo, opts))
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a RemoteAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(crate::remotes::add(&self.ctx, repo, add, opts))
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(crate::remotes::remove(&self.ctx, repo, name, opts))
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        from: &'a str,
        to: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(crate::remotes::rename(&self.ctx, repo, from, to, opts))
    }

    fn set_url<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        url: &'a str,
        set_url: &'a RemoteSetUrlOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(crate::remotes::set_url(
            &self.ctx, repo, name, url, set_url, opts,
        ))
    }

    fn ls_remote<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        remote_or_url: &'a str,
        ls: &'a LsRemoteOptions,
        network: &'a NetworkOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>> {
        Box::pin(crate::ls_remote::ls_remote(
            &self.ctx,
            repo,
            remote_or_url,
            ls,
            network,
            opts,
        ))
    }

    fn fetch(
        &self,
        repo: &RepositoryInfo,
        fetch: &FetchOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<FetchResult> {
        crate::fetch::fetch(&self.ctx, repo, fetch, network, opts)
    }

    fn push(
        &self,
        repo: &RepositoryInfo,
        push: &PushOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<PushResult> {
        crate::push::push(&self.ctx, repo, push, network, opts)
    }

    fn clone_repository(
        &self,
        url: &str,
        dest: &Path,
        clone: &CloneOptions,
        network: &NetworkOptions,
        opts: &CallOptions,
    ) -> NetworkOperation<CloneResult> {
        crate::clone::clone(&self.ctx, url, dest, clone, network, opts)
    }

    fn lfs_status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>> {
        Box::pin(crate::lfs::lfs_status(&self.ctx, repo, opts))
    }
}

/// Creates the git CLI remote engine. It shares the installation, executor and file system of
/// the read and write engines; network commands run with cancellation class `kill`, a stall
/// watchdog and the stale lock policy, and close the repository's `cat-file` pools first where
/// `deps.pool_disposal` says so (default: on Windows).
pub fn create_git_cli_remote_engine(deps: GitCliRemoteEngineDeps) -> RemoteEngine {
    RemoteEngine {
        remote: Arc::new(RemoteCli {
            ctx: Arc::new(RemoteContext::new(deps)),
        }),
    }
}

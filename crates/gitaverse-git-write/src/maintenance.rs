//! `MaintenanceCli`: commit-graph writing and detection, `gc`. Long-lived readers of the
//! repository (cat-file pools) are disposed first so pack files can be replaced on Windows.
//! Port of `write/maintenance.ts`.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_exec::commit_graph_chunk_ids;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    CommitGraphInfo, CommitGraphWriteOptions, FileKind, GcOptions, MaintenancePort,
};
use regex::Regex;

use crate::internal::{WriteContext, aborted, invalid_argument};

/// Commit-graph files above this size are not read whole to look for Bloom filter chunks.
pub(crate) const MAX_COMMIT_GRAPH_READ_BYTES: u64 = 256 * 1024 * 1024;

static GRAPH_HASH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}$|^[0-9a-f]{64}$").ok());

const ABSENT: CommitGraphInfo = CommitGraphInfo {
    present: false,
    changed_paths: false,
};

/// Git CLI implementation of [`MaintenancePort`].
#[derive(Debug, Clone)]
pub(crate) struct MaintenanceCli {
    ctx: Arc<WriteContext>,
}

impl MaintenanceCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    async fn dispose_pools(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<()> {
        if let Some(stop) = aborted(opts) {
            return Err(stop);
        }
        if let Err(e) = self.ctx.deps().pools.dispose_for(repo).await {
            // The registry should never fail; should it, git itself reports a pack it cannot
            // replace, so maintenance goes on rather than failing on a bookkeeping error.
            tracing::warn!(
                repo = %repo.id,
                code = %e.code(),
                "maintenance.pools.disposeFailed"
            );
        }
        aborted(opts).map_or(Ok(()), Err)
    }

    /// Disposes pools, then `git commit-graph write --reachable [--changed-paths]`.
    async fn write_commit_graph_impl(
        &self,
        repo: &RepositoryInfo,
        write: &CommitGraphWriteOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        self.dispose_pools(repo, opts).await?;
        let mut b = self
            .ctx
            .git(repo)
            .sub("commit-graph write")
            .flag("--reachable")
            .flag("--no-progress")
            .no_timeout();
        if write.changed_paths {
            b = b.flag("--changed-paths");
        }
        self.ctx.exec(b, opts, &[]).await
    }

    /// Looks for `objects/info/commit-graph` or the tip of
    /// `objects/info/commit-graphs/commit-graph-chain` and for its `BIDX`/`BDAT` chunks
    /// (changed-path Bloom filters).
    async fn has_commit_graph_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<CommitGraphInfo> {
        let p = self.ctx.path();
        let info = p.join(&[repo.common_dir.as_str(), "objects", "info"]);
        let chain = p.join(&[&info, "commit-graphs", "commit-graph-chain"]);
        let mut tip: Option<String> = None;
        match self.ctx.fs().read_text(Path::new(&chain), opts).await {
            Ok(chain_text) => {
                let last = chain_text
                    .split('\n')
                    .map(|l| l.strip_suffix('\r').unwrap_or(l))
                    .rfind(|l| GRAPH_HASH.as_ref().is_some_and(|re| re.is_match(l)));
                if let Some(last) = last {
                    tip = Some(p.join(&[&info, "commit-graphs", &format!("graph-{last}.graph")]));
                }
            }
            Err(e) if e.code() == ErrorCode::NotFound => {}
            Err(e) => return Err(e),
        }
        let tip = tip.unwrap_or_else(|| p.join(&[&info, "commit-graph"]));
        let st = self.ctx.fs().stat(Path::new(&tip), opts).await?;
        let Some(st) = st.filter(|s| s.kind == FileKind::File) else {
            return Ok(ABSENT);
        };
        if st.size > MAX_COMMIT_GRAPH_READ_BYTES {
            tracing::debug!(size = st.size, "maintenance.commitGraph.tooLargeToInspect");
            return Ok(CommitGraphInfo {
                present: true,
                changed_paths: false,
            });
        }
        let bytes = self.ctx.fs().read_file(Path::new(&tip), opts).await?;
        let Ok(chunks) = commit_graph_chunk_ids(&bytes) else {
            return Ok(ABSENT);
        };
        Ok(CommitGraphInfo {
            present: true,
            changed_paths: chunks.iter().any(|c| c == "BIDX") && chunks.iter().any(|c| c == "BDAT"),
        })
    }

    /// Disposes pools, then `git gc --quiet [--prune=<when>] [--auto]`.
    async fn gc_impl(
        &self,
        repo: &RepositoryInfo,
        gc: &GcOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        if gc
            .prune
            .as_deref()
            .is_some_and(|p| p.is_empty() || p.contains(['\0', '\r', '\n']))
        {
            return Err(invalid_argument(
                "error.write.gcPrune",
                "Invalid prune expiry.",
                &[],
            ));
        }
        self.dispose_pools(repo, opts).await?;
        let mut b = self.ctx.git(repo).sub("gc").flag("--quiet").no_timeout();
        if let Some(prune) = &gc.prune {
            b = b.opt("--prune", prune);
        }
        if gc.auto {
            b = b.flag("--auto");
        }
        self.ctx.exec(b, opts, &[]).await
    }
}

impl MaintenancePort for MaintenanceCli {
    fn write_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a CommitGraphWriteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.write_commit_graph_impl(repo, write, opts))
    }

    fn has_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        Box::pin(self.has_commit_graph_impl(repo, opts))
    }

    fn gc<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        gc: &'a GcOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.gc_impl(repo, gc, opts))
    }
}

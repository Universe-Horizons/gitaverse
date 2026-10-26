//! Composition of the rewrite ports into a [`RewriteEngine`] (Facade). Port of
//! `rewrite/engine.ts` and the `RewriteEngine` record of `rewrite/types.ts`.

use std::sync::Arc;

use gitaverse_ports::{
    CherryPickPort, ConflictPort, MergePort, MergeToolPort, RebasePort, SequencerPort,
};

use crate::cherry_pick::CherryPickCli;
use crate::conflicts::ConflictCli;
use crate::context::{GitCliRewriteEngineDeps, RewriteContext};
use crate::merge::MergeCli;
use crate::mergetool::MergeToolCli;
use crate::rebase::RebaseCli;
use crate::sequencer::SequencerCli;

/// The rewrite engine: every rewrite port plus disposal of its object pools. Clones share the
/// ports and the pools.
#[derive(Clone)]
pub struct RewriteEngine {
    /// Merging and merge previews.
    pub merge: Arc<dyn MergePort>,
    /// Rebasing.
    pub rebase: Arc<dyn RebasePort>,
    /// Cherry-picking.
    pub cherry_pick: Arc<dyn CherryPickPort>,
    /// Continue, skip, abort and state of the operation in progress.
    pub sequencer: Arc<dyn SequencerPort>,
    /// Conflicted paths.
    pub conflicts: Arc<dyn ConflictPort>,
    /// External merge tools.
    pub merge_tool: Arc<dyn MergeToolPort>,
    ctx: Arc<RewriteContext>,
}

impl std::fmt::Debug for RewriteEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RewriteEngine")
            .field("ctx", &self.ctx)
            .finish_non_exhaustive()
    }
}

impl RewriteEngine {
    /// Stops the object pools the engine created; idempotent, never fails (a failing pool is
    /// logged with `tracing::warn!` and the others still stop). Later calls that need a pool
    /// get a new one.
    pub async fn dispose(&self) {
        self.ctx.dispose_pools().await;
    }
}

/// Creates the git CLI rewrite engine: merge (and merge-tree preview), rebase (plain and
/// interactive through the sequence-editor bridge), cherry-pick, the sequencer
/// (continue/skip/abort/state), conflicts and external merge tools, sharing one installation,
/// executor, file system and set of object pools. Ports do not lock, retry or journal (the
/// command pipeline does). [`RewriteEngine::dispose`] stops the object pools the engine
/// created.
pub fn create_git_cli_rewrite_engine(deps: GitCliRewriteEngineDeps) -> RewriteEngine {
    let ctx = Arc::new(RewriteContext::new(deps));
    RewriteEngine {
        merge: Arc::new(MergeCli::new(Arc::clone(&ctx))),
        rebase: Arc::new(RebaseCli::new(Arc::clone(&ctx))),
        cherry_pick: Arc::new(CherryPickCli::new(Arc::clone(&ctx))),
        sequencer: Arc::new(SequencerCli::new(Arc::clone(&ctx))),
        conflicts: Arc::new(ConflictCli::new(Arc::clone(&ctx))),
        merge_tool: Arc::new(MergeToolCli::new(Arc::clone(&ctx))),
        ctx,
    }
}

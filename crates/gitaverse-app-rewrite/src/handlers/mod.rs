//! Every 0.4 rewrite command handler, one per kind of [`REWRITE_COMMAND_KINDS`]
//! (port of `rewrite/handlers/`).
//!
//! [`REWRITE_COMMAND_KINDS`]: crate::REWRITE_COMMAND_KINDS

use std::sync::Arc;

use gitaverse_app_commands::AnyCommandHandler;

pub(crate) mod cherry_pick;
pub(crate) mod common;
pub(crate) mod conflicts;
pub(crate) mod gitflow;
pub(crate) mod merge;
pub(crate) mod rebase;
pub(crate) mod sequencer;

pub use common::RewriteHandlerDeps;

/// The handlers of every rewrite command kind, to register in a `CommandRegistry` next to the
/// local ones (TS `createRewriteHandlers`). `deps.ports` says where the rewrite ports come from
/// (default: the session's engine); `deps.fs` enables `conflict.resolve` and the
/// leftover-marker warning.
pub fn create_rewrite_handlers(deps: &RewriteHandlerDeps) -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(merge::MergeHandler { deps: deps.clone() }),
        Arc::new(merge::FastForwardHandler { deps: deps.clone() }),
        Arc::new(merge::SquashMergeHandler { deps: deps.clone() }),
        Arc::new(rebase::RebaseHandler::new(deps.clone())),
        Arc::new(cherry_pick::CherryPickHandler { deps: deps.clone() }),
        Arc::new(sequencer::StepHandler {
            step: sequencer::Step::Continue,
            deps: deps.clone(),
        }),
        Arc::new(sequencer::StepHandler {
            step: sequencer::Step::Skip,
            deps: deps.clone(),
        }),
        Arc::new(sequencer::AbortHandler { deps: deps.clone() }),
        Arc::new(conflicts::TakeSideHandler { deps: deps.clone() }),
        Arc::new(conflicts::ResolveHandler { deps: deps.clone() }),
        Arc::new(conflicts::MarkResolvedHandler { deps: deps.clone() }),
        Arc::new(gitflow::GitflowInitHandler),
        Arc::new(gitflow::GitflowStartHandler),
        Arc::new(gitflow::GitflowFinishHandler { deps: deps.clone() }),
    ]
}

/// The rewrite handlers with the default collaborators: ports from the session's engine, no
/// file system (so `conflict.resolve` answers `Unsupported`). Hosts with a file system use
/// [`create_rewrite_handlers`]. TS `rewriteHandlers` (a constant).
pub fn rewrite_handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    create_rewrite_handlers(&RewriteHandlerDeps::default())
}

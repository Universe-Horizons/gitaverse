//! Composition of the write ports into a [`WriteEngine`]. Port of `write/engine.ts`.

use std::sync::Arc;

use gitaverse_ports::WriteEngine;

use crate::branch::BranchCli;
use crate::commit::CommitCli;
use crate::hooks::HooksCli;
use crate::internal::{GitCliWriteEngineDeps, WriteContext};
use crate::maintenance::MaintenanceCli;
use crate::ref_update::RefUpdateCli;
use crate::reset::ResetCli;
use crate::revert::RevertCli;
use crate::stash::StashCli;
use crate::submodule::SubmoduleCli;
use crate::tag::TagCli;
use crate::working_tree::WorkingTreeCli;
use crate::worktree::WorktreeCli;

/// Creates the git CLI write engine: every write port of [`WriteEngine`], sharing one
/// installation, executor and file system. Ports do not lock, retry or journal (the command
/// pipeline does); maintenance disposes the repository's cat-file pools through `deps.pools`
/// before rewriting packs.
pub fn create_git_cli_write_engine(deps: GitCliWriteEngineDeps) -> WriteEngine {
    let ctx = Arc::new(WriteContext::new(deps));
    let hooks = HooksCli::new(Arc::clone(&ctx));
    let ref_update = RefUpdateCli::new(Arc::clone(&ctx));
    WriteEngine {
        working_tree: Arc::new(WorkingTreeCli::new(Arc::clone(&ctx))),
        commit: Arc::new(CommitCli::new(Arc::clone(&ctx), hooks.clone())),
        branch: Arc::new(BranchCli::new(Arc::clone(&ctx))),
        tag: Arc::new(TagCli::new(Arc::clone(&ctx))),
        stash: Arc::new(StashCli::new(Arc::clone(&ctx), ref_update.clone())),
        reset: Arc::new(ResetCli::new(Arc::clone(&ctx))),
        revert: Arc::new(RevertCli::new(Arc::clone(&ctx))),
        ref_update: Arc::new(ref_update),
        worktree: Arc::new(WorktreeCli::new(Arc::clone(&ctx))),
        submodule: Arc::new(SubmoduleCli::new(Arc::clone(&ctx))),
        hooks: Arc::new(hooks),
        maintenance: Arc::new(MaintenanceCli::new(ctx)),
    }
}

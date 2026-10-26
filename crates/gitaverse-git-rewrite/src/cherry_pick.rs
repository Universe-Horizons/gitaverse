//! `CherryPickCli`: `git cherry-pick` of one or more commits (F-089, F-096). Port of
//! `rewrite/cherry-pick.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::{RepositoryInfo, Revspec};
use gitaverse_git_write::internal::Refinement;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{CherryPickOptions, CherryPickPort, SequenceOutcome};

use crate::bridge::NO_EDITOR_ENV;
use crate::context::{RewriteContext, bare_error, invalid_argument, unmerged_refusal};
use crate::rebase::sequence_outcome;

static CHERRY_PICK_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        unmerged_refusal(),
        Refinement::new(
            "error.git.cherryPickMergeWithoutMainline",
            r"^error: commit [0-9a-f]+ is a merge but no -m option was given",
            true,
            ErrorCode::InvalidArgument,
            "Picking a merge needs the parent number.",
        )
        .reason("mainlineRequired"),
        Refinement::new(
            "error.git.cherryPickMainlineNotMerge",
            r"^error: mainline was specified but commit [0-9a-f]+ is not a merge",
            true,
            ErrorCode::InvalidArgument,
            "The commit is not a merge.",
        )
        .reason("notAMerge"),
    ]
});

/// Above this many commits the ids go to git on stdin (`--stdin`) instead of argv: Windows
/// limits a command line to 32 767 characters (git keeps the given order either way).
pub const CHERRY_PICK_ARGV_LIMIT: usize = 100;

/// Git CLI implementation of [`CherryPickPort`].
#[derive(Debug, Clone)]
pub(crate) struct CherryPickCli {
    ctx: Arc<RewriteContext>,
}

impl CherryPickCli {
    pub(crate) fn new(ctx: Arc<RewriteContext>) -> Self {
        Self { ctx }
    }

    /// `git cherry-pick [-n] [-x] [-m <n>] [--allow-empty] [--keep-redundant-commits]
    /// --end-of-options <oid>...`, with a no-op editor (`--stdin` with the ids on stdin for
    /// more than [`CHERRY_PICK_ARGV_LIMIT`] commits).
    async fn pick_impl(
        &self,
        repo: &RepositoryInfo,
        pick: &CherryPickOptions,
        opts: &CallOptions,
    ) -> Result<SequenceOutcome> {
        if pick.oids.is_empty() {
            return Err(invalid_argument(
                "error.rewrite.cherryPickNothing",
                "Choose at least one commit to pick.",
                &[],
            ));
        }
        if pick.mainline == Some(0) {
            return Err(invalid_argument(
                "error.rewrite.cherryPickMainline",
                "The parent number must be 1 or more.",
                &[],
            ));
        }
        if repo.is_bare {
            return Err(bare_error());
        }
        let before = self.ctx.operation_state(repo, opts).await?;
        let mut b = self.ctx.git(repo).sub("cherry-pick");
        if pick.no_commit {
            b = b.flag("--no-commit");
        }
        if pick.record_origin {
            b = b.flag("-x");
        }
        if let Some(mainline) = pick.mainline {
            b = b.opt("-m", &mainline.to_string());
        }
        if pick.allow_empty {
            b = b.flag("--allow-empty");
        }
        if pick.keep_redundant {
            b = b.flag("--keep-redundant-commits");
        }
        b = b.env(&NO_EDITOR_ENV).no_timeout();
        if pick.oids.len() > CHERRY_PICK_ARGV_LIMIT {
            let mut ids = pick
                .oids
                .iter()
                .map(gitaverse_domain::Oid::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            ids.push('\n');
            b = b.flag("--stdin").stdin(ids);
        } else {
            for oid in &pick.oids {
                // An object id is always a valid revision.
                b = b.rev(&Revspec::from(oid.clone()));
            }
        }
        let r = self.ctx.run(b, opts, &*CHERRY_PICK_RULES).await;
        let settled = self.ctx.settle(repo, r, Some(&before), opts).await?;
        Ok(sequence_outcome(settled))
    }
}

impl CherryPickPort for CherryPickCli {
    fn pick<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        pick: &'a CherryPickOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        Box::pin(self.pick_impl(repo, pick, opts))
    }
}

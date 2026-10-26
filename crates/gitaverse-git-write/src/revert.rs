//! `RevertCli`: `git revert --no-edit` of one or more commits (F-063, F-045). Port of
//! `write/revert.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{RevertOptions, RevertPort};

use crate::internal::{Refinement, WriteContext, invalid_argument, oid_rev};

static REVERT_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.revertConflict",
            r"^error: could not revert [0-9a-f]+",
            true,
            ErrorCode::Conflict,
            "The revert stopped with conflicts.",
        ),
        Refinement::new(
            "error.git.revertMergeWithoutMainline",
            r"^error: commit [0-9a-f]+ is a merge but no -m option was given",
            true,
            ErrorCode::InvalidArgument,
            "Reverting a merge needs the parent number.",
        )
        .reason("mainlineRequired"),
        Refinement::new(
            "error.git.revertMainlineNotMerge",
            r"^error: mainline was specified but commit [0-9a-f]+ is not a merge",
            true,
            ErrorCode::InvalidArgument,
            "The commit is not a merge.",
        )
        .reason("notAMerge"),
    ]
});

/// Git CLI implementation of [`RevertPort`].
#[derive(Debug, Clone)]
pub(crate) struct RevertCli {
    ctx: Arc<WriteContext>,
}

impl RevertCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git revert --no-edit [-n] [-m <parent>] <oid>...`.
    async fn revert_impl(
        &self,
        repo: &RepositoryInfo,
        revert: &RevertOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        if revert.oids.is_empty() {
            return Err(invalid_argument(
                "error.write.revertNothing",
                "Choose at least one commit to revert.",
                &[],
            ));
        }
        if revert.mainline == Some(0) {
            return Err(invalid_argument(
                "error.write.revertMainline",
                "The parent number must be 1 or more.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("revert").flag("--no-edit");
        if revert.no_commit {
            b = b.flag("--no-commit");
        }
        if let Some(mainline) = revert.mainline {
            b = b.opt("-m", &mainline.to_string());
        }
        for oid in &revert.oids {
            b = b.rev(&oid_rev(oid));
        }
        self.ctx.exec(b, opts, &*REVERT_RULES).await
    }
}

impl RevertPort for RevertCli {
    fn revert<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        revert: &'a RevertOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.revert_impl(repo, revert, opts))
    }
}

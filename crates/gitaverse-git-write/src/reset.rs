//! `ResetCli`: `git reset` with one Strategy per mode (F-062). Port of `write/reset.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{ResetMode, ResetOptions, ResetPort};

use crate::internal::{Refinement, WriteContext, invalid_argument};

/// What one reset mode passes to git and whether it may be limited to paths (Strategy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResetStrategy {
    /// `--soft`, `--mixed`, `--hard` or `--keep`.
    pub(crate) flag: &'static str,
    /// Only `mixed` resets index entries of paths (`git reset <rev> -- paths`).
    pub(crate) allows_paths: bool,
}

/// The reset strategy of `mode` (TS `resetStrategies[mode]`).
pub(crate) fn reset_strategy(mode: ResetMode) -> ResetStrategy {
    match mode {
        ResetMode::Soft => ResetStrategy {
            flag: "--soft",
            allows_paths: false,
        },
        ResetMode::Mixed => ResetStrategy {
            flag: "--mixed",
            allows_paths: true,
        },
        ResetMode::Hard => ResetStrategy {
            flag: "--hard",
            allows_paths: false,
        },
        ResetMode::Keep => ResetStrategy {
            flag: "--keep",
            allows_paths: false,
        },
    }
}

static RESET_RULES: LazyLock<[Refinement; 2]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.resetUnknownRevision",
            r"^fatal: Failed to resolve '[^']*' as a valid revision",
            true,
            ErrorCode::UnknownRevision,
            "The target revision does not exist.",
        ),
        Refinement::new(
            "error.git.resetKeepOverwrite",
            r"^error: Entry '[^']*' (?:not uptodate\. Cannot merge|would be overwritten by merge)",
            true,
            ErrorCode::WouldOverwrite,
            "Local changes would be overwritten by the reset.",
        ),
    ]
});

/// Git CLI implementation of [`ResetPort`].
#[derive(Debug, Clone)]
pub(crate) struct ResetCli {
    ctx: Arc<WriteContext>,
}

impl ResetCli {
    pub(crate) fn new(ctx: Arc<WriteContext>) -> Self {
        Self { ctx }
    }

    /// `git reset -q --<mode> <target> --`, or `git reset -q <target> -- paths` for `mixed`
    /// with paths (git deprecates `--mixed` together with paths).
    async fn reset_impl(
        &self,
        repo: &RepositoryInfo,
        reset: &ResetOptions,
        opts: &CallOptions,
    ) -> Result<()> {
        let strategy = reset_strategy(reset.mode);
        let with_paths = !reset.paths.is_empty();
        if with_paths && !strategy.allows_paths {
            return Err(invalid_argument(
                "error.write.resetPaths",
                "Only a mixed reset can be limited to paths.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("reset").flag("-q");
        if !with_paths {
            b = b.flag(strategy.flag);
        }
        b = b.rev(&reset.target).pathspecs(&reset.paths);
        self.ctx.exec(b, opts, &*RESET_RULES).await
    }
}

impl ResetPort for ResetCli {
    fn reset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        reset: &'a ResetOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.reset_impl(repo, reset, opts))
    }
}

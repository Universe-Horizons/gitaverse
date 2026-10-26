//! `MergeCli`: `git merge` (ff / no-ff / squash) and the `merge-tree --write-tree` preview.
//! Port of `rewrite/merge.ts`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{RepositoryInfo, Revspec};
use gitaverse_git_write::internal::{Refinement, text};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    FastForwardMode, MergeOptions, MergeOutcome, MergePort, MergePreview, RemoveOptions,
};
use regex::Regex;

use crate::bridge::NO_EDITOR_ENV;
use crate::context::{
    RewriteContext, Settled, bare_error, engine_error, invalid_argument, matches, pattern,
    unmerged_refusal,
};
use crate::parse::parse_merge_tree_output;

static MERGE_RULES: LazyLock<[Refinement; 3]> = LazyLock::new(|| {
    [
        unmerged_refusal(),
        Refinement::new(
            "error.git.mergeUnknownSource",
            r"^merge: [^\n]* - not something we can merge",
            true,
            ErrorCode::UnknownRevision,
            "There is nothing with that name to merge.",
        )
        .from_codes(&[ErrorCode::GitFailed, ErrorCode::UnknownRevision]),
        Refinement::new(
            "error.git.mergeUnborn",
            r"^fatal: Squash commit into empty head not supported yet",
            true,
            ErrorCode::PreconditionFailed,
            "The current branch has no commits yet.",
        )
        .reason("unbornBranch"),
    ]
});

static PREVIEW_RULES: LazyLock<[Refinement; 1]> = LazyLock::new(|| {
    [Refinement::new(
        "error.git.mergeTreeUnknown",
        r"^fatal: (?:could not parse as tree|bad revision|[^\n]* - not something we can merge)",
        true,
        ErrorCode::UnknownRevision,
        "A revision of the preview does not exist.",
    )]
});

static FAST_FORWARD: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"^Fast-forward$", true));
static UP_TO_DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^Already up[ -]to[ -]date", true));

/// Git CLI implementation of [`MergePort`].
#[derive(Debug)]
pub(crate) struct MergeCli {
    ctx: Arc<RewriteContext>,
    counter: AtomicU64,
}

impl MergeCli {
    pub(crate) fn new(ctx: Arc<RewriteContext>) -> Self {
        Self {
            ctx,
            counter: AtomicU64::new(0),
        }
    }

    /// `git merge --no-edit [--ff|--ff-only|--no-ff] [--squash] [-F <file>
    /// --cleanup=whitespace] --end-of-options <source>`. The message travels through a
    /// temporary file under the git directory (removed afterwards), never in argv; no editor
    /// is ever opened.
    async fn merge_impl(
        &self,
        repo: &RepositoryInfo,
        merge: &MergeOptions,
        opts: &CallOptions,
    ) -> Result<MergeOutcome> {
        let flag = match merge.ff {
            FastForwardMode::Auto => "--ff",
            FastForwardMode::Only => "--ff-only",
            FastForwardMode::No => "--no-ff",
        };
        if merge.squash && merge.ff == FastForwardMode::No {
            return Err(invalid_argument(
                "error.rewrite.mergeSquashNoFf",
                "A squash merge never creates a commit.",
                &[],
            ));
        }
        if merge.squash && merge.message.is_some() {
            return Err(invalid_argument(
                "error.rewrite.mergeSquashMessage",
                "A squash merge commits nothing to give a message.",
                &[],
            ));
        }
        if let Some(m) = &merge.message
            && (m.trim().is_empty() || m.contains('\0'))
        {
            return Err(invalid_argument(
                "error.rewrite.mergeMessage",
                "The merge message is empty or invalid.",
                &[],
            ));
        }
        if repo.is_bare {
            return Err(bare_error());
        }
        let before = self.ctx.operation_state(repo, opts).await?;

        let mut b = self.ctx.git(repo).sub("merge").flag("--no-edit").flag(flag);
        if merge.squash {
            b = b.flag("--squash");
        }
        if merge.allow_unrelated_histories {
            b = b.flag("--allow-unrelated-histories");
        }
        if merge.no_verify {
            b = b.flag("--no-verify");
        }
        b = b.env(&NO_EDITOR_ENV).no_timeout();
        let mut message_file: Option<String> = None;
        if let Some(message) = &merge.message {
            // `git merge -F -` does not read stdin (git 2.43); the message goes through a file
            // under the git directory, never through argv.
            let dir = self.ctx.git_dir_file(repo, &["gitaverse"]);
            let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
            let file = self.ctx.path().join(&[&dir, &format!("merge-msg-{n}")]);
            self.ctx.fs().mkdirp(Path::new(&dir), opts).await?;
            self.ctx
                .fs()
                .write_file_atomic(Path::new(&file), message.as_bytes(), opts)
                .await?;
            b = b.opt("-F", &file).flag("--cleanup=whitespace");
            message_file = Some(file);
        }
        b = b.rev(&merge.source);
        let r = self.ctx.run(b, opts, &*MERGE_RULES).await;
        if let Some(file) = message_file {
            let removed = self
                .ctx
                .fs()
                .remove(
                    Path::new(&file),
                    &RemoveOptions { recursive: false },
                    &CallOptions::default(),
                )
                .await;
            if let Err(e) = removed {
                tracing::warn!(code = %e.code(), "rewrite.merge.messageCleanupFailed");
            }
        }
        let (output, head) = match self.ctx.settle(repo, r, Some(&before), opts).await? {
            Settled::Stopped(outcome) => return Ok(MergeOutcome::Stopped(outcome)),
            Settled::Done { output, head } => (output, head),
        };
        let said = text(&output.stdout);
        Ok(if matches(UP_TO_DATE.as_ref(), &said) {
            MergeOutcome::UpToDate { head }
        } else if merge.squash {
            MergeOutcome::Squashed { head }
        } else if matches(FAST_FORWARD.as_ref(), &said) {
            MergeOutcome::FastForward { head }
        } else {
            MergeOutcome::Merged { head }
        })
    }

    /// `git merge-tree --write-tree -z [--merge-base=<base>] --end-of-options <ours> <theirs>`
    /// (exit 1 = conflicts). Read-only for refs, index and worktree; cancellation kills it.
    async fn preview_impl(
        &self,
        repo: &RepositoryInfo,
        base: Option<&Revspec>,
        ours: &Revspec,
        theirs: &Revspec,
        opts: &CallOptions,
    ) -> Result<MergePreview> {
        let mut b = self
            .ctx
            .git(repo)
            .sub("merge-tree")
            .flag("--write-tree")
            .flag("-z");
        if let Some(base) = base {
            let v = &self.ctx.deps().installation.version;
            if v.major < 2 || (v.major == 2 && v.minor < 40) {
                return Err(engine_error(
                    ErrorCode::Unsupported,
                    "error.rewrite.mergeBaseOption",
                    "Choosing the merge base needs git 2.40 or later.",
                    vec![("gitVersion", v.raw.clone().into())],
                    &[],
                ));
            }
            b = b.opt("--merge-base", base.as_str());
        }
        b = b.read_only().expect_exit(&[0, 1]).rev(ours).rev(theirs);
        let out = self.ctx.run(b, opts, &*PREVIEW_RULES).await?;
        let parsed = parse_merge_tree_output(&out.stdout)?;
        Ok(MergePreview {
            tree: parsed.tree,
            clean: out.exit_code == 0,
            conflicts: parsed.conflicts,
            messages: parsed.messages,
        })
    }
}

impl MergePort for MergeCli {
    fn merge<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        merge: &'a MergeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeOutcome>> {
        Box::pin(self.merge_impl(repo, merge, opts))
    }

    fn preview<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        base: Option<&'a Revspec>,
        ours: &'a Revspec,
        theirs: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergePreview>> {
        Box::pin(self.preview_impl(repo, base, ours, theirs, opts))
    }
}

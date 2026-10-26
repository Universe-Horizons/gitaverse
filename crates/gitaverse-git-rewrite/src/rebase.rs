//! `RebaseCli`: `git rebase` (onto, range, `--root`, `--rebase-merges`, autostash,
//! update-refs) and interactive rebases driven through the [`SequenceEditorBridge`](
//! crate::SequenceEditorBridge). Port of `rewrite/rebase.ts`.

use std::sync::{Arc, LazyLock};

use gitaverse_domain::{RepositoryInfo, RepositoryOperationState};
use gitaverse_git_write::internal::{Refinement, text, without_signal};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    AutostashOutcome, RebaseMerges, RebasePort, RebaseStartOptions, SequenceOutcome,
};
use regex::Regex;

use crate::bridge::{BridgeSession, NO_EDITOR_ENV};
use crate::context::{
    RewriteContext, Settled, bare_error, engine_error, invalid_argument, matcher_of, matches,
    operation_kind, pattern, unmerged_refusal,
};
use crate::todo::{choose_comment_char, render_rebase_todo};

pub(crate) static REBASE_RULES: LazyLock<[Refinement; 5]> = LazyLock::new(|| {
    [
        unmerged_refusal(),
        Refinement::new(
            "error.git.rebaseDirty",
            r"^error: cannot rebase: (?:You have unstaged changes|Your index contains uncommitted changes)",
            true,
            ErrorCode::UnstagedChanges,
            "Commit or stash your changes before rebasing.",
        ),
        Refinement::new(
            "error.git.rebaseUnknownUpstream",
            r"^fatal: (?:invalid upstream|Does not point to a valid commit|no such branch)",
            true,
            ErrorCode::UnknownRevision,
            "The rebase target does not exist.",
        ),
        Refinement::new(
            "error.git.rebaseNothingToDo",
            r"^error: nothing to do$",
            true,
            ErrorCode::InvalidArgument,
            "The rebase todo has nothing to do.",
        )
        .reason("emptyTodo"),
        Refinement::new(
            "error.git.rebaseTodoInvalid",
            r"^error: (?:invalid line \d+|could not parse|invalid command)",
            true,
            ErrorCode::InvalidArgument,
            "git rejected the rebase todo.",
        )
        .reason("invalidTodo"),
    ]
});

static UP_TO_DATE: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"is up to date\.?$", true));
static AUTOSTASH_CONFLICT: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^Applying autostash resulted in conflicts\.", true));
static AUTOSTASH_APPLIED: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^Applied autostash\.", true));

/// Settled output → [`SequenceOutcome`] (shared with the sequencer and cherry-pick).
pub(crate) fn sequence_outcome(settled: Settled) -> SequenceOutcome {
    let (output, head) = match settled {
        Settled::Stopped(outcome) => return SequenceOutcome::Stopped(outcome),
        Settled::Done { output, head } => (output, head),
    };
    let said = format!("{}\n{}", output.stderr, text(&output.stdout));
    if matches(UP_TO_DATE.as_ref(), &said) {
        return SequenceOutcome::UpToDate { head };
    }
    let autostash = if matches(AUTOSTASH_CONFLICT.as_ref(), &said) {
        Some(AutostashOutcome::Conflicted)
    } else if matches(AUTOSTASH_APPLIED.as_ref(), &said) {
        Some(AutostashOutcome::Applied)
    } else {
        None
    };
    SequenceOutcome::Completed { head, autostash }
}

/// Git CLI implementation of [`RebasePort`].
#[derive(Debug, Clone)]
pub(crate) struct RebaseCli {
    ctx: Arc<RewriteContext>,
}

impl RebaseCli {
    pub(crate) fn new(ctx: Arc<RewriteContext>) -> Self {
        Self { ctx }
    }

    /// `git rebase [-i] [--onto <onto>] [--root] [--rebase-merges[=rebase-cousins]]
    /// [--[no-]autostash] [--update-refs] --end-of-options <upstream|range.from> [<range.to>]`.
    ///
    /// No editor is ever opened: interactive rebases take the rendered todo and messages from
    /// the bridge; everything else runs with a no-op editor. The bridge files are removed once
    /// the rebase is no longer in progress.
    async fn start_impl(
        &self,
        repo: &RepositoryInfo,
        rebase: &RebaseStartOptions,
        opts: &CallOptions,
    ) -> Result<SequenceOutcome> {
        // Revisions are valid by type (TS `checkRev`).
        let root = rebase.root;
        if root && (rebase.upstream.is_some() || rebase.range.is_some()) {
            return Err(invalid_argument(
                "error.rewrite.rebaseRoot",
                "A root rebase takes neither an upstream nor a range.",
                &[],
            ));
        }
        if !root && rebase.upstream.is_none() && rebase.range.is_none() {
            return Err(invalid_argument(
                "error.rewrite.rebaseUpstream",
                "A rebase needs an upstream.",
                &[],
            ));
        }
        if rebase.range.is_some() && rebase.onto.is_none() && rebase.upstream.is_none() {
            return Err(invalid_argument(
                "error.rewrite.rebaseRangeTarget",
                "A range rebase needs a target.",
                &[],
            ));
        }
        let mut branch: Option<String> = None;
        if let Some(to) = rebase.range.as_ref().and_then(|r| r.to.as_ref()) {
            match to.as_str().strip_prefix("refs/heads/") {
                // `git rebase <upstream> <branch>` wants the short name (a full name would
                // detach HEAD).
                Some(short) if !short.is_empty() => branch = Some(short.to_owned()),
                _ => {
                    return Err(invalid_argument(
                        "error.rewrite.rebaseBranch",
                        "The branch to rebase must be a full name under refs/heads/.",
                        &[],
                    ));
                }
            }
        }
        if repo.is_bare {
            return Err(bare_error());
        }

        let before = self.ctx.operation_state(repo, opts).await?;
        let mut session = BridgeSession::no_editor();
        if let Some(todo) = &rebase.interactive {
            let rendered = render_rebase_todo(todo)?;
            let comment_char =
                choose_comment_char(rendered.messages.iter().map(|(_, m)| m.as_str()))?;
            if before != RepositoryOperationState::None {
                // Never touch the bridge files of an operation that is still in progress.
                return Err(engine_error(
                    ErrorCode::OperationInProgress,
                    "error.rewrite.inProgress",
                    "Another git operation is in progress.",
                    vec![("operation", operation_kind(&before).into())],
                    &[],
                ));
            }
            session = self
                .ctx
                .bridge()
                .prepare(repo, &rendered, comment_char, opts)
                .await?;
        }

        let mut b = self.ctx.git(repo);
        if let Some(c) = session.comment_char {
            b = b.config("core.commentChar", &c.to_string());
        }
        b = b.sub("rebase");
        if rebase.interactive.is_some() {
            b = b.flag("--interactive");
        }
        let target = if rebase.range.is_none() {
            rebase.onto.as_ref()
        } else {
            rebase.onto.as_ref().or(rebase.upstream.as_ref())
        };
        if let Some(target) = target {
            b = b.opt("--onto", target.as_str());
        }
        if root {
            b = b.flag("--root");
        }
        match rebase.rebase_merges {
            RebaseMerges::Off => {}
            RebaseMerges::On => b = b.flag("--rebase-merges"),
            RebaseMerges::RebaseCousins => b = b.flag("--rebase-merges=rebase-cousins"),
        }
        match rebase.autostash {
            Some(true) => b = b.flag("--autostash"),
            Some(false) => b = b.flag("--no-autostash"),
            None => {}
        }
        if rebase.update_refs {
            b = b.flag("--update-refs");
        }
        b = b.env(&session.env_pairs()).no_timeout();
        let from = match &rebase.range {
            None => rebase.upstream.as_ref(),
            Some(range) => Some(&range.from),
        };
        if let Some(from) = from {
            b = b.rev(from);
        }
        if let Some(branch) = &branch {
            b = b.arg(branch);
        }

        let r = self.ctx.run(b, opts, &*REBASE_RULES).await;
        if let Err(e) = &r
            && matcher_of(e) == "rebaseTodoInvalid"
        {
            // git keeps the rebase open for `--edit-todo`; our todo cannot be edited there, so
            // the rebase is abandoned and the refusal reported.
            self.abandon(repo, opts).await;
            return Err(e.clone());
        }
        let settled = self.ctx.settle(repo, r, Some(&before), opts).await;
        if rebase.interactive.is_some() && !matches!(settled, Ok(Settled::Stopped(_))) {
            self.ctx.bridge().cleanup(repo).await;
        }
        settled.map(sequence_outcome)
    }

    /// `git rebase --abort` of a rebase git left open after refusing the todo; never fails.
    async fn abandon(&self, repo: &RepositoryInfo, opts: &CallOptions) {
        let q = without_signal(opts);
        let op = self.ctx.operation_state(repo, &q).await;
        if let Ok(RepositoryOperationState::Rebase { .. }) = op {
            let r = self
                .ctx
                .run(
                    self.ctx
                        .git(repo)
                        .sub("rebase")
                        .flag("--abort")
                        .env(&NO_EDITOR_ENV),
                    &q,
                    &[],
                )
                .await;
            if let Err(e) = r {
                tracing::warn!(code = %e.code(), "rewrite.rebase.abandonFailed");
            }
        }
        self.ctx.bridge().cleanup(repo).await;
    }
}

impl RebasePort for RebaseCli {
    fn start<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rebase: &'a RebaseStartOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        Box::pin(self.start_impl(repo, rebase, opts))
    }
}

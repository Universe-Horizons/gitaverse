//! Commit commands (F-043, F-044, F-047, F-053): commit with co-author trailers, amend (warning
//! when the commit is published), reword HEAD keeping its tree. Undo is the pipeline's default:
//! the branch goes back to the previous commit (compare-and-swap) and the index to its
//! snapshot. Port of `local/handlers/commit.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, CommandContext, CommandHandler, OperationKind, OutputChunk, OutputStream,
    ParamIssue, RefsTouched, Warning,
};
use gitaverse_app_queries::PublishedStateService;
use gitaverse_domain::{ChangeArea, Oid, Revspec};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{CommitOptions, Pathspec, ReadTreeOptions, SignMode, WriteTreeOptions};

use crate::published::published_warnings;
use crate::support::{Issues, born_head, local_error};
use crate::trailers::preview_trailers;
use crate::types::{AmendMessageParams, CommitParams};

/// Forwards the output of a rejecting hook as `op.output` (the error keeps it too).
pub(crate) fn forward_hook_output<T>(ctx: &CommandContext, r: Result<T>) -> Result<T> {
    if let Err(e) = &r
        && e.code() == ErrorCode::HookRejected
        && let Some(out) = e.details().get("hookOutput").and_then(|v| v.as_str())
        && !out.is_empty()
    {
        ctx.output(&OutputChunk {
            stream: OutputStream::Stderr,
            text: out.to_owned(),
        });
    }
    r
}

async fn amend_warnings(
    ctx: &CommandContext,
    published: &PublishedStateService,
) -> Result<Vec<Warning>> {
    let (_, oid) = born_head(ctx).await?;
    published_warnings(
        ctx,
        published,
        &[oid],
        "commit.amendPublished",
        "The commit being amended was already pushed; others may have it.",
    )
    .await
}

fn subject(message: &str) -> &str {
    message.split('\n').next().unwrap_or("")
}

fn sign_mode(sign: Option<bool>) -> SignMode {
    match sign {
        None => SignMode::Default,
        Some(true) => SignMode::Sign,
        Some(false) => SignMode::NoSign,
    }
}

/// The `commit` handler.
pub(crate) struct CommitHandler {
    pub(crate) published: Arc<PublishedStateService>,
}

impl CommandHandler for CommitHandler {
    type Params = CommitParams;
    type Output = Oid;

    local_meta!("commit");

    // A commit concludes a merge, cherry-pick or revert whose conflicts were resolved.
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Only(vec![
            OperationKind::Merge,
            OperationKind::CherryPick,
            OperationKind::Revert,
        ])
    }

    fn validate(&self, p: &CommitParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.message(&p.message, "message");
        i.check(
            p.co_authors.len() <= 100,
            "coAuthors",
            "at most 100 co-authors",
        );
        for (n, who) in p.co_authors.iter().enumerate() {
            i.length(&who.name, 0, 1024, &format!("coAuthors.{n}.name"));
            i.length(&who.email, 1, 1024, &format!("coAuthors.{n}.email"));
        }
        i.into_vec()
    }

    fn describe(&self, p: &CommitParams) -> Message {
        if p.amend {
            Message::new("local.commit.describeAmend", "Amend the last commit")
        } else {
            let s = subject(&p.message);
            Message::new("local.commit.describe", format!("Commit: {s}")).with_param("subject", s)
        }
    }

    fn touches(&self, _p: &CommitParams) -> Vec<ChangeArea> {
        vec![
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Index,
            ChangeArea::OpState,
        ]
    }

    fn refs_touched(&self, _p: &CommitParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &CommitParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CommitParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            if p.amend {
                amend_warnings(ctx, &self.published).await
            } else {
                Ok(Vec::new())
            }
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CommitParams,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(async move {
            let r = ctx
                .engine
                .commit
                .commit(
                    ctx.info(),
                    &CommitOptions {
                        message: preview_trailers(&p.message, &p.co_authors),
                        amend: p.amend,
                        no_verify: p.no_verify,
                        sign: sign_mode(p.sign),
                        allow_empty: p.allow_empty,
                        ..CommitOptions::default()
                    },
                    &ctx.call_options(),
                )
                .await;
            forward_hook_output(ctx, r)
        })
    }
}

/// Rewords HEAD without including staged changes: the index is swapped for HEAD's tree around
/// `commit --amend` and put back afterwards (also when the commit fails).
async fn amend_message_only(ctx: &CommandContext, p: &AmendMessageParams) -> Result<Oid> {
    let repo = ctx.info();
    let o = ctx.call_options();
    let (_, head) = born_head(ctx).await?;
    let commit = ctx.engine.log.commit(repo, &head, &o).await?;
    let saved = match ctx
        .engine
        .ref_update
        .write_tree(repo, &WriteTreeOptions::default(), &o)
        .await
    {
        Ok(tree) => tree,
        Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
        Err(_) => {
            return Err(local_error(
                ErrorCode::PreconditionFailed,
                "local.amendMessage.unmerged",
                "The index has unresolved conflicts.",
            ));
        }
    };
    let reset = ReadTreeOptions {
        reset: true,
        index_file: None,
    };
    ctx.engine
        .ref_update
        .read_tree(repo, &Revspec::parse(commit.tree.as_str())?, &reset, &o)
        .await?;
    let r = ctx
        .engine
        .commit
        .commit(
            repo,
            &CommitOptions {
                message: p.message.clone(),
                amend: true,
                no_verify: p.no_verify,
                allow_empty: true,
                ..CommitOptions::default()
            },
            &o,
        )
        .await;
    let r = forward_hook_output(ctx, r);
    // Put the staged changes back whatever happened (no cancellation: this must not be torn).
    let uncancellable = CallOptions::default();
    ctx.engine
        .ref_update
        .read_tree(
            repo,
            &Revspec::parse(saved.as_str())?,
            &reset,
            &uncancellable,
        )
        .await?;
    // Best effort: a stale stat cache only costs git a rescan later.
    let _refreshed = ctx
        .engine
        .ref_update
        .update_index_refresh(repo, &uncancellable)
        .await;
    r
}

/// The `commit.amendMessage` handler.
pub(crate) struct AmendMessageHandler {
    pub(crate) published: Arc<PublishedStateService>,
}

impl CommandHandler for AmendMessageHandler {
    type Params = AmendMessageParams;
    type Output = Oid;

    local_meta!("commit.amendMessage");

    fn validate(&self, p: &AmendMessageParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.message(&p.message, "message");
        i.into_vec()
    }

    fn describe(&self, _p: &AmendMessageParams) -> Message {
        Message::new(
            "local.commit.describeReword",
            "Edit the last commit message",
        )
    }

    fn touches(&self, _p: &AmendMessageParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Head, ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &AmendMessageParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &AmendMessageParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a AmendMessageParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(amend_warnings(ctx, &self.published))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a AmendMessageParams,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(amend_message_only(ctx, p))
    }
}

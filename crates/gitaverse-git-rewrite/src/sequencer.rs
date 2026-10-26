//! `SequencerCli`: continue, skip and abort of the merge, rebase, cherry-pick or revert in
//! progress, and the in-progress state for the banner (F-087, F-090). The operation is read
//! from git's state files, so an operation started outside the app, or one whose process was
//! killed, is handled the same way. Port of `rewrite/sequencer.ts`.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{Oid, RepositoryInfo, RepositoryOperationState};
use gitaverse_git_write::internal::{Refinement, without_signal};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, DetailValue, ErrorCode, Result};
use gitaverse_ports::{SequenceOutcome, SequencerPort, SequencerState};

use crate::bridge::{BridgeSession, NO_EDITOR_ENV};
use crate::context::{RewriteContext, Settled, engine_error, unmerged_refusal};
use crate::rebase::sequence_outcome;

/// The command family whose `--continue/--skip/--abort` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Rebase,
    Merge,
    CherryPick,
    Revert,
}

impl Family {
    fn subcommand(self) -> &'static str {
        match self {
            Self::Rebase => "rebase",
            Self::Merge => "merge",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}

static SEQUENCER_RULES: LazyLock<[Refinement; 2]> = LazyLock::new(|| {
    [
        unmerged_refusal(),
        Refinement::new(
            "error.git.sequencerNothing",
            r"^(?:fatal|error): (?:No rebase in progress\?|no cherry-pick or revert in progress|There is no merge (?:to abort|in progress))",
            true,
            ErrorCode::PreconditionFailed,
            "No operation is in progress.",
        )
        .reason("noOperation"),
    ]
});

/// Todo commands (long and short forms) that `git-rebase-todo` lines start with.
const TODO_COMMANDS: [&str; 24] = [
    "pick",
    "p",
    "reword",
    "r",
    "edit",
    "e",
    "squash",
    "s",
    "fixup",
    "f",
    "exec",
    "x",
    "break",
    "b",
    "drop",
    "d",
    "label",
    "l",
    "reset",
    "t",
    "merge",
    "m",
    "update-ref",
    "u",
];

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
}

/// Number of commands in a `git-rebase-todo` text (comments and blank lines ignored).
pub(crate) fn count_todo_commands(todo: &str) -> u32 {
    let n = lines(todo)
        .filter(|line| {
            let word = line.split_whitespace().next().unwrap_or("");
            TODO_COMMANDS.contains(&word)
        })
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The commit id of the last replay line of a `rebase-merge/done` text, if it is a full id.
pub(crate) fn last_done_commit(done: &str) -> Option<Oid> {
    let mut found: Option<Oid> = None;
    for line in lines(done) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let cmd = words.first().copied().unwrap_or("");
        if !TODO_COMMANDS.contains(&cmd) || cmd == "exec" || cmd == "x" {
            continue;
        }
        let candidate = match words.get(1).copied() {
            Some("-C" | "-c") => words.get(2).copied(),
            other => other,
        };
        found = Oid::parse(candidate.unwrap_or("")).ok();
    }
    found
}

fn no_operation() -> AppError {
    engine_error(
        ErrorCode::PreconditionFailed,
        "error.rewrite.noOperation",
        "No operation is in progress.",
        vec![("reason", "noOperation".into())],
        &[],
    )
}

/// Git CLI implementation of [`SequencerPort`].
#[derive(Debug, Clone)]
pub(crate) struct SequencerCli {
    ctx: Arc<RewriteContext>,
}

impl SequencerCli {
    pub(crate) fn new(ctx: Arc<RewriteContext>) -> Self {
        Self { ctx }
    }

    /// The family whose `--continue/--skip/--abort` applies, or `None` when none.
    async fn family(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<Option<Family>> {
        let op = self.ctx.operation_state(repo, opts).await?;
        Ok(match op {
            RepositoryOperationState::Rebase { .. } => {
                // `rebase-apply/` also holds a `git am` session, which `git rebase` refuses to
                // touch and `git am` is not an allowed subcommand.
                let applying = self.ctx.git_dir_file(repo, &["rebase-apply", "applying"]);
                if self.ctx.fs().exists(Path::new(&applying), opts).await {
                    return Err(engine_error(
                        ErrorCode::Unsupported,
                        "error.rewrite.amInProgress",
                        "A git am session is in progress.",
                        vec![("reason", "amInProgress".into())],
                        &[],
                    ));
                }
                Some(Family::Rebase)
            }
            RepositoryOperationState::Merge { .. } => Some(Family::Merge),
            RepositoryOperationState::CherryPick { .. } => Some(Family::CherryPick),
            RepositoryOperationState::Revert { .. } => Some(Family::Revert),
            RepositoryOperationState::Bisect | RepositoryOperationState::None => None,
        })
    }

    /// Removes the bridge files once no operation is in progress any more.
    async fn cleanup_when_done(&self, repo: &RepositoryInfo, opts: &CallOptions) {
        let still = self.ctx.operation_state(repo, &without_signal(opts)).await;
        if let Ok(RepositoryOperationState::None) = still {
            self.ctx.bridge().cleanup(repo).await;
        }
    }

    async fn run(
        &self,
        repo: &RepositoryInfo,
        family: Family,
        verb: &str,
        opts: &CallOptions,
    ) -> Result<SequenceOutcome> {
        let session = if family == Family::Rebase {
            self.ctx.bridge().resume(repo, opts).await?
        } else {
            BridgeSession::no_editor()
        };
        let mut b = self.ctx.git(repo);
        if let Some(c) = session.comment_char {
            b = b.config("core.commentChar", &c.to_string());
        }
        b = b
            .sub(family.subcommand())
            .flag(verb)
            .env(&session.env_pairs())
            .no_timeout();
        let r = self.ctx.run(b, opts, &*SEQUENCER_RULES).await;
        let settled = self.ctx.settle(repo, r, None, opts).await;
        if family == Family::Rebase && !matches!(settled, Ok(Settled::Stopped(_))) {
            self.cleanup_when_done(repo, opts).await;
        }
        settled.map(sequence_outcome)
    }

    async fn state_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<SequencerState> {
        let operation = self.ctx.operation_state(repo, opts).await?;
        let conflicts = self.ctx.conflicts(repo, None, opts).await?;
        if !matches!(operation, RepositoryOperationState::Rebase { .. }) {
            return Ok(SequencerState {
                operation,
                conflicts,
                stopped_at: None,
                remaining: None,
            });
        }
        let fs = self.ctx.fs();
        let file = |name: &str| self.ctx.git_dir_file(repo, &["rebase-merge", name]);
        let mut stopped_at = fs
            .read_text(Path::new(&file("stopped-sha")), opts)
            .await
            .ok()
            .and_then(|s| Oid::parse(s.trim()).ok());
        if stopped_at.is_none()
            && let Ok(done) = fs.read_text(Path::new(&file("done")), opts).await
        {
            stopped_at = last_done_commit(&done);
        }
        let remaining = fs
            .read_text(Path::new(&file("git-rebase-todo")), opts)
            .await
            .ok()
            .map(|todo| count_todo_commands(&todo));
        Ok(SequencerState {
            operation,
            conflicts,
            stopped_at,
            remaining,
        })
    }

    /// `git <op> --continue`; refused (nothing runs) while unmerged paths remain.
    async fn continue_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<SequenceOutcome> {
        let Some(family) = self.family(repo, opts).await? else {
            return Err(no_operation());
        };
        let conflicts = self.ctx.conflicts(repo, None, opts).await?;
        if !conflicts.is_empty() {
            let paths: Vec<DetailValue> = conflicts
                .iter()
                .take(20)
                .map(|c| c.path.as_str().into())
                .collect();
            return Err(engine_error(
                ErrorCode::Conflict,
                "error.rewrite.unresolvedConflicts",
                "Resolve the conflicted files first.",
                vec![
                    ("reason", "unresolvedConflicts".into()),
                    ("paths", DetailValue::List(paths)),
                ],
                &[],
            ));
        }
        self.run(repo, family, "--continue", opts).await
    }

    /// `git <op> --skip` (not for a merge).
    async fn skip_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<SequenceOutcome> {
        let Some(family) = self.family(repo, opts).await? else {
            return Err(no_operation());
        };
        if family == Family::Merge {
            return Err(engine_error(
                ErrorCode::PreconditionFailed,
                "error.rewrite.skipUnsupported",
                "A merge cannot be skipped.",
                vec![("reason", "skipUnsupported".into())],
                &[],
            ));
        }
        self.run(repo, family, "--skip", opts).await
    }

    /// `git <op> --abort`.
    async fn abort_impl(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<()> {
        let Some(family) = self.family(repo, opts).await? else {
            return Err(no_operation());
        };
        let b = self
            .ctx
            .git(repo)
            .sub(family.subcommand())
            .flag("--abort")
            .env(&NO_EDITOR_ENV)
            .no_timeout();
        let r = self.ctx.run(b, opts, &*SEQUENCER_RULES).await;
        if family == Family::Rebase {
            self.cleanup_when_done(repo, opts).await;
        }
        r.map(drop)
    }
}

impl SequencerPort for SequencerCli {
    fn state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequencerState>> {
        Box::pin(self.state_impl(repo, opts))
    }

    fn continue_operation<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        Box::pin(self.continue_impl(repo, opts))
    }

    fn skip<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        Box::pin(self.skip_impl(repo, opts))
    }

    fn abort<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.abort_impl(repo, opts))
    }
}

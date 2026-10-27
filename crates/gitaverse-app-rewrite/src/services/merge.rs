//! `MergeService` (F-085, F-086, F-098 preview) and `SquashMergeService` (F-099). Port of
//! `rewrite/services/merge.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, OperationKind, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{Oid, Revspec};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{FastForwardMode, MergePreview};
use serde::Serialize;

use super::facade::{RewriteFacade, RewriteServiceDeps};
use crate::internal::history::range_commits;
use crate::internal::support::{rewrite_error, short_ref};
use crate::types::{
    AbortResult, FastForwardParams, MergeParams, RewriteOutcome, SequenceResult, SequencerParams,
    SquashMergeParams,
};

/// Options of [`MergeService::merge`] (TS `MergeRequest`, which extends `RunOptions`).
#[derive(Debug, Clone, Default)]
pub struct MergeRequest {
    /// Default `auto`.
    pub ff: Option<FastForwardMode>,
    /// The merge commit message (git's default when absent).
    pub message: Option<String>,
    /// Allow merging histories without a common ancestor.
    pub allow_unrelated_histories: bool,
    /// Skip the `pre-merge-commit` and `commit-msg` hooks.
    pub no_verify: bool,
    /// Operation id and cancellation.
    pub run: RunOptions,
}

/// What merging `theirs` into `ours` would do (TS `MergeAnalysis`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeAnalysis {
    /// The receiving commit.
    pub ours: Oid,
    /// The merged commit.
    pub theirs: Oid,
    /// `None` (JSON `null`) for unrelated histories.
    pub merge_base: Option<Oid>,
    /// `theirs` is already contained in `ours`.
    pub up_to_date: bool,
    /// `ours` is an ancestor of `theirs` (F-086 "Fast-forward X to Y").
    pub fast_forward: bool,
    /// The merge computed by `merge-tree` (absent when up to date or for unrelated histories).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<MergePreview>,
}

/// Options of [`MergeService::analyze`] (TS `MergeAnalyzeOptions`, which extends
/// `CallOptions`).
#[derive(Debug, Clone, Default)]
pub struct MergeAnalyzeOptions {
    /// The receiving side (default HEAD).
    pub ours: Option<String>,
    /// Cancellation.
    pub call: CallOptions,
}

/// Merging branches into the checked-out branch.
#[derive(Debug, Clone)]
pub struct MergeService {
    facade: RewriteFacade,
}

impl MergeService {
    /// A service over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
        }
    }

    /// Merges `source` (a branch, ref or commit) into HEAD (F-085).
    ///
    /// # Errors
    ///
    /// The `merge` command's errors (`InvalidArgument`, `UnknownRevision`, `NonFastForward`,
    /// `UnrelatedHistories`, ...).
    pub async fn merge(
        &self,
        session: &Arc<RepositorySession>,
        source: &str,
        o: &MergeRequest,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let params = MergeParams {
            source: source.to_owned(),
            ff: o.ff.unwrap_or_default(),
            message: o.message.clone(),
            allow_unrelated_histories: o.allow_unrelated_histories,
            no_verify: o.no_verify,
        };
        self.facade.command(session, "merge", &params, &o.run).await
    }

    /// Fast-forwards a local branch (default: the checked-out one) to `target` (F-086);
    /// refused with `NonFastForward` when it is not an ancestor.
    ///
    /// # Errors
    ///
    /// The `merge.fastForward` command's errors.
    pub async fn fast_forward(
        &self,
        session: &Arc<RepositorySession>,
        target: &str,
        branch: Option<&str>,
        o: &RunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let params = FastForwardParams {
            branch: branch.map(str::to_owned),
            target: target.to_owned(),
        };
        self.facade
            .command(session, "merge.fastForward", &params, o)
            .await
    }

    /// What merging `source` would do, without touching index or worktree: up to date,
    /// fast-forward, or the `merge-tree` result with its conflicts (F-098, merge preview).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a malformed revision, `UnknownRevision`, `Unsupported` without
    /// rewrite ports.
    pub async fn analyze(
        &self,
        session: &Arc<RepositorySession>,
        source: &str,
        o: &MergeAnalyzeOptions,
    ) -> Result<MergeAnalysis> {
        let ports = self.facade.ports(session)?;
        let repo = &session.info;
        let log = &session.engine.log;
        let ours_rev = Revspec::parse(o.ours.as_deref().unwrap_or("HEAD"))?;
        let theirs_rev = Revspec::parse(source)?;
        let ours = log.rev_parse(repo, &ours_rev, &o.call).await?;
        let theirs = log.rev_parse(repo, &theirs_rev, &o.call).await?;
        let ours_at = Revspec::from(ours.clone());
        let theirs_at = Revspec::from(theirs.clone());
        let base = log.merge_base(repo, &ours_at, &theirs_at, &o.call).await?;
        let up_to_date = base.as_ref() == Some(&theirs);
        let fast_forward = !up_to_date && base.as_ref() == Some(&ours);
        let mut result = MergeAnalysis {
            ours,
            theirs,
            merge_base: base,
            up_to_date,
            fast_forward,
            preview: None,
        };
        if up_to_date || result.merge_base.is_none() {
            return Ok(result);
        }
        let preview = ports
            .merge
            .preview(repo, None, &ours_at, &theirs_at, &o.call)
            .await?;
        result.preview = Some(preview);
        Ok(result)
    }

    /// Aborts the merge in progress.
    ///
    /// # Errors
    ///
    /// The `rewrite.abort` command's errors (`Stale` when another operation is in progress).
    pub async fn abort(
        &self,
        session: &Arc<RepositorySession>,
        o: &RunOptions,
    ) -> Result<CommandResult<AbortResult>> {
        self.facade
            .command(
                session,
                "rewrite.abort",
                &SequencerParams {
                    expect: Some(OperationKind::Merge),
                },
                o,
            )
            .await
    }

    /// Concludes the merge in progress (all conflicts resolved): `git merge --continue`. TS
    /// `continue`.
    ///
    /// # Errors
    ///
    /// The `rewrite.continue` command's errors.
    pub async fn continue_operation(
        &self,
        session: &Arc<RepositorySession>,
        o: &RunOptions,
    ) -> Result<CommandResult<SequenceResult>> {
        self.facade
            .command(
                session,
                "rewrite.continue",
                &SequencerParams {
                    expect: Some(OperationKind::Merge),
                },
                o,
            )
            .await
    }
}

/// Most commit subjects listed in a suggested squash message.
const SQUASH_MESSAGE_MAX_COMMITS: usize = 1000;

/// Squash merges: the changes of a branch staged as one commit to write (F-099).
#[derive(Debug, Clone)]
pub struct SquashMergeService {
    facade: RewriteFacade,
}

impl SquashMergeService {
    /// A service over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
        }
    }

    /// Stages the changes of `source` without committing.
    ///
    /// # Errors
    ///
    /// The `merge.squash` command's errors.
    pub async fn squash(
        &self,
        session: &Arc<RepositorySession>,
        source: &str,
        allow_unrelated_histories: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let params = SquashMergeParams {
            source: source.to_owned(),
            allow_unrelated_histories,
        };
        self.facade
            .command(session, "merge.squash", &params, o)
            .await
    }

    /// A suggested message for the squash commit: a title naming the source and the subjects
    /// of the squashed commits, oldest first (at most 1000; a final line says there are more).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`rewrite.squash.source`) for a source that is not a revision; the
    /// history read's errors.
    pub async fn suggested_message(
        &self,
        session: &Arc<RepositorySession>,
        source: &str,
        o: &CallOptions,
    ) -> Result<String> {
        let range = match Revspec::parse(&format!("HEAD..{source}")) {
            Ok(r) if !source.starts_with('-') => r,
            _ => {
                return Err(rewrite_error(
                    ErrorCode::InvalidArgument,
                    "rewrite.squash.source",
                    "Not a revision.",
                )
                .with_detail("source", source));
            }
        };
        let commits = range_commits(
            &*session.engine.log,
            &session.info,
            &range,
            SQUASH_MESSAGE_MAX_COMMITS,
            o,
        )
        .await?;
        let mut lines: Vec<String> = commits
            .commits
            .iter()
            .map(|c| format!("* {}", c.subject))
            .collect();
        if commits.truncated {
            lines.push("* ...".to_owned());
        }
        let title = format!("Squashed merge of {}", short_ref(source));
        Ok(if lines.is_empty() {
            format!("{title}\n")
        } else {
            format!("{title}\n\n{}\n", lines.join("\n"))
        })
    }
}

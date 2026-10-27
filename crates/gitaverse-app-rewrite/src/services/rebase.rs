//! `RebaseService` (F-087, F-088, F-095, F-100) and `CherryPickService` (F-089, F-096): plans,
//! plain and interactive rebases, reword/drop from the graph, single and multi cherry-picks.
//! Port of `rewrite/services/rebase.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, OperationKind, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{Commit, Oid, Revspec};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::RebaseMerges;

use super::facade::{RewriteFacade, RewriteServiceDeps};
use crate::internal::history::{MAX_RANGE_COMMITS, range_commits, range_too_large};
use crate::internal::support::{rev, rewrite_error};
use crate::plan::{PlanCommit, RebasePlan};
use crate::types::{
    AbortResult, CherryPickParams, CherryPickResult, RebaseParams, RebaseRange, RewriteOutcome,
    SequenceResult, SequencerParams,
};

/// Options of a rebase run (TS `RebaseRunOptions`, which extends `RunOptions`).
#[derive(Debug, Clone, Default)]
pub struct RebaseRunOptions {
    /// Overrides the plan's range (required when the plan has none).
    pub range: Option<RebaseRange>,
    /// `--rebase-merges` (`RebaseCousins` for the cousins mode).
    pub rebase_merges: RebaseMerges,
    /// `Some(true)`/`Some(false)`: `--[no-]autostash`; `None`: the repository's
    /// `rebase.autoStash`.
    pub autostash: Option<bool>,
    /// `--update-refs`: also move branches that point into the rebased commits.
    pub update_refs: bool,
    /// Operation id and cancellation.
    pub run: RunOptions,
}

/// Options of [`RebaseService::plan`] (TS `RebasePlanOptions`, which extends `CallOptions`).
#[derive(Debug, Clone, Default)]
pub struct RebasePlanOptions {
    /// Most commits accepted (default 10 000); more is `InvalidArgument`.
    pub limit: Option<usize>,
    /// Cancellation.
    pub call: CallOptions,
}

/// The revision range a plan replays (`<base>..<tip>`, or `<tip>` for a root rebase).
fn range_revision(range: &RebaseRange) -> Result<String> {
    let tip = range.to.as_deref().unwrap_or("HEAD");
    if range.is_root() {
        return Ok(tip.to_owned());
    }
    let Some(base) = range.from.as_deref().or(range.upstream.as_deref()) else {
        return Err(rewrite_error(
            ErrorCode::InvalidArgument,
            "rewrite.rebase.noBase",
            "The range needs an upstream, a start or the root.",
        ));
    };
    Ok(format!("{base}..{tip}"))
}

fn params_of(plan: &RebasePlan, range: &RebaseRange, o: &RebaseRunOptions) -> RebaseParams {
    RebaseParams {
        plan: (!plan.is_plain()).then(|| plan.entries().to_vec()),
        rebase_merges: o.rebase_merges,
        autostash: o.autostash,
        update_refs: o.update_refs,
        ..RebaseParams::of_range(range)
    }
}

fn sequencer(expect: OperationKind) -> SequencerParams {
    SequencerParams {
        expect: Some(expect),
    }
}

fn commits_of(commits: &[gitaverse_domain::CommitSummary]) -> Vec<PlanCommit> {
    commits
        .iter()
        .map(|c| PlanCommit::new(c.oid.as_str(), Some(c.subject.clone())))
        .collect()
}

/// Rebasing branches: plain, interactive (plans) and the graph shortcuts.
#[derive(Debug, Clone)]
pub struct RebaseService {
    facade: RewriteFacade,
}

impl RebaseService {
    /// A service over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
        }
    }

    /// The plan of a plain rebase of `range`: one `pick` per commit, oldest first (merges are
    /// left out, as `git rebase` does without `--rebase-merges`). Edit it and pass it to
    /// [`run`](Self::run).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a range without a base or above the limit, `UnknownRevision`,
    /// `Cancelled`.
    pub async fn plan(
        &self,
        session: &Arc<RepositorySession>,
        range: &RebaseRange,
        o: &RebasePlanOptions,
    ) -> Result<RebasePlan> {
        let revision = Revspec::parse(&range_revision(range)?)?;
        let limit = o
            .limit
            .unwrap_or(MAX_RANGE_COMMITS)
            .clamp(1, MAX_RANGE_COMMITS);
        let read = range_commits(
            &*session.engine.log,
            &session.info,
            &revision,
            limit,
            &o.call,
        )
        .await?;
        if read.truncated {
            return Err(range_too_large(limit));
        }
        let commits: Vec<_> = read
            .commits
            .into_iter()
            .filter(|c| c.parents.len() <= 1)
            .collect();
        Ok(RebasePlan::from_commits(
            &commits_of(&commits),
            Some(range.clone()),
        ))
    }

    /// Runs `plan` (validated first): a plain rebase when it is unchanged, else an interactive
    /// one with exactly its todo. The result says whether it completed or stopped (continue,
    /// skip or abort through `OperationStateService`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid plan or a plan without a range (nothing runs); the
    /// `rebase` command's errors.
    pub async fn run(
        &self,
        session: &Arc<RepositorySession>,
        plan: &RebasePlan,
        o: &RebaseRunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let checked = plan.validate().and_then(|_| {
            o.range
                .clone()
                .or_else(|| plan.range().cloned())
                .ok_or_else(|| {
                    rewrite_error(
                        ErrorCode::InvalidArgument,
                        "rewrite.rebase.noRange",
                        "The plan does not say what to rebase onto.",
                    )
                })
        });
        self.facade
            .command_with(
                checked,
                session,
                "rebase",
                |r| params_of(plan, &r, o),
                &o.run,
            )
            .await
    }

    /// A plain rebase of `range` (F-087; a range or "onto this commit": F-100). `o.range` is
    /// ignored.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a range without a base; the `rebase` command's errors.
    pub async fn rebase(
        &self,
        session: &Arc<RepositorySession>,
        range: &RebaseRange,
        o: &RebaseRunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let checked = range_revision(range);
        self.facade
            .command_with(
                checked,
                session,
                "rebase",
                |_| RebaseParams {
                    rebase_merges: o.rebase_merges,
                    autostash: o.autostash,
                    update_refs: o.update_refs,
                    ..RebaseParams::of_range(range)
                },
                &o.run,
            )
            .await
    }

    /// Rewords commit `oid` of HEAD's history (F-095): its descendants are replayed. Refused
    /// (`PreconditionFailed`) when `oid` is not an ancestor of HEAD or merges lie in between.
    ///
    /// # Errors
    ///
    /// `InvalidArgument`, `PreconditionFailed`, `NotFound`, the `rebase` command's errors.
    pub async fn reword(
        &self,
        session: &Arc<RepositorySession>,
        oid: &str,
        message: &str,
        o: &RebaseRunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let (plan, targets) = self
            .graph_plan(session, &[oid.to_owned()], &o.run.call)
            .await?;
        let target = targets.first().map(Oid::as_str).unwrap_or_default();
        let index = plan
            .entries()
            .iter()
            .position(|e| e.oid() == Some(target))
            .unwrap_or(usize::MAX);
        let edited = plan.reword(index, message)?;
        self.run(session, &edited, o).await
    }

    /// Drops commits of HEAD's history (F-095); their descendants are replayed.
    ///
    /// # Errors
    ///
    /// As [`reword`](Self::reword).
    pub async fn drop(
        &self,
        session: &Arc<RepositorySession>,
        oids: &[String],
        o: &RebaseRunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let (plan, targets) = self.graph_plan(session, oids, &o.run.call).await?;
        let mut edited = plan;
        for target in &targets {
            let index = edited
                .entries()
                .iter()
                .position(|e| e.oid() == Some(target.as_str()))
                .unwrap_or(usize::MAX);
            edited = edited.drop(index)?;
        }
        self.run(session, &edited, o).await
    }

    /// Continues the rebase in progress. TS `continue`.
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
                &sequencer(OperationKind::Rebase),
                o,
            )
            .await
    }

    /// Skips the commit the rebase stopped at.
    ///
    /// # Errors
    ///
    /// The `rewrite.skip` command's errors.
    pub async fn skip(
        &self,
        session: &Arc<RepositorySession>,
        o: &RunOptions,
    ) -> Result<CommandResult<SequenceResult>> {
        self.facade
            .command(
                session,
                "rewrite.skip",
                &sequencer(OperationKind::Rebase),
                o,
            )
            .await
    }

    /// Aborts the rebase in progress (the branch returns to where it was).
    ///
    /// # Errors
    ///
    /// The `rewrite.abort` command's errors.
    pub async fn abort(
        &self,
        session: &Arc<RepositorySession>,
        o: &RunOptions,
    ) -> Result<CommandResult<AbortResult>> {
        self.facade
            .command(
                session,
                "rewrite.abort",
                &sequencer(OperationKind::Rebase),
                o,
            )
            .await
    }

    /// The plan from the parent of the oldest of `oids` to HEAD, for edits from the graph.
    async fn graph_plan(
        &self,
        session: &Arc<RepositorySession>,
        oids: &[String],
        o: &CallOptions,
    ) -> Result<(RebasePlan, Vec<Oid>)> {
        if oids.is_empty() {
            return Err(rewrite_error(
                ErrorCode::InvalidArgument,
                "rewrite.rebase.noCommits",
                "No commit was selected.",
            ));
        }
        let repo = &session.info;
        let log = &session.engine.log;
        let targets: Vec<Oid> = oids
            .iter()
            .map(|s| Oid::parse(s))
            .collect::<Result<Vec<_>>>()?;
        let head = rev("HEAD")?;
        let commits = log.commits(repo, &targets, o).await?;
        for c in &commits {
            if c.parents.len() > 1 {
                return Err(rewrite_error(
                    ErrorCode::PreconditionFailed,
                    "rewrite.rebase.mergeSelected",
                    "A merge commit cannot be edited this way.",
                )
                .with_detail("oid", c.oid.as_str()));
            }
            let contained = log
                .is_ancestor(repo, &Revspec::from(c.oid.clone()), &head, o)
                .await?;
            if !contained {
                return Err(not_in_history(&c.oid));
            }
        }
        let oldest = self.oldest(session, &commits, o).await?;
        let range = match oldest.parents.first() {
            None => RebaseRange::root(),
            Some(parent) => RebaseRange::upstream(parent.as_str()),
        };
        let revision = Revspec::parse(&range_revision(&range)?)?;
        let read = range_commits(&**log, repo, &revision, MAX_RANGE_COMMITS, o).await?;
        if read.truncated {
            return Err(range_too_large(MAX_RANGE_COMMITS));
        }
        if let Some(merge) = read.commits.iter().find(|c| c.parents.len() > 1) {
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.rebase.mergesInRange",
                "Merges lie between the commit and HEAD.",
            )
            .with_detail("oid", merge.oid.as_str()));
        }
        let in_range: HashSet<&Oid> = read.commits.iter().map(|c| &c.oid).collect();
        if let Some(missing) = targets.iter().find(|t| !in_range.contains(t)) {
            return Err(not_in_history(missing));
        }
        Ok((
            RebasePlan::from_commits(&commits_of(&read.commits), Some(range)),
            targets,
        ))
    }

    /// The commit of `commits` every other one descends from (by ancestry checks).
    async fn oldest<'c>(
        &self,
        session: &RepositorySession,
        commits: &'c [Commit],
        o: &CallOptions,
    ) -> Result<&'c Commit> {
        let Some((first, rest)) = commits.split_first() else {
            return Err(rewrite_error(
                ErrorCode::InvalidArgument,
                "rewrite.rebase.noCommits",
                "No commit was selected.",
            ));
        };
        let mut oldest = first;
        for c in rest {
            let older = session
                .engine
                .log
                .is_ancestor(
                    &session.info,
                    &Revspec::from(c.oid.clone()),
                    &Revspec::from(oldest.oid.clone()),
                    o,
                )
                .await?;
            if older {
                oldest = c;
            }
        }
        Ok(oldest)
    }
}

fn not_in_history(oid: &Oid) -> gitaverse_kernel::AppError {
    rewrite_error(
        ErrorCode::PreconditionFailed,
        "rewrite.rebase.notInHistory",
        "The commit is not in the history of HEAD.",
    )
    .with_detail("oid", oid.as_str())
}

/// Options of [`CherryPickService::pick`] (TS `CherryPickRequest`, which extends `RunOptions`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per git option, as in the TypeScript request"
)]
#[derive(Debug, Clone, Default)]
pub struct CherryPickRequest {
    /// Parent number (1-based) when picking a merge.
    pub mainline: Option<u32>,
    /// Apply to index and worktree only.
    pub no_commit: bool,
    /// Append "(cherry picked from commit …)".
    pub record_origin: bool,
    /// Allow commits that were empty originally.
    pub allow_empty: bool,
    /// Keep commits that become empty.
    pub keep_redundant: bool,
    /// Operation id and cancellation.
    pub run: RunOptions,
}

/// Cherry-picking commits onto HEAD.
#[derive(Debug, Clone)]
pub struct CherryPickService {
    facade: RewriteFacade,
}

impl CherryPickService {
    /// A service over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
        }
    }

    /// Applies one commit or several, in order (F-089).
    ///
    /// # Errors
    ///
    /// The `cherryPick` command's errors (`InvalidArgument` for an empty list or a malformed
    /// id).
    pub async fn pick(
        &self,
        session: &Arc<RepositorySession>,
        oids: &[String],
        o: &CherryPickRequest,
    ) -> Result<CommandResult<CherryPickResult>> {
        let params = CherryPickParams {
            oids: oids.to_vec(),
            mainline: o.mainline,
            no_commit: o.no_commit,
            record_origin: o.record_origin,
            allow_empty: o.allow_empty,
            keep_redundant: o.keep_redundant,
        };
        self.facade
            .command(session, "cherryPick", &params, &o.run)
            .await
    }

    /// A plan that picks `oids` onto HEAD in the order given (F-096): reorder, squash, reword
    /// or drop its entries, then [`run_plan`](Self::run_plan).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an empty selection or a malformed id, `NotFound` for an unknown
    /// commit.
    pub async fn plan(
        &self,
        session: &Arc<RepositorySession>,
        oids: &[String],
        o: &CallOptions,
    ) -> Result<RebasePlan> {
        if oids.is_empty() {
            return Err(rewrite_error(
                ErrorCode::InvalidArgument,
                "rewrite.cherryPick.noCommits",
                "No commit was selected.",
            ));
        }
        let parsed: Vec<Oid> = oids
            .iter()
            .map(|s| Oid::parse(s))
            .collect::<Result<Vec<_>>>()?;
        let commits = session
            .engine
            .log
            .commits(&session.info, &parsed, o)
            .await?;
        let summaries: Vec<PlanCommit> = commits
            .iter()
            .map(|c| PlanCommit::new(c.oid.as_str(), Some(c.subject.clone())))
            .collect();
        Ok(RebasePlan::from_commits(
            &summaries,
            Some(RebaseRange::upstream("HEAD")),
        ))
    }

    /// Runs a cherry-pick plan as an interactive rebase onto HEAD (the todo replaces git's
    /// empty one), so squash, reword and reordering work like in the rebase editor. Only
    /// `o.autostash` and `o.run` are used.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid plan (nothing runs); the `rebase` command's errors.
    pub async fn run_plan(
        &self,
        session: &Arc<RepositorySession>,
        plan: &RebasePlan,
        o: &RebaseRunOptions,
    ) -> Result<CommandResult<RewriteOutcome>> {
        let checked = plan
            .validate()
            .map(|p| RebasePlan::of(p.entries(), Some(RebaseRange::upstream("HEAD"))));
        self.facade
            .command_with(
                checked,
                session,
                "rebase",
                |p| RebaseParams {
                    plan: Some(p.entries().to_vec()),
                    rebase_merges: RebaseMerges::Off,
                    autostash: o.autostash,
                    update_refs: false,
                    ..RebaseParams::of_range(&RebaseRange::upstream("HEAD"))
                },
                &o.run,
            )
            .await
    }

    /// Continues the cherry-pick in progress. TS `continue`.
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
                &sequencer(OperationKind::CherryPick),
                o,
            )
            .await
    }

    /// Skips the commit the cherry-pick stopped at.
    ///
    /// # Errors
    ///
    /// The `rewrite.skip` command's errors.
    pub async fn skip(
        &self,
        session: &Arc<RepositorySession>,
        o: &RunOptions,
    ) -> Result<CommandResult<SequenceResult>> {
        self.facade
            .command(
                session,
                "rewrite.skip",
                &sequencer(OperationKind::CherryPick),
                o,
            )
            .await
    }

    /// Aborts the cherry-pick in progress.
    ///
    /// # Errors
    ///
    /// The `rewrite.abort` command's errors.
    pub async fn abort(
        &self,
        session: &Arc<RepositorySession>,
        o: &RunOptions,
    ) -> Result<CommandResult<AbortResult>> {
        self.facade
            .command(
                session,
                "rewrite.abort",
                &sequencer(OperationKind::CherryPick),
                o,
            )
            .await
    }
}

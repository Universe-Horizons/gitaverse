//! Push commands (F-076, F-077, F-078): `push` of one branch (with upstream creation and
//! `--force-with-lease`), `push.tags` and `push.delete`. They change the remote, which no local
//! undo can take back, so they are not undoable; cancellation kills git (`kill`). Port of
//! `remote/handlers/push.ts`.
//!
//! A rejection because the remote has commits we lack becomes `NonFastForward` with
//! `details.suggestion: "forceWithLease"` and the lease value to use (`details.expect`, the
//! remote-tracking ref the user saw), so the host can offer a safe force push. The lease is
//! always explicit (`<ref>:<expect>`): a bare `--force-with-lease` would trust the tracking
//! ref, which a background auto-fetch keeps moving.

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, RefsTouched, Warning,
};
use gitaverse_domain::{ChangeArea, Oid};
use gitaverse_kernel::{AppError, BoxFuture, DetailValue, ErrorCode, Message, Result};
use gitaverse_ports::{
    ForceWithLease, Lease, LeaseExpect, Pathspec, PushOptions, PushRefStatus, RefListOptions,
};

use super::{RemoteHandlerDeps, network_step};
use crate::support::{
    EngineScope, branch_short_name, is_branch_ref, is_ref_name, is_valid_remote_name, remote_error,
};
use crate::types::{
    PushDeleteParams, PushForce, PushOutcome, PushParams, PushRefsOutcome, PushTagsParams,
    TagSelection,
};

/// The remote-tracking ref of `remote_branch` on `remote` (`refs/remotes/<remote>/<short>`).
pub fn tracking_ref_of(remote: &str, remote_branch: &str) -> String {
    format!("refs/remotes/{remote}/{}", branch_short_name(remote_branch))
}

/// The current value of the remote-tracking ref of `p` (`None` when absent).
async fn tracking_value(ctx: &CommandContext, p: &PushParams) -> Result<Option<Oid>> {
    let name = tracking_ref_of(&p.remote, &p.remote_branch);
    let refs = EngineScope::of_ctx(ctx, ctx.call_options())
        .refs_of(std::slice::from_ref(&name))
        .await?;
    Ok(refs.get(&name).cloned())
}

/// The `rejection` of every rejected entry of `details.updates` (the engine's push updates).
fn rejections(e: &AppError) -> Vec<Option<String>> {
    let Some(DetailValue::List(updates)) = e.details().get("updates") else {
        return Vec::new();
    };
    updates
        .iter()
        .filter_map(|u| match u {
            DetailValue::Map(m) => Some(m),
            _ => None,
        })
        .filter(|m| m.get("status").and_then(DetailValue::as_str) == Some("rejected"))
        .map(|m| {
            m.get("rejection")
                .and_then(DetailValue::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// `e`'s details, cause chain and retryable flag carried over to a new error with `code`,
/// `key` and `fallback` (TS `AppError.create({ ..., details: { ...e.details, ... }, cause: e })`).
fn rewrap(e: &AppError, code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    let d = e.details();
    let mut out = remote_error(code, key, fallback).with_cause(e);
    if let Some(c) = d.exit_code() {
        out = out.with_exit_code(c);
    }
    if let Some(s) = d.stderr_tail() {
        out = out.with_stderr_tail(s);
    }
    if let Some(v) = d.git_version() {
        out = out.with_git_version(v);
    }
    if let Some(c) = d.command() {
        out = out.with_command(c.iter().cloned());
    }
    if let Some(p) = d.path() {
        out = out.with_path(p);
    }
    for (k, v) in d.extra() {
        out = out.with_detail(k.clone(), v.clone());
    }
    out
}

/// Maps a non-fast-forward rejection to the lease suggestion (F-077) and a stale lease to the
/// fetch suggestion; other errors are returned unchanged.
///
/// `p` describes the push (only `remote`, `branch`, `remote_branch` and `force` are read) and
/// `expect` is the remote-tracking value the user saw (`None`: absent).
pub fn with_lease_suggestion(e: AppError, p: &PushParams, expect: Option<&str>) -> AppError {
    let non_ff = e.code() == ErrorCode::NonFastForward
        || rejections(&e)
            .iter()
            .flatten()
            .any(|r| r == "nonFastForward" || r == "fetchFirst");
    if non_ff && p.force == PushForce::No {
        return rewrap(
            &e,
            ErrorCode::NonFastForward,
            "remote.push.nonFastForward",
            "The remote branch has commits that you do not have. Pull first, or force push \
             with lease.",
        )
        .with_detail("suggestion", "forceWithLease")
        .with_detail("remote", p.remote.as_str())
        .with_detail("branch", p.branch.as_str())
        .with_detail("remoteBranch", p.remote_branch.as_str())
        .with_detail("expect", expect.unwrap_or(""));
    }
    if e.code() == ErrorCode::StaleInfo {
        return rewrap(
            &e,
            ErrorCode::StaleInfo,
            "remote.push.staleLease",
            "The remote branch moved since you last fetched; fetch and review before forcing.",
        )
        .with_detail("suggestion", "fetch")
        .with_detail("remote", p.remote.as_str())
        .with_detail("remoteBranch", p.remote_branch.as_str());
    }
    e
}

fn remote_issue(name: &str, issues: &mut Vec<ParamIssue>) {
    if !is_valid_remote_name(name) {
        issues.push(ParamIssue::new(
            "remote",
            "a remote name (no \"/\", whitespace or leading \"-\")",
        ));
    }
}

fn no_warnings<'a>() -> BoxFuture<'a, Result<Vec<Warning>>> {
    Box::pin(std::future::ready(Ok(Vec::new())))
}

/// The `push` handler (one branch).
pub(crate) struct PushHandler {
    deps: RemoteHandlerDeps,
}

impl PushHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }
}

impl CommandHandler for PushHandler {
    type Params = PushParams;
    type Output = PushOutcome;

    fn command_type(&self) -> &'static str {
        "push"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Network
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::Kill
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        // A push only reads the local repository; a stopped merge or rebase does not matter.
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &PushParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_issue(&p.remote, &mut issues);
        if !is_branch_ref(&p.branch) {
            issues.push(ParamIssue::new("branch", "a branch ref (refs/heads/...)"));
        }
        if !is_branch_ref(&p.remote_branch) {
            issues.push(ParamIssue::new(
                "remoteBranch",
                "a branch ref (refs/heads/...)",
            ));
        }
        issues
    }

    fn describe(&self, p: &PushParams) -> Message {
        let message = match p.force {
            PushForce::Lease => {
                Message::new("remote.cmd.forcePush", "Force push {branch} to {remote}")
            }
            PushForce::No => Message::new("remote.cmd.push", "Push {branch} to {remote}"),
        };
        message
            .with_param("branch", branch_short_name(&p.branch))
            .with_param("remote", p.remote.as_str())
    }

    fn touches(&self, p: &PushParams) -> Vec<ChangeArea> {
        if p.set_upstream {
            vec![ChangeArea::Refs, ChangeArea::Config]
        } else {
            vec![ChangeArea::Refs]
        }
    }

    fn refs_touched(&self, _p: &PushParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &PushParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PushParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let listed = ctx
                .engine
                .refs
                .list(
                    ctx.info(),
                    &RefListOptions {
                        patterns: vec![p.branch.clone()],
                    },
                    &ctx.call_options(),
                )
                .await?;
            if !listed.iter().any(|r| r.name.as_str() == p.branch) {
                return Err(remote_error(
                    ErrorCode::NotFound,
                    "remote.push.noBranch",
                    "The branch {branch} does not exist.",
                )
                .with_detail("branch", p.branch.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PushParams,
    ) -> BoxFuture<'a, Result<PushOutcome>> {
        Box::pin(async move {
            let tracking = tracking_value(ctx, p).await?;
            let expect = match &p.expect {
                LeaseExpect::TrackingRef => tracking
                    .clone()
                    .map_or(LeaseExpect::Absent, LeaseExpect::Oid),
                other => other.clone(),
            };
            let force_with_lease = match p.force {
                PushForce::No => ForceWithLease::Off,
                PushForce::Lease => ForceWithLease::Leases(vec![Lease {
                    ref_name: p.remote_branch.clone(),
                    expect,
                }]),
            };
            let push = PushOptions {
                remote: p.remote.clone(),
                refspecs: vec![format!("{}:{}", p.branch, p.remote_branch)],
                force_with_lease,
                set_upstream: p.set_upstream,
                follow_tags: p.follow_tags,
                no_verify: p.no_verify,
                ..PushOptions::default()
            };
            let remote = &self.deps.remote;
            let pushed = network_step(&self.deps, ctx, "push", |no, o| {
                remote.push(ctx.info(), &push, no, o)
            })
            .await
            .map_err(|e| with_lease_suggestion(e, p, tracking.as_ref().map(Oid::as_str)))?;
            Ok(PushOutcome {
                remote: p.remote.clone(),
                branch: p.branch.clone(),
                remote_branch: p.remote_branch.clone(),
                forced: pushed
                    .updates
                    .iter()
                    .any(|u| u.status == PushRefStatus::Forced),
                updates: pushed.updates,
                upstream_set: p.set_upstream,
            })
        })
    }
}

/// The `push.tags` handler.
pub(crate) struct PushTagsHandler {
    deps: RemoteHandlerDeps,
}

impl PushTagsHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }
}

impl CommandHandler for PushTagsHandler {
    type Params = PushTagsParams;
    type Output = PushRefsOutcome;

    fn command_type(&self) -> &'static str {
        "push.tags"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Network
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::Kill
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &PushTagsParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_issue(&p.remote, &mut issues);
        if let TagSelection::Refs(tags) = &p.tags {
            if tags.is_empty() {
                issues.push(ParamIssue::new("tags", "at least one tag"));
            }
            for (i, t) in tags.iter().enumerate() {
                if !is_ref_name(t) || !t.starts_with("refs/tags/") {
                    issues.push(ParamIssue::new(
                        format!("tags.{i}"),
                        "a tag ref (refs/tags/...)",
                    ));
                }
            }
        }
        issues
    }

    fn describe(&self, p: &PushTagsParams) -> Message {
        match &p.tags {
            TagSelection::All => {
                Message::new("remote.cmd.pushAllTags", "Push all tags to {remote}")
                    .with_param("remote", p.remote.as_str())
            }
            TagSelection::Refs(tags) => {
                Message::new("remote.cmd.pushTags", "Push {count} tag(s) to {remote}")
                    .with_param("remote", p.remote.as_str())
                    .with_param("count", tags.len())
            }
        }
    }

    fn touches(&self, _p: &PushTagsParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &PushTagsParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &PushTagsParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a PushTagsParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PushTagsParams,
    ) -> BoxFuture<'a, Result<PushRefsOutcome>> {
        Box::pin(async move {
            let push = match &p.tags {
                TagSelection::All => PushOptions {
                    remote: p.remote.clone(),
                    tags: true,
                    ..PushOptions::default()
                },
                TagSelection::Refs(tags) => PushOptions {
                    remote: p.remote.clone(),
                    refspecs: tags.iter().map(|t| format!("{t}:{t}")).collect(),
                    ..PushOptions::default()
                },
            };
            let remote = &self.deps.remote;
            let pushed = network_step(&self.deps, ctx, "push", |no, o| {
                remote.push(ctx.info(), &push, no, o)
            })
            .await?;
            Ok(PushRefsOutcome {
                remote: p.remote.clone(),
                updates: pushed.updates,
            })
        })
    }
}

/// The `push.delete` handler: deletes branches or tags on the remote.
pub(crate) struct PushDeleteHandler {
    deps: RemoteHandlerDeps,
}

impl PushDeleteHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }
}

impl CommandHandler for PushDeleteHandler {
    type Params = PushDeleteParams;
    type Output = PushRefsOutcome;

    fn command_type(&self) -> &'static str {
        "push.delete"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Network
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::Kill
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &PushDeleteParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_issue(&p.remote, &mut issues);
        if p.refs.is_empty() {
            issues.push(ParamIssue::new("refs", "at least one ref"));
        }
        for (i, r) in p.refs.iter().enumerate() {
            if !is_ref_name(r) || !(r.starts_with("refs/heads/") || r.starts_with("refs/tags/")) {
                issues.push(ParamIssue::new(format!("refs.{i}"), "a branch or tag ref"));
            }
        }
        issues
    }

    fn describe(&self, p: &PushDeleteParams) -> Message {
        Message::new("remote.cmd.deleteRemoteRefs", "Delete {refs} on {remote}")
            .with_param("remote", p.remote.as_str())
            .with_param("refs", p.refs.join(", "))
    }

    fn touches(&self, _p: &PushDeleteParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &PushDeleteParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &PushDeleteParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a PushDeleteParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        no_warnings()
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PushDeleteParams,
    ) -> BoxFuture<'a, Result<PushRefsOutcome>> {
        Box::pin(async move {
            let push = PushOptions {
                remote: p.remote.clone(),
                refspecs: p.refs.clone(),
                delete: true,
                ..PushOptions::default()
            };
            let remote = &self.deps.remote;
            let pushed = network_step(&self.deps, ctx, "push", |no, o| {
                remote.push(ctx.info(), &push, no, o)
            })
            .await?;
            Ok(PushRefsOutcome {
                remote: p.remote.clone(),
                updates: pushed.updates,
            })
        })
    }
}

//! Branch commands (F-055, F-056): create, delete (several, local or remote-tracking), rename,
//! checkout with a policy for local changes (Strategy: refuse / autostash / force) and upstream.
//! Port of `local/handlers/branch.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CommandContext, CommandHandler, OutputChunk,
    OutputStream, ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{
    ChangeArea, HeadKind, HeadState, Oid, Ref, RefName, Revspec, StatusCode, UntrackedMode,
};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    BranchCreateOptions, BranchDeleteOptions, BranchRenameOptions, CheckoutOptions, CheckoutTarget,
    ExpectedOld, Pathspec, StashApplyOptions, StashPushOptions, StatusOptions, UpdatableRef,
    UpstreamOptions,
};

use crate::support::{
    Issues, branch_ref, find_ref, list_refs, local_error, local_fail, must, read_head, remote_ref,
    resolve_commit, rev, undo_conflict,
};
use crate::types::{
    BranchCreateParams, BranchCreateResult, BranchDeleteParams, BranchDeleteResult,
    BranchRenameParams, BranchRenameResult, CheckoutHead, CheckoutHeadKind, CheckoutParams,
    CheckoutPolicy, CheckoutResult, DeletedBranch, SetUpstreamParams, SetUpstreamResult,
};
use crate::undo::{
    ExpectedHead, check_backup, expect_head, expect_ref, restore_index, restore_worktree,
};

fn exists(name: &str) -> gitaverse_kernel::AppError {
    local_error(
        ErrorCode::PreconditionFailed,
        "local.branch.exists",
        "A branch with this name exists.",
    )
    .with_detail("name", name)
}

fn missing(name: &str) -> gitaverse_kernel::AppError {
    local_error(
        ErrorCode::NotFound,
        "local.branch.missing",
        "No such branch.",
    )
    .with_detail("name", name)
}

/// A ref name validated by the parameter validation (`branch_ref` of a checked name).
fn branch_of(name: &str) -> Result<RefName> {
    must(branch_ref(name))
}

async fn upstream_of(ctx: &CommandContext, r: &RefName) -> Result<Option<String>> {
    Ok(find_ref(ctx, r)
        .await?
        .and_then(|x| x.upstream)
        .map(|u| u.as_str().to_owned()))
}

pub(crate) async fn set_upstream(
    ctx: &CommandContext,
    branch: &str,
    upstream: Option<&str>,
) -> Result<()> {
    let b = RefName::parse(branch)?;
    let u = upstream.map(RefName::parse).transpose()?;
    ctx.engine
        .branch
        .set_upstream(
            ctx.info(),
            &UpstreamOptions {
                branch: b,
                upstream: u,
            },
            &ctx.call_options(),
        )
        .await
}

fn ref_conflict<T>(r: Result<T>, name: &str) -> Result<T> {
    match r {
        Err(e) if e.code() == ErrorCode::PreconditionFailed => {
            Err(undo_conflict("ref").with_detail("ref", name))
        }
        other => other,
    }
}

/// `branch.create` (F-055). Undo deletes it again (or moves it back after `force`).
pub(crate) struct BranchCreateHandler;

impl CommandHandler for BranchCreateHandler {
    type Params = BranchCreateParams;
    type Output = BranchCreateResult;

    local_meta!("branch.create");

    // Creating branches is harmless during a merge or rebase.
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &BranchCreateParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.ref_name(&p.name, branch_ref, "name");
        if let Some(s) = &p.start_point {
            i.rev(s, "startPoint");
        }
        i.into_vec()
    }

    fn describe(&self, p: &BranchCreateParams) -> Message {
        Message::new(
            "local.branch.create.describe",
            format!("Create branch {}", p.name),
        )
        .with_param("name", p.name.as_str())
    }

    fn touches(&self, _p: &BranchCreateParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs, ChangeArea::Config]
    }

    fn refs_touched(&self, p: &BranchCreateParams) -> RefsTouched {
        RefsTouched::Names(branch_ref(&p.name).into_iter().collect())
    }

    fn discards_worktree(&self, _p: &BranchCreateParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchCreateParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let r = branch_of(&p.name)?;
            if find_ref(ctx, &r).await?.is_some() && !p.force {
                return Err(exists(r.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchCreateParams,
    ) -> BoxFuture<'a, Result<BranchCreateResult>> {
        Box::pin(async move {
            let r = branch_of(&p.name)?;
            let before = find_ref(ctx, &r).await?;
            let start_point = p.start_point.as_deref().map(rev).transpose()?;
            let created = ctx
                .engine
                .branch
                .create(
                    ctx.info(),
                    &BranchCreateOptions {
                        name: r.clone(),
                        start_point,
                        checkout: false,
                        track: Some(p.track),
                        force: p.force,
                    },
                    &ctx.call_options(),
                )
                .await?;
            let upstream = if p.track {
                upstream_of(ctx, &r).await?
            } else {
                None
            };
            Ok(BranchCreateResult {
                ref_name: r.as_str().to_owned(),
                oid: created.oid.as_str().to_owned(),
                previous: before.map(|b| b.oid.as_str().to_owned()),
                upstream,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a BranchCreateParams,
        _snap: &'a RepoSnapshot,
        r: &'a BranchCreateResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let name = expect_ref(ctx, &r.ref_name, Some(&r.oid)).await?;
            if let Some(previous) = &r.previous {
                let prev = Oid::parse(previous)?;
                let now = Oid::parse(&r.oid)?;
                let u = ctx
                    .engine
                    .ref_update
                    .update(
                        ctx.info(),
                        &UpdatableRef::Ref(name),
                        &prev,
                        &ExpectedOld::Oid(now),
                        "gitaverse: undo branch.create",
                        &ctx.call_options(),
                    )
                    .await;
                return ref_conflict(u, &r.ref_name);
            }
            ctx.engine
                .branch
                .delete(
                    ctx.info(),
                    &BranchDeleteOptions { name, force: true },
                    &ctx.call_options(),
                )
                .await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a BranchCreateParams,
        _snap: &'a RepoSnapshot,
        r: &'a BranchCreateResult,
    ) -> BoxFuture<'a, Result<BranchCreateResult>> {
        Box::pin(async move {
            let name = expect_ref(ctx, &r.ref_name, r.previous.as_deref()).await?;
            ctx.engine
                .branch
                .create(
                    ctx.info(),
                    &BranchCreateOptions {
                        name,
                        start_point: Some(rev(&r.oid)?),
                        checkout: false,
                        track: None,
                        force: r.previous.is_some(),
                    },
                    &ctx.call_options(),
                )
                .await?;
            if let Some(upstream) = &r.upstream {
                set_upstream(ctx, &r.ref_name, Some(upstream)).await?;
            }
            Ok(r.clone())
        })
    }
}

fn delete_ref_of(name: &str, remote: bool) -> Result<RefName> {
    if remote {
        remote_ref(name)
    } else {
        branch_ref(name)
    }
}

/// The distinct full names of a validated `branch.delete`, in order.
fn delete_refs(p: &BranchDeleteParams) -> Vec<RefName> {
    let mut seen = HashSet::new();
    p.names
        .iter()
        .filter_map(|n| delete_ref_of(n, p.remote).ok())
        .filter(|r| seen.insert(r.clone()))
        .collect()
}

async fn delete_one(
    ctx: &CommandContext,
    d: &DeletedBranch,
    remote: bool,
    force: bool,
    o: &CallOptions,
) -> Result<()> {
    let name = RefName::parse(&d.ref_name)?;
    if !remote {
        return ctx
            .engine
            .branch
            .delete(ctx.info(), &BranchDeleteOptions { name, force }, o)
            .await;
    }
    let oid = Oid::parse(&d.oid)?;
    ctx.engine
        .ref_update
        .delete(ctx.info(), &name, Some(&oid), o)
        .await
}

/// The local (or remote-tracking) branches by full name, from one listing.
async fn refs_under(ctx: &CommandContext, remote: bool) -> Result<HashMap<RefName, Ref>> {
    let prefix = if remote {
        "refs/remotes/"
    } else {
        "refs/heads/"
    };
    Ok(list_refs(ctx, &[prefix])
        .await?
        .into_iter()
        .map(|r| (r.name.clone(), r))
        .collect())
}

/// Re-creates deleted branches (newest deletion first) with their upstreams. `cancellable`
/// false: the rollback of a failed delete, which must run to the end.
async fn recreate(
    ctx: &CommandContext,
    deleted: &[DeletedBranch],
    remote: bool,
    cancellable: bool,
) -> Result<()> {
    let o = if cancellable {
        ctx.call_options()
    } else {
        CallOptions::default()
    };
    for d in deleted.iter().rev() {
        let name = must(RefName::parse(&d.ref_name))?;
        let oid = Oid::parse(&d.oid)?;
        let c = ctx
            .engine
            .ref_update
            .update(
                ctx.info(),
                &UpdatableRef::Ref(name.clone()),
                &oid,
                &ExpectedOld::MustNotExist,
                "gitaverse: undo branch.delete",
                &o,
            )
            .await;
        ref_conflict(c, &d.ref_name)?;
        if let Some(upstream) = d.upstream.as_ref().filter(|_| !remote) {
            let u = RefName::parse(upstream)?;
            ctx.engine
                .branch
                .set_upstream(
                    ctx.info(),
                    &UpstreamOptions {
                        branch: name,
                        upstream: Some(u),
                    },
                    &o,
                )
                .await?;
        }
    }
    Ok(())
}

/// `branch.delete` (F-055): several branches at once; with `remote`, remote-tracking refs (the
/// remote itself is not contacted; deleting on the remote is a 0.3 network command). Undo
/// re-creates each ref and its upstream.
pub(crate) struct BranchDeleteHandler;

impl CommandHandler for BranchDeleteHandler {
    type Params = BranchDeleteParams;
    type Output = BranchDeleteResult;

    local_meta!("branch.delete");

    fn validate(&self, p: &BranchDeleteParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.check(
            !p.names.is_empty() && p.names.len() <= 10_000,
            "names",
            "a list of a valid length",
        );
        let mut lengths_ok = true;
        for (n, name) in p.names.iter().enumerate() {
            lengths_ok &= i.length(name, 1, 1024, &format!("names.{n}"));
        }
        if lengths_ok {
            i.check(
                p.names.iter().all(|n| delete_ref_of(n, p.remote).is_ok()),
                "",
                "valid branch names",
            );
        }
        i.into_vec()
    }

    fn describe(&self, p: &BranchDeleteParams) -> Message {
        if let [one] = p.names.as_slice() {
            Message::new(
                "local.branch.delete.describe",
                format!("Delete branch {one}"),
            )
            .with_param("name", one.as_str())
        } else {
            Message::new(
                "local.branch.delete.describeMany",
                format!("Delete {} branches", p.names.len()),
            )
            .with_param("count", p.names.len())
        }
    }

    fn touches(&self, _p: &BranchDeleteParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs, ChangeArea::Config]
    }

    fn refs_touched(&self, p: &BranchDeleteParams) -> RefsTouched {
        RefsTouched::Names(delete_refs(p))
    }

    fn discards_worktree(&self, _p: &BranchDeleteParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchDeleteParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let head = read_head(ctx).await?;
            let refs = refs_under(ctx, p.remote).await?;
            for r in delete_refs(p) {
                if !refs.contains_key(&r) {
                    return Err(missing(r.as_str()));
                }
                if head.ref_name.as_ref() == Some(&r) {
                    return Err(local_error(
                        ErrorCode::PreconditionFailed,
                        "local.branch.checkedOut",
                        "The branch is checked out.",
                    )
                    .with_detail("name", r.as_str()));
                }
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchDeleteParams,
    ) -> BoxFuture<'a, Result<BranchDeleteResult>> {
        Box::pin(async move {
            let refs = refs_under(ctx, p.remote).await?;
            let o = ctx.call_options();
            let mut deleted: Vec<DeletedBranch> = Vec::new();
            for r in delete_refs(p) {
                let Some(found) = refs.get(&r) else {
                    continue;
                };
                let d = DeletedBranch {
                    ref_name: r.as_str().to_owned(),
                    oid: found.oid.as_str().to_owned(),
                    upstream: found.upstream.as_ref().map(|u| u.as_str().to_owned()),
                };
                if let Err(e) = delete_one(ctx, &d, p.remote, p.force, &o).await {
                    // A failed command is not journaled: put back what this run already deleted.
                    let _rollback = recreate(ctx, &deleted, p.remote, false).await;
                    return Err(e);
                }
                deleted.push(d);
            }
            Ok(BranchDeleteResult { deleted })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchDeleteParams,
        _snap: &'a RepoSnapshot,
        r: &'a BranchDeleteResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            for d in &r.deleted {
                expect_ref(ctx, &d.ref_name, None).await?;
            }
            recreate(ctx, &r.deleted, p.remote, true).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchDeleteParams,
        _snap: &'a RepoSnapshot,
        r: &'a BranchDeleteResult,
    ) -> BoxFuture<'a, Result<BranchDeleteResult>> {
        Box::pin(async move {
            for d in &r.deleted {
                expect_ref(ctx, &d.ref_name, Some(&d.oid)).await?;
            }
            let o = ctx.call_options();
            for d in &r.deleted {
                delete_one(ctx, d, p.remote, true, &o).await?;
            }
            Ok(r.clone())
        })
    }
}

/// `branch.rename` (F-055): the upstream and HEAD (when checked out) follow; undo renames back.
pub(crate) struct BranchRenameHandler;

impl CommandHandler for BranchRenameHandler {
    type Params = BranchRenameParams;
    type Output = BranchRenameResult;

    local_meta!("branch.rename");

    fn validate(&self, p: &BranchRenameParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.ref_name(&p.from, branch_ref, "from");
        i.ref_name(&p.to, branch_ref, "to");
        i.into_vec()
    }

    fn describe(&self, p: &BranchRenameParams) -> Message {
        Message::new(
            "local.branch.rename.describe",
            format!("Rename branch {} to {}", p.from, p.to),
        )
        .with_param("from", p.from.as_str())
        .with_param("to", p.to.as_str())
    }

    fn touches(&self, _p: &BranchRenameParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs, ChangeArea::Head, ChangeArea::Config]
    }

    fn refs_touched(&self, p: &BranchRenameParams) -> RefsTouched {
        RefsTouched::Names(
            [branch_ref(&p.from), branch_ref(&p.to)]
                .into_iter()
                .filter_map(Result::ok)
                .collect(),
        )
    }

    fn discards_worktree(&self, _p: &BranchRenameParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchRenameParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let from = branch_of(&p.from)?;
            let to = branch_of(&p.to)?;
            if from == to {
                return local_fail(
                    ErrorCode::InvalidArgument,
                    "local.branch.renameSame",
                    "The new name is the old name.",
                );
            }
            if find_ref(ctx, &from).await?.is_none() {
                return Err(missing(from.as_str()));
            }
            if find_ref(ctx, &to).await?.is_some() && !p.force {
                return Err(exists(to.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a BranchRenameParams,
    ) -> BoxFuture<'a, Result<BranchRenameResult>> {
        Box::pin(async move {
            let from = branch_of(&p.from)?;
            let to = branch_of(&p.to)?;
            let dst = find_ref(ctx, &to).await?;
            let renamed = ctx
                .engine
                .branch
                .rename(
                    ctx.info(),
                    &BranchRenameOptions {
                        from: from.clone(),
                        to: to.clone(),
                        force: p.force,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(BranchRenameResult {
                from: from.as_str().to_owned(),
                to: to.as_str().to_owned(),
                oid: renamed.oid.as_str().to_owned(),
                replaced: dst.map(|d| d.oid.as_str().to_owned()),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a BranchRenameParams,
        _snap: &'a RepoSnapshot,
        r: &'a BranchRenameResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let to = expect_ref(ctx, &r.to, Some(&r.oid)).await?;
            let from = expect_ref(ctx, &r.from, None).await?;
            ctx.engine
                .branch
                .rename(
                    ctx.info(),
                    &BranchRenameOptions {
                        from: to.clone(),
                        to: from,
                        force: false,
                    },
                    &ctx.call_options(),
                )
                .await?;
            let Some(replaced) = &r.replaced else {
                return Ok(());
            };
            let old = Oid::parse(replaced)?;
            ctx.engine
                .ref_update
                .update(
                    ctx.info(),
                    &UpdatableRef::Ref(to),
                    &old,
                    &ExpectedOld::MustNotExist,
                    "gitaverse: undo branch.rename",
                    &ctx.call_options(),
                )
                .await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a BranchRenameParams,
        _snap: &'a RepoSnapshot,
        r: &'a BranchRenameResult,
    ) -> BoxFuture<'a, Result<BranchRenameResult>> {
        Box::pin(async move {
            let from = expect_ref(ctx, &r.from, Some(&r.oid)).await?;
            let to = expect_ref(ctx, &r.to, r.replaced.as_deref()).await?;
            ctx.engine
                .branch
                .rename(
                    ctx.info(),
                    &BranchRenameOptions {
                        from,
                        to,
                        force: r.replaced.is_some(),
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(r.clone())
        })
    }
}

/// Where a checkout goes: a local branch, or a commit (detached).
enum Target {
    Branch(RefName),
    Commit(Revspec),
}

async fn resolve_target(ctx: &CommandContext, p: &CheckoutParams) -> Result<Target> {
    if !p.detach
        && p.create_branch.is_none()
        && let Ok(as_branch) = branch_ref(&p.target)
        && find_ref(ctx, &as_branch).await?.is_some()
    {
        return Ok(Target::Branch(as_branch));
    }
    let oid = resolve_commit(ctx, &p.target).await?;
    Ok(Target::Commit(rev(oid.as_str())?))
}

/// Paths with staged or unstaged changes of tracked files.
async fn tracked_changes(ctx: &CommandContext) -> Result<usize> {
    let st = ctx
        .engine
        .status
        .status(
            ctx.info(),
            &StatusOptions {
                untracked: UntrackedMode::No,
                ignored: false,
                paths: Vec::new(),
            },
            &ctx.call_options(),
        )
        .await?;
    Ok(st
        .entries
        .iter()
        .filter(|e| e.index != StatusCode::Untracked && e.index != StatusCode::Ignored)
        .count())
}

fn created_branch(p: &CheckoutParams) -> Result<Option<RefName>> {
    p.create_branch.as_deref().map(branch_of).transpose()
}

/// The checkout itself, per policy (Strategy).
async fn switch_to(
    ctx: &CommandContext,
    p: &CheckoutParams,
    target: &Target,
    policy: CheckoutPolicy,
    o: &CallOptions,
) -> Result<HeadState> {
    let create_branch = created_branch(p)?;
    let detach = matches!(target, Target::Commit(_)) && create_branch.is_none();
    let target = match target {
        Target::Branch(r) => CheckoutTarget::Ref(r.clone()),
        Target::Commit(r) => CheckoutTarget::Rev(r.clone()),
    };
    ctx.engine
        .branch
        .checkout(
            ctx.info(),
            &CheckoutOptions {
                create_branch,
                detach,
                force: policy == CheckoutPolicy::Force,
                ..CheckoutOptions::new(target)
            },
            o,
        )
        .await
}

fn checkout_result(
    head: &HeadState,
    created: Option<&RefName>,
    stash_left: Option<String>,
) -> Result<CheckoutResult> {
    let Some(oid) = &head.oid else {
        return local_fail(
            ErrorCode::PreconditionFailed,
            "local.checkout.unborn",
            "The checked-out branch has no commits.",
        );
    };
    let detached = head.kind == HeadKind::Detached;
    Ok(CheckoutResult {
        head: CheckoutHead {
            kind: if detached {
                CheckoutHeadKind::Detached
            } else {
                CheckoutHeadKind::Branch
            },
            ref_name: if detached {
                None
            } else {
                head.ref_name.as_ref().map(|r| r.as_str().to_owned())
            },
            oid: oid.as_str().to_owned(),
        },
        created: created.map(|c| c.as_str().to_owned()),
        stash_left,
    })
}

/// `autostash`: stash, switch, re-apply; a failed switch puts the changes back.
async fn checkout_autostash(
    ctx: &CommandContext,
    p: &CheckoutParams,
    target: &Target,
) -> Result<CheckoutResult> {
    let repo = ctx.info();
    let o = ctx.call_options();
    let created = created_branch(p)?;
    let stashed = ctx
        .engine
        .stash
        .push(
            repo,
            &StashPushOptions {
                message: Some("gitaverse: autostash before checkout".to_owned()),
                ..StashPushOptions::default()
            },
            &o,
        )
        .await?;
    let switched = switch_to(ctx, p, target, CheckoutPolicy::Refuse, &o).await;
    let Some(stashed) = stashed else {
        return checkout_result(&switched?, created.as_ref(), None);
    };
    let reinstate = StashApplyOptions {
        reinstate_index: true,
    };
    let switched = match switched {
        Ok(h) => h,
        Err(e) => {
            // Put the changes back where they were; the original error is what the caller needs.
            let _restored = ctx
                .engine
                .stash
                .pop(repo, 0, &reinstate, &CallOptions::default())
                .await;
            return Err(e);
        }
    };
    let mut popped = ctx.engine.stash.pop(repo, 0, &reinstate, &o).await;
    if let Err(e) = &popped
        && e.code() != ErrorCode::Conflict
    {
        popped = ctx
            .engine
            .stash
            .pop(
                repo,
                0,
                &StashApplyOptions {
                    reinstate_index: false,
                },
                &o,
            )
            .await;
    }
    let left = match popped {
        Ok(()) => None,
        Err(e) if e.code() == ErrorCode::Conflict => Some(stashed.oid.as_str().to_owned()),
        Err(e) => return Err(e),
    };
    checkout_result(&switched, created.as_ref(), left)
}

/// `branch.checkout` (F-056) with a policy for local changes: `refuse` (fail when tracked files
/// have changes), `autostash` (stash, switch, re-apply; a conflicting re-apply keeps the stash
/// and warns) or `force` (discard them; they are backed up for undo). Undo switches back, removes
/// a created branch and restores index and worktree from the snapshot.
pub(crate) struct BranchCheckoutHandler;

impl CommandHandler for BranchCheckoutHandler {
    type Params = CheckoutParams;
    type Output = CheckoutResult;

    local_meta!("branch.checkout");

    fn validate(&self, p: &CheckoutParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.rev(&p.target, "target");
        if let Some(c) = &p.create_branch {
            i.ref_name(c, branch_ref, "createBranch");
        }
        i.into_vec()
    }

    fn describe(&self, p: &CheckoutParams) -> Message {
        match &p.create_branch {
            None => Message::new(
                "local.branch.checkout.describe",
                format!("Check out {}", p.target),
            )
            .with_param("target", p.target.as_str()),
            Some(c) => Message::new(
                "local.branch.checkout.describeCreate",
                format!("Create and check out {c}"),
            )
            .with_param("name", c.as_str())
            .with_param("target", p.target.as_str()),
        }
    }

    fn touches(&self, _p: &CheckoutParams) -> Vec<ChangeArea> {
        vec![
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Index,
            ChangeArea::Worktree,
            ChangeArea::Stash,
        ]
    }

    fn refs_touched(&self, p: &CheckoutParams) -> RefsTouched {
        RefsTouched::Names(
            p.create_branch
                .as_deref()
                .and_then(|c| branch_ref(c).ok())
                .into_iter()
                .collect(),
        )
    }

    // Every policy can leave local changes behind or drop them; the backup keeps undo exact.
    fn discards_worktree(&self, _p: &CheckoutParams) -> Option<Vec<Pathspec>> {
        Some(vec![Pathspec::new(".")])
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CheckoutParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            if let Some(c) = &p.create_branch
                && find_ref(ctx, &branch_of(c)?).await?.is_some()
            {
                return Err(exists(c));
            }
            resolve_target(ctx, p).await?;
            if p.policy != CheckoutPolicy::Refuse {
                return Ok(Vec::new());
            }
            let dirty = tracked_changes(ctx).await?;
            if dirty > 0 {
                return Err(local_error(
                    ErrorCode::UnstagedChanges,
                    "local.checkout.dirty",
                    "There are local changes; stash or discard them first.",
                )
                .with_detail("count", dirty));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CheckoutParams,
    ) -> BoxFuture<'a, Result<CheckoutResult>> {
        Box::pin(async move {
            let target = resolve_target(ctx, p).await?;
            if p.policy == CheckoutPolicy::Autostash {
                let r = checkout_autostash(ctx, p, &target).await?;
                if r.stash_left.is_some() {
                    ctx.output(&OutputChunk {
                        stream: OutputStream::Stderr,
                        text: "The stashed changes conflict with the checked-out files; they stay in the stash.\n"
                            .to_owned(),
                    });
                }
                return Ok(r);
            }
            let created = created_branch(p)?;
            let switched = switch_to(ctx, p, &target, p.policy, &ctx.call_options()).await?;
            checkout_result(&switched, created.as_ref(), None)
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a CheckoutParams,
        snap: &'a RepoSnapshot,
        r: &'a CheckoutResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if r.stash_left.is_some() {
                return local_fail(
                    ErrorCode::PreconditionFailed,
                    "local.checkout.stashLeft",
                    "Resolve or drop the autostash entry first.",
                );
            }
            let Some(snap_oid) = snap
                .head
                .oid
                .as_ref()
                .filter(|_| snap.head.kind != HeadKind::Unborn)
            else {
                return local_fail(
                    ErrorCode::Unsupported,
                    "local.checkout.fromUnborn",
                    "Cannot go back to a branch without commits.",
                );
            };
            check_backup(snap)?;
            expect_head(
                ctx,
                &ExpectedHead {
                    ref_name: r.head.ref_name.clone(),
                    oid: r.head.oid.clone(),
                },
            )
            .await?;
            if let Some(created) = &r.created {
                expect_ref(ctx, created, Some(&r.head.oid)).await?;
            }
            let back = match (&snap.head.kind, &snap.head.ref_name) {
                (HeadKind::Detached, _) | (_, None) => CheckoutOptions {
                    detach: true,
                    ..CheckoutOptions::new(rev(snap_oid.as_str())?)
                },
                (_, Some(r)) => CheckoutOptions::new(r.clone()),
            };
            match ctx
                .engine
                .branch
                .checkout(ctx.info(), &back, &ctx.call_options())
                .await
            {
                Err(e) if e.code() == ErrorCode::WouldOverwrite => {
                    return Err(undo_conflict("worktree"));
                }
                other => {
                    other?;
                }
            }
            if let Some(created) = &r.created {
                ctx.engine
                    .branch
                    .delete(
                        ctx.info(),
                        &BranchDeleteOptions {
                            name: must(RefName::parse(created))?,
                            force: true,
                        },
                        &ctx.call_options(),
                    )
                    .await?;
            }
            restore_index(ctx, snap).await?;
            restore_worktree(ctx, snap, &[Pathspec::new(".")]).await
        })
    }
}

fn is_upstream_name(s: &str) -> bool {
    remote_ref(s).is_ok() || branch_ref(s).is_ok()
}

fn upstream_ref_of(name: &str) -> Result<RefName> {
    remote_ref(name).or_else(|_| branch_of(name))
}

async fn expect_upstream(ctx: &CommandContext, branch: &RefName, want: Option<&str>) -> Result<()> {
    let now = upstream_of(ctx, branch).await?;
    if now.as_deref() == want {
        Ok(())
    } else {
        Err(undo_conflict("upstream").with_detail("branch", branch.as_str()))
    }
}

async fn change_upstream(
    ctx: &CommandContext,
    branch: &RefName,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<()> {
    if from == to {
        return Ok(());
    }
    set_upstream(ctx, branch.as_str(), to).await
}

/// `branch.setUpstream`: set or unset the tracking branch; undo restores the previous one.
pub(crate) struct BranchSetUpstreamHandler;

impl CommandHandler for BranchSetUpstreamHandler {
    type Params = SetUpstreamParams;
    type Output = SetUpstreamResult;

    local_meta!("branch.setUpstream");

    // Setting upstreams is harmless during a merge or rebase.
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &SetUpstreamParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.ref_name(&p.branch, branch_ref, "branch");
        if let Some(u) = &p.upstream
            && i.length(u, 1, 1024, "upstream")
        {
            i.check(is_upstream_name(u), "upstream", "a branch name");
        }
        i.into_vec()
    }

    fn describe(&self, p: &SetUpstreamParams) -> Message {
        match &p.upstream {
            None => Message::new(
                "local.branch.unsetUpstream.describe",
                format!("Stop tracking for {}", p.branch),
            )
            .with_param("branch", p.branch.as_str()),
            Some(u) => Message::new(
                "local.branch.setUpstream.describe",
                format!("Track {u} from {}", p.branch),
            )
            .with_param("branch", p.branch.as_str())
            .with_param("upstream", u.as_str()),
        }
    }

    fn touches(&self, _p: &SetUpstreamParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config, ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &SetUpstreamParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SetUpstreamParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SetUpstreamParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            if find_ref(ctx, &branch_of(&p.branch)?).await?.is_none() {
                return Err(missing(&p.branch));
            }
            if let Some(u) = &p.upstream
                && find_ref(ctx, &upstream_ref_of(u)?).await?.is_none()
            {
                return Err(local_error(
                    ErrorCode::NotFound,
                    "local.branch.upstreamMissing",
                    "No such upstream branch.",
                )
                .with_detail("name", u.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SetUpstreamParams,
    ) -> BoxFuture<'a, Result<SetUpstreamResult>> {
        Box::pin(async move {
            let branch = branch_of(&p.branch)?;
            let previous = upstream_of(ctx, &branch).await?;
            let upstream = p
                .upstream
                .as_deref()
                .map(upstream_ref_of)
                .transpose()?
                .map(|u| u.as_str().to_owned());
            change_upstream(ctx, &branch, previous.as_deref(), upstream.as_deref()).await?;
            Ok(SetUpstreamResult {
                branch: branch.as_str().to_owned(),
                previous,
                upstream,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SetUpstreamParams,
        _snap: &'a RepoSnapshot,
        r: &'a SetUpstreamResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let branch = must(RefName::parse(&r.branch))?;
            expect_upstream(ctx, &branch, r.upstream.as_deref()).await?;
            change_upstream(ctx, &branch, r.upstream.as_deref(), r.previous.as_deref()).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SetUpstreamParams,
        _snap: &'a RepoSnapshot,
        r: &'a SetUpstreamResult,
    ) -> BoxFuture<'a, Result<SetUpstreamResult>> {
        Box::pin(async move {
            let branch = must(RefName::parse(&r.branch))?;
            expect_upstream(ctx, &branch, r.previous.as_deref()).await?;
            change_upstream(ctx, &branch, r.previous.as_deref(), r.upstream.as_deref()).await?;
            Ok(r.clone())
        })
    }
}

/// The branch handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(BranchCreateHandler),
        Arc::new(BranchDeleteHandler),
        Arc::new(BranchRenameHandler),
        Arc::new(BranchCheckoutHandler),
        Arc::new(BranchSetUpstreamHandler),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_refs_are_completed_and_deduplicated() {
        let p = BranchDeleteParams {
            names: vec!["a".into(), "refs/heads/a".into(), "b".into()],
            force: false,
            remote: false,
        };
        let names: Vec<String> = delete_refs(&p)
            .iter()
            .map(|r| r.as_str().to_owned())
            .collect();
        assert_eq!(names, ["refs/heads/a", "refs/heads/b"]);
        let remote = BranchDeleteParams {
            names: vec!["origin/x".into()],
            force: false,
            remote: true,
        };
        assert_eq!(delete_refs(&remote)[0].as_str(), "refs/remotes/origin/x");
    }
}

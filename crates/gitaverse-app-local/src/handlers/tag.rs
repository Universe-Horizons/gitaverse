//! Tag commands (F-057, F-061): create (lightweight or annotated), delete, rename and move. Undo
//! is the pipeline's default: every tag ref goes back to its old object (compare-and-swap).
//! Renaming or moving an annotated tag creates a new tag object with the same message (the old
//! object is what undo restores). Port of `local/handlers/tag.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CommandContext, CommandHandler, ParamIssue,
    RefsTouched, Warning,
};
use gitaverse_domain::{ChangeArea, Oid, Ref, RefName, RefObjectType};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    ExpectedOld, Pathspec, RefEnrichField, SignMode, TagCreateOptions, UpdatableRef,
};

use crate::support::{
    Issues, find_ref, js_trim_end, list_refs, local_error, local_fail, must, resolve_commit, rev,
    tag_ref,
};
use crate::types::{
    TagCreateParams, TagDeleteParams, TagDeleteResult, TagMoveParams, TagMoveResult,
    TagRenameParams, TagResult,
};

fn tag_of(name: &str) -> Result<RefName> {
    must(tag_ref(name))
}

fn missing(name: &RefName) -> AppError {
    local_error(ErrorCode::NotFound, "local.tag.missing", "No such tag.")
        .with_detail("name", name.as_str())
}

async fn existing_tag(ctx: &CommandContext, r: &RefName) -> Result<Ref> {
    find_ref(ctx, r).await?.ok_or_else(|| missing(r))
}

async fn absent_tag(ctx: &CommandContext, r: &RefName) -> Result<()> {
    if find_ref(ctx, r).await?.is_some() {
        return Err(local_error(
            ErrorCode::PreconditionFailed,
            "local.tag.exists",
            "A tag with this name exists.",
        )
        .with_detail("name", r.as_str()));
    }
    Ok(())
}

/// Every tag by full name (one `for-each-ref` for any number of names).
async fn all_tags(ctx: &CommandContext) -> Result<HashMap<RefName, Ref>> {
    Ok(list_refs(ctx, &["refs/tags/"])
        .await?
        .into_iter()
        .map(|r| (r.name.clone(), r))
        .collect())
}

/// Rollback of a bulk delete that failed part-way: re-creates the tags this run deleted (newest
/// first), each only where the name is still free. Best effort and without cancellation, so it
/// runs to the end; the original failure is what the caller reports.
async fn restore_tags(ctx: &CommandContext, deleted: &[TagResult]) {
    for d in deleted.iter().rev() {
        let (Ok(name), Ok(oid)) = (RefName::parse(&d.ref_name), Oid::parse(&d.oid)) else {
            continue;
        };
        let _restored = ctx
            .engine
            .ref_update
            .update(
                ctx.info(),
                &UpdatableRef::Ref(name),
                &oid,
                &ExpectedOld::MustNotExist,
                "gitaverse: rollback tag.delete",
                &CallOptions::default(),
            )
            .await;
    }
}

/// The annotation message of an annotated tag (`None` for a lightweight one).
async fn annotation_of(ctx: &CommandContext, tag: &Ref) -> Result<Option<String>> {
    if tag.object_type != RefObjectType::Tag {
        return Ok(None);
    }
    let enriched = ctx
        .engine
        .refs
        .enrich(
            ctx.info(),
            std::slice::from_ref(&tag.name),
            &[RefEnrichField::Annotation],
            &ctx.call_options(),
        )
        .await?;
    let annotation = enriched
        .into_iter()
        .find(|r| r.name == tag.name)
        .and_then(|r| r.annotation)
        .or_else(|| tag.annotation.clone());
    let Some(a) = annotation else {
        let short = tag.name.as_str().strip_prefix("refs/tags/").unwrap_or("");
        return Ok(Some(short.to_owned()));
    };
    let body = js_trim_end(&a.body);
    Ok(Some(if body.is_empty() {
        a.subject
    } else {
        format!("{}\n\n{body}", a.subject)
    }))
}

/// The commit a tag finally points at.
fn target_of(tag: &Ref) -> Oid {
    tag.peeled.clone().unwrap_or_else(|| tag.oid.clone())
}

/// Points `name` at `target`: a new annotated tag object when `annotation` is set, the commit
/// itself otherwise (compare-and-swap against `expected`; `None`: must not exist).
async fn write_tag(
    ctx: &CommandContext,
    name: &RefName,
    target: &Oid,
    annotation: Option<String>,
    expected: Option<&Oid>,
    reason: &str,
) -> Result<Oid> {
    if let Some(message) = annotation {
        let created = ctx
            .engine
            .tag
            .create(
                ctx.info(),
                &TagCreateOptions {
                    name: name.clone(),
                    target: Some(rev(target.as_str())?),
                    message: Some(message),
                    sign: SignMode::Default,
                    force: expected.is_some(),
                },
                &ctx.call_options(),
            )
            .await?;
        return Ok(created.oid);
    }
    let old = expected.map_or(ExpectedOld::MustNotExist, |o| ExpectedOld::Oid(o.clone()));
    ctx.engine
        .ref_update
        .update(
            ctx.info(),
            &UpdatableRef::Ref(name.clone()),
            target,
            &old,
            reason,
            &ctx.call_options(),
        )
        .await?;
    Ok(target.clone())
}

fn sign_mode(sign: Option<bool>) -> SignMode {
    match sign {
        None => SignMode::Default,
        Some(true) => SignMode::Sign,
        Some(false) => SignMode::NoSign,
    }
}

/// `tag.create`.
pub(crate) struct TagCreateHandler;

impl CommandHandler for TagCreateHandler {
    type Params = TagCreateParams;
    type Output = TagResult;

    local_meta!("tag.create");

    // Tags never touch the worktree, so they may change during a merge or rebase.
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &TagCreateParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.ref_name(&p.name, tag_ref, "name");
        if let Some(t) = &p.target {
            i.rev(t, "target");
        }
        if let Some(m) = &p.message {
            i.message(m, "message");
        }
        i.into_vec()
    }

    fn describe(&self, p: &TagCreateParams) -> Message {
        Message::new(
            "local.tag.create.describe",
            format!("Create tag {}", p.name),
        )
        .with_param("name", p.name.as_str())
    }

    fn touches(&self, _p: &TagCreateParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, p: &TagCreateParams) -> RefsTouched {
        RefsTouched::Names(tag_ref(&p.name).into_iter().collect())
    }

    fn discards_worktree(&self, _p: &TagCreateParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagCreateParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            if !p.force {
                absent_tag(ctx, &tag_of(&p.name)?).await?;
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagCreateParams,
    ) -> BoxFuture<'a, Result<TagResult>> {
        Box::pin(async move {
            let name = tag_of(&p.name)?;
            let created = ctx
                .engine
                .tag
                .create(
                    ctx.info(),
                    &TagCreateOptions {
                        name: name.clone(),
                        target: p.target.as_deref().map(rev).transpose()?,
                        message: p.message.clone(),
                        sign: sign_mode(p.sign),
                        force: p.force,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(TagResult {
                ref_name: name.as_str().to_owned(),
                oid: created.oid.as_str().to_owned(),
            })
        })
    }
}

/// The distinct full names of a validated `tag.delete`, in order.
fn delete_refs(p: &TagDeleteParams) -> Vec<RefName> {
    let mut seen = HashSet::new();
    p.names
        .iter()
        .filter_map(|n| tag_ref(n).ok())
        .filter(|r| seen.insert(r.clone()))
        .collect()
}

/// `tag.delete` (several at once).
pub(crate) struct TagDeleteHandler;

impl CommandHandler for TagDeleteHandler {
    type Params = TagDeleteParams;
    type Output = TagDeleteResult;

    local_meta!("tag.delete");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &TagDeleteParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.check(
            !p.names.is_empty() && p.names.len() <= 10_000,
            "names",
            "a list of a valid length",
        );
        for (n, name) in p.names.iter().enumerate() {
            i.ref_name(name, tag_ref, &format!("names.{n}"));
        }
        i.into_vec()
    }

    fn describe(&self, p: &TagDeleteParams) -> Message {
        if let [one] = p.names.as_slice() {
            Message::new("local.tag.delete.describe", format!("Delete tag {one}"))
                .with_param("name", one.as_str())
        } else {
            Message::new(
                "local.tag.delete.describeMany",
                format!("Delete {} tags", p.names.len()),
            )
            .with_param("count", p.names.len())
        }
    }

    fn touches(&self, _p: &TagDeleteParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, p: &TagDeleteParams) -> RefsTouched {
        RefsTouched::Names(delete_refs(p))
    }

    fn discards_worktree(&self, _p: &TagDeleteParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagDeleteParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let tags = all_tags(ctx).await?;
            for n in &p.names {
                let r = tag_of(n)?;
                if !tags.contains_key(&r) {
                    return Err(missing(&r));
                }
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagDeleteParams,
    ) -> BoxFuture<'a, Result<TagDeleteResult>> {
        Box::pin(async move {
            let tags = all_tags(ctx).await?;
            let mut deleted: Vec<TagResult> = Vec::new();
            for r in delete_refs(p) {
                let Some(tag) = tags.get(&r) else {
                    restore_tags(ctx, &deleted).await;
                    return Err(missing(&r));
                };
                if let Err(e) = ctx
                    .engine
                    .tag
                    .delete(ctx.info(), &r, &ctx.call_options())
                    .await
                {
                    // A failed command is not journaled: put back what this run already deleted.
                    restore_tags(ctx, &deleted).await;
                    return Err(e);
                }
                deleted.push(TagResult {
                    ref_name: r.as_str().to_owned(),
                    oid: tag.oid.as_str().to_owned(),
                });
            }
            Ok(TagDeleteResult { deleted })
        })
    }
}

/// `tag.rename`: created under the new name at the same commit, then the old name deleted.
pub(crate) struct TagRenameHandler;

impl CommandHandler for TagRenameHandler {
    type Params = TagRenameParams;
    type Output = TagResult;

    local_meta!("tag.rename");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &TagRenameParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.ref_name(&p.from, tag_ref, "from");
        i.ref_name(&p.to, tag_ref, "to");
        i.into_vec()
    }

    fn describe(&self, p: &TagRenameParams) -> Message {
        Message::new(
            "local.tag.rename.describe",
            format!("Rename tag {} to {}", p.from, p.to),
        )
        .with_param("from", p.from.as_str())
        .with_param("to", p.to.as_str())
    }

    fn touches(&self, _p: &TagRenameParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, p: &TagRenameParams) -> RefsTouched {
        RefsTouched::Names(
            [tag_ref(&p.from), tag_ref(&p.to)]
                .into_iter()
                .filter_map(Result::ok)
                .collect(),
        )
    }

    fn discards_worktree(&self, _p: &TagRenameParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagRenameParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let from = tag_of(&p.from)?;
            let to = tag_of(&p.to)?;
            if from == to {
                return local_fail(
                    ErrorCode::InvalidArgument,
                    "local.tag.renameSame",
                    "The new name is the old name.",
                );
            }
            existing_tag(ctx, &from).await?;
            absent_tag(ctx, &to).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagRenameParams,
    ) -> BoxFuture<'a, Result<TagResult>> {
        Box::pin(async move {
            let from = tag_of(&p.from)?;
            let to = tag_of(&p.to)?;
            let tag = existing_tag(ctx, &from).await?;
            let annotation = annotation_of(ctx, &tag).await?;
            let created = write_tag(
                ctx,
                &to,
                &target_of(&tag),
                annotation,
                None,
                "gitaverse: tag.rename",
            )
            .await?;
            if let Err(e) = ctx
                .engine
                .ref_update
                .delete(ctx.info(), &from, Some(&tag.oid), &ctx.call_options())
                .await
            {
                // Not journaled: drop the copy so the failed rename leaves no second tag behind
                // (best effort and without cancellation, like every rollback).
                let _dropped = ctx
                    .engine
                    .ref_update
                    .delete(ctx.info(), &to, Some(&created), &CallOptions::default())
                    .await;
                return Err(e);
            }
            Ok(TagResult {
                ref_name: to.as_str().to_owned(),
                oid: created.as_str().to_owned(),
            })
        })
    }
}

/// `tag.move`: points the tag at another commit (annotations are kept).
pub(crate) struct TagMoveHandler;

impl CommandHandler for TagMoveHandler {
    type Params = TagMoveParams;
    type Output = TagMoveResult;

    local_meta!("tag.move");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &TagMoveParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.ref_name(&p.name, tag_ref, "name");
        i.rev(&p.target, "target");
        i.into_vec()
    }

    fn describe(&self, p: &TagMoveParams) -> Message {
        Message::new(
            "local.tag.move.describe",
            format!("Move tag {} to {}", p.name, p.target),
        )
        .with_param("name", p.name.as_str())
        .with_param("target", p.target.as_str())
    }

    fn touches(&self, _p: &TagMoveParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, p: &TagMoveParams) -> RefsTouched {
        RefsTouched::Names(tag_ref(&p.name).into_iter().collect())
    }

    fn discards_worktree(&self, _p: &TagMoveParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagMoveParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            existing_tag(ctx, &tag_of(&p.name)?).await?;
            resolve_commit(ctx, &p.target).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a TagMoveParams,
    ) -> BoxFuture<'a, Result<TagMoveResult>> {
        Box::pin(async move {
            let name = tag_of(&p.name)?;
            let tag = existing_tag(ctx, &name).await?;
            let target = resolve_commit(ctx, &p.target).await?;
            let annotation = annotation_of(ctx, &tag).await?;
            let previous = tag.oid.clone();
            let moved = write_tag(
                ctx,
                &name,
                &target,
                annotation,
                Some(&previous),
                "gitaverse: tag.move",
            )
            .await?;
            Ok(TagMoveResult {
                ref_name: name.as_str().to_owned(),
                oid: moved.as_str().to_owned(),
                previous: previous.as_str().to_owned(),
            })
        })
    }
}

/// The tag handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(TagCreateHandler),
        Arc::new(TagDeleteHandler),
        Arc::new(TagRenameHandler),
        Arc::new(TagMoveHandler),
    ]
}

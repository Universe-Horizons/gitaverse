//! Ref bookkeeping of the rewrite commands: listing local branches and tags, the changes a
//! command made, and applying such changes backwards (undo) or forwards (redo) with
//! compare-and-swap. Port of `rewrite/internal/refs.ts`.

use std::collections::{BTreeMap, BTreeSet};

use gitaverse_app_commands::CommandContext;
use gitaverse_domain::{Oid, RefName};
use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{ExpectedOld, RefListOptions, UpdatableRef};

use super::support::{rewrite_error, undo_conflict};
use crate::types::RewriteRefChange;

/// Ref name → object id.
pub(crate) type RefMap = BTreeMap<String, String>;

/// The local branches and tags.
pub(crate) async fn local_refs(ctx: &CommandContext) -> Result<RefMap> {
    let refs = ctx
        .engine
        .refs
        .list(
            ctx.info(),
            &RefListOptions {
                patterns: vec!["refs/heads/".to_owned(), "refs/tags/".to_owned()],
            },
            &ctx.call_options(),
        )
        .await?;
    Ok(refs
        .into_iter()
        .map(|r| (r.name.into_string(), r.oid.into_string()))
        .collect())
}

/// What changed from `before` to `after`, sorted by ref name.
pub(crate) fn ref_changes(before: &RefMap, after: &RefMap) -> Vec<RewriteRefChange> {
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    names
        .into_iter()
        .filter_map(|name| {
            let b = before.get(name);
            let a = after.get(name);
            (b != a).then(|| RewriteRefChange {
                ref_name: name.clone(),
                before: b.cloned(),
                after: a.cloned(),
            })
        })
        .collect()
}

/// The direction [`apply_ref_changes`] applies changes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    /// Every ref from `after` to `before`.
    Undo,
    /// Every ref from `before` to `after`.
    Redo,
}

/// One step: move `ref_name` from `from` to `to` (`None`: absent).
#[derive(Debug, Clone)]
struct Move {
    ref_name: String,
    from: Option<String>,
    to: Option<String>,
}

fn moves_of(changes: &[RewriteRefChange], direction: Direction) -> Vec<Move> {
    changes
        .iter()
        .map(|c| match direction {
            Direction::Undo => Move {
                ref_name: c.ref_name.clone(),
                from: c.after.clone(),
                to: c.before.clone(),
            },
            Direction::Redo => Move {
                ref_name: c.ref_name.clone(),
                from: c.before.clone(),
                to: c.after.clone(),
            },
        })
        .collect()
}

async fn move_ref(ctx: &CommandContext, m: &Move, reason: &str) -> Result<()> {
    let repo = ctx.info();
    let opts = ctx.call_options();
    let name = RefName::parse(&m.ref_name)?;
    let from = m.from.as_deref().map(Oid::parse).transpose()?;
    let Some(to) = &m.to else {
        // Deleting needs the old value (compare-and-swap); no old value means nothing to delete.
        let Some(from) = from else { return Ok(()) };
        return ctx
            .engine
            .ref_update
            .delete(repo, &name, Some(&from), &opts)
            .await;
    };
    let to = Oid::parse(to)?;
    let expected = from.map_or(ExpectedOld::MustNotExist, ExpectedOld::Oid);
    ctx.engine
        .ref_update
        .update(
            repo,
            &UpdatableRef::Ref(name),
            &to,
            &expected,
            reason,
            &opts,
        )
        .await
}

/// Applies `changes` backwards ([`Direction::Undo`]) or forwards ([`Direction::Redo`]). Every
/// ref is first checked to hold its expected value; on any mismatch nothing changes
/// (`UndoConflict`). A failure part-way puts the refs already moved back (best effort) and
/// returns the error (`UndoConflict` when a compare-and-swap lost a race).
pub(crate) async fn apply_ref_changes(
    ctx: &CommandContext,
    changes: &[RewriteRefChange],
    direction: Direction,
    reason: &str,
) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let current = local_refs(ctx).await?;
    let moves = moves_of(changes, direction);
    for m in &moves {
        let have = current.get(&m.ref_name);
        if have != m.from.as_ref() {
            return Err(undo_conflict("ref")
                .with_detail("ref", m.ref_name.as_str())
                .with_detail("expected", m.from.as_deref().unwrap_or("-"))
                .with_detail("actual", have.map_or("-", String::as_str)));
        }
    }
    let mut done: Vec<&Move> = Vec::new();
    for m in &moves {
        if let Err(e) = move_ref(ctx, m, reason).await {
            let rollback = format!("{reason} (rollback)");
            for d in done.iter().rev() {
                let back = Move {
                    ref_name: d.ref_name.clone(),
                    from: d.to.clone(),
                    to: d.from.clone(),
                };
                if let Err(err) = move_ref(ctx, &back, &rollback).await {
                    tracing::warn!(
                        ref_name = d.ref_name.as_str(),
                        code = err.code().as_str(),
                        "ref rollback failed"
                    );
                }
            }
            if e.code() == ErrorCode::PreconditionFailed {
                return Err(undo_conflict("ref").with_detail("ref", m.ref_name.as_str()));
            }
            return Err(e);
        }
        done.push(m);
    }
    Ok(())
}

/// The commit id of `oid` from a journal record (`PreconditionFailed`,
/// `rewrite.undo.invalidRecord`, when it is missing or malformed).
pub(crate) fn stored_oid(oid: Option<&str>, what: &str) -> Result<Oid> {
    oid.and_then(|o| Oid::parse(o).ok()).ok_or_else(|| {
        rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.undo.invalidRecord",
            "The recorded state is incomplete.",
        )
        .with_detail("what", what)
    })
}

/// A ref name recorded by a result (`None` when malformed).
pub(crate) fn stored_ref(r: &str) -> Option<RefName> {
    RefName::parse(r).ok()
}

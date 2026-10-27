//! Compare-and-swap replay of recorded ref changes: the undo of a fetch (and of the fetch part
//! of a pull) moves every changed ref back from `to` to `from`; redo moves it forward again.
//! All refs are checked before anything moves; a failure part-way rolls back what already
//! moved. Port of `remote/internal/ref-changes.ts`.

use gitaverse_app_commands::CommandContext;
use gitaverse_domain::{Oid, RefName};
use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode, Result};
use gitaverse_ports::{ExpectedOld, RefChange, UpdatableRef};

use crate::support::{INTERNAL_REF_PREFIX, read_refs, ref_name, undo_conflict};

/// The direction of a replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplayDirection {
    /// `to` → `from` (undo).
    Back,
    /// `from` → `to` (redo).
    Forward,
}

struct Move {
    ref_name: RefName,
    expected: Option<Oid>,
    target: Option<Oid>,
}

fn moves_of(changes: &[RefChange], direction: ReplayDirection) -> Result<Vec<Move>> {
    let mut out = Vec::new();
    for c in changes {
        if c.ref_name.starts_with(INTERNAL_REF_PREFIX) {
            continue;
        }
        let r = ref_name(&c.ref_name)?;
        out.push(match direction {
            ReplayDirection::Back => Move {
                ref_name: r,
                expected: c.to.clone(),
                target: c.from.clone(),
            },
            ReplayDirection::Forward => Move {
                ref_name: r,
                expected: c.from.clone(),
                target: c.to.clone(),
            },
        });
    }
    Ok(out)
}

async fn apply(ctx: &CommandContext, m: &Move, reason: &str) -> Result<()> {
    let opts = CallOptions::default();
    match &m.target {
        // `expected` is set here: a change from nothing to nothing is never recorded.
        None => {
            ctx.engine
                .ref_update
                .delete(ctx.info(), &m.ref_name, m.expected.as_ref(), &opts)
                .await
        }
        Some(target) => {
            let expected = match &m.expected {
                None => ExpectedOld::MustNotExist,
                Some(o) => ExpectedOld::Oid(o.clone()),
            };
            ctx.engine
                .ref_update
                .update(
                    ctx.info(),
                    &UpdatableRef::Ref(m.ref_name.clone()),
                    target,
                    &expected,
                    reason,
                    &opts,
                )
                .await
        }
    }
}

fn dash(o: Option<&Oid>) -> DetailValue {
    DetailValue::from(o.map_or("-", Oid::as_str))
}

/// Replays `changes` in `direction` with compare-and-swap (our own refs are skipped).
///
/// # Errors
///
/// `UndoConflict` (nothing changed) when a ref is not where the record says, or the failing
/// update's error after rolling back the moves already made (`UndoConflict` when the update
/// lost a race: `PreconditionFailed`); `InvalidArgument` for an invalid ref name.
pub async fn replay_ref_changes(
    ctx: &CommandContext,
    changes: &[RefChange],
    direction: ReplayDirection,
    reason: &str,
) -> Result<()> {
    let moves = moves_of(changes, direction)?;
    if moves.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = moves
        .iter()
        .map(|m| m.ref_name.as_str().to_owned())
        .collect();
    let current = read_refs(
        ctx.engine.refs.as_ref(),
        ctx.info(),
        &names,
        &CallOptions::default(),
    )
    .await?;
    for m in &moves {
        let now = current.get(m.ref_name.as_str());
        if now != m.expected.as_ref() {
            return Err(undo_conflict(
                "ref",
                &[
                    ("ref", DetailValue::from(m.ref_name.as_str())),
                    ("expected", dash(m.expected.as_ref())),
                    ("actual", dash(now)),
                ],
            ));
        }
    }
    let mut done: Vec<&Move> = Vec::new();
    for m in &moves {
        if let Err(e) = apply(ctx, m, reason).await {
            for d in done.iter().rev() {
                let back = Move {
                    ref_name: d.ref_name.clone(),
                    expected: d.target.clone(),
                    target: d.expected.clone(),
                };
                if let Err(b) = apply(ctx, &back, reason).await {
                    tracing::error!(
                        ref_name = d.ref_name.as_str(),
                        code = b.code().as_str(),
                        "ref replay rollback failed"
                    );
                }
            }
            return Err(if e.code() == ErrorCode::PreconditionFailed {
                undo_conflict("ref", &[("ref", DetailValue::from(m.ref_name.as_str()))])
            } else {
                e
            });
        }
        done.push(m);
    }
    Ok(())
}

//! Reading the parts of repository state the journal records (HEAD, refs in scope, index tree)
//! and the compare-and-swap transition between two recorded states used by undo and redo (port
//! of `commands/internal/state.ts`).

use std::collections::{BTreeMap, BTreeSet};

use gitaverse_domain::{HeadKind, Oid, RefName, Revspec};
use gitaverse_kernel::{AppError, ErrorCode, Result};
use gitaverse_ports::{
    CheckoutOptions, CheckoutTarget, ExpectedOld, PathSides, Pathspec, ReadTreeOptions,
    RefListOptions, UpdatableRef, WriteTreeOptions,
};

use super::support::{INTERNAL_REF_PREFIX, command_error, fail, is_abort};
use crate::handler::CommandContext;
use crate::types::{RecordedHead, RecordedState};

/// Which refs a snapshot or a recorded state covers (TS `RefScope`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefScope {
    /// Every ref the refs port lists.
    All,
    /// Exactly these names (missing ones recorded as absent).
    Names(Vec<String>),
}

/// Current HEAD as plain JSON.
///
/// # Errors
///
/// The discovery port's error.
pub async fn read_head(ctx: &CommandContext) -> Result<RecordedHead> {
    let head = ctx
        .engine
        .discovery
        .head(ctx.info(), &ctx.call_options())
        .await?;
    Ok(RecordedHead::of(&head))
}

/// Current values of the refs in `scope` (`All`: every ref the refs port lists; `Names`:
/// exactly those names, `None` for missing ones). Our own refs (`refs/gitaverse/*`, which the
/// port contract already hides) are never part of a state: the undo chain moves with every
/// snapshot and must not be compared or restored.
///
/// # Errors
///
/// The refs port's error.
pub async fn read_refs(
    ctx: &CommandContext,
    scope: &RefScope,
) -> Result<BTreeMap<String, Option<String>>> {
    let mut out = BTreeMap::new();
    let patterns = match scope {
        RefScope::All => Vec::new(),
        RefScope::Names(names) if names.is_empty() => return Ok(out),
        RefScope::Names(names) => names.clone(),
    };
    let listed = ctx
        .engine
        .refs
        .list(
            ctx.info(),
            &RefListOptions { patterns },
            &ctx.call_options(),
        )
        .await?;
    match scope {
        RefScope::All => {
            for r in listed {
                if !r.name.as_str().starts_with(INTERNAL_REF_PREFIX) {
                    out.insert(r.name.into_string(), Some(r.oid.into_string()));
                }
            }
        }
        RefScope::Names(names) => {
            for name in names {
                out.insert(name.clone(), None);
            }
            // for-each-ref patterns also match refs below a name (`refs/heads/a` →
            // `refs/heads/a/b`).
            for r in listed {
                if let Some(slot) = out.get_mut(r.name.as_str()) {
                    *slot = Some(r.oid.into_string());
                }
            }
        }
    }
    Ok(out)
}

/// `git write-tree` of the current index.
///
/// # Errors
///
/// The ref-update port's error (`Conflict` for an unmerged index).
pub async fn read_index_tree(ctx: &CommandContext) -> Result<Oid> {
    ctx.engine
        .ref_update
        .write_tree(
            ctx.info(),
            &WriteTreeOptions::default(),
            &ctx.call_options(),
        )
        .await
}

/// Reads the state covering `scope` (and the index tree when `index`).
///
/// # Errors
///
/// The first port error.
pub async fn read_state(
    ctx: &CommandContext,
    scope: &RefScope,
    index: bool,
) -> Result<RecordedState> {
    let head = read_head(ctx).await?;
    let refs = read_refs(ctx, scope).await?;
    let index_tree = if index {
        Some(read_index_tree(ctx).await?.into_string())
    } else {
        None
    };
    Ok(RecordedState {
        head,
        refs,
        index_tree,
    })
}

fn same_head(a: &RecordedHead, b: &RecordedHead) -> bool {
    if a.kind != b.kind {
        return false;
    }
    if a.kind == HeadKind::Detached {
        a.oid == b.oid
    } else {
        a.ref_name == b.ref_name
    }
}

fn conflict_error(what: &str, details: &[(&str, &str)]) -> AppError {
    let mut e = command_error(
        ErrorCode::UndoConflict,
        "commands.undo.conflict",
        "The repository changed since the operation; nothing was changed.",
    );
    for (k, v) in details {
        e = e.with_detail(*k, *v);
    }
    e.with_detail("what", what)
}

struct Differences {
    changed: Vec<String>,
    head_changes: bool,
    index_changes: bool,
}

fn ref_value<'a>(state: &'a RecordedState, name: &str) -> Option<&'a str> {
    state.refs.get(name).and_then(|v| v.as_deref())
}

fn differences(a: &RecordedState, b: &RecordedState, index: bool) -> Differences {
    let names: BTreeSet<&String> = a.refs.keys().chain(b.refs.keys()).collect();
    Differences {
        changed: names
            .into_iter()
            .filter(|n| ref_value(a, n) != ref_value(b, n))
            .cloned()
            .collect(),
        head_changes: !same_head(&a.head, &b.head),
        index_changes: index
            && a.index_tree.is_some()
            && b.index_tree.is_some()
            && a.index_tree != b.index_tree,
    }
}

async fn verify_diff(
    ctx: &CommandContext,
    expected: &RecordedState,
    diff: &Differences,
) -> Result<Option<RecordedHead>> {
    if !diff.changed.is_empty() {
        let current = read_refs(ctx, &RefScope::Names(diff.changed.clone())).await?;
        for n in &diff.changed {
            let want = ref_value(expected, n);
            let have = current.get(n).and_then(|v| v.as_deref());
            if want != have {
                return Err(conflict_error(
                    "ref",
                    &[
                        ("ref", n),
                        ("expected", want.unwrap_or("-")),
                        ("actual", have.unwrap_or("-")),
                    ],
                ));
            }
        }
    }
    let mut current_head = None;
    if diff.head_changes {
        let head = read_head(ctx).await?;
        if !same_head(&head, &expected.head) {
            let kind = match expected.head.kind {
                HeadKind::Branch => "branch",
                HeadKind::Detached => "detached",
                HeadKind::Unborn => "unborn",
            };
            return Err(conflict_error("head", &[("expected", kind)]));
        }
        current_head = Some(head);
    }
    if diff.index_changes {
        let tree = match read_index_tree(ctx).await {
            Ok(tree) => tree,
            Err(e) if is_abort(&e) => return Err(e),
            Err(e) => return Err(conflict_error("index", &[("reason", e.code().as_str())])),
        };
        if Some(tree.as_str()) != expected.index_tree.as_deref() {
            return Err(conflict_error("index", &[]));
        }
    }
    Ok(current_head)
}

/// Checks that the repository is still in state `expected` for everything that differs between
/// `expected` and `other` (refs, HEAD, and the index tree when `index`).
///
/// # Errors
///
/// `UndoConflict` naming the first difference (`details.what`), or a port error.
pub async fn verify_at(
    ctx: &CommandContext,
    expected: &RecordedState,
    other: &RecordedState,
    index: bool,
) -> Result<()> {
    verify_diff(ctx, expected, &differences(expected, other, index))
        .await
        .map(|_| ())
}

/// Options of [`transition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionOptions {
    /// Restore the index tree too (when both states have one).
    pub index: bool,
    /// After the rest: restore these paths in the worktree from this commit (a backup).
    pub worktree_from: Option<(Oid, Vec<String>)>,
    /// Reflog reason.
    pub reason: String,
}

/// Moves the repository from state `from` to state `to`, compare-and-swap: every ref, HEAD and
/// index tree that differs between the two must currently equal its `from` value, otherwise
/// `UndoConflict` is returned before anything changes. Ref updates then pass `from` as the
/// expected old value, so a change racing with the transition is also refused (never forced).
///
/// Refs outside both states are untouched. HEAD moves first: a detaching checkout is the one
/// step that can still be refused after the verification (local changes, `UndoConflict`), and
/// then nothing has changed yet. Deletions run before creations so a ref can turn into a
/// directory of refs (`refs/heads/a` → `refs/heads/a/b`) and back.
///
/// # Errors
///
/// `UndoConflict`, `PreconditionFailed` for a recorded HEAD without its branch or commit,
/// `InvalidArgument` for recorded names or ids that do not parse, or a port error.
pub async fn transition(
    ctx: &CommandContext,
    from: &RecordedState,
    to: &RecordedState,
    opts: &TransitionOptions,
) -> Result<()> {
    let repo = ctx.info();
    let o = ctx.call_options();
    let diff = differences(from, to, opts.index);
    // 1. Verify everything first.
    let current_head = verify_diff(ctx, from, &diff).await?;
    // 2. Apply: HEAD, then ref deletions, updates and creations, the index, the worktree files.
    if diff.head_changes {
        move_head(
            ctx,
            current_head.as_ref().unwrap_or(&from.head),
            &to.head,
            &opts.reason,
        )
        .await?;
    }
    let (deletions, writes): (Vec<&String>, Vec<&String>) = diff
        .changed
        .iter()
        .partition(|n| ref_value(to, n).is_none());
    for n in deletions.into_iter().chain(writes) {
        let name = RefName::parse(n)?;
        let old = ref_value(from, n).map(Oid::parse).transpose()?;
        let r = match ref_value(to, n) {
            None => {
                ctx.engine
                    .ref_update
                    .delete(repo, &name, old.as_ref(), &o)
                    .await
            }
            Some(next) => {
                let next = Oid::parse(next)?;
                let expected = old.map_or(ExpectedOld::MustNotExist, ExpectedOld::Oid);
                ctx.engine
                    .ref_update
                    .update(
                        repo,
                        &UpdatableRef::Ref(name),
                        &next,
                        &expected,
                        &opts.reason,
                        &o,
                    )
                    .await
            }
        };
        match r {
            Ok(()) => {}
            Err(e) if e.code() == ErrorCode::PreconditionFailed => {
                return Err(conflict_error("ref", &[("ref", n)]));
            }
            Err(e) => return Err(e),
        }
    }
    if diff.index_changes
        && let Some(tree) = &to.index_tree
    {
        let tree = Oid::parse(tree)?;
        ctx.engine
            .ref_update
            .read_tree(
                repo,
                &Revspec::from(tree),
                &ReadTreeOptions {
                    reset: true,
                    index_file: None,
                },
                &o,
            )
            .await?;
    }
    if let Some((commit, paths)) = &opts.worktree_from
        && !paths.is_empty()
    {
        let specs: Vec<Pathspec> = paths.iter().map(Pathspec::new).collect();
        ctx.engine
            .working_tree
            .restore(
                repo,
                &Revspec::from(commit.clone()),
                &specs,
                &PathSides {
                    staged: false,
                    worktree: true,
                },
                &o,
            )
            .await?;
    }
    Ok(())
}

/// Points HEAD at `to`: `symbolic-ref` for a branch (also unborn); for a detached HEAD,
/// `update-ref HEAD` when HEAD is already detached, otherwise a detaching checkout (the only
/// port operation that detaches a symbolic HEAD).
async fn move_head(
    ctx: &CommandContext,
    current: &RecordedHead,
    to: &RecordedHead,
    reason: &str,
) -> Result<()> {
    let repo = ctx.info();
    let o = ctx.call_options();
    if to.kind != HeadKind::Detached {
        let Some(target) = &to.ref_name else {
            return fail(
                ErrorCode::PreconditionFailed,
                "commands.undo.headUnknown",
                "The recorded HEAD has no branch.",
            );
        };
        let target = RefName::parse(target)?;
        return ctx
            .engine
            .ref_update
            .symbolic_update(repo, &UpdatableRef::Head, &target, &o)
            .await;
    }
    let Some(oid) = &to.oid else {
        return fail(
            ErrorCode::PreconditionFailed,
            "commands.undo.headUnknown",
            "The recorded HEAD has no commit.",
        );
    };
    let oid = Oid::parse(oid)?;
    if current.kind == HeadKind::Detached
        && let Some(old) = &current.oid
    {
        let old = Oid::parse(old)?;
        return match ctx
            .engine
            .ref_update
            .update(
                repo,
                &UpdatableRef::Head,
                &oid,
                &ExpectedOld::Oid(old),
                reason,
                &o,
            )
            .await
        {
            Err(e) if e.code() == ErrorCode::PreconditionFailed => Err(conflict_error("head", &[])),
            r => r,
        };
    }
    let mut checkout = CheckoutOptions::new(CheckoutTarget::Rev(Revspec::from(oid)));
    checkout.detach = true;
    match ctx.engine.branch.checkout(repo, &checkout, &o).await {
        Ok(_) => Ok(()),
        Err(e) if e.code() == ErrorCode::WouldOverwrite => fail(
            ErrorCode::UndoConflict,
            "commands.undo.wouldOverwrite",
            "Local changes block restoring HEAD.",
        ),
        Err(e) => Err(e),
    }
}

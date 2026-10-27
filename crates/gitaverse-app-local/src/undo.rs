//! Building blocks of the custom undo/redo steps of the local commands: compare-and-swap checks,
//! putting HEAD back, restoring the index and the worktree from a snapshot, and rewriting the
//! stash list so entries come back at their old positions with their old object ids (port of
//! `local/internal/undo.ts`).

use std::collections::HashSet;

use gitaverse_app_commands::{CommandContext, RepoSnapshot};
use gitaverse_domain::{HeadKind, HeadState, Oid, RefName, Revspec, StatusCode, UntrackedMode};
use gitaverse_kernel::{DetailValue, ErrorCode, Result};
use gitaverse_ports::{
    CleanOptions, ExpectedOld, PathSides, Pathspec, ReadTreeOptions, StatusOptions, UpdatableRef,
};

use crate::support::{list_refs, local_error, local_fail, read_head, stash_list, undo_conflict};

/// Snapshot warnings meaning the discarded worktree data was not captured.
const MISSING_BACKUP_CODES: [&str; 2] = ["undo.backupTooLarge", "undo.backupUnavailable"];

/// Refuses (before anything changes) when the snapshot's backup was requested but not taken:
/// restoring the worktree would then lose the files the backup should have held.
///
/// # Errors
///
/// `PreconditionFailed` (`local.undo.noBackup`) when the backup was skipped.
pub fn check_backup(snap: &RepoSnapshot) -> Result<()> {
    if snap
        .warnings
        .iter()
        .any(|w| MISSING_BACKUP_CODES.contains(&w.code.as_str()))
    {
        return local_fail(
            ErrorCode::PreconditionFailed,
            "local.undo.noBackup",
            "The worktree changes were not backed up, so this cannot be undone safely.",
        );
    }
    Ok(())
}

/// HEAD as recorded by a result: branch (`ref_name`) or detached, at `oid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedHead {
    /// The branch; `None` for a detached HEAD.
    pub ref_name: Option<String>,
    /// The commit.
    pub oid: String,
}

fn oid_text(oid: Option<&Oid>) -> &str {
    oid.map_or("-", Oid::as_str)
}

/// `UndoConflict` unless HEAD is at `expected` (same branch, same commit).
///
/// # Errors
///
/// `UndoConflict` on a mismatch; engine errors.
pub async fn expect_head(ctx: &CommandContext, expected: &ExpectedHead) -> Result<HeadState> {
    let h = read_head(ctx).await?;
    let same_ref = match &expected.ref_name {
        None => h.kind == HeadKind::Detached,
        Some(r) => h.ref_name.as_ref().map(RefName::as_str) == Some(r.as_str()),
    };
    if !same_ref || h.oid.as_ref().map(Oid::as_str) != Some(expected.oid.as_str()) {
        return Err(undo_conflict("head")
            .with_detail("expected", expected.oid.as_str())
            .with_detail("actual", oid_text(h.oid.as_ref())));
    }
    Ok(h)
}

/// `UndoConflict` unless HEAD is exactly the snapshot's HEAD.
///
/// # Errors
///
/// `UndoConflict` on a mismatch; engine errors.
pub async fn expect_snapshot_head(ctx: &CommandContext, snap: &RepoSnapshot) -> Result<HeadState> {
    let h = read_head(ctx).await?;
    let want = &snap.head;
    let same = h.kind == want.kind
        && if want.kind == HeadKind::Detached {
            h.oid == want.oid
        } else {
            h.ref_name == want.ref_name && h.oid == want.oid
        };
    if !same {
        let expected = want
            .oid
            .as_ref()
            .map(Oid::as_str)
            .or_else(|| want.ref_name.as_ref().map(RefName::as_str))
            .unwrap_or("-");
        return Err(undo_conflict("head").with_detail("expected", expected));
    }
    Ok(h)
}

/// Moves the commit HEAD points at from `from` back to `to` without touching index or worktree:
/// the branch with compare-and-swap, or a detached HEAD (`update-ref HEAD` with `from`
/// expected).
///
/// # Errors
///
/// `UndoConflict` when the ref moved; engine errors.
pub async fn move_head_commit(
    ctx: &CommandContext,
    head: &HeadState,
    from: &Oid,
    to: &Oid,
    reason: &str,
) -> Result<()> {
    let target = match (&head.kind, &head.ref_name) {
        (HeadKind::Detached, _) | (_, None) => UpdatableRef::Head,
        (_, Some(r)) => UpdatableRef::Ref(r.clone()),
    };
    let r = ctx
        .engine
        .ref_update
        .update(
            ctx.info(),
            &target,
            to,
            &ExpectedOld::Oid(from.clone()),
            reason,
            &ctx.call_options(),
        )
        .await;
    match r {
        Err(e) if e.code() == ErrorCode::PreconditionFailed => {
            Err(undo_conflict("ref").with_detail("ref", target.as_str()))
        }
        other => other,
    }
}

/// Reads the snapshot's index tree into the index (when it was captured).
///
/// # Errors
///
/// Engine errors.
pub async fn restore_index(ctx: &CommandContext, snap: &RepoSnapshot) -> Result<()> {
    let Some(tree) = snap.index_tree.as_ref().filter(|_| snap.index_captured) else {
        return Ok(());
    };
    let tree = Revspec::parse(tree.as_str())?;
    ctx.engine
        .ref_update
        .read_tree(
            ctx.info(),
            &tree,
            &ReadTreeOptions {
                reset: true,
                index_file: None,
            },
            &ctx.call_options(),
        )
        .await
}

const GITLINK: &str = "160000";

/// Brings the worktree files under `scope` back to the snapshot, once HEAD and the index are
/// back: files that were dirty then come from the backup commit; any other file that differs
/// from the index now is restored from the index, and untracked files that are not in the backup
/// (so did not exist then) are deleted. Ignored files are never touched. Call [`check_backup`]
/// first.
///
/// # Errors
///
/// Engine errors.
pub async fn restore_worktree(
    ctx: &CommandContext,
    snap: &RepoSnapshot,
    scope: &[Pathspec],
) -> Result<()> {
    let repo = ctx.info();
    if repo.worktree.is_none() || scope.is_empty() {
        return Ok(());
    }
    let o = ctx.call_options();
    let st = ctx
        .engine
        .status
        .status(
            repo,
            &StatusOptions {
                untracked: UntrackedMode::All,
                ignored: false,
                paths: scope.to_vec(),
            },
            &o,
        )
        .await?;
    let backed_up: HashSet<&str> = snap.backup_paths.iter().map(String::as_str).collect();
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    for e in &st.entries {
        if backed_up.contains(e.path.as_str()) || e.conflict.is_some() {
            continue;
        }
        if e.modes.worktree == GITLINK || e.modes.index == GITLINK {
            continue;
        }
        if e.index == StatusCode::Untracked {
            untracked.push(Pathspec::new(e.path.as_str()));
        } else if e.index != StatusCode::Ignored && e.worktree != StatusCode::Unmodified {
            tracked.push(Pathspec::new(e.path.as_str()));
        }
    }
    if !tracked.is_empty() {
        ctx.engine
            .working_tree
            .discard(
                repo,
                &tracked,
                &PathSides {
                    staged: false,
                    worktree: true,
                },
                &o,
            )
            .await?;
    }
    if !untracked.is_empty() {
        ctx.engine
            .working_tree
            .clean(
                repo,
                Some(&untracked),
                &CleanOptions {
                    directories: false,
                    ignored: false,
                    dry_run: false,
                },
                &o,
            )
            .await?;
    }
    if let Some(backup) = snap
        .backup
        .as_ref()
        .filter(|_| !snap.backup_paths.is_empty())
    {
        let source = Revspec::parse(backup.as_str())?;
        let paths: Vec<Pathspec> = snap.backup_paths.iter().map(Pathspec::new).collect();
        ctx.engine
            .working_tree
            .restore(
                repo,
                &source,
                &paths,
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

/// A stash entry to keep or re-create: its commit and reflog subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashSlot {
    /// The stash commit.
    pub oid: String,
    /// The reflog subject.
    pub message: String,
}

/// Makes the stash list exactly `desired` (index 0 first): entries above the longest common
/// tail (same commit and message) are dropped and the missing ones stored back bottom-up (`git
/// stash store`), so restored entries keep their object ids and positions. Dropped stash commits
/// stay in the object database, so a failure part-way loses no data (the error names the
/// entries still to store).
///
/// # Errors
///
/// `Io` (`local.stashRewrite`, `details.missing`) when a store fails; `InvalidArgument` for a
/// malformed object id; engine errors of the listing and the drops.
pub async fn rewrite_stash_list(ctx: &CommandContext, desired: &[StashSlot]) -> Result<()> {
    let repo = ctx.info();
    let o = ctx.call_options();
    let cur = stash_list(ctx).await?;
    let same = |a: &gitaverse_domain::StashRef, b: &StashSlot| {
        a.oid.as_str() == b.oid && a.message == b.message
    };
    let mut common = 0;
    while common < cur.len()
        && common < desired.len()
        && same(
            &cur[cur.len() - 1 - common],
            &desired[desired.len() - 1 - common],
        )
    {
        common += 1;
    }
    for _ in 0..cur.len() - common {
        gitaverse_ports::StashPort::drop(&*ctx.engine.stash, repo, 0, &o).await?;
    }
    for i in (0..desired.len() - common).rev() {
        let slot = &desired[i];
        let oid = Oid::parse(&slot.oid)?;
        if ctx
            .engine
            .stash
            .store(repo, &oid, &slot.message, &o)
            .await
            .is_err()
        {
            let missing: Vec<DetailValue> = desired[..=i]
                .iter()
                .map(|s| DetailValue::from(s.oid.as_str()))
                .collect();
            return Err(local_error(
                ErrorCode::Io,
                "local.stashRewrite",
                "The stash list could not be restored completely.",
            )
            .with_detail("missing", DetailValue::List(missing)));
        }
    }
    Ok(())
}

/// `UndoConflict` unless the ref `name` currently points at `oid` (`None`: does not exist).
///
/// # Errors
///
/// `InvalidArgument` for an invalid ref name; `UndoConflict` on a mismatch; engine errors.
pub async fn expect_ref(ctx: &CommandContext, name: &str, oid: Option<&str>) -> Result<RefName> {
    let r = RefName::parse(name)?;
    let listed = list_refs(ctx, &[r.as_str()]).await?;
    let have = listed
        .iter()
        .find(|x| x.name == r)
        .map(|x| x.oid.as_str().to_owned());
    if have.as_deref() != oid {
        return Err(undo_conflict("ref")
            .with_detail("ref", name)
            .with_detail("expected", oid.unwrap_or("-"))
            .with_detail("actual", have.as_deref().unwrap_or("-")));
    }
    Ok(r)
}

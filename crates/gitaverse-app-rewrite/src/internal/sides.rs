//! Side names of a conflict (F-091 "sides labelled by branch name"): what "current" (ours) and
//! "incoming" (theirs) are during the operation in progress. During a rebase "ours" is the
//! branch being rebased onto and "theirs" the commit being replayed, the classic inversion this
//! labelling removes. Port of `rewrite/internal/sides.ts`.

use std::collections::HashMap;

use gitaverse_app_queries::QuerySession;
use gitaverse_domain::{HeadKind, HeadState, Oid, Ref, RepositoryOperationState};
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::RefListOptions;
use serde::{Deserialize, Serialize};

use super::support::short_ref;

/// Display names of the two sides.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConflictSides {
    /// Current: the branch (or commit) changes are applied to.
    pub ours: String,
    /// Incoming: the branch or commit being merged, replayed or picked (`""` when unknown).
    pub theirs: String,
}

fn rank(name: &str) -> u8 {
    if name.starts_with("refs/heads/") {
        0
    } else if name.starts_with("refs/remotes/") {
        1
    } else if name.starts_with("refs/tags/") {
        2
    } else {
        3
    }
}

fn short_oid(oid: &Oid) -> String {
    oid.as_str().chars().take(7).collect()
}

/// Names commits after the refs pointing at them: local branch, remote branch, tag, else the
/// short id.
pub(crate) fn ref_namer(refs: &[Ref]) -> impl Fn(&Oid) -> String + use<> {
    let mut sorted: Vec<&Ref> = refs.iter().collect();
    sorted.sort_by(|a, b| {
        rank(a.name.as_str())
            .cmp(&rank(b.name.as_str()))
            .then_with(|| a.name.as_str().cmp(b.name.as_str()))
    });
    let mut best: HashMap<Oid, String> = HashMap::new();
    for r in sorted {
        let name = r.name.as_str();
        if rank(name) == 3 || name.ends_with("/HEAD") {
            continue;
        }
        let target = r.peeled.clone().unwrap_or_else(|| r.oid.clone());
        best.entry(target)
            .or_insert_with(|| short_ref(name).to_owned());
    }
    move |oid: &Oid| best.get(oid).cloned().unwrap_or_else(|| short_oid(oid))
}

/// The side names for `state` with HEAD at `head` (pure).
pub(crate) fn side_names(
    state: &RepositoryOperationState,
    head: &HeadState,
    name_of: &dyn Fn(&Oid) -> String,
) -> ConflictSides {
    let current = match (&head.kind, &head.ref_name, &head.oid) {
        (HeadKind::Branch, Some(r), _) => short_ref(r.as_str()).to_owned(),
        (_, _, None) => "HEAD".to_owned(),
        (_, _, Some(oid)) => name_of(oid),
    };
    match state {
        RepositoryOperationState::Merge { heads } => ConflictSides {
            ours: current,
            theirs: heads.first().map(name_of).unwrap_or_default(),
        },
        RepositoryOperationState::Rebase {
            onto, head_name, ..
        } => ConflictSides {
            ours: onto.as_ref().map_or(current, name_of),
            theirs: head_name
                .as_ref()
                .map(|r| short_ref(r.as_str()).to_owned())
                .unwrap_or_default(),
        },
        RepositoryOperationState::CherryPick { head } => ConflictSides {
            ours: current,
            theirs: name_of(head),
        },
        RepositoryOperationState::Revert { head } => ConflictSides {
            ours: current,
            theirs: format!("revert of {}", short_oid(head)),
        },
        RepositoryOperationState::Bisect | RepositoryOperationState::None => ConflictSides {
            ours: current,
            theirs: String::new(),
        },
    }
}

/// Reads what [`side_names`] needs.
pub(crate) async fn read_sides(
    session: &QuerySession,
    state: &RepositoryOperationState,
    opts: &CallOptions,
) -> Result<ConflictSides> {
    let head = session.engine.discovery.head(&session.info, opts).await?;
    let refs = session
        .engine
        .refs
        .list(
            &session.info,
            &RefListOptions {
                patterns: vec![
                    "refs/heads/".to_owned(),
                    "refs/remotes/".to_owned(),
                    "refs/tags/".to_owned(),
                ],
            },
            opts,
        )
        .await?;
    let namer = ref_namer(&refs);
    Ok(side_names(state, &head, &namer))
}

//! Graph filters, ref visibility and the walk they resolve to. Port of `graph/filters.ts`.

use std::collections::{HashMap, HashSet};

use gitaverse_domain::{HeadKind, HeadState, Oid, Ref, RefKind, RefName, RefObjectType, Revspec};
use serde::{Deserialize, Serialize};

use crate::types::{GraphOrder, GraphQuery};

/// The user's graph filters (F-005 hide, F-006 solo, F-012 Focus HEAD, F-013
/// authors, first-parent view). Plain, serialisable data; persisted per repository by the app.
///
/// `GraphFilters::default()` is the TS `noGraphFilters`: every branch, remote branch and tag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent toggles persisted in the TS JSON shape"
)]
pub struct GraphFilters {
    /// Refs hidden from the graph (display only: the refs themselves are untouched).
    pub hidden: Vec<RefName>,
    /// When non-empty, only these refs are shown.
    pub soloed: Vec<RefName>,
    /// Hide remote branches.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_remotes: bool,
    /// Hide tags.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_tags: bool,
    /// Hide stash rows (applies to synthetic rows; stashes are never walked as tips).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_stashes: bool,
    /// Focus HEAD: HEAD, its target branch and their upstreams only. Saved as `focusHead`;
    /// files written before it was renamed say `smart`, which is still read.
    #[serde(default, alias = "smart", skip_serializing_if = "std::ops::Not::not")]
    pub focus_head: bool,
    /// Only commits by these authors (patterns passed to the source as `--author`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// Follow only first parents (`--first-parent`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_parent: bool,
}

/// Branches tried, in order, as the "target branch" of Focus HEAD (the branch the current
/// branch is expected to merge into). Git has no such setting, so the conventional default
/// branch names are used.
pub const TARGET_BRANCH_CANDIDATES: [&str; 4] = [
    "refs/heads/main",
    "refs/heads/master",
    "refs/heads/trunk",
    "refs/heads/develop",
];

/// Refs that can be graph tips and carry labels: branches, remote branches and tags.
fn is_label_ref(r: &Ref) -> bool {
    matches!(
        r.name.kind(),
        RefKind::Branch | RefKind::RemoteBranch | RefKind::Tag
    )
}

fn is_remote_head(r: &Ref) -> bool {
    r.name.kind() == RefKind::RemoteBranch && r.name.as_str().ends_with("/HEAD")
}

/// A ref-visibility specification (Specification pattern): decides which refs are shown as
/// labels and walked as tips.
///
/// Rules, in order:
/// 1. Only branches, remote branches and tags qualify (stash, notes and internal namespaces
///    such as `refs/gitaverse/*` never do; `remotes/<x>/HEAD` symbolic refs are skipped).
/// 2. A soloed ref is always visible (an explicit solo overrides every hiding rule).
/// 3. With a non-empty solo list, nothing else is visible.
/// 4. With `focus_head`, only the Focus HEAD set is visible: the HEAD branch, the first existing
///    [`TARGET_BRANCH_CANDIDATES`] branch, and the upstreams of both.
/// 5. Explicitly hidden refs, remote branches under `hide_remotes` and tags under `hide_tags`
///    are not visible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefVisibility {
    soloed: HashSet<RefName>,
    hidden: HashSet<RefName>,
    focus_head: Option<HashSet<RefName>>,
    hide_remotes: bool,
    hide_tags: bool,
    include_head: bool,
}

impl RefVisibility {
    /// Every branch, remote branch and tag is visible.
    pub fn all() -> Self {
        let unborn = HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        };
        Self::from_filters(&GraphFilters::default(), &[], &unborn)
    }

    /// The visibility the filters describe, evaluated against the current refs and HEAD.
    pub fn from_filters(filters: &GraphFilters, refs: &[Ref], head: &HeadState) -> Self {
        let soloed: HashSet<RefName> = filters.soloed.iter().cloned().collect();
        let hidden: HashSet<RefName> = filters.hidden.iter().cloned().collect();
        let focus_head =
            (soloed.is_empty() && filters.focus_head).then(|| focus_head_set(refs, head));
        let head_branch = match head.kind {
            HeadKind::Branch => head.ref_name.as_ref(),
            HeadKind::Detached | HeadKind::Unborn => None,
        };
        let include_head = soloed.is_empty() || head_branch.is_some_and(|b| soloed.contains(b));
        Self {
            soloed,
            hidden,
            focus_head,
            hide_remotes: filters.hide_remotes,
            hide_tags: filters.hide_tags,
            include_head,
        }
    }

    /// Whether the HEAD commit itself is walked (always, unless a solo list excludes it).
    pub fn include_head(&self) -> bool {
        self.include_head
    }

    /// Whether `r` is shown as a label and walked as a tip.
    pub fn is_visible(&self, r: &Ref) -> bool {
        if !is_label_ref(r) || is_remote_head(r) {
            return false;
        }
        if self.soloed.contains(&r.name) {
            return true;
        }
        if !self.soloed.is_empty() {
            return false;
        }
        if self
            .focus_head
            .as_ref()
            .is_some_and(|s| !s.contains(&r.name))
        {
            return false;
        }
        if self.hidden.contains(&r.name) {
            return false;
        }
        let kind = r.name.kind();
        if self.hide_remotes && kind == RefKind::RemoteBranch {
            return false;
        }
        !(self.hide_tags && kind == RefKind::Tag)
    }
}

fn focus_head_set(refs: &[Ref], head: &HeadState) -> HashSet<RefName> {
    let mut set = HashSet::new();
    let by_name: HashMap<&str, &Ref> = refs.iter().map(|r| (r.name.as_str(), r)).collect();
    let mut add = |name: Option<&RefName>| {
        let Some(name) = name else { return };
        set.insert(name.clone());
        if let Some(upstream) = by_name.get(name.as_str()).and_then(|r| r.upstream.as_ref()) {
            set.insert(upstream.clone());
        }
    };
    if head.kind == HeadKind::Branch {
        // `is_head` (for-each-ref `%(HEAD)`) is the fallback when the head state lacks the ref.
        add(head
            .ref_name
            .as_ref()
            .or_else(|| refs.iter().find(|r| r.is_head).map(|r| &r.name)));
    }
    add(TARGET_BRANCH_CANDIDATES
        .iter()
        .find_map(|c| by_name.get(c).map(|r| &r.name)));
    set
}

/// The commit a ref finally points at: the peeled target for annotated tags.
pub fn ref_target(r: &Ref) -> &Oid {
    r.peeled.as_ref().unwrap_or(&r.oid)
}

/// Resolves the filters to the walk the graph source runs (Specification -> query).
///
/// `include` lists the distinct commits of the visible refs (annotated tags peeled; refs to
/// trees or blobs skipped), HEAD's commit first when it is walked. Hidden refs are not
/// subtracted with `^ref` (that would also hide history they share with visible refs); they are
/// simply not walked. `exclude` is empty for these filters.
///
/// `order` is `Topo` with a commit-graph, `Date` otherwise (decided by the caller); `limit` is
/// the maximum number of commits of the first page, when given.
pub fn resolve_graph_query(
    filters: &GraphFilters,
    refs: &[Ref],
    head: &HeadState,
    order: GraphOrder,
    limit: Option<u32>,
) -> GraphQuery {
    let visibility = RefVisibility::from_filters(filters, refs, head);
    let mut seen: HashSet<&Oid> = HashSet::new();
    let mut include = Vec::new();
    let head_oid = (visibility.include_head() && head.kind != HeadKind::Unborn)
        .then_some(head.oid.as_ref())
        .flatten();
    let tips = refs
        .iter()
        .filter(|r| {
            visibility.is_visible(r)
                && !matches!(r.object_type, RefObjectType::Tree | RefObjectType::Blob)
        })
        .map(ref_target);
    for oid in head_oid.into_iter().chain(tips) {
        if seen.insert(oid) {
            include.push(Revspec::from(oid.clone()));
        }
    }
    let authors = filters
        .authors
        .iter()
        .filter(|a| !a.trim().is_empty())
        .cloned()
        .collect();
    GraphQuery {
        include,
        exclude: Vec::new(),
        order,
        limit,
        first_parent: filters.first_parent,
        authors,
    }
}

#[cfg(test)]
#[path = "filters_tests.rs"]
mod tests;

//! Row labels for refs, with plug-in decorations. Port of `graph/ref-decorator.ts`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use gitaverse_domain::{HeadKind, HeadState, Oid, Ref, RefKind, RefName};
use serde::{Deserialize, Serialize};

use crate::filters::{RefVisibility, ref_target};
use crate::typed::js_cmp;

/// A value of a [`Decoration`]'s provider-specific attributes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DecorationValue {
    /// A string.
    Text(String),
    /// A number.
    Number(f64),
    /// A boolean.
    Bool(bool),
}

/// An extra badge on a ref label, contributed by a [`DecorationProvider`]: a worktree
/// indicator, an open or merged pull request, a CI status, ...
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decoration {
    /// Badge type, e.g. `worktree`, `pr`, `mergedPr`, `ci`.
    pub kind: String,
    /// Short display text (a PR number, a worktree path, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Provider-specific, serialisable attributes (url, state, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<BTreeMap<String, DecorationValue>>,
}

impl Decoration {
    /// A badge of `kind` without text or data.
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            text: None,
            data: None,
        }
    }

    /// The same badge with display text.
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// The same badge with one more data attribute.
    #[must_use]
    pub fn with_data(mut self, key: impl Into<String>, value: DecorationValue) -> Self {
        self.data
            .get_or_insert_with(BTreeMap::new)
            .insert(key.into(), value);
        self
    }
}

/// Plug-in point (F-004): adds badges to a ref's label. Providers must be pure and fast.
pub trait DecorationProvider: Send + Sync {
    /// The badges of `r`, in display order.
    fn decorations_for(&self, r: &Ref) -> Vec<Decoration>;
}

/// Kind of a row label. `Head` is a detached HEAD (no ref).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RowLabelKind {
    /// A detached HEAD.
    Head,
    /// A local branch.
    Branch,
    /// A remote branch.
    RemoteBranch,
    /// A tag.
    Tag,
}

/// One label on a graph row. Labels of one commit are ordered: detached HEAD, the checked-out
/// branch, other local branches, remote branches, tags; alphabetically within each group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowLabel {
    /// Label kind.
    pub kind: RowLabelKind,
    /// The ref (TS field `ref`), absent for a detached HEAD.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<RefName>,
    /// Display name (`main`, `origin/main`, `v1.0`, `HEAD`).
    pub name: String,
    /// This is the checked-out branch, or the detached HEAD.
    pub is_head: bool,
    /// Remote branches folded into this local branch label because they point at the same
    /// commit and are its upstream or share its name (`main` + `origin/main` shown as one pill).
    pub grouped: Vec<RefName>,
    /// Badges from the decoration providers, in provider order.
    pub decorations: Vec<Decoration>,
}

/// Labels by commit OID, as [`RefDecorator::decorate`] returns them.
pub type RowLabels = BTreeMap<Oid, Vec<RowLabel>>;

fn label_kind(r: &Ref) -> Option<RowLabelKind> {
    match r.name.kind() {
        RefKind::Branch => Some(RowLabelKind::Branch),
        RefKind::RemoteBranch => Some(RowLabelKind::RemoteBranch),
        RefKind::Tag => Some(RowLabelKind::Tag),
        RefKind::Stash | RefKind::Note | RefKind::Internal | RefKind::Other => None,
    }
}

fn compare_labels(a: &RowLabel, b: &RowLabel) -> std::cmp::Ordering {
    b.is_head
        .cmp(&a.is_head)
        .then(a.kind.cmp(&b.kind))
        .then_with(|| js_cmp(&a.name, &b.name))
}

/// `origin/main` -> `main`; the remote part is the first path component.
fn remote_branch_name(short: &str) -> &str {
    short.split_once('/').map_or(short, |(_, rest)| rest)
}

/// Builds the row labels of the graph (F-004): one label per visible ref, grouped per commit,
/// with badges from the plug-in [`DecorationProvider`]s.
#[derive(Clone, Default)]
pub struct RefDecorator {
    providers: Vec<Arc<dyn DecorationProvider>>,
}

impl std::fmt::Debug for RefDecorator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefDecorator")
            .field("providers", &self.providers.len())
            .finish()
    }
}

impl RefDecorator {
    /// A decorator asking `providers`, in order, for badges.
    pub fn new(providers: Vec<Arc<dyn DecorationProvider>>) -> Self {
        Self { providers }
    }

    /// Labels by commit OID (annotated tags at their peeled commit). Refs the visibility hides,
    /// stash, notes and internal refs get no label. A detached HEAD gets a `Head` label; a
    /// remote branch that points at the same commit as a local branch tracking it (or with the
    /// same name) is folded into that branch's `grouped` list instead of its own label, unless
    /// the local branch is hidden.
    pub fn decorate(
        &self,
        refs: &[Ref],
        head: &HeadState,
        visibility: &RefVisibility,
    ) -> RowLabels {
        let visible: Vec<&Ref> = refs
            .iter()
            .filter(|r| label_kind(r).is_some() && visibility.is_visible(r))
            .collect();
        let mut locals: HashMap<&Oid, Vec<&Ref>> = HashMap::new();
        for r in visible.iter().filter(|r| r.name.kind() == RefKind::Branch) {
            locals.entry(ref_target(r)).or_default().push(r);
        }
        let mut grouped_into: HashMap<&RefName, Vec<RefName>> = HashMap::new();
        let mut folded: HashSet<&RefName> = HashSet::new();
        for r in visible
            .iter()
            .filter(|r| r.name.kind() == RefKind::RemoteBranch)
        {
            let candidates = locals.get(ref_target(r)).map_or(&[][..], Vec::as_slice);
            let name = remote_branch_name(r.name.short());
            let owner = candidates
                .iter()
                .find(|l| l.upstream.as_ref() == Some(&r.name))
                .or_else(|| candidates.iter().find(|l| l.name.short() == name));
            let Some(owner) = owner else { continue };
            folded.insert(&r.name);
            grouped_into
                .entry(&owner.name)
                .or_default()
                .push(r.name.clone());
        }

        let mut by_oid: RowLabels = BTreeMap::new();
        if head.kind == HeadKind::Detached
            && visibility.include_head()
            && let Some(oid) = &head.oid
        {
            by_oid.entry(oid.clone()).or_default().push(RowLabel {
                kind: RowLabelKind::Head,
                ref_name: None,
                name: "HEAD".into(),
                is_head: true,
                grouped: Vec::new(),
                decorations: Vec::new(),
            });
        }
        for r in &visible {
            let Some(kind) = label_kind(r) else { continue };
            if folded.contains(&r.name) {
                continue;
            }
            let is_head = kind == RowLabelKind::Branch
                && (r.is_head
                    || (head.kind != HeadKind::Detached
                        && head.ref_name.as_ref() == Some(&r.name)));
            let mut grouped = grouped_into.remove(&r.name).unwrap_or_default();
            grouped.sort_by(|a, b| js_cmp(a.as_str(), b.as_str()));
            by_oid
                .entry(ref_target(r).clone())
                .or_default()
                .push(RowLabel {
                    kind,
                    ref_name: Some(r.name.clone()),
                    name: r.name.short().to_owned(),
                    is_head,
                    grouped,
                    decorations: self
                        .providers
                        .iter()
                        .flat_map(|p| p.decorations_for(r))
                        .collect(),
                });
        }
        for labels in by_oid.values_mut() {
            labels.sort_by(compare_labels);
        }
        by_oid
    }
}

#[cfg(test)]
#[path = "ref_decorator_tests.rs"]
mod tests;

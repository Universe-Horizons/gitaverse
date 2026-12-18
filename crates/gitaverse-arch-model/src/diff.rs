//! What changed between two models: new, changed, removed and moved elements.
//!
//! Elements are paired by id, then the ones left over by a secondary key (the root directory,
//! then the lower-cased name) when exactly one candidate exists on each side; a relation left over
//! is paired when its ends, followed through those pairs, and its kind match exactly one. Only
//! semantic attributes are compared: names, kinds, technology, images, products, ports,
//! commands, configuration names, entry points, an entity's fields with their keys and
//! references, a pipeline's triggers and jobs (name, kind, needs, environment, gate), an
//! environment's deployments (platform, region), a relation's label, protocol and cardinality, a
//! flow's steps. Evidence and its lines, confidence (it follows from the evidence), notes, the
//! coverage and the model's `detectors` number are never compared.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::canonical::canonicalize;
use crate::ids::{ElementId, ElementKind};
use crate::model::{
    ArchModel, Component, ConfigKey, Entity, Environment, Flow, FlowStep, Job, Origin, Pipeline,
    Relation, RelationKind,
};

/// The status of an element in a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Only the head has it.
    New,
    /// Both have it, and a semantic attribute differs (or it moved).
    Changed,
    /// Only the base has it.
    Removed,
    /// Both have it, alike.
    Unchanged,
}

/// One attribute that differs: its key and its text before and after (`None` when empty).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttrChange {
    /// The attribute (`image`, `ports`, `fields`).
    pub key: Arc<str>,
    /// Its text in the base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Arc<str>>,
    /// Its text in the head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Arc<str>>,
}

/// What a list attribute gained and lost ([`list_change`]): plain data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListChange {
    /// The items of `after` that `before` lacks, in `after`'s order.
    pub added: Vec<String>,
    /// The items of `before` that `after` lacks, in `before`'s order.
    pub removed: Vec<String>,
}

/// How one element compares.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// Its status.
    pub status: Status,
    /// What it is.
    pub kind: ElementKind,
    /// Its name (the head's, or the base's for a removed element).
    pub name: Arc<str>,
    /// The attributes that differ.
    pub attrs: Vec<AttrChange>,
    /// The base's id of an element paired by a secondary key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<ElementId>,
}

/// How many elements have each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffCounts {
    /// New elements.
    pub new: u32,
    /// Changed elements.
    pub changed: u32,
    /// Removed elements.
    pub removed: u32,
    /// Unchanged elements.
    pub unchanged: u32,
}

/// The comparison of two models.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDiff {
    /// Every element of either model: by the head's id, and by the base's id for a removed one.
    pub changes: BTreeMap<ElementId, Change>,
    /// How many have each status.
    pub counts: DiffCounts,
}

impl ModelDiff {
    /// The status of the element `id` (a head id, or the base id of a removed element).
    pub fn status_of(&self, id: &ElementId) -> Option<Status> {
        self.changes.get(id).map(|c| c.status)
    }

    /// True when nothing is new, changed or removed.
    pub fn is_unchanged(&self) -> bool {
        self.counts.new == 0 && self.counts.changed == 0 && self.counts.removed == 0
    }
}

/// Compares `base` with `head`.
pub fn diff(base: &ArchModel, head: &ArchModel) -> ModelDiff {
    let base_items = items(base);
    let head_items = items(head);
    let pairs = pair(&base_items, &head_items);

    let mut out = ModelDiff::default();
    let paired_base: BTreeSet<&ElementId> = pairs.keys().collect();
    let paired_head: BTreeSet<&ElementId> = pairs.values().collect();
    for (b, h) in &pairs {
        let (Some(bi), Some(hi)) = (base_items.get(b), head_items.get(h)) else {
            continue;
        };
        let attrs = compare(&bi.attrs, &hi.attrs);
        let moved_from = (b != h).then(|| b.clone());
        let status = if attrs.is_empty() && moved_from.is_none() {
            Status::Unchanged
        } else {
            Status::Changed
        };
        out.changes.insert(
            h.clone(),
            Change {
                status,
                kind: hi.kind,
                name: Arc::clone(&hi.name),
                attrs,
                moved_from,
            },
        );
    }
    for (id, item) in &head_items {
        if !paired_head.contains(id) {
            out.changes.insert(id.clone(), lone(Status::New, item));
        }
    }
    for (id, item) in &base_items {
        if !paired_base.contains(id) {
            out.changes.insert(id.clone(), lone(Status::Removed, item));
        }
    }
    for c in out.changes.values() {
        let n = match c.status {
            Status::New => &mut out.counts.new,
            Status::Changed => &mut out.counts.changed,
            Status::Removed => &mut out.counts.removed,
            Status::Unchanged => &mut out.counts.unchanged,
        };
        *n = n.saturating_add(1);
    }
    out
}

/// The changes a view shows and an export lists between the baseline `base` and the shown
/// `model`: [`diff()`] of the two with the flows found by Claude (`Origin::Model`, the "AI,
/// cited" flows) taken out of both sides, so such a flow is never new, changed or removed. The
/// baseline is discovered without Claude, so comparing it with a model that carries those flows
/// would otherwise list every one of them as new. The model's flows from Claude are listed as
/// unchanged; one only the baseline has is left out (it is never drawn as removed by
/// [`with_removed`]). Detected and manual flows compare as in [`diff()`].
///
/// [`diff()`] and [`same_architecture`](crate::same_architecture) still see a flow from Claude:
/// a flow just found differs from the saved file until it is saved.
pub fn changes(base: &ArchModel, model: &ArchModel) -> ModelDiff {
    let from_claude = |f: &Flow| f.origin == Origin::Model;
    if !base.flows.iter().any(from_claude) && !model.flows.iter().any(from_claude) {
        return diff(base, model);
    }
    let without = |m: &ArchModel| {
        let mut m = m.clone();
        m.flows.retain(|f| !from_claude(f));
        m
    };
    let mut out = diff(&without(base), &without(model));
    for f in model.flows.iter().filter(|f| from_claude(f)) {
        if out.changes.contains_key(&f.id) {
            continue;
        }
        out.changes.insert(
            f.id.clone(),
            Change {
                status: Status::Unchanged,
                kind: ElementKind::Flow,
                name: Arc::clone(&f.title),
                attrs: Vec::new(),
                moved_from: None,
            },
        );
        out.counts.unchanged = out.counts.unchanged.saturating_add(1);
    }
    out
}

/// `head` plus the elements only `base` has (the removed ones of `diff`), so that a view can
/// still draw what was removed in its place. References of the removed elements to elements that
/// moved are followed to their head ids; the result is canonical and validates.
pub fn with_removed(base: &ArchModel, head: &ArchModel, diff: &ModelDiff) -> ArchModel {
    let removed: BTreeSet<&ElementId> = diff
        .changes
        .iter()
        .filter(|(_, c)| c.status == Status::Removed)
        .map(|(id, _)| id)
        .collect();
    let moved: BTreeMap<ElementId, ElementId> = diff
        .changes
        .iter()
        .filter_map(|(id, c)| c.moved_from.clone().map(|from| (from, id.clone())))
        .collect();
    let map = |id: &ElementId| moved.get(id).cloned().unwrap_or_else(|| id.clone());
    let map_all = |ids: &mut Vec<ElementId>| {
        for id in ids.iter_mut() {
            *id = map(id);
        }
    };
    let map_steps = |steps: &mut Vec<FlowStep>| {
        for s in steps.iter_mut() {
            s.from = map(&s.from);
            s.to = map(&s.to);
        }
    };
    let mut out = head.clone();

    out.actors.extend(
        base.actors
            .iter()
            .filter(|a| removed.contains(&a.id))
            .cloned(),
    );
    out.externals.extend(
        base.externals
            .iter()
            .filter(|a| removed.contains(&a.id))
            .cloned(),
    );
    out.containers.extend(
        base.containers
            .iter()
            .filter(|a| removed.contains(&a.id))
            .cloned(),
    );
    for c in base.components.iter().filter(|c| removed.contains(&c.id)) {
        let mut c: Component = c.clone();
        map_all(&mut c.containers);
        if let Some(layer) = &c.layer
            && !out.layers.contains(layer)
        {
            out.layers.push(Arc::clone(layer));
        }
        out.components.push(c);
    }
    for e in base.entities.iter().filter(|e| removed.contains(&e.id)) {
        let mut e: Entity = e.clone();
        e.store = e.store.as_ref().map(map);
        for f in &mut e.fields {
            if let Some(r) = &mut f.references {
                r.entity = map(&r.entity);
            }
        }
        out.entities.push(e);
    }
    for r in base.relations.iter().filter(|r| removed.contains(&r.id)) {
        let mut r: Relation = r.clone();
        r.from = map(&r.from);
        r.to = map(&r.to);
        out.relations.push(r);
    }
    for env in base.environments.iter().filter(|e| removed.contains(&e.id)) {
        let mut env: Environment = env.clone();
        for d in &mut env.deployments {
            d.element = map(&d.element);
        }
        out.environments.push(env);
    }
    let map_job = |j: &Job| {
        let mut j = j.clone();
        map_all(&mut j.needs);
        j.environment = j.environment.as_ref().map(map);
        j
    };
    for p in &base.pipelines {
        let jobs: Vec<Job> = p
            .jobs
            .iter()
            .filter(|j| removed.contains(&j.id))
            .map(map_job)
            .collect();
        if removed.contains(&p.id) {
            let mut p: Pipeline = p.clone();
            p.jobs = jobs;
            out.pipelines.push(p);
        } else if !jobs.is_empty() {
            let target = map(&p.id);
            if let Some(h) = out.pipelines.iter_mut().find(|h| h.id == target) {
                h.jobs.extend(jobs);
            }
        }
    }
    // A job of a removed pipeline that moved elsewhere is no longer there: drop needs on it.
    let jobs: BTreeSet<ElementId> = out
        .pipelines
        .iter()
        .flat_map(|p| p.jobs.iter().map(|j| j.id.clone()))
        .collect();
    for p in &mut out.pipelines {
        for j in &mut p.jobs {
            j.needs.retain(|n| jobs.contains(n));
        }
    }
    for f in base.flows.iter().filter(|f| removed.contains(&f.id)) {
        let mut f: Flow = f.clone();
        map_all(&mut f.participants);
        map_steps(&mut f.steps);
        for b in &mut f.branches {
            map_steps(&mut b.steps);
        }
        out.flows.push(f);
    }
    for k in base.config.iter().filter(|k| removed.contains(&k.id())) {
        let mut k: ConfigKey = k.clone();
        map_all(&mut k.used_by);
        map_all(&mut k.hints);
        out.config.push(k);
    }
    canonicalize(&mut out);
    out
}

/// What a list attribute of `change` gained and lost: the items of `after` that `before` lacks
/// and those of `before` that `after` lacks, each in its side's order, split as [`diff()`] joined
/// them (technology, ports, configuration names, entry points, deployments, triggers, jobs and
/// needs on ", ", fields and steps on "; ", branches on " | "). `None` for a key that is not a
/// list; a list whose items only changed order gains and loses nothing.
pub fn list_change(change: &AttrChange) -> Option<ListChange> {
    let separator = LISTS
        .iter()
        .find(|(key, _)| **key == *change.key)
        .map(|(_, separator)| *separator)?;
    let split = |side: Option<&Arc<str>>| -> Vec<String> {
        side.map(|text| {
            text.split(separator)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
    };
    let before = split(change.before.as_ref());
    let after = split(change.after.as_ref());
    let lacking = |of: &[String], other: &[String]| -> Vec<String> {
        of.iter().filter(|x| !other.contains(x)).cloned().collect()
    };
    Some(ListChange {
        added: lacking(&after, &before),
        removed: lacking(&before, &after),
    })
}

/// How [`items`] joins the items of a list attribute: names, ports, configuration names, entry
/// points, deployments, triggers, jobs and needs.
const ITEMS: &str = ", ";

/// How [`items`] joins an entity's fields and a flow's steps.
const STEPS: &str = "; ";

/// How [`items`] joins a flow's branches.
const BRANCHES: &str = " | ";

/// The list attributes of [`items`], each with how it joins its items, so that
/// [`list_change`] splits them as they were joined.
const LISTS: [(&str, &str); 11] = [
    ("technology", ITEMS),
    ("ports", ITEMS),
    ("config", ITEMS),
    ("entrypoints", ITEMS),
    ("deployments", ITEMS),
    ("triggers", ITEMS),
    ("jobs", ITEMS),
    ("needs", ITEMS),
    ("fields", STEPS),
    ("steps", STEPS),
    ("branches", BRANCHES),
];

/// What [`diff`] knows of one element.
struct Item {
    kind: ElementKind,
    name: Arc<str>,
    root: Option<Arc<str>>,
    /// A relation's ends and kind.
    ends: Option<(ElementId, ElementId, RelationKind)>,
    attrs: Vec<(&'static str, String)>,
}

fn lone(status: Status, item: &Item) -> Change {
    Change {
        status,
        kind: item.kind,
        name: Arc::clone(&item.name),
        attrs: Vec::new(),
        moved_from: None,
    }
}

fn compare(before: &[(&'static str, String)], after: &[(&'static str, String)]) -> Vec<AttrChange> {
    let text = |s: &str| (!s.is_empty()).then(|| Arc::from(s));
    before
        .iter()
        .zip(after)
        .filter(|((_, b), (_, a))| a != b)
        .map(|((key, b), (_, a))| AttrChange {
            key: Arc::from(*key),
            before: text(b),
            after: text(a),
        })
        .collect()
}

/// A secondary key of an element.
type KeyOf = fn(&Item) -> Option<String>;

/// The unpaired ids of the base and of the head, by a key.
type Buckets<K> = BTreeMap<K, (Vec<ElementId>, Vec<ElementId>)>;

/// Pairs the elements of `base` with those of `head`: base id to head id.
fn pair(
    base: &BTreeMap<ElementId, Item>,
    head: &BTreeMap<ElementId, Item>,
) -> BTreeMap<ElementId, ElementId> {
    let mut pairs: BTreeMap<ElementId, ElementId> = base
        .keys()
        .filter(|id| head.contains_key(*id))
        .map(|id| (id.clone(), id.clone()))
        .collect();
    let mut taken: BTreeSet<ElementId> = pairs.values().cloned().collect();

    let rounds: [KeyOf; 2] = [
        |i| i.root.as_ref().map(ToString::to_string),
        |i| (i.ends.is_none()).then(|| i.name.to_lowercase()),
    ];
    for key_of in rounds {
        let mut buckets: Buckets<(ElementKind, String)> = BTreeMap::new();
        for (id, item) in base {
            if item.ends.is_none()
                && !pairs.contains_key(id)
                && let Some(k) = key_of(item)
            {
                buckets
                    .entry((item.kind, k))
                    .or_default()
                    .0
                    .push(id.clone());
            }
        }
        for (id, item) in head {
            if item.ends.is_none()
                && !taken.contains(id)
                && let Some(k) = key_of(item)
            {
                buckets
                    .entry((item.kind, k))
                    .or_default()
                    .1
                    .push(id.clone());
            }
        }
        for (b, h) in buckets.into_values() {
            if let ([b], [h]) = (b.as_slice(), h.as_slice()) {
                pairs.insert(b.clone(), h.clone());
                taken.insert(h.clone());
            }
        }
    }

    // Relations: their ends followed through the pairs, and their kind.
    let follow = |id: &ElementId| pairs.get(id).cloned().unwrap_or_else(|| id.clone());
    let mut buckets: Buckets<(ElementId, ElementId, RelationKind)> = BTreeMap::new();
    for (id, item) in base {
        if let Some((from, to, kind)) = &item.ends
            && !pairs.contains_key(id)
        {
            buckets
                .entry((follow(from), follow(to), *kind))
                .or_default()
                .0
                .push(id.clone());
        }
    }
    for (id, item) in head {
        if let Some((from, to, kind)) = &item.ends
            && !taken.contains(id)
        {
            buckets
                .entry((from.clone(), to.clone(), *kind))
                .or_default()
                .1
                .push(id.clone());
        }
    }
    for (b, h) in buckets.into_values() {
        if let ([b], [h]) = (b.as_slice(), h.as_slice()) {
            pairs.insert(b.clone(), h.clone());
        }
    }
    pairs
}

/// The camelCase name serde gives an enum value.
fn word<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn opt(value: Option<&Arc<str>>) -> String {
    value.map(ToString::to_string).unwrap_or_default()
}

fn list<T: AsRef<str>>(values: &[T]) -> String {
    values
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(ITEMS)
}

fn steps(steps: &[FlowStep]) -> String {
    steps
        .iter()
        .map(|s| format!("{} -> {}: {} ({})", s.from, s.to, s.message, word(&s.kind)))
        .collect::<Vec<_>>()
        .join(STEPS)
}

fn item(kind: ElementKind, name: &Arc<str>, attrs: Vec<(&'static str, String)>) -> Item {
    Item {
        kind,
        name: Arc::clone(name),
        root: None,
        ends: None,
        attrs,
    }
}

/// Every element of `model` with its secondary keys and semantic attributes.
fn items(model: &ArchModel) -> BTreeMap<ElementId, Item> {
    let mut out = BTreeMap::new();
    let s = &model.system;
    out.insert(
        s.id.clone(),
        item(
            ElementKind::System,
            &s.name,
            vec![
                ("name", s.name.to_string()),
                ("description", opt(s.description.as_ref())),
            ],
        ),
    );
    for a in &model.actors {
        out.insert(
            a.id.clone(),
            item(
                ElementKind::Actor,
                &a.name,
                vec![("name", a.name.to_string()), ("kind", word(&a.kind))],
            ),
        );
    }
    for e in &model.externals {
        out.insert(
            e.id.clone(),
            item(
                ElementKind::External,
                &e.name,
                vec![
                    ("name", e.name.to_string()),
                    ("category", word(&e.category)),
                    ("product", opt(e.product.as_ref())),
                ],
            ),
        );
    }
    for c in &model.containers {
        let ports: Vec<String> = c.ports.iter().map(ToString::to_string).collect();
        let entrypoints: Vec<String> = c
            .entrypoints
            .iter()
            .map(|e| {
                let method = e
                    .method
                    .as_ref()
                    .map(|m| format!("{m} "))
                    .unwrap_or_default();
                format!("{}: {method}{}", word(&e.kind), e.path)
            })
            .collect();
        let mut it = item(
            ElementKind::Container,
            &c.name,
            vec![
                ("name", c.name.to_string()),
                ("kind", word(&c.kind)),
                ("technology", list(&c.technology)),
                ("image", opt(c.image.as_ref())),
                ("product", opt(c.product.as_ref())),
                ("ports", list(&ports)),
                ("command", opt(c.command.as_ref())),
                ("config", list(&c.config)),
                ("entrypoints", list(&entrypoints)),
            ],
        );
        it.root.clone_from(&c.root);
        out.insert(c.id.clone(), it);
    }
    for c in &model.components {
        let mut it = item(
            ElementKind::Component,
            &c.name,
            vec![
                ("name", c.name.to_string()),
                ("kind", word(&c.kind)),
                ("technology", list(&c.technology)),
            ],
        );
        it.root = Some(Arc::clone(&c.root));
        out.insert(c.id.clone(), it);
    }
    for e in &model.entities {
        let fields: Vec<String> = e
            .fields
            .iter()
            .map(|f| {
                let mut text = format!("{}: {}", f.name, f.ty);
                for (on, word) in [
                    (f.primary, " pk"),
                    (f.unique, " unique"),
                    (f.nullable, " null"),
                ] {
                    if on {
                        text.push_str(word);
                    }
                }
                if let Some(r) = &f.references {
                    let _ = write!(text, " -> {}.{}", r.entity, r.field);
                }
                text
            })
            .collect();
        out.insert(
            e.id.clone(),
            item(
                ElementKind::Entity,
                &e.name,
                vec![("name", e.name.to_string()), ("fields", fields.join(STEPS))],
            ),
        );
    }
    for r in &model.relations {
        let mut it = item(
            ElementKind::Relation,
            &r.label,
            vec![
                ("label", r.label.to_string()),
                ("protocol", opt(r.protocol.as_ref())),
                ("cardinality", opt(r.cardinality.as_ref())),
            ],
        );
        it.ends = Some((r.from.clone(), r.to.clone(), r.kind));
        out.insert(r.id.clone(), it);
    }
    for env in &model.environments {
        let deployments: Vec<String> = env
            .deployments
            .iter()
            .map(|d| {
                let mut text = d.element.to_string();
                if let Some(p) = &d.platform {
                    let _ = write!(text, " on {p}");
                }
                if let Some(r) = &d.region {
                    let _ = write!(text, " in {r}");
                }
                text
            })
            .collect();
        out.insert(
            env.id.clone(),
            item(
                ElementKind::Environment,
                &env.name,
                vec![
                    ("name", env.name.to_string()),
                    ("kind", word(&env.kind)),
                    ("deployments", list(&deployments)),
                ],
            ),
        );
    }
    for p in &model.pipelines {
        let triggers: Vec<String> = p
            .triggers
            .iter()
            .map(|t| match &t.detail {
                Some(d) => format!("{} {d}", word(&t.kind)),
                None => word(&t.kind),
            })
            .collect();
        let jobs: Vec<&str> = p.jobs.iter().map(|j| j.id.as_str()).collect();
        out.insert(
            p.id.clone(),
            item(
                ElementKind::Pipeline,
                &p.name,
                vec![
                    ("name", p.name.to_string()),
                    ("triggers", list(&triggers)),
                    ("jobs", list(&jobs)),
                ],
            ),
        );
        for j in &p.jobs {
            let needs: Vec<&str> = j.needs.iter().map(ElementId::as_str).collect();
            out.insert(
                j.id.clone(),
                item(
                    ElementKind::Job,
                    &j.name,
                    vec![
                        ("name", j.name.to_string()),
                        ("kind", word(&j.kind)),
                        ("needs", list(&needs)),
                        (
                            "environment",
                            j.environment
                                .as_ref()
                                .map(ToString::to_string)
                                .unwrap_or_default(),
                        ),
                        ("gate", j.gate.as_ref().map(word).unwrap_or_default()),
                    ],
                ),
            );
        }
    }
    for f in &model.flows {
        let branches: Vec<String> = f
            .branches
            .iter()
            .map(|b| {
                format!(
                    "after {} {} {}: {}",
                    b.after_step,
                    word(&b.kind),
                    b.condition,
                    steps(&b.steps)
                )
            })
            .collect();
        out.insert(
            f.id.clone(),
            item(
                ElementKind::Flow,
                &f.title,
                vec![
                    ("title", f.title.to_string()),
                    ("steps", steps(&f.steps)),
                    ("branches", branches.join(BRANCHES)),
                ],
            ),
        );
    }
    for k in &model.config {
        out.insert(k.id(), item(ElementKind::ConfigKey, &k.name, Vec::new()));
    }
    out
}

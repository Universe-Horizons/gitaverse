//! The canonical form of a model and the rules it keeps.
//!
//! [`canonicalize`] sorts every list, drops exact duplicates, merges the evidence of elements
//! that share an id and guards every [`Evidence::matched`]; [`validate`] checks the rules, so
//! the same facts always give the same bytes whatever order they arrive in.
//!
//! What stays in its order: [`ArchModel::layers`] (the legend's order, which decides each layer's
//! colour), a flow's participants (the columns of its sequence diagram), the steps of a flow and
//! of its branches, and a job's steps (they run in that order). An entity's fields are sorted
//! with the primary-key fields first, then by name.

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result, redact};

use crate::ids::{ElementId, ElementKind};
use crate::model::{ArchModel, ConfigKey, Deployment, Evidence, Field, Flow, FlowStep, Job, Note};

/// The most characters an [`Evidence::matched`] keeps.
pub const MAX_MATCHED_CHARS: usize = 160;

/// What replaces a `matched` text that holds a credential.
pub const REDACTED_MATCH: &str = "(redacted)";

/// `text` as an [`Evidence::matched`]: its first line, cut to [`MAX_MATCHED_CHARS`]
/// characters, and [`REDACTED_MATCH`] when `gitaverse_kernel::redact` changes it (URL
/// userinfo, credential query parameters, `Authorization` values).
pub fn guard_matched(text: &str) -> Arc<str> {
    let line = text.split(['\n', '\r']).next().unwrap_or("");
    let cut: String = line.chars().take(MAX_MATCHED_CHARS).collect();
    // The whole first line is checked too: a cut can split a credential out of recognition.
    if redact(line) != line || redact(&cut) != cut {
        return Arc::from(REDACTED_MATCH);
    }
    if cut.len() == text.len() {
        Arc::from(text)
    } else {
        Arc::from(cut)
    }
}

/// Puts `model` in its canonical form: every list sorted by id or name (see the module
/// documentation for the lists that keep their order), exact duplicates dropped, the evidence of
/// elements that share an id merged (with the best confidence), every `matched` passed through
/// [`guard_matched`], and from `layers` the duplicates and the names no component has removed.
pub fn canonicalize(model: &mut ArchModel) {
    each_evidence_mut(model, &mut |e| {
        let guarded = guard_matched(&e.matched);
        if guarded != e.matched {
            e.matched = guarded;
        }
    });

    set(&mut model.system.evidence);
    for a in &mut model.actors {
        set(&mut a.evidence);
    }
    merge_by_id(
        &mut model.actors,
        |a| &a.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for e in &mut model.externals {
        set(&mut e.evidence);
    }
    merge_by_id(
        &mut model.externals,
        |e| &e.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for c in &mut model.containers {
        set(&mut c.technology);
        set(&mut c.ports);
        set(&mut c.config);
        set(&mut c.entrypoints);
        set(&mut c.evidence);
    }
    merge_by_id(
        &mut model.containers,
        |c| &c.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for c in &mut model.components {
        set(&mut c.containers);
        set(&mut c.technology);
        set(&mut c.evidence);
    }
    merge_by_id(
        &mut model.components,
        |c| &c.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for e in &mut model.entities {
        sort_fields(&mut e.fields);
        set(&mut e.evidence);
    }
    merge_by_id(
        &mut model.entities,
        |e| &e.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for r in &mut model.relations {
        set(&mut r.evidence);
    }
    merge_by_id(
        &mut model.relations,
        |r| &r.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for env in &mut model.environments {
        for d in &mut env.deployments {
            set(&mut d.evidence);
        }
        merge_by_id(&mut env.deployments, |d| &d.element, merge_deployment);
        set(&mut env.config);
        set(&mut env.evidence);
    }
    merge_by_id(
        &mut model.environments,
        |e| &e.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for p in &mut model.pipelines {
        set(&mut p.triggers);
        for j in &mut p.jobs {
            canonical_job(j);
        }
        merge_by_id(&mut p.jobs, |j| &j.id, merge_job);
        set(&mut p.evidence);
    }
    merge_by_id(
        &mut model.pipelines,
        |p| &p.id,
        |a, b| {
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
        },
    );

    for f in &mut model.flows {
        canonical_flow(f);
    }
    merge_by_id(
        &mut model.flows,
        |f| &f.id,
        |a, b| {
            a.confidence = a.confidence.min(b.confidence);
        },
    );

    for k in &mut model.config {
        set(&mut k.used_by);
        set(&mut k.hints);
        set(&mut k.evidence);
    }
    merge_by_id(
        &mut model.config,
        |k| &k.name,
        |a, b| {
            a.used_by.extend(b.used_by);
            set(&mut a.used_by);
            a.hints.extend(b.hints);
            set(&mut a.hints);
            a.evidence.extend(b.evidence);
            set(&mut a.evidence);
            a.secret |= b.secret;
        },
    );
    // Ids order by their encoded text, which can differ from the names' order.
    model.config.sort_by_cached_key(ConfigKey::id);

    for n in &mut model.notes {
        canonical_note(n);
    }
    set(&mut model.notes);

    set(&mut model.coverage.detectors);
    set(&mut model.coverage.cuts);
    set(&mut model.coverage.not_found);

    let used: BTreeSet<&Arc<str>> = model
        .components
        .iter()
        .filter_map(|c| c.layer.as_ref())
        .collect();
    let mut seen: BTreeSet<Arc<str>> = BTreeSet::new();
    let layers = std::mem::take(&mut model.layers);
    model.layers = layers
        .into_iter()
        .filter(|l| used.contains(l) && seen.insert(Arc::clone(l)))
        .collect();
}

/// Checks the rules of the model: every list sorted by id (or name) without a duplicate id and
/// every id of its element's kind; every id a record refers to exists; every element except the
/// system and the actors has evidence (a flow in its steps or branches); every `matched` is one
/// line of at most [`MAX_MATCHED_CHARS`] characters that `redact` leaves alone; every component's
/// layer is one of `layers`, which holds no name twice.
///
/// # Errors
///
/// `ErrorCode::Internal` naming the first rule broken (a broken rule is a defect of whoever
/// built the model; [`crate::ArchDocument::from_json`] reports it as `ParseError`). A dangling
/// reference names both ids (params `from` and `to`).
pub fn validate(model: &ArchModel) -> Result<()> {
    check(model).map_err(|d| d.into_error(ErrorCode::Internal))
}

/// A broken rule, before it becomes an [`AppError`] of the caller's code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Defect {
    key: &'static str,
    fallback: &'static str,
    params: Vec<(&'static str, String)>,
}

impl Defect {
    fn new(key: &'static str, fallback: &'static str) -> Self {
        Self {
            key,
            fallback,
            params: Vec::new(),
        }
    }

    fn param(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.params.push((name, value.into()));
        self
    }

    pub(crate) fn into_error(self, code: ErrorCode) -> AppError {
        let mut message = Message::new(self.key, self.fallback);
        for (name, value) in self.params {
            message = message.with_param(name, value);
        }
        AppError::new(code, message)
    }
}

pub(crate) fn check(model: &ArchModel) -> std::result::Result<(), Defect> {
    let ids = check_ids(model)?;
    check_references(model, &ids)?;
    check_evidence_present(model)?;
    let mut bad: Option<Defect> = None;
    each_evidence(model, &mut |e| {
        if bad.is_none()
            && (e.matched.contains(['\n', '\r'])
                || e.matched.chars().count() > MAX_MATCHED_CHARS
                || redact(&e.matched) != *e.matched)
        {
            bad = Some(
                Defect::new(
                    "architecture.model.matched",
                    "Evidence in {path} is not one guarded line of text.",
                )
                .param("path", e.path.to_string()),
            );
        }
    });
    if let Some(d) = bad {
        return Err(d);
    }
    check_layers(model)
}

/// Every id of the model, after checking order, kinds and duplicates.
fn check_ids(model: &ArchModel) -> std::result::Result<BTreeSet<ElementId>, Defect> {
    let mut all = BTreeSet::new();
    let mut add = |kind: ElementKind, ids: &mut dyn Iterator<Item = ElementId>| {
        let mut last: Option<ElementId> = None;
        for id in ids {
            if id.kind() != kind {
                return Err(Defect::new(
                    "architecture.model.wrongKind",
                    "The id {id} is not the id of its kind of element.",
                )
                .param("id", id.to_string()));
            }
            if last.as_ref().is_some_and(|l| l >= &id) {
                return Err(Defect::new(
                    "architecture.model.unsorted",
                    "The id {id} is out of order or repeated.",
                )
                .param("id", id.to_string()));
            }
            if !all.insert(id.clone()) {
                return Err(Defect::new(
                    "architecture.model.duplicate",
                    "The id {id} names two elements.",
                )
                .param("id", id.to_string()));
            }
            last = Some(id);
        }
        Ok(())
    };
    add(
        ElementKind::System,
        &mut std::iter::once(model.system.id.clone()),
    )?;
    add(
        ElementKind::Actor,
        &mut model.actors.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::External,
        &mut model.externals.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::Container,
        &mut model.containers.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::Component,
        &mut model.components.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::Entity,
        &mut model.entities.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::Relation,
        &mut model.relations.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::Environment,
        &mut model.environments.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::Pipeline,
        &mut model.pipelines.iter().map(|a| a.id.clone()),
    )?;
    for p in &model.pipelines {
        add(ElementKind::Job, &mut p.jobs.iter().map(|j| j.id.clone()))?;
    }
    add(
        ElementKind::Flow,
        &mut model.flows.iter().map(|a| a.id.clone()),
    )?;
    add(
        ElementKind::ConfigKey,
        &mut model.config.iter().map(ConfigKey::id),
    )?;
    if model.system.id != ElementId::system() {
        return Err(Defect::new(
            "architecture.model.wrongKind",
            "The system's id is {id}, not sys:system.",
        )
        .param("id", model.system.id.to_string()));
    }
    for p in &model.pipelines {
        for j in &p.jobs {
            for (needs, prev) in j.needs.iter().zip(j.needs.iter().skip(1)) {
                if needs >= prev {
                    return Err(Defect::new(
                        "architecture.model.unsorted",
                        "The needs of {id} are out of order or repeated.",
                    )
                    .param("id", j.id.to_string()));
                }
            }
        }
    }
    Ok(all)
}

fn dangling(from: &ElementId, to: &ElementId) -> Defect {
    Defect::new(
        "architecture.model.dangling",
        "{from} refers to {to}, which the model does not hold.",
    )
    .param("from", from.to_string())
    .param("to", to.to_string())
}

fn check_references(
    model: &ArchModel,
    ids: &BTreeSet<ElementId>,
) -> std::result::Result<(), Defect> {
    let need = |from: &ElementId, to: &ElementId| {
        if ids.contains(to) {
            Ok(())
        } else {
            Err(dangling(from, to))
        }
    };
    for c in &model.components {
        for to in &c.containers {
            need(&c.id, to)?;
        }
    }
    for e in &model.entities {
        if let Some(store) = &e.store {
            need(&e.id, store)?;
        }
        for f in &e.fields {
            if let Some(r) = &f.references {
                need(&e.id, &r.entity)?;
            }
        }
    }
    for r in &model.relations {
        need(&r.id, &r.from)?;
        need(&r.id, &r.to)?;
    }
    for env in &model.environments {
        for d in &env.deployments {
            need(&env.id, &d.element)?;
        }
    }
    for p in &model.pipelines {
        for j in &p.jobs {
            for n in &j.needs {
                need(&j.id, n)?;
            }
            if let Some(env) = &j.environment {
                need(&j.id, env)?;
            }
        }
    }
    for f in &model.flows {
        for p in &f.participants {
            need(&f.id, p)?;
        }
        for s in flow_steps(f) {
            need(&f.id, &s.from)?;
            need(&f.id, &s.to)?;
        }
    }
    for k in &model.config {
        let id = k.id();
        for to in k.used_by.iter().chain(&k.hints) {
            need(&id, to)?;
        }
    }
    for n in &model.notes {
        for to in &n.about {
            if !ids.contains(to) {
                return Err(Defect::new(
                    "architecture.model.dangling",
                    "A note refers to {to}, which the model does not hold.",
                )
                .param("from", "note")
                .param("to", to.to_string()));
            }
        }
    }
    Ok(())
}

fn check_evidence_present(model: &ArchModel) -> std::result::Result<(), Defect> {
    let missing = |id: &ElementId| {
        Err(
            Defect::new("architecture.model.noEvidence", "{id} has no evidence.")
                .param("id", id.to_string()),
        )
    };
    let lists: [Vec<(&ElementId, bool)>; 6] = [
        model
            .externals
            .iter()
            .map(|e| (&e.id, e.evidence.is_empty()))
            .collect(),
        model
            .containers
            .iter()
            .map(|e| (&e.id, e.evidence.is_empty()))
            .collect(),
        model
            .components
            .iter()
            .map(|e| (&e.id, e.evidence.is_empty()))
            .collect(),
        model
            .entities
            .iter()
            .map(|e| (&e.id, e.evidence.is_empty()))
            .collect(),
        model
            .relations
            .iter()
            .map(|e| (&e.id, e.evidence.is_empty()))
            .collect(),
        model
            .environments
            .iter()
            .map(|e| (&e.id, e.evidence.is_empty()))
            .collect(),
    ];
    for (id, empty) in lists.into_iter().flatten() {
        if empty {
            return missing(id);
        }
    }
    for p in &model.pipelines {
        if p.evidence.is_empty() {
            return missing(&p.id);
        }
        for j in &p.jobs {
            if j.evidence.is_empty() {
                return missing(&j.id);
            }
        }
    }
    for f in &model.flows {
        let cited = flow_steps(f).any(|s| !s.evidence.is_empty())
            || f.branches.iter().any(|b| !b.evidence.is_empty());
        if !cited {
            return missing(&f.id);
        }
    }
    for k in &model.config {
        if k.evidence.is_empty() {
            return missing(&k.id());
        }
    }
    Ok(())
}

fn check_layers(model: &ArchModel) -> std::result::Result<(), Defect> {
    let mut seen = BTreeSet::new();
    for l in &model.layers {
        if !seen.insert(l) {
            return Err(Defect::new(
                "architecture.model.layer",
                "The layer {layer} is listed twice.",
            )
            .param("layer", l.to_string()));
        }
    }
    for c in &model.components {
        if let Some(layer) = &c.layer
            && !seen.contains(layer)
        {
            return Err(Defect::new(
                "architecture.model.layer",
                "{id} has the layer {layer}, which the model does not list.",
            )
            .param("id", c.id.to_string())
            .param("layer", layer.to_string()));
        }
    }
    Ok(())
}

/// Every id of the elements of `model` (the system, actors, externals, containers, components,
/// entities, relations, environments, pipelines, jobs, flows and configuration names).
pub(crate) fn element_ids(model: &ArchModel) -> BTreeSet<ElementId> {
    let mut ids = BTreeSet::new();
    ids.insert(model.system.id.clone());
    ids.extend(model.actors.iter().map(|a| a.id.clone()));
    ids.extend(model.externals.iter().map(|a| a.id.clone()));
    ids.extend(model.containers.iter().map(|a| a.id.clone()));
    ids.extend(model.components.iter().map(|a| a.id.clone()));
    ids.extend(model.entities.iter().map(|a| a.id.clone()));
    ids.extend(model.relations.iter().map(|a| a.id.clone()));
    ids.extend(model.environments.iter().map(|a| a.id.clone()));
    for p in &model.pipelines {
        ids.insert(p.id.clone());
        ids.extend(p.jobs.iter().map(|j| j.id.clone()));
    }
    ids.extend(model.flows.iter().map(|a| a.id.clone()));
    ids.extend(model.config.iter().map(ConfigKey::id));
    ids
}

/// The steps of a flow and of its branches.
pub(crate) fn flow_steps(flow: &Flow) -> impl Iterator<Item = &FlowStep> {
    flow.steps
        .iter()
        .chain(flow.branches.iter().flat_map(|b| b.steps.iter()))
}

fn set<T: Ord>(v: &mut Vec<T>) {
    v.sort();
    v.dedup();
}

/// Sorts `v` and merges neighbours with the same key into the first of them.
fn merge_by_id<T: Ord, K: PartialEq + ?Sized>(
    v: &mut Vec<T>,
    key: impl Fn(&T) -> &K,
    merge: impl Fn(&mut T, T),
) {
    v.sort();
    v.dedup();
    let items = std::mem::take(v);
    for item in items {
        match v.last_mut() {
            Some(last) if key(last) == key(&item) => merge(last, item),
            _ => v.push(item),
        }
    }
}

fn merge_deployment(a: &mut Deployment, b: Deployment) {
    a.evidence.extend(b.evidence);
    set(&mut a.evidence);
    a.confidence = a.confidence.min(b.confidence);
}

fn canonical_job(j: &mut Job) {
    set(&mut j.needs);
    set(&mut j.artifacts);
    set(&mut j.evidence);
}

fn merge_job(a: &mut Job, b: Job) {
    a.evidence.extend(b.evidence);
    set(&mut a.evidence);
}

fn canonical_flow(f: &mut Flow) {
    let mut seen = BTreeSet::new();
    f.participants.retain(|p| seen.insert(p.clone()));
    for s in &mut f.steps {
        set(&mut s.evidence);
    }
    for b in &mut f.branches {
        for s in &mut b.steps {
            set(&mut s.evidence);
        }
        set(&mut b.evidence);
    }
    set(&mut f.branches);
}

fn canonical_note(n: &mut Note) {
    set(&mut n.about);
    set(&mut n.evidence);
}

/// Primary-key fields first, then by name; one field per name (the first in that order).
fn sort_fields(fields: &mut Vec<Field>) {
    fields.sort_by(|a, b| {
        (!a.primary, &a.name)
            .cmp(&(!b.primary, &b.name))
            .then_with(|| a.cmp(b))
    });
    let mut seen = BTreeSet::new();
    fields.retain(|f| seen.insert(Arc::clone(&f.name)));
}

/// Calls `f` on every evidence of `model`.
pub(crate) fn each_evidence(model: &ArchModel, f: &mut impl FnMut(&Evidence)) {
    model.system.evidence.iter().for_each(&mut *f);
    for a in &model.actors {
        a.evidence.iter().for_each(&mut *f);
    }
    for e in &model.externals {
        e.evidence.iter().for_each(&mut *f);
    }
    for c in &model.containers {
        c.entrypoints.iter().map(|e| &e.evidence).for_each(&mut *f);
        c.evidence.iter().for_each(&mut *f);
    }
    for c in &model.components {
        c.evidence.iter().for_each(&mut *f);
    }
    for e in &model.entities {
        e.fields
            .iter()
            .filter_map(|x| x.evidence.as_ref())
            .for_each(&mut *f);
        e.evidence.iter().for_each(&mut *f);
    }
    for r in &model.relations {
        r.evidence.iter().for_each(&mut *f);
    }
    for env in &model.environments {
        for d in &env.deployments {
            d.evidence.iter().for_each(&mut *f);
        }
        env.evidence.iter().for_each(&mut *f);
    }
    for p in &model.pipelines {
        p.triggers.iter().map(|t| &t.evidence).for_each(&mut *f);
        for j in &p.jobs {
            j.evidence.iter().for_each(&mut *f);
        }
        p.evidence.iter().for_each(&mut *f);
    }
    for fl in &model.flows {
        for s in flow_steps(fl) {
            s.evidence.iter().for_each(&mut *f);
        }
        for b in &fl.branches {
            b.evidence.iter().for_each(&mut *f);
        }
    }
    for k in &model.config {
        k.evidence.iter().for_each(&mut *f);
    }
    for n in &model.notes {
        n.evidence.iter().for_each(&mut *f);
    }
}

/// Calls `f` on every evidence of `model`, mutably.
fn each_evidence_mut(model: &mut ArchModel, f: &mut impl FnMut(&mut Evidence)) {
    model.system.evidence.iter_mut().for_each(&mut *f);
    for a in &mut model.actors {
        a.evidence.iter_mut().for_each(&mut *f);
    }
    for e in &mut model.externals {
        e.evidence.iter_mut().for_each(&mut *f);
    }
    for c in &mut model.containers {
        c.entrypoints
            .iter_mut()
            .map(|e| &mut e.evidence)
            .for_each(&mut *f);
        c.evidence.iter_mut().for_each(&mut *f);
    }
    for c in &mut model.components {
        c.evidence.iter_mut().for_each(&mut *f);
    }
    for e in &mut model.entities {
        e.fields
            .iter_mut()
            .filter_map(|x| x.evidence.as_mut())
            .for_each(&mut *f);
        e.evidence.iter_mut().for_each(&mut *f);
    }
    for r in &mut model.relations {
        r.evidence.iter_mut().for_each(&mut *f);
    }
    for env in &mut model.environments {
        for d in &mut env.deployments {
            d.evidence.iter_mut().for_each(&mut *f);
        }
        env.evidence.iter_mut().for_each(&mut *f);
    }
    for p in &mut model.pipelines {
        p.triggers
            .iter_mut()
            .map(|t| &mut t.evidence)
            .for_each(&mut *f);
        for j in &mut p.jobs {
            j.evidence.iter_mut().for_each(&mut *f);
        }
        p.evidence.iter_mut().for_each(&mut *f);
    }
    for fl in &mut model.flows {
        for s in &mut fl.steps {
            s.evidence.iter_mut().for_each(&mut *f);
        }
        for b in &mut fl.branches {
            for s in &mut b.steps {
                s.evidence.iter_mut().for_each(&mut *f);
            }
            b.evidence.iter_mut().for_each(&mut *f);
        }
    }
    for k in &mut model.config {
        k.evidence.iter_mut().for_each(&mut *f);
    }
    for n in &mut model.notes {
        n.evidence.iter_mut().for_each(&mut *f);
    }
}

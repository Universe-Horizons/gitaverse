//! The last budget: at most `max_elements` elements of each kind, the first in id order. What
//! refers to a dropped element loses the reference, or goes with it (a relation or a flow), so
//! the model still validates; one [`Cut`] per kind that was cut says how many were left out.

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_arch_model::{ArchModel, ConfigKey, Cut, ElementId};

/// The limit of the cuts this module records.
pub(crate) const LIMIT_ELEMENTS: &str = "elements per kind";

/// Keeps the first `max` of `items` (already in id order) and records the ids of the rest.
fn keep<T>(
    items: &mut Vec<T>,
    max: usize,
    id: impl Fn(&T) -> ElementId,
    dropped: &mut BTreeSet<ElementId>,
) -> usize {
    if items.len() <= max {
        return 0;
    }
    let rest = items.split_off(max);
    let n = rest.len();
    dropped.extend(rest.iter().map(id));
    n
}

fn cut(kind: &str, left_out: usize, max: usize) -> Cut {
    Cut {
        limit: Arc::from(LIMIT_ELEMENTS),
        detail: Arc::from(format!(
            "{kind}: {max} is the limit ({left_out} {} left out)",
            if left_out == 1 { "was" } else { "were" }
        )),
    }
}

/// Applies the limit to a canonical `model`; returns the cuts it made.
pub(crate) fn limit(model: &mut ArchModel, max: usize) -> Vec<Cut> {
    let mut dropped: BTreeSet<ElementId> = BTreeSet::new();
    let mut cuts = Vec::new();
    let record = |kind: &str, n: usize, cuts: &mut Vec<Cut>| {
        if n > 0 {
            cuts.push(cut(kind, n, max));
        }
    };

    let n = keep(&mut model.actors, max, |a| a.id.clone(), &mut dropped);
    record("actors", n, &mut cuts);
    let n = keep(&mut model.externals, max, |e| e.id.clone(), &mut dropped);
    record("external systems", n, &mut cuts);
    let n = keep(&mut model.containers, max, |c| c.id.clone(), &mut dropped);
    record("containers", n, &mut cuts);
    let n = keep(&mut model.components, max, |c| c.id.clone(), &mut dropped);
    record("components", n, &mut cuts);
    let n = keep(&mut model.entities, max, |e| e.id.clone(), &mut dropped);
    record("entities", n, &mut cuts);
    let n = keep(&mut model.environments, max, |e| e.id.clone(), &mut dropped);
    record("environments", n, &mut cuts);
    dropped.extend(
        model
            .pipelines
            .iter()
            .skip(max)
            .flat_map(|p| p.jobs.iter().map(|j| j.id.clone())),
    );
    let n = keep(&mut model.pipelines, max, |p| p.id.clone(), &mut dropped);
    record("pipelines", n, &mut cuts);
    // The jobs of dropped pipelines went with them; then the jobs of all pipelines, by id.
    let mut jobs: Vec<ElementId> = model
        .pipelines
        .iter()
        .flat_map(|p| p.jobs.iter().map(|j| j.id.clone()))
        .collect();
    jobs.sort();
    if jobs.len() > max {
        let rest: BTreeSet<ElementId> = jobs.split_off(max).into_iter().collect();
        record("jobs", rest.len(), &mut cuts);
        for p in &mut model.pipelines {
            p.jobs.retain(|j| !rest.contains(&j.id));
        }
        dropped.extend(rest);
    }
    let n = keep(&mut model.flows, max, |f| f.id.clone(), &mut dropped);
    record("flows", n, &mut cuts);
    let n = keep(&mut model.config, max, ConfigKey::id, &mut dropped);
    record("config names", n, &mut cuts);

    // Relations to dropped elements go; then the relations themselves are limited.
    model
        .relations
        .retain(|r| !dropped.contains(&r.from) && !dropped.contains(&r.to));
    let n = keep(&mut model.relations, max, |r| r.id.clone(), &mut dropped);
    record("relations", n, &mut cuts);

    if dropped.is_empty() {
        return cuts;
    }
    let gone = |id: &ElementId| dropped.contains(id);
    for c in &mut model.components {
        c.containers.retain(|id| !gone(id));
    }
    for e in &mut model.entities {
        if e.store.as_ref().is_some_and(gone) {
            e.store = None;
        }
        for f in &mut e.fields {
            if f.references.as_ref().is_some_and(|r| gone(&r.entity)) {
                f.references = None;
            }
        }
    }
    for env in &mut model.environments {
        env.deployments.retain(|d| !gone(&d.element));
    }
    for p in &mut model.pipelines {
        for j in &mut p.jobs {
            j.needs.retain(|id| !gone(id));
            if j.environment.as_ref().is_some_and(gone) {
                j.environment = None;
            }
        }
    }
    model.flows.retain(|f| {
        !f.participants.iter().any(gone)
            && !f
                .steps
                .iter()
                .chain(f.branches.iter().flat_map(|b| b.steps.iter()))
                .any(|s| gone(&s.from) || gone(&s.to))
    });
    for k in &mut model.config {
        k.used_by.retain(|id| !gone(id));
        k.hints.retain(|id| !gone(id));
    }
    for n in &mut model.notes {
        n.about.retain(|id| !gone(id));
    }
    cuts
}

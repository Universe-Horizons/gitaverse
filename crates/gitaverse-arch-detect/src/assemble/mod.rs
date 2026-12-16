//! Assembly: the detectors' facts into a canonical, validated model with stable ids
//! (design.md §6.5, rules 1 to 11). Ids are built only through the constructors of
//! `gitaverse_arch_model::ids`; every map is ordered, so the same facts in any order give the
//! same model.

mod containers;
mod delivery;
mod limit;
mod links;
mod places;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_arch_model::{
    Actor, ArchModel, Component, Confidence, ConfigKey, Container, Coverage, Deployment, Ecosystem,
    ElementId, Entity, Environment, Evidence, External, Facts, Flow, Note, NoteKind, PackageFact,
    Pipeline, Relation, RelationKind, System, canonicalize, validate,
};
use gitaverse_kernel::Result;

use crate::{DETECTORS_VERSION, DiscoverOptions};

/// The note of a container that no environment places.
pub(crate) const NOTE_WHERE_IT_RUNS: &str = "Where this runs is not stated in this repository";

/// The note of an external system known only through configuration names.
pub(crate) const NOTE_ONLY_CONFIG: &str = "Only a configuration name suggests this";

/// The note of an external system that infrastructure code of the repository declares.
pub(crate) const NOTE_MANAGED: &str =
    "A managed service declared in this repository's infrastructure code";

/// Everything assembly builds, by id, before it becomes a model.
#[derive(Debug, Default)]
pub(crate) struct Builder {
    pub(crate) system: System,
    pub(crate) actors: BTreeMap<ElementId, Actor>,
    pub(crate) externals: BTreeMap<ElementId, External>,
    pub(crate) containers: BTreeMap<ElementId, Container>,
    pub(crate) components: BTreeMap<ElementId, Component>,
    pub(crate) layers: Vec<Arc<str>>,
    pub(crate) entities: BTreeMap<ElementId, Entity>,
    pub(crate) relations: BTreeMap<ElementId, Relation>,
    /// The labels of each relation, joined at the end.
    pub(crate) labels: BTreeMap<ElementId, BTreeSet<Arc<str>>>,
    pub(crate) environments: BTreeMap<ElementId, Environment>,
    /// The deployments, by environment and element.
    pub(crate) deployments: BTreeMap<(ElementId, ElementId), Deployment>,
    pub(crate) pipelines: BTreeMap<ElementId, Pipeline>,
    pub(crate) flows: BTreeMap<ElementId, Flow>,
    pub(crate) config: BTreeMap<Arc<str>, ConfigKey>,
    pub(crate) notes: Vec<Note>,
    /// Elements whose confidence is set, not taken from their evidence.
    pub(crate) fixed_confidence: BTreeMap<ElementId, Confidence>,
    /// The evidence each relation holds only because it was lifted from a package to a program
    /// built from it (rule 3): it counts as `Heuristic` at best for that relation.
    pub(crate) lifted: BTreeMap<ElementId, BTreeSet<Evidence>>,
    /// Where things are: the roots of containers and components.
    pub(crate) places: places::Places,
}

pub(crate) fn assemble(facts: Facts, options: &DiscoverOptions) -> Result<ArchModel> {
    let facts = sorted(facts);
    let mut b = Builder::default();

    // Rule 1, containers; rule 2, components and layers.
    containers::containers(&mut b, &facts);
    containers::components(&mut b, &facts, options);
    // Rule 3, external systems; entry points; rule 8, data; rule 4, config names.
    links::uses(&mut b, &facts);
    links::entrypoints(&mut b, &facts);
    links::entities(&mut b, &facts);
    links::config(&mut b, &facts);
    // Rules 5 to 7 and 9: environments, pipelines, actors and the deploy flows.
    delivery::hosting(&mut b, &facts);
    delivery::pipelines(&mut b, &facts);
    delivery::actors(&mut b, &facts);
    delivery::deploy_flows(&mut b);
    containers::depends_on(&mut b, &facts);
    containers::where_it_runs(&mut b);

    b.system = system(&facts, options);
    let mut model = b.finish();
    model.notes.extend(facts.notes);
    model.coverage = Coverage {
        detectors: facts.detectors,
        files_listed: 0,
        files_read: 0,
        bytes_read: 0,
        cuts: facts.cuts.into_iter().chain(options.cuts.clone()).collect(),
        not_found: facts.not_found,
    };
    model.detectors = DETECTORS_VERSION;
    canonicalize(&mut model);

    // The last budget: elements per kind.
    let cuts = limit::limit(&mut model, options.max_elements);
    if !cuts.is_empty() {
        model.coverage.cuts.extend(cuts);
        canonicalize(&mut model);
    }

    let checked = validate(&model);
    debug_assert!(
        checked.is_ok(),
        "assemble built an invalid model: {checked:?}"
    );
    checked?;
    Ok(model)
}

/// The system: named after the root package, else the caller's name, else "system".
fn system(facts: &Facts, options: &DiscoverOptions) -> System {
    let root = facts.packages.iter().find(|p| p.root.is_empty());
    let name = root
        .map(|p| Arc::from(package_name(p)))
        .or_else(|| options.root_name.as_deref().map(Arc::from))
        .unwrap_or_else(|| Arc::from("system"));
    // A name cut from a path keeps the path as the system's description.
    let description = root
        .filter(|p| package_name(p) != &*p.name)
        .and_then(|p| path_words(p.ecosystem).map(|w| Arc::from(format!("{w} {}", p.name))));
    System {
        id: ElementId::system(),
        name,
        description,
        evidence: root.map(|p| vec![p.evidence.clone()]).unwrap_or_default(),
    }
}

/// `facts` with every list sorted and without exact duplicates, so that the order the detectors
/// found things in never shows.
fn sorted(mut facts: Facts) -> Facts {
    fn set<T: Ord>(v: &mut Vec<T>) {
        v.sort();
        v.dedup();
    }
    set(&mut facts.packages);
    set(&mut facts.deployables);
    set(&mut facts.services);
    set(&mut facts.images);
    set(&mut facts.processes);
    set(&mut facts.hosting);
    set(&mut facts.pipelines);
    set(&mut facts.env_names);
    set(&mut facts.uses);
    set(&mut facts.entrypoints);
    set(&mut facts.entities);
    set(&mut facts.notes);
    set(&mut facts.cuts);
    set(&mut facts.detectors);
    set(&mut facts.not_found);
    facts
}

/// The best confidence of `evidence` (`Guess` when there is none).
pub(crate) fn best(evidence: &[Evidence]) -> Confidence {
    evidence
        .iter()
        .map(|e| e.confidence)
        .min()
        .unwrap_or(Confidence::Guess)
}

/// The best confidence of `evidence`, where the records of `lifted` count as `Heuristic` at best
/// (`Exact` gives `Heuristic`, `Guess` stays `Guess`); `Guess` when there is none.
pub(crate) fn best_with_lifted(
    evidence: &[Evidence],
    lifted: Option<&BTreeSet<Evidence>>,
) -> Confidence {
    evidence
        .iter()
        .map(|e| {
            if lifted.is_some_and(|l| l.contains(e)) {
                e.confidence.max(Confidence::Heuristic)
            } else {
                e.confidence
            }
        })
        .min()
        .unwrap_or(Confidence::Guess)
}

/// The name a part shows for a package: a Go module by the last segment of its path, without
/// a major-version suffix (`github.com/shop/api/v2` is `api`); any other package by its name.
/// Go is the one ecosystem whose package names are paths.
pub(crate) fn package_name(p: &PackageFact) -> &str {
    if p.ecosystem != Ecosystem::Go {
        return &p.name;
    }
    let path = p.name.trim_end_matches('/');
    let path = match path.rsplit_once('/') {
        Some((base, last))
            if last.len() > 1
                && last.starts_with('v')
                && last.bytes().skip(1).all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => path,
    };
    match path.rsplit('/').next() {
        Some(last) if !last.is_empty() => last,
        _ => &p.name,
    }
}

/// The words before a package's full path where a shorter name stands for it.
const fn path_words(ecosystem: Ecosystem) -> Option<&'static str> {
    match ecosystem {
        Ecosystem::Go => Some("Go module"),
        _ => None,
    }
}

/// `name` without its npm scope: `@shop/api` is `api`.
pub(crate) fn unscoped(name: &str) -> &str {
    match name.strip_prefix('@').and_then(|n| n.split_once('/')) {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => name,
    }
}

/// The directory of a repository-relative file path (`""` for the root).
pub(crate) fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The last segment of a directory (`""` for the root).
pub(crate) fn last_segment(dir: &str) -> &str {
    dir.rsplit('/').next().unwrap_or(dir)
}

/// "1 file" or "2 files".
pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

/// A note.
pub(crate) fn note(
    kind: NoteKind,
    text: String,
    about: Vec<ElementId>,
    evidence: Vec<Evidence>,
) -> Note {
    Note {
        kind,
        text: Arc::from(text),
        about,
        evidence,
    }
}

impl Builder {
    /// Adds a relation, or merges `evidence` and `label` into the one with the same id.
    #[expect(
        clippy::too_many_arguments,
        reason = "a relation's fields; a struct would only repeat them"
    )]
    pub(crate) fn relate(
        &mut self,
        from: &ElementId,
        to: &ElementId,
        kind: RelationKind,
        discriminator: Option<&str>,
        label: &str,
        cardinality: Option<&str>,
        evidence: Evidence,
    ) -> ElementId {
        let id = ElementId::relation(from, to, kind, discriminator);
        let r = self
            .relations
            .entry(id.clone())
            .or_insert_with(|| Relation {
                id: id.clone(),
                from: from.clone(),
                to: to.clone(),
                kind,
                label: Arc::from(""),
                protocol: None,
                cardinality: cardinality.map(Arc::from),
                evidence: Vec::new(),
                confidence: Confidence::Guess,
            });
        r.evidence.push(evidence);
        self.labels
            .entry(id.clone())
            .or_default()
            .insert(Arc::from(label));
        id
    }

    /// Adds `env`, or merges `evidence` into it.
    pub(crate) fn environment(&mut self, name: &str, evidence: Evidence) -> ElementId {
        let name = env_name(name);
        let id = ElementId::environment(&name);
        let env = self
            .environments
            .entry(id.clone())
            .or_insert_with(|| Environment {
                id: id.clone(),
                name: Arc::from(name.as_str()),
                kind: env_kind(&name),
                deployments: Vec::new(),
                config: Vec::new(),
                evidence: Vec::new(),
                confidence: Confidence::Exact,
                note: None,
            });
        env.evidence.push(evidence);
        id
    }

    /// Places `element` in the environment `env`: one deployment per pair, whose platform,
    /// region and detail are the first stated.
    pub(crate) fn deploy(&mut self, env: &ElementId, element: &ElementId, d: Deployment) {
        let entry = self
            .deployments
            .entry((env.clone(), element.clone()))
            .or_insert_with(|| Deployment {
                element: element.clone(),
                platform: None,
                region: None,
                detail: None,
                evidence: Vec::new(),
                confidence: d.confidence,
            });
        entry.platform = entry.platform.take().or(d.platform);
        entry.region = entry.region.take().or(d.region);
        entry.detail = entry.detail.take().or(d.detail);
        entry.confidence = entry.confidence.min(d.confidence);
        entry.evidence.extend(d.evidence);
    }

    /// The model, with every confidence taken from its evidence unless it was set.
    fn finish(mut self) -> ArchModel {
        for (id, labels) in std::mem::take(&mut self.labels) {
            if let Some(r) = self.relations.get_mut(&id) {
                let text: Vec<&str> = labels.iter().map(AsRef::as_ref).collect();
                r.label = Arc::from(text.join(", "));
            }
        }
        let fixed = std::mem::take(&mut self.fixed_confidence);
        let pick = |id: &ElementId, evidence: &[Evidence]| {
            fixed.get(id).copied().unwrap_or_else(|| best(evidence))
        };
        for e in self.externals.values_mut() {
            e.confidence = pick(&e.id, &e.evidence);
        }
        for c in self.containers.values_mut() {
            c.confidence = pick(&c.id, &c.evidence);
        }
        for c in self.components.values_mut() {
            c.confidence = pick(&c.id, &c.evidence);
        }
        for e in self.entities.values_mut() {
            e.confidence = pick(&e.id, &e.evidence);
        }
        let lifted = std::mem::take(&mut self.lifted);
        for r in self.relations.values_mut() {
            r.confidence = fixed
                .get(&r.id)
                .copied()
                .unwrap_or_else(|| best_with_lifted(&r.evidence, lifted.get(&r.id)));
        }
        for e in self.environments.values_mut() {
            e.confidence = pick(&e.id, &e.evidence);
        }
        for ((env, _), d) in std::mem::take(&mut self.deployments) {
            if let Some(e) = self.environments.get_mut(&env) {
                e.deployments.push(d);
            }
        }
        ArchModel {
            detectors: DETECTORS_VERSION,
            system: self.system,
            actors: self.actors.into_values().collect(),
            externals: self.externals.into_values().collect(),
            containers: self.containers.into_values().collect(),
            components: self.components.into_values().collect(),
            layers: self.layers,
            entities: self.entities.into_values().collect(),
            relations: self.relations.into_values().collect(),
            environments: self.environments.into_values().collect(),
            pipelines: self.pipelines.into_values().collect(),
            flows: self.flows.into_values().collect(),
            config: self.config.into_values().collect(),
            notes: self.notes,
            coverage: Coverage::default(),
        }
    }
}

/// An environment's name as the model writes it: lower case, `prod` is `production` and `stage`
/// is `staging`.
pub(crate) fn env_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    match lower.as_str() {
        "prod" => "production".to_owned(),
        "stage" => "staging".to_owned(),
        _ => lower,
    }
}

/// The kind of an environment, from its name.
fn env_kind(name: &str) -> gitaverse_arch_model::EnvKind {
    use gitaverse_arch_model::EnvKind;
    match name {
        "local" | "dev" | "development" => EnvKind::Local,
        "test" | "testing" | "ci" => EnvKind::Test,
        "preview" | "review" => EnvKind::Preview,
        "staging" | "qa" | "uat" => EnvKind::Staging,
        "production" | "live" => EnvKind::Production,
        _ => EnvKind::Other,
    }
}

#[cfg(test)]
#[path = "../assemble_tests.rs"]
mod tests;

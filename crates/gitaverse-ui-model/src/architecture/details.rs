//! Details (ui-spec.md section 7): the selected part or link, its attributes, its evidence, its
//! relations in both directions and its notes; and the Flows tab of this wave (section 10): the
//! deploy flows as numbered steps and the entry points in their groups.

use std::collections::BTreeSet;

use super::texts::{
    category_words, confidence_text, element_kind_line, element_name, element_path,
    entity_source_words, env_words, evidence_confidence, job_words, pipeline_system_words,
    relation_name, relation_text, relation_verb, tone_and_icon, trigger_words,
};
use super::{
    ArchModel, Confidence, ElementId, ElementKind, EntrypointKind, Evidence, ExternalCategory,
    FlowKind, LineSpan, ModelDiff, Status, Tone,
};

/// The head of Details.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DetailHeader {
    /// The chip's tone.
    pub tone: Tone,
    /// The chip's icon.
    pub icon: &'static str,
    /// The name.
    pub name: String,
    /// The kind and the technology.
    pub kind_line: String,
    /// The path, when it has one.
    pub path: Option<String>,
    /// How sure discovery is.
    pub confidence: Confidence,
    /// The confidence sentence; `None` for exact.
    pub confidence_text: Option<&'static str>,
    /// Its status against the baseline: new, changed or removed (`None` without a baseline and
    /// when unchanged).
    pub status: Option<Status>,
}

/// An attribute of the selected element.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DetailAttr {
    /// Its label ("Image", "Config").
    pub label: &'static str,
    /// Its value.
    pub value: String,
    /// The elements it names (a config name selects it in the outline).
    pub refs: Vec<ElementId>,
}

/// An evidence row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DetailEvidence {
    /// Its index in the element's evidence (the key of its excerpt).
    pub index: usize,
    /// The file.
    pub path: String,
    /// The lines, when it has a place in the file.
    pub lines: Option<LineSpan>,
    /// "docker-compose.yml:14-22" (the accessible name and Copy use it whole).
    pub place: String,
    /// The folders of the place with their last slash ("services/api/"); empty at the root.
    pub place_dir: String,
    /// The file name with its lines ("Cargo.toml:20-22"), which the view never shortens.
    pub place_file: String,
    /// What matched.
    pub matched: String,
    /// The detector's confidence.
    pub confidence: Confidence,
    /// Its word: "exact", "heuristic", "guess".
    pub confidence_word: &'static str,
}

/// A relation of the selected part, from either end.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DetailRelation {
    /// The relation (a click on its label selects it).
    pub id: ElementId,
    /// It leaves the selected part (→); else it arrives (←).
    pub outgoing: bool,
    /// The part at the other end.
    pub other: ElementId,
    /// Its name.
    pub other_name: String,
    /// Its chip's tone.
    pub other_tone: Tone,
    /// Its chip's icon.
    pub other_icon: &'static str,
    /// "consumes · queue emails".
    pub text: String,
    /// Its accessible name ("api publishes to redis, queue emails", and with a baseline its
    /// status sentence: "…, new since 7 days ago").
    pub name: String,
    /// Its status against the baseline: new, changed or removed.
    pub status: Option<Status>,
}

/// The "Changes" section of Details: how the selected element differs from the baseline.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DetailChanges {
    /// Its heading ("Changes since 7 days ago").
    pub heading: String,
    /// Its lines: "New: not present in a1b2c3d (9 Nov 2026).", "Removed: last present in …",
    /// "Image: postgres:15 → postgres:16", "Moved: it was at services/old."
    pub lines: Vec<String>,
}

/// Details of an element or a relation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Details {
    /// What is shown.
    pub id: ElementId,
    /// The head.
    pub header: DetailHeader,
    /// The attributes its kind has.
    pub attributes: Vec<DetailAttr>,
    /// What proves it.
    pub evidence: Vec<DetailEvidence>,
    /// Its relations, outgoing first.
    pub relations: Vec<DetailRelation>,
    /// The sentences about it.
    pub notes: Vec<String>,
    /// Its age when it is fairly new ("Fairly new: added 3 days ago, in 9f1c2ab.", "This link
    /// was added 3 days ago.", "Not committed yet.").
    pub age: Option<String>,
    /// How it differs from the baseline, when one is compared and it has a status.
    pub changes: Option<DetailChanges>,
    /// A note above its evidence ("Read from the baseline commit." for a removed part).
    pub evidence_note: Option<&'static str>,
}

/// "path:14-22", "path:2", or the path alone.
pub fn evidence_place(e: &Evidence) -> String {
    match e.lines {
        Some(LineSpan { start, lines }) if lines > 1 => {
            format!("{}:{start}-{}", e.path, start.saturating_add(lines - 1))
        }
        Some(LineSpan { start, .. }) => format!("{}:{start}", e.path),
        None => e.path.to_string(),
    }
}

/// A place split in two pieces: the folders with their last slash, and the file name with its
/// lines. The folders of a file at the root are empty.
pub fn evidence_place_parts(e: &Evidence) -> (String, String) {
    let place = evidence_place(e);
    let cut = e.path.rfind('/').map_or(0, |i| i + 1);
    let (dir, file) = place.split_at(cut);
    (dir.to_owned(), file.to_owned())
}

/// "path:line" for the clipboard: the first cited line, or the path alone.
pub fn evidence_copy_text(e: &Evidence) -> String {
    match e.lines {
        Some(l) => format!("{}:{}", e.path, l.start),
        None => e.path.to_string(),
    }
}

/// The evidence of the element `id` (a flow's: that of its steps and branches, once each).
pub fn evidence_of(model: &ArchModel, id: &ElementId) -> Vec<Evidence> {
    let found: Option<Vec<Evidence>> = match id.kind() {
        ElementKind::System => Some(model.system.evidence.clone()),
        ElementKind::Actor => model
            .actors
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::External => model
            .externals
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Container => model
            .containers
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Component => model
            .components
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Entity => model
            .entities
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Relation => model
            .relations
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Environment => model
            .environments
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Pipeline => model
            .pipelines
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Job => model
            .pipelines
            .iter()
            .flat_map(|p| &p.jobs)
            .find(|a| &a.id == id)
            .map(|a| a.evidence.clone()),
        ElementKind::Flow => model.flows.iter().find(|f| &f.id == id).map(|f| {
            let mut seen = BTreeSet::new();
            f.steps
                .iter()
                .chain(f.branches.iter().flat_map(|b| &b.steps))
                .flat_map(|s| s.evidence.iter())
                .chain(f.branches.iter().flat_map(|b| &b.evidence))
                .filter(|e| seen.insert((*e).clone()))
                .cloned()
                .collect()
        }),
        ElementKind::ConfigKey => model
            .config
            .iter()
            .find(|k| &k.id() == id)
            .map(|k| k.evidence.clone()),
    };
    found.unwrap_or_default()
}

/// Whether `model` holds the element `id`.
pub(crate) fn holds(model: &ArchModel, id: &ElementId) -> bool {
    match id.kind() {
        ElementKind::System => model.system.id == *id,
        ElementKind::Actor => model.actors.iter().any(|a| &a.id == id),
        ElementKind::External => model.externals.iter().any(|a| &a.id == id),
        ElementKind::Container => model.containers.iter().any(|a| &a.id == id),
        ElementKind::Component => model.components.iter().any(|a| &a.id == id),
        ElementKind::Entity => model.entities.iter().any(|a| &a.id == id),
        ElementKind::Relation => model.relations.iter().any(|a| &a.id == id),
        ElementKind::Environment => model.environments.iter().any(|a| &a.id == id),
        ElementKind::Pipeline => model.pipelines.iter().any(|a| &a.id == id),
        ElementKind::Job => model
            .pipelines
            .iter()
            .flat_map(|p| &p.jobs)
            .any(|a| &a.id == id),
        ElementKind::Flow => model.flows.iter().any(|a| &a.id == id),
        ElementKind::ConfigKey => model.config.iter().any(|k| &k.id() == id),
    }
}

/// The evidence rows of `evidence`, in order: each with its index (the key of its excerpt), its
/// place and what matched.
pub(crate) fn evidence_rows(evidence: &[Evidence]) -> Vec<DetailEvidence> {
    evidence
        .iter()
        .enumerate()
        .map(|(index, e)| {
            let (place_dir, place_file) = evidence_place_parts(e);
            DetailEvidence {
                index,
                path: e.path.to_string(),
                lines: e.lines,
                place: evidence_place(e),
                place_dir,
                place_file,
                matched: e.matched.to_string(),
                confidence: e.confidence,
                confidence_word: evidence_confidence(e.confidence),
            }
        })
        .collect()
}

/// Details of the element or relation `id` of `model`; `None` when the model does not hold it.
pub fn details(model: &ArchModel, diff: Option<&ModelDiff>, id: &ElementId) -> Option<Details> {
    if !holds(model, id) {
        return None;
    }
    let (tone, icon) = tone_and_icon(model, id);
    let confidence = super::texts::element_confidence(model, id);
    let header = DetailHeader {
        tone,
        icon,
        name: element_name(model, id),
        kind_line: element_kind_line(model, id),
        path: element_path(model, id),
        confidence,
        confidence_text: confidence_text(confidence),
        status: super::shown_status(diff, id),
    };
    let evidence = evidence_rows(&evidence_of(model, id));
    let mut relations: Vec<DetailRelation> = Vec::new();
    if id.kind() != ElementKind::Relation {
        for outgoing in [true, false] {
            let mut rows: Vec<DetailRelation> = model
                .relations
                .iter()
                .filter(|r| if outgoing { &r.from == id } else { &r.to == id })
                .filter(|r| r.from != r.to)
                .map(|r| {
                    let other = if outgoing { &r.to } else { &r.from };
                    let (other_tone, other_icon) = tone_and_icon(model, other);
                    DetailRelation {
                        id: r.id.clone(),
                        outgoing,
                        other: other.clone(),
                        other_name: element_name(model, other),
                        other_tone,
                        other_icon,
                        text: relation_text(r.kind, &r.label),
                        name: relation_name(
                            &element_name(model, &r.from),
                            r.kind,
                            &element_name(model, &r.to),
                            &r.label,
                        ),
                        status: super::shown_status(diff, &r.id),
                    }
                })
                .collect();
            rows.sort_by(|a, b| a.other_name.cmp(&b.other_name).then(a.id.cmp(&b.id)));
            relations.extend(rows);
        }
    }
    Some(Details {
        id: id.clone(),
        header,
        attributes: attributes(model, id),
        evidence,
        relations,
        notes: notes_of(model, id),
        age: None,
        changes: None,
        evidence_note: None,
    })
}

/// The sentences about the element `id`: its own note, then the model's notes about it.
fn notes_of(model: &ArchModel, id: &ElementId) -> Vec<String> {
    let own = match id.kind() {
        ElementKind::Actor => model
            .actors
            .iter()
            .find(|a| &a.id == id)
            .and_then(|a| a.note.clone()),
        ElementKind::External => model
            .externals
            .iter()
            .find(|a| &a.id == id)
            .and_then(|a| a.note.clone()),
        ElementKind::Container => model
            .containers
            .iter()
            .find(|a| &a.id == id)
            .and_then(|a| a.note.clone()),
        ElementKind::Environment => model
            .environments
            .iter()
            .find(|a| &a.id == id)
            .and_then(|a| a.note.clone()),
        ElementKind::Pipeline => model
            .pipelines
            .iter()
            .find(|a| &a.id == id)
            .and_then(|a| a.note.clone()),
        ElementKind::Flow => model
            .flows
            .iter()
            .find(|a| &a.id == id)
            .and_then(|a| a.note.clone()),
        _ => None,
    };
    own.into_iter()
        .map(|n| n.to_string())
        .chain(
            model
                .notes
                .iter()
                .filter(|n| n.about.contains(id))
                .map(|n| n.text.to_string()),
        )
        .collect()
}

fn attr(label: &'static str, value: impl Into<String>) -> Option<DetailAttr> {
    let value = value.into();
    (!value.trim().is_empty()).then(|| DetailAttr {
        label,
        value,
        refs: Vec::new(),
    })
}

fn names_attr(model: &ArchModel, label: &'static str, ids: &[ElementId]) -> Option<DetailAttr> {
    let names: Vec<String> = ids.iter().map(|i| element_name(model, i)).collect();
    attr(label, names.join(", ")).map(|mut a| {
        a.refs = ids.to_vec();
        a
    })
}

/// The attributes the kind of the element `id` has.
fn attributes(model: &ArchModel, id: &ElementId) -> Vec<DetailAttr> {
    let join = |items: &[std::sync::Arc<str>]| {
        items
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>()
            .join(", ")
    };
    let mut out: Vec<Option<DetailAttr>> = Vec::new();
    match id.kind() {
        ElementKind::System => {
            out.push(attr(
                "Description",
                model.system.description.as_deref().unwrap_or(""),
            ));
            let services: Vec<ElementId> = model
                .containers
                .iter()
                .filter(|c| !c.kind.is_data_store())
                .map(|c| c.id.clone())
                .collect();
            out.push(names_attr(model, "Services", &services));
        }
        ElementKind::Actor => {
            if let Some(a) = model.actors.iter().find(|a| &a.id == id) {
                out.push(attr("Role", a.kind.role()));
            }
        }
        ElementKind::External => {
            if let Some(e) = model.externals.iter().find(|e| &e.id == id) {
                out.push(attr("Category", category_words(e.category)));
                out.push(attr("Product", e.product.as_deref().unwrap_or("")));
                let users: BTreeSet<ElementId> = model
                    .relations
                    .iter()
                    .filter(|r| &r.to == id && &r.from != id)
                    .map(|r| r.from.clone())
                    .collect();
                out.push(names_attr(
                    model,
                    "Used by",
                    &users.into_iter().collect::<Vec<_>>(),
                ));
            }
        }
        ElementKind::Container => {
            if let Some(c) = model.containers.iter().find(|c| &c.id == id) {
                out.push(attr("Image", c.image.as_deref().unwrap_or("")));
                out.push(attr("Technology", join(&c.technology)));
                out.push(attr(
                    "Ports",
                    c.ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
                out.push(attr("Command", c.command.as_deref().unwrap_or("")));
                out.push(attr("Product", c.product.as_deref().unwrap_or("")));
                let config: Vec<ElementId> =
                    c.config.iter().map(|n| ElementId::config_key(n)).collect();
                out.push(attr("Config", join(&c.config)).map(|mut a| {
                    a.refs = config;
                    a
                }));
                let entries: Vec<String> = c
                    .entrypoints
                    .iter()
                    .map(|e| match &e.method {
                        Some(m) => format!("{m} {}", e.path),
                        None => e.path.to_string(),
                    })
                    .collect();
                out.push(attr("Entry points", entries.join(", ")));
                let runs: Vec<String> = model
                    .environments
                    .iter()
                    .filter_map(|env| {
                        env.deployments.iter().find(|d| &d.element == id).map(|d| {
                            match &d.platform {
                                Some(p) => format!("{} ({p})", env.name),
                                None => env.name.to_string(),
                            }
                        })
                    })
                    .collect();
                out.push(attr("Runs in", runs.join(", ")));
            }
        }
        ElementKind::Component => {
            if let Some(c) = model.components.iter().find(|c| &c.id == id) {
                out.push(attr("Layer", c.layer.as_deref().unwrap_or("Other")));
                out.push(attr("Technology", join(&c.technology)));
                out.push(names_attr(model, "Part of", &c.containers));
            }
        }
        ElementKind::Entity => {
            if let Some(e) = model.entities.iter().find(|e| &e.id == id) {
                out.push(attr("Source", entity_source_words(e.source)));
                if let Some(store) = &e.store {
                    out.push(names_attr(model, "Stored in", std::slice::from_ref(store)));
                }
                let fields: Vec<String> = e
                    .fields
                    .iter()
                    .map(|f| {
                        let mut keys = Vec::new();
                        if f.primary {
                            keys.push("PK");
                        }
                        if f.references.is_some() {
                            keys.push("FK");
                        }
                        if f.unique && !f.primary {
                            keys.push("UK");
                        }
                        if keys.is_empty() {
                            format!("{} {}", f.name, f.ty)
                        } else {
                            format!("{} {} {}", f.name, f.ty, keys.join(" "))
                        }
                    })
                    .collect();
                out.push(attr("Fields", fields.join(", ")));
            }
        }
        ElementKind::Environment => {
            if let Some(env) = model.environments.iter().find(|e| &e.id == id) {
                out.push(attr("Kind", env_words(env.kind)));
                let runs: Vec<String> = env
                    .deployments
                    .iter()
                    .map(|d| {
                        let place: Vec<&str> = d
                            .platform
                            .iter()
                            .chain(d.region.iter())
                            .map(AsRef::as_ref)
                            .collect();
                        let name = element_name(model, &d.element);
                        if place.is_empty() {
                            name
                        } else {
                            format!("{name} on {}", place.join(" · "))
                        }
                    })
                    .collect();
                out.push(attr("Runs", runs.join(", ")).map(|mut a| {
                    a.refs = env.deployments.iter().map(|d| d.element.clone()).collect();
                    a
                }));
                let config: Vec<ElementId> = env
                    .config
                    .iter()
                    .map(|n| ElementId::config_key(n))
                    .collect();
                out.push(attr("Config", join(&env.config)).map(|mut a| {
                    a.refs = config;
                    a
                }));
            }
        }
        ElementKind::Pipeline => {
            if let Some(p) = model.pipelines.iter().find(|p| &p.id == id) {
                out.push(attr("System", pipeline_system_words(p.system)));
                out.push(attr("File", p.path.to_string()));
                let triggers: Vec<String> = p.triggers.iter().map(trigger_words).collect();
                out.push(attr("Starts on", triggers.join(", ")));
                let jobs: Vec<ElementId> = p.jobs.iter().map(|j| j.id.clone()).collect();
                out.push(names_attr(model, "Jobs", &jobs));
            }
        }
        ElementKind::Job => {
            if let Some(j) = model
                .pipelines
                .iter()
                .flat_map(|p| &p.jobs)
                .find(|j| &j.id == id)
            {
                out.push(attr("Kind", job_words(j.kind)));
                out.push(names_attr(model, "Needs", &j.needs));
                if let Some(env) = &j.environment {
                    out.push(names_attr(model, "Deploys to", std::slice::from_ref(env)));
                }
                out.push(attr(
                    "Waits for",
                    match j.gate {
                        Some(super::Gate::ManualTrigger) => "a manual start",
                        Some(super::Gate::EnvironmentApproval) => {
                            "the environment's approval rules, kept by the hosting service"
                        }
                        Some(super::Gate::Condition) => "a condition",
                        None => "",
                    },
                ));
                out.push(attr("Publishes", join(&j.artifacts)));
                out.push(attr("Steps", join(&j.steps)));
            }
        }
        ElementKind::Flow => {
            if let Some(f) = model.flows.iter().find(|f| &f.id == id) {
                out.push(attr(
                    "Steps",
                    super::texts::count(super::texts::to_u64(f.steps.len()), "step", "steps"),
                ));
                out.push(names_attr(model, "Parts", &f.participants));
            }
        }
        ElementKind::ConfigKey => {
            if let Some(k) = model.config.iter().find(|k| &k.id() == id) {
                if k.secret {
                    out.push(attr(
                        "Looks like",
                        "a secret's name (its value is never read or shown)",
                    ));
                }
                out.push(names_attr(model, "Used by", &k.used_by));
                out.push(names_attr(model, "Hints at", &k.hints));
            }
        }
        ElementKind::Relation => {
            if let Some(r) = model.relations.iter().find(|r| &r.id == id) {
                out.push(attr("Kind", relation_verb(r.kind)));
                out.push(names_attr(model, "From", std::slice::from_ref(&r.from)));
                out.push(names_attr(model, "To", std::slice::from_ref(&r.to)));
                out.push(attr("Label", r.label.to_string()));
                out.push(attr("Protocol", r.protocol.as_deref().unwrap_or("")));
                out.push(attr("Cardinality", r.cardinality.as_deref().unwrap_or("")));
            }
        }
    }
    out.into_iter().flatten().collect()
}

// ------------------------------------------------------------------ the Flows tab

/// A numbered step of a flow.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlowStepRow {
    /// Its number, from 1.
    pub number: usize,
    /// The sender.
    pub from: ElementId,
    /// The sender's name.
    pub from_name: String,
    /// The receiver.
    pub to: ElementId,
    /// The receiver's name.
    pub to_name: String,
    /// The message.
    pub text: String,
}

/// A deterministic flow as a title and numbered steps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlowRows {
    /// The flow.
    pub id: ElementId,
    /// Its title.
    pub title: String,
    /// Its steps, in order.
    pub steps: Vec<FlowStepRow>,
}

/// An entry point found.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryRow {
    /// The container it starts work in.
    pub container: ElementId,
    /// The container's name.
    pub container_name: String,
    /// "POST /webhooks/stripe", a queue's name, a schedule.
    pub text: String,
    /// Where it is ("services/api/src/routes.ts:12").
    pub place: String,
}

/// A group of entry points.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryGroup {
    /// "Sign-in and accounts", "Payments", "Webhooks", "Background jobs", "Scheduled", "Other".
    pub title: &'static str,
    /// Its entry points.
    pub rows: Vec<EntryRow>,
}

/// The Flows tab without Claude.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FlowsTab {
    /// The deploy flows, each as numbered steps.
    pub deploy: Vec<FlowRows>,
    /// The entry points, in their groups (empty groups left out).
    pub groups: Vec<EntryGroup>,
}

/// The entry-point groups, in order.
pub const ENTRY_GROUPS: [&str; 6] = [
    "Sign-in and accounts",
    "Payments",
    "Webhooks",
    "Background jobs",
    "Scheduled",
    "Other",
];

const AUTH_WORDS: [&str; 11] = [
    "login", "logout", "signin", "sign-in", "signup", "sign-up", "auth", "session", "account",
    "password", "register",
];
const PAYMENT_WORDS: [&str; 8] = [
    "pay",
    "checkout",
    "billing",
    "invoice",
    "charge",
    "subscription",
    "stripe",
    "refund",
];

/// The Flows tab of `model`: its deploy flows and its entry points, grouped by their kinds, the
/// vendors whose webhooks reach them and the words of their paths.
pub fn flows_tab(model: &ArchModel) -> FlowsTab {
    let deploy = model
        .flows
        .iter()
        .filter(|f| f.kind == FlowKind::Deploy)
        .map(|f| FlowRows {
            id: f.id.clone(),
            title: f.title.to_string(),
            steps: f
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| FlowStepRow {
                    number: i + 1,
                    from: s.from.clone(),
                    from_name: element_name(model, &s.from),
                    to: s.to.clone(),
                    to_name: element_name(model, &s.to),
                    text: s.message.to_string(),
                })
                .collect(),
        })
        .collect();
    let mut groups: Vec<EntryGroup> = ENTRY_GROUPS
        .iter()
        .map(|t| EntryGroup {
            title: t,
            rows: Vec::new(),
        })
        .collect();
    for c in &model.containers {
        for e in &c.entrypoints {
            let text = match &e.method {
                Some(m) => format!("{m} {}", e.path),
                None => e.path.to_string(),
            };
            let group = entry_group(model, &c.id, e);
            if let Some(g) = groups.iter_mut().find(|g| g.title == group) {
                g.rows.push(EntryRow {
                    container: c.id.clone(),
                    container_name: c.name.to_string(),
                    text,
                    place: evidence_place(&e.evidence),
                });
            }
        }
    }
    groups.retain(|g| !g.rows.is_empty());
    FlowsTab { deploy, groups }
}

/// The group of an entry point of the container `container`.
fn entry_group(model: &ArchModel, container: &ElementId, e: &super::Entrypoint) -> &'static str {
    match e.kind {
        EntrypointKind::Schedule => return "Scheduled",
        EntrypointKind::QueueConsumer => return "Background jobs",
        _ => {}
    }
    // A webhook from a vendor says what it is about.
    if e.kind == EntrypointKind::Webhook {
        let vendor = model
            .relations
            .iter()
            .filter(|r| &r.to == container && r.kind == super::RelationKind::Webhook)
            .filter(|r| r.label.contains(e.path.as_ref()))
            .find_map(|r| model.externals.iter().find(|x| x.id == r.from))
            .map(|x| x.category);
        match vendor {
            Some(ExternalCategory::Payments) => return "Payments",
            Some(ExternalCategory::Auth) => return "Sign-in and accounts",
            _ => {}
        }
    }
    let path = e.path.to_lowercase();
    let words: Vec<&str> = path
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .collect();
    let has = |list: &[&str]| {
        words
            .iter()
            .any(|w| list.iter().any(|l| w == l || w.starts_with(l)))
    };
    if has(&PAYMENT_WORDS) {
        return "Payments";
    }
    if has(&AUTH_WORDS) {
        return "Sign-in and accounts";
    }
    if e.kind == EntrypointKind::Webhook {
        return "Webhooks";
    }
    "Other"
}

#[cfg(test)]
#[path = "details_tests.rs"]
mod tests;

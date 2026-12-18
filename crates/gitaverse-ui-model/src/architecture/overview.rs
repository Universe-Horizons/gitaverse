//! The Overview tab (ui-spec.md section 4): the summary of the services, as a headline of counts
//! and cards of rows, each row with the chip of its kind, then the notes and the coverage.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::texts::{
    category_words, count, cuts_text, element_kind_line, element_name, element_path, grouped,
    to_u64, tone_and_icon, tone_icon, trigger_words,
};
use super::{ArchModel, Confidence, ElementId, ElementKind, ModelDiff, Status, Tone};

/// A count of the headline, with the tone it counts ([`Tone::Neutral`]: no chip).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HeadCount {
    /// The tone of the chip.
    pub tone: Tone,
    /// The chip's icon.
    pub icon: &'static str,
    /// "2 services".
    pub text: String,
}

/// A row of an Overview card: a part.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OverviewRow {
    /// The element it selects.
    pub id: ElementId,
    /// The chip's tone.
    pub tone: Tone,
    /// The chip's icon.
    pub icon: &'static str,
    /// The name.
    pub name: String,
    /// What follows the name ("API · Node.js, Express · services/api · :3000").
    pub detail: String,
    /// How sure discovery is.
    pub confidence: Confidence,
    /// Its status against the baseline: new, changed or removed.
    pub status: Option<Status>,
    /// Its age when it is fairly new ([`super::arch_overview`]).
    pub age: Option<super::AgeView>,
}

/// A card of the Overview.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OverviewCard {
    /// Its heading ("Services", "Data stores", "External systems", "Environments",
    /// "Pipelines").
    pub title: &'static str,
    /// Its rows.
    pub rows: Vec<OverviewRow>,
}

/// The Overview tab.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Overview {
    /// The system's name.
    pub title: String,
    /// The counts, each with the tone it counts.
    pub headline: Vec<HeadCount>,
    /// The cards that have rows, in order.
    pub cards: Vec<OverviewCard>,
    /// The notes (the card is always drawn).
    pub notes: Vec<String>,
    /// The coverage lines (the card is always drawn).
    pub coverage: Vec<String>,
    /// The first card, "Changes since 7 days ago", when a baseline is compared
    /// ([`super::arch_overview`]).
    pub changes: Option<super::ChangesList>,
}

/// The Overview of `model`.
pub fn overview(model: &ArchModel, diff: Option<&ModelDiff>) -> Overview {
    let s = gitaverse_arch_model::summary(model);
    let mut headline = Vec::new();
    for (n, one, many, tone, kind) in [
        (s.services, "service", "services", Tone::Service, None),
        (
            s.data_stores,
            "data store",
            "data stores",
            Tone::Database,
            None,
        ),
        (
            s.external_systems,
            "external system",
            "external systems",
            Tone::External,
            None,
        ),
        (
            s.environments,
            "environment",
            "environments",
            Tone::Neutral,
            Some(ElementKind::Environment),
        ),
        (s.pipelines, "pipeline", "pipelines", Tone::Pipeline, None),
        (
            s.entities,
            "entity",
            "entities",
            Tone::Neutral,
            Some(ElementKind::Entity),
        ),
    ] {
        if n > 0 {
            headline.push(HeadCount {
                tone,
                icon: tone_icon(kind, tone),
                text: count(u64::from(n), one, many),
            });
        }
    }
    let row = |id: &ElementId, detail: String| {
        let (tone, icon) = tone_and_icon(model, id);
        OverviewRow {
            id: id.clone(),
            tone,
            icon,
            name: element_name(model, id),
            detail,
            confidence: super::texts::element_confidence(model, id),
            status: super::shown_status(diff, id),
            age: None,
        }
    };
    let join = |parts: Vec<String>| {
        parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let mut cards = Vec::new();
    let services: Vec<OverviewRow> = model
        .containers
        .iter()
        .filter(|c| !c.kind.is_data_store())
        .map(|c| {
            let ports: Vec<String> = c.ports.iter().map(|p| format!(":{p}")).collect();
            row(
                &c.id,
                join(vec![
                    element_kind_line(model, &c.id),
                    element_path(model, &c.id).unwrap_or_default(),
                    ports.join(", "),
                ]),
            )
        })
        .collect();
    let stores: Vec<OverviewRow> = model
        .containers
        .iter()
        .filter(|c| c.kind.is_data_store())
        .map(|c| {
            row(
                &c.id,
                join(vec![
                    element_kind_line(model, &c.id),
                    element_path(model, &c.id).unwrap_or_default(),
                ]),
            )
        })
        .collect();
    let externals: Vec<OverviewRow> = model
        .externals
        .iter()
        .map(|e| {
            let users: BTreeSet<String> = model
                .relations
                .iter()
                .filter(|r| r.to == e.id && r.from != e.id)
                .map(|r| element_name(model, &r.from))
                .collect();
            let used = if users.is_empty() {
                String::new()
            } else {
                format!(
                    "used by {}",
                    users.into_iter().collect::<Vec<_>>().join(", ")
                )
            };
            row(
                &e.id,
                join(vec![category_words(e.category).to_owned(), used]),
            )
        })
        .collect();
    let environments: Vec<OverviewRow> = model
        .environments
        .iter()
        .map(|env| {
            let platforms: BTreeSet<&str> = env
                .deployments
                .iter()
                .filter_map(|d| d.platform.as_deref())
                .collect();
            let parts = if env.deployments.is_empty() {
                String::new()
            } else {
                count(to_u64(env.deployments.len()), "part", "parts")
            };
            let by: BTreeSet<&str> = model
                .pipelines
                .iter()
                .filter(|p| {
                    p.jobs
                        .iter()
                        .any(|j| j.environment.as_ref() == Some(&env.id))
                })
                .map(|p| p.name.as_ref())
                .collect();
            let deployed = if by.is_empty() {
                String::new()
            } else {
                format!(
                    "deployed by {}",
                    by.into_iter().collect::<Vec<_>>().join(", ")
                )
            };
            row(
                &env.id,
                join(vec![
                    platforms.into_iter().collect::<Vec<_>>().join(", "),
                    parts,
                    deployed,
                ]),
            )
        })
        .collect();
    let pipelines: Vec<OverviewRow> = model
        .pipelines
        .iter()
        .map(|p| {
            let triggers: Vec<String> = p.triggers.iter().map(trigger_words).collect();
            let on = if triggers.is_empty() {
                String::new()
            } else {
                format!("on {}", triggers.join(", "))
            };
            let jobs = job_stages(p);
            let run = match (on.is_empty(), jobs.is_empty()) {
                (true, _) => jobs,
                (false, true) => on,
                (false, false) => format!("{on} → {jobs}"),
            };
            row(&p.id, join(vec![p.path.to_string(), run]))
        })
        .collect();
    for (title, rows) in [
        ("Services", services),
        ("Data stores", stores),
        ("External systems", externals),
        ("Environments", environments),
        ("Pipelines", pipelines),
    ] {
        if !rows.is_empty() {
            cards.push(OverviewCard { title, rows });
        }
    }
    Overview {
        title: model.system.name.to_string(),
        headline,
        cards,
        notes: model.notes.iter().map(|n| n.text.to_string()).collect(),
        coverage: coverage_lines(model),
        changes: None,
    }
}

/// A pipeline's jobs by `needs` depth: the jobs of one depth joined with ", ", the depths with
/// " → " ("lint, test, build", "build-image → deploy-staging → deploy-production").
fn job_stages(p: &super::Pipeline) -> String {
    let ids: BTreeSet<&ElementId> = p.jobs.iter().map(|j| &j.id).collect();
    let mut depth: std::collections::BTreeMap<&ElementId, usize> =
        p.jobs.iter().map(|j| (&j.id, 0)).collect();
    for _ in 0..p.jobs.len() {
        let mut changed = false;
        for j in &p.jobs {
            let d = j
                .needs
                .iter()
                .filter(|n| ids.contains(n))
                .filter_map(|n| depth.get(n))
                .map(|d| d + 1)
                .max()
                .unwrap_or(0)
                .min(p.jobs.len());
            if depth.get(&j.id).is_some_and(|old| *old < d) {
                depth.insert(&j.id, d);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let max = depth.values().copied().max().unwrap_or(0);
    let mut stages = Vec::new();
    for d in 0..=max {
        let names: Vec<&str> = p
            .jobs
            .iter()
            .filter(|j| depth.get(&j.id) == Some(&d))
            .map(|j| j.name.as_ref())
            .collect();
        if !names.is_empty() {
            stages.push(names.join(", "));
        }
    }
    stages.join(" → ")
}

/// The Coverage card: what was read and by which detectors, what was not found (in the words
/// of what each detector looks for, as the export says it), what a limit left out.
pub fn coverage_lines(model: &ArchModel) -> Vec<String> {
    let c = &model.coverage;
    let mut read = format!(
        "Read {} of {} ({}).",
        grouped(c.files_read),
        count(c.files_listed, "file", "files"),
        size_text(c.bytes_read)
    );
    if !c.detectors.is_empty() {
        let names: Vec<&str> = c.detectors.iter().map(AsRef::as_ref).collect();
        let _ = write!(read, " Detectors: {}.", names.join(", "));
    }
    let mut out = vec![read];
    if !c.not_found.is_empty() {
        let words: Vec<&str> = c
            .not_found
            .iter()
            .map(|n| gitaverse_arch_model::looked_for(n))
            .collect();
        out.push(format!("Not found: {}.", words.join(", ")));
    }
    out.extend(cuts_text(model));
    out
}

/// A size in words: "300 bytes", "12 KB", "1.9 MB".
pub fn size_text(bytes: u64) -> String {
    if bytes < 1_000 {
        return count(bytes, "byte", "bytes");
    }
    if bytes < 1_000_000 {
        return format!("{} KB", bytes.div_ceil(1_000));
    }
    let tenths = (bytes + 50_000) / 100_000;
    format!("{}.{} MB", grouped(tenths / 10), tenths % 10)
}

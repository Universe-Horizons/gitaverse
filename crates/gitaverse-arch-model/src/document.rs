//! The saved document (`.gitaverse/architecture.json`): the model as discovered, the user's
//! overrides and the export preferences, and the functions that work on them.
//!
//! The format is pretty-printed JSON with two-space indents, the fields in declaration order,
//! every list sorted, `\n` line ends and a final newline. No timestamp and no commit id is
//! written, so saving an unchanged model gives the same bytes. A document written by a newer
//! version is refused and never rewritten. Migrations are numbered steps on
//! `serde_json::Value` (none yet).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical::{canonicalize, check, element_ids, flow_steps};
use crate::diff::diff;
use crate::ids::{ElementId, ElementKind};
use crate::model::{ArchModel, MODEL_VERSION, Origin, SCHEMA};

/// What the user changed about one element: kept beside the model, applied by
/// [`apply_overrides`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Override {
    /// A new name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Arc<str>>,
    /// A description (the system's; the view model keeps the others).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Arc<str>>,
    /// A note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
    /// Hidden from the views and the export.
    pub hidden: bool,
}

/// The sections of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one switch per section of the export, as the saved document keeps them"
)]
pub struct ExportSections {
    /// System context.
    pub context: bool,
    /// Containers and deployment.
    pub containers: bool,
    /// Components.
    pub components: bool,
    /// Data model.
    pub data: bool,
    /// Key flows.
    pub flows: bool,
    /// CI/CD.
    pub pipelines: bool,
    /// Evidence tables.
    pub evidence: bool,
}

impl Default for ExportSections {
    /// Every section.
    fn default() -> Self {
        Self {
            context: true,
            containers: true,
            components: true,
            data: true,
            flows: true,
            pipelines: true,
            evidence: true,
        }
    }
}

/// The export choices kept in the saved document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPrefs {
    /// `None` (chosen by the README's size), `README.md`, or a document's path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Arc<str>>,
    /// The sections.
    pub sections: ExportSections,
    /// The pinned baseline of the export's "What changed" section (a tag, or a commit id);
    /// `None`: no such section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes_since: Option<Arc<str>>,
}

/// The saved document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchDocument {
    /// Always [`SCHEMA`].
    pub schema: Arc<str>,
    /// [`MODEL_VERSION`] when written.
    pub version: u32,
    /// The model as discovered.
    pub model: ArchModel,
    /// The user's overrides, by element.
    pub overrides: BTreeMap<ElementId, Override>,
    /// The export choices.
    pub export: ExportPrefs,
}

/// A migration from the version at its index plus one to the next.
type Migration = fn(&mut Value) -> Result<()>;

/// The numbered migrations: `MIGRATIONS[n - 1]` turns version `n` into `n + 1`.
const MIGRATIONS: &[Migration] = &[];

impl ArchDocument {
    /// A document holding `model`, with no overrides and the default export choices.
    pub fn new(model: ArchModel) -> Self {
        Self {
            schema: Arc::from(SCHEMA),
            version: MODEL_VERSION,
            model,
            overrides: BTreeMap::new(),
            export: ExportPrefs::default(),
        }
    }

    /// The document as saved: two-space pretty JSON, fields in declaration order, `\n` line
    /// ends and a final newline.
    ///
    /// # Errors
    ///
    /// `ErrorCode::Internal` if serde cannot write it (it always can for these records).
    pub fn to_json(&self) -> Result<String> {
        let mut text = serde_json::to_string_pretty(self).map_err(|e| {
            AppError::internal("the architecture document cannot be serialised").with_cause(&e)
        })?;
        text.push('\n');
        Ok(text)
    }

    /// Reads a saved document: checks its `schema`, refuses a version above [`MODEL_VERSION`],
    /// runs the migrations, then validates the model.
    ///
    /// # Errors
    ///
    /// `ErrorCode::Unsupported` (`architecture.document.newer`) for a document written by a
    /// newer version; `ErrorCode::ParseError` for text that is not such a document, another
    /// schema, a missing or zero version, or a model that breaks a rule of
    /// [`crate::validate`].
    pub fn from_json(text: &str) -> Result<Self> {
        let mut value: Value = serde_json::from_str(text).map_err(|e| {
            parse_error(
                "architecture.document.invalid",
                "The architecture file is not valid JSON.",
            )
            .with_cause(&e)
        })?;
        if value.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
            return Err(parse_error(
                "architecture.document.schema",
                "The file is not a Gitaverse architecture document.",
            ));
        }
        let version = value
            .get("version")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or_else(|| {
                parse_error(
                    "architecture.document.version",
                    "The architecture file has no valid version.",
                )
            })?;
        if version > u64::from(MODEL_VERSION) {
            return Err(AppError::new(
                ErrorCode::Unsupported,
                Message::new(
                    "architecture.document.newer",
                    "The architecture file was written by a newer Gitaverse.",
                )
                .with_param("version", version),
            ));
        }
        for step in version..u64::from(MODEL_VERSION) {
            let migrate = usize::try_from(step - 1)
                .ok()
                .and_then(|i| MIGRATIONS.get(i))
                .ok_or_else(|| {
                    AppError::internal(format!("no migration from architecture version {step}"))
                })?;
            migrate(&mut value)?;
        }
        if let Some(v) = value.get_mut("version") {
            *v = Value::from(MODEL_VERSION);
        }
        let document: Self = serde_json::from_value(value).map_err(|e| {
            parse_error(
                "architecture.document.invalid",
                "The architecture file does not hold a valid model.",
            )
            .with_cause(&e)
        })?;
        check(&document.model).map_err(|d| d.into_error(ErrorCode::ParseError))?;
        Ok(document)
    }
}

fn parse_error(key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::ParseError, Message::new(key, fallback))
}

/// `model` with `overrides` applied (renames, the system's description, notes and hidden
/// parts), and the ids of the overrides whose element `model` does not hold (in id order).
///
/// A rename sets an element's name (a flow's title, a relation's label; a configuration name is
/// its identity and is not renamed). A note is set on the elements that have one (actors,
/// external systems, containers, environments, pipelines, flows). A hidden element is removed
/// with everything that refers to it: its relations, the flows that name it, its jobs (a hidden
/// pipeline), and the references of other elements to it. The system cannot be hidden.
pub fn apply_overrides(
    model: &ArchModel,
    overrides: &BTreeMap<ElementId, Override>,
) -> (ArchModel, Vec<ElementId>) {
    let ids = element_ids(model);
    let orphans: Vec<ElementId> = overrides
        .keys()
        .filter(|id| !ids.contains(*id))
        .cloned()
        .collect();
    let mut out = model.clone();
    for (id, o) in overrides {
        if !ids.contains(id) {
            continue;
        }
        if let Some(name) = &o.name {
            rename(&mut out, id, name);
        }
        if let Some(note) = &o.note {
            set_note(&mut out, id, note);
        }
        if let Some(description) = &o.description
            && *id == out.system.id
        {
            out.system.description = Some(Arc::clone(description));
        }
    }
    let hidden: BTreeSet<ElementId> = overrides
        .iter()
        .filter(|(id, o)| o.hidden && ids.contains(*id) && **id != model.system.id)
        .map(|(id, _)| id.clone())
        .collect();
    if !hidden.is_empty() {
        hide(&mut out, &hidden);
    }
    canonicalize(&mut out);
    (out, orphans)
}

fn rename(model: &mut ArchModel, id: &ElementId, name: &Arc<str>) {
    let name = Arc::clone(name);
    match id.kind() {
        ElementKind::System => model.system.name = name,
        ElementKind::Actor => set_where(&mut model.actors, |a| &a.id == id, |a| a.name = name),
        ElementKind::External => {
            set_where(&mut model.externals, |a| &a.id == id, |a| a.name = name);
        }
        ElementKind::Container => {
            set_where(&mut model.containers, |a| &a.id == id, |a| a.name = name);
        }
        ElementKind::Component => {
            set_where(&mut model.components, |a| &a.id == id, |a| a.name = name);
        }
        ElementKind::Entity => set_where(&mut model.entities, |a| &a.id == id, |a| a.name = name),
        ElementKind::Relation => {
            set_where(&mut model.relations, |a| &a.id == id, |a| a.label = name);
        }
        ElementKind::Environment => {
            set_where(&mut model.environments, |a| &a.id == id, |a| a.name = name);
        }
        ElementKind::Pipeline => {
            set_where(&mut model.pipelines, |a| &a.id == id, |a| a.name = name);
        }
        ElementKind::Job => {
            for p in &mut model.pipelines {
                set_where(&mut p.jobs, |j| &j.id == id, |j| j.name = Arc::clone(&name));
            }
        }
        ElementKind::Flow => set_where(&mut model.flows, |a| &a.id == id, |a| a.title = name),
        ElementKind::ConfigKey => {}
    }
}

fn set_note(model: &mut ArchModel, id: &ElementId, note: &Arc<str>) {
    let note = Some(Arc::clone(note));
    match id.kind() {
        ElementKind::Actor => set_where(&mut model.actors, |a| &a.id == id, |a| a.note = note),
        ElementKind::External => {
            set_where(&mut model.externals, |a| &a.id == id, |a| a.note = note);
        }
        ElementKind::Container => {
            set_where(&mut model.containers, |a| &a.id == id, |a| a.note = note);
        }
        ElementKind::Environment => {
            set_where(&mut model.environments, |a| &a.id == id, |a| a.note = note);
        }
        ElementKind::Pipeline => {
            set_where(&mut model.pipelines, |a| &a.id == id, |a| a.note = note);
        }
        ElementKind::Flow => set_where(&mut model.flows, |a| &a.id == id, |a| a.note = note),
        _ => {}
    }
}

fn set_where<T>(items: &mut [T], pick: impl Fn(&T) -> bool, set: impl FnOnce(&mut T)) {
    if let Some(item) = items.iter_mut().find(|i| pick(i)) {
        set(item);
    }
}

/// Removes the `hidden` elements and every reference to them.
fn hide(model: &mut ArchModel, hidden: &BTreeSet<ElementId>) {
    let mut gone = hidden.clone();
    // A hidden pipeline takes its jobs with it.
    for p in &model.pipelines {
        if gone.contains(&p.id) {
            gone.extend(p.jobs.iter().map(|j| j.id.clone()));
        }
    }
    // A relation or a flow that names a hidden element goes too.
    for r in &model.relations {
        if gone.contains(&r.from) || gone.contains(&r.to) {
            gone.insert(r.id.clone());
        }
    }
    for f in &model.flows {
        let names_gone = f.participants.iter().any(|p| gone.contains(p))
            || flow_steps(f).any(|s| gone.contains(&s.from) || gone.contains(&s.to));
        if names_gone {
            gone.insert(f.id.clone());
        }
    }
    let keep = |id: &ElementId| !gone.contains(id);
    model.actors.retain(|a| keep(&a.id));
    model.externals.retain(|a| keep(&a.id));
    model.containers.retain(|a| keep(&a.id));
    model.components.retain(|a| keep(&a.id));
    for c in &mut model.components {
        c.containers.retain(|x| keep(x));
    }
    model.entities.retain(|a| keep(&a.id));
    for e in &mut model.entities {
        if e.store.as_ref().is_some_and(|s| !keep(s)) {
            e.store = None;
        }
        for f in &mut e.fields {
            if f.references.as_ref().is_some_and(|r| !keep(&r.entity)) {
                f.references = None;
            }
        }
    }
    model.relations.retain(|a| keep(&a.id));
    model.environments.retain(|a| keep(&a.id));
    for env in &mut model.environments {
        env.deployments.retain(|d| keep(&d.element));
    }
    model.pipelines.retain(|a| keep(&a.id));
    for p in &mut model.pipelines {
        p.jobs.retain(|j| keep(&j.id));
        for j in &mut p.jobs {
            j.needs.retain(|n| keep(n));
            if j.environment.as_ref().is_some_and(|e| !keep(e)) {
                j.environment = None;
            }
        }
    }
    model.flows.retain(|a| keep(&a.id));
    model.config.retain(|k| keep(&k.id()));
    for k in &mut model.config {
        k.used_by.retain(|x| keep(x));
        k.hints.retain(|x| keep(x));
    }
    for n in &mut model.notes {
        n.about.retain(|x| keep(x));
    }
}

/// `model` plus the flows of origin [`Origin::Model`] that `saved` holds and whose participants
/// and steps name only elements of `model`, and how many such flows were left out. A flow of
/// `model` keeps its place when `saved` has one with the same id; deterministic flows are never
/// copied (discovery makes them again).
pub fn carry_flows(model: &ArchModel, saved: &ArchModel) -> (ArchModel, u32) {
    let ids = element_ids(model);
    let mut out = model.clone();
    let mut left_out: u32 = 0;
    for f in saved.flows.iter().filter(|f| f.origin == Origin::Model) {
        if ids.contains(&f.id) {
            continue;
        }
        let whole = f.participants.iter().all(|p| ids.contains(p))
            && flow_steps(f).all(|s| ids.contains(&s.from) && ids.contains(&s.to));
        if whole {
            out.flows.push(f.clone());
        } else {
            left_out = left_out.saturating_add(1);
        }
    }
    canonicalize(&mut out);
    (out, left_out)
}

/// True when [`diff`] finds nothing new, changed or removed between `a` and `b`: line numbers
/// that moved, file counts and a newer detectors number alone never make two models differ.
pub fn same_architecture(a: &ArchModel, b: &ArchModel) -> bool {
    diff(a, b).is_unchanged()
}

/// The counts of a model, for summaries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchSummary {
    /// Containers that are not data stores.
    pub services: u32,
    /// Containers that hold data (databases, caches, queues, object storage, search).
    pub data_stores: u32,
    /// External systems.
    pub external_systems: u32,
    /// Components.
    pub components: u32,
    /// Entities.
    pub entities: u32,
    /// Environments.
    pub environments: u32,
    /// Pipelines.
    pub pipelines: u32,
    /// Flows.
    pub flows: u32,
    /// Notes.
    pub notes: u32,
}

/// The counts of `model`.
pub fn summary(model: &ArchModel) -> ArchSummary {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let stores = model
        .containers
        .iter()
        .filter(|c| c.kind.is_data_store())
        .count();
    ArchSummary {
        services: count(model.containers.len().saturating_sub(stores)),
        data_stores: count(stores),
        external_systems: count(model.externals.len()),
        components: count(model.components.len()),
        entities: count(model.entities.len()),
        environments: count(model.environments.len()),
        pipelines: count(model.pipelines.len()),
        flows: count(model.flows.len()),
        notes: count(model.notes.len()),
    }
}

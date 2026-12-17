//! Every sentence and accessible name of Architecture (ui-spec.md sections 2 to 7, 9 and 15.9),
//! and the icon of each kind of part.
//!
//! The records of the model carry kinds and numbers; the words are written here, so that the
//! outline, the overview, the details, the legend and the cards say the same thing.

use std::fmt::Write as _;

use super::{
    ArchModel, ArchPhase, ArchView, Confidence, ContainerKind, Diagram, ElementId, ElementKind,
    ExportChange, ExportFile, ExternalCategory, Origin, RelationKind, SavedState, Tone,
};

// ------------------------------------------------------------------ icons

/// Every icon name [`tone_icon`] can return (Material Symbols names the theme resolves with
/// `IconName::from_name`), plus the two marks of the outline ([`ICON_KEY`], [`ICON_NOTE`]).
pub const ICONS: [&str; 15] = [
    "person",
    "kind_frontend",
    "widgets",
    "kind_worker",
    "reorder",
    "bolt",
    "kind_database",
    "kind_storage",
    "cloud",
    "alt_route",
    "folder",
    "description",
    "my_location",
    ICON_KEY,
    ICON_NOTE,
];

/// The icon of a configuration name that looks like a secret's.
pub const ICON_KEY: &str = "key";

/// The icon of a note.
pub const ICON_NOTE: &str = "warning";

/// The icon of a part: by its tone, except that a component, an entity and an environment have
/// their own (ui-spec.md section 0). Anything else of no kind is "widgets". A frontend, a
/// worker, a database and object storage wear the four glyphs Gitaverse draws from the
/// approved mock (a browser window, a sun, a cylinder and a bucket: the owner's decision D4 of
/// 2026-12-17).
pub fn tone_icon(kind: Option<ElementKind>, tone: Tone) -> &'static str {
    match kind {
        Some(ElementKind::Component) => return "folder",
        Some(ElementKind::Entity) => return "description",
        Some(ElementKind::Environment) => return "my_location",
        _ => {}
    }
    match tone {
        Tone::Actor => "person",
        Tone::Frontend => "kind_frontend",
        Tone::Worker => "kind_worker",
        Tone::Queue => "reorder",
        Tone::Cache => "bolt",
        Tone::Database => "kind_database",
        Tone::Storage => "kind_storage",
        Tone::External => "cloud",
        Tone::Pipeline => "alt_route",
        Tone::Service | Tone::Neutral => "widgets",
    }
}

/// The tone and the icon of the element `id` of `model` ([`super::tone_of`] and [`tone_icon`]).
pub fn tone_and_icon(model: &ArchModel, id: &ElementId) -> (Tone, &'static str) {
    let tone = super::tone_of(model, id);
    (tone, tone_icon(Some(id.kind()), tone))
}

// ------------------------------------------------------------------ kinds in words

/// The words of a container's kind ("Web app", "API").
pub const fn container_words(kind: ContainerKind) -> &'static str {
    match kind {
        ContainerKind::WebApp => "Web app",
        ContainerKind::Api => "API",
        ContainerKind::Worker => "Worker",
        ContainerKind::Job => "Job",
        ContainerKind::Cli => "Command-line program",
        ContainerKind::Desktop => "Desktop app",
        ContainerKind::Mobile => "Mobile app",
        ContainerKind::Function => "Function",
        ContainerKind::Tool => "Tool",
        ContainerKind::Database => "Database",
        ContainerKind::Cache => "Cache",
        ContainerKind::Queue => "Queue",
        ContainerKind::ObjectStorage => "Object storage",
        ContainerKind::Search => "Search",
        ContainerKind::Proxy => "Proxy",
        ContainerKind::Other => "Container",
    }
}

/// The words of an external system's category ("Payments").
pub const fn category_words(category: ExternalCategory) -> &'static str {
    match category {
        ExternalCategory::Database => "Database",
        ExternalCategory::Cache => "Cache",
        ExternalCategory::Queue => "Queue",
        ExternalCategory::ObjectStorage => "Object storage",
        ExternalCategory::Search => "Search",
        ExternalCategory::Email => "Email",
        ExternalCategory::Sms => "Text messages",
        ExternalCategory::Payments => "Payments",
        ExternalCategory::Auth => "Authentication",
        ExternalCategory::Cdn => "CDN",
        ExternalCategory::Dns => "DNS",
        ExternalCategory::Analytics => "Analytics",
        ExternalCategory::Monitoring => "Monitoring",
        ExternalCategory::Ai => "AI service",
        ExternalCategory::Hosting => "Hosting",
        ExternalCategory::Registry => "Registry",
        ExternalCategory::SourceHosting => "Source hosting",
        ExternalCategory::ThirdPartyApi => "API",
        ExternalCategory::LocalProgram => "Local program",
        ExternalCategory::OsService => "Operating system service",
        ExternalCategory::Other => "System",
    }
}

/// A relation's verb as a link's text says it ("reads and writes").
pub const fn relation_verb(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Uses => "uses",
        RelationKind::Calls => "calls",
        RelationKind::ReadsWrites => "reads and writes",
        RelationKind::Publishes => "publishes",
        RelationKind::Consumes => "consumes",
        RelationKind::Sends => "sends",
        RelationKind::Authenticates => "authenticates with",
        RelationKind::Webhook => "sends webhooks",
        RelationKind::DependsOn => "depends on",
        RelationKind::Contains => "contains",
        RelationKind::References => "references",
        RelationKind::Triggers => "triggers",
        RelationKind::Builds => "builds",
        RelationKind::Deploys => "deploys",
    }
}

/// A relation's verb between two names ("publishes to", "sends webhooks to").
const fn relation_phrase(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Publishes => "publishes to",
        RelationKind::Consumes => "consumes from",
        RelationKind::Sends => "sends to",
        RelationKind::Webhook => "sends webhooks to",
        RelationKind::Deploys => "deploys to",
        other => relation_verb(other),
    }
}

/// `kind` and `detail` joined with " · ", or `kind` alone (the kind line of a card).
pub fn kind_line(kind: &str, detail: &[&str]) -> String {
    let detail: Vec<&str> = detail
        .iter()
        .copied()
        .filter(|d| !d.trim().is_empty())
        .collect();
    if detail.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} · {}", detail.join(", "))
    }
}

/// The kind line of the element `id`: the kind in words, then the technology ("Worker ·
/// Node.js, `BullMQ`"); an external part's starts with "External · ".
pub fn element_kind_line(model: &ArchModel, id: &ElementId) -> String {
    match id.kind() {
        ElementKind::System => "Software system".to_owned(),
        ElementKind::Actor => model
            .actors
            .iter()
            .find(|a| &a.id == id)
            .map(|a| {
                kind_line(
                    "Actor",
                    &[match a.kind {
                        super::ActorKind::Person => "person",
                        super::ActorKind::Developer => "developer",
                        super::ActorKind::Operator => "operator",
                        super::ActorKind::Scheduler => "schedule",
                    }],
                )
            })
            .unwrap_or_default(),
        ElementKind::External => model
            .externals
            .iter()
            .find(|e| &e.id == id)
            .map(|e| kind_line("External", &[category_words(e.category)]))
            .unwrap_or_default(),
        ElementKind::Container => model
            .containers
            .iter()
            .find(|c| &c.id == id)
            .map(|c| {
                let tech: Vec<&str> = c.technology.iter().map(AsRef::as_ref).collect();
                let detail: Vec<&str> = if tech.is_empty() {
                    c.image.iter().map(AsRef::as_ref).collect()
                } else {
                    tech
                };
                kind_line(container_words(c.kind), &detail)
            })
            .unwrap_or_default(),
        ElementKind::Component => model
            .components
            .iter()
            .find(|c| &c.id == id)
            .map(|c| {
                let layer = c.layer.as_deref().unwrap_or("Other");
                let role = match c.kind {
                    super::ComponentKind::Package => "Package",
                    super::ComponentKind::Module => "Module",
                };
                kind_line(layer, &[role])
            })
            .unwrap_or_default(),
        ElementKind::Entity => model
            .entities
            .iter()
            .find(|e| &e.id == id)
            .map(|e| kind_line("Entity", &[entity_source_words(e.source)]))
            .unwrap_or_default(),
        ElementKind::Environment => model
            .environments
            .iter()
            .find(|e| &e.id == id)
            .map(|e| kind_line("Environment", &[env_words(e.kind)]))
            .unwrap_or_default(),
        ElementKind::Pipeline => model
            .pipelines
            .iter()
            .find(|p| &p.id == id)
            .map(|p| kind_line("CI pipeline", &[pipeline_system_words(p.system)]))
            .unwrap_or_default(),
        ElementKind::Job => model
            .pipelines
            .iter()
            .flat_map(|p| &p.jobs)
            .find(|j| &j.id == id)
            .map(|j| {
                let artifacts: Vec<&str> = j.artifacts.iter().map(AsRef::as_ref).collect();
                kind_line(job_words(j.kind), &artifacts)
            })
            .unwrap_or_default(),
        ElementKind::Flow => "Flow".to_owned(),
        ElementKind::ConfigKey => "Configuration name".to_owned(),
        ElementKind::Relation => model
            .relations
            .iter()
            .find(|r| &r.id == id)
            .map(|r| relation_text(r.kind, &r.label))
            .unwrap_or_default(),
    }
}

/// The words of where an entity was read from.
pub const fn entity_source_words(source: super::EntitySource) -> &'static str {
    match source {
        super::EntitySource::Prisma => "Prisma",
        super::EntitySource::Sql => "SQL",
        super::EntitySource::TypeOrm => "TypeORM",
        super::EntitySource::Django => "Django",
        super::EntitySource::SqlAlchemy => "SQLAlchemy",
        super::EntitySource::Diesel => "Diesel",
        super::EntitySource::SeaOrm => "SeaORM",
        super::EntitySource::Other => "schema",
    }
}

/// The words of an environment's kind.
pub const fn env_words(kind: super::EnvKind) -> &'static str {
    match kind {
        super::EnvKind::Local => "local",
        super::EnvKind::Test => "test",
        super::EnvKind::Preview => "preview",
        super::EnvKind::Staging => "staging",
        super::EnvKind::Production => "production",
        super::EnvKind::Other => "other",
    }
}

/// The words of a pipeline's system.
pub const fn pipeline_system_words(system: super::PipelineSystem) -> &'static str {
    match system {
        super::PipelineSystem::GitHubActions => "GitHub Actions",
        super::PipelineSystem::GitLabCi => "GitLab CI",
        super::PipelineSystem::Other => "CI",
    }
}

/// The words of a job's kind.
pub const fn job_words(kind: super::JobKind) -> &'static str {
    match kind {
        super::JobKind::Check => "Check job",
        super::JobKind::Build => "Build job",
        super::JobKind::Publish => "Publish job",
        super::JobKind::Deploy => "Deploy job",
        super::JobKind::Other => "Job",
    }
}

/// A trigger in words: "push to main", "pull request", "tag v*".
pub fn trigger_words(t: &super::Trigger) -> String {
    let (word, joiner) = match t.kind {
        super::TriggerKind::Push => ("push", " to "),
        super::TriggerKind::PullRequest => ("pull request", " to "),
        super::TriggerKind::Tag => ("tag", " "),
        super::TriggerKind::Schedule => ("schedule", " "),
        super::TriggerKind::Manual => ("manual start", ""),
        super::TriggerKind::WorkflowCall => ("call from a workflow", ""),
        super::TriggerKind::Release => ("release", " "),
        super::TriggerKind::Other => ("other trigger", " "),
    };
    match &t.detail {
        Some(d) if !joiner.is_empty() && !d.trim().is_empty() => format!("{word}{joiner}{d}"),
        _ => word.to_owned(),
    }
}

/// A relation's text from either end: its verb, then its label when it says more ("publishes ·
/// queue emails").
pub fn relation_text(kind: RelationKind, label: &str) -> String {
    let verb = relation_verb(kind);
    let label = label.trim();
    if label.is_empty() || label == verb {
        verb.to_owned()
    } else {
        format!("{verb} · {label}")
    }
}

/// The name of a relation for a screen reader: "api publishes to redis, queue emails".
pub fn relation_name(from: &str, kind: RelationKind, to: &str, label: &str) -> String {
    let mut out = format!("{from} {} {to}", relation_phrase(kind));
    let label = label.trim();
    if !label.is_empty() && label != relation_verb(kind) {
        let _ = write!(out, ", {label}");
    }
    out
}

/// The name of the element `id` of `model` (a relation's label, a flow's title, a
/// configuration name), or the id's key when the model does not hold it.
pub fn element_name(model: &ArchModel, id: &ElementId) -> String {
    let found = match id.kind() {
        ElementKind::System => Some(model.system.name.to_string()),
        ElementKind::Actor => model
            .actors
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::External => model
            .externals
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Container => model
            .containers
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Component => model
            .components
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Entity => model
            .entities
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Relation => model.relations.iter().find(|a| &a.id == id).map(|r| {
            format!(
                "{} → {}",
                element_name(model, &r.from),
                element_name(model, &r.to)
            )
        }),
        ElementKind::Environment => model
            .environments
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Pipeline => model
            .pipelines
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Job => model
            .pipelines
            .iter()
            .flat_map(|p| &p.jobs)
            .find(|a| &a.id == id)
            .map(|a| a.name.to_string()),
        ElementKind::Flow => model
            .flows
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.title.to_string()),
        ElementKind::ConfigKey => model
            .config
            .iter()
            .find(|k| &k.id() == id)
            .map(|k| k.name.to_string()),
    };
    found.unwrap_or_else(|| id.key().to_owned())
}

/// The confidence of the element `id` (exact for what has none).
pub fn element_confidence(model: &ArchModel, id: &ElementId) -> Confidence {
    let found = match id.kind() {
        ElementKind::Actor => model
            .actors
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::External => model
            .externals
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::Container => model
            .containers
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::Component => model
            .components
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::Entity => model
            .entities
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::Relation => model
            .relations
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::Environment => model
            .environments
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::Flow => model
            .flows
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.confidence),
        ElementKind::System | ElementKind::Pipeline | ElementKind::Job | ElementKind::ConfigKey => {
            None
        }
    };
    found.unwrap_or(Confidence::Exact)
}

/// The path line of the element `id`: a container's or component's root, a pipeline's file,
/// else where its first evidence is; `None` for what has no place (an actor, the system).
pub fn element_path(model: &ArchModel, id: &ElementId) -> Option<String> {
    match id.kind() {
        ElementKind::Container => model.containers.iter().find(|c| &c.id == id).and_then(|c| {
            c.root
                .as_ref()
                .map(ToString::to_string)
                .or_else(|| c.evidence.first().map(|e| e.path.to_string()))
        }),
        ElementKind::Component => model
            .components
            .iter()
            .find(|c| &c.id == id)
            .map(|c| c.root.to_string()),
        ElementKind::Entity => model
            .entities
            .iter()
            .find(|e| &e.id == id)
            .and_then(|e| e.evidence.first().map(|ev| ev.path.to_string())),
        ElementKind::Pipeline => model
            .pipelines
            .iter()
            .find(|p| &p.id == id)
            .map(|p| p.path.to_string()),
        ElementKind::Job => model
            .pipelines
            .iter()
            .find(|p| p.jobs.iter().any(|j| &j.id == id))
            .map(|p| p.path.to_string()),
        _ => None,
    }
}

// ------------------------------------------------------------------ accessible names

/// A part's accessible name, built from parts so that later waves can insert the status and
/// age sentences before the confidence word (ui-spec.md section 15.9).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct AccessibleName {
    /// The part's name.
    pub name: String,
    /// The kind in words ("service", "component, layer Core").
    pub kind: String,
    /// "external": the part is not the repository's own and its kind does not say so.
    pub external: bool,
    /// The status sentence ("new since 7 days ago"); `None` in this wave.
    pub status: Option<String>,
    /// The age sentence ("added 3 days ago"); `None` in this wave.
    pub age: Option<String>,
    /// The confidence word ("approximate", "a guess"); `None` for exact.
    pub confidence: Option<&'static str>,
}

impl AccessibleName {
    /// The name as one sentence: its parts joined with ", ".
    pub fn text(&self) -> String {
        let mut parts: Vec<&str> = vec![self.name.as_str()];
        if !self.kind.is_empty() {
            parts.push(self.kind.as_str());
        }
        if self.external {
            parts.push("external");
        }
        if let Some(s) = &self.status {
            parts.push(s);
        }
        if let Some(a) = &self.age {
            parts.push(a);
        }
        if let Some(c) = self.confidence {
            parts.push(c);
        }
        parts.join(", ")
    }
}

/// The word of a confidence in an accessible name: "approximate", "a guess"; `None` for exact.
pub const fn confidence_word(c: Confidence) -> Option<&'static str> {
    match c {
        Confidence::Exact => None,
        Confidence::Heuristic => Some("approximate"),
        Confidence::Guess => Some("a guess"),
    }
}

/// The confidence chip of a card or row: "≈ approx." or "guess"; `None` for exact.
pub const fn confidence_chip(c: Confidence) -> Option<&'static str> {
    match c {
        Confidence::Exact => None,
        Confidence::Heuristic => Some("≈ approx."),
        Confidence::Guess => Some("guess"),
    }
}

/// The word of an evidence's confidence in Details: "exact", "heuristic", "guess".
pub const fn evidence_confidence(c: Confidence) -> &'static str {
    match c {
        Confidence::Exact => "exact",
        Confidence::Heuristic => "heuristic",
        Confidence::Guess => "guess",
    }
}

/// The confidence sentence of Details' header; `None` for exact.
pub const fn confidence_text(c: Confidence) -> Option<&'static str> {
    match c {
        Confidence::Exact => None,
        Confidence::Heuristic => {
            Some("≈ approximate: inferred from code or dependencies, not stated in a file")
        }
        Confidence::Guess => Some("guess: suggested by a name only, not stated in a file"),
    }
}

/// The kind of the element `id` in an accessible name ("service", "component, layer Core",
/// "entity", "job").
pub fn kind_word(model: &ArchModel, id: &ElementId, tone: Tone) -> String {
    match id.kind() {
        ElementKind::Component => {
            let layer = model
                .components
                .iter()
                .find(|c| &c.id == id)
                .and_then(|c| c.layer.clone());
            match layer {
                Some(l) => format!("component, layer {l}"),
                None => "component".to_owned(),
            }
        }
        ElementKind::Entity => "entity".to_owned(),
        ElementKind::Job => "job".to_owned(),
        ElementKind::System => "system".to_owned(),
        ElementKind::Environment => "environment".to_owned(),
        ElementKind::Flow => "flow".to_owned(),
        ElementKind::ConfigKey => "configuration name".to_owned(),
        ElementKind::Relation => "link".to_owned(),
        _ if tone == Tone::Neutral => "container".to_owned(),
        _ => tone.word().to_owned(),
    }
}

/// The accessible name of the element `id` of `model` (no status nor age in this wave).
pub fn part_name(model: &ArchModel, id: &ElementId) -> AccessibleName {
    let tone = super::tone_of(model, id);
    AccessibleName {
        name: element_name(model, id),
        kind: kind_word(model, id, tone),
        external: id.kind() == ElementKind::External && tone != Tone::External,
        status: None,
        age: None,
        confidence: confidence_word(element_confidence(model, id)),
    }
}

/// The description of a part for a screen reader: its kind line and its path.
pub fn part_description(kind_line: &str, path: Option<&str>) -> String {
    match path {
        Some(p) if !p.is_empty() => format!("{kind_line}, {p}"),
        _ => kind_line.to_owned(),
    }
}

/// A part's tooltip: its full name, its kind line and its path, one per line.
pub fn part_tooltip(name: &str, kind_line: &str, path: Option<&str>) -> String {
    let mut out = format!("{name}\n{kind_line}");
    if let Some(p) = path.filter(|p| !p.is_empty()) {
        let _ = write!(out, "\n{p}");
    }
    out
}

// ------------------------------------------------------------------ the whole view

/// The toast on a tab that has no architecture.
pub const NEEDS_A_FOLDER: &str = "Open a repository or a folder to see its architecture";

/// The first-time card.
pub const FIRST_TIME_TEXT: &str = "Architecture reads this repository's manifests, deployment \
     files, workflows and schema files and draws what they prove. It runs on this computer; \
     nothing is sent anywhere.";

/// The first-time card's button.
pub const READ_BUTTON: &str = "Read the architecture";

/// The card of a model with nothing in it.
pub const NOTHING_FOUND_TEXT: &str = "Nothing recognisable was found here. Gitaverse looked for \
     project manifests (Rust, JavaScript, Python, Go, Java, Kotlin, .NET), Dockerfiles, compose \
     files, Kubernetes, Helm, Terraform, Pulumi and CloudFormation files, GitHub Actions and \
     GitLab CI pipelines, and database schemas.";

/// The line of a model read before the files changed.
pub const STALE_TEXT: &str = "The files changed since this was read.";

/// The line of a saved file from a newer Gitaverse.
pub const NEWER_TEXT: &str = ".gitaverse/architecture.json was written by a newer Gitaverse. It \
     is shown as read from your files, and will not be overwritten.";

/// The line of a saved file that cannot be read.
pub const INVALID_TEXT: &str =
    ".gitaverse/architecture.json could not be read. Saving will replace it.";

/// The privacy line under the canvas.
pub const PRIVACY_TEXT: &str = "Read from your files on this computer. Nothing is sent.";

/// The privacy line under flows found by Claude: lines were sent, after the owner confirmed.
pub const FLOWS_PRIVACY_TEXT: &str = "Read from your files on this computer. The flows marked \"AI, cited\" came from lines you sent to Claude.";

/// The privacy line `view` draws under the canvas: [`FLOWS_PRIVACY_TEXT`] on the Flows tab once
/// it lists a flow from Claude (the list its flow picker offers, from the shown model),
/// [`PRIVACY_TEXT`] everywhere else: on every other tab, with only the detected deploy flow,
/// and before any run.
pub fn privacy_text(view: &ArchView) -> &'static str {
    let from_claude = view.diagram == Diagram::Flows
        && view.model.as_deref().is_some_and(|model| {
            super::flows::tab_flows(model)
                .iter()
                .any(|f| f.origin == Origin::Model)
        });
    if from_claude {
        FLOWS_PRIVACY_TEXT
    } else {
        PRIVACY_TEXT
    }
}

/// The Motion chip's tooltip.
pub const MOTION_TOOLTIP: &str = "Dots run along the links in the direction of each call";

/// The Motion chip's tooltip while the system asks for reduced motion (the chip is off and
/// disabled).
pub const MOTION_REDUCED_TOOLTIP: &str = "Your system asks for reduced motion";

/// The Labels chip's tooltip.
pub const LABELS_TOOLTIP: &str = "Show every link's label, not only those of the highlighted part";

/// The hint of Details without a selection.
pub const DETAILS_HINT: &str = "Select a part to see what proves it.";

/// The button at the end of a selected part's Details while a comparison is shown: back to the
/// list of changes, as Escape (the owner's decision D8 of 2026-12-17).
pub const BACK_TO_CHANGES_LABEL: &str = "Back to the changes";

/// The same button without a comparison: it clears the selection, as Escape (the mock's word).
pub const CLEAR_SELECTION_LABEL: &str = "Clear the selection";

/// The words of the button at the end of a selected part's Details:
/// [`BACK_TO_CHANGES_LABEL`] while a comparison is shown (Details without a selection is then
/// the list of changes), else [`CLEAR_SELECTION_LABEL`].
pub fn details_back_label(view: &ArchView) -> &'static str {
    if view.diff.is_some() {
        BACK_TO_CHANGES_LABEL
    } else {
        CLEAR_SELECTION_LABEL
    }
}

/// The canvas's hint, at its bottom left until the canvas is first used on a tab (the owner's
/// decision D8 of 2026-12-17).
pub const CANVAS_HINT: &str =
    "Drag to pan · Ctrl + wheel or pinch to zoom · arrow keys move between parts";

/// The accessible name of the diagram tabs.
pub const TABS_NAME: &str = "Architecture diagrams";

/// The tooltip of Refresh.
pub const REFRESH_TOOLTIP: &str = "Read again";

/// The tooltip of Save.
pub const SAVE_TOOLTIP: &str = "Save to repository";

/// The live region after a save.
pub const SAVED_TEXT: &str = "Saved to .gitaverse/architecture.json";

/// The toast when Save is refused because the file is from a newer Gitaverse.
pub const SAVE_REFUSED_TEXT: &str =
    ".gitaverse/architecture.json was written by a newer Gitaverse and is not overwritten.";

/// The toast when the demo is asked to save.
pub const DEMO_SAVE_TEXT: &str = "The demo repository does not write files: nothing was saved.";

/// The toast when the demo is asked to export.
pub const DEMO_EXPORT_TEXT: &str =
    "The demo repository does not write files: nothing was exported.";

/// The failure of an excerpt in the demo, which has no files.
pub const DEMO_EXCERPT_TEXT: &str = "The demo repository has no files to read.";

/// The toolbar button's tooltip: show Architecture, or go back (a folder tab goes back to its
/// folder).
pub fn toolbar_tooltip(shown: bool, folder: bool) -> &'static str {
    match (shown, folder) {
        (false, false) => "Show the architecture of this repository (Ctrl+Shift+A)",
        (false, true) => "Show the architecture of this folder (Ctrl+Shift+A)",
        (true, false) => "Back to the history (Ctrl+Shift+A)",
        (true, true) => "Back to the folder (Ctrl+Shift+A)",
    }
}

/// The phase of a discovery: "Listing files…", "Reading 212 files…", "Putting it together…".
pub fn phase_text(phase: ArchPhase, files: u32) -> String {
    match phase {
        ArchPhase::Listing => "Listing files…".to_owned(),
        ArchPhase::Reading => format!(
            "Reading {} {}…",
            grouped(u64::from(files)),
            plural(u64::from(files), "file", "files")
        ),
        ArchPhase::Assembling => "Putting it together…".to_owned(),
    }
}

/// "Architecture ready: 2 services, 2 data stores, 3 external systems".
pub fn ready_text(model: &ArchModel) -> String {
    let s = gitaverse_arch_model::summary(model);
    let mut parts = Vec::new();
    for (n, one, many) in [
        (s.services, "service", "services"),
        (s.data_stores, "data store", "data stores"),
        (s.external_systems, "external system", "external systems"),
    ] {
        if n > 0 {
            parts.push(count(u64::from(n), one, many));
        }
    }
    if parts.is_empty() {
        "Architecture ready: nothing recognisable was found.".to_owned()
    } else {
        format!("Architecture ready: {}", parts.join(", "))
    }
}

/// "Could not read this folder: <reason>".
pub fn failed_text(reason: &str) -> String {
    format!("Could not read this folder: {reason}")
}

/// The failed card's button.
pub const TRY_AGAIN: &str = "Try again";

/// The stale line's button.
pub const REFRESH_BUTTON: &str = "Refresh";

/// The line of a model whose reading hit a limit: "Not everything was read: 5,000 files is the
/// limit (1,240 were left out)."; `None` without cuts.
pub fn cuts_text(model: &ArchModel) -> Option<String> {
    if model.coverage.cuts.is_empty() {
        return None;
    }
    let details: Vec<String> = model
        .coverage
        .cuts
        .iter()
        .map(|c| group_numbers(&c.detail))
        .collect();
    Some(format!("Not everything was read: {}.", details.join("; ")))
}

/// Whether a model shows nothing at all (the "Nothing found" card).
pub fn nothing_found(model: &ArchModel) -> bool {
    model.actors.is_empty()
        && model.externals.is_empty()
        && model.containers.is_empty()
        && model.components.is_empty()
        && model.entities.is_empty()
        && model.environments.is_empty()
        && model.pipelines.is_empty()
}

/// What the Save button shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SaveLabel {
    /// "Save" or "Saved".
    pub text: &'static str,
    /// The dot in `warn`: the view differs from what is saved, or nothing is saved.
    pub dot: bool,
    /// The button acts.
    pub enabled: bool,
}

/// The Save button for a [`SavedState`].
pub const fn save_label(state: SavedState) -> SaveLabel {
    match state {
        SavedState::Missing | SavedState::Differs => SaveLabel {
            text: "Save",
            dot: true,
            enabled: true,
        },
        SavedState::Same => SaveLabel {
            text: "Saved",
            dot: false,
            enabled: false,
        },
        SavedState::Newer => SaveLabel {
            text: "Save",
            dot: false,
            enabled: false,
        },
    }
}

/// The canvas's accessible name: "Containers diagram: 9 parts, 12 links".
pub fn canvas_name(diagram: Diagram, parts: usize, links: usize) -> String {
    format!(
        "{} diagram: {}, {}",
        diagram.label(),
        count(to_u64(parts), "part", "parts"),
        count(to_u64(links), "link", "links")
    )
}

/// The outline row's tooltip when the current tab does not draw the part: "Drawn in Data".
pub fn drawn_in_text(diagram: Diagram) -> String {
    format!("Drawn in {}", diagram.label())
}

// ------------------------------------------------------------------ export

/// The Export dialog's title.
pub const EXPORT_TITLE: &str = "Export architecture diagrams";

/// The sentence under the "Colours" row of the Export dialog.
pub const EXPORT_COLOURS_TEXT: &str =
    "The diagrams are written in colour, with a legend. GitHub draws them as you see here.";

/// The preview while the plan is made.
pub const EXPORT_PREPARING: &str = "Preparing…";

/// The plan that changes nothing.
pub const EXPORT_NOTHING_TEXT: &str = "These files already hold exactly this. Nothing to write.";

/// The note under the preview.
pub const EXPORT_MARKERS_TEXT: &str =
    "Only the part between the Gitaverse markers is written. Your own text stays as it is.";

/// The note of a plan without a README.
pub const EXPORT_NO_README_TEXT: &str = "This repository has no README.md, so no link is added.";

/// The label of a target of the Export dialog.
pub fn export_choice_label(choice: &super::ExportChoice) -> String {
    match choice {
        super::ExportChoice::Docs => "docs/architecture.md, linked from README.md".to_owned(),
        super::ExportChoice::Readme => "README.md, as a section".to_owned(),
        super::ExportChoice::Other(_) => "Another file…".to_owned(),
    }
}

/// "recommended: README.md has 340 lines"; `None` without a README.
pub fn export_recommended_text(plan: &super::ArchExportPlan) -> Option<String> {
    plan.readme_lines.map(|n| {
        format!(
            "recommended: README.md has {}",
            count(u64::from(n), "line", "lines")
        )
    })
}

/// "README.md has no Gitaverse section yet: it will be added at the end." for a file the
/// region is added to.
pub fn export_no_markers_text(file: &ExportFile) -> Option<String> {
    (file.exists && file.change == ExportChange::RegionAdded).then(|| {
        format!(
            "{} has no Gitaverse section yet: it will be added at the end.",
            file.path
        )
    })
}

/// What an export does to a file, in the words of ui-spec.md section 9.
pub fn export_file_text(file: &ExportFile) -> String {
    match file.change {
        ExportChange::NewFile => {
            format!(
                "new file · {}",
                count(u64::from(file.lines), "line", "lines")
            )
        }
        ExportChange::RegionAdded => format!(
            "{} added at the end, between the Gitaverse markers",
            count(u64::from(file.region_lines), "line", "lines")
        ),
        ExportChange::RegionReplaced => format!(
            "the part between the Gitaverse markers is replaced ({})",
            count(u64::from(file.region_lines), "line", "lines")
        ),
        ExportChange::LinkAdded => format!(
            "{} added between the Gitaverse markers",
            count(u64::from(file.region_lines.max(1)), "line", "lines")
        ),
        ExportChange::LinkReplaced => {
            "the link line between the Gitaverse markers is replaced".to_owned()
        }
        ExportChange::Unchanged => "no change".to_owned(),
    }
}

/// "Exported docs/architecture.md and README.md".
pub fn exported_text(paths: &[String]) -> String {
    format!("Exported {}", and_list(paths))
}

/// The kinds of the parts of `model`, in the palette's order (the Export dialog's "Colours").
pub fn export_kinds(model: &ArchModel) -> Vec<Tone> {
    let mut present = std::collections::BTreeSet::new();
    let ids = model
        .actors
        .iter()
        .map(|a| a.id.clone())
        .chain(model.externals.iter().map(|e| e.id.clone()))
        .chain(model.containers.iter().map(|c| c.id.clone()))
        .chain(model.components.iter().map(|c| c.id.clone()))
        .chain(model.entities.iter().map(|e| e.id.clone()))
        .chain(model.pipelines.iter().map(|p| p.id.clone()));
    for id in ids {
        present.insert(super::tone_of(model, &id));
    }
    Tone::KINDS
        .into_iter()
        .filter(|t| present.contains(t))
        .collect()
}

// ------------------------------------------------------------------ helpers

/// "1 part", "3 parts".
pub fn count(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), plural(n, one, many))
}

/// `one` for 1, else `many`.
pub const fn plural<'a>(n: u64, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// `n` with thousands separated by commas ("1,240").
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Every run of four or more digits in `text` with its thousands separated ("5000 files is the
/// limit" becomes "5,000 files is the limit").
fn group_numbers(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        match run.parse::<u64>() {
            Ok(n) if run.len() >= 4 && !run.starts_with('0') => out.push_str(&grouped(n)),
            _ => out.push_str(run),
        }
        run.clear();
    };
    for c in text.chars() {
        if c.is_ascii_digit() {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// "a", "a and b", "a, b and c".
pub fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A `usize` as a `u64` (saturating).
pub(crate) fn to_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "texts_tests.rs"]
mod tests;

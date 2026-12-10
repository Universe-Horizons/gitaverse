//! Tones: which of the ten kinds colours a part.
//!
//! A tone is derived, never stored in the model or the saved document. The view model and the
//! Mermaid export both call these functions, so a part has one colour in the app and on GitHub.

use crate::ids::{ElementId, ElementKind};
use crate::model::{ArchModel, ContainerKind, ExternalCategory};

/// The kind whose colour a part takes; [`Tone::Neutral`] for a part of none of the ten.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tone {
    /// Who starts things.
    Actor,
    /// A web, desktop or mobile app.
    Frontend,
    /// A service or an API.
    Service,
    /// A worker or a job.
    Worker,
    /// A message queue.
    Queue,
    /// A cache.
    Cache,
    /// A database.
    Database,
    /// Object storage.
    Storage,
    /// An external API or a hosted service.
    External,
    /// A CI pipeline.
    Pipeline,
    /// None of the ten (the system, an environment, a configuration name, a kind "other").
    Neutral,
}

impl Tone {
    /// The ten kinds, in the order of the legend and the columns.
    pub const KINDS: [Self; 10] = [
        Self::Actor,
        Self::Frontend,
        Self::Service,
        Self::Worker,
        Self::Queue,
        Self::Cache,
        Self::Database,
        Self::Storage,
        Self::External,
        Self::Pipeline,
    ];

    /// The order in which the layers of a components diagram take the ten kinds' colours.
    pub const LAYERS: [Self; 10] = [
        Self::Service,
        Self::Cache,
        Self::Queue,
        Self::Storage,
        Self::Database,
        Self::External,
        Self::Frontend,
        Self::Worker,
        Self::Pipeline,
        Self::Actor,
    ];

    /// The legend's words ("Service or API"); "Other" for [`Tone::Neutral`].
    pub const fn label(self) -> &'static str {
        match self {
            Self::Actor => "Actor",
            Self::Frontend => "Frontend",
            Self::Service => "Service or API",
            Self::Worker => "Worker",
            Self::Queue => "Queue",
            Self::Cache => "Cache",
            Self::Database => "Database",
            Self::Storage => "Object storage",
            Self::External => "External API or SaaS",
            Self::Pipeline => "CI pipeline",
            Self::Neutral => "Other",
        }
    }

    /// The words of an accessible name ("service"); empty for [`Tone::Neutral`].
    pub const fn word(self) -> &'static str {
        match self {
            Self::Actor => "actor",
            Self::Frontend => "frontend",
            Self::Service => "service",
            Self::Worker => "worker",
            Self::Queue => "queue",
            Self::Cache => "cache",
            Self::Database => "database",
            Self::Storage => "object storage",
            Self::External => "external system",
            Self::Pipeline => "pipeline",
            Self::Neutral => "",
        }
    }

    /// A stable lower-case ASCII id for class names and token names ("storage", "neutral").
    pub const fn name(self) -> &'static str {
        match self {
            Self::Actor => "actor",
            Self::Frontend => "frontend",
            Self::Service => "service",
            Self::Worker => "worker",
            Self::Queue => "queue",
            Self::Cache => "cache",
            Self::Database => "database",
            Self::Storage => "storage",
            Self::External => "external",
            Self::Pipeline => "pipeline",
            Self::Neutral => "neutral",
        }
    }
}

/// The tone of a container of `kind`.
pub const fn tone_of_container(kind: ContainerKind) -> Tone {
    match kind {
        ContainerKind::WebApp | ContainerKind::Desktop | ContainerKind::Mobile => Tone::Frontend,
        ContainerKind::Api
        | ContainerKind::Function
        | ContainerKind::Proxy
        | ContainerKind::Cli => Tone::Service,
        ContainerKind::Worker | ContainerKind::Job => Tone::Worker,
        ContainerKind::Tool => Tone::Pipeline,
        ContainerKind::Database | ContainerKind::Search => Tone::Database,
        ContainerKind::Cache => Tone::Cache,
        ContainerKind::Queue => Tone::Queue,
        ContainerKind::ObjectStorage => Tone::Storage,
        ContainerKind::Other => Tone::Neutral,
    }
}

/// The tone of an external system of `category`: a data store keeps the tone of what it is,
/// everything else is [`Tone::External`].
pub const fn tone_of_external(category: ExternalCategory) -> Tone {
    match category {
        ExternalCategory::Database | ExternalCategory::Search => Tone::Database,
        ExternalCategory::Cache => Tone::Cache,
        ExternalCategory::Queue => Tone::Queue,
        ExternalCategory::ObjectStorage => Tone::Storage,
        _ => Tone::External,
    }
}

/// The tone of the layer at `rank` in [`ArchModel::layers`]: [`Tone::LAYERS`]`[rank]`, and
/// [`Tone::Neutral`] from the eleventh layer on.
pub fn layer_tone(rank: usize) -> Tone {
    Tone::LAYERS.get(rank).copied().unwrap_or(Tone::Neutral)
}

/// The tone of the element `id` of `model`: an actor [`Tone::Actor`]; a container and an
/// external system by its kind; a pipeline and a job [`Tone::Pipeline`]; an entity
/// [`Tone::Database`]; a component the tone of its layer ([`layer_tone`] of the layer's place in
/// [`ArchModel::layers`]), [`Tone::Neutral`] without one; the system, an environment, a flow, a
/// configuration name, a relation and an id the model does not hold [`Tone::Neutral`].
pub fn tone_of(model: &ArchModel, id: &ElementId) -> Tone {
    match id.kind() {
        ElementKind::Actor => {
            if model.actors.iter().any(|a| &a.id == id) {
                Tone::Actor
            } else {
                Tone::Neutral
            }
        }
        ElementKind::Container => model
            .containers
            .iter()
            .find(|c| &c.id == id)
            .map_or(Tone::Neutral, |c| tone_of_container(c.kind)),
        ElementKind::External => model
            .externals
            .iter()
            .find(|e| &e.id == id)
            .map_or(Tone::Neutral, |e| tone_of_external(e.category)),
        ElementKind::Pipeline => {
            if model.pipelines.iter().any(|p| &p.id == id) {
                Tone::Pipeline
            } else {
                Tone::Neutral
            }
        }
        ElementKind::Job => {
            if model
                .pipelines
                .iter()
                .any(|p| p.jobs.iter().any(|j| &j.id == id))
            {
                Tone::Pipeline
            } else {
                Tone::Neutral
            }
        }
        ElementKind::Entity => {
            if model.entities.iter().any(|e| &e.id == id) {
                Tone::Database
            } else {
                Tone::Neutral
            }
        }
        ElementKind::Component => model
            .components
            .iter()
            .find(|c| &c.id == id)
            .and_then(|c| c.layer.as_ref())
            .and_then(|layer| model.layers.iter().position(|l| l == layer))
            .map_or(Tone::Neutral, layer_tone),
        ElementKind::System
        | ElementKind::Relation
        | ElementKind::Environment
        | ElementKind::Flow
        | ElementKind::ConfigKey => Tone::Neutral,
    }
}

//! Gitaverse `architecture` method group (layer L5; Rust addition,
//! [ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)): the
//! architecture of a repository or a folder over `ArchitectureService` of the application layer.
//!
//! The group is served after `analysis`. Its methods (`architecture.discover`,
//! `architecture.saved.read`, `architecture.saved.write`, `architecture.export.preview`,
//! `architecture.export.write`, `architecture.excerpt`; from wave 4 `architecture.discoverAt`,
//! `architecture.baselines`, `architecture.ages`, `architecture.summary`,
//! `architecture.excerptAt` and `architecture.cache.clear`; from wave 5 the flows with Claude:
//! `architecture.flows.prepare`, `architecture.flows.preview`, `architecture.flows.run` and
//! `architecture.flows.cached`, then `architecture.removals`) and its events (`architecture.progress`, and
//! `architecture.flows.progress`, whose phase is the analysis run's) return the application layer's records as they are, the model
//! included, named through the facade (`gitaverse_application::architecture`); the baselines,
//! which the service answers as pairs, are served as plain records. `ElementId` is
//! serde-transparent, so the wire carries plain strings.
//!
//! Rules: rust-coding-standards.md §14. The group depends only on `gitaverse-api` and the
//! application layer.

pub mod events;
mod group;
pub mod methods;
mod schemas;

pub use group::{
    ARCHITECTURE_EVENT_NAMES, ARCHITECTURE_METHOD_NAMES, ArchitectureApiDeps, architecture_methods,
};
pub use schemas::*;

//! Gitaverse architecture model: the typed, versioned model of a repository's architecture.
//!
//! A C4-shaped model in which every diagram of an architecture is a projection of one set of
//! records ([ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)):
//!
//! - [`ids`]: [`ElementId`], stable `<prefix>:<key>` ids built from natural keys, and
//!   [`mermaid_id`];
//! - [`model`]: the records ([`ArchModel`] and its parts), every one proven by [`Evidence`];
//! - [`facts`]: what the detectors return ([`Facts`]), which `gitaverse-arch-detect` assembles;
//! - [`tone`]: which of the ten kinds colours a part ([`Tone`], [`tone_of`]), for the app and
//!   the export alike;
//! - [`canonical`]: [`canonicalize`], [`validate`] and [`guard_matched`];
//! - [`document`]: the saved [`ArchDocument`], overrides, export preferences, [`carry_flows`],
//!   [`same_architecture`] and [`summary`];
//! - [`diff`](mod@diff): [`diff()`] and [`with_removed`], what is new, changed or removed between two
//!   models, [`changes`], the same with the flows found by Claude never counted, and
//!   [`list_change`], what a list attribute gained and lost;
//! - [`names`]: [`with_names`], the names of a model's parts in place of their ids in a value
//!   of the diff.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

pub mod canonical;
pub mod diff;
pub mod document;
pub mod facts;
pub mod ids;
pub mod model;
pub mod names;
pub mod tone;

pub use crate::canonical::{
    MAX_MATCHED_CHARS, REDACTED_MATCH, canonicalize, guard_matched, validate,
};
pub use crate::diff::{
    AttrChange, Change, DiffCounts, ListChange, ModelDiff, Status, changes, diff, list_change,
    with_removed,
};
pub use crate::document::{
    ArchDocument, ArchSummary, ExportPrefs, ExportSections, Override, apply_overrides, carry_flows,
    same_architecture, summary,
};
pub use crate::facts::{
    DepFact, DepKind, DeployableFact, Ecosystem, EntityFact, EntrypointFact, EnvNameFact,
    EnvSource, Facts, FieldFact, FileRole, HostingFact, ImageFact, JobFact, PackageFact,
    PipelineFact, ProcessFact, ServiceFact, SourceFile, StepFact, TreeEntry, UseFact, UseVia,
    Wanted,
};
pub use crate::ids::{CUT_KEY_LEN, ElementId, ElementKind, MAX_KEY_LEN, mermaid_id};
pub use crate::model::{
    Actor, ActorKind, ArchModel, BranchKind, Component, ComponentKind, Confidence, ConfigKey,
    Container, ContainerKind, Coverage, Cut, Deployment, Entity, EntitySource, Entrypoint,
    EntrypointKind, EnvKind, Environment, Evidence, External, ExternalCategory, Field, FieldRef,
    Flow, FlowBranch, FlowKind, FlowStep, Gate, Job, JobKind, LineSpan, MODEL_VERSION, Note,
    NoteKind, Origin, Pipeline, PipelineSystem, Relation, RelationKind, SCHEMA, StepKind, System,
    Trigger, TriggerKind,
};
pub use crate::names::{looked_for, with_names};
pub use crate::tone::{Tone, layer_tone, tone_of, tone_of_container, tone_of_external};

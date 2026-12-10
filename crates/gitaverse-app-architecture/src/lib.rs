//! Gitaverse Architecture (layer L3, Rust addition;
//! [ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)): the
//! architecture of a repository or a folder, over the pure crates `gitaverse-arch-model`,
//! `gitaverse-arch-detect` and `gitaverse-arch-export`.
//!
//! [`ArchitectureService`] reads a folder's tree through the ports, runs discovery on the
//! blocking pool, reads and writes the saved model [`SAVED_PATH`] (only when asked), plans and
//! writes the Mermaid export (only when asked) and reads the cited lines of an evidence. From a
//! repository's history it reads the model at a commit (through a bounded cache of models in the
//! app's documents), the revisions the Since control offers, the age of each young part, and
//! excerpts at a commit; for the folder home it summarises several folders. Nothing leaves the
//! computer.
//!
//! The model crate is re-exported as [`model`], so the layers above (the facade, the API group,
//! the bridge) name the model through this crate and need no edge of their own to a pure crate.
//! The records that cross the API ([`Phase`], [`SavedFile`], [`Discovered`], [`ExportChoice`],
//! [`ExportChange`], [`ExportFile`], [`ExportPlan`], [`Excerpt`], [`DiscoveredAt`], [`RevInfo`],
//! [`Ages`], [`FirstSeen`], [`RootSummary`], [`SummarySource`], [`Drift`]) are returned as they
//! are, and [`Baselines`] as plain records; no type of the export crate is part of this crate's
//! public surface.

pub use gitaverse_arch_model as model;

mod ages;
mod barrier;
mod baselines;
mod cache;
mod commit;
mod excerpt;
mod export;
mod paths;
mod records;
mod service;
mod summary;
mod walk;

pub use crate::records::{
    Ages, Baselines, Discovered, DiscoveredAt, Drift, Excerpt, ExportChange, ExportChanges,
    ExportChoice, ExportFile, ExportPlan, ExportRequest, FirstSeen, MAX_SINCE_CHARS, Phase,
    Progress, RevInfo, RootSummary, SavedFile, SummarySource,
};
pub use crate::service::{ArchSettingsSource, ArchitectureDeps, ArchitectureService, SAVED_PATH};

#[cfg(test)]
mod fs_tests;
#[cfg(test)]
mod git_tests;
#[cfg(test)]
mod tests;

//! Gitaverse Architecture (layer L3, Rust addition;
//! [ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)): the
//! architecture of a repository or a folder, over the pure crates `gitaverse-arch-model`,
//! `gitaverse-arch-detect` and `gitaverse-arch-export`.
//!
//! [`ArchitectureService`] reads a folder's tree through the ports, runs discovery on the
//! blocking pool, reads and writes the saved model [`SAVED_PATH`] (only when asked), plans and
//! writes the Mermaid export (only when asked) and reads the cited lines of an evidence. It
//! lists, stats and reads several folders and files at once, within limits every scan shares,
//! and decides on each in order, so the model is the one of reading them one by one; a folder
//! whose files did not change since its last model was kept (the fingerprint of the tree, the
//! rules and the files' stats) is not read again. From a
//! repository's history it reads the model at a commit (through a bounded cache of models in the
//! app's documents), the revisions the Since control offers, the age of each young part, the
//! commit that removed each part of a baseline, and excerpts at a commit; for the folder home it summarises several folders. Nothing leaves the
//! computer, except for flows with Claude.
//!
//! Flows with Claude (ADR-0009, "Flows with Claude"): [`ArchitectureService::prepare_flows`]
//! chooses evidence windows of the repository's source code, renders and scans the prompt and
//! asks for consent before every request the cache does not answer;
//! [`ArchitectureService::run_flows`] sends it once through the
//! `ModelGateway` of `gitaverse-app-analysis`, verifies the answer against the model and caches
//! it; [`ArchitectureService::cached_flows`] finds the newest result again. Git repositories
//! only, and only while "Analyse with Claude" is turned on.
//!
//! The model crate is re-exported as [`model`], so the layers above (the facade, the API group,
//! the bridge) name the model through this crate and need no edge of their own to a pure crate.
//! The records that cross the API ([`Phase`], [`SavedFile`], [`Discovered`], [`ExportChoice`],
//! [`ExportChange`], [`ExportFile`], [`ExportPlan`], [`Excerpt`], [`DiscoveredAt`], [`RevInfo`],
//! [`Ages`], [`FirstSeen`], [`Removals`], [`RemovedBy`], [`RootSummary`], [`SummarySource`],
//! [`Drift`], [`FlowsPlan`],
//! [`WindowRef`], [`FlowsResult`], [`FlowsDropped`], [`CachedFlows`]) are returned as they are,
//! and [`Baselines`] as plain records; no type of the export crate is part of this crate's
//! public surface. The flows prompt's fixed parts are exported ([`FLOWS_PROMPT_VERSION`],
//! [`FLOWS_SYSTEM_RULES`], [`FLOWS_SYSTEM_TASK`], [`FLOWS_SCHEMA`]) as `gitaverse-app-analysis`
//! exports its own, for the command-line bound of the Claude Code backend.

pub use gitaverse_arch_model as model;

mod ages;
mod ahead;
mod barrier;
mod baselines;
mod cache;
mod commit;
mod excerpt;
mod export;
mod fingerprint;
mod flows;
mod paths;
mod records;
mod removals;
mod service;
mod slots;
mod summary;
mod walk;

pub use crate::flows::{
    CachedFlows, FLOWS_PROMPT_VERSION, FLOWS_SCHEMA, FLOWS_SYSTEM_RULES, FLOWS_SYSTEM_TASK,
    FlowsDropped, FlowsPlan, FlowsResult, WindowRef,
};
pub use crate::records::{
    Ages, Baselines, Discovered, DiscoveredAt, Drift, Excerpt, ExportChange, ExportChanges,
    ExportChoice, ExportFile, ExportPlan, ExportRequest, FirstSeen, MAX_SINCE_CHARS, Phase,
    Progress, Removals, RemovedBy, RevInfo, RootSummary, SavedFile, SummarySource,
};
pub use crate::service::{ArchSettingsSource, ArchitectureDeps, ArchitectureService, SAVED_PATH};

#[cfg(test)]
mod fakes_tests;
#[cfg(test)]
mod fs_tests;
#[cfg(test)]
mod git_tests;
#[cfg(test)]
mod tests;

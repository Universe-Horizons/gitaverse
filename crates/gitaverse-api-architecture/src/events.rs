//! The event markers of the `architecture` group (rust-coding-standards.md §14.2).

use gitaverse_api::api_event;

use crate::schemas::{ArchitectureFlowsProgressPayload, ArchitectureProgressPayload};

api_event! {
    /// `architecture.progress`: the phase a discovery reached and the files it has seen.
    pub ArchitectureProgress = "architecture.progress" (ArchitectureProgressPayload);
    /// `architecture.flows.progress`: the phase a flows run reached (the analysis run's phases).
    pub ArchitectureFlowsProgress = "architecture.flows.progress" (ArchitectureFlowsProgressPayload);
}

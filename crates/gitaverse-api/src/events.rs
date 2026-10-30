//! One marker type per event of the read and app-state groups (TS `ApiEvents`):
//! `client.on::<RepoChanged>(..)` (rust-coding-standards.md §14.2).

use crate::schemas::{
    AppstateChangedPayload, GraphProgressPayload, GraphReplacedPayload, LogRecordDto,
    RegistryChangedPayload, RepoChangedPayload, RepoDegradedPayload,
};

crate::api_event! {
    /// `repo.changed`: areas of a repository changed (scoped to its watchers, coalesced).
    pub RepoChanged = "repo.changed" (RepoChangedPayload);
    /// `repo.degraded`: a repository's session does less than usual (scoped).
    pub RepoDegraded = "repo.degraded" (RepoDegradedPayload);
    /// `graph.replaced`: a graph handle was replaced after refs changed (scoped).
    pub GraphReplaced = "graph.replaced" (GraphReplacedPayload);
    /// `graph.progress`: rows were loaded into a handle (scoped, throttled).
    pub GraphProgress = "graph.progress" (GraphProgressPayload);
    /// `registry.changed`: a repository was opened or closed (everyone).
    pub RegistryChanged = "registry.changed" (RegistryChangedPayload);
    /// `log`: a log record at or above the host's level (everyone).
    pub Log = "log" (LogRecordDto);
    /// `appstate.changed`: app-state keys changed (everyone).
    pub AppstateChanged = "appstate.changed" (AppstateChangedPayload);
}

//! The plain session types other modules use (port of the trivial records of
//! `session/session-types.ts`, `session/repo-lock.ts` and `session/commit-graph-maintenance.ts`).
//! Ported by the wave 4 scaffold so the dependent modules can start; the session porter owns
//! them.

use gitaverse_domain::{ChangeArea, Generations};
use gitaverse_kernel::AppError;
use serde::{Deserialize, Serialize};

/// How visible a session is to the user; drives refresh pausing and resource weights
/// (TS `SessionVisibility`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionVisibility {
    /// Shown in the focused window.
    Visible,
    /// Open but not shown (window hidden or another tab).
    Hidden,
    /// Kept open in the background (git-dir-only watching).
    Background,
}

/// Why a `repo.changed` event was emitted (TS `RefreshCause`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefreshCause {
    /// A file watcher reported a change.
    Watcher,
    /// One of our commands changed the repository.
    Command,
    /// The host asked for a refresh.
    Manual,
}

/// Payload of `repo.changed`: the areas whose generations moved; the caches of those areas were
/// invalidated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoChanged {
    /// The areas that changed.
    pub areas: Vec<ChangeArea>,
    /// The session's generations after the change.
    pub generations: Generations,
    /// What triggered the refresh.
    pub cause: RefreshCause,
}

/// Events of a repository session's bus (TS `RepoEventMap`; the TS event names are in the
/// variant docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoEvent {
    /// `repo.changed`.
    Changed(RepoChanged),
    /// `repo.degraded`: the session reduced its work (untracked files above the threshold,
    /// watcher unavailable).
    Degraded {
        /// Why.
        reason: String,
    },
    /// `refresh.failed`: a background refresh read failed (never emitted for cancellations).
    RefreshFailed {
        /// The failure.
        error: AppError,
    },
    /// `repo.visibilityChanged`: `set_visibility` changed the visibility.
    VisibilityChanged {
        /// The new visibility.
        visibility: SessionVisibility,
    },
}

impl RepoEvent {
    /// The TypeScript event name (`repo.changed`, `repo.degraded`, `refresh.failed`,
    /// `repo.visibilityChanged`).
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Changed(_) => "repo.changed",
            Self::Degraded { .. } => "repo.degraded",
            Self::RefreshFailed { .. } => "refresh.failed",
            Self::VisibilityChanged { .. } => "repo.visibilityChanged",
        }
    }
}

/// Observable state of a repository lock (TS `RepoLockState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoLockState {
    /// Active snapshot and worktree readers.
    pub readers: usize,
    /// Whether a writer holds the lock.
    pub writer: bool,
    /// Callers waiting for the lock (readers and writers).
    pub queued: usize,
}

/// Events of a repository lock (TS `RepoLockEvents`); a `WriteEnd` follows every `WriteStart`,
/// also when the write fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoLockEvent {
    /// `writeStart`: a writer acquired the lock.
    WriteStart {
        /// The areas the write may change.
        touches: Vec<ChangeArea>,
    },
    /// `writeEnd`: the writer released the lock; the areas are refreshed.
    WriteEnd {
        /// The areas the write may have changed.
        touches: Vec<ChangeArea>,
    },
}

/// What `CommitGraphMaintenance::ensure` found (TS `CommitGraphState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitGraphState {
    /// The repository has a commit-graph.
    Present,
    /// A background write is running.
    Scheduled,
    /// Shallow repository, or an engine without `MaintenancePort`.
    Unsupported,
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::{ErrorCode, Message};
    use serde_json::json;

    #[test]
    fn enums_serialise_as_the_typescript_strings() {
        assert_eq!(
            serde_json::to_value([
                SessionVisibility::Visible,
                SessionVisibility::Hidden,
                SessionVisibility::Background
            ])
            .unwrap(),
            json!(["visible", "hidden", "background"])
        );
        assert_eq!(
            serde_json::to_value([
                RefreshCause::Watcher,
                RefreshCause::Command,
                RefreshCause::Manual
            ])
            .unwrap(),
            json!(["watcher", "command", "manual"])
        );
        assert_eq!(
            serde_json::to_value([
                CommitGraphState::Present,
                CommitGraphState::Scheduled,
                CommitGraphState::Unsupported
            ])
            .unwrap(),
            json!(["present", "scheduled", "unsupported"])
        );
    }

    #[test]
    fn records_use_the_typescript_keys() {
        let changed = RepoChanged {
            areas: vec![ChangeArea::OpState],
            generations: Generations::zero(),
            cause: RefreshCause::Command,
        };
        let v = serde_json::to_value(&changed).unwrap();
        assert_eq!(v["areas"], json!(["opState"]));
        assert_eq!(v["generations"]["opState"], 0);
        assert_eq!(v["cause"], "command");
        assert_eq!(
            serde_json::to_value(RepoLockState::default()).unwrap(),
            json!({ "readers": 0, "writer": false, "queued": 0 })
        );
    }

    #[test]
    fn events_carry_the_typescript_names() {
        let names: Vec<&str> = [
            RepoEvent::Changed(RepoChanged {
                areas: vec![],
                generations: Generations::zero(),
                cause: RefreshCause::Manual,
            }),
            RepoEvent::Degraded {
                reason: "watcher".to_owned(),
            },
            RepoEvent::RefreshFailed {
                error: AppError::new(ErrorCode::Io, Message::new("test.refresh", "refresh")),
            },
            RepoEvent::VisibilityChanged {
                visibility: SessionVisibility::Hidden,
            },
        ]
        .iter()
        .map(RepoEvent::name)
        .collect();
        assert_eq!(
            names,
            [
                "repo.changed",
                "repo.degraded",
                "refresh.failed",
                "repo.visibilityChanged"
            ]
        );
    }
}

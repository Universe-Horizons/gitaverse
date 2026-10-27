//! The event markers of the rewrite group (rust-coding-standards.md §14.2).

use gitaverse_api::api_event;

use crate::dtos::OperationChangedPayload;

api_event! {
    /// `operation.changed`: the in-progress banner of a repository changed (an operation
    /// started, stopped, moved on or ended: `banner.kind` is `none` then). Sent to the
    /// connections watching the repository.
    pub OperationChanged = "operation.changed" (OperationChangedPayload);
}

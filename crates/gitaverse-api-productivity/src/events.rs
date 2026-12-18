//! The event markers of the productivity group (rust-coding-standards.md §14.2). Settings,
//! profile, workspace, folder scan and notification events go to every connection; terminal
//! events go to the connections watching the terminal's repository.

use gitaverse_api::api_event;

use crate::schemas::{
    DeliveredNotificationDto, FoldersScanProgressPayload, ProfileChangedPayload,
    SettingsChangedPayload, TerminalClosedPayload, TerminalCwdPayload, TerminalDataPayload,
    TerminalExitedPayload, TerminalOpenedPayload, TerminalResizedPayload,
    WorkspacesBulkProgressPayload, WorkspacesChangedPayload,
};

api_event! {
    /// `settings.changed`.
    pub SettingsChanged = "settings.changed" (SettingsChangedPayload);
    /// `profile.changed`.
    pub ProfileChanged = "profile.changed" (ProfileChangedPayload);
    /// `workspaces.changed`.
    pub WorkspacesChanged = "workspaces.changed" (WorkspacesChangedPayload);
    /// `workspaces.bulkProgress`.
    pub WorkspacesBulkProgress = "workspaces.bulkProgress" (WorkspacesBulkProgressPayload);
    /// `notification.delivered`.
    pub NotificationDelivered = "notification.delivered" (DeliveredNotificationDto);
    /// `terminal.opened`.
    pub TerminalOpened = "terminal.opened" (TerminalOpenedPayload);
    /// `terminal.data`: output as a binary frame.
    pub TerminalData = "terminal.data" (TerminalDataPayload);
    /// `terminal.cwd`.
    pub TerminalCwd = "terminal.cwd" (TerminalCwdPayload);
    /// `terminal.resized`.
    pub TerminalResized = "terminal.resized" (TerminalResizedPayload);
    /// `terminal.exited`.
    pub TerminalExited = "terminal.exited" (TerminalExitedPayload);
    /// `terminal.closed`.
    pub TerminalClosed = "terminal.closed" (TerminalClosedPayload);
    /// `folders.scanProgress` (Rust addition, F-195): a running `folders.scan` that carries a
    /// `scanId`; sent to every connection.
    pub FoldersScanProgress = "folders.scanProgress" (FoldersScanProgressPayload);
}

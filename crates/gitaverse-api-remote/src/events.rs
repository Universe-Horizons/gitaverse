//! One marker type per event of the remote group (TS `RemoteEvents`):
//! `client.on::<CredentialRequested>(..)` (rust-coding-standards.md §14.2).
//! [`REMOTE_EVENT_NAMES`](crate::REMOTE_EVENT_NAMES) lists them in TS order.

use crate::schemas::{
    AutoFetchFailedPayload, AutoFetchFinishedPayload, AutoFetchStartedPayload,
    CredentialRequestDto, CredentialResolvedPayload, NetworkProgressPayload,
};

gitaverse_api::api_event! {
    /// `network.progress`: throttled progress of `fetch.run` and `clone.run` (scoped to the
    /// repository; a clone's progress goes to every connection).
    pub NetworkProgress = "network.progress" (NetworkProgressPayload);
    /// `credential.requested`: git asks for a credential (scoped to the repository; prompts
    /// without one go to every connection).
    pub CredentialRequested = "credential.requested" (CredentialRequestDto);
    /// `credential.resolved`: a prompt was answered, declined, timed out or cancelled
    /// (every connection).
    pub CredentialResolved = "credential.resolved" (CredentialResolvedPayload);
    /// `autoFetch.started`: a background fetch started (scoped).
    pub AutoFetchStarted = "autoFetch.started" (AutoFetchStartedPayload);
    /// `autoFetch.finished`: a background fetch finished (scoped).
    pub AutoFetchFinished = "autoFetch.finished" (AutoFetchFinishedPayload);
    /// `autoFetch.failed`: a background fetch failed (scoped).
    pub AutoFetchFailed = "autoFetch.failed" (AutoFetchFailedPayload);
}

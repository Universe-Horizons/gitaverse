//! Gitaverse `remote` method group (layer L5): the port of `packages/api-remote`
//! (`@gitaverse/api-remote`, module M-28). The methods of the 0.3 functionality: remotes, fetch
//! (with progress and undo), auto-fetch, pull, push (upstream creation, lease suggestion, tags,
//! remote deletion, commit-and-push), clone, the credential request flow, proxy and CA settings,
//! and LFS basics (features F-071 to F-080, F-084). The rules are rust-coding-standards.md §14.
//!
//! - `remote_methods(deps)` takes the remote services (anything implementing
//!   [`RemoteApiServices`]; `RemoteServices` of the application layer does), the sessions
//!   ([`RemoteSessions`], the host's `RepositoryRegistry`) and a clock that times the progress
//!   throttle.
//! - The credential event is `credential.requested` and its resolution `credential.resolved`;
//!   the answer is the method `credential.respond { requestId, answer }` where `answer` is
//!   `{ username?, password?, remember? }`, `{ accept }` (host keys) or `null` (decline). The
//!   wire carries the password as text; the handler makes it a `Secret`. Events never carry
//!   secrets.
//! - Progress: `fetch.run` and `clone.run` stream throttled `network.progress` events (first,
//!   phase changes and completion at once; others at most once per
//!   `ApiLimits::progress_throttle` with a trailing edge; messages in order, capped). `pull.run`
//!   and `push.run` progress is the pipeline's `op.progress` of the local group. The operation
//!   id is the request's correlation id.
//! - Event scope: events of a repository go to the connections watching it (`repos.open`);
//!   `clone.run` progress and credential prompts without a repository go to every connection.
//! - Results of commands are `{ opId, value, warnings, journalEntryId? }` with a typed `value`
//!   per method.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `remoteMethods`, `RemoteDeps`, `RemoteApiServices` | [`remote_methods`], [`RemoteDeps`], the trait [`RemoteApiServices`] (plus [`RemoteSessions`] for `Pick<RepositoryRegistry, 'get'>`) |
//! | `remoteMethodNames`, `remoteEventNames`, `remoteCommandKindMethods` | [`REMOTE_METHOD_NAMES`], [`REMOTE_EVENT_NAMES`], [`REMOTE_COMMAND_KIND_METHODS`] |
//! | `bridgeEvents` | [`bridge_events`] |
//! | `remoteDto`, `redactedText`, `redactedJson`, `toJson` | the [`dto`] module |
//! | `ProgressThrottle`, `maxProgressMessages`, `ProgressThrottleDeps` | [`ProgressThrottle`], [`MAX_PROGRESS_MESSAGES`], [`ProgressThrottleDeps`] |
//! | `remoteSchemas` (zod), `hasControl` | the parameter types with [`gitaverse_api::Validate`], the result and payload types, [`has_control`] |
//! | `RemoteMethods`, `RemoteEvents`, `RemoteCoreMethods`, `RemoteCoreEvents` | the marker types of [`methods`] and [`events`] |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

pub mod dto;
pub mod events;
mod group;
pub mod methods;
mod params;
mod progress;
mod schemas;
mod serde_util;

pub use group::{
    REMOTE_COMMAND_KIND_METHODS, REMOTE_EVENT_NAMES, REMOTE_METHOD_NAMES, RemoteApiServices,
    RemoteDeps, RemoteSessions, bridge_events, is_url_like, remote_methods,
};
pub use params::*;
pub use progress::{MAX_PROGRESS_MESSAGES, ProgressEmit, ProgressThrottle, ProgressThrottleDeps};
pub use schemas::*;

//! Gitaverse `local` method group (layer L5): the port of `packages/api-local`
//! (`@gitaverse/api-local`, module M-24): commands (`commands.run/list/cancel`), the undo journal
//! (`undo.*`), and one family of convenience methods per local service (`staging.*`,
//! `commit.*`, `branch.*`, `tag.*`, `stash.*`, `history.*`, `worktree.*`, `submodule.*`,
//! `ignore.*`, `init.*`, `hooks.*`, `signing.*`), plus the events `op.started`, `op.output`,
//! `op.progress`, `op.finished` and `journal.changed` (features F-028, F-040 to F-051, F-053,
//! F-055 to F-067). The rules are rust-coding-standards.md §14.
//!
//! The group depends only on `gitaverse-api` and the application layer, never on another
//! group, and does no I/O (`clippy.toml`).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `localMethods(deps)`, `LocalDeps` | [`local_methods`], [`LocalDeps`] (the journal and the sessions are the traits [`LocalJournal`] and [`LocalSessions`]) |
//! | `localMethodNames`, `localEventNames` | [`LOCAL_METHOD_NAMES`], [`LOCAL_EVENT_NAMES`] |
//! | `LocalMethods`, `LocalEvents`, `CoreMethods`, `CoreEvents` | the marker types of [`methods`] and [`events`] (`CoreMethods` is them plus `gitaverse_api::methods`) |
//! | `localSchemas.methods[name].params` | `<Marker>Params` ([`StagingStageParams`], ...), or `gitaverse_api::RepoIdParams` / `NoParams` |
//! | `localSchemas.commands[kind]`, `relativeShapes`, `nativeShapes` | `<Kind>Command` ([`StageCommand`], ...) and the method parameters; [`validate_command`], [`COMMAND_SCHEMA_KINDS`], [`COMMAND_SHAPE_FIELDS`] |
//! | `commandSpecParam` | [`CommandSpecParam`] (issues of the kind's schema reported under `params`) |
//! | `localSchemas.events` | the payload types ([`OpStartedPayload`], ...) |
//! | `localDto`, `toJson`, `redactedJson`, `redactedText` | the [`dto`] module |
//! | `commandKindMethods` | [`COMMAND_KIND_METHODS`], [`command_kind_method`] |
//! | `bridgeEvents` | [`bridge_events`] |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

pub mod dto;
pub mod events;
mod group;
mod method_names;
pub mod methods;
mod schemas;

pub use group::{
    LOCAL_EVENT_NAMES, LOCAL_METHOD_NAMES, LocalDeps, LocalJournal, LocalSessions, bridge_events,
    local_methods,
};
pub use method_names::{COMMAND_KIND_METHODS, command_kind_method};
pub use schemas::rules;
pub use schemas::*;

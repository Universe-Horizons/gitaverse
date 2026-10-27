//! Gitaverse `rewrite` method group (layer L5): the port of `packages/api-rewrite`
//! (`@gitaverse/api-rewrite`, module M-32): merge (fast-forward, squash, preview), rebase (plain,
//! interactive plans, reword and drop from the graph, ranges), cherry-pick (single, multi,
//! through a plan), the in-progress banner with Continue / Skip / Abort, and conflicts (list,
//! stages, parsed file model, take a side, resolve, mark resolved, external merge tool).
//! Features F-085, F-087 to F-093.
//!
//! The rules every API crate follows are in rust-coding-standards.md §14. The group depends
//! only on `gitaverse-api` and the application layer, never on another group.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `rewriteMethods(deps)`, `RewriteDeps` (`{ services, sessions, logger? }`) | [`rewrite_methods`], [`RewriteDeps`] (`services`, `sessions`; logging is `tracing`) |
//! | `RewriteApiServices` (a `Pick` of six services) | the [`RewriteApiServices`] trait (one flat trait), implemented by `RewriteServices` |
//! | `sessions: Pick<RepositoryRegistry, 'get' \| 'list' \| 'events'>` | the [`RewriteSessions`] trait, implemented by every `ReadRegistry` |
//! | `OperationStateService.watch` (a `Release`) | [`RewriteApiServices::watch_banner`] returning a [`BannerWatchHandle`] (`run(cancel)`, `release()`) |
//! | `bridgeBanner(deps, sink)` | [`bridge_banner`] returning a [`BannerBridge`] whose `run(cancel)` the caller spawns; the group runs it as a server task |
//! | `rewriteMethodNames`, `rewriteEventNames` | [`REWRITE_METHOD_NAMES`], [`REWRITE_EVENT_NAMES`] |
//! | `rewriteCommandKindMethods` | [`REWRITE_COMMAND_KIND_METHODS`], [`rewrite_command_kind_method`] |
//! | `rewriteDto`, `redactedText` | the [`dto`] module, [`dto::redacted_text`] |
//! | `rewriteSchemas` (zod), `hasControl` | the parameter types (serde plus `Validate`) and DTO types at the root, [`has_control`] |
//! | `RewriteMethods`, `RewriteEvents`, `RewriteCoreMethods`, `RewriteCoreEvents` | the markers of [`methods`] and [`events`] |
//!
//! Design notes of the TS barrel that still hold:
//!
//! 1. Banner events: `operation.changed { repoId, banner }` goes to the connections watching
//!    the repository whenever the banner changes (`banner.kind` is `none` when the operation
//!    ends). The first banner of a repository is sent only when an operation is already in
//!    progress; `operation.state` answers the banner on demand.
//! 2. Plans on the wire are `PlanEntryDto` lists. `rebase.plan` and `cherryPick.plan` answer
//!    `{ entries, todo, range?, plain }`; the client edits entries and sends them back to
//!    `rebase.run { plan }` / `cherryPick.runPlan`. `rebase.todo` validates entries and renders
//!    the git todo; `rebase.parseTodo` reads one (abbreviated ids are refused). A rebase without
//!    `plan` is a plain rebase of `range`.
//! 3. `conflicts.resolve` takes `{ kind: 'ours' | 'theirs' | 'delete' | 'text', ... }`; the
//!    3-pane editor assembles the merged text on the client and sends it as `text`.
//! 4. `conflicts.launchTool` accepts a program name or an absolute path and an argument list,
//!    never a shell string.
//! 5. Gitflow (F-069) and conflict prevention (F-098) belong to the productivity group; their
//!    command kinds map to `None` in [`REWRITE_COMMAND_KIND_METHODS`].
//! 6. Command results are `{ opId, value, warnings, journalEntryId? }` ([`CommandResultDto`])
//!    with a typed `value` per method.
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

mod bridge;
pub mod dto;
mod dtos;
pub mod events;
mod group;
mod method_names;
pub mod methods;
mod params;
mod services;

pub use bridge::{BannerBridge, bridge_banner};
pub use dtos::*;
pub use group::{REWRITE_EVENT_NAMES, REWRITE_METHOD_NAMES, RewriteDeps, rewrite_methods};
pub use method_names::{REWRITE_COMMAND_KIND_METHODS, rewrite_command_kind_method};
pub use params::*;
pub use services::{BannerWatchHandle, RewriteApiServices, RewriteSessions, ServiceFuture};

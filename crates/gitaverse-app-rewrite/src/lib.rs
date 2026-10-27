//! Gitaverse application layer (L3), rewrite services: merge, squash merge, rebase, interactive
//! rebase, cherry-pick, conflicts, the in-progress operation, conflict prevention, git-flow and
//! the undo extension (features F-069, F-085 to F-093, F-095, F-096, F-098 to F-100).
//!
//! Port of `packages/application/src/rewrite` (TS module M-31). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-queries`,
//! `gitaverse-app-session` (the TS imports of `../<module>/index.js`), and only on their public
//! items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `rewriteCommandKinds`, `RewriteCommandKind` | [`REWRITE_COMMAND_KINDS`] (command types are strings) |
//! | `RewriteCommandParams`, `RewriteCommandResults`, `RewriteHandler<K>` | the associated types of the commands crate's `CommandHandler`; the handlers are registered erased |
//! | `createRewriteHandlers(deps)`, `rewriteHandlers` | [`create_rewrite_handlers`], [`rewrite_handlers`] |
//! | `RewritePorts`, `RewritePortsSource` (an engine or a function), `enginePortsSource`, `rewritePortsOf` | [`RewritePorts`], [`RewritePortsSource`] (`Fixed` or `Lookup`), [`engine_ports_source`], [`rewrite_ports_of`] |
//! | the port shapes of `ports.ts` (`MergePort`, `ConflictEntry`, ...) | the `gitaverse-ports` traits and records, re-exported here |
//! | `RebasePlan` (`move`, `fromTodo(text, o?)`, `planMessagePrefix`) | [`RebasePlan`] (`move_entry`, `from_todo(text, &o)`), [`PLAN_MESSAGE_PREFIX`] |
//! | the services (`MergeService`, ...), `RewriteFacade`, `createRewriteServices` | same names over an `Arc<CommandExecutor>`, [`create_rewrite_services`] |
//! | `continue` (a Rust keyword) on the services | `continue_operation` |
//! | `OperationStateService.watch`, `ConflictPreventionService.attach` (return a `Release`, read with `void` promises) | return a [`BannerWatch`] / [`PreventionWatch`] whose `run(cancel)` the host spawns and `release()` stops (libraries never spawn) |
//! | options records extending `RunOptions`/`CallOptions` | a `run: RunOptions` / `call: CallOptions` field |
//! | `OperationKind \| 'none'` | [`RewriteOperation`] |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`. The design notes of the
//! TS barrel (`rewrite/index.ts`) still hold; note 10 in short: merge, rebase, cherry-pick,
//! fast-forward and squash merge do not list `index` in `touches` (the pipeline would record
//! the index tree after the command, which fails on unmerged paths); the handlers record the
//! index tree before the command themselves (`index_before`) and request the `index` refresh
//! separately.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4).

#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        clippy::many_single_char_names,
        reason = "plain emptiness assertions and the one-letter names of the TS suites"
    )
)]

mod handlers;
mod internal;
mod plan;
mod ports;
mod rewrite_services;
mod services;
mod types;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod faults_tests;
#[cfg(test)]
mod handlers_gitflow_tests;
#[cfg(test)]
mod handlers_merge_tests;
#[cfg(test)]
mod handlers_ops_tests;
#[cfg(test)]
mod handlers_rebase_tests;
#[cfg(test)]
mod internal_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod services_tests;
#[cfg(test)]
mod types_tests;
#[cfg(test)]
mod undo_tests;

pub use gitaverse_ports::{
    CherryPickOptions, CherryPickPort, ConflictEntry, ConflictEntryType, ConflictPort,
    ConflictStages, FastForwardMode, MergeMessage, MergeOptions, MergeOutcome, MergePort,
    MergePreview, MergeToolCommand, MergeToolPort, MergeToolResult, RebaseCommitAction, RebasePort,
    RebaseStartOptions, RebaseTodoItem, SequenceOutcome, SequencerPort, SequencerState,
    StageContent, StageInfo, StopReason, StoppedOutcome,
};
pub use handlers::{RewriteHandlerDeps, create_rewrite_handlers, rewrite_handlers};
pub use internal::sides::ConflictSides;
pub use plan::{
    ExpandOid, FixupOptions, FromTodoOptions, PLAN_MESSAGE_PREFIX, PlanCommit, RebasePlan,
};
pub use ports::{
    ConflictTakeSide, RewritePorts, RewritePortsLookup, RewritePortsSource, engine_ports_source,
    rewrite_ports_of,
};
pub use rewrite_services::{RewriteServices, RewriteServicesDeps, create_rewrite_services};
pub use services::conflict_prevention::{
    ConflictPreventionDeps, ConflictPreventionService, ErrorListener, PreventionOptions,
    PreventionReport, PreventionStatus, PreventionTarget, PreventionWatch, PreventionWatchOptions,
    ReportListener, match_targets,
};
pub use services::conflicts::{
    CONFLICT_PARSE_MAX_BYTES, ConflictFileView, ConflictList, ConflictResolution, ConflictService,
};
pub use services::facade::{RewriteFacade, RewriteServiceDeps};
pub use services::gitflow::{GitflowBranch, GitflowFinishOptions, GitflowService};
pub use services::merge::{
    MergeAnalysis, MergeAnalyzeOptions, MergeRequest, MergeService, SquashMergeService,
};
pub use services::operation_state::{
    BannerActions, BannerListener, BannerProgress, BannerWatch, OperationBanner,
    OperationStateService, banner_of, same_banner,
};
pub use services::rebase::{
    CherryPickRequest, CherryPickService, RebasePlanOptions, RebaseRunOptions, RebaseService,
};
pub use services::undo::{
    RewriteUndoDeps, RewriteUndoResult, RewriteUndoService, RewriteUndoStep, decide_rewrite_undo,
};
pub use types::{
    AbortResult, CherryPickParams, CherryPickResult, ConflictSummary, FastForwardParams,
    GitflowConfig, GitflowFinishParams, GitflowFinishResult, GitflowInitParams, GitflowInitResult,
    GitflowKind, GitflowPrefixes, GitflowStartParams, GitflowStartResult, MarkResolvedParams,
    MergeParams, PlanCommitEntry, PlanEntry, REWRITE_COMMAND_KINDS, RebaseParams, RebaseRange,
    ResolveParams, ResolvedContent, ResolvedResult, RewriteHead, RewriteOperation, RewriteOutcome,
    RewriteRefChange, RewriteStatus, RewriteTarget, SequenceResult, SequenceStatus,
    SequencerParams, SquashMergeParams, StagedIndex, TakeSideParams,
};

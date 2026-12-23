//! Gitaverse application layer (L3), local services: the 0.2 command handlers (staging, commit,
//! branches, tags, stash, reset, worktrees, submodules, ignore, hooks) and their facades
//! (features F-028, F-040–F-048, F-051, F-053, F-055–F-063, F-065–F-067, F-044).
//!
//! Port of `packages/application/src/local` (TS module M-20). The TypeScript package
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
//! | `LocalCommandParams[K]`, `LocalCommandResults[K]` | one params and one result type per kind ([`CommitParams`], [`BranchCreateResult`], ...); results with TS `undefined` are `()` |
//! | `LocalHandler<K>` | not ported: each handler implements `gitaverse_app_commands::CommandHandler` with its own associated types |
//! | `localHandlers(deps)`, `localCommandKinds` | [`local_handlers`], [`LOCAL_COMMAND_KINDS`] |
//! | `initTemplates` | [`INIT_TEMPLATES`] ([`InitTemplates`]) |
//! | `previewTrailers`, `stripTemplateComments` | [`preview_trailers`], [`strip_template_comments`] |
//! | service option bags (`opts: { force?: boolean }`) | `*Request` structs ([`BranchCreateRequest`], ...) |
//! | `TagService.move` | [`TagService::move_to`] (`move` is a keyword) |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! - [`local_internal`]: the path conversion of the services (TS `internal/paths.ts`), the undo
//!   building blocks of the handlers (TS `internal/undo.ts`), the ignore-file helpers
//!   (`ignoreTarget`, `appendIgnoreLine`), `yearOf`, the template renderers and
//!   `coAuthorToken`. Outside the TS barrel; public for the ported tests (integration tests,
//!   `tests/`), which TS imports from the module's internal files.
//!
//! The test fixtures that the tests of files import from this module (`__fixtures__/unit.ts`,
//! `__fixtures__/checks.ts`) are ported into `gitaverse_application_testing::local` (feature
//! `local`).

#[macro_use]
mod handlers;
mod init_service;
mod init_templates;
mod local_services;
mod paths;
mod published;
mod services;
mod support;
mod trailers;
mod types;
mod undo;
mod worktree_loss;

pub use handlers::{LOCAL_COMMAND_KINDS, LocalHandlerDeps, local_handlers};
pub use init_service::{
    InitOptions, InitResult, InitService, InitServiceDeps, LicenceChoice, ReadmeChoice,
    TemplateNames,
};
pub use init_templates::{INIT_TEMPLATES, InitTemplates};
pub use local_services::{LocalInitDeps, LocalServices, LocalServicesDeps, create_local_services};
pub use services::{
    ApplyPatchRequest, BranchCreateRequest, BranchService, CheckoutRequest, CleanRequest,
    CommitRequest, CommitService, CommitServiceDeps, CommitTemplateSource, CommitTemplateView,
    DiscardInput, DiscardRequest, HistorySafetyService, HooksService, HooksView, IgnoreService,
    LocalServiceDeps, RevertRequest, SelectionOptions, StagingService, StashPushRequest,
    StashService, SubmoduleAddRequest, SubmoduleService, SubmoduleUpdateRequest, TagCreateRequest,
    TagService, WorktreeAddRequest, WorktreeRemoveRequest, WorktreeService,
};
pub use trailers::{preview_trailers, strip_template_comments};
pub use types::*;

/// Helpers outside the TS barrel (TS `local/internal/*` and single exports of handler and
/// template files that the TS tests import directly). Public for the ported tests and for
/// custom handlers that need the same undo building blocks.
pub mod local_internal {
    pub use crate::handlers::ignore::{IgnoreTarget, append_ignore_line, ignore_target};
    pub use crate::init_service::year_of;
    pub use crate::init_templates::{render_gitignore, render_licence};
    pub use crate::paths::{to_repo_relative, to_repo_relative_list, to_repo_relative_vec};
    pub use crate::trailers::CO_AUTHOR_TOKEN;
    pub use crate::undo::{
        ExpectedHead, StashSlot, check_backup, expect_head, expect_ref, expect_snapshot_head,
        move_head_commit, restore_index, restore_worktree, rewrite_stash_list,
    };
}

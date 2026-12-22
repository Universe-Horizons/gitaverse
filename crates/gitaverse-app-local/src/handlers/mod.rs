//! Every 0.2 local command handler (one per command kind; port of `local/handlers/index.ts`,
//! `handler.ts` and `deps.ts`).
//!
//! TS types the handlers as `LocalHandler<K>` over the maps `LocalCommandParams` and
//! `LocalCommandResults`; in Rust each handler implements [`CommandHandler`] with its own
//! parameter and result types (the associated types), and [`local_handlers`] returns them erased
//! for a `CommandRegistry`.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{AnyCommandHandler, Warning};
use gitaverse_app_queries::PublishedStateService;
use gitaverse_kernel::{BoxFuture, Result};
use gitaverse_ports::FileSystemPort;

/// The constant members of a local handler: the command type, `Local`, undoable (default) and
/// the cancellation class (default `QueuedOnly`).
macro_rules! local_meta {
    ($type:literal) => {
        local_meta!($type, true, QueuedOnly);
    };
    ($type:literal, $undoable:expr, $cancel:ident) => {
        fn command_type(&self) -> &str {
            $type
        }

        fn category(&self) -> gitaverse_app_commands::CommandCategory {
            gitaverse_app_commands::CommandCategory::Local
        }

        fn undoable(&self) -> bool {
            $undoable
        }

        fn cancellable(&self) -> gitaverse_app_commands::CancellationClass {
            gitaverse_app_commands::CancellationClass::$cancel
        }
    };
}

/// `preconditions` without checks of its own (TS `noWarnings`).
macro_rules! no_preconditions {
    () => {
        fn preconditions<'a>(
            &'a self,
            _ctx: &'a gitaverse_app_commands::CommandContext,
            _params: &'a Self::Params,
        ) -> gitaverse_kernel::BoxFuture<
            'a,
            gitaverse_kernel::Result<Vec<gitaverse_app_commands::Warning>>,
        > {
            crate::handlers::no_warnings()
        }
    };
}

pub(crate) mod branch;
pub(crate) mod commit;
pub(crate) mod history;
pub(crate) mod hooks;
pub(crate) mod ignore;
pub(crate) mod staging;
pub(crate) mod stash;
pub(crate) mod submodule;
pub(crate) mod tag;
pub(crate) mod worktree;

/// `Ok(vec![])` for handlers without preconditions of their own.
pub(crate) fn no_warnings<'a>() -> BoxFuture<'a, Result<Vec<Warning>>> {
    Box::pin(std::future::ready(Ok(Vec::new())))
}

/// Collaborators the local command handlers need besides the command context (TS
/// `LocalHandlerDeps`).
#[derive(Clone)]
pub struct LocalHandlerDeps {
    /// Reads and writes ignore files (`.gitignore`, `.git/info/exclude`).
    pub fs: Arc<dyn FileSystemPort>,
    /// Published-commit check for the amend/reset warnings (default: a new service).
    pub published: Option<Arc<PublishedStateService>>,
}

impl LocalHandlerDeps {
    /// Deps over `fs` with a new published-state service.
    pub fn new(fs: Arc<dyn FileSystemPort>) -> Self {
        Self {
            fs,
            published: None,
        }
    }

    fn published(&self) -> Arc<PublishedStateService> {
        self.published
            .clone()
            .unwrap_or_else(|| Arc::new(PublishedStateService::default()))
    }
}

impl fmt::Debug for LocalHandlerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalHandlerDeps")
            .field("published", &self.published.is_some())
            .finish_non_exhaustive()
    }
}

/// The command kinds [`local_handlers`] covers: every Round 1 kind except signing (TS
/// `localCommandKinds`).
pub const LOCAL_COMMAND_KINDS: [&str; 41] = [
    "stage",
    "unstage",
    "stageHunks",
    "unstageHunks",
    "applyPatch",
    "discard",
    "clean",
    "revertHunkFromCommit",
    "restoreFromCommit",
    "commit",
    "commit.amendMessage",
    "branch.create",
    "branch.delete",
    "branch.rename",
    "branch.checkout",
    "branch.setUpstream",
    "tag.create",
    "tag.delete",
    "tag.rename",
    "tag.move",
    "stash.push",
    "stash.apply",
    "stash.pop",
    "stash.drop",
    "stash.applyPaths",
    "stash.rename",
    "reset",
    "revert",
    "worktree.add",
    "worktree.remove",
    "worktree.lock",
    "worktree.unlock",
    "worktree.prune",
    "submodule.add",
    "submodule.init",
    "submodule.update",
    "submodule.remove",
    "ignore.add",
    "ignore.stopTracking",
    "hooks.setHooksPath",
    "hooks.setEnabled",
];

/// The handlers of every local command kind, to register in a `CommandRegistry`. A function of
/// its collaborators (the ignore handlers write files, amend/reset check published commits).
pub fn local_handlers(deps: &LocalHandlerDeps) -> Vec<Arc<dyn AnyCommandHandler>> {
    let published = deps.published();
    let mut out: Vec<Arc<dyn AnyCommandHandler>> = staging::handlers();
    out.push(Arc::new(commit::CommitHandler {
        published: Arc::clone(&published),
    }));
    out.push(Arc::new(commit::AmendMessageHandler {
        published: Arc::clone(&published),
    }));
    out.extend(branch::handlers());
    out.extend(tag::handlers());
    out.extend(stash::handlers());
    out.push(Arc::new(history::ResetHandler { published }));
    out.push(Arc::new(history::RevertHandler));
    out.extend(worktree::handlers(&deps.fs));
    out.extend(submodule::handlers());
    out.push(Arc::new(ignore::IgnoreAddHandler {
        fs: Arc::clone(&deps.fs),
    }));
    out.push(Arc::new(ignore::StopTrackingHandler));
    out.extend(hooks::handlers());
    out
}

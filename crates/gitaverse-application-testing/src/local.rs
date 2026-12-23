//! Shared fixtures of the `local` module (feature `local`), ported from
//! `packages/application/src/local/__fixtures__`: [`unit_context`]/[`UnitContext`],
//! [`scripted_write`]/[`ScriptedWrite`], [`default_scenario`], [`DONE`] (`unit.ts`) and
//! [`expect_ok`], [`expect_err`], [`round_trip`] (`checks.ts`). Used by the tests of
//! `gitaverse-app-local` and `-files`. Owner: the porter of `gitaverse-app-local`.
//!
//! Differences from TypeScript:
//!
//! - TS builds the unit session with the root `createTestSession({ readModel, write })` of this
//!   crate, and the real-git stack with the root `openLocalStack`. This module predates the
//!   root `create_test_session`: it opens the session through a `RepositoryRegistry` over the
//!   in-memory read model (as `queries::session_of` does) and provides
//!   [`open_local_stack`]/[`LocalStack`] (TS `local-stack.ts`, re-exported at the crate root)
//!   on `commands::real_git_engine`; the stack's clock is `RealClock` of
//!   `gitaverse-git-fixtures` (TS `realClock`, the root `real_clock`). [`visible_state`] is the
//!   root item.
//! - TS `ScriptedPort<P>` is a `Proxy`; here every write port has a scripted stub struct
//!   ([`ScriptedWorkingTree`], ...). Method names are the Rust ones (`apply_patch`), and the
//!   recorded arguments are owned copies (`calls_to("stage")[0].get::<PathSelection>(1)`).
//! - TS replaces read ports with `{ read: Partial<ReadEngine> }`; in Rust the context's engine is
//!   a plain struct of `Arc`s, so a test assigns `c.ctx.engine.status = Arc::new(...)`.
//! - `round_trip`'s hooks are synchronous closures (real-git checks read files with `std::fs`
//!   and run git synchronously).

#![allow(
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test fixtures: a broken fixture is a failed test"
)]

use std::fmt;
use std::future::Future;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{
    CommandContext, CommandExecutor, CommandExecutorDeps, CommandRegistry, CommandResult,
    CommandSpec, JournalEntry, OutputChunk, RunOptions, SnapshotStore, SnapshotStoreOptions,
    UndoBackupStrategy, UndoJournal, command_engine,
};
use gitaverse_app_local::{
    LocalHandlerDeps, LocalInitDeps, LocalServices, LocalServicesDeps, create_local_services,
    local_handlers,
};
use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_domain::{
    HeadState, Oid, Ref, RepoPath, RepoRelativePath, RepositoryInfo, Revspec, SignatureStatus,
    StashRef, Submodule, TreeEntry, Worktree,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{ObservableState, Repo};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, CancellationToken, Metrics, Result};
use gitaverse_ports::{
    ApplyPatchOptions, BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions,
    CheckoutOptions, CleanOptions, ClockPort, CommitGraphInfo, CommitGraphWriteOptions,
    CommitOptions, CommitPort, ExpectedOld, FileSystemPort, FileWatcherPort, GcOptions, GitEngine,
    HookInfo, HooksPort, MaintenancePort, NoopDisposer, PathSelection, PathSides, Pathspec,
    ReadTreeOptions, RefUpdatePort, ResetOptions, ResetPort, RevertOptions, RevertPort,
    StashApplyOptions, StashApplyPathsOptions, StashPort, StashPushOptions, SubmoduleAddOptions,
    SubmoduleDeinitOptions, SubmodulePort, SubmoduleUpdateOptions, TagCreateOptions, TagPort,
    UpdatableRef, UpstreamOptions, WorkingTreePort, WorktreeAddOptions, WorktreePort,
    WorktreeRemoveOptions, WriteEngine, WriteTreeOptions,
};
use gitaverse_testing::read_model::{
    FileChanges, InMemoryReadModel, ScenarioBuilder, ScenarioBuilderOptions, ScenarioCommit,
    ScenarioData, files,
};
use gitaverse_testing::scripted::{Scripted, ScriptedArg, ScriptedArgs};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem,
    InMemoryFileSystemOptions,
};
use serde_json::Value;

// --- checks.ts -----------------------------------------------------------------------------------

fn describe_error(e: &AppError) -> String {
    format!(
        "{:?} {}: {} {:?}",
        e.code(),
        e.message().key,
        e.message().fallback,
        e.details()
    )
}

/// The value of an `Ok`, failing the test with the error otherwise (TS `expectOk`).
pub fn expect_ok<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected Ok, got {}", describe_error(&e)),
    }
}

/// The error of an `Err` with the expected code, failing the test otherwise (TS `expectErr`).
pub fn expect_err<T>(r: Result<T>, code: gitaverse_kernel::ErrorCode) -> AppError {
    match r {
        Ok(_) => panic!("expected Err {code:?}, got Ok"),
        Err(e) => {
            assert_eq!(e.code(), code, "{}", describe_error(&e));
            e
        }
    }
}

/// States around one command: before, after, after undo, after redo (TS `RoundTrip`).
#[derive(Debug, Clone)]
pub struct RoundTrip<T> {
    /// The command's value.
    pub value: T,
    /// The state before the command.
    pub before: ObservableState,
    /// The state after it.
    pub after: ObservableState,
}

/// A check of a command's value (see [`RoundTripHooks::after_run`]).
pub type ValueCheck<'a, T> = Box<dyn Fn(&T) + 'a>;

/// Hooks of [`round_trip`] (TS `{ afterRun?, afterUndo?, changes? }`).
pub struct RoundTripHooks<'a, T> {
    /// Runs after the command and again after the redo.
    pub after_run: Option<ValueCheck<'a, T>>,
    /// Runs after the undo.
    pub after_undo: Option<Box<dyn Fn() + 'a>>,
    /// The command must change the observable state (default true).
    pub changes: bool,
}

impl<T> Default for RoundTripHooks<'_, T> {
    fn default() -> Self {
        Self {
            after_run: None,
            after_undo: None,
            changes: true,
        }
    }
}

impl<T> fmt::Debug for RoundTripHooks<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoundTripHooks")
            .field("changes", &self.changes)
            .finish_non_exhaustive()
    }
}

/// Runs `op` (a command future, which does nothing before it is awaited here), then undo (state
/// must equal the state before) and redo (state must equal the state after), comparing the
/// observable state. `hooks.after_run` runs after the command and after the redo (TS
/// `roundTrip`, whose `op` is a closure).
pub async fn round_trip<T, Fut>(
    s: &LocalStack,
    op: Fut,
    hooks: RoundTripHooks<'_, T>,
) -> RoundTrip<T>
where
    Fut: Future<Output = Result<CommandResult<T>>>,
{
    let before = s.state();
    let r = expect_ok(op.await);
    let after = s.state();
    if hooks.changes {
        assert_ne!(after, before, "the command changed nothing");
    }
    if let Some(f) = &hooks.after_run {
        f(&r.value);
    }
    expect_ok(s.undo().await);
    assert_eq!(s.state(), before, "undo did not restore the state before");
    if let Some(f) = &hooks.after_undo {
        f();
    }
    expect_ok(s.redo().await);
    assert_eq!(s.state(), after, "redo did not restore the state after");
    if let Some(f) = &hooks.after_run {
        f(&r.value);
    }
    RoundTrip {
        value: r.value,
        before,
        after,
    }
}

// --- unit.ts: scripted write ports ---------------------------------------------------------------

/// `Ok(())` as a scripted return value (TS `done`).
pub const DONE: Result<()> = Ok(());

/// A scripted stub struct around a [`Scripted`] recorder (dereferences to it).
macro_rules! scripted_struct {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name {
            script: Scripted,
        }

        impl $name {
            /// A stub named `name`.
            pub fn new(name: &str) -> Self {
                Self {
                    script: Scripted::new(name),
                }
            }
        }

        impl Deref for $name {
            type Target = Scripted;

            fn deref(&self) -> &Scripted {
                &self.script
            }
        }
    };
}

fn args(list: Vec<ScriptedArg>) -> ScriptedArgs {
    ScriptedArgs::from(list)
}

scripted_struct!(
    /// A scripted `WorkingTreePort` (`clean` records its paths as `Option<Vec<Pathspec>>`).
    ScriptedWorkingTree
);

impl WorkingTreePort for ScriptedWorkingTree {
    fn stage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "stage",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn unstage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "unstage",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn apply_patch<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        patch: &'a str,
        apply: &'a ApplyPatchOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "apply_patch",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(patch.to_owned()),
                ScriptedArg::new(*apply),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn discard<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "discard",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.to_vec()),
                ScriptedArg::new(*sides),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn clean<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        clean: &'a CleanOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        self.script.invoke(
            "clean",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.map(<[Pathspec]>::to_vec)),
                ScriptedArg::new(*clean),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn restore<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "restore",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(rev.clone()),
                ScriptedArg::new(paths.to_vec()),
                ScriptedArg::new(*sides),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn remove_from_index<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "remove_from_index",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.to_vec()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `CommitPort`.
    pub struct ScriptedCommit: CommitPort {
        fn commit<'a>(&'a self, repo: &'a RepositoryInfo, commit: &'a CommitOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<Oid>>;
        fn verify<'a>(&'a self, repo: &'a RepositoryInfo, oid: &'a Oid, opts: &'a CallOptions) -> BoxFuture<'a, Result<SignatureStatus>>;
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `BranchPort`.
    pub struct ScriptedBranch: BranchPort {
        fn create<'a>(&'a self, repo: &'a RepositoryInfo, create: &'a BranchCreateOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<Ref>>;
        fn delete<'a>(&'a self, repo: &'a RepositoryInfo, delete: &'a BranchDeleteOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
        fn rename<'a>(&'a self, repo: &'a RepositoryInfo, rename: &'a BranchRenameOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<Ref>>;
        fn checkout<'a>(&'a self, repo: &'a RepositoryInfo, checkout: &'a CheckoutOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<HeadState>>;
        fn set_upstream<'a>(&'a self, repo: &'a RepositoryInfo, upstream: &'a UpstreamOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `TagPort`.
    pub struct ScriptedTag: TagPort {
        fn create<'a>(&'a self, repo: &'a RepositoryInfo, create: &'a TagCreateOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<Ref>>;
        fn delete<'a>(&'a self, repo: &'a RepositoryInfo, name: &'a gitaverse_domain::RefName, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    }
}

scripted_struct!(
    /// A scripted `StashPort` (`create` records its paths as `Option<Vec<Pathspec>>`).
    ScriptedStash
);

impl StashPort for ScriptedStash {
    fn push<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        push: &'a StashPushOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>> {
        self.script.invoke(
            "push",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(push.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn apply<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "apply",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(index),
                ScriptedArg::new(*apply),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn pop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "pop",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(index),
                ScriptedArg::new(*apply),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn drop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "drop",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(index),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn apply_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        paths: &'a [Pathspec],
        apply: &'a StashApplyPathsOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "apply_paths",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(index),
                ScriptedArg::new(paths.to_vec()),
                ScriptedArg::new(*apply),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>> {
        self.script.invoke(
            "rename",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(index),
                ScriptedArg::new(message.to_owned()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.script.invoke(
            "create",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.map(<[Pathspec]>::to_vec)),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn store<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "store",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(oid.clone()),
                ScriptedArg::new(message.to_owned()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `ResetPort`.
    pub struct ScriptedReset: ResetPort {
        fn reset<'a>(&'a self, repo: &'a RepositoryInfo, reset: &'a ResetOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `RevertPort`.
    pub struct ScriptedRevert: RevertPort {
        fn revert<'a>(&'a self, repo: &'a RepositoryInfo, revert: &'a RevertOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    }
}

scripted_struct!(
    /// A scripted `RefUpdatePort` (`delete` records its expected old value as `Option<Oid>`).
    ScriptedRefUpdate
);

impl RefUpdatePort for ScriptedRefUpdate {
    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        reason: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "update",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(name.clone()),
                ScriptedArg::new(new_oid.clone()),
                ScriptedArg::new(expected_old.clone()),
                ScriptedArg::new(reason.to_owned()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a gitaverse_domain::RefName,
        expected_old: Option<&'a Oid>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "delete",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(name.clone()),
                ScriptedArg::new(expected_old.cloned()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn symbolic_update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        target: &'a gitaverse_domain::RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "symbolic_update",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(name.clone()),
                ScriptedArg::new(target.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn write_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a WriteTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.script.invoke(
            "write_tree",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(write.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn read_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        treeish: &'a Revspec,
        read: &'a ReadTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "read_tree",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(treeish.clone()),
                ScriptedArg::new(read.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn commit_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        tree: &'a Oid,
        parents: &'a [Oid],
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.script.invoke(
            "commit_tree",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(tree.clone()),
                ScriptedArg::new(parents.to_vec()),
                ScriptedArg::new(message.to_owned()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn mktree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        entries: &'a [TreeEntry],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.script.invoke(
            "mktree",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(entries.to_vec()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn hash_object<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.script.invoke(
            "hash_object",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(data.to_vec()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn update_index_refresh<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "update_index_refresh",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }
}

scripted_struct!(
    /// A scripted `WorktreePort` (`lock` records its reason as `Option<String>`).
    ScriptedWorktree
);

impl WorktreePort for ScriptedWorktree {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>> {
        self.script.invoke(
            "list",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a WorktreeAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>> {
        self.script.invoke(
            "add",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(add.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        remove: &'a WorktreeRemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "remove",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(path.clone()),
                ScriptedArg::new(*remove),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn lock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        reason: Option<&'a str>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "lock",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(path.clone()),
                ScriptedArg::new(reason.map(str::to_owned)),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn unlock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "unlock",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(path.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn forget<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "forget",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(path.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn prune<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "prune",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }
}

scripted_struct!(
    /// A scripted `SubmodulePort` (`init` records its paths as
    /// `Option<Vec<RepoRelativePath>>`).
    ScriptedSubmodule
);

impl SubmodulePort for ScriptedSubmodule {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>> {
        self.script.invoke(
            "list",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a SubmoduleAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>> {
        self.script.invoke(
            "add",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(add.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn init<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [RepoRelativePath]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "init",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(paths.map(<[RepoRelativePath]>::to_vec)),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        update: &'a SubmoduleUpdateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "update",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(update.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn deinit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        deinit: &'a SubmoduleDeinitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "deinit",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(path.clone()),
                ScriptedArg::new(*deinit),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.script.invoke(
            "remove",
            args(vec![
                ScriptedArg::new(repo.clone()),
                ScriptedArg::new(path.clone()),
                ScriptedArg::new(opts.clone()),
            ]),
        )
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `HooksPort`.
    pub struct ScriptedHooks: HooksPort {
        fn list<'a>(&'a self, repo: &'a RepositoryInfo, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<HookInfo>>>;
        fn hooks_path<'a>(&'a self, repo: &'a RepositoryInfo, opts: &'a CallOptions) -> BoxFuture<'a, Result<PathBuf>>;
        fn set_enabled<'a>(&'a self, repo: &'a RepositoryInfo, name: &'a str, enabled: bool, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `MaintenancePort`.
    pub struct ScriptedMaintenance: MaintenancePort {
        fn write_commit_graph<'a>(&'a self, repo: &'a RepositoryInfo, write: &'a CommitGraphWriteOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
        fn has_commit_graph<'a>(&'a self, repo: &'a RepositoryInfo, opts: &'a CallOptions) -> BoxFuture<'a, Result<CommitGraphInfo>>;
        fn gc<'a>(&'a self, repo: &'a RepositoryInfo, gc: &'a GcOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    }
}

/// Every write port as a scripted stub (TS `ScriptedWrite`).
#[derive(Clone)]
pub struct ScriptedWrite {
    /// `workingTree`.
    pub working_tree: Arc<ScriptedWorkingTree>,
    /// `commit`.
    pub commit: Arc<ScriptedCommit>,
    /// `branch`.
    pub branch: Arc<ScriptedBranch>,
    /// `tag`.
    pub tag: Arc<ScriptedTag>,
    /// `stash`.
    pub stash: Arc<ScriptedStash>,
    /// `reset`.
    pub reset: Arc<ScriptedReset>,
    /// `revert`.
    pub revert: Arc<ScriptedRevert>,
    /// `refUpdate`.
    pub ref_update: Arc<ScriptedRefUpdate>,
    /// `worktree`.
    pub worktree: Arc<ScriptedWorktree>,
    /// `submodule`.
    pub submodule: Arc<ScriptedSubmodule>,
    /// `hooks`.
    pub hooks: Arc<ScriptedHooks>,
    /// `maintenance`.
    pub maintenance: Arc<ScriptedMaintenance>,
}

impl fmt::Debug for ScriptedWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptedWrite").finish_non_exhaustive()
    }
}

impl ScriptedWrite {
    /// The stubs as a write engine.
    pub fn engine(&self) -> WriteEngine {
        WriteEngine {
            working_tree: Arc::clone(&self.working_tree) as Arc<dyn WorkingTreePort>,
            commit: Arc::clone(&self.commit) as Arc<dyn CommitPort>,
            branch: Arc::clone(&self.branch) as Arc<dyn BranchPort>,
            tag: Arc::clone(&self.tag) as Arc<dyn TagPort>,
            stash: Arc::clone(&self.stash) as Arc<dyn StashPort>,
            reset: Arc::clone(&self.reset) as Arc<dyn ResetPort>,
            revert: Arc::clone(&self.revert) as Arc<dyn RevertPort>,
            ref_update: Arc::clone(&self.ref_update) as Arc<dyn RefUpdatePort>,
            worktree: Arc::clone(&self.worktree) as Arc<dyn WorktreePort>,
            submodule: Arc::clone(&self.submodule) as Arc<dyn SubmodulePort>,
            hooks: Arc::clone(&self.hooks) as Arc<dyn HooksPort>,
            maintenance: Arc::clone(&self.maintenance) as Arc<dyn MaintenancePort>,
        }
    }

    /// Every recorder, with its TS port name.
    pub fn all(&self) -> [&Scripted; 12] {
        [
            &self.working_tree,
            &self.commit,
            &self.branch,
            &self.tag,
            &self.stash,
            &self.reset,
            &self.revert,
            &self.ref_update,
            &self.worktree,
            &self.submodule,
            &self.hooks,
            &self.maintenance,
        ]
    }
}

/// Fresh scripted write ports (TS `scriptedWrite`).
pub fn scripted_write() -> ScriptedWrite {
    ScriptedWrite {
        working_tree: Arc::new(ScriptedWorkingTree::new("workingTree")),
        commit: Arc::new(ScriptedCommit::new("commit")),
        branch: Arc::new(ScriptedBranch::new("branch")),
        tag: Arc::new(ScriptedTag::new("tag")),
        stash: Arc::new(ScriptedStash::new("stash")),
        reset: Arc::new(ScriptedReset::new("reset")),
        revert: Arc::new(ScriptedRevert::new("revert")),
        ref_update: Arc::new(ScriptedRefUpdate::new("refUpdate")),
        worktree: Arc::new(ScriptedWorktree::new("worktree")),
        submodule: Arc::new(ScriptedSubmodule::new("submodule")),
        hooks: Arc::new(ScriptedHooks::new("hooks")),
        maintenance: Arc::new(ScriptedMaintenance::new("maintenance")),
    }
}

/// A scenario builder at `/repo` (TS `scenarioBuilder({ path: '/repo' })`).
pub fn repo_builder() -> ScenarioBuilder {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/repo".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
}

/// A commit changing `changes` (TS `{ files: { ... } }`).
pub fn commit_files(changes: &[(&str, &str)]) -> ScenarioCommit {
    files(changes)
}

/// File writes for `index`/`worktree`/`stash` (TS `{ 'a.txt': 'text' }`).
pub fn writes(entries: &[(&str, &str)]) -> FileChanges {
    entries
        .iter()
        .map(|(p, c)| ((*p).to_owned(), Some(c.as_bytes().to_vec())))
        .collect()
}

/// The default scenario: two commits, branches, tags, a remote branch, stashes, a worktree (TS
/// `defaultScenario`).
pub fn default_scenario() -> ScenarioData {
    repo_builder()
        .commit(
            "a",
            commit_files(&[("a.txt", "a\n"), ("b.txt", "b\n"), ("src/x.ts", "x\n")]),
        )
        .commit("b", commit_files(&[("a.txt", "a2\n")]))
        .branch("feature", Some("a"), false)
        .tag("v1", Some("a"), None)
        .tag("v2", Some("b"), Some("Release 2\n\nNotes."))
        .remote_branch("origin", "main", Some("a"))
        .stash(Some("one"), writes(&[("a.txt", "s1\n")]))
        .stash(Some("two"), writes(&[("b.txt", "s2\n")]))
        .linked_worktree("/wt/one", Some("feature"), None, None)
        .build()
}

// --- unit.ts: the context ------------------------------------------------------------------------

/// The engine factory of a unit session: discovery answers with the fixed repository, `create`
/// hands out the fixed engine.
struct FixedFactory {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl EngineFactory for FixedFactory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(std::future::ready(Ok(self.info.clone())))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(std::future::ready(Ok(self.engine.clone())))
    }
}

/// Seeds a minimal git dir layout (the refresh scheduler fingerprints it).
fn seed_git_dir(fs: &InMemoryFileSystem, info: &RepositoryInfo) {
    let dir = info.git_dir.as_str().trim_end_matches('/');
    fs.seed([
        (format!("{dir}/HEAD"), "ref: refs/heads/main\n".to_owned()),
        (format!("{dir}/index"), "DIRC-index-v1".to_owned()),
        (format!("{dir}/config"), "[core]\n".to_owned()),
    ]);
}

/// A session over the in-memory read model and a write engine (TS `createTestSession({
/// readModel, write })`).
pub struct ModelSession {
    /// The session.
    pub session: Arc<RepositorySession>,
    /// The registry that opened it.
    pub registry: Arc<RepositoryRegistry>,
    /// The read side (shared with the session engine; `fail_next` injects read failures).
    pub model: Arc<InMemoryReadModel>,
    /// The fake clock of the registry, lock and refresh.
    pub clock: FakeClock,
    /// The in-memory file system of the registry (refresh fingerprints).
    pub fs: Arc<InMemoryFileSystem>,
}

impl fmt::Debug for ModelSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelSession")
            .field("session", &self.session.id)
            .finish_non_exhaustive()
    }
}

impl ModelSession {
    /// Disposes the session and its registry.
    pub async fn dispose(&self) {
        self.session.dispose().await;
        self.registry.dispose().await;
    }
}

/// Opens a session over `data` whose engine has the model's read ports and `write` (absent:
/// a read-only engine).
pub async fn model_session(data: &ScenarioData, write: Option<WriteEngine>) -> ModelSession {
    let model = Arc::new(InMemoryReadModel::new(data));
    let info = model.data().repo;
    let mut engine = GitEngine::new(model.engine(), Arc::new(NoopDisposer));
    if let Some(write) = write {
        engine = engine.with_write(write);
    }
    let clock = FakeClock::new();
    let fs = Arc::new(InMemoryFileSystem::with_options(
        InMemoryFileSystemOptions {
            windows: false,
            clock: Some(Arc::new(clock.clone())),
        },
    ));
    seed_git_dir(&fs, &info);
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_mins(10),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(FixedFactory {
            info: info.clone(),
            engine,
        }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
        governor,
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let root = info
        .worktree
        .as_ref()
        .unwrap_or(&info.git_dir)
        .as_str()
        .to_owned();
    let session = registry
        .open(
            Path::new(&root),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("model_session: open: {}", describe_error(&e)));
    ModelSession {
        session,
        registry,
        model,
        clock,
        fs,
    }
}

/// A command context plus what it recorded (TS `UnitContext`).
pub struct UnitContext {
    /// The context handlers run in (its engine: the model's read ports and [`write`](Self::write)).
    pub ctx: CommandContext,
    /// The `op.output` chunks of the context, in order.
    pub outputs: Arc<Mutex<Vec<OutputChunk>>>,
    /// The session and its model.
    pub session: ModelSession,
    /// The scripted write ports.
    pub write: ScriptedWrite,
}

impl fmt::Debug for UnitContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnitContext").finish_non_exhaustive()
    }
}

impl UnitContext {
    /// The output chunks so far.
    pub fn outputs(&self) -> Vec<OutputChunk> {
        self.outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The read model (shared with the session engine).
    pub fn model(&self) -> &Arc<InMemoryReadModel> {
        &self.session.model
    }

    /// Disposes the session.
    pub async fn dispose(&self) {
        self.session.dispose().await;
    }
}

/// Options of [`unit_context`] (TS `{ signal?, read? }`; read overrides are assignments to
/// `ctx.engine`).
#[derive(Debug, Clone, Default)]
pub struct UnitOptions {
    /// The context's cancellation token (default a fresh one).
    pub cancel: Option<CancellationToken>,
}

/// Builds a context over `data` (default [`default_scenario`]) with scripted write ports (TS
/// `unitContext`).
pub async fn unit_context(data: Option<ScenarioData>, o: UnitOptions) -> UnitContext {
    let data = data.unwrap_or_else(default_scenario);
    let write = scripted_write();
    let session = model_session(&data, Some(write.engine())).await;
    let outputs: Arc<Mutex<Vec<OutputChunk>>> = Arc::default();
    let sink = Arc::clone(&outputs);
    let ctx = CommandContext::new(
        Arc::clone(&session.session),
        command_engine(&session.session.engine),
        o.cancel.unwrap_or_default(),
        move |c: &OutputChunk| {
            sink.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(c.clone());
        },
        |_| {},
    );
    UnitContext {
        ctx,
        outputs,
        session,
        write,
    }
}

// --- local-stack.ts ------------------------------------------------------------------------------

/// TS `visibleState` is a root item of this crate; re-exported here for the module's tests.
pub use crate::visible_state;

/// The engine factory of a real stack: discovery runs on the real engine (any path, linked
/// worktrees included), `create` hands out the one engine.
struct RealFactory {
    engine: GitEngine,
}

impl EngineFactory for RealFactory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.engine.discovery.discover(path, opts)
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(std::future::ready(Ok(self.engine.clone())))
    }
}

/// A wired pipeline on one real repository (TS `LocalStack`): the local handlers registered,
/// snapshots with backups, a journal over an in-memory document store, the local services.
pub struct LocalStack {
    /// The fixture repository.
    pub repo: Repo,
    /// The session on the repository.
    pub session: Arc<RepositorySession>,
    /// The session registry (also opens linked worktrees: [`open_at`](Self::open_at)).
    pub sessions: Arc<RepositoryRegistry>,
    /// The executor.
    pub executor: Arc<CommandExecutor>,
    /// The journal.
    pub journal: Arc<UndoJournal>,
    /// The command registry.
    pub registry: Arc<CommandRegistry>,
    /// The local services over the executor.
    pub services: LocalServices,
    /// The real engine (all read and write ports; TS `engine`).
    pub engine: GitEngine,
    /// The real file system.
    pub fs: Arc<dyn FileSystemPort>,
}

impl fmt::Debug for LocalStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalStack")
            .field("repo", &self.repo.path())
            .finish_non_exhaustive()
    }
}

impl LocalStack {
    /// Runs `command_type` with `params` through the pipeline.
    ///
    /// # Errors
    ///
    /// The executor's error.
    pub async fn run(&self, command_type: &str, params: Value) -> Result<CommandResult> {
        self.executor
            .run(
                &self.session,
                &CommandSpec::new(command_type, params),
                &RunOptions::default(),
            )
            .await
    }

    /// Undoes the newest entry.
    ///
    /// # Errors
    ///
    /// The journal's error.
    pub async fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .undo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// Redoes the oldest undone entry.
    ///
    /// # Errors
    ///
    /// The journal's error.
    pub async fn redo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .redo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// Observable state without our own refs (`refs/gitaverse/*`).
    pub fn state(&self) -> ObservableState {
        visible_state(self.repo.state().expect("observable state"))
    }

    /// Opens another session (a linked worktree) on the same pipeline.
    pub async fn open_at(&self, path: &Path) -> Arc<RepositorySession> {
        self.sessions
            .open(path, OpenOptions::default(), &CallOptions::default())
            .await
            .unwrap_or_else(|e| panic!("open_at: {}", describe_error(&e)))
    }

    /// The absolute path of `rel` in the repository.
    pub fn abs(&self, rel: &str) -> PathBuf {
        self.repo.path().join(rel)
    }

    /// The absolute path of `rel` as a string.
    pub fn abs_str(&self, rel: &str) -> String {
        self.abs(rel).to_string_lossy().into_owned()
    }

    /// Reads `rel` from the worktree.
    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.abs(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
    }

    /// Writes `rel` into the worktree (parent directories created).
    pub fn write(&self, rel: &str, text: &str) {
        let p = self.abs(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, text).unwrap_or_else(|e| panic!("write {rel}: {e}"));
    }

    /// Whether `rel` exists in the worktree.
    pub fn exists(&self, rel: &str) -> bool {
        self.abs(rel).exists()
    }

    /// Runs git in the repository and returns its standard output as text.
    pub fn git(&self, args: &[&str]) -> String {
        let r = self
            .repo
            .git(args)
            .unwrap_or_else(|e| panic!("git {args:?}: {}", describe_error(&e)));
        String::from_utf8_lossy(&r.stdout).into_owned()
    }

    /// Closes every session.
    pub async fn dispose(self) {
        self.sessions.dispose().await;
    }
}

/// Builds the repository and wires the local pipeline on the real git engine (TS
/// `openLocalStack`). The caller keeps the `IsolatedGitEnv` the builder was made in alive.
pub async fn open_local_stack(builder: impl crate::RepoBuilder) -> LocalStack {
    let repo = builder
        .build_repo()
        .unwrap_or_else(|e| panic!("open_local_stack: build: {}", describe_error(&e)));
    let engine = crate::commands::real_git_engine(&repo).await;
    let fs: Arc<dyn FileSystemPort> = Arc::new(RealFileSystem);
    let clock: Arc<dyn ClockPort> = Arc::new(RealClock::new());
    let sessions = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(RealFactory {
            engine: engine.clone(),
        }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(&fs),
        clock: Arc::new(FakeClock::new()),
        metrics: Arc::new(FakeMetrics::new()),
        governor: Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: 64 * 1024 * 1024,
                max_cat_file_processes: 4,
                background_after: Duration::from_mins(10),
            },
            Arc::new(FakeClock::new()),
        )),
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let session = sessions
        .open(repo.path(), OpenOptions::default(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("open_local_stack: open: {}", describe_error(&e)));
    let registry = Arc::new(CommandRegistry::new());
    for h in local_handlers(&LocalHandlerDeps::new(Arc::clone(&fs))) {
        registry.register(h).expect("register a handler").detach();
    }
    let snapshots = Arc::new(SnapshotStore::new(
        Arc::clone(&clock),
        SnapshotStoreOptions {
            backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
            max_backup_bytes: None,
            max_walk: None,
        },
    ));
    let journal = Arc::new(UndoJournal::new(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::clone(&clock),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry: Arc::clone(&registry),
        journal: Arc::clone(&journal),
        snapshots,
        clock: Arc::clone(&clock),
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs: Arc::clone(&fs),
    }));
    let services = create_local_services(&LocalServicesDeps {
        executor: Arc::clone(&executor),
        fs: Arc::clone(&fs),
        env: None,
        init: LocalInitDeps {
            discovery: Arc::clone(&engine.discovery),
            clock,
        },
    });
    LocalStack {
        repo,
        session,
        sessions,
        executor,
        journal,
        registry,
        services,
        engine,
        fs,
    }
}

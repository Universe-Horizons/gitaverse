//! The engine a handler sees: every read and write port, the write ports a partial engine lacks
//! replaced by a Null object answering `Err(Unsupported)` (port of `commandEngine` and
//! `unsupportedPort` of `commands/internal/support.ts`).

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_domain::{
    HeadState, Oid, Ref, RefName, RepoPath, RepoRelativePath, RepositoryInfo, Revspec,
    SignatureStatus, StashRef, Submodule, TreeEntry, Worktree,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    ApplyPatchOptions, BlobPort, BranchCreateOptions, BranchDeleteOptions, BranchPort,
    BranchRenameOptions, CheckoutOptions, CleanOptions, CommitGraphInfo, CommitGraphWriteOptions,
    CommitLogPort, CommitOptions, CommitPort, ConfigPort, DiffPort, ExpectedOld, FileHistoryPort,
    GcOptions, GitCapabilities, GitEngine, GraphSourcePort, HookInfo, HooksPort, MaintenancePort,
    PathSelection, PathSides, Pathspec, ReadTreeOptions, RefUpdatePort, RefsPort,
    RepositoryDiscoveryPort, ResetOptions, ResetPort, RevertOptions, RevertPort, StashApplyOptions,
    StashApplyPathsOptions, StashPort, StashPushOptions, StatusPort, SubmoduleAddOptions,
    SubmoduleDeinitOptions, SubmodulePort, SubmoduleUpdateOptions, TagCreateOptions, TagPort,
    UpdatableRef, UpstreamOptions, WorkingTreePort, WorktreeAddOptions, WorktreePort,
    WorktreeRemoveOptions, WriteTreeOptions,
};

/// The session engine as a complete read and write engine (TS `WriteEngine & ReadEngine`):
/// every read port of the session engine, and every write port, real or a Null object whose
/// methods answer `Err(Unsupported)` with details `{ port, method }` (TS method names).
///
/// Cloning clones the `Arc`s. Tests replace single ports (`ctx.engine.status = ...`).
#[derive(Clone)]
pub struct CommandEngine {
    /// What the installed git supports.
    pub capabilities: GitCapabilities,
    /// Discovery, HEAD and operation state.
    pub discovery: Arc<dyn RepositoryDiscoveryPort>,
    /// The columnar commit stream.
    pub graph: Arc<dyn GraphSourcePort>,
    /// Commit details, search and ancestry.
    pub log: Arc<dyn CommitLogPort>,
    /// Refs and stashes.
    pub refs: Arc<dyn RefsPort>,
    /// Working tree status.
    pub status: Arc<dyn StatusPort>,
    /// Diffs.
    pub diff: Arc<dyn DiffPort>,
    /// File contents at a revision.
    pub blob: Arc<dyn BlobPort>,
    /// File history.
    pub history: Arc<dyn FileHistoryPort>,
    /// Configuration.
    pub config: Arc<dyn ConfigPort>,
    /// Staging, patches and restoring files.
    pub working_tree: Arc<dyn WorkingTreePort>,
    /// Creating and verifying commits.
    pub commit: Arc<dyn CommitPort>,
    /// Local branches.
    pub branch: Arc<dyn BranchPort>,
    /// Tags.
    pub tag: Arc<dyn TagPort>,
    /// Stash entries.
    pub stash: Arc<dyn StashPort>,
    /// Reset.
    pub reset: Arc<dyn ResetPort>,
    /// Revert.
    pub revert: Arc<dyn RevertPort>,
    /// Ref plumbing.
    pub ref_update: Arc<dyn RefUpdatePort>,
    /// Linked worktrees.
    pub worktree: Arc<dyn WorktreePort>,
    /// Submodules.
    pub submodule: Arc<dyn SubmodulePort>,
    /// Hooks.
    pub hooks: Arc<dyn HooksPort>,
    /// Maintenance.
    pub maintenance: Arc<dyn MaintenancePort>,
}

impl fmt::Debug for CommandEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandEngine")
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}

fn or_unsupported<T: ?Sized>(port: Option<&Arc<T>>, name: &'static str) -> Arc<T>
where
    UnsupportedPort: IntoPort<T>,
{
    port.map_or_else(|| UnsupportedPort(name).into_port(), Arc::clone)
}

/// The session engine as a [`CommandEngine`]: read ports copied, write ports the engine lacks
/// (a read-only or partial engine) replaced by ports answering `Err(Unsupported)`.
///
/// Outside the TS barrel (TS `commands/internal/support.ts` `commandEngine`); needed by
/// `gitaverse-application-testing` (feature `commands`, the command harness).
pub fn command_engine(engine: &GitEngine) -> CommandEngine {
    CommandEngine {
        capabilities: engine.capabilities.clone(),
        discovery: Arc::clone(&engine.discovery),
        graph: Arc::clone(&engine.graph),
        log: Arc::clone(&engine.log),
        refs: Arc::clone(&engine.refs),
        status: Arc::clone(&engine.status),
        diff: Arc::clone(&engine.diff),
        blob: Arc::clone(&engine.blob),
        history: Arc::clone(&engine.history),
        config: Arc::clone(&engine.config),
        working_tree: or_unsupported(engine.working_tree.as_ref(), "workingTree"),
        commit: or_unsupported(engine.commit.as_ref(), "commit"),
        branch: or_unsupported(engine.branch.as_ref(), "branch"),
        tag: or_unsupported(engine.tag.as_ref(), "tag"),
        stash: or_unsupported(engine.stash.as_ref(), "stash"),
        reset: or_unsupported(engine.reset.as_ref(), "reset"),
        revert: or_unsupported(engine.revert.as_ref(), "revert"),
        ref_update: or_unsupported(engine.ref_update.as_ref(), "refUpdate"),
        worktree: or_unsupported(engine.worktree.as_ref(), "worktree"),
        submodule: or_unsupported(engine.submodule.as_ref(), "submodule"),
        hooks: or_unsupported(engine.hooks.as_ref(), "hooks"),
        maintenance: or_unsupported(engine.maintenance.as_ref(), "maintenance"),
    }
}

/// A write port whose every method answers `Err(Unsupported)` (Null object), named after the
/// TS engine member.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UnsupportedPort(&'static str);

/// Converts the Null object into one port trait object.
pub(crate) trait IntoPort<T: ?Sized> {
    fn into_port(self) -> Arc<T>;
}

macro_rules! into_port {
    ($($t:ident),+ $(,)?) => {
        $(impl IntoPort<dyn $t> for UnsupportedPort {
            fn into_port(self) -> Arc<dyn $t> {
                Arc::new(self)
            }
        })+
    };
}

into_port!(
    WorkingTreePort,
    CommitPort,
    BranchPort,
    TagPort,
    StashPort,
    ResetPort,
    RevertPort,
    RefUpdatePort,
    WorktreePort,
    SubmodulePort,
    HooksPort,
    MaintenancePort,
);

impl UnsupportedPort {
    fn fail<'a, T: Send + 'a>(self, method: &'static str) -> BoxFuture<'a, Result<T>> {
        let e = AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "commands.portUnsupported",
                "The repository engine cannot do this.",
            ),
        )
        .with_detail("port", self.0)
        .with_detail("method", method);
        Box::pin(std::future::ready(Err(e)))
    }
}

impl WorkingTreePort for UnsupportedPort {
    fn stage<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a PathSelection,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("stage")
    }

    fn unstage<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a PathSelection,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("unstage")
    }

    fn apply_patch<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: &'a ApplyPatchOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("applyPatch")
    }

    fn discard<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Pathspec],
        _: &'a PathSides,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("discard")
    }

    fn clean<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [Pathspec]>,
        _: &'a CleanOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        self.fail("clean")
    }

    fn restore<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a [Pathspec],
        _: &'a PathSides,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("restore")
    }

    fn remove_from_index<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Pathspec],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("removeFromIndex")
    }
}

impl CommitPort for UnsupportedPort {
    fn commit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail("commit")
    }

    fn verify<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SignatureStatus>> {
        self.fail("verify")
    }
}

impl BranchPort for UnsupportedPort {
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchCreateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.fail("create")
    }

    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchDeleteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("delete")
    }

    fn rename<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchRenameOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.fail("rename")
    }

    fn checkout<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CheckoutOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        self.fail("checkout")
    }

    fn set_upstream<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpstreamOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("setUpstream")
    }
}

impl TagPort for UnsupportedPort {
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a TagCreateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.fail("create")
    }

    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("delete")
    }
}

impl StashPort for UnsupportedPort {
    fn push<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a StashPushOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>> {
        self.fail("push")
    }

    fn apply<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a StashApplyOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("apply")
    }

    fn pop<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a StashApplyOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("pop")
    }

    fn drop<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("drop")
    }

    fn apply_paths<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a [Pathspec],
        _: &'a StashApplyPathsOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("applyPaths")
    }

    fn rename<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>> {
        self.fail("rename")
    }

    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [Pathspec]>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.fail("create")
    }

    fn store<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("store")
    }
}

impl ResetPort for UnsupportedPort {
    fn reset<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a ResetOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("reset")
    }
}

impl RevertPort for UnsupportedPort {
    fn revert<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RevertOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("revert")
    }
}

impl RefUpdatePort for UnsupportedPort {
    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a Oid,
        _: &'a ExpectedOld,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("update")
    }

    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: Option<&'a Oid>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("delete")
    }

    fn symbolic_update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("symbolicUpdate")
    }

    fn write_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a WriteTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail("writeTree")
    }

    fn read_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a ReadTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("readTree")
    }

    fn commit_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a [Oid],
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail("commitTree")
    }

    fn mktree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [TreeEntry],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail("mktree")
    }

    fn hash_object<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [u8],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail("hashObject")
    }

    fn update_index_refresh<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("updateIndexRefresh")
    }
}

impl WorktreePort for UnsupportedPort {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>> {
        self.fail("list")
    }

    fn add<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a WorktreeAddOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>> {
        self.fail("add")
    }

    fn remove<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a WorktreeRemoveOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("remove")
    }

    fn lock<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: Option<&'a str>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("lock")
    }

    fn unlock<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("unlock")
    }

    fn forget<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("forget")
    }

    fn prune<'a>(&'a self, _: &'a RepositoryInfo, _: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.fail("prune")
    }
}

impl SubmodulePort for UnsupportedPort {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>> {
        self.fail("list")
    }

    fn add<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a SubmoduleAddOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>> {
        self.fail("add")
    }

    fn init<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [RepoRelativePath]>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("init")
    }

    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a SubmoduleUpdateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("update")
    }

    fn deinit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoRelativePath,
        _: &'a SubmoduleDeinitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("deinit")
    }

    fn remove<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoRelativePath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("remove")
    }
}

impl HooksPort for UnsupportedPort {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HookInfo>>> {
        self.fail("list")
    }

    fn hooks_path<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.fail("hooksPath")
    }

    fn set_enabled<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: bool,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("setEnabled")
    }
}

impl MaintenancePort for UnsupportedPort {
    fn write_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitGraphWriteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("writeCommitGraph")
    }

    fn has_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        self.fail("hasCommitGraph")
    }

    fn gc<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a GcOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail("gc")
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;

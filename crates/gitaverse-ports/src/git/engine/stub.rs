//! Test fixtures: minimal [`GitEngine`] stand-ins for `engine_has` tests (port of
//! `src/git/__fixtures__/engine-stub.ts`).
//!
//! TypeScript uses one empty object cast to every port type. Rust needs real implementations,
//! so [`PortStub`] implements every git port; each method counts the call and fails with
//! `Unsupported`, which lets tests prove that `engine_has` never calls a port.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_domain::{
    Blob, BlobInfo, Commit, CommitSummary, ConfigEntry, Diff, DiffOptions, FileDiff,
    FileHistoryEntry, HeadState, Oid, Ref, RefName, RepoPath, RepoRelativePath, RepositoryInfo,
    RepositoryOperationState, Revspec, SignatureStatus, StashRef, Submodule, TreeEntry,
    WorkingTreeStatus, Worktree,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, ResultStream,
};

use super::{
    EngineDisposer, EngineMember, GitCapabilities, GitEngine, GitVersion, ReadEngine, WriteEngine,
};
use crate::git::graph::{ColumnarBatch, GraphSourcePort};
use crate::git::queries::{
    CommitQuery, DiffSpec, FileHistoryOptions, GraphQuery, Pathspec, StatusOptions,
};
use crate::git::read_ports::{
    BlobPort, BlobReadOptions, CommitLogPort, ConfigPort, ConfigScope, ContainingRefKind, DiffPort,
    FileHistoryPort, InitOptions, RefEnrichField, RefListOptions, RefsPort,
    RepositoryDiscoveryPort, StatusPort,
};
use crate::git::write_ports::{
    ApplyPatchOptions, BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions,
    CheckoutOptions, CleanOptions, CommitGraphInfo, CommitGraphWriteOptions, CommitOptions,
    CommitPort, ExpectedOld, GcOptions, HookInfo, HooksPort, MaintenancePort, PathSelection,
    PathSides, ReadTreeOptions, RefUpdatePort, ResetOptions, ResetPort, RevertOptions, RevertPort,
    StashApplyOptions, StashApplyPathsOptions, StashPort, StashPushOptions, SubmoduleAddOptions,
    SubmoduleDeinitOptions, SubmodulePort, SubmoduleUpdateOptions, TagCreateOptions, TagPort,
    UpdatableRef, UpstreamOptions, WorkingTreePort, WorktreeAddOptions, WorktreePort,
    WorktreeRemoveOptions, WriteTreeOptions,
};

/// A port stand-in: every method records the call and fails with `Unsupported`.
#[derive(Debug, Default)]
pub(crate) struct PortStub {
    calls: AtomicUsize,
}

impl PortStub {
    /// How many port methods (and disposals) ran.
    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn fail<'a, T: Send + 'a>(&self) -> BoxFuture<'a, Result<T>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Err(unsupported())))
    }

    fn fail_stream<T: Send + 'static>(&self) -> ResultStream<T> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        ResultStream::new(|_push, _cancel| async { Err(unsupported()) })
    }
}

fn unsupported() -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new("test.portStub", "port stub"),
    )
}

impl EngineDisposer for PortStub {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(()))
    }
}

impl RepositoryDiscoveryPort for PortStub {
    fn discover<'a>(
        &'a self,
        _: &'a Path,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.fail()
    }
    fn head<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        self.fail()
    }
    fn operation_state<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        self.fail()
    }
    fn init<'a>(
        &'a self,
        _: &'a Path,
        _: &'a InitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.fail()
    }
}

impl GraphSourcePort for PortStub {
    fn stream(
        &self,
        _: &RepositoryInfo,
        _: &GraphQuery,
        _: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        self.fail_stream()
    }
}

impl CommitLogPort for PortStub {
    fn commit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        self.fail()
    }
    fn commits<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Oid],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        self.fail()
    }
    fn search(
        &self,
        _: &RepositoryInfo,
        _: &CommitQuery,
        _: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        self.fail_stream()
    }
    fn rev_parse<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail()
    }
    fn merge_base<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a Revspec,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.fail()
    }
    fn is_ancestor<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a Revspec,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        self.fail()
    }
    fn containing_refs<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: ContainingRefKind,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        self.fail()
    }
}

impl RefsPort for PortStub {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefListOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        self.fail()
    }
    fn enrich<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [RefName],
        _: &'a [RefEnrichField],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        self.fail()
    }
    fn stashes<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        self.fail()
    }
}

impl StatusPort for PortStub {
    fn status<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a StatusOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        self.fail()
    }
}

impl DiffPort for PortStub {
    fn summary<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a DiffSpec,
        _: &'a DiffOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        self.fail()
    }
    fn file<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a DiffSpec,
        _: &'a RepoRelativePath,
        _: &'a DiffOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FileDiff>> {
        self.fail()
    }
    fn patch(
        &self,
        _: &RepositoryInfo,
        _: &DiffSpec,
        _: &[RepoRelativePath],
        _: &DiffOptions,
        _: &CallOptions,
    ) -> ResultStream<FileDiff> {
        self.fail_stream()
    }
    fn combined_summary<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Oid],
        _: &'a DiffOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        self.fail()
    }
}

impl BlobPort for PortStub {
    fn read<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a RepoRelativePath,
        _: &'a BlobReadOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        self.fail()
    }
    fn info<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a RepoRelativePath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        self.fail()
    }
    fn ls_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: Option<&'a RepoRelativePath>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        self.fail()
    }
}

impl FileHistoryPort for PortStub {
    fn history(
        &self,
        _: &RepositoryInfo,
        _: &RepoRelativePath,
        _: &FileHistoryOptions,
        _: &CallOptions,
    ) -> ResultStream<FileHistoryEntry> {
        self.fail_stream()
    }
}

impl ConfigPort for PortStub {
    fn list<'a>(
        &'a self,
        _: Option<&'a RepositoryInfo>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        self.fail()
    }
    fn get<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        self.fail()
    }
    fn set<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: &'a str,
        _: ConfigScope,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn unset<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: ConfigScope,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl WorkingTreePort for PortStub {
    fn stage<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a PathSelection,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn unstage<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a PathSelection,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn apply_patch<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: &'a ApplyPatchOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn discard<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Pathspec],
        _: &'a PathSides,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn clean<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [Pathspec]>,
        _: &'a CleanOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        self.fail()
    }
    fn restore<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a [Pathspec],
        _: &'a PathSides,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn remove_from_index<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Pathspec],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl CommitPort for PortStub {
    fn commit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail()
    }
    fn verify<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SignatureStatus>> {
        self.fail()
    }
}

impl BranchPort for PortStub {
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchCreateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.fail()
    }
    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchDeleteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn rename<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a BranchRenameOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.fail()
    }
    fn checkout<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CheckoutOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        self.fail()
    }
    fn set_upstream<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpstreamOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl TagPort for PortStub {
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a TagCreateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        self.fail()
    }
    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl StashPort for PortStub {
    fn push<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a StashPushOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>> {
        self.fail()
    }
    fn apply<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a StashApplyOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn pop<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a StashApplyOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn drop<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn apply_paths<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a [Pathspec],
        _: &'a StashApplyPathsOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn rename<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: u32,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>> {
        self.fail()
    }
    fn create<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [Pathspec]>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.fail()
    }
    fn store<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl ResetPort for PortStub {
    fn reset<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a ResetOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl RevertPort for PortStub {
    fn revert<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RevertOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl RefUpdatePort for PortStub {
    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a Oid,
        _: &'a ExpectedOld,
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn delete<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RefName,
        _: Option<&'a Oid>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn symbolic_update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a UpdatableRef,
        _: &'a RefName,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn write_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a WriteTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail()
    }
    fn read_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a ReadTreeOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn commit_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a [Oid],
        _: &'a str,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail()
    }
    fn mktree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [TreeEntry],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail()
    }
    fn hash_object<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [u8],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.fail()
    }
    fn update_index_refresh<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl WorktreePort for PortStub {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>> {
        self.fail()
    }
    fn add<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a WorktreeAddOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>> {
        self.fail()
    }
    fn remove<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a WorktreeRemoveOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn lock<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: Option<&'a str>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn unlock<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn forget<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoPath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn prune<'a>(&'a self, _: &'a RepositoryInfo, _: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl SubmodulePort for PortStub {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>> {
        self.fail()
    }
    fn add<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a SubmoduleAddOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>> {
        self.fail()
    }
    fn init<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: Option<&'a [RepoRelativePath]>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn update<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a SubmoduleUpdateOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn deinit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoRelativePath,
        _: &'a SubmoduleDeinitOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn remove<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a RepoRelativePath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl HooksPort for PortStub {
    fn list<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HookInfo>>> {
        self.fail()
    }
    fn hooks_path<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.fail()
    }
    fn set_enabled<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a str,
        _: bool,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

impl MaintenancePort for PortStub {
    fn write_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitGraphWriteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
    fn has_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        self.fail()
    }
    fn gc<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a GcOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.fail()
    }
}

/// The capabilities of the stub engines (git 2.43.0).
pub(crate) fn capabilities() -> GitCapabilities {
    GitCapabilities {
        version: GitVersion {
            major: 2,
            minor: 43,
            patch: 0,
            raw: "2.43.0".into(),
        },
        ahead_behind_format: true,
        reftable: false,
        fsmonitor_builtin: false,
        sparse_cone: true,
        executable: PathBuf::from("/usr/bin/git"),
    }
}

/// The read side of a stub engine, every port backed by `stub`.
pub(crate) fn read_engine(stub: &Arc<PortStub>) -> ReadEngine {
    ReadEngine {
        capabilities: capabilities(),
        discovery: stub.clone(),
        graph: stub.clone(),
        log: stub.clone(),
        refs: stub.clone(),
        status: stub.clone(),
        diff: stub.clone(),
        blob: stub.clone(),
        history: stub.clone(),
        config: stub.clone(),
    }
}

/// The write side of a stub engine, every port backed by `stub`.
pub(crate) fn write_engine(stub: &Arc<PortStub>) -> WriteEngine {
    WriteEngine {
        working_tree: stub.clone(),
        commit: stub.clone(),
        branch: stub.clone(),
        tag: stub.clone(),
        stash: stub.clone(),
        reset: stub.clone(),
        revert: stub.clone(),
        ref_update: stub.clone(),
        worktree: stub.clone(),
        submodule: stub.clone(),
        hooks: stub.clone(),
        maintenance: stub.clone(),
    }
}

/// A read-only engine with the given write ports added; every port and the disposer is
/// `stub`.
pub(crate) fn make_engine_with(stub: &Arc<PortStub>, with_ports: &[EngineMember]) -> GitEngine {
    let mut engine = GitEngine::new(read_engine(stub), stub.clone());
    for member in with_ports {
        match member {
            EngineMember::WorkingTree => engine.working_tree = Some(stub.clone()),
            EngineMember::Commit => engine.commit = Some(stub.clone()),
            EngineMember::Branch => engine.branch = Some(stub.clone()),
            EngineMember::Tag => engine.tag = Some(stub.clone()),
            EngineMember::Stash => engine.stash = Some(stub.clone()),
            EngineMember::Reset => engine.reset = Some(stub.clone()),
            EngineMember::Revert => engine.revert = Some(stub.clone()),
            EngineMember::RefUpdate => engine.ref_update = Some(stub.clone()),
            EngineMember::Worktree => engine.worktree = Some(stub.clone()),
            EngineMember::Submodule => engine.submodule = Some(stub.clone()),
            EngineMember::Hooks => engine.hooks = Some(stub.clone()),
            EngineMember::Maintenance => engine.maintenance = Some(stub.clone()),
            EngineMember::Capabilities
            | EngineMember::Discovery
            | EngineMember::Graph
            | EngineMember::Log
            | EngineMember::Refs
            | EngineMember::Status
            | EngineMember::Diff
            | EngineMember::Blob
            | EngineMember::History
            | EngineMember::Config
            | EngineMember::Dispose => panic!("{} is not a write port", member.as_str()),
        }
    }
    engine
}

/// A read-only engine with the given write ports added.
pub(crate) fn make_engine(with_ports: &[EngineMember]) -> GitEngine {
    make_engine_with(&Arc::new(PortStub::default()), with_ports)
}

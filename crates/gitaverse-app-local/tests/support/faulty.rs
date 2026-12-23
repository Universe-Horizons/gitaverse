//! Fault injection over a whole command engine (TS `faulty` of `faults.test.ts`): every port
//! method counts as one call, and call number `fail_at` (0-based) answers `Err(Io)`; streaming
//! methods fail through their stream's completion. Generated from the port traits of
//! `gitaverse-ports` (TS wraps each port in a `Proxy`).

#![allow(
    dead_code,
    unreachable_pub,
    clippy::too_many_arguments,
    reason = "test support: one forwarding method per port method"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gitaverse_app_commands::CommandEngine;
use gitaverse_domain::*;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::ConfigScope;
use gitaverse_ports::*;

/// The call counter shared by every wrapped port.
#[derive(Debug)]
pub struct FaultState {
    fail_at: usize,
    calls: AtomicUsize,
    failed: AtomicBool,
    after_failure: AtomicUsize,
}

impl FaultState {
    fn tick(&self) -> Option<AppError> {
        if self.failed.load(Ordering::SeqCst) {
            self.after_failure.fetch_add(1, Ordering::SeqCst);
        }
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if n == self.fail_at {
            self.failed.store(true, Ordering::SeqCst);
            return Some(AppError::new(
                ErrorCode::Io,
                Message::new("test.injected", "injected"),
            ));
        }
        None
    }

    /// Whether the injected failure happened.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// Port calls made after the injected failure.
    pub fn after_failure(&self) -> usize {
        self.after_failure.load(Ordering::SeqCst)
    }
}

fn failing_stream<T: Send + 'static>(e: AppError) -> ResultStream<T> {
    ResultStream::new(move |_push, _token| async move { Err::<StreamSummary, AppError>(e) })
}

/// `engine` with every port wrapped so that call number `fail_at` fails with `Io`.
pub fn faulty(engine: &CommandEngine, fail_at: usize) -> (CommandEngine, Arc<FaultState>) {
    let state = Arc::new(FaultState {
        fail_at,
        calls: AtomicUsize::new(0),
        failed: AtomicBool::new(false),
        after_failure: AtomicUsize::new(0),
    });
    macro_rules! wrap {
        ($field:ident, $ty:ident) => {
            Arc::new($ty {
                inner: Arc::clone(&engine.$field),
                state: Arc::clone(&state),
            })
        };
    }
    let wrapped = CommandEngine {
        capabilities: engine.capabilities.clone(),
        discovery: wrap!(discovery, FaultyRepositoryDiscoveryPort),
        graph: wrap!(graph, FaultyGraphSourcePort),
        log: wrap!(log, FaultyCommitLogPort),
        refs: wrap!(refs, FaultyRefsPort),
        status: wrap!(status, FaultyStatusPort),
        diff: wrap!(diff, FaultyDiffPort),
        blob: wrap!(blob, FaultyBlobPort),
        history: wrap!(history, FaultyFileHistoryPort),
        config: wrap!(config, FaultyConfigPort),
        working_tree: wrap!(working_tree, FaultyWorkingTreePort),
        commit: wrap!(commit, FaultyCommitPort),
        branch: wrap!(branch, FaultyBranchPort),
        tag: wrap!(tag, FaultyTagPort),
        stash: wrap!(stash, FaultyStashPort),
        reset: wrap!(reset, FaultyResetPort),
        revert: wrap!(revert, FaultyRevertPort),
        ref_update: wrap!(ref_update, FaultyRefUpdatePort),
        worktree: wrap!(worktree, FaultyWorktreePort),
        submodule: wrap!(submodule, FaultySubmodulePort),
        hooks: wrap!(hooks, FaultyHooksPort),
        maintenance: wrap!(maintenance, FaultyMaintenancePort),
    };
    (wrapped, state)
}

/// `RepositoryDiscoveryPort` with fault injection.
pub struct FaultyRepositoryDiscoveryPort {
    inner: Arc<dyn RepositoryDiscoveryPort>,
    state: Arc<FaultState>,
}

impl RepositoryDiscoveryPort for FaultyRepositoryDiscoveryPort {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.discover(path, opts)
    }

    fn head<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.head(repo, opts)
    }

    fn operation_state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.operation_state(repo, opts)
    }

    fn init<'a>(
        &'a self,
        path: &'a Path,
        init: &'a InitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.init(path, init, opts)
    }
}

/// `GraphSourcePort` with fault injection.
pub struct FaultyGraphSourcePort {
    inner: Arc<dyn GraphSourcePort>,
    state: Arc<FaultState>,
}

impl GraphSourcePort for FaultyGraphSourcePort {
    fn stream(
        &self,
        repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        if let Some(e) = self.state.tick() {
            return failing_stream(e);
        }
        self.inner.stream(repo, query, opts)
    }
}

/// `CommitLogPort` with fault injection.
pub struct FaultyCommitLogPort {
    inner: Arc<dyn CommitLogPort>,
    state: Arc<FaultState>,
}

impl CommitLogPort for FaultyCommitLogPort {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.commit(repo, oid, opts)
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.commits(repo, oids, opts)
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        if let Some(e) = self.state.tick() {
            return failing_stream(e);
        }
        self.inner.search(repo, query, opts)
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.rev_parse(repo, rev, opts)
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.merge_base(repo, a, b, opts)
    }

    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.is_ancestor(repo, a, b, opts)
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.containing_refs(repo, oid, kind, opts)
    }
}

/// `RefsPort` with fault injection.
pub struct FaultyRefsPort {
    inner: Arc<dyn RefsPort>,
    state: Arc<FaultState>,
}

impl RefsPort for FaultyRefsPort {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.list(repo, list, opts)
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.enrich(repo, refs, fields, opts)
    }

    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.stashes(repo, opts)
    }
}

/// `StatusPort` with fault injection.
pub struct FaultyStatusPort {
    inner: Arc<dyn StatusPort>,
    state: Arc<FaultState>,
}

impl StatusPort for FaultyStatusPort {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.status(repo, status, opts)
    }
}

/// `DiffPort` with fault injection.
pub struct FaultyDiffPort {
    inner: Arc<dyn DiffPort>,
    state: Arc<FaultState>,
}

impl DiffPort for FaultyDiffPort {
    fn summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.summary(repo, spec, diff, opts)
    }

    fn file<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        path: &'a RepoRelativePath,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FileDiff>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.file(repo, spec, path, diff, opts)
    }

    fn patch(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileDiff> {
        if let Some(e) = self.state.tick() {
            return failing_stream(e);
        }
        self.inner.patch(repo, spec, paths, diff, opts)
    }

    fn combined_summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.combined_summary(repo, oids, diff, opts)
    }
}

/// `BlobPort` with fault injection.
pub struct FaultyBlobPort {
    inner: Arc<dyn BlobPort>,
    state: Arc<FaultState>,
}

impl BlobPort for FaultyBlobPort {
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.read(repo, rev, path, read, opts)
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.info(repo, rev, path, opts)
    }

    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.ls_tree(repo, rev, path, opts)
    }
}

/// `FileHistoryPort` with fault injection.
pub struct FaultyFileHistoryPort {
    inner: Arc<dyn FileHistoryPort>,
    state: Arc<FaultState>,
}

impl FileHistoryPort for FaultyFileHistoryPort {
    fn history(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        history: &FileHistoryOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileHistoryEntry> {
        if let Some(e) = self.state.tick() {
            return failing_stream(e);
        }
        self.inner.history(repo, path, history, opts)
    }
}

/// `ConfigPort` with fault injection.
pub struct FaultyConfigPort {
    inner: Arc<dyn ConfigPort>,
    state: Arc<FaultState>,
}

impl ConfigPort for FaultyConfigPort {
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.list(repo, opts)
    }

    fn get<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.get(repo, key, opts)
    }

    fn set<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.set(repo, key, value, scope, opts)
    }

    fn unset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.unset(repo, key, scope, opts)
    }
}

/// `WorkingTreePort` with fault injection.
pub struct FaultyWorkingTreePort {
    inner: Arc<dyn WorkingTreePort>,
    state: Arc<FaultState>,
}

impl WorkingTreePort for FaultyWorkingTreePort {
    fn stage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.stage(repo, paths, opts)
    }

    fn unstage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.unstage(repo, paths, opts)
    }

    fn apply_patch<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        patch: &'a str,
        apply: &'a ApplyPatchOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.apply_patch(repo, patch, apply, opts)
    }

    fn discard<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.discard(repo, paths, sides, opts)
    }

    fn clean<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        clean: &'a CleanOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.clean(repo, paths, clean, opts)
    }

    fn restore<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.restore(repo, rev, paths, sides, opts)
    }

    fn remove_from_index<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.remove_from_index(repo, paths, opts)
    }
}

/// `CommitPort` with fault injection.
pub struct FaultyCommitPort {
    inner: Arc<dyn CommitPort>,
    state: Arc<FaultState>,
}

impl CommitPort for FaultyCommitPort {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        commit: &'a CommitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.commit(repo, commit, opts)
    }

    fn verify<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SignatureStatus>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.verify(repo, oid, opts)
    }
}

/// `BranchPort` with fault injection.
pub struct FaultyBranchPort {
    inner: Arc<dyn BranchPort>,
    state: Arc<FaultState>,
}

impl BranchPort for FaultyBranchPort {
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a BranchCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.create(repo, create, opts)
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        delete: &'a BranchDeleteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.delete(repo, delete, opts)
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rename: &'a BranchRenameOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.rename(repo, rename, opts)
    }

    fn checkout<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        checkout: &'a CheckoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.checkout(repo, checkout, opts)
    }

    fn set_upstream<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        upstream: &'a UpstreamOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.set_upstream(repo, upstream, opts)
    }
}

/// `TagPort` with fault injection.
pub struct FaultyTagPort {
    inner: Arc<dyn TagPort>,
    state: Arc<FaultState>,
}

impl TagPort for FaultyTagPort {
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a TagCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.create(repo, create, opts)
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.delete(repo, name, opts)
    }
}

/// `StashPort` with fault injection.
pub struct FaultyStashPort {
    inner: Arc<dyn StashPort>,
    state: Arc<FaultState>,
}

impl StashPort for FaultyStashPort {
    fn push<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        push: &'a StashPushOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.push(repo, push, opts)
    }

    fn apply<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.apply(repo, index, apply, opts)
    }

    fn pop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.pop(repo, index, apply, opts)
    }

    fn drop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        StashPort::drop(&*self.inner, repo, index, opts)
    }

    fn apply_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        paths: &'a [Pathspec],
        apply: &'a StashApplyPathsOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.apply_paths(repo, index, paths, apply, opts)
    }

    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.rename(repo, index, message, opts)
    }

    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.create(repo, paths, opts)
    }

    fn store<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.store(repo, oid, message, opts)
    }
}

/// `ResetPort` with fault injection.
pub struct FaultyResetPort {
    inner: Arc<dyn ResetPort>,
    state: Arc<FaultState>,
}

impl ResetPort for FaultyResetPort {
    fn reset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        reset: &'a ResetOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.reset(repo, reset, opts)
    }
}

/// `RevertPort` with fault injection.
pub struct FaultyRevertPort {
    inner: Arc<dyn RevertPort>,
    state: Arc<FaultState>,
}

impl RevertPort for FaultyRevertPort {
    fn revert<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        revert: &'a RevertOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.revert(repo, revert, opts)
    }
}

/// `RefUpdatePort` with fault injection.
pub struct FaultyRefUpdatePort {
    inner: Arc<dyn RefUpdatePort>,
    state: Arc<FaultState>,
}

impl RefUpdatePort for FaultyRefUpdatePort {
    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        reason: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner
            .update(repo, name, new_oid, expected_old, reason, opts)
    }

    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a RefName,
        expected_old: Option<&'a Oid>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.delete(repo, name, expected_old, opts)
    }

    fn symbolic_update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        target: &'a RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.symbolic_update(repo, name, target, opts)
    }

    fn write_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a WriteTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.write_tree(repo, write, opts)
    }

    fn read_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        treeish: &'a Revspec,
        read: &'a ReadTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.read_tree(repo, treeish, read, opts)
    }

    fn commit_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        tree: &'a Oid,
        parents: &'a [Oid],
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.commit_tree(repo, tree, parents, message, opts)
    }

    fn mktree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        entries: &'a [TreeEntry],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.mktree(repo, entries, opts)
    }

    fn hash_object<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.hash_object(repo, data, opts)
    }

    fn update_index_refresh<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.update_index_refresh(repo, opts)
    }
}

/// `WorktreePort` with fault injection.
pub struct FaultyWorktreePort {
    inner: Arc<dyn WorktreePort>,
    state: Arc<FaultState>,
}

impl WorktreePort for FaultyWorktreePort {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.list(repo, opts)
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a WorktreeAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.add(repo, add, opts)
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        remove: &'a WorktreeRemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.remove(repo, path, remove, opts)
    }

    fn lock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        reason: Option<&'a str>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.lock(repo, path, reason, opts)
    }

    fn unlock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.unlock(repo, path, opts)
    }

    fn forget<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.forget(repo, path, opts)
    }

    fn prune<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.prune(repo, opts)
    }
}

/// `SubmodulePort` with fault injection.
pub struct FaultySubmodulePort {
    inner: Arc<dyn SubmodulePort>,
    state: Arc<FaultState>,
}

impl SubmodulePort for FaultySubmodulePort {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.list(repo, opts)
    }

    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a SubmoduleAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.add(repo, add, opts)
    }

    fn init<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [RepoRelativePath]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.init(repo, paths, opts)
    }

    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        update: &'a SubmoduleUpdateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.update(repo, update, opts)
    }

    fn deinit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        deinit: &'a SubmoduleDeinitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.deinit(repo, path, deinit, opts)
    }

    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.remove(repo, path, opts)
    }
}

/// `HooksPort` with fault injection.
pub struct FaultyHooksPort {
    inner: Arc<dyn HooksPort>,
    state: Arc<FaultState>,
}

impl HooksPort for FaultyHooksPort {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HookInfo>>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.list(repo, opts)
    }

    fn hooks_path<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.hooks_path(repo, opts)
    }

    fn set_enabled<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        enabled: bool,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.set_enabled(repo, name, enabled, opts)
    }
}

/// `MaintenancePort` with fault injection.
pub struct FaultyMaintenancePort {
    inner: Arc<dyn MaintenancePort>,
    state: Arc<FaultState>,
}

impl MaintenancePort for FaultyMaintenancePort {
    fn write_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a CommitGraphWriteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.write_commit_graph(repo, write, opts)
    }

    fn has_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.has_commit_graph(repo, opts)
    }

    fn gc<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        gc: &'a GcOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        if let Some(e) = self.state.tick() {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.gc(repo, gc, opts)
    }
}

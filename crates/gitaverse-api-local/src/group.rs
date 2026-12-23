//! The local method group (port of `methods.ts`; Registry of methods over Facade services):
//! `commands.*`, `undo.*`, `staging.*`, `commit.*`, `branch.*`, `tag.*`, `stash.*`,
//! `history.*`, `worktree.*`, `submodule.*`, `ignore.*`, `init.*`, `hooks.*`, `signing.*`, and
//! the events `op.started`, `op.output`, `op.progress`, `op.finished` and `journal.changed`.
//!
//! Handlers only resolve the repository session, convert wire strings to domain values and
//! call the services; every mutation runs through the command pipeline, so locking,
//! snapshots, the journal and refresh are the pipeline's. The operation id of a request is its
//! correlation id, so a client can `commands.cancel` it before `op.started` arrives.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_api::{
    EventScope, EventSink, Method, MethodGroup, MethodGroupBuilder, RequestContext,
};
use gitaverse_application::{
    ApplyPatchRequest, BranchCreateRequest, CheckoutRequest, CleanRequest, CommandExecutor,
    CommandRegistry, CommandResult, CommandSpec, CommitRequest, DiscardInput, DiscardRequest,
    InitOptions, JournalEntry, JournalKeep, LicenceChoice, LocalPathList, LocalServices, OpEvent,
    ReadmeChoice, RepositoryRegistry, RepositorySession, RevertRequest, RunOptions,
    SelectionOptions, SigningConfig, SigningService, StashPushRequest, SubmoduleAddRequest,
    SubmoduleUpdateRequest, TagCreateRequest, UndoJournal, WorktreeAddRequest,
    WorktreeRemoveRequest,
};
use gitaverse_domain::{Identity, Oid, RepoId, RepoRelativePath};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Message, Release, Result, Secret,
};
use gitaverse_ports::GpgKeySpec;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::dto;
use crate::events::{JournalChanged, OpFinished, OpOutput, OpProgress, OpStarted};
use crate::methods::{
    BranchCheckout, BranchCreate, BranchDelete, BranchRename, BranchSetUpstream, CommandsCancel,
    CommandsList, CommandsRun, CommitAmendMessage, CommitCreate, CommitPreviewTrailers,
    CommitTemplate, HistoryReset, HistoryRevert, HooksList, HooksSetEnabled, HooksSetPath,
    IgnoreAdd, IgnoreStopTracking, InitCreate, InitTemplates, SigningConfigure,
    SigningGenerateGpgKey, SigningInspectSshKeyFiles, SigningListGpgKeys, SigningListSshKeys,
    SigningSignersAdd, SigningSignersList, SigningSignersRemove, SigningStatus, SigningVerify,
    StagingApplyPatch, StagingClean, StagingDiscard, StagingRestore, StagingRevertHunk,
    StagingStage, StagingStageHunks, StagingUnstage, StagingUnstageHunks, StashApply,
    StashApplyPaths, StashDrop, StashList, StashPop, StashPush, StashRename, SubmoduleAdd,
    SubmoduleInit, SubmoduleList, SubmoduleRemove, SubmoduleUpdate, TagCreate, TagDelete, TagMove,
    TagRename, UndoEntries, UndoPrune, UndoRedo, UndoUndo, WorktreeAdd, WorktreeChanges,
    WorktreeList, WorktreeLock, WorktreeLoss, WorktreePrune, WorktreeRemove, WorktreeUnlock,
};
use crate::schemas::{
    CoAuthorParam, CommandDescriptorDto, CommandResultDto, CommandsListResult,
    CommitPreviewTrailersResult, CommitTemplateResult, DiscardTargetParam, InitCreateResult,
    InitTemplatesResult, JournalChangedPayload, LicenceParam, OpFinishedPayload, OpOutputPayload,
    OpProgressPayload, OpStartedPayload, ProgressDto, ReadmeParam, RepoScoped, SelectionParam,
    SigningListGpgKeysResult, SigningListSshKeysResult, SigningSignersListResult, StashListResult,
    SubmoduleListResult, UndoEntriesResult, WorktreeChangesResult, WorktreeListResult,
};

/// Names of the group's methods, in TS order (TS `localMethodNames`).
pub const LOCAL_METHOD_NAMES: &[&str] = &[
    "commands.run",
    "commands.list",
    "commands.cancel",
    "undo.entries",
    "undo.undo",
    "undo.redo",
    "undo.prune",
    "staging.stage",
    "staging.unstage",
    "staging.stageHunks",
    "staging.unstageHunks",
    "staging.applyPatch",
    "staging.discard",
    "staging.clean",
    "staging.revertHunk",
    "staging.restore",
    "commit.create",
    "commit.amendMessage",
    "commit.template",
    "commit.previewTrailers",
    "branch.create",
    "branch.delete",
    "branch.rename",
    "branch.checkout",
    "branch.setUpstream",
    "tag.create",
    "tag.delete",
    "tag.rename",
    "tag.move",
    "stash.list",
    "stash.push",
    "stash.apply",
    "stash.pop",
    "stash.drop",
    "stash.applyPaths",
    "stash.rename",
    "history.reset",
    "history.revert",
    "worktree.list",
    "worktree.changes",
    "worktree.loss",
    "worktree.add",
    "worktree.remove",
    "worktree.lock",
    "worktree.unlock",
    "worktree.prune",
    "submodule.list",
    "submodule.add",
    "submodule.init",
    "submodule.update",
    "submodule.remove",
    "ignore.add",
    "ignore.stopTracking",
    "init.create",
    "init.templates",
    "hooks.list",
    "hooks.setPath",
    "hooks.setEnabled",
    "signing.status",
    "signing.listGpgKeys",
    "signing.generateGpgKey",
    "signing.listSshKeys",
    "signing.inspectSshKeyFiles",
    "signing.configure",
    "signing.signers.list",
    "signing.signers.add",
    "signing.signers.remove",
    "signing.verify",
];

/// Names of the group's events, in TS order (TS `localEventNames`).
pub const LOCAL_EVENT_NAMES: &[&str] = &[
    "op.started",
    "op.output",
    "op.progress",
    "op.finished",
    "journal.changed",
];

/// Where repository ids resolve to sessions (TS `Pick<RepositoryRegistry, 'get'>`; the host's
/// `RepositoryRegistry`, the one the read group opens repositories with).
pub trait LocalSessions: Send + Sync {
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
}

impl LocalSessions for RepositoryRegistry {
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        RepositoryRegistry::get(self, id)
    }
}

/// What the group needs of the undo journal (the four `UndoJournal` methods it calls);
/// implemented by `UndoJournal`, replaceable in tests.
pub trait LocalJournal: Send + Sync {
    /// The session's journal, oldest first (see `UndoJournal::load`).
    ///
    /// # Errors
    ///
    /// The journal's errors.
    fn load<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<JournalEntry>>>;
    /// Undoes the newest done entry through `executor` (see `UndoJournal::undo`).
    ///
    /// # Errors
    ///
    /// The journal's errors.
    fn undo<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        executor: &'a CommandExecutor,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<JournalEntry>>>;
    /// Redoes the oldest undone entry through `executor` (see `UndoJournal::redo`).
    ///
    /// # Errors
    ///
    /// The journal's errors.
    fn redo<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        executor: &'a CommandExecutor,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<JournalEntry>>>;
    /// Keeps the newest entries (see `UndoJournal::prune`).
    ///
    /// # Errors
    ///
    /// The journal's errors.
    fn prune<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        keep: JournalKeep,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

impl LocalJournal for UndoJournal {
    fn load<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<JournalEntry>>> {
        Box::pin(UndoJournal::load(self, session, opts))
    }

    fn undo<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        executor: &'a CommandExecutor,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<JournalEntry>>> {
        Box::pin(UndoJournal::undo(self, session, executor, opts))
    }

    fn redo<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        executor: &'a CommandExecutor,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<JournalEntry>>> {
        Box::pin(UndoJournal::redo(self, session, executor, opts))
    }

    fn prune<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        keep: JournalKeep,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(UndoJournal::prune(self, session, keep, opts))
    }
}

/// Collaborators of [`local_methods`] (TS `LocalDeps`).
#[derive(Clone)]
pub struct LocalDeps {
    /// The command pipeline (its events are bridged to the API).
    pub executor: Arc<CommandExecutor>,
    /// The registered command handlers (`commands.list`).
    pub registry: Arc<CommandRegistry>,
    /// The undo journal.
    pub journal: Arc<dyn LocalJournal>,
    /// The local facades over the executor.
    pub services: LocalServices,
    /// The signing service.
    pub signing: Arc<SigningService>,
    /// Where repository ids resolve to sessions. Additive (TS deviation 1): the plan's
    /// dependency list had no way to find the session of a `repoId`.
    pub sessions: Arc<dyn LocalSessions>,
}

impl fmt::Debug for LocalDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalDeps").finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `NotFound` for a repository id that is not open.
fn repo_not_open(repo_id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("error.api.repoNotOpen", "Repository {repoId} is not open.")
            .with_param("repoId", repo_id.to_owned()),
    )
}

/// Options of a command: the request's cancellation and priority, and its correlation id as
/// the operation id.
fn run_options(ctx: &RequestContext) -> RunOptions {
    RunOptions {
        op_id: Some(ctx.correlation_id().to_owned()),
        call: ctx.options().clone(),
    }
}

/// A wire selection as the service's hunk selection (TS `toSelection`): the path is parsed,
/// then the value is built through serde (the selection type is inferred from the service
/// that takes it).
fn to_selection<T: DeserializeOwned>(p: &SelectionParam) -> Result<T> {
    let path = RepoRelativePath::parse(&p.path)?;
    let json = serde_json::json!({ "path": path.as_str(), "hunks": p.hunks });
    serde_json::from_value(json)
        .map_err(|e| AppError::internal(format!("a hunk selection has an unexpected shape: {e}")))
}

fn identities(list: &[CoAuthorParam]) -> Vec<Identity> {
    list.iter()
        .map(|c| Identity {
            name: c.name.clone(),
            email: c.email.clone(),
        })
        .collect()
}

struct State {
    executor: Arc<CommandExecutor>,
    registry: Arc<CommandRegistry>,
    journal: Arc<dyn LocalJournal>,
    services: LocalServices,
    signing: Arc<SigningService>,
    sessions: Arc<dyn LocalSessions>,
}

impl State {
    fn session_of(&self, repo_id: &str) -> Result<Arc<RepositorySession>> {
        let id = RepoId::parse(repo_id)?;
        self.sessions.get(&id).ok_or_else(|| repo_not_open(repo_id))
    }
}

type Shared = Arc<State>;

/// A method that resolves the session, then runs a command through a service.
fn mutation<M, F, Fut, R>(builder: MethodGroupBuilder, state: &Shared, run: F) -> MethodGroupBuilder
where
    M: Method<Result = CommandResultDto>,
    M::Params: RepoScoped,
    F: Fn(Shared, Arc<RepositorySession>, M::Params, RunOptions) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<CommandResult<R>>> + Send + 'static,
    R: Serialize,
{
    let state = Arc::clone(state);
    builder.method::<M, _, _>(move |ctx, p| {
        let running = state
            .session_of(p.repo_id())
            .map(|session| run(Arc::clone(&state), session, p, run_options(&ctx)));
        async move {
            let r = running?.await?;
            Ok(dto::command_result(&r))
        }
    })
}

/// A read method that resolves the session.
fn query<M, F, Fut>(builder: MethodGroupBuilder, state: &Shared, run: F) -> MethodGroupBuilder
where
    M: Method,
    M::Params: RepoScoped,
    F: Fn(Shared, Arc<RepositorySession>, M::Params, RunOptions) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<M::Result>> + Send + 'static,
{
    let state = Arc::clone(state);
    builder.method::<M, _, _>(move |ctx, p| {
        let running = state
            .session_of(p.repo_id())
            .map(|session| run(Arc::clone(&state), session, p, run_options(&ctx)));
        async move { running?.await }
    })
}

/// The method group over the local services (TS `localMethods`).
pub fn local_methods(deps: LocalDeps) -> MethodGroup {
    let state: Shared = Arc::new(State {
        executor: deps.executor,
        registry: deps.registry,
        journal: deps.journal,
        services: deps.services,
        signing: deps.signing,
        sessions: deps.sessions,
    });
    let mut b = MethodGroup::builder("local");

    // --- commands -------------------------------------------------------------------------
    b = mutation::<CommandsRun, _, _, _>(b, &state, |st, s, p, o| async move {
        let spec = CommandSpec::new(p.spec.command_type, p.spec.params);
        st.executor.run(&s, &spec, &o).await
    });
    let st = Arc::clone(&state);
    b = b.method::<CommandsList, _, _>(move |_ctx, _p| {
        let commands = st
            .registry
            .list()
            .into_iter()
            .map(|d| CommandDescriptorDto {
                command_type: d.command_type,
                kind: d.category,
                undoable: d.undoable,
                cancellable: d.cancellable,
            })
            .collect();
        async move { Ok(CommandsListResult { commands }) }
    });
    let st = Arc::clone(&state);
    b = b.method::<CommandsCancel, _, _>(move |_ctx, p| {
        st.executor.cancel(&p.op_id);
        async { Ok(()) }
    });

    // --- undo -----------------------------------------------------------------------------
    b = query::<UndoEntries, _, _>(b, &state, |st, s, _p, o| async move {
        let entries = st.journal.load(&s, &o.call).await?;
        Ok(UndoEntriesResult {
            entries: entries.iter().map(dto::journal_entry).collect(),
        })
    });
    b = mutation::<UndoUndo, _, _, _>(b, &state, |st, s, _p, o| async move {
        let r = st.journal.undo(&s, &st.executor, &o.call).await?;
        Ok(entry_result(r))
    });
    b = mutation::<UndoRedo, _, _, _>(b, &state, |st, s, _p, o| async move {
        let r = st.journal.redo(&s, &st.executor, &o.call).await?;
        Ok(entry_result(r))
    });
    b = query::<UndoPrune, _, _>(b, &state, |st, s, p, o| async move {
        let keep = JournalKeep {
            count: usize::try_from(p.count).unwrap_or(usize::MAX),
            days: p.days,
        };
        st.journal.prune(&s, keep, &o.call).await
    });

    // --- staging --------------------------------------------------------------------------
    b = mutation::<StagingStage, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.staging.stage(&s, &p.paths, &o).await
    });
    b = mutation::<StagingUnstage, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.staging.unstage(&s, &p.paths, &o).await
    });
    b = mutation::<StagingStageHunks, _, _, _>(b, &state, |st, s, p, o| async move {
        let sel = to_selection(&p.selection)?;
        let opts = SelectionOptions {
            run: o,
            context: p.context,
        };
        st.services.staging.stage_hunks(&s, &sel, &opts).await
    });
    b = mutation::<StagingUnstageHunks, _, _, _>(b, &state, |st, s, p, o| async move {
        let sel = to_selection(&p.selection)?;
        let opts = SelectionOptions {
            run: o,
            context: p.context,
        };
        st.services.staging.unstage_hunks(&s, &sel, &opts).await
    });
    b = mutation::<StagingApplyPatch, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = ApplyPatchRequest {
            index: p.index,
            worktree: p.worktree,
            reverse: p.reverse,
        };
        st.services.staging.apply_patch(&s, &p.patch, req, &o).await
    });
    b = mutation::<StagingDiscard, _, _, _>(b, &state, |st, s, p, o| async move {
        let flags = DiscardRequest {
            untracked: p.untracked.unwrap_or(false),
            ignored: p.ignored.unwrap_or(false),
            staged: p.staged.unwrap_or(false),
        };
        let (input, context) = match p.target {
            DiscardTargetParam::Paths { paths } => (DiscardInput::Paths(paths), None),
            DiscardTargetParam::Hunks { selection, context } => {
                (DiscardInput::Selection(to_selection(&selection)?), context)
            }
        };
        let opts = SelectionOptions { run: o, context };
        st.services.staging.discard(&s, &input, flags, &opts).await
    });
    b = mutation::<StagingClean, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = CleanRequest {
            paths: p.paths,
            directories: p.directories,
            ignored: p.ignored,
        };
        st.services.staging.clean(&s, &req, &o).await
    });
    b = mutation::<StagingRevertHunk, _, _, _>(b, &state, |st, s, p, o| async move {
        let oid = Oid::parse(&p.oid)?;
        let sel = to_selection(&p.selection)?;
        let opts = SelectionOptions {
            run: o,
            context: p.context,
        };
        st.services
            .staging
            .revert_hunk_from_commit(&s, &oid, &sel, p.to_index.unwrap_or(false), &opts)
            .await
    });
    b = mutation::<StagingRestore, _, _, _>(b, &state, |st, s, p, o| async move {
        let oid = Oid::parse(&p.oid)?;
        let paths = LocalPathList::Paths(p.paths);
        st.services
            .staging
            .restore_from_commit(&s, &oid, &paths, &o)
            .await
    });

    // --- commit ---------------------------------------------------------------------------
    b = mutation::<CommitCreate, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = CommitRequest {
            message: p.message,
            amend: p.amend,
            no_verify: p.no_verify,
            sign: p.sign,
            co_authors: identities(p.co_authors.as_deref().unwrap_or_default()),
            allow_empty: p.allow_empty,
        };
        st.services.commit.commit(&s, &req, &o).await
    });
    b = mutation::<CommitAmendMessage, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.commit.amend_message(&s, &p.message, &o).await
    });
    b = query::<CommitTemplate, _, _>(b, &state, |st, s, _p, o| async move {
        let t = st.services.commit.template(&s, &o.call).await?;
        Ok(CommitTemplateResult {
            text: t.text,
            source: t.source,
        })
    });
    let st = Arc::clone(&state);
    b = b.method::<CommitPreviewTrailers, _, _>(move |_ctx, p| {
        let message = st
            .services
            .commit
            .preview_trailers(&p.message, &identities(&p.co_authors));
        async move { Ok(CommitPreviewTrailersResult { message }) }
    });

    // --- branch ---------------------------------------------------------------------------
    b = mutation::<BranchCreate, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = BranchCreateRequest {
            start_point: p.start_point,
            force: p.force.unwrap_or(false),
            track: p.track.unwrap_or(false),
        };
        st.services.branch.create(&s, &p.name, &req, &o).await
    });
    b = mutation::<BranchDelete, _, _, _>(b, &state, |st, s, p, o| async move {
        let (remote, force) = (p.remote.unwrap_or(false), p.force.unwrap_or(false));
        st.services
            .branch
            .delete(&s, &p.names, remote, force, &o)
            .await
    });
    b = mutation::<BranchRename, _, _, _>(b, &state, |st, s, p, o| async move {
        let force = p.force.unwrap_or(false);
        st.services
            .branch
            .rename(&s, &p.from, &p.to, force, &o)
            .await
    });
    b = mutation::<BranchCheckout, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = CheckoutRequest {
            policy: p.policy.unwrap_or_default(),
            create_branch: p.create_branch,
            detach: p.detach.unwrap_or(false),
        };
        st.services.branch.checkout(&s, &p.target, &req, &o).await
    });
    b = mutation::<BranchSetUpstream, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services
            .branch
            .set_upstream(&s, &p.branch, p.upstream.as_deref(), &o)
            .await
    });

    // --- tag ------------------------------------------------------------------------------
    b = mutation::<TagCreate, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = TagCreateRequest {
            target: p.target,
            message: p.message,
            sign: p.sign,
            force: p.force.unwrap_or(false),
        };
        st.services.tag.create(&s, &p.name, &req, &o).await
    });
    b = mutation::<TagDelete, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.tag.delete(&s, &p.names, &o).await
    });
    b = mutation::<TagRename, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.tag.rename(&s, &p.from, &p.to, &o).await
    });
    b = mutation::<TagMove, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.tag.move_to(&s, &p.name, &p.target, &o).await
    });

    // --- stash ----------------------------------------------------------------------------
    b = query::<StashList, _, _>(b, &state, |st, s, _p, o| async move {
        let list = st.services.stash.list(&s, &o.call).await?;
        Ok(StashListResult {
            stashes: list.iter().map(dto::stash).collect(),
        })
    });
    b = mutation::<StashPush, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = StashPushRequest {
            message: p.message,
            paths: p.paths,
            include_untracked: p.include_untracked.unwrap_or(false),
            keep_index: p.keep_index.unwrap_or(false),
            staged: p.staged.unwrap_or(false),
        };
        st.services.stash.push(&s, &req, &o).await
    });
    b = mutation::<StashApply, _, _, _>(b, &state, |st, s, p, o| async move {
        let reinstate = p.reinstate_index.unwrap_or(false);
        st.services.stash.apply(&s, p.index, reinstate, &o).await
    });
    b = mutation::<StashPop, _, _, _>(b, &state, |st, s, p, o| async move {
        let reinstate = p.reinstate_index.unwrap_or(false);
        st.services.stash.pop(&s, p.index, reinstate, &o).await
    });
    b = mutation::<StashDrop, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.stash.drop(&s, &p.indices, &o).await
    });
    b = mutation::<StashApplyPaths, _, _, _>(b, &state, |st, s, p, o| async move {
        let paths = LocalPathList::Paths(p.paths);
        let staged = p.staged.unwrap_or(false);
        st.services
            .stash
            .apply_paths(&s, p.index, &paths, staged, &o)
            .await
    });
    b = mutation::<StashRename, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.stash.rename(&s, p.index, &p.message, &o).await
    });

    // --- history --------------------------------------------------------------------------
    b = mutation::<HistoryReset, _, _, _>(b, &state, |st, s, p, o| async move {
        let mode = p.mode.unwrap_or_default();
        st.services.history.reset(&s, &p.target, mode, &o).await
    });
    b = mutation::<HistoryRevert, _, _, _>(b, &state, |st, s, p, o| async move {
        let oids = p
            .oids
            .iter()
            .map(|x| Oid::parse(x))
            .collect::<Result<Vec<Oid>>>()?;
        let req = RevertRequest {
            no_commit: p.no_commit.unwrap_or(false),
            mainline: p.mainline,
        };
        st.services.history.revert(&s, &oids, req, &o).await
    });

    // --- worktree -------------------------------------------------------------------------
    b = query::<WorktreeList, _, _>(b, &state, |st, s, _p, o| async move {
        let list = st.services.worktree.list(&s, &o.call).await?;
        let mut worktrees = Vec::with_capacity(list.len());
        for w in &list {
            let facts = st.services.worktree.facts(&s, w, &o.call).await;
            worktrees.push(dto::worktree(w, &facts));
        }
        Ok(WorktreeListResult { worktrees })
    });
    b = query::<WorktreeChanges, _, _>(b, &state, |st, s, p, o| async move {
        let read = st.services.worktree.changes(&s, &p.path, &o.call).await?;
        Ok(WorktreeChangesResult {
            changed: read.changed,
        })
    });
    b = query::<WorktreeLoss, _, _>(b, &state, |st, s, p, o| async move {
        let read = st.services.worktree.loss(&s, &p.path, &o.call).await?;
        Ok(dto::worktree_loss(read))
    });
    b = mutation::<WorktreeAdd, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = WorktreeAddRequest {
            path: p.path,
            branch: p.branch,
            new_branch: p.new_branch,
            commitish: p.commitish,
            track: p.track,
            detach: p.detach.unwrap_or(false),
            force: p.force.unwrap_or(false),
            outside: p.outside.unwrap_or(false),
        };
        st.services.worktree.add(&s, &req, &o).await
    });
    b = mutation::<WorktreeRemove, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = WorktreeRemoveRequest {
            path: p.path,
            force: p.force.unwrap_or(false),
            delete_branch: p.delete_branch.unwrap_or(false),
            force_delete_branch: p.force_delete_branch.unwrap_or(false),
            agreed: p.agreed,
        };
        st.services.worktree.remove(&s, &req, &o).await
    });
    b = mutation::<WorktreeLock, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services
            .worktree
            .lock(&s, &p.path, p.reason.as_deref(), &o)
            .await
    });
    b = mutation::<WorktreeUnlock, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.worktree.unlock(&s, &p.path, &o).await
    });
    b = mutation::<WorktreePrune, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.worktree.prune(&s, &p.paths, &o).await
    });

    // --- submodule ------------------------------------------------------------------------
    b = query::<SubmoduleList, _, _>(b, &state, |st, s, _p, o| async move {
        let list = st.services.submodule.list(&s, &o.call).await?;
        Ok(SubmoduleListResult {
            submodules: list.iter().map(dto::submodule).collect(),
        })
    });
    b = mutation::<SubmoduleAdd, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = SubmoduleAddRequest {
            url: p.url,
            path: p.path,
            name: p.name,
            branch: p.branch,
        };
        st.services.submodule.add(&s, &req, &o).await
    });
    b = mutation::<SubmoduleInit, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.submodule.init(&s, p.paths.as_deref(), &o).await
    });
    b = mutation::<SubmoduleUpdate, _, _, _>(b, &state, |st, s, p, o| async move {
        let req = SubmoduleUpdateRequest {
            paths: p.paths,
            init: p.init,
            recursive: p.recursive.unwrap_or(false),
        };
        st.services.submodule.update(&s, &req, &o).await
    });
    b = mutation::<SubmoduleRemove, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services.submodule.remove(&s, &p.path, &o).await
    });

    // --- ignore ---------------------------------------------------------------------------
    b = mutation::<IgnoreAdd, _, _, _>(b, &state, |st, s, p, o| async move {
        let file = p.file.unwrap_or_default();
        st.services.ignore.ignore(&s, &p.pattern, file, &o).await
    });
    b = mutation::<IgnoreStopTracking, _, _, _>(b, &state, |st, s, p, o| async move {
        let paths = LocalPathList::Paths(p.paths);
        st.services.ignore.stop_tracking(&s, &paths, &o).await
    });

    // --- init -----------------------------------------------------------------------------
    let st = Arc::clone(&state);
    b = b.method::<InitCreate, _, _>(move |ctx, p| {
        let st = Arc::clone(&st);
        async move {
            let opts = InitOptions {
                bare: p.bare,
                initial_branch: p.initial_branch,
                gitignore_templates: p.gitignore_templates.unwrap_or_default(),
                licence: p.licence.map(|l| match l {
                    LicenceParam::Id(id) => LicenceChoice::id(id),
                    LicenceParam::Choice(c) => LicenceChoice {
                        id: c.id,
                        holder: c.holder,
                        year: c.year,
                    },
                }),
                readme: match p.readme {
                    None | Some(ReadmeParam::Flag(false)) => ReadmeChoice::None,
                    Some(ReadmeParam::Flag(true)) => ReadmeChoice::DirectoryName,
                    Some(ReadmeParam::Title(t)) => ReadmeChoice::Titled(t),
                },
            };
            let r = st.services.init.init(&p.path, &opts, ctx.options()).await?;
            Ok(InitCreateResult {
                info: gitaverse_api::dto::repository(&r.info, None),
                created: r.created,
                skipped: r.skipped,
            })
        }
    });
    let st = Arc::clone(&state);
    b = b.method::<InitTemplates, _, _>(move |_ctx, _p| {
        let names = st.services.init.templates();
        let (mut gitignore, mut licences) = (names.gitignore, names.licences);
        gitignore.sort();
        licences.sort();
        async move {
            Ok(InitTemplatesResult {
                gitignore,
                licences,
            })
        }
    });

    // --- hooks ----------------------------------------------------------------------------
    b = query::<HooksList, _, _>(b, &state, |st, s, _p, o| async move {
        let view = st.services.hooks.list(&s, &o.call).await?;
        Ok(dto::hooks_view(&view))
    });
    b = mutation::<HooksSetPath, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services
            .hooks
            .set_hooks_path(&s, p.path.as_deref(), &o)
            .await
    });
    b = mutation::<HooksSetEnabled, _, _, _>(b, &state, |st, s, p, o| async move {
        st.services
            .hooks
            .set_enabled(&s, &p.name, p.enabled, &o)
            .await
    });

    // --- signing --------------------------------------------------------------------------
    b = query::<SigningStatus, _, _>(b, &state, |st, s, _p, o| async move {
        let status = st.signing.status(&s, &o.call).await?;
        Ok(dto::signing_status(&status))
    });
    let st = Arc::clone(&state);
    b = b.method::<SigningListGpgKeys, _, _>(move |ctx, _p| {
        let st = Arc::clone(&st);
        async move {
            let keys = st.signing.list_gpg_keys(ctx.options()).await?;
            Ok(SigningListGpgKeysResult {
                keys: keys.iter().map(dto::gpg_key).collect(),
            })
        }
    });
    let st = Arc::clone(&state);
    b = b.method::<SigningGenerateGpgKey, _, _>(move |ctx, p| {
        let st = Arc::clone(&st);
        async move {
            let spec = GpgKeySpec {
                name: p.name,
                email: p.email,
                comment: p.comment,
                algorithm: p.algorithm.unwrap_or_default(),
                expires_in_days: p.expires_in_days,
                passphrase: p.passphrase.map(Secret::new),
            };
            let key = st.signing.generate_gpg_key(&spec, ctx.options()).await?;
            Ok(dto::gpg_key(&key))
        }
    });
    let st = Arc::clone(&state);
    b = b.method::<SigningListSshKeys, _, _>(move |ctx, _p| {
        let st = Arc::clone(&st);
        async move {
            let keys = st.signing.list_ssh_keys(ctx.options()).await?;
            Ok(SigningListSshKeysResult {
                keys: keys.iter().map(dto::ssh_key).collect(),
            })
        }
    });
    let st = Arc::clone(&state);
    b = b.method::<SigningInspectSshKeyFiles, _, _>(move |ctx, p| {
        let st = Arc::clone(&st);
        async move {
            let files = st
                .signing
                .inspect_ssh_key_files(
                    p.private_key.as_deref(),
                    p.public_key.as_deref(),
                    ctx.options(),
                )
                .await?;
            Ok(dto::ssh_key_files(&files))
        }
    });
    b = mutation::<SigningConfigure, _, _, _>(b, &state, |st, s, p, o| async move {
        let cfg = SigningConfig {
            format: p.format,
            key: p.key,
            program: p.program,
            sign_commits: p.sign_commits,
            sign_tags: p.sign_tags,
            scope: p.scope,
            allowed_signers_file: p.allowed_signers_file,
        };
        st.signing.configure(&s, &cfg, &o.call).await
    });
    b = query::<SigningSignersList, _, _>(b, &state, |st, s, _p, o| async move {
        let signers = st.signing.allowed_signers().read(&s, &o.call).await?;
        Ok(SigningSignersListResult {
            signers: signers.iter().map(dto::allowed_signer).collect(),
        })
    });
    b = query::<SigningSignersAdd, _, _>(b, &state, |st, s, p, o| async move {
        let identity = Identity {
            name: p.name,
            email: p.email,
        };
        st.signing
            .allowed_signers()
            .add(&s, &identity, &p.key, &o.call)
            .await
    });
    b = query::<SigningSignersRemove, _, _>(b, &state, |st, s, p, o| async move {
        let identity = Identity {
            name: p.name,
            email: p.email,
        };
        st.signing
            .allowed_signers()
            .remove(&s, &identity, &o.call)
            .await
    });
    b = query::<SigningVerify, _, _>(b, &state, |st, s, p, o| async move {
        let oid = Oid::parse(&p.oid)?;
        let status = st.signing.verify(&s, &oid, &o.call).await?;
        Ok(dto::signature(&status))
    });

    // --- events ---------------------------------------------------------------------------
    let executor = Arc::clone(&state.executor);
    b.event::<OpStarted>()
        .event::<OpOutput>()
        .event::<OpProgress>()
        .event::<OpFinished>()
        .event::<JournalChanged>()
        .on_start(move |sink| bridge_events(&executor.events, sink))
        .build()
}

/// An undo or redo result with the entry as its value (TS `{ ...r, value: journalEntry(..) }`).
fn entry_result(r: CommandResult<JournalEntry>) -> CommandResult<crate::schemas::JournalEntryDto> {
    CommandResult {
        value: dto::journal_entry(&r.value),
        op_id: r.op_id,
        warnings: r.warnings,
        journal_entry_id: r.journal_entry_id,
    }
}

/// Forwards the executor's `op.*` and `journal.changed` events to `sink`, scoped to the
/// repository of the operation (TS `bridgeEvents`). Output and progress carry only the
/// operation id, so the scope is remembered from `op.started`; events of operations it never
/// saw start are dropped, and an operation is forgotten when it finishes. Output text is
/// redacted like every DTO: hooks and git echo whatever they are given, including URLs with
/// credentials. Releasing the guard unsubscribes and clears that state.
pub fn bridge_events(events: &EventBus<OpEvent>, sink: EventSink) -> Release {
    let repo_of: Arc<Mutex<HashMap<String, String>>> = Arc::default();
    let map = Arc::clone(&repo_of);
    let subscription = events.on(move |e| forward(&map, &sink, e));
    Release::new(move || {
        subscription.release();
        lock(&repo_of).clear();
    })
}

fn forward(repo_of: &Mutex<HashMap<String, String>>, sink: &EventSink, e: &OpEvent) {
    match e {
        OpEvent::Started {
            op_id,
            repo_id,
            op_type,
            description,
        } => {
            lock(repo_of).insert(op_id.clone(), repo_id.clone());
            sink.emit::<OpStarted>(
                OpStartedPayload {
                    op_id: op_id.clone(),
                    repo_id: repo_id.clone(),
                    op_type: op_type.clone(),
                    description: dto::message(description),
                },
                EventScope::repo(repo_id.clone()),
            );
        }
        OpEvent::Output {
            op_id,
            stream,
            text,
        } => {
            let Some(repo_id) = lock(repo_of).get(op_id).cloned() else {
                return;
            };
            sink.emit::<OpOutput>(
                OpOutputPayload {
                    op_id: op_id.clone(),
                    stream: *stream,
                    text: dto::redacted_text(text),
                },
                EventScope::repo(repo_id),
            );
        }
        OpEvent::Progress { op_id, progress } => {
            let Some(repo_id) = lock(repo_of).get(op_id).cloned() else {
                return;
            };
            sink.emit::<OpProgress>(
                OpProgressPayload {
                    op_id: op_id.clone(),
                    progress: ProgressDto {
                        phase: progress.phase.to_string(),
                        done: progress.done,
                        total: progress.total,
                        message: progress.message.as_ref().map(dto::message),
                    },
                },
                EventScope::repo(repo_id),
            );
        }
        OpEvent::Finished {
            op_id,
            result,
            error,
            warnings,
        } => {
            let Some(repo_id) = lock(repo_of).remove(op_id) else {
                return;
            };
            sink.emit::<OpFinished>(
                OpFinishedPayload {
                    op_id: op_id.clone(),
                    result: *result,
                    error: error.as_ref().map(gitaverse_api::dto::error),
                    warnings: warnings.iter().map(dto::warning).collect(),
                },
                EventScope::repo(repo_id),
            );
        }
        OpEvent::JournalChanged { repo_id } => {
            sink.emit::<JournalChanged>(
                JournalChangedPayload {
                    repo_id: repo_id.clone(),
                },
                EventScope::repo(repo_id.clone()),
            );
        }
    }
}

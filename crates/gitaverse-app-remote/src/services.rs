//! The remote facades: `RemoteService` (F-079), `FetchService` (F-073, F-082), `PullService`
//! (F-075), `PushService` (F-076–F-078) and `CloneService` (F-072). Mutations of the repository
//! run through the command pipeline (lock, journal, events); the fetch transfer itself runs
//! outside the write lock (see [`FetchService`]). Port of `remote/services.ts`.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_app_commands::{
    CommandExecutor, CommandResult, CommandSpec, RecordedMessage, RunOptions, Warning,
};
use gitaverse_app_session::{RefreshCause, RepositorySession};
use gitaverse_domain::{ChangeArea, HeadKind, Ref, RefName};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    CloneFilter, CloneOptions, CloneResult, FetchOptions, FetchRemotes, LeaseExpect,
    LsRemoteOptions, LsRemoteResult, RefChange, Remote, RemotePort,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::handlers::public_changes;
use crate::network::{
    NetworkCall, NetworkRuntime, ProgressListener, run_network, with_network_options,
};
use crate::support::{
    EngineScope, branch_short_name, full_branch, full_tag, has_control, is_valid_remote_name,
    remote_error,
};
use crate::types::{
    PullMode, PullParams, PullResult, PushForce, PushOutcome, PushParams, PushRefsOutcome,
    RemoteAddParams, RemoteRemoveParams, RemoteRemoveResult, RemoteRenameParams,
    RemoteSetUrlParams, RemoteSetUrlResult, TagSelection,
};

/// Dependencies of the facades (TS `RemoteServiceDeps`).
#[derive(Clone)]
pub struct RemoteServiceDeps {
    /// The command pipeline.
    pub executor: Arc<CommandExecutor>,
    /// The remote engine.
    pub remote: Arc<dyn RemotePort>,
    /// Gate, askpass, proxy and watchdog of network commands.
    pub network: Arc<NetworkRuntime>,
}

impl fmt::Debug for RemoteServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteServiceDeps")
            .field("network", &self.network)
            .finish_non_exhaustive()
    }
}

/// Call options of network facades (TS `NetworkCallOptions extends RunOptions`): the
/// operation id, cancellation and priority, and git's progress.
#[derive(Clone, Default)]
pub struct NetworkCallOptions {
    /// The operation id (events, cancellation by id) and the call options.
    pub run: RunOptions,
    /// Receives git's progress meters and messages (throttle at the API boundary).
    pub on_progress: Option<ProgressListener>,
}

impl fmt::Debug for NetworkCallOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkCallOptions")
            .field("run", &self.run)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

fn not_json(e: &serde_json::Error) -> AppError {
    AppError::internal(format!(
        "a remote command result has an unexpected shape: {e}"
    ))
}

/// Runs a remote command through the pipeline (TS `RemoteFacade.run`; the remote kinds register
/// under their own names, TS deviation 2).
async fn run_command<P: Serialize, R: DeserializeOwned>(
    executor: &CommandExecutor,
    session: &Arc<RepositorySession>,
    command_type: &str,
    params: &P,
    o: &RunOptions,
) -> Result<CommandResult<R>> {
    let params = serde_json::to_value(params).map_err(|e| not_json(&e))?;
    let r = executor
        .run(session, &CommandSpec::new(command_type, params), o)
        .await?;
    // The value was produced by the handler registered for `type` (`remote_handlers`).
    let value = serde_json::from_value(r.value).map_err(|e| not_json(&e))?;
    Ok(CommandResult {
        op_id: r.op_id,
        value,
        warnings: r.warnings,
        journal_entry_id: r.journal_entry_id,
    })
}

fn invalid_remote(name: &str) -> AppError {
    remote_error(
        ErrorCode::InvalidArgument,
        "remote.remote.invalidName",
        "This is not a valid remote name.",
    )
    .with_detail("name", name)
}

// ---------------------------------------------------------------------------------------------
// RemoteService
// ---------------------------------------------------------------------------------------------

/// Input of [`RemoteService::add`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteAddRequest {
    /// The new remote's name.
    pub name: String,
    /// Its URL (no credentials).
    pub url: String,
    /// `--no-tags` (default false).
    pub no_tags: Option<bool>,
}

/// Options of [`RemoteService::ls_remote`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LsRemoteRequest {
    /// `--heads`.
    pub heads: Option<bool>,
    /// `--tags`.
    pub tags: Option<bool>,
    /// Ref patterns.
    pub patterns: Option<Vec<String>>,
}

/// Remotes: list, add, remove, rename, change URLs, list a remote's refs (F-079).
#[derive(Debug, Clone)]
pub struct RemoteService {
    deps: RemoteServiceDeps,
}

impl RemoteService {
    /// The service over `deps`.
    pub fn new(deps: RemoteServiceDeps) -> Self {
        Self { deps }
    }

    /// Remotes in configuration order (URLs redacted).
    ///
    /// # Errors
    ///
    /// The engine's errors.
    pub async fn list(&self, session: &RepositorySession, o: &CallOptions) -> Result<Vec<Remote>> {
        self.deps.remote.list(&session.info, o).await
    }

    /// Adds a remote (undoable).
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`reason: alreadyExists`), `InvalidArgument` for a bad name or a
    /// URL with credentials.
    pub async fn add(
        &self,
        session: &Arc<RepositorySession>,
        req: &RemoteAddRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<Remote>> {
        let p = RemoteAddParams {
            name: req.name.clone(),
            url: req.url.clone(),
            no_tags: req.no_tags.unwrap_or(false),
        };
        run_command(&self.deps.executor, session, "remote.add", &p, o).await
    }

    /// Removes a remote with its remote-tracking refs (undoable: both come back).
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument`, the engine's errors.
    pub async fn remove(
        &self,
        session: &Arc<RepositorySession>,
        name: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<RemoteRemoveResult>> {
        let p = RemoteRemoveParams {
            name: name.to_owned(),
        };
        run_command(&self.deps.executor, session, "remote.remove", &p, o).await
    }

    /// Renames a remote (git moves its refs and upstream settings; undoable).
    ///
    /// # Errors
    ///
    /// `NotFound`, `PreconditionFailed` (`alreadyExists`), `InvalidArgument`.
    pub async fn rename(
        &self,
        session: &Arc<RepositorySession>,
        from: &str,
        to: &str,
        o: &RunOptions,
    ) -> Result<CommandResult<Remote>> {
        let p = RemoteRenameParams {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        run_command(&self.deps.executor, session, "remote.rename", &p, o).await
    }

    /// Changes the fetch URL, or the push URL with `push` (undoable).
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument`, the engine's errors.
    pub async fn set_url(
        &self,
        session: &Arc<RepositorySession>,
        name: &str,
        url: &str,
        push: bool,
        o: &RunOptions,
    ) -> Result<CommandResult<RemoteSetUrlResult>> {
        let p = RemoteSetUrlParams {
            name: name.to_owned(),
            url: url.to_owned(),
            push,
        };
        run_command(&self.deps.executor, session, "remote.setUrl", &p, o).await
    }

    /// The refs a remote advertises (`git ls-remote`), by remote name in `session`, or by URL
    /// (`session` may be `None`). Credential prompts go through the credential flow.
    ///
    /// # Errors
    ///
    /// `AuthFailed`, `Io`, `NotFound`, `GitFailed`, `Timeout`, `Cancelled`.
    pub async fn ls_remote(
        &self,
        session: Option<&RepositorySession>,
        remote_or_url: &str,
        req: &LsRemoteRequest,
        o: &CallOptions,
    ) -> Result<LsRemoteResult> {
        let call = NetworkCall {
            operation: "lsRemote".to_owned(),
            repo_id: session.map(|s| s.id.as_str().to_owned()),
            opts: o.clone(),
            on_progress: None,
        };
        let ls = LsRemoteOptions {
            heads: req.heads.unwrap_or(false),
            tags: req.tags.unwrap_or(false),
            patterns: req.patterns.clone().unwrap_or_default(),
        };
        let remote = &self.deps.remote;
        let info = session.map(|s| &s.info);
        with_network_options(&self.deps.network, &call, |network, opts| async move {
            remote
                .ls_remote(info, remote_or_url, &ls, &network, &opts)
                .await
        })
        .await
    }
}

// ---------------------------------------------------------------------------------------------
// FetchService
// ---------------------------------------------------------------------------------------------

/// Input of [`FetchService::fetch`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FetchRequest {
    /// Remote names, or every remote (default).
    pub remotes: Option<FetchRemotes>,
    /// Delete stale remote-tracking refs (F-082); default: `fetch.prune` / `remote.<n>.prune`.
    pub prune: Option<bool>,
    /// `--prune-tags`.
    pub prune_tags: Option<bool>,
    /// `--tags` / `--no-tags`.
    pub tags: Option<bool>,
    /// `--depth` (at least 1).
    pub depth: Option<u32>,
    /// `--unshallow`.
    pub unshallow: Option<bool>,
}

/// Call options of [`FetchService::fetch`].
#[derive(Clone, Debug)]
pub struct FetchCallOptions {
    /// Operation id, cancellation, priority and progress.
    pub network: NetworkCallOptions,
    /// Journal the ref changes as an undoable `fetch` entry (default true). Auto-fetch passes
    /// false so background fetches do not fill the undo history.
    pub record: bool,
}

impl Default for FetchCallOptions {
    fn default() -> Self {
        Self {
            network: NetworkCallOptions::default(),
            record: true,
        }
    }
}

/// What a fetch did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchOutcome {
    /// The remotes fetched.
    #[serde(with = "crate::types::remotes_serde")]
    pub remotes: FetchRemotes,
    /// Local refs the fetch created, moved or deleted (our own refs excluded).
    pub updates: Vec<RefChange>,
    /// The undo journal entry, when recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
    /// `fetch.notRecorded` when the changes could not be journaled (the fetch still
    /// happened).
    pub warnings: Vec<Warning>,
}

/// What runs a fetch for the auto-fetch scheduler (TS `Pick<FetchService, 'fetch'>`).
pub trait RemoteFetcher: Send + Sync {
    /// Fetches (see [`FetchService::fetch`]).
    ///
    /// # Errors
    ///
    /// See [`FetchService::fetch`].
    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>>;
}

/// Fetches remotes (F-073, F-082).
///
/// The transfer runs outside the repository's write lock, so reads (graph, diffs, status) are
/// never blocked by a slow network: only `git fetch` itself touches the refs, atomically per
/// ref. Fetches of one repository are serialised ([`NetworkGate`](crate::NetworkGate)).
/// Afterwards, the ref changes are journaled as a short `fetch` command (inside the lock) whose
/// undo moves them back.
#[derive(Debug, Clone)]
pub struct FetchService {
    deps: RemoteServiceDeps,
}

async fn refresh_refs(session: &RepositorySession) {
    session
        .refresh
        .force_refresh(&[ChangeArea::Refs], RefreshCause::Command)
        .await;
}

impl FetchService {
    /// The service over `deps`.
    pub fn new(deps: RemoteServiceDeps) -> Self {
        Self { deps }
    }

    /// Fetches.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad remote name or depth, `NotFound` for an unknown remote,
    /// `AuthFailed`, `Timeout` (`networkStalled`), `Cancelled` (git is killed; refs it already
    /// moved stay moved, which a later fetch completes).
    pub async fn fetch(
        &self,
        session: &Arc<RepositorySession>,
        req: &FetchRequest,
        o: &FetchCallOptions,
    ) -> Result<FetchOutcome> {
        let remotes = req.remotes.clone().unwrap_or(FetchRemotes::All);
        if let FetchRemotes::Names(names) = &remotes {
            if names.is_empty() {
                return Err(remote_error(
                    ErrorCode::InvalidArgument,
                    "remote.fetch.noRemotes",
                    "Choose at least one remote.",
                ));
            }
            if let Some(bad) = names.iter().find(|n| !is_valid_remote_name(n)) {
                return Err(invalid_remote(bad));
            }
        }
        if req.depth == Some(0) {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.fetch.invalidDepth",
                "The depth must be a positive integer.",
            ));
        }
        let fetch = FetchOptions {
            remotes: remotes.clone(),
            prune: req.prune.unwrap_or(false),
            prune_tags: req.prune_tags.unwrap_or(false),
            tags: req.tags,
            refspecs: Vec::new(),
            depth: req.depth,
            unshallow: req.unshallow.unwrap_or(false),
        };
        let network = &self.deps.network;
        let call_opts = &o.network.run.call;
        let call = NetworkCall {
            operation: "fetch".to_owned(),
            repo_id: Some(session.id.as_str().to_owned()),
            opts: call_opts.clone(),
            on_progress: o.network.on_progress.clone(),
        };
        let remote = &self.deps.remote;
        let fetched = network
            .gate
            .run(
                session.id.as_str(),
                || {
                    run_network(network, &call, |no, co| {
                        remote.fetch(&session.info, &fetch, no, co)
                    })
                },
                call_opts,
            )
            .await;
        let fetched = match fetched {
            Ok(f) => f,
            Err(e) => {
                // A killed fetch may have moved some refs already; let the read models catch
                // up.
                refresh_refs(session).await;
                return Err(e);
            }
        };
        let updates = public_changes(fetched.updates);
        let outcome = |journal_entry_id, warnings| FetchOutcome {
            remotes: remotes.clone(),
            updates: updates.clone(),
            journal_entry_id,
            warnings,
        };
        if updates.is_empty() {
            return Ok(outcome(None, Vec::new()));
        }
        if !o.record {
            refresh_refs(session).await;
            return Ok(outcome(None, Vec::new()));
        }
        let params = crate::types::FetchRecordParams {
            remotes: remotes.clone(),
            updates: updates.clone(),
        };
        let run = RunOptions {
            op_id: o.network.run.op_id.clone(),
            call: CallOptions {
                priority: call_opts.priority,
                ..CallOptions::default()
            },
        };
        let recorded: Result<CommandResult<serde_json::Value>> =
            run_command(&self.deps.executor, session, "fetch", &params, &run).await;
        match recorded {
            Ok(r) => Ok(outcome(r.journal_entry_id, r.warnings)),
            Err(e) => {
                tracing::warn!(code = e.code().as_str(), "fetch not recorded");
                refresh_refs(session).await;
                Ok(outcome(
                    None,
                    vec![
                        Warning::new(
                            "fetch.notRecorded",
                            RecordedMessage::new(
                                "remote.fetch.notRecorded",
                                "The fetch succeeded but cannot be undone.",
                            ),
                        )
                        .with_detail("reason", e.code().as_str()),
                    ],
                ))
            }
        }
    }
}

impl RemoteFetcher for FetchService {
    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        Box::pin(FetchService::fetch(self, session, req, o))
    }
}

/// The checked-out branch with its ref (`DetachedHead` / unborn otherwise).
async fn current_branch(session: &RepositorySession, o: &CallOptions) -> Result<Ref> {
    let scope = EngineScope::of(&session.info, &session.engine, o.clone());
    let head = scope.head().await?;
    let name = match (&head.kind, &head.ref_name) {
        (HeadKind::Detached, _) | (_, None) => {
            return Err(remote_error(
                ErrorCode::DetachedHead,
                "remote.branch.detached",
                "HEAD is detached; check out a branch first.",
            ));
        }
        (HeadKind::Unborn, Some(_)) => {
            return Err(remote_error(
                ErrorCode::PreconditionFailed,
                "remote.branch.unborn",
                "The branch has no commits yet.",
            )
            .with_detail("reason", "unbornBranch"));
        }
        (HeadKind::Branch, Some(r)) => r.as_str().to_owned(),
    };
    scope.branch(&name).await?.ok_or_else(|| {
        remote_error(
            ErrorCode::NotFound,
            "remote.branch.notFound",
            "The checked-out branch does not exist.",
        )
    })
}

// ---------------------------------------------------------------------------------------------
// PullService
// ---------------------------------------------------------------------------------------------

/// Input of [`PullService::pull`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PullRequest {
    /// Default `auto` (from `branch.<name>.rebase`, `pull.rebase`, `pull.ff`).
    pub mode: Option<PullMode>,
    /// Rebase with autostash (default true).
    pub autostash: Option<bool>,
}

/// Pulls the checked-out branch from its upstream (F-075).
#[derive(Debug, Clone)]
pub struct PullService {
    deps: RemoteServiceDeps,
}

impl PullService {
    /// The service over `deps`.
    pub fn new(deps: RemoteServiceDeps) -> Self {
        Self { deps }
    }

    /// Fetches the upstream's remote and integrates the upstream (undoable).
    ///
    /// # Errors
    ///
    /// `DetachedHead`, `PreconditionFailed` (`reason: noUpstream | unbornBranch`),
    /// `NonFastForward` (`ff-only` and diverged), `WouldOverwrite` (local changes in the way),
    /// `Unsupported` (diverged and no merge/rebase port), network errors of the fetch. A
    /// `conflicts` status leaves a merge or rebase in progress.
    pub async fn pull(
        &self,
        session: &Arc<RepositorySession>,
        req: &PullRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<PullResult>> {
        let b = current_branch(session, &o.call).await?;
        let (Some(upstream), Some(remote)) = (&b.upstream, &b.upstream_remote) else {
            return Err(remote_error(
                ErrorCode::PreconditionFailed,
                "remote.pull.noUpstream",
                "The branch {branch} has no upstream to pull from.",
            )
            .with_detail("reason", "noUpstream")
            .with_detail("branch", branch_short_name(b.name.as_str())));
        };
        let params = PullParams {
            mode: req.mode.unwrap_or_default(),
            autostash: req.autostash.unwrap_or(true),
            branch: b.name.as_str().to_owned(),
            remote: remote.clone(),
            upstream: upstream.as_str().to_owned(),
        };
        run_command(&self.deps.executor, session, "pull", &params, o).await
    }
}

// ---------------------------------------------------------------------------------------------
// PushService
// ---------------------------------------------------------------------------------------------

/// Upstream creation of a push (F-076; TS `setUpstream?: boolean | { remote, branch }`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PushUpstream {
    /// Keep the configured upstream (TS absent or `false`).
    #[default]
    Keep,
    /// The default remote and the same branch name, recorded as upstream (TS `true`).
    Default,
    /// Push there and record it as upstream.
    To {
        /// The remote.
        remote: String,
        /// The remote branch (short or full name).
        branch: String,
    },
}

/// Input of [`PushService::push`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PushRequest {
    /// Branch to push (short or full name); default the checked-out branch.
    pub branch: Option<String>,
    /// `Lease`: force push with `--force-with-lease` (offered after a non-fast-forward).
    pub force: PushForce,
    /// The remote value the user saw (lease); default the remote-tracking ref.
    pub expect: LeaseExpect,
    /// Upstream creation.
    pub set_upstream: PushUpstream,
    /// `--follow-tags`.
    pub follow_tags: bool,
    /// `--no-verify`.
    pub no_verify: bool,
}

/// Input of [`PushService::push_tags`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushTagsRequest {
    /// The remote (default: the default remote).
    pub remote: Option<String>,
    /// Every tag, or names / full refs.
    pub tags: TagSelection,
}

/// Input of [`PushService::delete_remote_refs`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteRemoteRefsRequest {
    /// The remote.
    pub remote: String,
    /// Branches (short or full names).
    pub branches: Vec<String>,
    /// Tags (short or full names).
    pub tags: Vec<String>,
}

fn invalid_branch(branch: &str) -> AppError {
    remote_error(
        ErrorCode::InvalidArgument,
        "remote.push.invalidBranch",
        "This is not a valid branch name.",
    )
    .with_detail("branch", branch)
}

/// Pushes branches and tags and deletes remote refs (F-076–F-078).
#[derive(Debug, Clone)]
pub struct PushService {
    deps: RemoteServiceDeps,
}

impl PushService {
    /// The service over `deps`.
    pub fn new(deps: RemoteServiceDeps) -> Self {
        Self { deps }
    }

    /// Pushes one branch.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`reason: noUpstream`, with `details.suggestedRemote`,
    /// `suggestedBranch` and `remotes` for the upstream prompt), `NonFastForward`
    /// (`details.suggestion: forceWithLease`, `details.expect`), `StaleInfo` (the lease
    /// failed: fetch first), `HookRejected`, `AuthFailed`, network errors.
    pub async fn push(
        &self,
        session: &Arc<RepositorySession>,
        req: &PushRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<PushOutcome>> {
        let params = self.resolve(session, req, &o.call).await?;
        run_command(&self.deps.executor, session, "push", &params, o).await
    }

    /// Pushes tags (every tag, or names / full refs) to `remote` (default: the default
    /// remote).
    ///
    /// # Errors
    ///
    /// `InvalidArgument`, `NotFound` (no default remote), network errors.
    pub async fn push_tags(
        &self,
        session: &Arc<RepositorySession>,
        req: &PushTagsRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<PushRefsOutcome>> {
        let remote = self
            .remote_or_default(session, req.remote.as_deref(), None, &o.call)
            .await?;
        let tags = match &req.tags {
            TagSelection::All => TagSelection::All,
            TagSelection::Refs(tags) => {
                TagSelection::Refs(tags.iter().map(|t| full_tag(t)).collect())
            }
        };
        let params = crate::types::PushTagsParams { remote, tags };
        run_command(&self.deps.executor, session, "push.tags", &params, o).await
    }

    /// Deletes branches/tags on the remote (full ref names, or `branches`/`tags` short names).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (nothing to delete, bad names), network errors.
    pub async fn delete_remote_refs(
        &self,
        session: &Arc<RepositorySession>,
        req: &DeleteRemoteRefsRequest,
        o: &RunOptions,
    ) -> Result<CommandResult<PushRefsOutcome>> {
        let refs: Vec<String> = req
            .branches
            .iter()
            .map(|b| full_branch(b))
            .chain(req.tags.iter().map(|t| full_tag(t)))
            .collect();
        let params = crate::types::PushDeleteParams {
            remote: req.remote.clone(),
            refs,
        };
        run_command(&self.deps.executor, session, "push.delete", &params, o).await
    }

    /// Resolves what [`push`](Self::push) would do (remote, remote branch, lease), without
    /// pushing: the host uses it to pre-fill the upstream prompt.
    ///
    /// # Errors
    ///
    /// See [`push`](Self::push).
    pub async fn resolve(
        &self,
        session: &RepositorySession,
        req: &PushRequest,
        o: &CallOptions,
    ) -> Result<PushParams> {
        let scope = EngineScope::of(&session.info, &session.engine, o.clone());
        let r = match &req.branch {
            None => current_branch(session, o).await?,
            Some(branch) => {
                let full = full_branch(branch);
                if RefName::parse(&full).is_err() {
                    return Err(invalid_branch(branch));
                }
                scope.branch(&full).await?.ok_or_else(|| {
                    remote_error(
                        ErrorCode::NotFound,
                        "remote.push.noBranch",
                        "The branch {branch} does not exist.",
                    )
                    .with_detail("branch", branch.as_str())
                })?
            }
        };
        let short = branch_short_name(r.name.as_str()).to_owned();
        let common = |remote: String, remote_branch: String, set_upstream: bool| PushParams {
            remote,
            branch: r.name.as_str().to_owned(),
            remote_branch,
            force: req.force,
            expect: req.expect.clone(),
            set_upstream,
            follow_tags: req.follow_tags,
            no_verify: req.no_verify,
        };
        if let PushUpstream::To { remote, branch } = &req.set_upstream {
            if !is_valid_remote_name(remote) {
                return Err(invalid_remote(remote));
            }
            let remote_branch = full_branch(branch);
            if RefName::parse(&remote_branch).is_err() {
                return Err(invalid_branch(branch));
            }
            let listed = self.deps.remote.list(&session.info, o).await?;
            if !listed.iter().any(|x| x.name == *remote) {
                return Err(remote_error(
                    ErrorCode::NotFound,
                    "remote.remote.notFound",
                    "There is no remote named {name}.",
                )
                .with_detail("name", remote.as_str()));
            }
            return Ok(common(remote.clone(), remote_branch, true));
        }
        if let (Some(upstream), Some(up_remote)) = (&r.upstream, &r.upstream_remote)
            && up_remote != "."
        {
            let merge = scope.config_value(&format!("branch.{short}.merge")).await?;
            let prefix = format!("refs/remotes/{up_remote}/");
            let remote_branch = match merge {
                Some(m) if m.starts_with("refs/heads/") => m,
                _ => format!(
                    "refs/heads/{}",
                    upstream
                        .as_str()
                        .strip_prefix(&prefix)
                        .unwrap_or(short.as_str())
                ),
            };
            return Ok(common(
                up_remote.clone(),
                remote_branch,
                req.set_upstream == PushUpstream::Default,
            ));
        }
        let fallback = self.remote_or_default(session, None, Some(&short), o).await;
        if req.set_upstream == PushUpstream::Default
            && let Ok(remote) = &fallback
        {
            return Ok(common(remote.clone(), r.name.as_str().to_owned(), true));
        }
        let listed = self.deps.remote.list(&session.info, o).await?;
        if req.set_upstream == PushUpstream::Default
            && let Err(e) = fallback
        {
            return Err(e);
        }
        Err(remote_error(
            ErrorCode::PreconditionFailed,
            "remote.push.noUpstream",
            "The branch {branch} has no upstream. Choose a remote and a branch name to push to.",
        )
        .with_detail("reason", "noUpstream")
        .with_detail("branch", short.as_str())
        .with_detail(
            "suggestedRemote",
            fallback.as_deref().unwrap_or("").to_owned(),
        )
        .with_detail("suggestedBranch", short.as_str())
        .with_detail(
            "remotes",
            listed.into_iter().map(|x| x.name).collect::<Vec<_>>(),
        ))
    }

    /// `remote` when given, else `branch.<b>.pushRemote`, `remote.pushDefault`, the only
    /// remote, or `origin`; `NotFound` when none applies.
    async fn remote_or_default(
        &self,
        session: &RepositorySession,
        remote: Option<&str>,
        branch: Option<&str>,
        o: &CallOptions,
    ) -> Result<String> {
        if let Some(remote) = remote {
            return if is_valid_remote_name(remote) {
                Ok(remote.to_owned())
            } else {
                Err(invalid_remote(remote))
            };
        }
        let scope = EngineScope::of(&session.info, &session.engine, o.clone());
        let listed = self.deps.remote.list(&session.info, o).await?;
        let names: Vec<String> = listed.into_iter().map(|r| r.name).collect();
        let mut candidates: Vec<String> = Vec::new();
        if let Some(b) = branch
            && let Some(push_remote) = scope
                .config_value(&format!("branch.{b}.pushRemote"))
                .await?
        {
            candidates.push(push_remote);
        }
        if let Some(push_default) = scope.config_value("remote.pushDefault").await? {
            candidates.push(push_default);
        }
        if let [only] = names.as_slice() {
            candidates.push(only.clone());
        }
        candidates.push("origin".to_owned());
        if let Some(chosen) = candidates.into_iter().find(|c| names.contains(c)) {
            return Ok(chosen);
        }
        // No remote at all, or several and none is a default: the host must ask.
        Err(remote_error(
            ErrorCode::NotFound,
            "remote.push.noRemote",
            "There is no default remote to push to.",
        )
        .with_detail("remotes", names))
    }
}

// ---------------------------------------------------------------------------------------------
// CloneService
// ---------------------------------------------------------------------------------------------

/// Absolute native path (POSIX `/...`, Windows `C:\...` / `\\server\share`).
fn is_absolute_path(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
        || p.starts_with("\\\\")
}

/// JavaScript `Number.MAX_SAFE_INTEGER` (TS refuses larger byte limits).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The first invalid clone option, or `None`. (TS also refuses non-integer and negative
/// numbers, which the Rust types cannot hold.)
fn invalid_clone_option(opts: &CloneOptions) -> Option<&'static str> {
    if opts.depth == Some(0) {
        return Some("depth");
    }
    if opts.since.is_some_and(|s| s < 0) {
        return Some("since");
    }
    if opts
        .origin
        .as_deref()
        .is_some_and(|o| !is_valid_remote_name(o))
    {
        return Some("origin");
    }
    if opts
        .branch
        .as_deref()
        .is_some_and(|b| b.is_empty() || b.starts_with('-'))
    {
        return Some("branch");
    }
    if let Some(CloneFilter::BlobLimit { blob_limit_bytes }) = opts.filter
        && blob_limit_bytes > MAX_SAFE_INTEGER
    {
        return Some("filter");
    }
    if opts.bare && opts.sparse_paths.as_ref().is_some_and(|p| !p.is_empty()) {
        return Some("sparsePaths");
    }
    None
}

/// Call options of [`CloneService::clone_repository`]: cancellation, priority and progress.
#[derive(Clone, Default)]
pub struct CloneCallOptions {
    /// Cancellation and priority.
    pub call: CallOptions,
    /// Receives git's progress meters and messages.
    pub on_progress: Option<ProgressListener>,
}

impl fmt::Debug for CloneCallOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloneCallOptions")
            .field("call", &self.call)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

/// Dependencies of [`CloneService`].
#[derive(Clone)]
pub struct CloneServiceDeps {
    /// The remote engine.
    pub remote: Arc<dyn RemotePort>,
    /// Gate, askpass, proxy and watchdog of network commands.
    pub network: Arc<NetworkRuntime>,
}

impl fmt::Debug for CloneServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloneServiceDeps")
            .field("network", &self.network)
            .finish_non_exhaustive()
    }
}

/// Clones repositories (F-072): shallow, since a date, single branch, blobless, sparse.
#[derive(Debug, Clone)]
pub struct CloneService {
    deps: CloneServiceDeps,
}

impl CloneService {
    /// The service over `deps`.
    pub fn new(deps: CloneServiceDeps) -> Self {
        Self { deps }
    }

    /// Clones `url` into `dest` (absolute; missing or an empty directory). A failed or
    /// cancelled clone removes what it created. TS `clone` (`clone` is `Clone::clone` here).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (relative destination, bad URL or options), `PreconditionFailed`
    /// (destination not empty), `AuthFailed`, network errors, `Cancelled`.
    pub async fn clone_repository(
        &self,
        url: &str,
        dest: &str,
        opts: &CloneOptions,
        o: &CloneCallOptions,
    ) -> Result<CloneResult> {
        if url.is_empty() || url.starts_with('-') || has_control(url) {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.clone.invalidUrl",
                "This is not a valid repository URL.",
            ));
        }
        if !is_absolute_path(dest) || has_control(dest) {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.clone.relativeDestination",
                "The destination must be an absolute path.",
            )
            .with_detail("path", dest));
        }
        if let Some(option) = invalid_clone_option(opts) {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.clone.invalidOptions",
                "The clone options are invalid.",
            )
            .with_detail("option", option));
        }
        let network = &self.deps.network;
        let call = NetworkCall {
            operation: "clone".to_owned(),
            repo_id: None,
            opts: o.call.clone(),
            on_progress: o.on_progress.clone(),
        };
        let remote = &self.deps.remote;
        network
            .gate
            .run(
                &format!("clone:{dest}"),
                || {
                    run_network(network, &call, |no, co| {
                        remote.clone_repository(url, Path::new(dest), opts, no, co)
                    })
                },
                &o.call,
            )
            .await
    }
}

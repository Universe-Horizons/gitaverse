//! The remote method group (Registry of methods over Facade services; port of `methods.ts`):
//! `remote.*`, `fetch.*`, `autoFetch.*`, `pull.*`, `push.*`, `clone.*`, `credential.*`,
//! `proxy.*` and `lfs.*`, and the events `network.progress`, `credential.requested`,
//! `credential.resolved` and `autoFetch.started/finished/failed`.
//!
//! Handlers only resolve the repository session, convert wire values to service requests and
//! map the results to DTOs; every mutation runs through the command pipeline (locking,
//! snapshots, journal and refresh are the pipeline's). The operation id of a request is its
//! correlation id, so a client can cancel it before `op.started` arrives. Network progress of
//! `fetch.run` and `clone.run` is throttled into `network.progress` events; the progress of
//! `pull.run` and `push.run` is the pipeline's `op.progress`.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_api::{
    EventScope, EventSink, IssueCode, MethodGroup, NoParams, RepoIdParams, RequestContext,
    invalid_params,
};
use gitaverse_application::{
    AutoFetchConfig, AutoFetchEvent, AutoFetchStatus, CloneCallOptions, CommandResult,
    CommitRequest, CompositeResult, ConfigChange, CredentialFlowEvent, CredentialRequestFlow,
    CredentialResponse, DeleteRemoteRefsRequest, FetchCallOptions, FetchOutcome, FetchRequest,
    GitProxyChange, GitProxyConfig, LsRemoteRequest, NetworkCallOptions, ProgressListener,
    PullRequest, PullResult, PushOutcome, PushParams, PushRefsOutcome, PushRequest,
    PushTagsRequest, PushUpstream, RemoteAddRequest, RemoteRemoveResult, RemoteServices,
    RemoteSetUrlResult, RepositoryRegistry, RepositorySession, RunOptions, TagSelection,
};
use gitaverse_domain::{Identity, Oid, RepoId};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Message, Release, Result, Secret,
    SecretRegistry,
};
use gitaverse_ports::{
    ClockPort, CloneFilter, CloneOptions, CloneResult, ConfigScope, FetchRemotes, LeaseExpect,
    LfsStatus, LsRemoteResult, ProgressEvent, ProxySettings, Remote,
};

use crate::dto::{self, ProgressBase};
use crate::events::{
    AutoFetchFailed, AutoFetchFinished, AutoFetchStarted, CredentialRequested, CredentialResolved,
    NetworkProgress,
};
use crate::methods::{
    AutoFetchConfigure, AutoFetchPause, AutoFetchResume, AutoFetchStatus as AutoFetchStatusMethod,
    CloneRun, CredentialForgetAll, CredentialForgetSession, CredentialPending,
    CredentialRemembered, CredentialRespond, FetchRun, LfsStatus as LfsStatusMethod, LfsTrack,
    LfsUntrack, ProxyGet, ProxyReadConfig, ProxySet, ProxyWriteConfig, PullRun, PushCommitAndPush,
    PushDeleteRefs, PushPreview, PushRun, PushTags, RemoteAdd, RemoteList, RemoteRefs,
    RemoteRemove, RemoteRename, RemoteSetUrl,
};
use crate::params::{
    AutoFetchConfigureParams, AutoFetchPauseParams, AutoFetchResumeParams, CloneFilterParam,
    CloneRunParams, CredentialAnswerParam, CredentialForgetSessionParams, CredentialRespondParams,
    FetchRunParams, LfsPatternsParams, NamesOrAll, ProxyConfigScope, ProxySetParams,
    ProxyWriteConfigParams, PullRunParams, PushCommitAndPushParams, PushDeleteRefsParams,
    PushOptionsParam, PushRunParams, PushTagsParams, RemoteAddParams, RemoteRefsParams,
    RemoteRemoveParams, RemoteRenameParams, RemoteSetUrlParams, SetUpstreamParam,
};
use crate::progress::{ProgressThrottle, ProgressThrottleDeps};
use crate::schemas::{
    AutoFetchFailedPayload, AutoFetchFinishedPayload, AutoFetchPausesResult,
    AutoFetchStartedPayload, AutoFetchStatusResult, CloneRunResult, CommandResultDto,
    CommitAndPushDto, CredentialPendingResult, CredentialRememberedResult,
    CredentialResolvedPayload, FetchValueDto, GitProxyConfigDto, LfsStatusDto, LfsTrackResult,
    LfsUntrackResult, ProxyGetResult, ProxySettingsDto, PullValueDto, PushPlanDto,
    PushRefsValueDto, PushValueDto, RemoteDto, RemoteListResult, RemoteRefsResult,
    RemoteRemoveResultDto, RemoteSetUrlResultDto,
};

/// Names of the group's methods, in TS order (TS `remoteMethodNames`).
pub const REMOTE_METHOD_NAMES: &[&str] = &[
    "remote.list",
    "remote.add",
    "remote.remove",
    "remote.rename",
    "remote.setUrl",
    "remote.refs",
    "fetch.run",
    "autoFetch.configure",
    "autoFetch.status",
    "autoFetch.pause",
    "autoFetch.resume",
    "pull.run",
    "push.run",
    "push.preview",
    "push.tags",
    "push.deleteRefs",
    "push.commitAndPush",
    "clone.run",
    "credential.respond",
    "credential.pending",
    "credential.remembered",
    "credential.forgetSession",
    "credential.forgetAll",
    "proxy.get",
    "proxy.set",
    "proxy.readConfig",
    "proxy.writeConfig",
    "lfs.status",
    "lfs.track",
    "lfs.untrack",
];

/// Names of the group's events, in TS order (TS `remoteEventNames`).
pub const REMOTE_EVENT_NAMES: &[&str] = &[
    "network.progress",
    "credential.requested",
    "credential.resolved",
    "autoFetch.started",
    "autoFetch.finished",
    "autoFetch.failed",
];

/// The dedicated method that runs each remote command kind (TS `remoteCommandKindMethods`),
/// in the order of `REMOTE_COMMAND_KINDS`.
pub const REMOTE_COMMAND_KIND_METHODS: [(&str, &str); 9] = [
    ("remote.add", "remote.add"),
    ("remote.remove", "remote.remove"),
    ("remote.rename", "remote.rename"),
    ("remote.setUrl", "remote.setUrl"),
    ("fetch", "fetch.run"),
    ("pull", "pull.run"),
    ("push", "push.run"),
    ("push.tags", "push.tags"),
    ("push.delete", "push.deleteRefs"),
];

// --- collaborators ---------------------------------------------------------------------------

/// The part of [`RemoteServices`] the group uses (TS `RemoteApiServices`, a `Pick` of each
/// facade), so tests can supply small fakes. Implemented by `RemoteServices`.
pub trait RemoteApiServices: Send + Sync {
    /// `remotes.list`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn remotes_list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>>;
    /// `remotes.add`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn remotes_add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>>;
    /// `remotes.remove`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn remotes_remove<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<RemoteRemoveResult>>>;
    /// `remotes.rename`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn remotes_rename<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        from: &'a str,
        to: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>>;
    /// `remotes.setUrl`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn remotes_set_url<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        url: &'a str,
        push: bool,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<RemoteSetUrlResult>>>;
    /// `remotes.lsRemote` (`session` is `None` for a URL or path).
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn remotes_ls_remote<'a>(
        &'a self,
        session: Option<&'a Arc<RepositorySession>>,
        remote: &'a str,
        req: &'a LsRemoteRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>>;
    /// `fetch.fetch`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>>;
    /// `pull.pull`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn pull<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PullRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PullResult>>>;
    /// `push.push`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn push<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushOutcome>>>;
    /// `push.pushTags`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn push_tags<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushTagsRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushRefsOutcome>>>;
    /// `push.deleteRemoteRefs`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn push_delete_remote_refs<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a DeleteRemoteRefsRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushRefsOutcome>>>;
    /// `push.resolve` (what a push would do).
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn push_resolve<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PushParams>>;
    /// `clone.clone`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn clone_repository<'a>(
        &'a self,
        url: &'a str,
        dest: &'a str,
        opts: &'a CloneOptions,
        o: &'a CloneCallOptions,
    ) -> BoxFuture<'a, Result<CloneResult>>;
    /// The credential request flow (`respond`, `pending`, `remembered`, `forgetSession`,
    /// `forgetAll`, `events`).
    fn credentials(&self) -> &CredentialRequestFlow;
    /// `proxy.current`.
    fn proxy_current(&self) -> Option<ProxySettings>;
    /// `proxy.configure`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (nothing changes).
    fn proxy_configure(&self, settings: Option<&ProxySettings>) -> Result<()>;
    /// `proxy.read`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn proxy_read<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitProxyConfig>>;
    /// `proxy.write`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn proxy_write<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        change: &'a GitProxyChange,
        scope: ConfigScope,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
    /// `lfs.status`.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn lfs_status<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>>;
    /// `lfs.track`: the patterns added.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn lfs_track<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        patterns: &'a [String],
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>>;
    /// `lfs.untrack`: the patterns removed.
    ///
    /// # Errors
    ///
    /// The service's errors.
    fn lfs_untrack<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        patterns: &'a [String],
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>>;
    /// `autoFetch.configure`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an interval outside 0..=60 minutes.
    fn auto_fetch_configure(
        &self,
        session: &Arc<RepositorySession>,
        config: &AutoFetchConfig,
    ) -> Result<()>;
    /// `autoFetch.pause`.
    fn auto_fetch_pause(&self, reason: &str);
    /// `autoFetch.resume` (every pause with `None`).
    fn auto_fetch_resume(&self, reason: Option<&str>);
    /// `autoFetch.status`.
    fn auto_fetch_status(&self, session: &Arc<RepositorySession>) -> Option<AutoFetchStatus>;
    /// `autoFetch.pauses`: active pause reasons, sorted.
    fn auto_fetch_pauses(&self) -> Vec<String>;
    /// `autoFetch.events`.
    fn auto_fetch_events(&self) -> &EventBus<AutoFetchEvent>;
    /// `commitAndPush`.
    ///
    /// # Errors
    ///
    /// The commit's error.
    fn commit_and_push<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        commit: &'a CommitRequest,
        push: &'a PushRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CompositeResult>>;
}

impl RemoteApiServices for RemoteServices {
    fn remotes_list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        Box::pin(self.remotes.list(session, o))
    }

    fn remotes_add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        Box::pin(self.remotes.add(session, req, o))
    }

    fn remotes_remove<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<RemoteRemoveResult>>> {
        Box::pin(self.remotes.remove(session, name, o))
    }

    fn remotes_rename<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        from: &'a str,
        to: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        Box::pin(self.remotes.rename(session, from, to, o))
    }

    fn remotes_set_url<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        url: &'a str,
        push: bool,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<RemoteSetUrlResult>>> {
        Box::pin(self.remotes.set_url(session, name, url, push, o))
    }

    fn remotes_ls_remote<'a>(
        &'a self,
        session: Option<&'a Arc<RepositorySession>>,
        remote: &'a str,
        req: &'a LsRemoteRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>> {
        Box::pin(
            self.remotes
                .ls_remote(session.map(|s| &**s), remote, req, o),
        )
    }

    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        Box::pin(self.fetch.fetch(session, req, o))
    }

    fn pull<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PullRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PullResult>>> {
        Box::pin(self.pull.pull(session, req, o))
    }

    fn push<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushOutcome>>> {
        Box::pin(self.push.push(session, req, o))
    }

    fn push_tags<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushTagsRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushRefsOutcome>>> {
        Box::pin(self.push.push_tags(session, req, o))
    }

    fn push_delete_remote_refs<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a DeleteRemoteRefsRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PushRefsOutcome>>> {
        Box::pin(self.push.delete_remote_refs(session, req, o))
    }

    fn push_resolve<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PushRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PushParams>> {
        Box::pin(self.push.resolve(session, req, o))
    }

    fn clone_repository<'a>(
        &'a self,
        url: &'a str,
        dest: &'a str,
        opts: &'a CloneOptions,
        o: &'a CloneCallOptions,
    ) -> BoxFuture<'a, Result<CloneResult>> {
        Box::pin(self.clone.clone_repository(url, dest, opts, o))
    }

    fn credentials(&self) -> &CredentialRequestFlow {
        &self.credentials
    }

    fn proxy_current(&self) -> Option<ProxySettings> {
        self.proxy.current()
    }

    fn proxy_configure(&self, settings: Option<&ProxySettings>) -> Result<()> {
        self.proxy.configure(settings)
    }

    fn proxy_read<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitProxyConfig>> {
        Box::pin(self.proxy.read(session, o))
    }

    fn proxy_write<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        change: &'a GitProxyChange,
        scope: ConfigScope,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.proxy.write(session, change, scope, o))
    }

    fn lfs_status<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>> {
        Box::pin(self.lfs.status(session, o))
    }

    fn lfs_track<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        patterns: &'a [String],
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.lfs.track(session, patterns, o))
    }

    fn lfs_untrack<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        patterns: &'a [String],
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(self.lfs.untrack(session, patterns, o))
    }

    fn auto_fetch_configure(
        &self,
        session: &Arc<RepositorySession>,
        config: &AutoFetchConfig,
    ) -> Result<()> {
        self.auto_fetch.configure(session, config)
    }

    fn auto_fetch_pause(&self, reason: &str) {
        self.auto_fetch.pause(reason);
    }

    fn auto_fetch_resume(&self, reason: Option<&str>) {
        self.auto_fetch.resume(reason);
    }

    fn auto_fetch_status(&self, session: &Arc<RepositorySession>) -> Option<AutoFetchStatus> {
        self.auto_fetch.status(&session.id)
    }

    fn auto_fetch_pauses(&self) -> Vec<String> {
        self.auto_fetch.pauses()
    }

    fn auto_fetch_events(&self) -> &EventBus<AutoFetchEvent> {
        &self.auto_fetch.events
    }

    fn commit_and_push<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        commit: &'a CommitRequest,
        push: &'a PushRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CompositeResult>> {
        Box::pin(RemoteServices::commit_and_push(
            self, session, commit, push, o,
        ))
    }
}

/// Where repository ids resolve to sessions (TS `Pick<RepositoryRegistry, 'get'>`).
pub trait RemoteSessions: Send + Sync {
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
}

impl RemoteSessions for RepositoryRegistry {
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        RepositoryRegistry::get(self, id)
    }
}

/// Collaborators of [`remote_methods`] (TS `RemoteDeps`).
#[derive(Clone)]
pub struct RemoteDeps {
    /// `create_remote_services(...)` of the host.
    pub services: Arc<dyn RemoteApiServices>,
    /// Where repository ids resolve to sessions (the host's `RepositoryRegistry`).
    pub sessions: Arc<dyn RemoteSessions>,
    /// Times progress throttling.
    pub clock: Arc<dyn ClockPort>,
}

impl fmt::Debug for RemoteDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteDeps").finish_non_exhaustive()
    }
}

// --- helpers ---------------------------------------------------------------------------------

fn repo_not_open(repo_id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("error.api.repoNotOpen", "Repository {repoId} is not open.")
            .with_param("repoId", repo_id),
    )
}

/// Whether `s` can only be a URL or an absolute path, never a remote name (`ls-remote` without
/// a repository; TS `isUrlLike`).
pub fn is_url_like(s: &str) -> bool {
    let b = s.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    s.contains("://") || drive || s.starts_with('/') || s.starts_with("\\\\") || scp_like(s)
}

/// `/^[^/\\:]+@[^/\\:]+:/`: `user@host:path`.
fn scp_like(s: &str) -> bool {
    let Some(stop) = s.find(['/', '\\', ':']) else {
        return false;
    };
    if s.as_bytes().get(stop) != Some(&b':') {
        return false;
    }
    let head = s.get(..stop).unwrap_or("");
    // An `@` with at least one character on each side (both runs exclude `/`, `\` and `:`).
    head.char_indices()
        .any(|(i, c)| c == '@' && i > 0 && i + 1 < head.len())
}

struct Shared {
    services: Arc<dyn RemoteApiServices>,
    sessions: Arc<dyn RemoteSessions>,
    clock: Arc<dyn ClockPort>,
}

impl Shared {
    fn session_of(&self, repo_id: &str) -> Result<Arc<RepositorySession>> {
        let id = RepoId::parse(repo_id)?;
        self.sessions.get(&id).ok_or_else(|| repo_not_open(repo_id))
    }

    /// Creates the throttled progress forwarder of one network operation; dropping the guard
    /// flushes and closes it (TS `finally { progress.close() }`).
    fn progress_of(
        &self,
        ctx: &RequestContext,
        operation: &str,
        repo_id: Option<String>,
    ) -> (ProgressGuard, ProgressListener) {
        let base = ProgressBase {
            op_id: ctx.correlation_id().to_owned(),
            operation: operation.to_owned(),
            repo_id,
        };
        let sink = ctx.sink().clone();
        let throttle = ProgressThrottle::new(ProgressThrottleDeps {
            clock: Arc::clone(&self.clock),
            interval: ctx.limits().progress_throttle,
            emit: Arc::new(move |e: &ProgressEvent| {
                let scope = base
                    .repo_id
                    .as_ref()
                    .map_or_else(EventScope::all, EventScope::repo);
                sink.emit::<NetworkProgress>(dto::progress_event(&base, e), scope);
            }),
        });
        let push = throttle.clone();
        (
            ProgressGuard(throttle),
            Arc::new(move |e: &ProgressEvent| push.push(e)),
        )
    }
}

/// Closes a [`ProgressThrottle`] when the request ends, also when its future is dropped.
struct ProgressGuard(ProgressThrottle);

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn run_options(ctx: &RequestContext) -> RunOptions {
    RunOptions {
        op_id: Some(ctx.correlation_id().to_owned()),
        call: ctx.options().clone(),
    }
}

fn scope_of(repo_id: Option<&String>) -> EventScope {
    repo_id.map_or_else(EventScope::all, EventScope::repo)
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The service request of the push options. An `expect` that is not an object id is refused
/// like a parameter (TS lets the push command's own schema refuse it).
fn push_request(o: &PushOptionsParam, method: &str, path: &str) -> Result<PushRequest> {
    let expect = match &o.expect {
        None => LeaseExpect::TrackingRef,
        Some(None) => LeaseExpect::Absent,
        Some(Some(e)) => match Oid::parse(e) {
            Ok(oid) => LeaseExpect::Oid(oid),
            Err(_) => {
                return Err(invalid_params(
                    method,
                    &[gitaverse_api::Issue {
                        path: path.to_owned(),
                        code: IssueCode::Custom,
                        message: "invalid object id".to_owned(),
                    }],
                ));
            }
        },
    };
    Ok(PushRequest {
        branch: o.branch.clone(),
        force: o.force.unwrap_or_default(),
        expect,
        set_upstream: match &o.set_upstream {
            None | Some(SetUpstreamParam::Flag(false)) => PushUpstream::Keep,
            Some(SetUpstreamParam::Flag(true)) => PushUpstream::Default,
            Some(SetUpstreamParam::To(t)) => PushUpstream::To {
                remote: t.remote.clone(),
                branch: t.branch.clone(),
            },
        },
        follow_tags: o.follow_tags.unwrap_or(false),
        no_verify: o.no_verify.unwrap_or(false),
    })
}

fn config_change(v: Option<&Option<String>>) -> ConfigChange {
    match v {
        None => ConfigChange::Keep,
        Some(None) => ConfigChange::Unset,
        Some(Some(s)) => ConfigChange::Set(s.clone()),
    }
}

fn proxy_settings_of(s: &ProxySettingsDto) -> ProxySettings {
    ProxySettings {
        url: s.url.clone(),
        no_proxy: s.no_proxy.clone(),
        ca_info: s.ca_info.as_ref().map(PathBuf::from),
    }
}

fn clone_options(p: &CloneRunParams) -> CloneOptions {
    CloneOptions {
        depth: p.depth,
        since: p.since,
        single_branch: p.single_branch.unwrap_or(false),
        branch: p.branch.clone(),
        filter: p.filter.map(|f| match f {
            CloneFilterParam::BlobNone => CloneFilter::BlobNone,
            CloneFilterParam::TreeZero => CloneFilter::TreeZero,
            CloneFilterParam::BlobLimit(n) => CloneFilter::BlobLimit {
                blob_limit_bytes: n,
            },
        }),
        sparse_paths: p.sparse_paths.clone(),
        recurse_submodules: p.recurse_submodules.unwrap_or(false),
        bare: p.bare.unwrap_or(false),
        no_checkout: p.no_checkout.unwrap_or(false),
        origin: p.origin.clone(),
        no_tags: p.no_tags.unwrap_or(false),
        lfs_skip_smudge: p.lfs_skip_smudge.unwrap_or(false),
    }
}

/// Binds a handler written as `async fn(Arc<Shared>, RequestContext, P)` to the group's
/// collaborators.
fn bind<P, Fut, F>(
    d: &Arc<Shared>,
    f: F,
) -> impl Fn(RequestContext, P) -> Fut + Send + Sync + 'static
where
    F: Fn(Arc<Shared>, RequestContext, P) -> Fut + Send + Sync + 'static,
    Fut: Future + Send + 'static,
{
    let d = Arc::clone(d);
    move |ctx, p| f(Arc::clone(&d), ctx, p)
}

// --- handlers --------------------------------------------------------------------------------

async fn remote_list(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RepoIdParams,
) -> Result<RemoteListResult> {
    let s = d.session_of(&p.repo_id)?;
    let remotes = d.services.remotes_list(&s, ctx.options()).await?;
    Ok(RemoteListResult {
        remotes: remotes.iter().map(dto::remote).collect(),
    })
}

async fn remote_add(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RemoteAddParams,
) -> Result<CommandResultDto<RemoteDto>> {
    let s = d.session_of(&p.repo_id)?;
    let req = RemoteAddRequest {
        name: p.name,
        url: p.url,
        no_tags: p.no_tags,
    };
    let r = d.services.remotes_add(&s, &req, &run_options(&ctx)).await?;
    Ok(dto::command_result(&r, dto::remote))
}

async fn remote_remove(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RemoteRemoveParams,
) -> Result<CommandResultDto<RemoteRemoveResultDto>> {
    let s = d.session_of(&p.repo_id)?;
    let r = d
        .services
        .remotes_remove(&s, &p.name, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::remote_remove_result))
}

async fn remote_rename(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RemoteRenameParams,
) -> Result<CommandResultDto<RemoteDto>> {
    let s = d.session_of(&p.repo_id)?;
    let r = d
        .services
        .remotes_rename(&s, &p.from, &p.to, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::remote))
}

async fn remote_set_url(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RemoteSetUrlParams,
) -> Result<CommandResultDto<RemoteSetUrlResultDto>> {
    let s = d.session_of(&p.repo_id)?;
    let r = d
        .services
        .remotes_set_url(
            &s,
            &p.name,
            &p.url,
            p.push.unwrap_or(false),
            &run_options(&ctx),
        )
        .await?;
    Ok(dto::command_result(&r, dto::set_url_result))
}

async fn remote_refs(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RemoteRefsParams,
) -> Result<RemoteRefsResult> {
    let session = match &p.repo_id {
        Some(id) => Some(d.session_of(id)?),
        None if !is_url_like(&p.remote) => {
            // Without a repository a bare name would be a path relative to the core's working
            // directory; only URLs and absolute paths are meaningful.
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "error.api.remoteNeedsRepository",
                    "A remote name needs a repository; pass a URL or an absolute path.",
                ),
            ));
        }
        None => None,
    };
    let req = LsRemoteRequest {
        heads: p.heads,
        tags: p.tags,
        patterns: p.patterns,
    };
    let r = d
        .services
        .remotes_ls_remote(session.as_ref(), &p.remote, &req, ctx.options())
        .await?;
    Ok(RemoteRefsResult {
        refs: r.refs.iter().map(dto::remote_ref).collect(),
        head: r.head,
    })
}

async fn fetch_run(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: FetchRunParams,
) -> Result<CommandResultDto<FetchValueDto>> {
    let session = d.session_of(&p.repo_id)?;
    let (_progress, on_progress) =
        d.progress_of(&ctx, "fetch", Some(session.id.as_str().to_owned()));
    let req = FetchRequest {
        remotes: p.remotes.map(|r| match r {
            NamesOrAll::All => FetchRemotes::All,
            NamesOrAll::Names(names) => FetchRemotes::Names(names),
        }),
        prune: p.prune,
        prune_tags: p.prune_tags,
        tags: p.tags,
        depth: p.depth,
        unshallow: p.unshallow,
    };
    let options = FetchCallOptions {
        network: NetworkCallOptions {
            run: run_options(&ctx),
            on_progress: Some(on_progress),
        },
        record: p.record.unwrap_or(true),
    };
    let r = d.services.fetch(&session, &req, &options).await?;
    Ok(CommandResultDto {
        op_id: ctx.correlation_id().to_owned(),
        value: dto::fetch_value(&r),
        warnings: r.warnings.iter().map(dto::warning).collect(),
        journal_entry_id: r.journal_entry_id,
    })
}

async fn auto_fetch_configure(
    d: Arc<Shared>,
    _ctx: RequestContext,
    p: AutoFetchConfigureParams,
) -> Result<()> {
    let s = d.session_of(&p.repo_id)?;
    d.services.auto_fetch_configure(
        &s,
        &AutoFetchConfig {
            interval_min: p.interval_min,
            immediate: p.immediate.unwrap_or(false),
        },
    )
}

async fn auto_fetch_status(
    d: Arc<Shared>,
    _ctx: RequestContext,
    p: RepoIdParams,
) -> Result<AutoFetchStatusResult> {
    let s = d.session_of(&p.repo_id)?;
    let status = d.services.auto_fetch_status(&s);
    let pauses = d.services.auto_fetch_pauses();
    Ok(match status {
        None => AutoFetchStatusResult {
            configured: false,
            interval_min: None,
            running: None,
            due: None,
            failures: None,
            next_at: None,
            pauses,
        },
        Some(st) => AutoFetchStatusResult {
            configured: true,
            interval_min: Some(st.interval_min),
            running: Some(st.running),
            due: Some(st.due),
            failures: Some(st.failures),
            next_at: Some(st.next_at.map(millis)),
            pauses,
        },
    })
}

async fn auto_fetch_pause(
    d: Arc<Shared>,
    _ctx: RequestContext,
    p: AutoFetchPauseParams,
) -> Result<AutoFetchPausesResult> {
    d.services.auto_fetch_pause(&p.reason);
    Ok(AutoFetchPausesResult {
        pauses: d.services.auto_fetch_pauses(),
    })
}

async fn auto_fetch_resume(
    d: Arc<Shared>,
    _ctx: RequestContext,
    p: AutoFetchResumeParams,
) -> Result<AutoFetchPausesResult> {
    d.services.auto_fetch_resume(p.reason.as_deref());
    Ok(AutoFetchPausesResult {
        pauses: d.services.auto_fetch_pauses(),
    })
}

async fn pull_run(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: PullRunParams,
) -> Result<CommandResultDto<PullValueDto>> {
    let s = d.session_of(&p.repo_id)?;
    let req = PullRequest {
        mode: p.mode,
        autostash: p.autostash,
    };
    let r = d.services.pull(&s, &req, &run_options(&ctx)).await?;
    Ok(dto::command_result(&r, dto::pull_value))
}

async fn push_run(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: PushRunParams,
) -> Result<CommandResultDto<PushValueDto>> {
    let s = d.session_of(&p.repo_id)?;
    let req = push_request(&p.options(), "push.run", "expect")?;
    let r = d.services.push(&s, &req, &run_options(&ctx)).await?;
    Ok(dto::command_result(&r, dto::push_value))
}

async fn push_preview(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: PushRunParams,
) -> Result<PushPlanDto> {
    let s = d.session_of(&p.repo_id)?;
    let req = push_request(&p.options(), "push.preview", "expect")?;
    let plan = d.services.push_resolve(&s, &req, ctx.options()).await?;
    Ok(dto::push_plan(&plan))
}

async fn push_tags(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: PushTagsParams,
) -> Result<CommandResultDto<PushRefsValueDto>> {
    let s = d.session_of(&p.repo_id)?;
    let req = PushTagsRequest {
        remote: p.remote,
        tags: match p.tags {
            NamesOrAll::All => TagSelection::All,
            NamesOrAll::Names(tags) => TagSelection::Refs(tags),
        },
    };
    let r = d.services.push_tags(&s, &req, &run_options(&ctx)).await?;
    Ok(dto::command_result(&r, dto::push_refs_value))
}

async fn push_delete_refs(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: PushDeleteRefsParams,
) -> Result<CommandResultDto<PushRefsValueDto>> {
    let s = d.session_of(&p.repo_id)?;
    let branches = p.branches.unwrap_or_default();
    let tags = p.tags.unwrap_or_default();
    if branches.is_empty() && tags.is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new("error.api.noRefs", "Choose at least one branch or tag."),
        ));
    }
    let req = DeleteRemoteRefsRequest {
        remote: p.remote,
        branches,
        tags,
    };
    let r = d
        .services
        .push_delete_remote_refs(&s, &req, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::push_refs_value))
}

async fn push_commit_and_push(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: PushCommitAndPushParams,
) -> Result<CommitAndPushDto> {
    let session = d.session_of(&p.repo_id)?;
    let commit_param = p.commit;
    let commit = CommitRequest {
        message: commit_param.message,
        amend: commit_param.amend,
        no_verify: commit_param.no_verify,
        sign: commit_param.sign,
        co_authors: commit_param
            .co_authors
            .unwrap_or_default()
            .into_iter()
            .map(|a| Identity::new(a.name, a.email))
            .collect(),
        allow_empty: commit_param.allow_empty,
    };
    let push = match &p.push {
        None => PushRequest::default(),
        Some(options) => push_request(options, "push.commitAndPush", "push.expect")?,
    };
    let r = d
        .services
        .commit_and_push(&session, &commit, &push, &run_options(&ctx))
        .await?;
    Ok(dto::commit_and_push_value(&r))
}

async fn clone_run(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: CloneRunParams,
) -> Result<CloneRunResult> {
    let (_progress, on_progress) = d.progress_of(&ctx, "clone", None);
    let opts = clone_options(&p);
    let o = CloneCallOptions {
        call: ctx.options().clone(),
        on_progress: Some(on_progress),
    };
    let r = d
        .services
        .clone_repository(&p.url, &p.dest, &opts, &o)
        .await?;
    Ok(CloneRunResult {
        path: r.path.to_string(),
        kinds: r.kinds,
    })
}

async fn credential_respond(
    d: Arc<Shared>,
    _ctx: RequestContext,
    p: CredentialRespondParams,
) -> Result<()> {
    let mut password: Option<String> = None;
    let response = match p.answer {
        CredentialAnswerParam::Decline => None,
        CredentialAnswerParam::HostKey { accept } => Some(CredentialResponse::HostKey { accept }),
        CredentialAnswerParam::Credentials {
            username,
            password: pw,
            remember,
        } => {
            password.clone_from(&pw);
            Some(CredentialResponse::Credentials {
                username,
                // The wire carries the password as text; from here on it is a `Secret`. It is
                // registered for redaction (below) only once the flow accepted the answer, so
                // rejected junk never masks text in later logs.
                password: pw.map(Secret::unregistered),
                remember: remember.unwrap_or_default(),
            })
        }
    };
    d.services.credentials().respond(&p.request_id, response)?;
    if let Some(pw) = password {
        SecretRegistry::global().register(&pw);
    }
    Ok(())
}

async fn credential_pending(
    d: Arc<Shared>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<CredentialPendingResult> {
    Ok(CredentialPendingResult {
        requests: d
            .services
            .credentials()
            .pending()
            .iter()
            .map(dto::credential_request)
            .collect(),
    })
}

async fn credential_remembered(
    d: Arc<Shared>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<CredentialRememberedResult> {
    Ok(CredentialRememberedResult {
        keys: d.services.credentials().remembered(),
    })
}

async fn credential_forget_session(
    d: Arc<Shared>,
    _ctx: RequestContext,
    p: CredentialForgetSessionParams,
) -> Result<()> {
    d.services.credentials().forget_session(p.host.as_deref());
    Ok(())
}

async fn credential_forget_all(d: Arc<Shared>, ctx: RequestContext, _p: NoParams) -> Result<()> {
    d.services.credentials().forget_all(ctx.options()).await
}

async fn proxy_get(d: Arc<Shared>, _ctx: RequestContext, _p: NoParams) -> Result<ProxyGetResult> {
    Ok(ProxyGetResult {
        settings: dto::proxy_settings(d.services.proxy_current().as_ref()),
    })
}

async fn proxy_set(d: Arc<Shared>, _ctx: RequestContext, p: ProxySetParams) -> Result<()> {
    let settings = p.settings.as_ref().map(proxy_settings_of);
    d.services.proxy_configure(settings.as_ref())
}

async fn proxy_read_config(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: RepoIdParams,
) -> Result<GitProxyConfigDto> {
    let s = d.session_of(&p.repo_id)?;
    let c = d.services.proxy_read(&s, ctx.options()).await?;
    Ok(dto::git_proxy_config(&c))
}

async fn proxy_write_config(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: ProxyWriteConfigParams,
) -> Result<()> {
    let s = d.session_of(&p.repo_id)?;
    let change = GitProxyChange {
        proxy: config_change(p.proxy.as_ref()),
        ca_info: config_change(p.ca_info.as_ref()),
    };
    let scope = match p.scope {
        ProxyConfigScope::Global => ConfigScope::Global,
        ProxyConfigScope::Local => ConfigScope::Local,
    };
    d.services
        .proxy_write(&s, &change, scope, ctx.options())
        .await
}

async fn lfs_status(d: Arc<Shared>, ctx: RequestContext, p: RepoIdParams) -> Result<LfsStatusDto> {
    let s = d.session_of(&p.repo_id)?;
    let st = d.services.lfs_status(&s, ctx.options()).await?;
    Ok(dto::lfs_status(&st))
}

async fn lfs_track(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: LfsPatternsParams,
) -> Result<LfsTrackResult> {
    let s = d.session_of(&p.repo_id)?;
    let added = d.services.lfs_track(&s, &p.patterns, ctx.options()).await?;
    Ok(LfsTrackResult { added })
}

async fn lfs_untrack(
    d: Arc<Shared>,
    ctx: RequestContext,
    p: LfsPatternsParams,
) -> Result<LfsUntrackResult> {
    let s = d.session_of(&p.repo_id)?;
    let removed = d
        .services
        .lfs_untrack(&s, &p.patterns, ctx.options())
        .await?;
    Ok(LfsUntrackResult { removed })
}

// --- the group -------------------------------------------------------------------------------

/// Builds the method group over the remote services (TS `remoteMethods`).
pub fn remote_methods(deps: RemoteDeps) -> MethodGroup {
    let d = Arc::new(Shared {
        services: deps.services,
        sessions: deps.sessions,
        clock: deps.clock,
    });
    let services = Arc::clone(&d.services);
    MethodGroup::builder("remote")
        .method::<RemoteList, _, _>(bind(&d, remote_list))
        .method::<RemoteAdd, _, _>(bind(&d, remote_add))
        .method::<RemoteRemove, _, _>(bind(&d, remote_remove))
        .method::<RemoteRename, _, _>(bind(&d, remote_rename))
        .method::<RemoteSetUrl, _, _>(bind(&d, remote_set_url))
        .method::<RemoteRefs, _, _>(bind(&d, remote_refs))
        .method::<FetchRun, _, _>(bind(&d, fetch_run))
        .method::<AutoFetchConfigure, _, _>(bind(&d, auto_fetch_configure))
        .method::<AutoFetchStatusMethod, _, _>(bind(&d, auto_fetch_status))
        .method::<AutoFetchPause, _, _>(bind(&d, auto_fetch_pause))
        .method::<AutoFetchResume, _, _>(bind(&d, auto_fetch_resume))
        .method::<PullRun, _, _>(bind(&d, pull_run))
        .method::<PushRun, _, _>(bind(&d, push_run))
        .method::<PushPreview, _, _>(bind(&d, push_preview))
        .method::<PushTags, _, _>(bind(&d, push_tags))
        .method::<PushDeleteRefs, _, _>(bind(&d, push_delete_refs))
        .method::<PushCommitAndPush, _, _>(bind(&d, push_commit_and_push))
        .method::<CloneRun, _, _>(bind(&d, clone_run))
        .method::<CredentialRespond, _, _>(bind(&d, credential_respond))
        .method::<CredentialPending, _, _>(bind(&d, credential_pending))
        .method::<CredentialRemembered, _, _>(bind(&d, credential_remembered))
        .method::<CredentialForgetSession, _, _>(bind(&d, credential_forget_session))
        .method::<CredentialForgetAll, _, _>(bind(&d, credential_forget_all))
        .method::<ProxyGet, _, _>(bind(&d, proxy_get))
        .method::<ProxySet, _, _>(bind(&d, proxy_set))
        .method::<ProxyReadConfig, _, _>(bind(&d, proxy_read_config))
        .method::<ProxyWriteConfig, _, _>(bind(&d, proxy_write_config))
        .method::<LfsStatusMethod, _, _>(bind(&d, lfs_status))
        .method::<LfsTrack, _, _>(bind(&d, lfs_track))
        .method::<LfsUntrack, _, _>(bind(&d, lfs_untrack))
        .event::<NetworkProgress>()
        .event::<CredentialRequested>()
        .event::<CredentialResolved>()
        .event::<AutoFetchStarted>()
        .event::<AutoFetchFinished>()
        .event::<AutoFetchFailed>()
        .on_start(move |sink| bridge_events(&*services, sink))
        .build()
}

/// Forwards the credential flow's and the auto-fetch scheduler's events to `sink`, scoped to
/// the repository they concern (credential prompts of a clone or a URL listing have no
/// repository and go to every connection). Texts are redacted like every DTO. Dropping (or
/// releasing) the guard unsubscribes (TS `bridgeEvents`).
pub fn bridge_events(services: &dyn RemoteApiServices, sink: EventSink) -> Release {
    let credentials = {
        let sink = sink.clone();
        services.credentials().events.on(move |e| match e {
            CredentialFlowEvent::Requested(r) => {
                sink.emit::<CredentialRequested>(
                    dto::credential_request(r),
                    scope_of(r.repo_id.as_ref()),
                );
            }
            CredentialFlowEvent::Resolved {
                request_id,
                outcome,
            } => {
                // The outcome carries no repository; a resolution is useful to every
                // connection that saw the request, and reveals nothing but an opaque id.
                sink.emit::<CredentialResolved>(
                    CredentialResolvedPayload {
                        request_id: request_id.clone(),
                        outcome: *outcome,
                    },
                    EventScope::all(),
                );
            }
        })
    };
    let auto_fetch = services.auto_fetch_events().on(move |e| match e {
        AutoFetchEvent::Started { repo_id } => sink.emit::<AutoFetchStarted>(
            AutoFetchStartedPayload {
                repo_id: repo_id.clone(),
            },
            EventScope::repo(repo_id.as_str()),
        ),
        AutoFetchEvent::Finished { repo_id, updates } => sink.emit::<AutoFetchFinished>(
            AutoFetchFinishedPayload {
                repo_id: repo_id.clone(),
                updates: u64::try_from(*updates).unwrap_or(u64::MAX),
            },
            EventScope::repo(repo_id.as_str()),
        ),
        AutoFetchEvent::Failed {
            repo_id,
            error,
            retry_in,
        } => sink.emit::<AutoFetchFailed>(
            AutoFetchFailedPayload {
                repo_id: repo_id.clone(),
                error: gitaverse_api::ErrorDto::from_app_error(error),
                retry_in_ms: retry_in
                    .map_or(-1, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
            },
            EventScope::repo(repo_id.as_str()),
        ),
    });
    Release::new(move || {
        drop(credentials);
        drop(auto_fetch);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_like_matches_the_ts_rules() {
        for yes in [
            "https://example.test/r.git",
            "git@example.test:o/r.git",
            "/srv/git/r.git",
            "C:\\git\\r.git",
            "c:/git",
            "file:///x/y.git",
            "\\\\server\\share",
            "a@b@c:path",
        ] {
            assert!(is_url_like(yes), "{yes}");
        }
        for no in [
            "origin",
            "relative/path",
            "..",
            "upstream",
            "@host:x",
            "user@:x",
            "user@host/x:y",
            "user@host",
        ] {
            assert!(!is_url_like(no), "{no}");
        }
    }

    #[test]
    fn the_command_kind_table_names_methods_of_the_group() {
        for (_, method) in REMOTE_COMMAND_KIND_METHODS {
            assert!(REMOTE_METHOD_NAMES.contains(&method), "{method}");
        }
    }
}

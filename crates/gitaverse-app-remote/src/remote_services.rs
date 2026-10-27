//! `create_remote_services`: every remote facade, the credential flow, proxy, LFS and
//! auto-fetch wired over one executor and one remote port, plus the handlers to register (for
//! the API method group and the host). Port of `remote/remote-services.ts`.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_app_commands::{AnyCommandHandler, CommandExecutor, RunOptions};
use gitaverse_app_local::{CommitRequest, CommitService, CommitServiceDeps};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{AppError, CallOptions, Result};
use gitaverse_ports::{
    AskpassStarterPort, ClockPort, CredentialStorePort, FileSystemPort, MergePort, RebasePort,
    RemotePort, StallTimeout,
};

use crate::auto_fetch::{AutoFetchScheduler, AutoFetchSchedulerDeps};
use crate::composite::{CompositeCommand, CompositeResult, CompositeStep};
use crate::credential_flow::{CredentialRequestFlow, CredentialRequestFlowDeps};
use crate::handlers::{RemoteHandlerDeps, remote_handlers};
use crate::lfs_service::{LfsService, LfsServiceDeps};
use crate::network::{NetworkGate, NetworkRuntime};
use crate::proxy_service::ProxyService;
use crate::services::{
    CloneService, CloneServiceDeps, FetchService, PullService, PushRequest, PushService,
    RemoteFetcher, RemoteService, RemoteServiceDeps,
};

/// Dependencies of [`create_remote_services`].
#[derive(Clone)]
pub struct RemoteServicesDeps {
    /// The command pipeline.
    pub executor: Arc<CommandExecutor>,
    /// The remote engine (`create_git_cli_remote_engine(...)` in the host).
    pub remote: Arc<dyn RemotePort>,
    /// Timers of the credential flow and auto-fetch.
    pub clock: Arc<dyn ClockPort>,
    /// Edits `.gitattributes` for LFS tracking.
    pub fs: Arc<dyn FileSystemPort>,
    /// Credential prompts of git and ssh (`AskpassBridge` in the host); none: prompts fail.
    pub askpass: Option<Arc<dyn AskpassStarterPort>>,
    /// The user's credential helpers, for "Forget all credentials".
    pub credential_store: Option<Arc<dyn CredentialStorePort>>,
    /// How long a credential prompt waits for the host (default 2 minutes).
    pub credential_timeout: Option<Duration>,
    /// Merges for diverged pulls.
    pub merge: Option<Arc<dyn MergePort>>,
    /// Rebases for diverged pulls.
    pub rebase: Option<Arc<dyn RebasePort>>,
    /// Network watchdog (engine default by default).
    pub stall_timeout: StallTimeout,
    /// Longest auto-fetch backoff (default 60 minutes).
    pub auto_fetch_max_backoff: Option<Duration>,
}

impl RemoteServicesDeps {
    /// The required collaborators, every optional one unset.
    pub fn new(
        executor: Arc<CommandExecutor>,
        remote: Arc<dyn RemotePort>,
        clock: Arc<dyn ClockPort>,
        fs: Arc<dyn FileSystemPort>,
    ) -> Self {
        Self {
            executor,
            remote,
            clock,
            fs,
            askpass: None,
            credential_store: None,
            credential_timeout: None,
            merge: None,
            rebase: None,
            stall_timeout: StallTimeout::EngineDefault,
            auto_fetch_max_backoff: None,
        }
    }
}

impl fmt::Debug for RemoteServicesDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteServicesDeps")
            .field("askpass", &self.askpass.is_some())
            .field("credential_store", &self.credential_store.is_some())
            .field("credential_timeout", &self.credential_timeout)
            .field("merge", &self.merge.is_some())
            .field("rebase", &self.rebase.is_some())
            .field("stall_timeout", &self.stall_timeout)
            .field("auto_fetch_max_backoff", &self.auto_fetch_max_backoff)
            .finish_non_exhaustive()
    }
}

/// Every remote facade and the handlers they run (TS `RemoteServices`).
pub struct RemoteServices {
    /// Remotes.
    pub remotes: RemoteService,
    /// Fetch.
    pub fetch: Arc<FetchService>,
    /// Pull.
    pub pull: PullService,
    /// Push.
    pub push: PushService,
    /// Clone.
    pub clone: CloneService,
    /// Credential prompts.
    pub credentials: CredentialRequestFlow,
    /// Proxy and CA settings.
    pub proxy: Arc<ProxyService>,
    /// LFS basics.
    pub lfs: LfsService,
    /// Background fetches; the host drives them with `auto_fetch.run(cancel)`.
    pub auto_fetch: AutoFetchScheduler,
    /// Register these on the executor's registry (`registry.register(h)` for each).
    pub handlers: Vec<Arc<dyn AnyCommandHandler>>,
    commits: CommitService,
}

impl fmt::Debug for RemoteServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteServices")
            .field("handlers", &self.handlers.len())
            .finish_non_exhaustive()
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> Result<serde_json::Value> {
    serde_json::to_value(v)
        .map_err(|e| AppError::internal(format!("a step result is not representable as JSON: {e}")))
}

impl RemoteServices {
    /// Commit, then push (F-052). When the push fails the commit stays (journaled and
    /// undoable) and the result is `Partial` with the push's error; when the commit fails
    /// nothing is pushed and the commit's error is returned. The step values are the commands'
    /// results as JSON.
    ///
    /// # Errors
    ///
    /// The commit's error.
    pub async fn commit_and_push(
        &self,
        session: &Arc<RepositorySession>,
        commit: &CommitRequest,
        push: &PushRequest,
        o: &RunOptions,
    ) -> Result<CompositeResult> {
        // One operation id per step: the executor refuses a second running op with the same
        // id.
        let push_run = RunOptions {
            op_id: o.op_id.as_ref().map(|id| format!("{id}-push")),
            call: o.call.clone(),
        };
        let commits = &self.commits;
        let pushes = &self.push;
        let (commit_run, push_run) = (o, &push_run);
        CompositeCommand::new(
            "commitAndPush",
            vec![
                CompositeStep::new("commit", move |_o: &CallOptions| {
                    Box::pin(
                        async move { to_json(&commits.commit(session, commit, commit_run).await?) },
                    )
                }),
                CompositeStep::new("push", move |_o: &CallOptions| {
                    Box::pin(async move { to_json(&pushes.push(session, push, push_run).await?) })
                }),
            ],
        )
        .run(&CallOptions::with_cancel(o.call.cancel.clone()))
        .await
    }

    /// Stops auto-fetch and declines pending credential prompts. Idempotent.
    pub fn dispose(&self) {
        self.auto_fetch.dispose();
        self.credentials.dispose();
    }
}

/// Builds the remote services.
pub fn create_remote_services(deps: &RemoteServicesDeps) -> RemoteServices {
    let credentials = CredentialRequestFlow::new(CredentialRequestFlowDeps {
        clock: Arc::clone(&deps.clock),
        store: deps.credential_store.clone(),
        timeout: deps.credential_timeout,
    });
    let proxy = Arc::new(ProxyService::new());
    let source = Arc::clone(&proxy);
    let network = Arc::new(NetworkRuntime {
        gate: NetworkGate::new(),
        askpass: deps.askpass.clone(),
        credentials: Some(credentials.clone()),
        proxy: Some(Arc::new(move || source.current())),
        stall_timeout: deps.stall_timeout,
    });
    let base = RemoteServiceDeps {
        executor: Arc::clone(&deps.executor),
        remote: Arc::clone(&deps.remote),
        network: Arc::clone(&network),
    };
    let fetch = Arc::new(FetchService::new(base.clone()));
    let auto_fetch = AutoFetchScheduler::new(AutoFetchSchedulerDeps {
        fetch: Arc::clone(&fetch) as Arc<dyn RemoteFetcher>,
        clock: Arc::clone(&deps.clock),
        max_backoff: deps.auto_fetch_max_backoff,
    });
    RemoteServices {
        remotes: RemoteService::new(base.clone()),
        fetch,
        pull: PullService::new(base.clone()),
        push: PushService::new(base),
        clone: CloneService::new(CloneServiceDeps {
            remote: Arc::clone(&deps.remote),
            network: Arc::clone(&network),
        }),
        credentials,
        proxy,
        lfs: LfsService::new(LfsServiceDeps {
            remote: Arc::clone(&deps.remote),
            fs: Arc::clone(&deps.fs),
        }),
        auto_fetch,
        handlers: remote_handlers(&RemoteHandlerDeps {
            remote: Arc::clone(&deps.remote),
            network,
            merge: deps.merge.clone(),
            rebase: deps.rebase.clone(),
        }),
        commits: CommitService::new(CommitServiceDeps {
            executor: Arc::clone(&deps.executor),
            fs: None,
            env: None,
        }),
    }
}

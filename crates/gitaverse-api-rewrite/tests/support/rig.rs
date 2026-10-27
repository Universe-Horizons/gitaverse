//! Port of `src/__fixtures__/rig.ts`: the full rewrite stack on a real temporary repository
//! (`open_local_stack` of `gitaverse-application-testing`: real git CLI engine and command
//! pipeline) plus the real rewrite engine (with a process spawner for merge tools), the
//! rewrite handlers and services, served through an `ApiServer` with the read and rewrite
//! groups, with a client over each transport (in process, and JSON text frames over the
//! channel transport where TS used a `MessagePort`).

use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    ChannelTransport, InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner,
    Transport, methods, read_methods,
};
use gitaverse_api_rewrite::events::OperationChanged;
use gitaverse_api_rewrite::{OperationChangedPayload, RewriteDeps, rewrite_methods};
use gitaverse_application::{
    CommandResult, JournalEntry, RewriteHandlerDeps, RewritePorts, RewriteServicesDeps,
    create_rewrite_handlers, create_rewrite_services,
};
use gitaverse_application_testing::local::{LocalStack, open_local_stack};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, RealRewriteEngineOptions, real_git_engine_factory,
    real_rewrite_engine,
};
use gitaverse_git_fixtures::real_os::RealClock;
use gitaverse_git_fixtures::{IsolatedGitEnv, ObservableState, RepoFixture, RepoFixtureBuilder};
use gitaverse_kernel::{BoxFuture, Release, Result};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// Typed frames passed in process.
    InProcess,
    /// JSON text frames over channels (TS `message-port`).
    Channel,
}

fn pair(kind: TransportKind) -> (Arc<dyn Transport>, Arc<dyn Transport>) {
    match kind {
        TransportKind::InProcess => {
            let (c, s) = InProcessTransport::pair();
            (c, s)
        }
        TransportKind::Channel => {
            let (c, s) = ChannelTransport::pair();
            (c, s)
        }
    }
}

type Disposer = Box<dyn FnOnce() -> BoxFuture<'static, ()> + Send>;

/// The booted stack (TS `RewriteRig`).
pub struct RewriteRig {
    /// The local stack (repository, session, executor, journal).
    pub stack: LocalStack,
    /// The factory the rewrite engine runs on.
    factory: RealGitEngineFactory,
    dispose_engine: Disposer,
    /// The server with the read and rewrite groups.
    pub server: ApiServer,
    /// The client (it opened the repository).
    pub client: ApiClient,
    /// The repository id.
    pub repo_id: String,
    /// `operation.changed` payloads the client received, in order.
    pub events: Arc<Mutex<Vec<OperationChangedPayload>>>,
    attachment: Release,
    /// The isolated git environment the repository lives in (dropped last).
    env: IsolatedGitEnv,
}

impl RewriteRig {
    /// `git <args>` in the fixture repository, stdout trimmed.
    pub fn git(&self, args: &[&str]) -> String {
        self.stack.git(args).trim().to_owned()
    }

    /// The commit id of a revision.
    pub fn oid(&self, rev: &str) -> String {
        self.git(&["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
    }

    /// The commit id of a fixture label.
    pub fn label(&self, label: &str) -> String {
        self.stack.repo.oid(label).to_owned()
    }

    /// The observable state of the repository.
    pub fn state(&self) -> ObservableState {
        self.stack.state()
    }

    /// The journal's undo.
    pub async fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        self.stack.undo().await
    }

    /// Reads a worktree file.
    pub fn read(&self, rel: &str) -> String {
        self.stack.read(rel)
    }

    /// Reads a worktree file's bytes.
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads the worktree it built"
    )]
    pub fn read_bytes(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.stack.abs(rel)).expect("read")
    }

    /// Writes a worktree file.
    pub fn write(&self, rel: &str, text: &str) {
        self.stack.write(rel, text);
    }

    /// The last banner kind received, as the TS string.
    pub fn last_kind(&self) -> Option<String> {
        self.events
            .lock()
            .unwrap()
            .last()
            .map(|e| e.banner.kind.as_str().to_owned())
    }

    /// The banner kinds received, in order.
    pub fn kinds(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.banner.kind.as_str().to_owned())
            .collect()
    }

    /// Tears everything down.
    pub async fn dispose(self) {
        self.client.dispose();
        self.server.dispose().await;
        drop(self.attachment);
        (self.dispose_engine)().await;
        self.factory.dispose().await;
        self.stack.dispose().await;
        drop(self.env);
    }
}

/// Boots the stack on the repository `build` makes in a new isolated git environment (TS
/// `bootRewrite`).
pub async fn boot_rewrite(
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
    kind: TransportKind,
    spawn: &Spawner,
) -> RewriteRig {
    let env = IsolatedGitEnv::new();
    let stack = open_local_stack(build(RepoFixture::in_env(&env))).await;
    let factory = real_git_engine_factory(&stack.repo, RealGitEngineOptions::default())
        .await
        .unwrap_or_else(|e| panic!("locate git: {}", e.message().fallback));
    // The process spawner lets the engine start external merge tools.
    let engine = real_rewrite_engine(&factory, RealRewriteEngineOptions { spawner: true });
    let ports = RewritePorts {
        merge: Arc::clone(&engine.merge),
        rebase: Arc::clone(&engine.rebase),
        cherry_pick: Arc::clone(&engine.cherry_pick),
        sequencer: Arc::clone(&engine.sequencer),
        conflicts: Arc::clone(&engine.conflicts),
        merge_tool: Some(Arc::clone(&engine.merge_tool)),
    };
    let engine = Arc::new(engine);
    let dispose_engine: Disposer =
        Box::new(move || Box::pin(async move { engine.dispose().await }));
    for h in create_rewrite_handlers(&RewriteHandlerDeps {
        ports: Some(ports.clone().into()),
        fs: Some(Arc::clone(&stack.fs)),
        published: None,
    }) {
        stack.registry.register(h).expect("register").detach();
    }
    let clock = Arc::new(RealClock::new());
    let services = create_rewrite_services(&RewriteServicesDeps {
        executor: Arc::clone(&stack.executor),
        journal: Arc::clone(&stack.journal),
        ports: Some(ports.into()),
        fs: Some(Arc::clone(&stack.fs)),
        clock: Some(Arc::clone(&clock) as _),
    });
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&stack.sessions) as Arc<dyn ReadRegistry>,
                Arc::clone(&clock) as _,
                "0.4.0-test",
            )),
            rewrite_methods(RewriteDeps {
                services: Arc::new(services),
                sessions: Arc::clone(&stack.sessions) as _,
            }),
        ],
        clock: clock as _,
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let (c, s) = pair(kind);
    let attachment = server.attach(s);
    let client = ApiClient::new(c, ApiClientOptions::new(Arc::clone(spawn)));
    let events: Arc<Mutex<Vec<OperationChangedPayload>>> = Arc::default();
    let into = Arc::clone(&events);
    client
        .on::<OperationChanged>(move |p| into.lock().unwrap().push(p.clone()))
        .detach();
    let path = stack.repo.path().to_string_lossy().into_owned();
    let opened = client
        .call::<methods::ReposOpen>(
            ReposOpenParams {
                path,
                visibility: None,
            },
            &ApiCallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("repos.open: {:?} {}", e.code, e.message.fallback));
    RewriteRig {
        stack,
        factory,
        dispose_engine,
        server,
        client,
        repo_id: opened.repo_id,
        events,
        attachment,
        env,
    }
}

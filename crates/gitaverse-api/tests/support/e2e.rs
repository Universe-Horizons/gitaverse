//! End-to-end support (port of `src/__e2e__/support.ts`): a real fixture repository served to a
//! real session (registry, lock, caches, refresh) through the real git CLI engine, an
//! `ApiServer` with the read and app-state groups, and clients over each transport.
//!
//! Deviation: TS could not import the git CLI engine here (package graph) and re-synchronised
//! an in-memory read model from git after every change; `gitaverse-application-testing` gives
//! this crate's tests the real engine (`real_git_engine_factory`), so the flows read the
//! repository itself and a change is noticed through the session's refresh.

use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps, AppStateDeps,
    ChannelTransport, ErrorDto, InProcessOptions, InProcessTransport, ReadDeps, ReadRegistry,
    ReadServices, Spawner, Transport, app_state_methods, read_methods,
};
use gitaverse_application::{
    AppStateService, AvatarService, CommitGraphMaintenance, CommitGraphService,
    CommitGraphServiceDeps, DomainGraphLayout, GravatarOptions, GravatarProvider,
};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, TestSession, TestSessionOptions,
    create_test_session, real_git_engine_factory,
};
use gitaverse_git_fixtures::Repo;
use gitaverse_kernel::{CallOptions, Release};
use gitaverse_testing::{FakeHttpClient, InMemoryDocumentStore};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportKind {
    /// Typed frames passed by reference.
    InProcess,
    /// Every frame through the JSON codec (TS `in-process (cloned)`).
    InProcessJson,
    /// JSON text frames over channels (TS `message-port`).
    Channel,
}

/// Every transport kind.
pub(crate) const TRANSPORT_KINDS: [TransportKind; 3] = [
    TransportKind::InProcess,
    TransportKind::InProcessJson,
    TransportKind::Channel,
];

fn pair(kind: TransportKind) -> (Arc<dyn Transport>, Arc<dyn Transport>) {
    match kind {
        TransportKind::InProcess => {
            let (c, s) = InProcessTransport::pair();
            (c, s)
        }
        TransportKind::InProcessJson => {
            let (c, s) = InProcessTransport::pair_with(InProcessOptions { json: true });
            (c, s)
        }
        TransportKind::Channel => {
            let (c, s) = ChannelTransport::pair();
            (c, s)
        }
    }
}

/// A booted core (TS `Core`).
pub(crate) struct Core {
    pub(crate) s: TestSession,
    pub(crate) server: ApiServer,
    pub(crate) graph: Arc<CommitGraphService>,
    pub(crate) http: Arc<FakeHttpClient>,
    pub(crate) client: ApiClient,
    app_state: Arc<AppStateService>,
    engines: Arc<RealGitEngineFactory>,
    kind: TransportKind,
    spawn: Spawner,
    clients: Mutex<Vec<ApiClient>>,
    attachments: Mutex<Vec<Release>>,
}

impl Core {
    /// Connects another client on the core's transport kind.
    pub(crate) fn connect(&self) -> ApiClient {
        connect(
            &self.server,
            self.kind,
            &self.spawn,
            &self.attachments,
            &self.clients,
        )
    }

    /// Tears everything down.
    pub(crate) async fn dispose(&self) {
        for c in self
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
            c.dispose();
        }
        self.server.dispose().await;
        self.graph.dispose();
        self.app_state.dispose();
        self.s.dispose().await;
        self.engines.dispose().await;
    }
}

fn connect(
    server: &ApiServer,
    kind: TransportKind,
    spawn: &Spawner,
    attachments: &Mutex<Vec<Release>>,
    clients: &Mutex<Vec<ApiClient>>,
) -> ApiClient {
    let (c, s) = pair(kind);
    attachments
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(server.attach(s));
    let client = ApiClient::new(c, ApiClientOptions::new(Arc::clone(spawn)));
    clients
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(client.clone());
    client
}

/// Boots a core over `repo` with clients on `kind` transports (TS `bootCore`).
pub(crate) async fn boot_core(
    repo: &Arc<Repo>,
    kind: TransportKind,
    gravatar: bool,
    spawn: &Spawner,
) -> Core {
    let engines = Arc::new(
        real_git_engine_factory(&**repo, RealGitEngineOptions::default())
            .await
            .expect("engines"),
    );
    let s = create_test_session(TestSessionOptions {
        repo: Some(Arc::clone(repo) as _),
        engine_factory: Some(Arc::clone(&engines) as _),
        ..TestSessionOptions::default()
    })
    .await
    .expect("session");
    let clock = Arc::new(s.clock.clone());
    let graph = Arc::new(CommitGraphService::new(CommitGraphServiceDeps::new(
        DomainGraphLayout::factory(Arc::clone(&clock) as _),
        Arc::new(CommitGraphMaintenance::new()),
        Arc::clone(&clock) as _,
    )));
    let http = Arc::new(FakeHttpClient::new());
    let store = Arc::new(InMemoryDocumentStore::new());
    let avatars = Arc::new(AvatarService::new(
        vec![Arc::new(GravatarProvider::new(GravatarOptions {
            enabled: Arc::new(move || gravatar),
            size: None,
            clock: None,
            ttl: None,
        }))],
        Arc::clone(&store) as _,
        Some(Arc::clone(&http) as _),
    ));
    let app_state = Arc::new(AppStateService::new(store, Arc::clone(&clock) as _));
    app_state
        .load(&CallOptions::default())
        .await
        .expect("app state");
    let mut deps = ReadDeps::new(
        Arc::clone(&s.registry) as Arc<dyn ReadRegistry>,
        Arc::clone(&clock) as _,
        "0.1.0-e2e",
    );
    deps.services = ReadServices {
        graph: Some(Arc::clone(&graph)),
        ..ReadServices::default()
    };
    deps.avatars = Some(avatars);
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(deps),
            app_state_methods(AppStateDeps {
                app_state: Arc::clone(&app_state),
            }),
        ],
        clock: clock as _,
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let attachments = Mutex::new(Vec::new());
    let clients = Mutex::new(Vec::new());
    let client = connect(&server, kind, spawn, &attachments, &clients);
    Core {
        s,
        server,
        graph,
        http,
        client,
        app_state,
        engines,
        kind,
        spawn: Arc::clone(spawn),
        clients,
        attachments,
    }
}

/// Unwraps a result in a test (TS `must`).
pub(crate) fn must<T>(r: Result<T, ErrorDto>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code, e.message.fallback))
}

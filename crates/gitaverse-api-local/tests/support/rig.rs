//! Port of `src/__fixtures__/rig.ts`: the full local stack of a real temporary repository
//! (`open_local_stack` of `gitaverse-application-testing`: the real git CLI engine, the
//! command pipeline with the local and signing handlers, the local services) served through
//! an `ApiServer` with the read and local groups, with a client over each transport.
//!
//! Differences from TS: one isolated git environment per rig (Rust tests run in parallel);
//! the transports are in-process, in-process through the JSON codec, and the channel
//! transport (which replaces `MessagePortTransport`).

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git test support: the signing home directory is made with std::fs"
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    ChannelTransport, InProcessOptions, InProcessTransport, ReadDeps, ReadRegistry,
    ReposOpenParams, Spawner, Transport, methods, read_methods,
};
use gitaverse_api_local::{LocalDeps, LocalJournal, LocalSessions, local_methods};
use gitaverse_application::{SigningService, SigningServiceDeps, signing_handlers};
use gitaverse_application_testing::local::{LocalStack, open_local_stack};
use gitaverse_application_testing::real_clock;
use gitaverse_git_fixtures::real_os::RealFileSystem;
use gitaverse_git_fixtures::{IsolatedGitEnv, RepoFixture, RepoFixtureBuilder};
use gitaverse_kernel::Release;
use gitaverse_ports::{FileSystemPort, GpgPort};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};

use super::unit_rig::ScriptedGpg;
use super::{Recorded, must};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportKind {
    /// Typed frames passed by reference.
    InProcess,
    /// Every frame through the JSON codec.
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

static HOMES: AtomicUsize = AtomicUsize::new(0);

/// The booted stack (TS `LocalRig`).
pub(crate) struct LocalRig {
    pub(crate) stack: LocalStack,
    pub(crate) server: ApiServer,
    pub(crate) client: ApiClient,
    /// The repository id the API knows (after `repos.open`).
    pub(crate) repo_id: String,
    pub(crate) gpg: Arc<ScriptedGpg>,
    /// The home directory the signing service sees (under the isolated environment).
    pub(crate) home_dir: PathBuf,
    /// Events the client received, in order.
    pub(crate) events: Recorded,
    _attachment: Release,
    /// Dropped last: the repository lives in it.
    pub(crate) env: IsolatedGitEnv,
}

impl LocalRig {
    /// Tears everything down.
    pub(crate) async fn dispose(self) {
        self.client.dispose();
        self.server.dispose().await;
        self.stack.dispose().await;
    }
}

/// Boots the stack on the repository `build` makes in a fresh isolated environment (TS
/// `bootLocal`).
pub(crate) async fn boot_local(
    spawn: &Spawner,
    kind: TransportKind,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> LocalRig {
    let env = IsolatedGitEnv::new();
    let stack = open_local_stack(build(RepoFixture::in_env(&env))).await;
    let gpg = Arc::new(ScriptedGpg::new("gpg"));
    // The signing service reads `<home>/.ssh` on the real file system: every rig gets its own
    // home under the isolated environment, never a developer's.
    let home_dir = env
        .home()
        .join(format!("home-{}", HOMES.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&home_dir).expect("home directory");
    let signing = Arc::new(SigningService::new(SigningServiceDeps {
        gpg: Arc::clone(&gpg) as Arc<dyn GpgPort>,
        fs: Arc::new(RealFileSystem) as Arc<dyn FileSystemPort>,
        env: Arc::new(FakeEnv::with_options(FakeEnvOptions {
            home_dir: Some(home_dir.clone()),
            ..FakeEnvOptions::default()
        })),
        executor: Some(Arc::clone(&stack.executor)),
    }));
    for h in signing_handlers() {
        stack
            .registry
            .register(h)
            .expect("register the signing handler")
            .detach();
    }
    let clock = Arc::new(real_clock());
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&stack.sessions) as Arc<dyn ReadRegistry>,
                Arc::clone(&clock) as _,
                "0.2.0-test",
            )),
            local_methods(LocalDeps {
                executor: Arc::clone(&stack.executor),
                registry: Arc::clone(&stack.registry),
                journal: Arc::clone(&stack.journal) as Arc<dyn LocalJournal>,
                services: stack.services.clone(),
                signing,
                sessions: Arc::clone(&stack.sessions) as Arc<dyn LocalSessions>,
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
    let events = Recorded::on(&client);
    let opened = must(
        client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: stack.repo.path().to_string_lossy().into_owned(),
                    visibility: None,
                },
                &ApiCallOptions::default(),
            )
            .await,
    );
    LocalRig {
        stack,
        server,
        client,
        repo_id: opened.repo_id,
        gpg,
        home_dir,
        events,
        _attachment: attachment,
        env,
    }
}

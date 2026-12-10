//! Integration rig (port of `__fixtures__/rig.ts`): the productivity stack on a real temporary
//! repository (`open_remote_stack` of `gitaverse-application-testing`: real git CLI engine,
//! command pipeline and remote services) plus the real blame engine, the search index with
//! the branch, tag, file and repository providers, the working-file service with its command
//! handler, the workspace services (bulk fetch against local bare remotes), and the in-memory
//! settings, profiles and notification services, served through an `ApiServer` with the read
//! and productivity groups, with a client over each transport. The terminal runs over a fake
//! pty (`gitaverse-adapter-pty` has its own tests of real ptys).

#![allow(
    clippy::disallowed_methods,
    reason = "test support: scratch directories on the real file system"
)]

use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    ChannelTransport, InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner,
    Transport, methods, read_methods,
};
use gitaverse_api_productivity::{
    PRODUCTIVITY_EVENT_NAMES, ProductivityDeps, ProductivityServices, ProductivitySessions,
    productivity_methods,
};
use gitaverse_application::{
    AuthorIndex, BulkPuller, FileProviderOptions, IssueListQuery, IssueLister, NotificationService,
    ProfileService, ProfileServiceDeps, PullRequestListQuery, PullRequestLister, RefsService,
    RegistryView, RemoteFetcher, RepositorySession, SearchIndex, SearchIndexOptions,
    SessionProvider, SettingsService, SettingsServiceDeps, TerminalService, TerminalServiceDeps,
    WorkingFileHandlerDeps, WorkingFileService, WorkingFileServiceDeps, WorkspaceServices,
    WorkspaceServicesDeps, WorkspaceSessions, branch_provider, create_workspace_services,
    file_provider, register_working_file_handlers, repo_provider, tag_provider,
};
use gitaverse_application_testing::remote::{RemoteStack, RemoteStackOptions, open_remote_stack};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, node_file_system, real_blame, real_clock,
    real_git_engine_factory,
};
use gitaverse_git_fixtures::{
    CommitOptions, IsolatedGitEnv, RemoteOptions, Repo, RepoFixture, RepoFixtureBuilder,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Release, Result};
use gitaverse_ports::{HostedIssue, HostedPage, HostedPullRequest, Platform, ShellSpec};
use gitaverse_testing::InMemoryDocumentStore;

use super::fake_pty::FakePtyPort;
use super::unit_rig::MemoryTabs;
use super::{Received, lock};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportKind {
    /// Typed frames passed by reference.
    InProcess,
    /// JSON text frames over channels (TS `message-port`).
    Channel,
}

/// Every transport kind.
pub(crate) const TRANSPORT_KINDS: [TransportKind; 2] =
    [TransportKind::InProcess, TransportKind::Channel];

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

/// The inbox's hosting listers: nothing is hosted.
struct NoHosting;

impl PullRequestLister for NoHosting {
    fn list<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _query: &'a PullRequestListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(std::future::ready(Ok(HostedPage {
            items: Vec::new(),
            next_cursor: None,
        })))
    }
}

impl IssueLister for NoHosting {
    fn list<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _query: &'a IssueListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(std::future::ready(Ok(HostedPage {
            items: Vec::new(),
            next_cursor: None,
        })))
    }
}

/// The booted stack (TS `ProductivityRig`).
pub(crate) struct ProductivityRig {
    pub(crate) stack: RemoteStack,
    pub(crate) server: ApiServer,
    pub(crate) client: ApiClient,
    pub(crate) repo_id: String,
    pub(crate) workspaces: Arc<WorkspaceServices>,
    pub(crate) settings: Arc<SettingsService>,
    pub(crate) search: Arc<SearchIndex>,
    pub(crate) terminal: Arc<TerminalService>,
    pub(crate) pty: Arc<FakePtyPort>,
    /// Other repositories (each with a local bare `origin`) for workspace flows.
    pub(crate) others: Vec<Repo>,
    /// A scratch directory outside the repositories.
    pub(crate) scratch: PathBuf,
    /// Events the client received, in order.
    pub(crate) events: Received,
    profiles: Arc<ProfileService>,
    engines: RealGitEngineFactory,
    stop: CancellationToken,
    _subscription: Release,
    _handlers: Release,
    _attachment: Release,
}

impl ProductivityRig {
    /// `git` in the main fixture repository, trimmed stdout.
    pub(crate) fn git(&self, args: &[&str]) -> String {
        self.stack.local.git(args).trim().to_owned()
    }

    /// The main repository's path as a string.
    pub(crate) fn path(&self) -> String {
        self.stack.local.repo.path().to_string_lossy().into_owned()
    }

    /// Tears everything down.
    pub(crate) async fn dispose(self) {
        self.client.dispose();
        self.server.dispose().await;
        self.terminal.dispose().await;
        self.search.dispose();
        self.settings.dispose();
        self.profiles.dispose();
        self.workspaces.dispose();
        self.stop.cancel();
        let _ = std::fs::remove_dir_all(&self.scratch);
        self.engines.dispose().await;
        self.stack.dispose().await;
    }
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

/// Boots the stack on the repository of `builder`, with `others` extra repositories (TS
/// `bootProductivity`).
pub(crate) async fn boot_productivity(
    env: &IsolatedGitEnv,
    builder: RepoFixtureBuilder,
    kind: TransportKind,
    others: usize,
    spawn: &Spawner,
) -> ProductivityRig {
    let stack = open_remote_stack(builder, RemoteStackOptions::default()).await;
    let mut extra = Vec::new();
    for i in 0..others {
        extra.push(
            RepoFixture::in_env(env)
                .commit(
                    format!("other{i}"),
                    CommitOptions::with_files([(format!("o{i}.txt"), "o\n")]),
                )
                .remote("origin", RemoteOptions::default())
                .build()
                .expect("other repository"),
        );
    }
    let scratch = env.root().join(format!(
        "ga-prod-{}",
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&scratch).expect("scratch");

    let clock = Arc::new(real_clock());
    let fs = node_file_system();
    let engines = real_git_engine_factory(&stack.local.repo, RealGitEngineOptions::default())
        .await
        .expect("engines");
    let blame = Arc::new(real_blame(&engines));

    // Working files: the command handler on the stack's registry, the service on its executor.
    let handlers = register_working_file_handlers(
        &stack.local.registry,
        &WorkingFileHandlerDeps::new(Arc::clone(&fs)),
    )
    .expect("file handlers");
    let files = Arc::new(WorkingFileService::new(WorkingFileServiceDeps {
        executor: Arc::clone(&stack.local.executor),
        fs: Arc::clone(&fs),
        max_file_bytes: None,
    }));

    let store = Arc::new(InMemoryDocumentStore::new());
    let registry = Arc::clone(&stack.local.sessions);
    let workspaces = Arc::new(create_workspace_services(WorkspaceServicesDeps {
        store: Arc::clone(&store) as _,
        clock: Arc::clone(&clock) as _,
        fs: Arc::clone(&fs),
        sessions: WorkspaceSessions::new(Arc::clone(&registry) as Arc<dyn SessionProvider>),
        fetch: Some(Arc::clone(&stack.remote.fetch) as Arc<dyn RemoteFetcher>),
        pull: Some(Arc::new(stack.remote.pull.clone()) as Arc<dyn BulkPuller>),
        concurrency: None,
        status: None,
        pull_requests: Arc::new(NoHosting),
        issues: Arc::new(NoHosting),
        home: None,
    }));
    let o = CallOptions::default();
    workspaces.load(&o).await.expect("workspaces");

    let settings = Arc::new(SettingsService::new(SettingsServiceDeps {
        store: Arc::clone(&store) as _,
        clock: Arc::clone(&clock) as _,
        platform: Platform::Linux,
        known_commands: None,
    }));
    settings.load(&o).await.expect("settings");
    let profiles = Arc::new(ProfileService::new(ProfileServiceDeps {
        store: Arc::clone(&store) as _,
        clock: Arc::clone(&clock) as _,
        tabs: Arc::new(MemoryTabs::default()),
        settings: Some(Arc::clone(&settings)),
        git_config: None,
    }));
    profiles.load(&o).await.expect("profiles");
    let notifications = Arc::new(NotificationService::new(
        Arc::clone(&settings),
        Arc::clone(&clock) as _,
    ));
    let refs = Arc::new(RefsService::default());
    let search = Arc::new(
        SearchIndex::new(SearchIndexOptions {
            providers: vec![
                branch_provider(Arc::clone(&refs) as _),
                tag_provider(Arc::clone(&refs) as _),
                file_provider(FileProviderOptions::default()),
                repo_provider(Arc::clone(&registry) as Arc<dyn RegistryView>),
            ],
            clock: Some(Arc::clone(&clock) as _),
            max_entries_per_segment: None,
        })
        .expect("search index"),
    );
    let stop = CancellationToken::new();
    {
        let search = Arc::clone(&search);
        let cancel = stop.clone();
        spawn(Box::pin(async move { search.run(cancel).await }));
    }
    let authors = Arc::new(AuthorIndex::default());
    let pty = FakePtyPort::new();
    let mut term_deps = TerminalServiceDeps::new(
        Arc::clone(&pty) as _,
        ShellSpec {
            executable: "/bin/sh".into(),
            args: Vec::new(),
        },
        Arc::clone(&clock) as _,
    );
    term_deps.close_grace = Some(std::time::Duration::from_millis(20));
    let terminal = Arc::new(TerminalService::new(term_deps));

    let services = ProductivityServices {
        blame: Some(blame as _),
        search: Some(Arc::clone(&search)),
        authors: Some(authors),
        settings: Some(Arc::clone(&settings)),
        profiles: Some(Arc::clone(&profiles)),
        workspaces: Some(Arc::clone(&workspaces.workspaces)),
        inbox: Some(Arc::clone(&workspaces) as _),
        wip: Some(Arc::clone(&workspaces) as _),
        files: Some(files as _),
        terminal: Some(Arc::clone(&terminal)),
        notifications: Some(notifications),
        folders: Some(Arc::clone(&workspaces) as _),
    };

    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&registry) as Arc<dyn ReadRegistry>,
                Arc::clone(&clock) as _,
                "0.6.0-test",
            )),
            productivity_methods(ProductivityDeps {
                services,
                sessions: Arc::clone(&registry) as Arc<dyn ProductivitySessions>,
            }),
        ],
        clock: Arc::clone(&clock) as _,
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let (c, s) = pair(kind);
    let attachment = server.attach(s);
    let client = ApiClient::new(c, ApiClientOptions::new(Arc::clone(spawn)));
    let events: Received = Arc::default();
    let subscription = {
        let into = Arc::clone(&events);
        let names: HashSet<&'static str> = PRODUCTIVITY_EVENT_NAMES.iter().copied().collect();
        client.on_any(move |e| {
            if names.contains(e.name.as_str()) {
                lock(&into).push(e.clone());
            }
        })
    };
    let opened = client
        .call::<methods::ReposOpen>(
            ReposOpenParams {
                path: stack.local.repo.path().to_string_lossy().into_owned(),
                visibility: None,
            },
            &ApiCallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("repos.open: {:?} {}", e.code, e.message.fallback));
    ProductivityRig {
        stack,
        server,
        client,
        repo_id: opened.repo_id,
        workspaces,
        settings,
        search,
        terminal,
        pty,
        others: extra,
        scratch,
        events,
        profiles,
        engines,
        stop,
        _subscription: subscription,
        _handlers: handlers,
        _attachment: attachment,
    }
}

/// Runs `flow` once over each transport kind, each on a fresh stack in a fresh environment.
pub(crate) fn each_transport<F, Fut>(flow: F)
where
    F: Fn(IsolatedGitEnv, TransportKind, Spawner) -> Fut,
    Fut: Future<Output = ()>,
{
    for kind in TRANSPORT_KINDS {
        super::run(|spawn| flow(IsolatedGitEnv::new(), kind, spawn));
    }
}

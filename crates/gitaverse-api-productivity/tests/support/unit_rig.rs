//! Unit-test rig (port of `__fixtures__/unit-rig.ts`): an `ApiServer` with the read group and
//! the productivity group over real in-memory services (settings, profiles, notifications,
//! search, authors, workspaces, terminal over a fake pty) and scripted fakes (blame, working
//! files, inbox, WIP), and clients over the in-process transport.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner, Transport, methods,
    read_methods,
};
use gitaverse_api_productivity::{
    PRODUCTIVITY_EVENT_NAMES, ProductivityDeps, ProductivityServices, ProductivitySessions,
    productivity_methods,
};
use gitaverse_application::{
    AuthorIndex, FolderReposDeps, FolderReposService, ListEntries, ListProviderOptions,
    NotificationService, OpenTab, ProfileService, ProfileServiceDeps, SearchEntry, SearchIndex,
    SearchIndexOptions, SearchKind, SettingsService, SettingsServiceDeps, StatusReader,
    StatusService, TabsStore, TerminalService, TerminalServiceDeps, WorkspaceService,
    WorkspaceServiceDeps, WorkspaceSessions, list_provider,
};
use gitaverse_application_testing::{TestSession, TestSessionOptions, create_test_session};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Release, Result};
use gitaverse_ports::{FileSystemPort, Platform, ShellSpec};
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions, files};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore, InMemoryFileSystem, RecordingLogger};

use super::fake_pty::FakePtyPort;
use super::fakes::{FakeBlame, FakeFetch, FakeFiles, FakeInbox, FakeSessions, FakeWip};
use super::{Received, lock};

/// In-memory `TabsStore` (TS `MemoryTabs`).
#[derive(Default)]
pub(crate) struct MemoryTabs {
    tabs: Mutex<Vec<OpenTab>>,
}

impl TabsStore for MemoryTabs {
    fn list(&self) -> Vec<OpenTab> {
        lock(&self.tabs).clone()
    }

    fn set<'a>(&'a self, tabs: &'a [OpenTab], _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        *lock(&self.tabs) = tabs.to_vec();
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Services a rig leaves out (TS `omit`); their methods answer `Unsupported`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Omit {
    Blame,
    Search,
    Authors,
    Settings,
    Profiles,
    Workspaces,
    Inbox,
    Wip,
    Files,
    Terminal,
    Notifications,
    Folders,
}

/// Options of [`boot_unit`] (TS `UnitOptions`).
#[derive(Default)]
pub(crate) struct UnitOptions {
    pub(crate) omit: Vec<Omit>,
    pub(crate) search_entries: Option<Vec<SearchEntry>>,
}

/// A connection with the events it received.
pub(crate) struct Connection {
    pub(crate) client: ApiClient,
    pub(crate) events: Received,
    _subscription: Release,
}

/// The booted unit rig (TS `UnitRig`).
pub(crate) struct UnitRig {
    pub(crate) session: TestSession,
    pub(crate) server: ApiServer,
    pub(crate) client: ApiClient,
    pub(crate) repo_id: String,
    pub(crate) logger: RecordingLogger,
    pub(crate) clock: FakeClock,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) settings: Arc<SettingsService>,
    pub(crate) profiles: Arc<ProfileService>,
    pub(crate) notifications: Arc<NotificationService>,
    pub(crate) search: Arc<SearchIndex>,
    pub(crate) authors: Arc<AuthorIndex>,
    pub(crate) workspaces: Arc<WorkspaceService>,
    pub(crate) terminal: Arc<TerminalService>,
    pub(crate) blame: Arc<FakeBlame>,
    pub(crate) files: Arc<FakeFiles>,
    pub(crate) inbox: Arc<FakeInbox>,
    pub(crate) wip: Arc<FakeWip>,
    pub(crate) pty: Arc<FakePtyPort>,
    pub(crate) workspace_sessions: Arc<FakeSessions>,
    /// Repositories in a folder, over `fs` and `workspace_sessions`.
    pub(crate) folders: Arc<FolderReposService>,
    pub(crate) fetch: Arc<FakeFetch>,
    /// Events the first client received, in order.
    pub(crate) events: Received,
    /// The deps the group was built with (for `bridge_events` tests).
    pub(crate) deps: ProductivityDeps,
    spawn: Spawner,
    stop: CancellationToken,
    first: Connection,
    connections: Mutex<Vec<Connection>>,
    attachments: Mutex<Vec<Release>>,
}

fn connect(server: &ApiServer, spawn: &Spawner, attachments: &Mutex<Vec<Release>>) -> Connection {
    let (c, s) = InProcessTransport::pair();
    lock(attachments).push(server.attach(s as Arc<dyn Transport>));
    let client = ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    );
    let events: Received = Arc::default();
    let into = Arc::clone(&events);
    let names: HashSet<&'static str> = PRODUCTIVITY_EVENT_NAMES.iter().copied().collect();
    let subscription = client.on_any(move |e| {
        if names.contains(e.name.as_str()) {
            lock(&into).push(e.clone());
        }
    });
    Connection {
        client,
        events,
        _subscription: subscription,
    }
}

impl UnitRig {
    /// Another connection; it did not open the repository (TS `connect`).
    pub(crate) fn connect(&self) -> (ApiClient, Received) {
        let c = connect(&self.server, &self.spawn, &self.attachments);
        let out = (c.client.clone(), Arc::clone(&c.events));
        lock(&self.connections).push(c);
        out
    }

    /// The registry's session (the one `repos.open` returned).
    pub(crate) fn session_id(&self) -> gitaverse_domain::RepoId {
        self.session.session.id.clone()
    }

    /// Tears everything down (TS `dispose`).
    pub(crate) async fn dispose(&self) {
        self.first.client.dispose();
        for c in lock(&self.connections).iter() {
            c.client.dispose();
        }
        self.server.dispose().await;
        self.terminal.dispose().await;
        self.search.dispose();
        self.settings.dispose();
        self.profiles.dispose();
        self.workspaces.dispose();
        self.stop.cancel();
        self.session.dispose().await;
    }
}

fn default_entries() -> Vec<SearchEntry> {
    vec![
        SearchEntry::new(SearchKind::Setting, "ui.theme", "Theme").with_detail("Appearance"),
        SearchEntry::new(SearchKind::Setting, "ui.avatars", "Avatars"),
    ]
}

/// Boots the rig (TS `bootUnit`).
pub(crate) async fn boot_unit(spawn: &Spawner, options: UnitOptions) -> UnitRig {
    let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/repo".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("a.txt", "a\n")]))
    .build();
    let session = create_test_session(TestSessionOptions {
        read_model: Some(data.into()),
        ..TestSessionOptions::default()
    })
    .await
    .expect("test session");
    let clock = FakeClock::new();
    let logger = RecordingLogger::new();
    let store = Arc::new(InMemoryDocumentStore::new());
    let fs = Arc::new(InMemoryFileSystem::new());
    let workspace_sessions = Arc::new(FakeSessions::default());
    let pty = FakePtyPort::new();
    let fetch = Arc::new(FakeFetch::default());
    let o = CallOptions::default();

    let settings = Arc::new(SettingsService::new(SettingsServiceDeps {
        store: Arc::clone(&store) as _,
        clock: Arc::new(clock.clone()),
        platform: Platform::Linux,
        known_commands: None,
    }));
    let profiles = Arc::new(ProfileService::new(ProfileServiceDeps {
        store: Arc::clone(&store) as _,
        clock: Arc::new(clock.clone()),
        tabs: Arc::new(MemoryTabs::default()),
        settings: Some(Arc::clone(&settings)),
        git_config: None,
    }));
    let notifications = Arc::new(NotificationService::new(
        Arc::clone(&settings),
        Arc::new(clock.clone()),
    ));
    let entries = options.search_entries.unwrap_or_else(default_entries);
    let search = Arc::new(
        SearchIndex::new(SearchIndexOptions {
            providers: vec![
                list_provider(ListProviderOptions {
                    name: "test.settings".to_owned(),
                    kind: SearchKind::Setting,
                    entries: ListEntries::Sync(Arc::new(move |_| entries.clone())),
                    subscribe: None,
                }),
                list_provider(ListProviderOptions {
                    name: "test.profiles".to_owned(),
                    kind: SearchKind::Profile,
                    entries: ListEntries::Sync(Arc::new(|_| {
                        vec![SearchEntry::new(
                            SearchKind::Profile,
                            "work",
                            "Work profile",
                        )]
                    })),
                    subscribe: None,
                }),
            ],
            clock: Some(Arc::new(clock.clone())),
            max_entries_per_segment: None,
        })
        .expect("search index"),
    );
    let authors = Arc::new(AuthorIndex::default());
    let mut ws_deps = WorkspaceServiceDeps::new(
        Arc::clone(&store) as _,
        Arc::new(clock.clone()),
        Arc::clone(&fs) as Arc<dyn FileSystemPort>,
    );
    ws_deps.sessions = Some(WorkspaceSessions::new(Arc::clone(&workspace_sessions) as _));
    ws_deps.fetch = Some(Arc::clone(&fetch) as _);
    let workspaces = Arc::new(WorkspaceService::new(ws_deps));
    let mut term_deps = TerminalServiceDeps::new(
        Arc::clone(&pty) as _,
        ShellSpec {
            executable: "/bin/sh".into(),
            args: Vec::new(),
        },
        Arc::new(clock.clone()),
    );
    term_deps.close_grace = Some(std::time::Duration::from_millis(10));
    let terminal = Arc::new(TerminalService::new(term_deps));
    let blame = Arc::new(FakeBlame::default());
    let files = Arc::new(FakeFiles::default());
    let inbox = Arc::new(FakeInbox::default());
    let wip = Arc::new(FakeWip::default());
    let folders = Arc::new(FolderReposService::new(FolderReposDeps {
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        sessions: WorkspaceSessions::new(Arc::clone(&workspace_sessions) as _),
        status: Arc::new(StatusService::default()) as Arc<dyn StatusReader>,
        home: None,
        concurrency: None,
    }));

    settings.load(&o).await.expect("settings");
    profiles.load(&o).await.expect("profiles");
    workspaces.load(&o).await.expect("workspaces");

    // The index lists its providers in the background (a host spawns `run`).
    let stop = CancellationToken::new();
    {
        let search = Arc::clone(&search);
        let cancel = stop.clone();
        spawn(Box::pin(async move { search.run(cancel).await }));
    }
    search.when_idle().await;

    let omitted: HashSet<Omit> = options.omit.into_iter().collect();
    let keep = |o: Omit| !omitted.contains(&o);
    let services = ProductivityServices {
        blame: keep(Omit::Blame).then(|| Arc::clone(&blame) as _),
        search: keep(Omit::Search).then(|| Arc::clone(&search)),
        authors: keep(Omit::Authors).then(|| Arc::clone(&authors)),
        settings: keep(Omit::Settings).then(|| Arc::clone(&settings)),
        profiles: keep(Omit::Profiles).then(|| Arc::clone(&profiles)),
        workspaces: keep(Omit::Workspaces).then(|| Arc::clone(&workspaces)),
        inbox: keep(Omit::Inbox).then(|| Arc::clone(&inbox) as _),
        wip: keep(Omit::Wip).then(|| Arc::clone(&wip) as _),
        files: keep(Omit::Files).then(|| Arc::clone(&files) as _),
        terminal: keep(Omit::Terminal).then(|| Arc::clone(&terminal)),
        notifications: keep(Omit::Notifications).then(|| Arc::clone(&notifications)),
        folders: keep(Omit::Folders).then(|| Arc::clone(&folders) as _),
    };
    let deps = ProductivityDeps {
        services,
        sessions: Arc::clone(&session.registry) as Arc<dyn ProductivitySessions>,
    };
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&session.registry) as Arc<dyn ReadRegistry>,
                Arc::new(session.clock.clone()),
                "0.6.0-unit",
            )),
            productivity_methods(deps.clone()),
        ],
        clock: Arc::new(session.clock.clone()),
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let attachments = Mutex::new(Vec::new());
    let first = connect(&server, spawn, &attachments);
    let opened = first
        .client
        .call::<methods::ReposOpen>(
            ReposOpenParams {
                path: "/repo".to_owned(),
                visibility: None,
            },
            &ApiCallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("repos.open failed: {:?}", e.code));
    UnitRig {
        repo_id: opened.repo_id,
        client: first.client.clone(),
        events: Arc::clone(&first.events),
        session,
        server,
        logger,
        clock,
        fs,
        settings,
        profiles,
        notifications,
        search,
        authors,
        workspaces,
        terminal,
        blame,
        files,
        inbox,
        wip,
        pty,
        workspace_sessions,
        folders,
        fetch,
        deps,
        spawn: Arc::clone(spawn),
        stop,
        first,
        connections: Mutex::new(Vec::new()),
        attachments,
    }
}

/// Boots the rig with the default options.
pub(crate) async fn boot(spawn: &Spawner) -> UnitRig {
    boot_unit(spawn, UnitOptions::default()).await
}

/// Boots the rig without the `omit` services.
pub(crate) async fn boot_without(spawn: &Spawner, omit: &[Omit]) -> UnitRig {
    boot_unit(
        spawn,
        UnitOptions {
            omit: omit.to_vec(),
            ..UnitOptions::default()
        },
    )
    .await
}

/// Seeds `.git` markers so each path is a repository (TS `seedRepos`).
pub(crate) fn seed_repos(fs: &InMemoryFileSystem, paths: &[&str]) {
    for p in paths {
        fs.seed([(format!("{p}/.git/HEAD"), "ref: refs/heads/main\n")]);
    }
}

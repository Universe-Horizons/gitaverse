//! Port of `src/__fixtures__/unit-rig.ts`: an `ApiServer` with the read group and the hosting
//! group over the real integration services (`create_integration_services`) on a fake hosting
//! world, an in-memory repository session, fake remote/fetch/branch/worktree facades and
//! clients over the in-process transport. Nothing touches git, the file system or the network.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner, Transport, methods,
    read_methods,
};
use gitaverse_api_hosting::{
    HOSTING_EVENT_NAMES, HostingApiServices, HostingDeps, HostingSessions, hosting_methods,
};
use gitaverse_application::{
    BranchCommands, BranchCreateRequest, BranchCreateResult, CheckoutHead, CheckoutHeadKind,
    CheckoutRequest, CheckoutResult, CommandResult, ConnectAccountRequest, FetchCallOptions,
    FetchOutcome, FetchRequest, IntegrationServices, IntegrationServicesDeps, OAuthClient,
    RemoteAddRequest, RemoteCommands, RemoteFetcher, RemoteLister, RepositorySession, RunOptions,
    SetUpstreamResult, WorktreeAddRequest, WorktreeAddResult, WorktreeCommands,
    create_integration_services,
};
use gitaverse_application_testing::{TestSession, TestSessionOptions, create_test_session};
use gitaverse_kernel::{BoxFuture, CallOptions, Release, Result, Secret};
use gitaverse_ports::{FetchRemotes, HostedRepoId, OAuthEndpoints, Remote};
use gitaverse_testing::read_model::{ScenarioBuilder, files};
use gitaverse_testing::{FakeHttpClient, InMemoryDocumentStore, RecordingLogger};
use serde_json::{Value, json};

use super::fake_hosting::{FakeFactoryOptions, FakeHostingWorld, fake_provider_factory};
use super::fakes::{FakeLoopback, MemoryCredentialStore, SequenceRandom, lock};

/// Obviously fake tokens.
pub const ANN_TOKEN: &str = "fake-token-ann-0001";
pub const BOB_TOKEN: &str = "fake-token-bob-0002";

pub const HOST: &str = "fake.example";
pub const ORIGIN_URL: &str = "https://fake.example/acme/app.git";

/// `acme/app` on the fake host.
pub fn base_id() -> HostedRepoId {
    HostedRepoId {
        host: HOST.into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

/// `base_id` as the wire JSON.
pub fn base_id_json() -> Value {
    json!({ "host": HOST, "owner": "acme", "name": "app" })
}

/// The account id of `login` on the fake host.
pub fn account_id_of(login: &str) -> String {
    format!("fake:{HOST}:{login}")
}

/// The OAuth endpoints of the fake provider.
pub fn oauth_endpoints() -> OAuthEndpoints {
    OAuthEndpoints {
        authorize_url: format!("https://{HOST}/login/oauth/authorize"),
        token_url: format!("https://{HOST}/login/oauth/access_token"),
        device_authorization_url: Some(format!("https://{HOST}/login/device/code")),
        scopes: vec!["repo".into(), "read:user".into()],
        scope_separator: None,
        pkce: None,
    }
}

/// One call a fake facade received.
#[derive(Debug, Clone, PartialEq)]
pub struct FacadeCall {
    pub method: String,
    pub args: Vec<Value>,
}

/// Replaces members of the services the group sees (scripted fakes).
pub type Override = Box<dyn FnOnce(&Arc<IntegrationServices>, &mut HostingApiServices)>;

/// Options of [`boot_unit`].
pub struct UnitOptions {
    pub limits: ApiLimits,
    /// Connect the account of `ann` before the test (default true).
    pub account: bool,
    /// The URL of the repository's `origin` remote (`None`: no remote).
    pub remote_url: Option<String>,
    pub override_services: Option<Override>,
}

impl Default for UnitOptions {
    fn default() -> Self {
        Self {
            limits: ApiLimits::default(),
            account: true,
            remote_url: Some(ORIGIN_URL.to_owned()),
            override_services: None,
        }
    }
}

impl UnitOptions {
    pub fn no_account() -> Self {
        Self {
            account: false,
            ..Self::default()
        }
    }
}

/// The fake remote, fetch, branch and worktree facades (they return minimal values).
#[derive(Default)]
pub struct Facades {
    pub remotes: Mutex<Vec<Remote>>,
    pub calls: Mutex<Vec<FacadeCall>>,
    n: AtomicUsize,
}

impl Facades {
    fn result<V>(&self, value: V) -> CommandResult<V> {
        let n = self.n.fetch_add(1, Ordering::SeqCst) + 1;
        CommandResult {
            op_id: format!("fake-op-{n}"),
            value,
            warnings: Vec::new(),
            journal_entry_id: Some(format!("fake-journal-{n}")),
        }
    }

    fn log(&self, method: &str, args: Vec<Value>) {
        lock(&self.calls).push(FacadeCall {
            method: method.to_owned(),
            args,
        });
    }
}

impl RemoteLister for Facades {
    fn list<'a>(
        &'a self,
        _session: &'a RepositorySession,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        let remotes = lock(&self.remotes).clone();
        Box::pin(async move { Ok(remotes) })
    }
}

impl RemoteCommands for Facades {
    fn add<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        Box::pin(async move {
            self.log(
                "remotes.add",
                vec![json!({ "name": req.name, "url": req.url })],
            );
            let r = Remote {
                name: req.name.clone(),
                fetch_url: Some(req.url.clone()),
                push_urls: vec![req.url.clone()],
                fetch_refspecs: Vec::new(),
                credentials_in_url: false,
            };
            lock(&self.remotes).push(r.clone());
            Ok(self.result(r))
        })
    }

    fn remove<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        name: &'a str,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log("remotes.remove", vec![json!(name)]);
            lock(&self.remotes).retain(|r| r.name != name);
            Ok(())
        })
    }
}

impl RemoteFetcher for Facades {
    fn fetch<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        _o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        Box::pin(async move {
            let names = match &req.remotes {
                Some(FetchRemotes::Names(n)) => n.clone(),
                _ => Vec::new(),
            };
            self.log("fetch.fetch", vec![json!({ "remotes": names })]);
            Ok(FetchOutcome {
                remotes: FetchRemotes::Names(names),
                updates: Vec::new(),
                journal_entry_id: None,
                warnings: Vec::new(),
            })
        })
    }
}

impl BranchCommands for Facades {
    fn create<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        name: &'a str,
        opts: &'a BranchCreateRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<BranchCreateResult>>> {
        Box::pin(async move {
            let mut o = serde_json::Map::new();
            if let Some(s) = &opts.start_point {
                o.insert("startPoint".into(), json!(s));
            }
            if opts.force {
                o.insert("force".into(), json!(true));
            }
            if opts.track {
                o.insert("track".into(), json!(true));
            }
            self.log("branches.create", vec![json!(name), Value::Object(o)]);
            Ok(self.result(BranchCreateResult {
                ref_name: format!("refs/heads/{name}"),
                oid: "1".repeat(40),
                previous: None,
                upstream: None,
            }))
        })
    }

    fn checkout<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        target: &'a str,
        opts: &'a CheckoutRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<CheckoutResult>>> {
        Box::pin(async move {
            let mut o = serde_json::Map::new();
            o.insert("policy".into(), serde_json::to_value(opts.policy).unwrap());
            if let Some(b) = &opts.create_branch {
                o.insert("createBranch".into(), json!(b));
            }
            if opts.detach {
                o.insert("detach".into(), json!(true));
            }
            self.log("branches.checkout", vec![json!(target), Value::Object(o)]);
            Ok(self.result(CheckoutResult {
                head: CheckoutHead {
                    kind: CheckoutHeadKind::Branch,
                    ref_name: Some(format!(
                        "refs/heads/{}",
                        opts.create_branch.as_deref().unwrap_or(target)
                    )),
                    oid: "1".repeat(40),
                },
                created: opts.create_branch.clone(),
                stash_left: None,
            }))
        })
    }

    fn set_upstream<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        branch: &'a str,
        upstream: Option<&'a str>,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<SetUpstreamResult>>> {
        Box::pin(async move {
            self.log("branches.setUpstream", vec![json!(branch), json!(upstream)]);
            Ok(self.result(SetUpstreamResult {
                branch: format!("refs/heads/{branch}"),
                previous: None,
                upstream: upstream.map(str::to_owned),
            }))
        })
    }
}

impl WorktreeCommands for Facades {
    fn add<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        opts: &'a WorktreeAddRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WorktreeAddResult>>> {
        Box::pin(async move {
            self.log("worktrees.add", vec![json!({ "path": opts.path })]);
            Ok(self.result(WorktreeAddResult {
                path: opts.path.clone(),
                head: None,
                branch: None,
                created_branch: None,
                problem: None,
            }))
        })
    }
}

/// The booted unit rig (TS `UnitRig`).
pub struct UnitRig {
    pub world: FakeHostingWorld,
    pub http: Arc<FakeHttpClient>,
    pub tokens: Arc<MemoryCredentialStore>,
    pub loopback: Arc<FakeLoopback>,
    pub session: TestSession,
    pub services: Arc<IntegrationServices>,
    pub server: ApiServer,
    pub client: ApiClient,
    pub logger: RecordingLogger,
    pub repo_id: String,
    pub facades: Arc<Facades>,
    /// Events the first client received, in order (name and JSON payload).
    pub events: Arc<Mutex<Vec<(String, Value)>>>,
    spawn: Spawner,
    clients: Mutex<Vec<ApiClient>>,
    attachments: Mutex<Vec<Release>>,
    _listener: Release,
    _log_guard: tracing::subscriber::DefaultGuard,
}

impl UnitRig {
    /// Another connection that did not open the repository.
    pub fn connect(&self) -> ApiClient {
        connect(&self.server, &self.spawn, &self.attachments, &self.clients)
    }

    /// The events received so far.
    pub fn events(&self) -> Vec<(String, Value)> {
        lock(&self.events).clone()
    }

    /// Whether an event named `name` arrived.
    pub fn saw(&self, name: &str) -> bool {
        lock(&self.events).iter().any(|(n, _)| n == name)
    }

    /// The payload of the first event named `name`.
    pub fn payload_of(&self, name: &str) -> Option<Value> {
        lock(&self.events)
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, p)| p.clone())
    }

    /// Everything a client or a log could have seen, as one string (TS `everything()`).
    pub fn everything(&self) -> String {
        format!("{:?} {:?}", self.events(), self.logger.records())
    }

    /// The remotes the fake remote facade lists (mutable).
    pub fn push_remote(&self, name: &str, url: &str) {
        lock(&self.facades.remotes).push(Remote {
            name: name.to_owned(),
            fetch_url: Some(url.to_owned()),
            push_urls: Vec::new(),
            fetch_refspecs: Vec::new(),
            credentials_in_url: false,
        });
    }

    /// Calls of the fake facades.
    pub fn facade_calls(&self) -> Vec<FacadeCall> {
        lock(&self.facades.calls).clone()
    }

    /// Calls a method of the group with JSON parameters.
    pub async fn call(&self, method: &str, params: Value) -> super::Reply {
        super::call_json(&self.client, method, params).await
    }

    /// Calls a repository method (adds the open repository's id).
    pub async fn on_repo(&self, method: &str, params: Value) -> super::Reply {
        let mut p = params;
        p.as_object_mut()
            .expect("an object")
            .insert("repoId".into(), json!(self.repo_id));
        self.call(method, p).await
    }

    /// Tears everything down.
    pub async fn dispose(&self) {
        for c in lock(&self.clients).iter() {
            c.dispose();
        }
        self.server.dispose().await;
        self.services.dispose();
        self.session.dispose().await;
    }
}

fn connect(
    server: &ApiServer,
    spawn: &Spawner,
    attachments: &Mutex<Vec<Release>>,
    clients: &Mutex<Vec<ApiClient>>,
) -> ApiClient {
    let (c, s) = InProcessTransport::pair();
    lock(attachments).push(server.attach(s as Arc<dyn Transport>));
    let client = ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    );
    lock(clients).push(client.clone());
    client
}

/// Boots the rig (TS `bootUnit`).
pub async fn boot_unit(spawn: &Spawner, o: UnitOptions) -> UnitRig {
    let logger = RecordingLogger::new();
    let log_guard = logger.install();
    let world = FakeHostingWorld::new(HOST);
    world
        .add_user("ann", ANN_TOKEN, Some("Ann A"))
        .add_user("bob", BOB_TOKEN, None);
    world.add_repo("acme", "app", |r| r.description = "The app".into());
    let factory = fake_provider_factory(
        &world,
        FakeFactoryOptions {
            oauth: Some(oauth_endpoints()),
            ..FakeFactoryOptions::default()
        },
    );
    let http = Arc::new(FakeHttpClient::new());
    let tokens = Arc::new(MemoryCredentialStore::default());
    let loopback = Arc::new(FakeLoopback::new());
    let data = ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "a\n")]))
        .build();
    let session = create_test_session(TestSessionOptions {
        read_model: Some(data.into()),
        ..TestSessionOptions::default()
    })
    .await
    .expect("test session");
    let facades = Arc::new(Facades::default());
    if let Some(url) = &o.remote_url {
        lock(&facades.remotes).push(Remote {
            name: "origin".into(),
            fetch_url: Some(url.clone()),
            push_urls: vec![url.clone()],
            fetch_refspecs: vec!["+refs/heads/*:refs/remotes/origin/*".into()],
            credentials_in_url: false,
        });
    }
    let services = Arc::new(
        create_integration_services(&IntegrationServicesDeps {
            http: Arc::clone(&http) as _,
            clock: Arc::new(session.clock.clone()),
            store: Arc::new(InMemoryDocumentStore::new()),
            tokens: Arc::clone(&tokens) as _,
            random: Arc::new(SequenceRandom::default()),
            oauth_clients: Some(Arc::new(|provider_id: &str, _host: &str| {
                (provider_id == "fake").then(|| OAuthClient {
                    client_id: "fake-client-id".into(),
                    client_secret: None,
                })
            })),
            loopback: Some(Arc::clone(&loopback) as _),
            remotes: Arc::clone(&facades) as _,
            fetch: Arc::clone(&facades) as _,
            branches: Arc::clone(&facades) as _,
            worktrees: Arc::clone(&facades) as _,
            ref_fetcher: None,
            providers: vec![factory],
            breaker: None,
            oauth_timeout: None,
        })
        .expect("integration services"),
    );
    if o.account {
        services
            .accounts
            .connect(
                &ConnectAccountRequest::new("fake", Secret::new(ANN_TOKEN)),
                &CallOptions::default(),
            )
            .await
            .unwrap_or_else(|e| panic!("rig: connect failed: {}", e.code()));
    }
    // Setup calls (the account's sign-in) are not part of any test's expectations.
    world.clear_calls();
    let mut seen = HostingApiServices::from_integration(&services);
    if let Some(change) = o.override_services {
        change(&services, &mut seen);
    }
    let clock = Arc::new(session.clock.clone());
    let read = read_methods(ReadDeps::new(
        Arc::clone(&session.registry) as Arc<dyn ReadRegistry>,
        Arc::clone(&clock) as _,
        "0.5.0-unit",
    ));
    let hosting = hosting_methods(HostingDeps {
        services: seen,
        sessions: Arc::clone(&session.registry) as Arc<dyn HostingSessions>,
    });
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![read, hosting],
        clock: clock as _,
        limits: o.limits,
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let attachments = Mutex::new(Vec::new());
    let clients = Mutex::new(Vec::new());
    let client = connect(&server, spawn, &attachments, &clients);
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let listener = client.on_any(move |e| {
        if HOSTING_EVENT_NAMES.contains(&e.name.as_str()) {
            lock(&sink).push((e.name.clone(), e.payload.to_json().expect("payload")));
        }
    });
    let path = session
        .read_model
        .as_ref()
        .and_then(|m| m.data().repo.worktree.clone())
        .map_or_else(|| "/repo".to_owned(), |w| w.to_string());
    let opened = client
        .call::<methods::ReposOpen>(
            ReposOpenParams {
                path,
                visibility: None,
            },
            &ApiCallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("repos.open failed: {:?}", e.code));
    UnitRig {
        world,
        http,
        tokens,
        loopback,
        session,
        services,
        server,
        client,
        logger,
        repo_id: opened.repo_id,
        facades,
        events,
        spawn: Arc::clone(spawn),
        clients,
        attachments,
        _listener: listener,
        _log_guard: log_guard,
    }
}

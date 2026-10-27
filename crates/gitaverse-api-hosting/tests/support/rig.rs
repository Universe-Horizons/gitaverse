//! Port of `src/__fixtures__/rig.ts`: the real stack on a real temporary repository
//! (`open_remote_stack` of `gitaverse-application-testing`: real git CLI engine, command
//! pipeline and remote services; `create_integration_services` over an in-memory hosting
//! world) served through an `ApiServer` with the read and hosting groups, with a client over
//! each transport. The hosted URL `https://fake.example/acme/app.git` is rewritten to local
//! bare repositories with `url.<path>.insteadOf`, so nothing leaves the machine and no network
//! is touched; the OAuth loopback and the token endpoint are fakes.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    ChannelTransport, InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner,
    Transport, methods, read_methods,
};
use gitaverse_api_hosting::{
    HOSTING_EVENT_NAMES, HostingApiServices, HostingDeps, HostingSessions, hosting_methods,
};
use gitaverse_application::{
    IntegrationServices, IntegrationServicesDeps, OAuthClient, create_integration_services,
    remote_port_ref_fetcher,
};
use gitaverse_application_testing::real_clock;
use gitaverse_application_testing::remote::{
    RemoteStack, RemoteStackOptions, open_remote_stack, other_clone,
};
use gitaverse_git_fixtures::{
    CommitOptions, GitCallOptions, IsolatedGitEnv, RemoteOptions, RepoFixture,
};
use gitaverse_kernel::Release;
use gitaverse_ports::{HostedCiCheck, HostedCiState, HostedCiStatus, HostedRepoId};
use gitaverse_testing::{FakeHttpClient, InMemoryDocumentStore};
use serde_json::{Value, json};

use super::fake_hosting::{
    FakeFactoryOptions, FakeHostingWorld, fake_provider_factory, side_of, user,
};
use super::fakes::{FakeLoopback, MemoryCredentialStore, SequenceRandom, lock};
use super::unit_rig::{ANN_TOKEN, HOST, ORIGIN_URL, base_id, oauth_endpoints};

/// The transports every flow runs through (TS `transportKinds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// Typed frames passed by reference (TS `in-process`).
    InProcess,
    /// JSON text frames over channels (TS `message-port`).
    Channel,
}

/// Every transport kind.
pub const TRANSPORT_KINDS: [TransportKind; 2] = [TransportKind::InProcess, TransportKind::Channel];

pub const FORK_URL: &str = "https://fake.example/bob/app.git";

pub fn fork_id() -> HostedRepoId {
    HostedRepoId {
        host: HOST.into(),
        owner: "bob".into(),
        name: "app".into(),
    }
}

/// Commits that exist on the "hosting service".
pub struct Shas {
    pub feature: String,
    pub fix: String,
    pub gone: String,
}

/// The booted stack (TS `HostingRig`).
pub struct HostingRig {
    pub stack: RemoteStack,
    pub services: Arc<IntegrationServices>,
    pub world: FakeHostingWorld,
    pub http: Arc<FakeHttpClient>,
    pub loopback: Arc<FakeLoopback>,
    pub tokens: Arc<MemoryCredentialStore>,
    pub server: ApiServer,
    pub client: ApiClient,
    pub repo_id: String,
    pub shas: Shas,
    /// The bare repository behind the fork `bob/app`.
    pub fork_path: String,
    /// Events the client received, in order.
    pub events: Arc<Mutex<Vec<(String, Value)>>>,
    pub kind: TransportKind,
    _attachment: Release,
    _listener: Release,
    _env: IsolatedGitEnv,
}

static FORKS: AtomicUsize = AtomicUsize::new(0);

impl HostingRig {
    /// `git` in the fixture environment in the repository, trimmed stdout.
    pub fn git(&self, args: &[&str]) -> String {
        self.stack.git_in(args, None)
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn branch(&self) -> String {
        self.git(&["symbolic-ref", "--short", "HEAD"])
    }

    /// The upstream of `b`, or an empty string.
    pub fn upstream_of(&self, b: &str) -> String {
        let r = self
            .stack
            .local
            .repo
            .git_with(
                &["rev-parse", "--abbrev-ref", &format!("{b}@{{upstream}}")],
                &GitCallOptions::expect_fail(),
            )
            .expect("git rev-parse");
        if r.code == 0 {
            String::from_utf8_lossy(&r.stdout).trim().to_owned()
        } else {
            String::new()
        }
    }

    pub fn remotes(&self) -> Vec<String> {
        self.git(&["remote"])
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// The events received so far.
    pub fn events(&self) -> Vec<(String, Value)> {
        lock(&self.events).clone()
    }

    pub fn saw(&self, name: &str) -> bool {
        lock(&self.events).iter().any(|(n, _)| n == name)
    }

    /// Calls a repository method (adds the repository id).
    pub async fn call(&self, method: &str, params: Value) -> super::Reply {
        let mut p = params;
        p.as_object_mut()
            .expect("an object")
            .insert("repoId".into(), json!(self.repo_id));
        super::call_json(&self.client, method, p).await
    }

    /// Calls a method without a repository.
    pub async fn call_app(&self, method: &str, params: Value) -> super::Reply {
        super::call_json(&self.client, method, params).await
    }

    /// Connects ann's account.
    pub async fn connect(&self) -> Value {
        super::must(
            self.call_app(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": ANN_TOKEN }),
            )
            .await,
        )
    }

    /// Undoes the last `n` journal entries.
    pub async fn undo(&self, n: usize) {
        for _ in 0..n {
            self.stack
                .undo()
                .await
                .unwrap_or_else(|e| panic!("undo: {}", e.message().fallback));
        }
    }

    /// Tears everything down.
    pub async fn dispose(self) {
        self.client.dispose();
        self.server.dispose().await;
        self.services.dispose();
        self.stack.dispose().await;
    }
}

/// Boots a repository whose `origin` is `https://fake.example/acme/app.git` (a local bare
/// repository), with `feature` pushed there, a fork `bob/app` (another bare repository) with
/// `fix`, and `refs/pull/3/head` on origin for a pull request whose fork was deleted. The fake
/// world serves pull requests 1 (same repository), 2 (from the fork), 3 (deleted fork), issue
/// 42 and the user `ann`; no account is connected yet (TS `bootHosting`).
pub async fn boot_hosting(spawn: &Spawner, kind: TransportKind) -> HostingRig {
    let env = IsolatedGitEnv::new();
    let stack = open_remote_stack(
        RepoFixture::in_env(&env)
            .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .remote("origin", RemoteOptions::default()),
        RemoteStackOptions::default(),
    )
    .await;
    let origin_path = stack.bare("origin");
    let n = FORKS.fetch_add(1, Ordering::SeqCst) + 1;
    let fork_path = stack
        .local
        .repo
        .path()
        .parent()
        .expect("a parent directory")
        .join(format!("fork-bob-{n}.git"));
    let origin = origin_path.to_string_lossy().into_owned();
    let fork = fork_path.to_string_lossy().into_owned();
    stack.git_in(&["clone", "-q", "--bare", &origin, &fork], None);
    stack.git_in(
        &["config", &format!("url.{origin}.insteadOf"), ORIGIN_URL],
        None,
    );
    stack.git_in(
        &["config", &format!("url.{fork}.insteadOf"), FORK_URL],
        None,
    );
    stack.git_in(&["remote", "set-url", "origin", ORIGIN_URL], None);

    let (feature, gone, fix) = {
        let other = other_clone(&stack, &origin_path, "other");
        let feature = other.commit_and_push(&[("feature.txt", "f\n")], Some("refs/heads/feature"));
        other.git(&["checkout", "-q", "--detach", "origin/main"]);
        let gone = other.commit_and_push(&[("gone.txt", "g\n")], Some("refs/pull/3/head"));
        let bob = other_clone(&stack, &fork_path, "bob");
        let fix = bob.commit_and_push(&[("fix.txt", "x\n")], Some("refs/heads/fix"));
        (feature, gone, fix)
    };

    let world = FakeHostingWorld::new(HOST);
    world
        .add_user("ann", ANN_TOKEN, Some("Ann A"))
        .add_user("bob", "fake-token-bob-0002", None);
    world.add_repo("acme", "app", |r| r.https_clone_url = ORIGIN_URL.into());
    world.add_repo("bob", "app", |r| {
        r.fork = true;
        r.parent = Some(base_id());
        r.https_clone_url = FORK_URL.into();
    });
    let with = |sha: &str, url: Option<&str>, mut side: gitaverse_ports::HostedPrSide| {
        sha.clone_into(&mut side.sha);
        side.clone_url = url.map(str::to_owned);
        side
    };
    world.add_pull(
        &base_id(),
        Some(1),
        with(
            &feature,
            Some(ORIGIN_URL),
            side_of("feature", "0", Some(base_id())),
        ),
        |p| {
            p.title = "Same repo".into();
            p.author = user("ann");
        },
    );
    world.add_pull(
        &base_id(),
        Some(2),
        with(&fix, Some(FORK_URL), side_of("fix", "0", Some(fork_id()))),
        |p| {
            p.title = "From fork".into();
            p.author = user("bob");
        },
    );
    world.add_pull(
        &base_id(),
        Some(3),
        with(&gone, None, side_of("old", "0", None)),
        |p| {
            p.title = "Deleted fork".into();
            p.author = user("carol");
        },
    );
    world.add_issue(&base_id(), Some(42), |i| {
        i.title = "Crash on start".into();
        i.labels = vec!["bug".into()];
    });
    world.state().ci.insert(
        feature.clone(),
        HostedCiStatus {
            sha: feature.clone(),
            state: HostedCiState::Success,
            checks: vec![HostedCiCheck {
                name: "build".into(),
                state: HostedCiState::Success,
                url: Some("https://ci.example/1".into()),
                description: None,
            }],
            url: Some("https://ci.example/1".into()),
        },
    );

    let http = Arc::new(FakeHttpClient::new());
    let loopback = Arc::new(FakeLoopback::new());
    let tokens = Arc::new(MemoryCredentialStore::default());
    let services = Arc::new(
        create_integration_services(&IntegrationServicesDeps {
            http: Arc::clone(&http) as _,
            clock: Arc::new(real_clock()),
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
            remotes: Arc::new(stack.remote.remotes.clone()),
            fetch: Arc::clone(&stack.remote.fetch) as _,
            branches: Arc::new(stack.local.services.branch.clone()),
            worktrees: Arc::new(stack.local.services.worktree.clone()),
            ref_fetcher: Some(remote_port_ref_fetcher(Arc::clone(&stack.port))),
            providers: vec![fake_provider_factory(
                &world,
                FakeFactoryOptions {
                    oauth: Some(oauth_endpoints()),
                    ..FakeFactoryOptions::default()
                },
            )],
            breaker: None,
            oauth_timeout: None,
        })
        .expect("integration services"),
    );
    let clock = Arc::new(real_clock());
    let read = read_methods(ReadDeps::new(
        Arc::clone(&stack.local.sessions) as Arc<dyn ReadRegistry>,
        Arc::clone(&clock) as _,
        "0.5.0-test",
    ));
    let hosting = hosting_methods(HostingDeps {
        services: HostingApiServices::from_integration(&services),
        sessions: Arc::clone(&stack.local.sessions) as Arc<dyn HostingSessions>,
    });
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![read, hosting],
        clock: clock as _,
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let (c, s): (Arc<dyn Transport>, Arc<dyn Transport>) = match kind {
        TransportKind::InProcess => {
            let (c, s) = InProcessTransport::pair();
            (c, s)
        }
        TransportKind::Channel => {
            let (c, s) = ChannelTransport::pair();
            (c, s)
        }
    };
    let attachment = server.attach(s);
    let client = ApiClient::new(c, ApiClientOptions::new(Arc::clone(spawn)));
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let listener = client.on_any(move |e| {
        if HOSTING_EVENT_NAMES.contains(&e.name.as_str()) {
            lock(&sink).push((e.name.clone(), e.payload.to_json().expect("payload")));
        }
    });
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
    HostingRig {
        stack,
        services,
        world,
        http,
        loopback,
        tokens,
        server,
        client,
        repo_id: opened.repo_id,
        shas: Shas { feature, fix, gone },
        fork_path: fork,
        events,
        kind,
        _attachment: attachment,
        _listener: listener,
        _env: env,
    }
}

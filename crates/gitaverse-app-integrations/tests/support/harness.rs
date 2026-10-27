//! Port of `integrations/__fixtures__/harness.ts`: a fake hosting world wired to a real
//! registry and account service.

use std::sync::{Arc, Mutex};

use gitaverse_app_integrations::{
    AccountService, AccountServiceDeps, AccountTokenSource, CircuitBreakerOptions, HostingAccount,
    ProviderRegistry, ProviderRegistryDeps,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use gitaverse_ports::OAuthEndpoints;
use gitaverse_testing::{FakeClock, FakeHttpClient, InMemoryDocumentStore, RecordingLogger};

use super::fakes::{MemoryCredentialStore, lock};
use super::hosting::{FakeFactory, FakeFactoryOptions, FakeHostingWorld, fake_provider_factory};

/// Obviously fake tokens.
pub const ANN_TOKEN: &str = "fake-token-ann-0001";
pub const BOB_TOKEN: &str = "fake-token-bob-0002";

pub fn ann_token() -> Secret {
    Secret::new(ANN_TOKEN)
}

pub fn bob_token() -> Secret {
    Secret::new(BOB_TOKEN)
}

/// The account service seen by the registry (TS `late.accounts`); panics before it is set.
#[derive(Default)]
pub struct LateAccounts(pub Mutex<Option<AccountService>>);

impl AccountTokenSource for LateAccounts {
    fn token<'a>(
        &'a self,
        account: &'a HostingAccount,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        let accounts = lock(&self.0).clone().expect("harness not ready");
        Box::pin(async move { accounts.token(account, opts).await })
    }
}

/// The harness.
pub struct Harness {
    pub world: FakeHostingWorld,
    pub factory: Arc<FakeFactory>,
    pub clock: FakeClock,
    pub logger: RecordingLogger,
    pub store: Arc<InMemoryDocumentStore>,
    pub tokens: Arc<MemoryCredentialStore>,
    pub http: Arc<FakeHttpClient>,
    pub registry: ProviderRegistry,
    pub accounts: AccountService,
    _log_guard: tracing::subscriber::DefaultGuard,
}

/// Options of [`harness`].
#[derive(Default)]
pub struct HarnessOptions {
    pub host: Option<String>,
    pub oauth: Option<OAuthEndpoints>,
    pub breaker: Option<CircuitBreakerOptions>,
}

/// A world on `fake.example` with users ann and bob and repo acme/app.
pub fn harness(o: HarnessOptions) -> Harness {
    let world = FakeHostingWorld::new(o.host.as_deref().unwrap_or("fake.example"));
    world
        .add_user("ann", ANN_TOKEN, Some("Ann A"))
        .add_user("bob", BOB_TOKEN, None);
    world.add_repo("acme", "app", |_| {});
    let factory = fake_provider_factory(
        &world,
        FakeFactoryOptions {
            oauth: o.oauth,
            ..FakeFactoryOptions::default()
        },
    );
    let clock = FakeClock::new();
    let logger = RecordingLogger::new();
    let log_guard = logger.install();
    let store = Arc::new(InMemoryDocumentStore::new());
    let tokens = Arc::new(MemoryCredentialStore::default());
    let http = Arc::new(FakeHttpClient::new());
    let late = Arc::new(LateAccounts::default());
    let registry = ProviderRegistry::new(ProviderRegistryDeps {
        http: Arc::clone(&http) as _,
        clock: Arc::new(clock.clone()),
        token: Arc::clone(&late) as _,
        breaker: o.breaker,
    });
    registry
        .register(Arc::clone(&factory) as _)
        .unwrap()
        .detach();
    let accounts = AccountService::new(AccountServiceDeps {
        store: Arc::clone(&store) as _,
        tokens: Arc::clone(&tokens) as _,
        registry: registry.clone(),
        clock: Arc::new(clock.clone()),
        refresher: None,
        refresh_skew: None,
    });
    *lock(&late.0) = Some(accounts.clone());
    Harness {
        world,
        factory,
        clock,
        logger,
        store,
        tokens,
        http,
        registry,
        accounts,
        _log_guard: log_guard,
    }
}

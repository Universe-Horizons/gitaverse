//! The gateway over fakes: the key order, the key status, the no-key send, the single key
//! lookup per run (send and count never read the environment or the keychain), the Claude Code
//! backend without the keychain, the CLI error mapping and the key in no `Debug` text.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::block_on;
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message};
use gitaverse_ports::{
    Effort, ModelStopReason, ModelUsage, PathSeparator, Platform, SecretBackend, TextBlock,
};
use gitaverse_testing::{FakeEnv, FakeLanguageModel, InMemorySecretStore, ModelOutcome};

use super::*;
use crate::errors::analysis_reason;

const MODEL: &str = "claude-opus-5-5";

/// A sentinel key, built at run time so no credential shape sits in the source.
fn sentinel() -> String {
    ["gateway", "-sentinel", "-placeholder-value-", "4711"].concat()
}

/// An environment that counts its variable lookups.
struct CountingEnv {
    inner: FakeEnv,
    gets: AtomicUsize,
}

impl CountingEnv {
    fn new(key: Option<&str>) -> Self {
        let mut inner = FakeEnv::new();
        inner.set(KEY_ENV, key);
        Self {
            inner,
            gets: AtomicUsize::new(0),
        }
    }

    fn gets(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
}

impl EnvPort for CountingEnv {
    fn platform(&self) -> Platform {
        self.inner.platform()
    }

    fn cpu_count(&self) -> usize {
        self.inner.cpu_count()
    }

    fn get(&self, name: &str) -> Option<String> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.inner.get(name)
    }

    fn home_dir(&self) -> &Path {
        self.inner.home_dir()
    }

    fn app_data_dir(&self) -> &Path {
        self.inner.app_data_dir()
    }

    fn tmp_dir(&self) -> &Path {
        self.inner.tmp_dir()
    }

    fn path_separator(&self) -> PathSeparator {
        self.inner.path_separator()
    }

    fn inherited(&self) -> &BTreeMap<String, String> {
        self.inner.inherited()
    }
}

/// A keychain that counts its reads.
struct CountingSecrets {
    inner: InMemorySecretStore,
    gets: AtomicUsize,
}

impl CountingSecrets {
    fn new(inner: InMemorySecretStore) -> Self {
        Self {
            inner,
            gets: AtomicUsize::new(0),
        }
    }

    fn gets(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }
}

impl SecretStorePort for CountingSecrets {
    fn get<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.inner.get(service, account)
    }

    fn set<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
        value: &'a Secret,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.set(service, account, value)
    }

    fn delete<'a>(&'a self, service: &'a str, account: &'a str) -> BoxFuture<'a, Result<()>> {
        self.inner.delete(service, account)
    }

    fn backend(&self) -> BoxFuture<'_, SecretBackend> {
        self.inner.backend()
    }
}

struct Rig {
    api: Arc<FakeLanguageModel>,
    cli: Arc<FakeLanguageModel>,
    secrets: Arc<CountingSecrets>,
    env: Arc<CountingEnv>,
    gateway: ModelGateway,
}

/// A gateway with `env_key` in the environment and `stored` in the keychain.
fn rig_with(env_key: Option<&str>, stored: Option<&str>, keychain: InMemorySecretStore) -> Rig {
    if let Some(v) = stored {
        block_on(keychain.set(KEY_SERVICE, KEY_ACCOUNT, &Secret::new(v))).unwrap();
    }
    let api = Arc::new(FakeLanguageModel::new());
    let cli = Arc::new(FakeLanguageModel::new());
    let secrets = Arc::new(CountingSecrets::new(keychain));
    let env = Arc::new(CountingEnv::new(env_key));
    let gateway = ModelGateway::new(
        Arc::clone(&api) as _,
        Arc::clone(&cli) as _,
        Arc::clone(&secrets) as _,
        Arc::clone(&env) as _,
    );
    Rig {
        api,
        cli,
        secrets,
        env,
        gateway,
    }
}

fn rig(env_key: Option<&str>, stored: Option<&str>) -> Rig {
    rig_with(env_key, stored, InMemorySecretStore::new())
}

fn request() -> ModelRequest {
    ModelRequest {
        model: MODEL.to_owned(),
        effort: Effort::Medium,
        max_tokens: 16_000,
        system: vec![TextBlock {
            text: "rules".to_owned(),
            cache: false,
        }],
        user: vec![TextBlock {
            text: "data".to_owned(),
            cache: false,
        }],
        output_schema: None,
        fallback: false,
        max_budget_micro_usd: None,
    }
}

fn answer() -> ModelOutcome {
    ModelOutcome::text(MODEL, "{}", ModelUsage::default())
}

fn opts() -> CallOptions {
    CallOptions::default()
}

#[test]
fn the_key_comes_from_the_environment_first_then_the_keychain() {
    let env_key = sentinel() + "-env";
    let stored = sentinel() + "-stored";
    let r = rig(Some(&format!("  {env_key} ")), Some(&stored));
    let (key, source) = block_on(r.gateway.key()).unwrap();
    assert_eq!((key.expose(), source), (env_key.as_str(), KeySource::Env));
    assert_eq!(
        r.secrets.gets(),
        0,
        "the keychain is not read when the environment has one"
    );

    let r = rig(Some("   "), Some(&stored));
    let (key, source) = block_on(r.gateway.key()).unwrap();
    assert_eq!((key.expose(), source), (stored.as_str(), KeySource::Stored));

    let r = rig(None, Some(""));
    assert!(
        block_on(r.gateway.key()).is_none(),
        "an empty stored key is no key"
    );
    let r = rig(None, None);
    assert!(block_on(r.gateway.key()).is_none());
    let r = rig_with(
        None,
        None,
        InMemorySecretStore::with_backend(SecretBackend::Unavailable {
            reason: "no keychain".to_owned(),
        }),
    );
    assert!(
        block_on(r.gateway.key()).is_none(),
        "an unavailable keychain is no key"
    );
}

#[test]
fn the_key_status_names_the_source_and_the_keychain() {
    let keychain = SecretBackend::Keychain {
        name: "In-memory keychain".to_owned(),
    };
    let r = rig(Some(&sentinel()), None);
    assert_eq!(
        block_on(r.gateway.key_status()),
        KeyStatus {
            source: KeySource::Env,
            backend: keychain.clone(),
        }
    );
    let r = rig(None, Some(&sentinel()));
    assert_eq!(
        block_on(r.gateway.key_status()),
        KeyStatus {
            source: KeySource::Stored,
            backend: keychain,
        }
    );
    let unavailable = SecretBackend::Unavailable {
        reason: "no keychain".to_owned(),
    };
    let r = rig_with(
        None,
        None,
        InMemorySecretStore::with_backend(unavailable.clone()),
    );
    assert_eq!(
        block_on(r.gateway.key_status()),
        KeyStatus {
            source: KeySource::None,
            backend: unavailable,
        }
    );
}

#[test]
fn port_picks_the_backend() {
    let r = rig(None, None);
    let api: Arc<dyn LanguageModelPort> = Arc::clone(&r.api) as _;
    let cli: Arc<dyn LanguageModelPort> = Arc::clone(&r.cli) as _;
    assert!(Arc::ptr_eq(r.gateway.port(AnalysisBackend::ApiKey), &api));
    assert!(Arc::ptr_eq(
        r.gateway.port(AnalysisBackend::ClaudeCode),
        &cli
    ));
}

#[test]
fn the_api_key_backend_without_a_key_sends_nothing() {
    let r = rig(None, None);
    r.api.push(answer());
    let e = block_on(
        r.gateway
            .send(AnalysisBackend::ApiKey, &request(), None, &opts()),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(analysis_reason(&e), Some("no_key"));
    assert_eq!(r.api.calls(), 0);
    assert_eq!(r.cli.calls(), 0);
    assert_eq!(
        (r.env.gets(), r.secrets.gets()),
        (0, 0),
        "a missing key is not looked up again"
    );
}

#[test]
fn send_and_count_never_read_the_environment_or_the_keychain() {
    let key = sentinel();
    let r = rig(Some(&key), Some(&key));
    let secret = Secret::new(key.clone());
    r.api.set_count(1234);
    r.api.push(answer());
    let tokens = block_on(r.gateway.count_tokens(&request(), &secret, &opts())).unwrap();
    assert_eq!(tokens, 1234);
    let response =
        block_on(
            r.gateway
                .send(AnalysisBackend::ApiKey, &request(), Some(&secret), &opts()),
        )
        .unwrap();
    assert_eq!(response.text, "{}");
    assert_eq!((r.env.gets(), r.secrets.gets()), (0, 0));
    assert_eq!(r.api.keys(), [key.clone(), key]);
    assert_eq!(r.api.requests(), [request()]);
    assert_eq!(r.api.count_requests(), [request()]);
    assert_eq!(r.cli.calls(), 0);
}

#[test]
fn the_claude_code_backend_ignores_the_key_and_never_reads_the_keychain() {
    let key = sentinel();
    let r = rig(None, Some(&key));
    r.cli.push(answer());
    r.cli.push(answer());
    let secret = Secret::new(key);
    block_on(r.gateway.send(
        AnalysisBackend::ClaudeCode,
        &request(),
        Some(&secret),
        &opts(),
    ))
    .unwrap();
    block_on(
        r.gateway
            .send(AnalysisBackend::ClaudeCode, &request(), None, &opts()),
    )
    .unwrap();
    assert_eq!(r.cli.keys(), ["", ""], "the CLI never gets the key");
    assert_eq!((r.env.gets(), r.secrets.gets()), (0, 0));
    assert_eq!(r.api.calls(), 0);
}

#[test]
fn cli_errors_are_mapped_and_other_errors_pass_through() {
    let cli_error = |reason: &str| {
        AppError::new(
            ErrorCode::AuthFailed,
            Message::new("claude.cli.test", "scripted"),
        )
        .with_detail("claudeCode", reason.to_owned())
    };
    let r = rig(None, None);
    r.cli
        .push(ModelOutcome::Error(cli_error("not_logged_in").into()));
    r.cli
        .push(ModelOutcome::Error(cli_error("not_found").into()));
    r.cli.push(ModelOutcome::Error(
        AppError::new(ErrorCode::Timeout, Message::new("claude.cli.timeout", "t")).into(),
    ));
    let send = || {
        block_on(
            r.gateway
                .send(AnalysisBackend::ClaudeCode, &request(), None, &opts()),
        )
        .unwrap_err()
    };
    let e = send();
    assert_eq!(analysis_reason(&e), Some("cli_not_logged_in"));
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    let e = send();
    assert_eq!(analysis_reason(&e), Some("cli_not_found"));
    assert_eq!(e.code(), ErrorCode::NotFound);
    let e = send();
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(analysis_reason(&e), None);

    let r = rig(None, None);
    r.api.push(ModelOutcome::Error(
        AppError::new(
            ErrorCode::AuthFailed,
            Message::new("claude.auth", "rejected"),
        )
        .into(),
    ));
    let key = Secret::new(sentinel());
    let e = block_on(
        r.gateway
            .send(AnalysisBackend::ApiKey, &request(), Some(&key), &opts()),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    assert_eq!(analysis_reason(&e), None);
}

#[test]
fn the_cost_is_the_reported_one_else_the_price_table() {
    let usage = ModelUsage {
        input: 1_000_000,
        output: 0,
        cache_creation: 0,
        cache_read: 0,
    };
    let ModelOutcome::Response(reported) =
        ModelOutcome::text(MODEL, "{}", usage).with_reported_cost(250_000)
    else {
        panic!("a response");
    };
    assert_eq!(ModelGateway::cost(&reported), (Some(0.25), true));
    let ModelOutcome::Response(priced) = ModelOutcome::text(MODEL, "{}", usage) else {
        panic!("a response");
    };
    assert_eq!(ModelGateway::cost(&priced), (cost_of(MODEL, &usage), false));
    assert!(ModelGateway::cost(&priced).0.is_some());
    let ModelOutcome::Response(unknown) = ModelOutcome::stopped(
        "a-model-the-table-does-not-know",
        ModelStopReason::EndTurn,
        usage,
    ) else {
        panic!("a response");
    };
    assert_eq!(ModelGateway::cost(&unknown), (None, false));
}

#[test]
fn the_key_is_in_no_debug_text() {
    let key = sentinel();
    let r = rig(Some(&key), Some(&key));
    let found = block_on(r.gateway.key()).unwrap();
    let status = block_on(r.gateway.key_status());
    let texts = [
        format!("{:?}", r.gateway),
        format!("{:#?}", r.gateway),
        format!("{found:?}"),
        format!("{status:?}"),
    ];
    for text in &texts {
        assert!(!text.contains(&key), "{text}");
    }
    assert_eq!(found.0.expose(), key, "the sentinel was really there");
}

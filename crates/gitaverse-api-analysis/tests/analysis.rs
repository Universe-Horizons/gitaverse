//! The `analysis` group: registration, parameter validation, the key never echoed or logged,
//! progress events scoped to the repository, and an offline run with a scripted model.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiLimits, EventEmitter, EventScope, EventSink, MethodSpec, Payload, RequestContext,
    RequestParts,
};
use gitaverse_api_analysis::{
    ANALYSIS_EVENT_NAMES, ANALYSIS_METHOD_NAMES, AnalysisApiDeps, AnalysisKeySetParams,
    analysis_methods,
};
use gitaverse_application::analysis::{
    AnalysisDeps, AnalysisService, AnalysisSettings, AnalysisSettingsSource, InlinePool,
    RepoResolver,
};
use gitaverse_application_testing::commands::real_git_engine;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RepoFixture};
use gitaverse_kernel::{CallOptions, Result as KResult};
use gitaverse_ports::{GitEngine, ModelUsage, SecureRandomPort};
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeLanguageModel, InMemoryDocumentStore, InMemorySecretStore,
    ModelOutcome, capture_raw_logs,
};
use serde_json::{Value, json};

struct Repos(Option<(RepositoryInfo, GitEngine)>);

impl RepoResolver for Repos {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        self.0.as_ref().filter(|(i, _)| &i.id == id).cloned()
    }
}

struct Defaults;

impl AnalysisSettingsSource for Defaults {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        AnalysisSettings::default()
    }
}

struct Counter(AtomicU8);

impl SecureRandomPort for Counter {
    fn bytes(&self, length: usize) -> KResult<Vec<u8>> {
        Ok(vec![self.0.fetch_add(1, Ordering::SeqCst); length])
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, Value, EventScope)>>);

impl EventEmitter for Recorder {
    fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope) {
        self.0.lock().unwrap().push((
            event.to_owned(),
            payload.to_json().unwrap_or(Value::Null),
            scope,
        ));
    }
}

struct Rig {
    methods: Vec<MethodSpec>,
    model: Arc<FakeLanguageModel>,
    secrets: Arc<InMemorySecretStore>,
    events: Arc<Recorder>,
}

fn rig(repo: Option<(RepositoryInfo, GitEngine)>) -> Rig {
    let model = Arc::new(FakeLanguageModel::new());
    let secrets = Arc::new(InMemorySecretStore::new());
    let service = Arc::new(AnalysisService::new(AnalysisDeps {
        repos: Arc::new(Repos(repo)),
        settings: Arc::new(Defaults),
        model: Arc::clone(&model) as _,
        claude_code: Arc::clone(&model) as _,
        secrets: Arc::clone(&secrets) as _,
        env: Arc::new(FakeEnv::new()),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        random: Arc::new(Counter(AtomicU8::new(1))),
        pool: Arc::new(InlinePool),
    }));
    let methods = analysis_methods(AnalysisApiDeps {
        service,
        settings: None,
    })
    .methods()
    .to_vec();
    Rig {
        methods,
        model,
        secrets,
        events: Arc::new(Recorder::default()),
    }
}

impl Rig {
    fn ctx(&self) -> RequestContext {
        RequestContext::new(RequestParts {
            options: CallOptions::default(),
            limits: ApiLimits::default(),
            sink: EventSink::new(Arc::clone(&self.events) as Arc<dyn EventEmitter>),
            connection: None,
        })
    }

    fn spec(&self, name: &str) -> &MethodSpec {
        self.methods
            .iter()
            .find(|m| m.name() == name)
            .unwrap_or_else(|| panic!("no method {name}"))
    }

    fn valid(&self, name: &str, params: Value) -> bool {
        self.spec(name)
            .invoke(self.ctx(), Payload::Json(params))
            .is_ok()
    }

    async fn call(&self, name: &str, params: Value) -> KResult<Value> {
        let fut = self
            .spec(name)
            .invoke(self.ctx(), Payload::Json(params))
            .unwrap_or_else(|issues| panic!("{name}: {issues:?}"));
        fut.await.map(|p| p.to_json().unwrap())
    }
}

#[test]
fn registers_every_method_and_event_in_order() {
    let r = rig(None);
    let names: Vec<&str> = r.methods.iter().map(MethodSpec::name).collect();
    assert_eq!(names, ANALYSIS_METHOD_NAMES);
    let group = analysis_methods(AnalysisApiDeps {
        service: Arc::new(AnalysisService::new(AnalysisDeps {
            repos: Arc::new(Repos(None)),
            settings: Arc::new(Defaults),
            model: Arc::new(FakeLanguageModel::new()),
            claude_code: Arc::new(FakeLanguageModel::new()),
            secrets: Arc::new(InMemorySecretStore::new()),
            env: Arc::new(FakeEnv::new()),
            documents: Arc::new(InMemoryDocumentStore::new()),
            clock: Arc::new(FakeClock::new()),
            random: Arc::new(Counter(AtomicU8::new(0))),
            pool: Arc::new(InlinePool),
        })),
        settings: None,
    });
    assert_eq!(group.name(), "analysis");
    assert_eq!(group.event_names(), ANALYSIS_EVENT_NAMES);
}

#[test]
fn validates_parameters_before_any_work() {
    let r = rig(None);
    let commit = json!({ "kind": "commit", "oid": "0123456789abcdef0123456789abcdef01234567" });
    assert!(r.valid(
        "analysis.prepare",
        json!({ "repoId": "r-1", "spec": commit })
    ));
    assert!(r.valid(
        "analysis.prepare",
        json!({ "repoId": "r-1", "spec": { "kind": "index" }, "excluded": ["a.rs"], "probe": "t|s" })
    ));
    assert!(!r.valid("analysis.prepare", json!({ "spec": commit })));
    assert!(!r.valid(
        "analysis.prepare",
        json!({ "repoId": "r-1", "spec": { "kind": "nope" } })
    ));
    assert!(!r.valid(
        "analysis.prepare",
        json!({ "repoId": "r-1", "spec": commit, "excluded": ["../etc/passwd"] })
    ));
    assert!(r.valid("analysis.preview", json!({ "planId": "0a0b" })));
    assert!(!r.valid("analysis.preview", json!({ "planId": "not-hex!" })));
    assert!(!r.valid("analysis.run", json!({ "repoId": "r-1" })));
    assert!(!r.valid(
        "analysis.cached.wip",
        json!({ "repoId": "r-1", "area": "both", "probe": "x" })
    ));
    assert!(!r.valid(
        "analysis.marks.set",
        json!({ "repoId": "r-1", "resultKey": "ab", "claimId": "cd", "mark": "maybe" })
    ));
    assert!(r.valid(
        "analysis.marks.set",
        json!({ "repoId": "r-1", "resultKey": "ab", "claimId": "cd", "mark": "looksRight" })
    ));
    assert!(r.valid("analysis.key.status", json!({})));
    assert!(!r.valid("analysis.key.status", json!({ "x": 1 })));
}

#[test]
fn the_key_is_stored_never_echoed_never_logged_and_never_in_an_error() {
    smol::block_on(async {
        let r = rig(None);
        let sentinel = format!("sk-ant-apigroup{}", "M4p".repeat(9));
        let (out, logs) = capture_raw_logs(|| {
            smol::block_on(r.call("analysis.key.set", json!({ "key": sentinel })))
        });
        assert_eq!(out.unwrap(), json!({}));
        assert!(r.secrets.contains("gitaverse", "anthropic-api-key"));
        assert!(!format!("{logs:?}").contains(&sentinel));
        let status = r.call("analysis.key.status", json!({})).await.unwrap();
        assert_eq!(status["source"], "stored");
        assert!(!status.to_string().contains(&sentinel));

        // Malformed parameters: the issues never repeat the value.
        for bad in [
            json!({ "key": 1_234_567_890_123_u64 }),
            json!({ "key": [sentinel.clone()] }),
            json!({ "key": sentinel.clone(), "extra": true }),
            json!({ "key": "   " }),
        ] {
            let issues = r
                .spec("analysis.key.set")
                .invoke(r.ctx(), Payload::Json(bad))
                .err()
                .expect("refused");
            let text = format!("{issues:?}");
            assert!(!text.contains(&sentinel), "{text}");
            assert!(!text.contains("1234567890123"), "{text}");
        }
        let params: AnalysisKeySetParams =
            serde_json::from_value(json!({ "key": sentinel })).unwrap();
        assert_eq!(format!("{params:?}"), "AnalysisKeySetParams { key: *** }");
        assert_eq!(r.model.calls(), 0);
    });
}

#[test]
fn an_offline_run_reports_progress_to_the_repository_only() {
    smol::block_on(async {
        let env = IsolatedGitEnv::new();
        let repo = RepoFixture::in_env(&env)
            .commit(
                "a",
                CommitOptions::with_files([("src/lib.rs", "pub fn a() {}\n")]),
            )
            .commit(
                "b",
                CommitOptions::with_files([("src/lib.rs", "pub fn a() {}\n\npub fn b() {}\n")]),
            )
            .build()
            .unwrap();
        let engine = real_git_engine(&repo).await;
        let info = engine
            .discovery
            .discover(repo.path(), &CallOptions::default())
            .await
            .unwrap();
        let repo_id = info.id.as_str().to_owned();
        let r = rig(Some((info, engine)));
        r.call(
            "analysis.key.set",
            json!({ "key": format!("sk-ant-offline{}", "z".repeat(24)) }),
        )
        .await
        .unwrap();
        let plan = r
            .call(
                "analysis.prepare",
                json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": repo.oid("b") } }),
            )
            .await
            .unwrap();
        let plan_id = plan["planId"].as_str().unwrap().to_owned();
        r.model.push(ModelOutcome::text(
            "claude-opus-5-5",
            json!({
                "verdict": {"summary": "Adds b.", "risk": "low", "evidence": ["F1"]},
                "impact": {"dependents": [], "chains": []},
                "ledger": {"gained": [], "lost": [], "changed": [], "needs_review": []},
                "tour": {"chapters": []}
            })
            .to_string(),
            ModelUsage::default(),
        ));
        let result = r
            .call(
                "analysis.run",
                json!({ "repoId": repo_id, "planId": plan_id, "acceptConsent": true }),
            )
            .await
            .unwrap();
        assert_eq!(result["verdict"]["summary"], "Adds b.");
        let events = r.events.0.lock().unwrap().clone();
        let phases: Vec<&Value> = events
            .iter()
            .filter(|(name, _, _)| name == "analysis.progress")
            .map(|(_, p, _)| &p["phase"])
            .collect();
        // The default backend (Claude Code) has no counting step.
        assert_eq!(phases, ["waiting", "validating", "done"]);
        assert!(
            events
                .iter()
                .all(|(_, _, scope)| scope.repo_id.as_deref() == Some(repo_id.as_str()))
        );
        let cached = r
            .call(
                "analysis.cached.commit",
                json!({ "repoId": repo_id, "oid": repo.oid("b") }),
            )
            .await
            .unwrap();
        assert_eq!(cached, result);
        assert_eq!(
            r.call("analysis.cache.count", json!({})).await.unwrap(),
            json!({ "count": 1 })
        );
        r.call("analysis.cache.clear", json!({})).await.unwrap();
        assert_eq!(
            r.call("analysis.cache.count", json!({})).await.unwrap(),
            json!({ "count": 0 })
        );
    });
}

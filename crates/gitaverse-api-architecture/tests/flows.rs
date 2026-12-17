//! The flows methods of the `architecture` group: names, validation, the wire of the records,
//! the progress event with the analysis run's phases and the service's errors with their reason
//! detail, over an in-memory working folder, a scripted model and an in-memory keychain. No
//! request leaves the machine and no `claude` runs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiLimits, EventEmitter, EventScope, EventSink, MethodSpec, Payload, RequestContext,
    RequestParts,
};
use gitaverse_api_architecture::{
    ARCHITECTURE_EVENT_NAMES, ARCHITECTURE_METHOD_NAMES, ArchitectureApiDeps,
    ArchitectureFlowsCachedParams, ArchitectureFlowsPrepareParams, ArchitectureFlowsPreviewParams,
    ArchitectureFlowsPreviewResult, ArchitectureFlowsProgressPayload, ArchitectureFlowsRunParams,
    architecture_methods,
};
use gitaverse_application::analysis::{
    AnalysisSettings, AnalysisSettingsSource, InlinePool, ModelGateway, Phase as RunPhase,
    RepoResolver, analysis_reason,
};
use gitaverse_application::architecture::model::{
    Actor, ActorKind, ArchModel, Confidence, Container, ContainerKind, ElementId, Entrypoint,
    EntrypointKind, Evidence, LineSpan, Relation, RelationKind,
};
use gitaverse_application::architecture::{
    ArchitectureDeps, ArchitectureService, CachedFlows, FlowsDropped, FlowsPlan, FlowsResult,
    WindowRef,
};
use gitaverse_application::{SettingsService, SettingsServiceDeps};
use gitaverse_domain::{RepoId, RepositoryInfo, WorkingTreeStatus};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result as KResult};
use gitaverse_ports::{
    GitEngine, ModelUsage, Platform, SecureRandomPort, StatusOptions, StatusPort,
};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder};
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeLanguageModel, InMemoryDocumentStore, InMemoryFileSystem,
    InMemorySecretStore, ModelOutcome,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const SERVER: &str = "services/api/src/server.ts";
const MODEL: &str = "claude-opus-5-5";

struct OneRepo {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for OneRepo {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        (id == &self.info.id).then(|| (self.info.clone(), self.engine.clone()))
    }
}

/// Analysis settings a test turns on and off (the Claude Code backend).
struct Switches(Mutex<AnalysisSettings>);

impl AnalysisSettingsSource for Switches {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        self.0.lock().unwrap().clone()
    }
}

/// The in-memory engine's status, with an ignore check that finds nothing ignored.
struct NothingIgnored(Arc<dyn StatusPort>);

impl StatusPort for NothingIgnored {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, KResult<WorkingTreeStatus>> {
        self.0.status(repo, status, opts)
    }

    fn ignored_paths<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: &'a [String],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, KResult<Vec<String>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
}

struct FixedRandom;

impl SecureRandomPort for FixedRandom {
    fn bytes(&self, length: usize) -> KResult<Vec<u8>> {
        Ok(vec![9; length])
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

fn evidence(path: &str, line: u32) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines: Some(LineSpan {
            start: line,
            lines: 1,
        }),
        matched: Arc::from("x"),
        detector: Arc::from("test"),
        confidence: Confidence::Heuristic,
    }
}

fn user() -> ElementId {
    ElementId::actor("user")
}

fn api() -> ElementId {
    ElementId::container("services/api", "api")
}

fn db() -> ElementId {
    ElementId::container("compose", "db")
}

fn container(id: ElementId, name: &str, kind: ContainerKind, root: Option<&str>) -> Container {
    Container {
        id,
        name: Arc::from(name),
        kind,
        root: root.map(Arc::from),
        technology: Vec::new(),
        image: None,
        product: None,
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        evidence: vec![evidence("docker-compose.yml", 1)],
        confidence: Confidence::Exact,
        note: None,
    }
}

fn relation(from: &ElementId, to: &ElementId, kind: RelationKind, ev: Evidence) -> Relation {
    Relation {
        id: ElementId::relation(from, to, kind, None),
        from: from.clone(),
        to: to.clone(),
        kind,
        label: Arc::from(kind.name()),
        protocol: None,
        cardinality: None,
        evidence: vec![ev],
        confidence: Confidence::Heuristic,
    }
}

/// A user, an API with one entry point and a database.
fn model() -> ArchModel {
    let mut m = ArchModel::default();
    m.system.name = "shop".into();
    m.actors = vec![Actor {
        id: user(),
        name: Arc::from("Users"),
        kind: ActorKind::Person,
        evidence: Vec::new(),
        confidence: Confidence::Guess,
        note: None,
    }];
    let mut service = container(api(), "api", ContainerKind::Api, Some("services/api"));
    service.entrypoints = vec![Entrypoint {
        kind: EntrypointKind::Http,
        method: Some(Arc::from("POST")),
        path: Arc::from("/orders"),
        evidence: evidence(SERVER, 5),
    }];
    m.containers = vec![
        container(db(), "db", ContainerKind::Database, None),
        service,
    ];
    m.relations = vec![
        relation(&user(), &api(), RelationKind::Uses, evidence(SERVER, 5)),
        relation(
            &api(),
            &db(),
            RelationKind::ReadsWrites,
            evidence(SERVER, 8),
        ),
    ];
    m
}

fn api_db() -> String {
    ElementId::relation(&api(), &db(), RelationKind::ReadsWrites, None).to_string()
}

fn answer() -> String {
    json!({
        "flows": [{
            "title": "Place an order",
            "kind": "core",
            "steps": [
                { "from": user().as_str(), "to": api().as_str(), "message": "POST /orders", "kind": "request", "cites": ["P1"] },
                { "from": api().as_str(), "to": db().as_str(), "message": "Store the order", "kind": "store", "cites": [api_db()] }
            ],
            "branches": [],
            "note": ""
        }],
        "descriptions": [
            { "container": api().as_str(), "text": "The shop's HTTP API.", "cites": ["P1"] }
        ]
    })
    .to_string()
}

fn server_source() -> String {
    (1..=20)
        .map(|i| match i {
            5 => "app.post('/orders', createOrder);\n".to_owned(),
            8 => "  await db.insert(order);\n".to_owned(),
            _ => format!("// server line {i}\n"),
        })
        .collect()
}

struct Rig {
    methods: Vec<MethodSpec>,
    events: Arc<Recorder>,
    cli: Arc<FakeLanguageModel>,
    switches: Arc<Switches>,
    service: Arc<ArchitectureService>,
    repo_id: String,
}

fn rig() -> Rig {
    let data = ScenarioBuilder::new().build();
    let git = InMemoryReadModel::new(&data);
    let mut engine = GitEngine::from(git.engine());
    engine.status = Arc::new(NothingIgnored(Arc::clone(&engine.status)));
    let fs = InMemoryFileSystem::default();
    fs.seed([(format!("/repo/{SERVER}"), server_source())]);
    let api_model = Arc::new(FakeLanguageModel::new());
    let cli = Arc::new(FakeLanguageModel::new());
    let gateway = Arc::new(ModelGateway::new(
        Arc::clone(&api_model) as _,
        Arc::clone(&cli) as _,
        Arc::new(InMemorySecretStore::new()),
        Arc::new(FakeEnv::new()),
    ));
    let switches = Arc::new(Switches(Mutex::new(AnalysisSettings {
        model: MODEL.to_owned(),
        max_input_tokens: 150_000,
        ..AnalysisSettings::default()
    })));
    let service = Arc::new(ArchitectureService::new(ArchitectureDeps {
        fs: Arc::new(fs),
        repos: Arc::new(OneRepo {
            info: data.repo.clone(),
            engine,
        }),
        settings: Arc::new(SettingsService::new(SettingsServiceDeps {
            store: Arc::new(InMemoryDocumentStore::new()),
            clock: Arc::new(FakeClock::new()),
            platform: Platform::Linux,
            known_commands: None,
        })),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: Some(gateway),
        analysis_settings: Arc::clone(&switches) as _,
        random: Arc::new(FixedRandom),
    }));
    let methods = architecture_methods(ArchitectureApiDeps {
        service: Arc::clone(&service),
    })
    .methods()
    .to_vec();
    Rig {
        methods,
        events: Arc::new(Recorder::default()),
        cli,
        switches,
        service,
        repo_id: data.repo.id.as_str().to_owned(),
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

    fn prepare_params(&self) -> Value {
        json!({ "repoId": self.repo_id, "model": model(), "excluded": [] })
    }

    fn script(&self, text: &str) {
        self.cli.push(
            ModelOutcome::text(
                MODEL,
                text,
                ModelUsage {
                    input: 1_000,
                    output: 400,
                    cache_creation: 0,
                    cache_read: 0,
                },
            )
            .with_reported_cost(9_000),
        );
    }
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) -> Value {
    let json = serde_json::to_value(value).unwrap();
    let back: T = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(&back, value);
    json
}

#[test]
fn the_flows_methods_and_event_are_pinned_after_the_others() {
    let r = rig();
    let names: Vec<&str> = r.methods.iter().map(MethodSpec::name).collect();
    assert_eq!(names, ARCHITECTURE_METHOD_NAMES);
    assert_eq!(
        ARCHITECTURE_METHOD_NAMES[12..16],
        [
            "architecture.flows.prepare",
            "architecture.flows.preview",
            "architecture.flows.run",
            "architecture.flows.cached",
        ]
    );
    assert_eq!(
        ARCHITECTURE_EVENT_NAMES,
        ["architecture.progress", "architecture.flows.progress"]
    );
    let group = architecture_methods(ArchitectureApiDeps {
        service: Arc::clone(&r.service),
    });
    assert_eq!(group.event_names(), ARCHITECTURE_EVENT_NAMES);
}

#[test]
fn every_flows_method_refuses_a_non_object_and_an_unknown_key() {
    let r = rig();
    let good = [
        ("architecture.flows.prepare", r.prepare_params()),
        (
            "architecture.flows.preview",
            json!({ "planId": "00ff00ff" }),
        ),
        (
            "architecture.flows.run",
            json!({ "planId": "00ff00ff", "acceptConsent": true }),
        ),
        (
            "architecture.flows.cached",
            json!({ "repoId": r.repo_id, "model": model() }),
        ),
    ];
    for (name, params) in good {
        assert!(r.valid(name, params.clone()), "{name} accepts its params");
        let mut extra = params;
        extra["unknownKey"] = json!(1);
        assert!(!r.valid(name, extra), "{name} refuses an unknown key");
        for bad in [json!(null), json!([]), json!("x"), json!(3)] {
            assert!(!r.valid(name, bad), "{name} refuses a non-object");
        }
    }
}

#[test]
fn the_parameters_are_checked_with_the_shared_rules() {
    let r = rig();
    let prepare = |repo: &str, excluded: Value| {
        r.valid(
            "architecture.flows.prepare",
            json!({ "repoId": repo, "model": model(), "excluded": excluded }),
        )
    };
    assert!(prepare("r-1", json!([])));
    assert!(prepare("r-1", json!(["src/a.ts", "b/c.ts"])));
    assert!(!prepare("", json!([])), "an empty repository id");
    assert!(!prepare("r-1", json!(["/etc/passwd"])), "an absolute path");
    assert!(
        !prepare("r-1", json!(["a/../b.ts"])),
        "a path that leaves the folder"
    );
    assert!(!prepare("r-1", json!([""])), "an empty path");
    assert!(!prepare("r-1", json!([1])), "not a path");
    assert!(
        r.valid(
            "architecture.flows.prepare",
            json!({ "repoId": "r-1", "model": model() })
        ),
        "excluded may be left out"
    );
    assert!(!r.valid("architecture.flows.prepare", json!({ "repoId": "r-1" })));
    let too_many: Vec<String> = (0..10_001).map(|i| format!("f{i}.ts")).collect();
    assert!(!prepare("r-1", json!(too_many)));

    for name in ["architecture.flows.preview", "architecture.flows.run"] {
        assert!(r.valid(name, json!({ "planId": "ab12" })));
        assert!(!r.valid(name, json!({ "planId": "" })));
        assert!(
            !r.valid(name, json!({ "planId": "xyz" })),
            "{name}: not hexadecimal"
        );
        assert!(!r.valid(name, json!({ "planId": "a".repeat(65) })));
        assert!(!r.valid(name, json!({})));
    }
    assert!(r.valid("architecture.flows.run", json!({ "planId": "ab12" })));
    assert!(!r.valid(
        "architecture.flows.run",
        json!({ "planId": "ab12", "acceptConsent": "yes" })
    ));
    assert!(!r.valid(
        "architecture.flows.cached",
        json!({ "repoId": "", "model": model() })
    ));
    assert!(!r.valid("architecture.flows.cached", json!({ "repoId": "r-1" })));
}

#[test]
fn the_parameter_records_survive_a_json_round_trip() {
    let prepare = ArchitectureFlowsPrepareParams {
        repo_id: "r-1".into(),
        model: model(),
        excluded: vec!["src/a.ts".into()],
    };
    let json = round_trip(&prepare);
    assert_eq!(json["repoId"], "r-1");
    assert_eq!(json["excluded"], json!(["src/a.ts"]));
    let preview = ArchitectureFlowsPreviewParams {
        plan_id: "ab12".into(),
    };
    assert_eq!(round_trip(&preview), json!({ "planId": "ab12" }));
    let run = ArchitectureFlowsRunParams {
        plan_id: "ab12".into(),
        accept_consent: true,
    };
    assert_eq!(
        round_trip(&run),
        json!({ "planId": "ab12", "acceptConsent": true })
    );
    let cached = ArchitectureFlowsCachedParams {
        repo_id: "r-1".into(),
        model: model(),
    };
    assert_eq!(round_trip(&cached)["repoId"], "r-1");
    let text = ArchitectureFlowsPreviewResult { text: "x".into() };
    assert_eq!(round_trip(&text), json!({ "text": "x" }));
    let progress = ArchitectureFlowsProgressPayload {
        plan_id: "ab12".into(),
        phase: RunPhase::Waiting,
    };
    assert_eq!(
        round_trip(&progress),
        json!({ "planId": "ab12", "phase": "waiting" })
    );
    let dropped = FlowsDropped {
        steps: 3,
        flows: 1,
        descriptions: 2,
    };
    assert_eq!(
        round_trip(&dropped),
        json!({ "steps": 3, "flows": 1, "descriptions": 2 })
    );
    let window = WindowRef {
        id: "W1".into(),
        path: SERVER.into(),
        start: 1,
        lines: 20,
        whole_file: true,
    };
    assert_eq!(
        round_trip(&window),
        json!({ "id": "W1", "path": SERVER, "start": 1, "lines": 20, "wholeFile": true })
    );
    let older: WindowRef =
        serde_json::from_value(json!({ "id": "W1", "path": SERVER, "start": 1, "lines": 20 }))
            .unwrap();
    assert!(!older.whole_file, "a window without the field is not whole");
}

#[test]
fn prepare_preview_run_and_cached_have_the_names_of_the_wire_and_send_once() {
    smol::block_on(async {
        let r = rig();
        let plan_json = r
            .call("architecture.flows.prepare", r.prepare_params())
            .await
            .unwrap();
        let keys: Vec<&str> = plan_json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["plan", "windows", "unreadable"]);
        assert_eq!(plan_json["unreadable"], json!([]));
        assert_eq!(plan_json["windows"][0]["id"], "W1");
        assert_eq!(plan_json["windows"][0]["path"], SERVER);
        assert_eq!(plan_json["plan"]["included"][0]["path"], SERVER);
        assert_eq!(plan_json["plan"]["consent"]["kind"], "required");
        let plan: FlowsPlan = serde_json::from_value(plan_json.clone()).unwrap();
        assert_eq!(round_trip(&plan), plan_json);
        let plan_id = plan.plan.plan_id.clone();
        assert_eq!(r.cli.calls(), 0, "prepare is local");

        let preview = r
            .call("architecture.flows.preview", json!({ "planId": plan_id }))
            .await
            .unwrap();
        let text = preview["text"].as_str().unwrap();
        assert!(text.contains("app.post('/orders'"), "the numbered lines");
        assert_eq!(r.cli.calls(), 0, "preview is local");

        let refused = r
            .call(
                "architecture.flows.run",
                json!({ "planId": plan_id, "acceptConsent": false }),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code(), ErrorCode::PreconditionFailed);
        assert_eq!(analysis_reason(&refused), Some("consent_required"));
        assert_eq!(r.cli.calls(), 0, "nothing is sent without consent");

        r.script(&answer());
        let result_json = r
            .call(
                "architecture.flows.run",
                json!({ "planId": plan_id, "acceptConsent": true }),
            )
            .await
            .unwrap();
        assert_eq!(result_json["flows"][0]["title"], "Place an order");
        assert_eq!(result_json["flows"][0]["origin"], "model");
        assert_eq!(
            result_json["dropped"],
            json!({ "steps": 0, "flows": 0, "descriptions": 0 })
        );
        assert_eq!(result_json["costReported"], true);
        assert_eq!(result_json["servedModel"], MODEL);
        assert_eq!(result_json["backend"], "claude-code");
        let result: FlowsResult = serde_json::from_value(result_json.clone()).unwrap();
        assert_eq!(round_trip(&result), result_json);
        assert_eq!(r.cli.requests().len(), 1);

        // The newest result again, checked against the model: no repository file is read.
        let cached = r
            .call(
                "architecture.flows.cached",
                json!({ "repoId": r.repo_id, "model": model() }),
            )
            .await
            .unwrap();
        let cached_keys: Vec<&str> = cached
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(cached_keys, ["result", "madeAtMs", "leftOut"]);
        assert_eq!(cached["leftOut"], 0);
        let typed: CachedFlows = serde_json::from_value(cached.clone()).unwrap();
        assert_eq!(typed.result, result);
        assert_eq!(round_trip(&typed), cached);
        assert_eq!(r.cli.requests().len(), 1);

        // A model without those parts leaves the flow out: nothing is left to offer.
        let none = r
            .call(
                "architecture.flows.cached",
                json!({ "repoId": r.repo_id, "model": ArchModel::default() }),
            )
            .await
            .unwrap();
        assert_eq!(none, Value::Null);
    });
}

#[test]
fn progress_events_carry_the_analysis_run_phases_to_every_connection() {
    smol::block_on(async {
        let r = rig();
        let plan = r
            .call("architecture.flows.prepare", r.prepare_params())
            .await
            .unwrap();
        let plan_id = plan["plan"]["planId"].as_str().unwrap().to_owned();
        r.script(&answer());
        r.call(
            "architecture.flows.run",
            json!({ "planId": plan_id, "acceptConsent": true }),
        )
        .await
        .unwrap();
        let events = r.events.0.lock().unwrap().clone();
        let progress: Vec<&(String, Value, EventScope)> = events
            .iter()
            .filter(|(name, _, _)| name == "architecture.flows.progress")
            .collect();
        let phases: Vec<&str> = progress
            .iter()
            .map(|(_, p, _)| p["phase"].as_str().unwrap())
            .collect();
        assert_eq!(phases, ["waiting", "validating", "done"]);
        assert!(
            progress
                .iter()
                .all(|(_, p, _)| p["planId"] == plan_id.as_str())
        );
        assert!(
            progress.iter().all(|(_, p, _)| p.get("repoId").is_none()),
            "the payload names the plan, not the repository"
        );
        assert!(
            progress.iter().all(|(_, _, scope)| scope.repo_id.is_none()),
            "to every connection"
        );
        assert!(
            events
                .iter()
                .all(|(name, _, _)| name != "architecture.progress"),
            "discovery's event is not the flows'"
        );
    });
}

#[test]
fn an_error_keeps_its_reason_detail_and_the_disabled_reason() {
    smol::block_on(async {
        let r = rig();
        // Off for every repository, then off for this one: each says which.
        for (global, repo, key) in [
            (false, true, "analysis.disabled"),
            (true, false, "analysis.disabledRepo"),
        ] {
            {
                let mut s = r.switches.0.lock().unwrap();
                s.enabled_global = global;
                s.enabled_repo = repo;
            }
            for (name, params) in [
                ("architecture.flows.prepare", r.prepare_params()),
                (
                    "architecture.flows.cached",
                    json!({ "repoId": r.repo_id, "model": model() }),
                ),
            ] {
                let e = r.call(name, params).await.unwrap_err();
                assert_eq!(e.code(), ErrorCode::PreconditionFailed, "{name}");
                assert_eq!(analysis_reason(&e), Some("disabled"), "{name}");
                assert_eq!(e.message().key, key, "{name}");
            }
        }
        {
            let mut s = r.switches.0.lock().unwrap();
            s.enabled_global = true;
            s.enabled_repo = true;
        }
        // A plan that was never prepared.
        let preview = r
            .call("architecture.flows.preview", json!({ "planId": "abcd" }))
            .await
            .unwrap_err();
        assert_eq!(preview.code(), ErrorCode::Stale);
        assert_eq!(analysis_reason(&preview), Some("plan_expired"));
        let run = r
            .call(
                "architecture.flows.run",
                json!({ "planId": "abcd", "acceptConsent": true }),
            )
            .await
            .unwrap_err();
        assert_eq!(analysis_reason(&run), Some("plan_expired"));
        // A repository that is not open.
        let unknown = r
            .call(
                "architecture.flows.prepare",
                json!({ "repoId": "r-nowhere", "model": model(), "excluded": [] }),
            )
            .await
            .unwrap_err();
        assert_eq!(unknown.code(), ErrorCode::NotFound);
        assert_eq!(r.cli.calls(), 0, "nothing was sent");
    });
}

//! The `architecture` group: registration, parameter validation, the wire of every record, the
//! progress events and the service's errors with their codes, over an in-memory file system.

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
    ArchitectureBaselineRevisions, ArchitectureDiscoverAtParams, ArchitectureDiscoverParams,
    ArchitectureExcerptAtParams, ArchitectureExcerptParams, ArchitectureExportChanges,
    ArchitectureExportParams, ArchitectureExportWritten, ArchitectureProgressPayload,
    ArchitectureRemovalsParams, ArchitectureRepoParams, ArchitectureSavedWriteParams,
    ArchitectureSummaries, ArchitectureSummaryParams, MAX_REMOVAL_IDS, architecture_methods,
};
use gitaverse_application::analysis::{
    AnalysisSettings, AnalysisSettingsSource, InlinePool, RepoResolver,
};
use gitaverse_application::architecture::model::{
    ArchDocument, ArchModel, ArchSummary, ElementId, ExportSections,
};
use gitaverse_application::architecture::{
    Ages, ArchitectureDeps, ArchitectureService, Baselines, Discovered, DiscoveredAt, Excerpt,
    ExportChoice, ExportPlan, Phase, Removals, RevInfo, RootSummary, SavedFile, SummarySource,
};
use gitaverse_application::{SettingsService, SettingsServiceDeps};
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ErrorCode, Result as KResult};
use gitaverse_ports::{FileSystemPort, GitEngine, Platform, SecureRandomPort};
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, ScenarioCommit, ScenarioData,
};
use gitaverse_testing::{
    FakeClock, InMemoryDocumentStore, InMemoryFileSystem, InMemoryFileSystemOptions,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

struct NoRepos;

impl RepoResolver for NoRepos {
    fn resolve(&self, _id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        None
    }
}

/// Fixed analysis settings (the defaults).
struct FixedAnalysis;

impl AnalysisSettingsSource for FixedAnalysis {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        AnalysisSettings::default()
    }
}

/// Fixed random bytes.
struct FixedRandom;

impl SecureRandomPort for FixedRandom {
    fn bytes(&self, length: usize) -> KResult<Vec<u8>> {
        Ok(vec![7; length])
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
    events: Arc<Recorder>,
}

fn service() -> Arc<ArchitectureService> {
    service_over(Arc::new(InMemoryFileSystem::default()))
}

/// The service over `fs`, seeded with the demo folder.
fn service_over(fs: Arc<InMemoryFileSystem>) -> Arc<ArchitectureService> {
    fs.seed([
        (
            "/repo/package.json",
            "{\n  \"name\": \"demo\",\n  \"version\": \"1.0.0\",\n  \"scripts\": { \"start\": \"node src/server.js\" },\n  \"dependencies\": { \"express\": \"4.18.0\" }\n}\n",
        ),
        (
            "/repo/src/server.js",
            "const express = require('express');\nconst app = express();\napp.listen(process.env.PORT);\n",
        ),
        ("/repo/README.md", "# Demo\n\nA demo.\n"),
    ]);
    Arc::new(ArchitectureService::new(ArchitectureDeps {
        fs: fs as Arc<dyn FileSystemPort>,
        repos: Arc::new(NoRepos),
        settings: Arc::new(SettingsService::new(SettingsServiceDeps {
            store: Arc::new(InMemoryDocumentStore::new()),
            clock: Arc::new(FakeClock::new()),
            platform: Platform::Linux,
            known_commands: None,
        })),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(FixedAnalysis),
        random: Arc::new(FixedRandom),
    }))
}

fn rig() -> Rig {
    rig_of(service())
}

fn rig_of(service: Arc<ArchitectureService>) -> Rig {
    let methods = architecture_methods(ArchitectureApiDeps { service })
        .methods()
        .to_vec();
    Rig {
        methods,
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

fn model() -> ArchModel {
    let mut m = ArchModel::default();
    m.system.name = "shop".into();
    m
}

fn sections() -> Value {
    serde_json::to_value(ExportSections::default()).unwrap()
}

fn export_params(choice: Option<Value>) -> Value {
    let mut p = json!({ "root": "/repo", "model": model(), "sections": sections() });
    if let Some(c) = choice {
        p["choice"] = c;
    }
    p
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) -> Value {
    let json = serde_json::to_value(value).unwrap();
    let back: T = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(&back, value);
    json
}

#[test]
fn registers_every_method_and_event_in_order() {
    let r = rig();
    let names: Vec<&str> = r.methods.iter().map(MethodSpec::name).collect();
    assert_eq!(names, ARCHITECTURE_METHOD_NAMES);
    assert_eq!(
        ARCHITECTURE_METHOD_NAMES,
        [
            "architecture.discover",
            "architecture.saved.read",
            "architecture.saved.write",
            "architecture.export.preview",
            "architecture.export.write",
            "architecture.excerpt",
            "architecture.discoverAt",
            "architecture.baselines",
            "architecture.ages",
            "architecture.summary",
            "architecture.excerptAt",
            "architecture.cache.clear",
            "architecture.flows.prepare",
            "architecture.flows.preview",
            "architecture.flows.run",
            "architecture.flows.cached",
            "architecture.removals",
        ]
    );
    let group = architecture_methods(ArchitectureApiDeps { service: service() });
    assert_eq!(group.name(), "architecture");
    assert_eq!(group.event_names(), ARCHITECTURE_EVENT_NAMES);
    assert_eq!(
        ARCHITECTURE_EVENT_NAMES,
        ["architecture.progress", "architecture.flows.progress"]
    );
}

#[test]
fn every_method_refuses_a_non_object_and_an_unknown_key() {
    let r = rig();
    let document = serde_json::to_value(ArchDocument::new(model())).unwrap();
    let good = [
        ("architecture.discover", json!({ "root": "/repo" })),
        ("architecture.saved.read", json!({ "root": "/repo" })),
        (
            "architecture.saved.write",
            json!({ "root": "/repo", "document": document }),
        ),
        ("architecture.export.preview", export_params(None)),
        ("architecture.export.write", export_params(None)),
        (
            "architecture.excerpt",
            json!({ "root": "/repo", "path": "a.rs", "start": 1, "lines": 3 }),
        ),
        (
            "architecture.discoverAt",
            json!({ "repoId": "r-1", "rev": "v1" }),
        ),
        ("architecture.baselines", json!({ "repoId": "r-1" })),
        ("architecture.ages", json!({ "repoId": "r-1" })),
        ("architecture.summary", json!({ "roots": ["/repo"] })),
        (
            "architecture.excerptAt",
            json!({ "repoId": "r-1", "rev": "HEAD", "path": "a.rs", "start": 1, "lines": 3 }),
        ),
        ("architecture.cache.clear", json!({})),
        (
            "architecture.removals",
            json!({ "repoId": "r-1", "base": "v1", "ids": ["ctr:services/mailer#mailer"] }),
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
fn validates_each_rule() {
    let r = rig();
    assert!(!r.valid("architecture.discover", json!({})));
    assert!(!r.valid("architecture.discover", json!({ "root": "" })));
    assert!(r.valid(
        "architecture.discover",
        json!({ "root": "/repo", "repoId": "r-1" })
    ));
    assert!(!r.valid(
        "architecture.discover",
        json!({ "root": "/repo", "repoId": "" })
    ));
    for fresh in [true, false] {
        assert!(r.valid(
            "architecture.discover",
            json!({ "root": "/repo", "fresh": fresh })
        ));
    }
    assert!(!r.valid(
        "architecture.discover",
        json!({ "root": "/repo", "fresh": "yes" })
    ));
    assert!(!r.valid(
        "architecture.saved.read",
        json!({ "root": "x".repeat(4097) })
    ));
    // An export: the custom path is repository-relative.
    for ok in [
        json!({ "kind": "readme" }),
        json!({ "kind": "docs" }),
        json!({ "kind": "other", "path": "docs/arch.md" }),
    ] {
        assert!(r.valid("architecture.export.preview", export_params(Some(ok))));
    }
    for bad in [
        json!({ "kind": "other", "path": "../x.md" }),
        json!({ "kind": "other", "path": "/etc/x.md" }),
        json!({ "kind": "other", "path": "" }),
        json!({ "kind": "other" }),
        json!({ "kind": "nowhere" }),
    ] {
        assert!(
            !r.valid("architecture.export.preview", export_params(Some(bad))),
            "refused"
        );
    }
    assert!(!r.valid(
        "architecture.export.write",
        json!({ "root": "/repo", "model": model() })
    ));
    // What changed: an optional `{since, base}`, `since` one line of 1 to 80 characters.
    let with_changes = |changes: Value| {
        let mut p = export_params(None);
        p["changes"] = changes;
        p
    };
    for name in ["architecture.export.preview", "architecture.export.write"] {
        for since in ["v1", "a1b2c3d, 9 Nov 2026", &"é".repeat(80)] {
            assert!(
                r.valid(
                    name,
                    with_changes(json!({ "since": since, "base": model() }))
                ),
                "{since}"
            );
        }
        for bad in [
            json!({ "since": "", "base": model() }),
            json!({ "since": "v1\nv2", "base": model() }),
            json!({ "since": "v1\r", "base": model() }),
            json!({ "since": "a".repeat(81), "base": model() }),
            json!({ "since": "v1" }),
            json!({ "base": model() }),
            json!({ "since": "v1", "base": model(), "label": "v1" }),
            json!("v1"),
        ] {
            assert!(!r.valid(name, with_changes(bad.clone())), "{bad}");
        }
    }
    // An excerpt: a relative path, a first line of 1 or more, 1 to 400 lines.
    let excerpt = |path: &str, start: u32, lines: u32| {
        r.valid(
            "architecture.excerpt",
            json!({ "root": "/repo", "path": path, "start": start, "lines": lines }),
        )
    };
    assert!(excerpt("src/a.rs", 1, 1));
    assert!(excerpt("src/a.rs", 90, 400));
    assert!(!excerpt("../a.rs", 1, 1));
    assert!(!excerpt("/a.rs", 1, 1));
    assert!(!excerpt("src/a.rs", 0, 1));
    assert!(!excerpt("src/a.rs", 1, 0));
    assert!(!excerpt("src/a.rs", 1, 401));
    // A model at a revision: a repository id and a revision that could be one.
    let at = |repo: &str, rev: &str| {
        r.valid(
            "architecture.discoverAt",
            json!({ "repoId": repo, "rev": rev }),
        )
    };
    assert!(at("r-1", "HEAD~10"));
    assert!(at("r-1", "v1.2.0"));
    assert!(!at("", "HEAD"));
    assert!(!at("r-1", ""));
    assert!(!at("r-1", "-x"));
    assert!(!at("r-1", "a\nb"));
    assert!(!r.valid("architecture.discoverAt", json!({ "repoId": "r-1" })));
    for name in ["architecture.baselines", "architecture.ages"] {
        assert!(r.valid(name, json!({ "repoId": "r-1" })));
        assert!(!r.valid(name, json!({ "repoId": "" })));
        assert!(!r.valid(name, json!({})));
    }
    // Removals: a repository id, a baseline that could be a revision, at most 2,000 ids.
    let removals = |repo: &str, base: &str, ids: usize| {
        let ids: Vec<String> = (0..ids).map(|i| format!("cfg:KEY_{i}")).collect();
        r.valid(
            "architecture.removals",
            json!({ "repoId": repo, "base": base, "ids": ids }),
        )
    };
    assert_eq!(MAX_REMOVAL_IDS, 2_000);
    assert!(removals("r-1", "HEAD~10", 0));
    assert!(removals("r-1", "v1.2.0", 2_000));
    assert!(!removals("r-1", "v1", 2_001));
    assert!(!removals("", "v1", 1));
    assert!(!removals("r-1", "", 1));
    assert!(!removals("r-1", "-x", 1));
    assert!(!removals("r-1", "a\nb", 1));
    assert!(!r.valid(
        "architecture.removals",
        json!({ "repoId": "r-1", "base": "v1" })
    ));
    assert!(!r.valid(
        "architecture.removals",
        json!({ "repoId": "r-1", "ids": [] })
    ));
    // Summaries: 1 to 64 folders, each a path.
    let roots = |n: usize| (0..n).map(|i| format!("/r{i}")).collect::<Vec<_>>();
    assert!(r.valid("architecture.summary", json!({ "roots": roots(1) })));
    assert!(r.valid("architecture.summary", json!({ "roots": roots(64) })));
    assert!(!r.valid("architecture.summary", json!({ "roots": roots(0) })));
    assert!(!r.valid("architecture.summary", json!({ "roots": roots(65) })));
    assert!(!r.valid("architecture.summary", json!({ "roots": ["/a", ""] })));
    assert!(!r.valid(
        "architecture.summary",
        json!({ "roots": ["x".repeat(4097)] })
    ));
    // An excerpt at a revision: the excerpt's rules and a revision.
    let excerpt_at = |rev: &str, path: &str, start: u32, lines: u32| {
        r.valid(
            "architecture.excerptAt",
            json!({ "repoId": "r-1", "rev": rev, "path": path, "start": start, "lines": lines }),
        )
    };
    assert!(excerpt_at("v1", "src/a.rs", 1, 400));
    assert!(!excerpt_at("", "src/a.rs", 1, 1));
    assert!(!excerpt_at("v1", "../a.rs", 1, 1));
    assert!(!excerpt_at("v1", "src/a.rs", 0, 1));
    assert!(!excerpt_at("v1", "src/a.rs", 1, 401));
    assert!(!r.valid(
        "architecture.excerptAt",
        json!({ "rev": "v1", "path": "a.rs", "start": 1, "lines": 1 })
    ));
}

#[test]
fn parameter_and_result_types_survive_a_json_round_trip() {
    let discover = ArchitectureDiscoverParams {
        root: "/repo".into(),
        repo_id: Some("r-1".into()),
        fresh: None,
    };
    assert_eq!(
        round_trip(&discover),
        json!({ "root": "/repo", "repoId": "r-1" })
    );
    let fresh = ArchitectureDiscoverParams {
        fresh: Some(true),
        ..discover
    };
    assert_eq!(
        round_trip(&fresh),
        json!({ "root": "/repo", "repoId": "r-1", "fresh": true })
    );
    let write = ArchitectureSavedWriteParams {
        root: "/repo".into(),
        document: ArchDocument::new(model()),
    };
    round_trip(&write);
    let export = ArchitectureExportParams {
        root: "/repo".into(),
        model: model(),
        choice: Some(ExportChoice::Other("docs/x.md".into())),
        sections: ExportSections::default(),
        changes: None,
    };
    let json = round_trip(&export);
    assert_eq!(
        json["choice"],
        json!({ "kind": "other", "path": "docs/x.md" })
    );
    assert!(json.get("changes").is_none(), "absent when there is none");
    let mut base = model();
    base.system.name = "old shop".into();
    let with_changes = ArchitectureExportParams {
        changes: Some(ArchitectureExportChanges {
            since: "a1b2c3d, 9 Nov 2026".into(),
            base: base.clone(),
        }),
        ..export
    };
    let json = round_trip(&with_changes);
    assert_eq!(json["changes"]["since"], json!("a1b2c3d, 9 Nov 2026"));
    assert_eq!(
        json["changes"]["base"],
        serde_json::to_value(&base).unwrap()
    );
    assert_eq!(keys(&json["changes"]), ["since", "base"]);
    let excerpt = ArchitectureExcerptParams {
        root: "/repo".into(),
        path: "a.rs".into(),
        start: 2,
        lines: 3,
    };
    assert_eq!(
        round_trip(&excerpt),
        json!({ "root": "/repo", "path": "a.rs", "start": 2, "lines": 3 })
    );
    let written = ArchitectureExportWritten {
        written: vec!["docs/architecture.md".into()],
    };
    assert_eq!(
        round_trip(&written),
        json!({ "written": ["docs/architecture.md"] })
    );
    let at = ArchitectureDiscoverAtParams {
        repo_id: "r-1".into(),
        rev: "v1".into(),
    };
    assert_eq!(round_trip(&at), json!({ "repoId": "r-1", "rev": "v1" }));
    let repo = ArchitectureRepoParams {
        repo_id: "r-1".into(),
    };
    assert_eq!(round_trip(&repo), json!({ "repoId": "r-1" }));
    let removals = ArchitectureRemovalsParams {
        repo_id: "r-1".into(),
        base: "v1".into(),
        ids: vec![ElementId::container("services/mailer", "mailer")],
    };
    assert_eq!(
        round_trip(&removals),
        json!({ "repoId": "r-1", "base": "v1", "ids": ["ctr:services/mailer#mailer"] })
    );
    let summary = ArchitectureSummaryParams {
        roots: vec!["/a".into(), "/b".into()],
    };
    assert_eq!(round_trip(&summary), json!({ "roots": ["/a", "/b"] }));
    let excerpt_at = ArchitectureExcerptAtParams {
        repo_id: "r-1".into(),
        rev: "v1".into(),
        path: "a.rs".into(),
        start: 2,
        lines: 3,
    };
    assert_eq!(
        round_trip(&excerpt_at),
        json!({ "repoId": "r-1", "rev": "v1", "path": "a.rs", "start": 2, "lines": 3 })
    );
    let rev = |n: i64| RevInfo {
        oid: format!("{n:040}"),
        time: 1_700_000_000 + n,
        summary: format!("Commit {n}"),
    };
    let baselines = ArchitectureBaselineRevisions::from(Baselines {
        head: Some(rev(3)),
        commits_ago: vec![(10, rev(2))],
        days_ago: vec![(7, rev(1))],
        tags: vec![("v1".into(), rev(0))],
    });
    assert_eq!(
        round_trip(&baselines),
        json!({
            "head": { "oid": format!("{:040}", 3), "time": 1_700_000_003, "summary": "Commit 3" },
            "commitsAgo": [
                { "commits": 10, "oid": format!("{:040}", 2), "time": 1_700_000_002, "summary": "Commit 2" },
            ],
            "daysAgo": [
                { "days": 7, "oid": format!("{:040}", 1), "time": 1_700_000_001, "summary": "Commit 1" },
            ],
            "tags": [
                { "name": "v1", "oid": format!("{:040}", 0), "time": 1_700_000_000, "summary": "Commit 0" },
            ],
        })
    );
    assert_eq!(
        round_trip(&ArchitectureBaselineRevisions::from(Baselines::default())),
        json!({ "head": null, "commitsAgo": [], "daysAgo": [], "tags": [] })
    );
    let summaries = ArchitectureSummaries {
        summaries: vec![RootSummary {
            root: "/a".into(),
            source: SummarySource::Nothing,
            services: Vec::new(),
            data_stores: Vec::new(),
            caches_only: false,
            externals: Vec::new(),
            counts: ArchSummary::default(),
            drift: None,
        }],
    };
    let json = round_trip(&summaries);
    assert_eq!(json["summaries"][0]["source"], "nothing");
    assert!(json["summaries"][0].get("drift").is_none());
    let progress = ArchitectureProgressPayload {
        root: "/repo".into(),
        phase: Phase::Reading,
        files: 4,
    };
    assert_eq!(
        round_trip(&progress),
        json!({ "root": "/repo", "phase": "reading", "files": 4 })
    );
}

#[test]
fn a_discover_result_serialises_with_the_names_of_the_wire_and_emits_progress() {
    smol::block_on(async {
        let r = rig();
        let result = r
            .call("architecture.discover", json!({ "root": "/repo" }))
            .await
            .unwrap();
        let keys: Vec<&str> = result
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["model", "saved", "savedDocument"]);
        assert_eq!(result["saved"], "missing");
        assert_eq!(result["savedDocument"], Value::Null);
        assert_eq!(result["model"]["system"]["name"], "demo");
        let typed: Discovered = serde_json::from_value(result).unwrap();
        assert_eq!(typed.saved, SavedFile::Missing);

        let events = r.events.0.lock().unwrap().clone();
        let progress: Vec<&(String, Value, EventScope)> = events
            .iter()
            .filter(|(name, _, _)| name == "architecture.progress")
            .collect();
        assert!(!progress.is_empty(), "a discover emits progress");
        let mut phases: Vec<&str> = progress
            .iter()
            .map(|(_, p, _)| p["phase"].as_str().unwrap())
            .collect();
        phases.dedup();
        assert_eq!(phases, ["listing", "reading", "assembling"]);
        assert!(progress.iter().all(|(_, p, _)| p["root"] == "/repo"));
        assert!(progress.iter().all(|(_, p, _)| p["files"].is_u64()));
        assert!(
            progress.iter().all(|(_, _, scope)| scope.repo_id.is_none()),
            "to every connection"
        );
    });
}

#[test]
fn a_fresh_discover_reads_every_file_again_where_a_plain_one_answers_the_kept_model() {
    smol::block_on(async {
        // Files dated by a stopped clock, long before the service's: a rewrite of the same size
        // keeps the size and the time, which is all the kept model's fingerprint sees.
        let files = Arc::new(InMemoryFileSystem::with_options(
            InMemoryFileSystemOptions {
                clock: Some(Arc::new(FakeClock::starting_at(
                    std::time::Duration::from_secs(1_000_000),
                    std::time::Duration::ZERO,
                ))),
                ..InMemoryFileSystemOptions::default()
            },
        ));
        let r = rig_of(service_over(Arc::clone(&files)));
        let name = |v: &Value| v["model"]["system"]["name"].as_str().map(str::to_owned);
        let first = r
            .call("architecture.discover", json!({ "root": "/repo" }))
            .await
            .unwrap();
        assert_eq!(name(&first).as_deref(), Some("demo"));
        let manifest = files.peek_text("/repo/package.json").unwrap();
        files.seed([(
            "/repo/package.json",
            manifest.replace("\"demo\"", "\"dema\"").as_str(),
        )]);
        let plain = r
            .call("architecture.discover", json!({ "root": "/repo" }))
            .await
            .unwrap();
        assert_eq!(name(&plain).as_deref(), Some("demo"), "the kept model");
        let fresh = r
            .call(
                "architecture.discover",
                json!({ "root": "/repo", "fresh": true }),
            )
            .await
            .unwrap();
        assert_eq!(name(&fresh).as_deref(), Some("dema"));
    });
}

#[test]
fn the_saved_document_is_written_then_read_back() {
    smol::block_on(async {
        let r = rig();
        let none = r
            .call("architecture.saved.read", json!({ "root": "/repo" }))
            .await
            .unwrap();
        assert_eq!(none, Value::Null);
        let document = ArchDocument::new(model());
        let wrote = r
            .call(
                "architecture.saved.write",
                json!({ "root": "/repo", "document": document }),
            )
            .await
            .unwrap();
        assert_eq!(wrote, json!({}));
        let read = r
            .call("architecture.saved.read", json!({ "root": "/repo" }))
            .await
            .unwrap();
        let back: ArchDocument = serde_json::from_value(read).unwrap();
        assert_eq!(back, document);
        let discovered = r
            .call("architecture.discover", json!({ "root": "/repo" }))
            .await
            .unwrap();
        assert_eq!(discovered["saved"], "present");
        assert!(discovered["savedDocument"].is_object());
    });
}

#[test]
fn an_export_plan_and_an_excerpt_have_the_names_and_words_of_the_wire() {
    smol::block_on(async {
        let r = rig();
        let discovered = r
            .call("architecture.discover", json!({ "root": "/repo" }))
            .await
            .unwrap();
        let m = discovered["model"].clone();
        let params = |choice: Option<Value>| {
            let mut p = json!({ "root": "/repo", "model": m, "sections": sections() });
            if let Some(c) = choice {
                p["choice"] = c;
            }
            p
        };
        for (choice, expected_path, recommended) in [
            (Some(json!({ "kind": "readme" })), "README.md", "readme"),
            (
                Some(json!({ "kind": "docs" })),
                "docs/architecture.md",
                "readme",
            ),
            (
                Some(json!({ "kind": "other", "path": "notes/arch.md" })),
                "notes/arch.md",
                "readme",
            ),
            (None, "README.md", "readme"),
        ] {
            let plan = r
                .call("architecture.export.preview", params(choice))
                .await
                .unwrap();
            let keys: Vec<&str> = plan
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(keys, ["files", "preview", "recommended", "readmeLines"]);
            assert_eq!(plan["recommended"], json!({ "kind": recommended }));
            let file = &plan["files"][0];
            assert_eq!(file["path"], expected_path);
            let file_keys: Vec<&str> = file
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                file_keys,
                ["path", "exists", "change", "lines", "regionLines"]
            );
            assert!(plan["preview"].as_str().unwrap().contains("```mermaid"));
            let typed: ExportPlan = serde_json::from_value(plan).unwrap();
            assert_eq!(typed.files[0].path, expected_path);
        }
        let docs = r
            .call(
                "architecture.export.preview",
                params(Some(json!({ "kind": "docs" }))),
            )
            .await
            .unwrap();
        assert_eq!(docs["files"][0]["change"], "newFile");
        assert_eq!(docs["files"][0]["exists"], false);
        assert_eq!(docs["files"][1]["path"], "README.md");
        assert_eq!(docs["files"][1]["change"], "linkAdded");
        // With `changes`, the document starts with what changed since the baseline.
        let mut base: ArchModel = serde_json::from_value(m.clone()).unwrap();
        base.containers.clear();
        let mut with_changes = params(None);
        with_changes["changes"] = json!({ "since": "v1", "base": base });
        let plan = r
            .call("architecture.export.preview", with_changes)
            .await
            .unwrap();
        let preview = plan["preview"].as_str().unwrap();
        assert!(preview.contains("### What changed since v1\n"), "{preview}");
        assert!(preview.contains("| NEW |"));
        let without = r
            .call("architecture.export.preview", params(None))
            .await
            .unwrap();
        assert!(
            !without["preview"]
                .as_str()
                .unwrap()
                .contains("What changed")
        );

        let written = r
            .call(
                "architecture.export.write",
                params(Some(json!({ "kind": "docs" }))),
            )
            .await
            .unwrap();
        assert_eq!(
            written,
            json!({ "written": ["docs/architecture.md", "README.md"] })
        );
        let again = r
            .call(
                "architecture.export.write",
                params(Some(json!({ "kind": "docs" }))),
            )
            .await
            .unwrap();
        assert_eq!(again, json!({ "written": [] }));

        let excerpt = r
            .call(
                "architecture.excerpt",
                json!({ "root": "/repo", "path": "src/server.js", "start": 2, "lines": 1 }),
            )
            .await
            .unwrap();
        let keys: Vec<&str> = excerpt
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "path",
                "firstLine",
                "lines",
                "citedStart",
                "citedLines",
                "masked"
            ]
        );
        assert_eq!(excerpt["citedStart"], 2);
        assert_eq!(excerpt["citedLines"], 1);
        assert_eq!(excerpt["masked"], false);
        let typed: Excerpt = serde_json::from_value(excerpt).unwrap();
        assert!(typed.lines.iter().any(|l| l.contains("express()")));
    });
}

#[test]
fn errors_of_the_service_arrive_with_their_codes() {
    smol::block_on(async {
        let r = rig();
        let relative = r
            .call("architecture.discover", json!({ "root": "repo" }))
            .await
            .unwrap_err();
        assert_eq!(relative.code(), ErrorCode::InvalidArgument);
        let missing = r
            .call("architecture.discover", json!({ "root": "/nowhere" }))
            .await
            .unwrap_err();
        assert_eq!(missing.code(), ErrorCode::NotFound);
        let no_file = r
            .call(
                "architecture.excerpt",
                json!({ "root": "/repo", "path": "nope.rs", "start": 1, "lines": 3 }),
            )
            .await
            .unwrap_err();
        assert_eq!(no_file.code(), ErrorCode::NotFound);
        // A path that leaves the folder never reaches the service: validation refuses it.
        assert!(!r.valid(
            "architecture.export.preview",
            export_params(Some(json!({ "kind": "other", "path": "a/../b.md" })))
        ));
        // A path inside the folder that is not a Markdown document is the service's to refuse.
        let not_markdown = r
            .call(
                "architecture.export.preview",
                export_params(Some(json!({ "kind": "other", "path": "src/server.js" }))),
            )
            .await
            .unwrap_err();
        assert_eq!(not_markdown.code(), ErrorCode::InvalidArgument);
    });
}

struct OneRepo {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for OneRepo {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        (id == &self.info.id).then(|| (self.info.clone(), self.engine.clone()))
    }
}

/// A compose file of an API built from the folder and `extra` services.
fn compose(extra: &str) -> String {
    format!("services:\n  api:\n    build: .\n{extra}")
}

/// The group over a scripted repository: v1 (an API) and v2 (a cache added), tagged `v1`, and
/// the in-memory folder `/repo` of the other tests.
fn history_rig() -> (Rig, String, String) {
    let b = ScenarioBuilder::new()
        .commit(
            "c1",
            ScenarioCommit::new()
                .file("docker-compose.yml", compose(""))
                .file("README.md", "# Shop\n\nThe first version.\n")
                .message("First"),
        )
        .tag("v1", None, None)
        .commit(
            "c2",
            ScenarioCommit::new()
                .file(
                    "docker-compose.yml",
                    compose("  cache:\n    image: redis:7\n"),
                )
                .message("Second"),
        );
    let data = b.build();
    (
        rig_over(&data),
        data.repo.id.as_str().to_owned(),
        b.oid("c1").as_str().to_owned(),
    )
}

/// The group over the scripted repository `data` and the in-memory folder `/repo`.
fn rig_over(data: &ScenarioData) -> Rig {
    let git = InMemoryReadModel::new(data);
    let fs = InMemoryFileSystem::default();
    fs.seed([(
        "/repo/docker-compose.yml",
        compose("  db:\n    image: postgres:16\n"),
    )]);
    let service = Arc::new(ArchitectureService::new(ArchitectureDeps {
        fs: Arc::new(fs),
        repos: Arc::new(OneRepo {
            info: data.repo.clone(),
            engine: GitEngine::from(git.engine()),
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
        gateway: None,
        analysis_settings: Arc::new(FixedAnalysis),
        random: Arc::new(FixedRandom),
    }));
    let methods = architecture_methods(ArchitectureApiDeps { service })
        .methods()
        .to_vec();
    Rig {
        methods,
        events: Arc::new(Recorder::default()),
    }
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[test]
fn the_methods_of_a_repositorys_history_are_served_with_the_names_of_the_wire() {
    smol::block_on(async {
        let (r, repo, c1) = history_rig();

        let at = r
            .call(
                "architecture.discoverAt",
                json!({ "repoId": repo, "rev": "v1" }),
            )
            .await
            .unwrap();
        assert_eq!(keys(&at), ["model", "oid", "time", "cached"]);
        assert_eq!(at["oid"], c1.as_str());
        assert_eq!(at["cached"], false);
        let typed: DiscoveredAt = serde_json::from_value(at).unwrap();
        assert!(typed.model.containers.iter().all(|c| &*c.name != "cache"));
        let again = r
            .call(
                "architecture.discoverAt",
                json!({ "repoId": repo, "rev": c1 }),
            )
            .await
            .unwrap();
        assert_eq!(again["cached"], true);

        let baselines = r
            .call("architecture.baselines", json!({ "repoId": repo }))
            .await
            .unwrap();
        assert_eq!(keys(&baselines), ["head", "commitsAgo", "daysAgo", "tags"]);
        assert_eq!(keys(&baselines["head"]), ["oid", "time", "summary"]);
        assert_eq!(baselines["head"]["summary"], "Second");
        assert_eq!(baselines["tags"][0]["name"], "v1");
        assert_eq!(baselines["tags"][0]["oid"], c1.as_str());
        assert_eq!(baselines["tags"][0]["summary"], "First");
        let typed: ArchitectureBaselineRevisions = serde_json::from_value(baselines).unwrap();
        assert_eq!(typed.commits_ago, []);

        let ages = r
            .call("architecture.ages", json!({ "repoId": repo }))
            .await
            .unwrap();
        assert_eq!(
            keys(&ages),
            ["head", "windowDays", "parts", "probes", "cut"]
        );
        assert_eq!(ages["windowDays"], 90);
        let typed: Ages = serde_json::from_value(ages.clone()).unwrap();
        let cache = typed
            .parts
            .iter()
            .find(|(id, _)| id.as_str().ends_with("#cache"))
            .map(|(id, _)| id.as_str().to_owned())
            .unwrap();
        let seen = &ages["parts"][cache.as_str()];
        assert_eq!(keys(seen), ["by", "after", "exact"]);
        assert_eq!(seen["after"]["oid"], c1.as_str());
        assert_eq!(seen["exact"], true);
        // The root dates what it holds, with no `after`.
        let root = typed
            .parts
            .iter()
            .find(|(_, s)| s.after.is_none())
            .map(|(id, _)| id.as_str().to_owned())
            .unwrap();
        assert_eq!(keys(&ages["parts"][root.as_str()]), ["by", "exact"]);

        let summary = r
            .call(
                "architecture.summary",
                json!({ "roots": ["/repo", "/nowhere"] }),
            )
            .await
            .unwrap();
        assert_eq!(keys(&summary), ["summaries"]);
        let first = &summary["summaries"][0];
        assert_eq!(
            keys(first),
            [
                "root",
                "source",
                "services",
                "dataStores",
                "cachesOnly",
                "externals",
                "counts"
            ]
        );
        assert_eq!(first["source"], "quick");
        assert_eq!(first["dataStores"], json!(["PostgreSQL"]));
        assert_eq!(summary["summaries"][1]["source"], "nothing");
        let typed: ArchitectureSummaries = serde_json::from_value(summary).unwrap();
        assert_eq!(typed.summaries.len(), 2);

        let excerpt = r
            .call(
                "architecture.excerptAt",
                json!({ "repoId": repo, "rev": "v1", "path": "README.md", "start": 3, "lines": 1 }),
            )
            .await
            .unwrap();
        let typed: Excerpt = serde_json::from_value(excerpt).unwrap();
        assert_eq!(typed.cited_start, 3);
        assert!(typed.lines.iter().any(|l| l.contains("first version")));

        let cleared = r.call("architecture.cache.clear", json!({})).await.unwrap();
        assert_eq!(cleared, json!({}));
        let after = r
            .call(
                "architecture.discoverAt",
                json!({ "repoId": repo, "rev": c1 }),
            )
            .await
            .unwrap();
        assert_eq!(after["cached"], false);
    });
}

#[test]
fn errors_of_a_repositorys_history_arrive_with_their_codes() {
    smol::block_on(async {
        let (r, repo, _) = history_rig();
        let closed = r
            .call("architecture.ages", json!({ "repoId": "closed-repo" }))
            .await
            .unwrap_err();
        assert_eq!(closed.code(), ErrorCode::NotFound);
        let unknown = r
            .call(
                "architecture.discoverAt",
                json!({ "repoId": repo, "rev": "no-such-tag" }),
            )
            .await
            .unwrap_err();
        assert_eq!(unknown.code(), ErrorCode::UnknownRevision);
        let missing = r
            .call(
                "architecture.excerptAt",
                json!({ "repoId": repo, "rev": "v1", "path": "nope.rs", "start": 1, "lines": 1 }),
            )
            .await
            .unwrap_err();
        assert_eq!(missing.code(), ErrorCode::NotFound);
    });
}

/// `architecture.removals` over a history whose second commit removes the cache: the parts it
/// names come with the commit that removed them and the last that held them.
#[test]
fn the_removals_of_a_baseline_are_served_with_the_names_of_the_wire() {
    smol::block_on(async {
        let b = ScenarioBuilder::new()
            .commit(
                "c1",
                ScenarioCommit::new()
                    .file(
                        "docker-compose.yml",
                        compose("  cache:\n    image: redis:7\n"),
                    )
                    .message("First"),
            )
            .tag("v1", None, None)
            .commit(
                "c2",
                ScenarioCommit::new()
                    .file("docker-compose.yml", compose(""))
                    .message("Drop the cache"),
            );
        let data = b.build();
        let r = rig_over(&data);
        let repo = data.repo.id.as_str().to_owned();
        let v1: DiscoveredAt = serde_json::from_value(
            r.call(
                "architecture.discoverAt",
                json!({ "repoId": repo, "rev": "v1" }),
            )
            .await
            .unwrap(),
        )
        .unwrap();
        let cache = v1
            .model
            .containers
            .iter()
            .find(|c| &*c.name == "cache")
            .unwrap()
            .id
            .clone();
        let api = v1
            .model
            .containers
            .iter()
            .find(|c| &*c.name == "api")
            .unwrap()
            .id
            .clone();
        let out = r
            .call(
                "architecture.removals",
                json!({ "repoId": repo, "base": "v1", "ids": [cache, api] }),
            )
            .await
            .unwrap();
        assert_eq!(keys(&out), ["head", "base", "parts"]);
        let (c1, c2) = (b.oid("c1"), b.oid("c2"));
        assert_eq!(out["head"], c2.as_str());
        assert_eq!(out["base"], c1.as_str());
        assert_eq!(keys(&out["parts"]), [cache.as_str()]);
        let gone = &out["parts"][cache.as_str()];
        assert_eq!(keys(gone), ["by", "last", "exact"]);
        assert_eq!(gone["by"]["oid"], c2.as_str());
        assert_eq!(gone["by"]["summary"], "Drop the cache");
        assert_eq!(gone["last"]["oid"], c1.as_str());
        assert_eq!(gone["exact"], true);
        let typed: Removals = serde_json::from_value(out).unwrap();
        assert!(typed.parts.contains_key(&cache));

        let unknown = r
            .call(
                "architecture.removals",
                json!({ "repoId": repo, "base": "no-such-tag", "ids": [] }),
            )
            .await
            .unwrap_err();
        assert_eq!(unknown.code(), ErrorCode::UnknownRevision);
    });
}

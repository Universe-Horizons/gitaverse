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
    ArchitectureDiscoverParams, ArchitectureExcerptParams, ArchitectureExportParams,
    ArchitectureExportWritten, ArchitectureProgressPayload, ArchitectureSavedWriteParams,
    architecture_methods,
};
use gitaverse_application::analysis::{InlinePool, RepoResolver};
use gitaverse_application::architecture::model::{ArchDocument, ArchModel, ExportSections};
use gitaverse_application::architecture::{
    ArchitectureDeps, ArchitectureService, Discovered, Excerpt, ExportChoice, ExportPlan, Phase,
    SavedFile,
};
use gitaverse_application::{SettingsService, SettingsServiceDeps};
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ErrorCode, Result as KResult};
use gitaverse_ports::{GitEngine, Platform};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore, InMemoryFileSystem};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

struct NoRepos;

impl RepoResolver for NoRepos {
    fn resolve(&self, _id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        None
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
    let fs = InMemoryFileSystem::default();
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
        fs: Arc::new(fs),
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
    }))
}

fn rig() -> Rig {
    let methods = architecture_methods(ArchitectureApiDeps { service: service() })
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
        ]
    );
    let group = architecture_methods(ArchitectureApiDeps { service: service() });
    assert_eq!(group.name(), "architecture");
    assert_eq!(group.event_names(), ARCHITECTURE_EVENT_NAMES);
    assert_eq!(ARCHITECTURE_EVENT_NAMES, ["architecture.progress"]);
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
}

#[test]
fn parameter_and_result_types_survive_a_json_round_trip() {
    let discover = ArchitectureDiscoverParams {
        root: "/repo".into(),
        repo_id: Some("r-1".into()),
    };
    assert_eq!(
        round_trip(&discover),
        json!({ "root": "/repo", "repoId": "r-1" })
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
    };
    let json = round_trip(&export);
    assert_eq!(
        json["choice"],
        json!({ "kind": "other", "path": "docs/x.md" })
    );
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

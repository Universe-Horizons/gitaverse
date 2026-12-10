//! `ArchitectureService` on a real history (real git in an isolated environment): the shop of the
//! architecture fixtures committed as v1, v2 and v3, with tags `v1` and `v2`. The model read
//! from each commit is the golden model of the detectors' own tests; the ages pin each young
//! part to the commit that added it; the diff of the models read from git is the diff of the two
//! golden models; the baselines list the tags; an excerpt is read from a file deleted since; an
//! export of what changed since `v1` marks the parts new, changed and removed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the golden files are read with std::fs (the crate \
              under test still does no I/O)"
)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_app_analysis::{InlinePool, RepoResolver};
use gitaverse_app_architecture::model::{ArchModel, ElementId, Status, diff};
use gitaverse_app_architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService, ExportChange, ExportChanges,
    ExportRequest, Progress,
};
use gitaverse_application_testing::{RealGitEngineOptions, real_git_engine_factory};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::{ArchHistory, polyglot_history};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{FileSystemPort, GitEngine};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};
use serde_json::Value;

struct Fixed {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for Fixed {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        (id == &self.info.id).then(|| (self.info.clone(), self.engine.clone()))
    }
}

struct NoLayers;

impl ArchSettingsSource for NoLayers {
    fn layers(&self, _root: &str) -> Option<LayerMap> {
        None
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn golden_path(version: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../gitaverse-arch-detect/tests/golden/models/polyglot-{version}.expected.json"
    ))
}

/// The golden model of the shop's `version`.
fn golden(version: &str) -> ArchModel {
    serde_json::from_str(&std::fs::read_to_string(golden_path(version)).unwrap()).unwrap()
}

/// `model` as JSON without its coverage.
fn without_coverage(model: &ArchModel) -> Value {
    let mut value = serde_json::to_value(model).unwrap();
    value.as_object_mut().unwrap().remove("coverage");
    value
}

struct Rig {
    env: IsolatedGitEnv,
    history: ArchHistory,
    service: ArchitectureService,
    id: RepoId,
}

async fn rig() -> (Rig, gitaverse_application_testing::RealGitEngineFactory) {
    let env = IsolatedGitEnv::new();
    let root = env.root().join("shop");
    let history = polyglot_history(&env, &root).unwrap();
    let engines = real_git_engine_factory(&env, RealGitEngineOptions::default())
        .await
        .unwrap();
    let engine = engines.engine();
    let info = engine.discovery.discover(&root, &o()).await.unwrap();
    let id = info.id.clone();
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::new(OsFileSystem::new()) as Arc<dyn FileSystemPort>,
        repos: Arc::new(Fixed { info, engine }),
        settings: Arc::new(NoLayers),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
    });
    (
        Rig {
            env,
            history,
            service,
            id,
        },
        engines,
    )
}

impl Rig {
    async fn at(&self, rev: &str) -> ArchModel {
        self.service
            .discover_at(&self.id, rev, &o())
            .await
            .unwrap()
            .model
    }
}

fn id_of(model: &ArchModel, kind: &str, name: &str) -> ElementId {
    let found = match kind {
        "container" => model
            .containers
            .iter()
            .find(|c| &*c.name == name)
            .map(|c| c.id.clone()),
        "external" => model
            .externals
            .iter()
            .find(|c| &*c.name == name)
            .map(|c| c.id.clone()),
        "entity" => model
            .entities
            .iter()
            .find(|c| &*c.name == name)
            .map(|c| c.id.clone()),
        "pipeline" => model
            .pipelines
            .iter()
            .find(|c| &*c.name == name)
            .map(|c| c.id.clone()),
        "environment" => model
            .environments
            .iter()
            .find(|c| &*c.name == name)
            .map(|c| c.id.clone()),
        _ => None,
    };
    found.unwrap_or_else(|| panic!("no {kind} {name}"))
}

#[test]
fn each_commit_gives_the_golden_model_of_its_version() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let v1 = r.service.discover_at(&r.id, "v1", &o()).await.unwrap();
        assert_eq!(v1.oid, r.history.commits[0]);
        assert!(!v1.cached);
        assert_eq!(without_coverage(&v1.model), without_coverage(&golden("v1")));
        assert_eq!(
            without_coverage(&r.at("v2").await),
            without_coverage(&golden("v2"))
        );
        assert_eq!(
            without_coverage(&r.at("HEAD").await),
            without_coverage(&golden("v3"))
        );
        // A second read is the cache's.
        let again = r
            .service
            .discover_at(&r.id, &r.history.commits[0], &o())
            .await
            .unwrap();
        assert!(again.cached);
        assert_eq!(again.model, v1.model);
        assert_eq!(again.time, v1.time);
        engines.dispose().await;
    });
}

#[test]
fn ages_pin_each_young_part_to_the_commit_that_added_it() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let ages = r.service.ages(&r.id, &o()).await.unwrap();
        let head = r.at("HEAD").await;
        let [c1, c2, c3] = &r.history.commits;
        assert_eq!(&ages.head, c3);
        assert!(!ages.cut);
        let added = |kind: &str, name: &str, by: &str, after: &str| {
            let seen = ages
                .parts
                .get(&id_of(&head, kind, name))
                .unwrap_or_else(|| panic!("{name} has no age"));
            assert_eq!(
                (
                    seen.by.oid.as_str(),
                    seen.after.as_ref().map(|a| a.oid.as_str()),
                    seen.exact
                ),
                (by, Some(after), true),
                "{name}"
            );
        };
        added("container", "worker", c2, c1);
        added("container", "redis", c2, c1);
        added("external", "SendGrid", c2, c1);
        added("external", "Stripe", c3, c2);
        added("entity", "Payment", c3, c2);
        // The history is three commits: the window reaches the root, which dates what it holds.
        for name in ["api", "db"] {
            let seen = &ages.parts[&id_of(&head, "container", name)];
            assert_eq!(
                (seen.by.oid.as_str(), seen.after.as_ref(), seen.exact),
                (c1.as_str(), None, true),
                "{name}"
            );
        }
        // The mailer is gone at HEAD: no entry.
        let v1 = r.at("v1").await;
        assert!(!ages.parts.contains_key(&id_of(&v1, "container", "mailer")));
        // Each time is the commit's author time, the same as the model's.
        let at2 = r.service.discover_at(&r.id, c2, &o()).await.unwrap();
        let worker = &ages.parts[&id_of(&head, "container", "worker")];
        assert_eq!(worker.by.time, at2.time);
        assert_eq!(worker.by.summary, "Shop v2");
        engines.dispose().await;
    });
}

#[test]
fn the_diff_of_the_models_read_from_git_is_the_diff_of_the_golden_models() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let base = r.at("v1").await;
        let head = r.at("HEAD").await;
        let from_git = diff(&base, &head);
        assert_eq!(from_git, diff(&golden("v1"), &golden("v3")));
        // The table of the wave 2 golden document: 36 rows NEW, 4 CHANGED, 7 REMOVED.
        assert_eq!(
            (
                from_git.counts.new,
                from_git.counts.changed,
                from_git.counts.removed
            ),
            (36, 4, 7)
        );
        // Every container and external system with a status, by name.
        let mut statuses: BTreeMap<String, Status> = BTreeMap::new();
        for c in head.containers.iter().chain(base.containers.iter()) {
            let s = from_git.status_of(&c.id).unwrap();
            if s != Status::Unchanged {
                statuses.insert(format!("container {}", c.name), s);
            }
        }
        for e in head.externals.iter().chain(base.externals.iter()) {
            let s = from_git.status_of(&e.id).unwrap();
            if s != Status::Unchanged {
                statuses.insert(format!("external {}", e.name), s);
            }
        }
        let expected: BTreeMap<String, Status> = [
            ("container worker", Status::New),
            ("container redis", Status::New),
            ("external SendGrid", Status::New),
            ("external Stripe", Status::New),
            ("external GitHub Container Registry", Status::New),
            ("container db", Status::Changed),
            ("container api", Status::Changed),
            ("container mailer", Status::Removed),
            ("external SMTP server", Status::Removed),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        assert_eq!(statuses, expected);
        // Some of the other kinds.
        for (kind, name) in [
            ("entity", "Payment"),
            ("pipeline", "Deploy"),
            ("environment", "staging"),
            ("environment", "production"),
        ] {
            assert_eq!(
                from_git.status_of(&id_of(&head, kind, name)),
                Some(Status::New),
                "{kind} {name}"
            );
        }
        engines.dispose().await;
    });
}

#[test]
fn baselines_list_the_tags_and_an_excerpt_reads_a_file_deleted_since() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let [c1, c2, c3] = &r.history.commits;
        let b = r.service.baselines(&r.id, &o()).await.unwrap();
        assert_eq!(&b.head.as_ref().unwrap().oid, c3);
        let tags: Vec<(&str, &str)> = b
            .tags
            .iter()
            .map(|(n, rev)| (n.as_str(), rev.oid.as_str()))
            .collect();
        assert_eq!(tags, [("v2", c2.as_str()), ("v1", c1.as_str())]);
        assert_eq!(b.tags[0].1.summary, "Shop v2");
        assert_eq!(b.commits_ago, []);

        let x = r
            .service
            .excerpt_at(&r.id, "v1", "services/mailer/package.json", 1, 2, &o())
            .await
            .unwrap();
        assert_eq!(x.path, "services/mailer/package.json");
        assert_eq!(x.first_line, 1);
        assert!(x.lines.concat().contains("mailer"), "{:?}", x.lines);
        let gone = r
            .service
            .excerpt_at(&r.id, "HEAD", "services/mailer/package.json", 1, 2, &o())
            .await
            .unwrap_err();
        assert_eq!(gone.code(), gitaverse_kernel::ErrorCode::NotFound);
        engines.dispose().await;
    });
}

#[test]
fn an_export_of_what_changed_since_v1_marks_the_worker_new_db_changed_and_the_mailer_removed() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let base = r.at("v1").await;
        let root = r.env.root().join("shop");
        let root = root.to_str().unwrap();
        let quiet = |_: Progress| {};
        let model = r
            .service
            .discover(root, Some(&r.id), &quiet, &o())
            .await
            .unwrap()
            .model;
        let request = ExportRequest {
            changes: Some(ExportChanges {
                since: "v1".to_owned(),
                base,
            }),
            ..ExportRequest::default()
        };
        let plan = r
            .service
            .export_preview(root, &model, &request, &o())
            .await
            .unwrap();
        let doc = &plan.preview;
        let start = doc.find("### What changed since v1\n").unwrap();
        let end = doc.find("### System context").unwrap();
        assert!(start < end);
        let section = doc.get(start..end).unwrap();
        for wanted in [
            "worker<br/>NEW · ",
            "db<br/>CHANGED · ",
            "mailer<br/>REMOVED · ",
            "| worker (container) | NEW |",
            "| db (container) | CHANGED |",
            "| mailer (container) | REMOVED |",
        ] {
            assert!(section.contains(wanted), "{wanted} missing from\n{section}");
        }
        assert_eq!(gitaverse_arch_export::lint(doc), Vec::new());
        let written = r
            .service
            .export_write(root, &model, &request, &o())
            .await
            .unwrap();
        assert_ne!(written, Vec::<String>::new());
        let again = r
            .service
            .export_preview(root, &model, &request, &o())
            .await
            .unwrap();
        assert!(
            again
                .files
                .iter()
                .all(|f| f.change == ExportChange::Unchanged)
        );
        engines.dispose().await;
    });
}

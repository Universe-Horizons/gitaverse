//! `ArchitectureService` on a real history (real git in an isolated environment): the shop of the
//! architecture fixtures committed as v1, v2 and v3, with tags `v1` and `v2`. The model read
//! from each commit is the golden model of the detectors' own tests; the ages pin each young
//! part to the commit that added it; the diff of the models read from git is the diff of the two
//! golden models; the baselines list the tags; an excerpt is read from a file deleted since; an
//! export of what changed since `v1` marks the parts new, changed and removed; and `ages` reads
//! three models, then none, then two after one more commit; a model saved from a full read has
//! no drift on a quick read; after a merge, the day-based baselines stay on the first parents;
//! the mailer of v1 is found removed by v3, and a cancelled search stops between two models.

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
use gitaverse_app_architecture::model::{ArchDocument, ArchModel, ElementId, Status, diff};
use gitaverse_app_architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService, Drift, ExportChange, ExportChanges,
    ExportRequest, Progress, SummarySource,
};
use gitaverse_application_testing::{RealGitEngineOptions, real_git_engine_factory};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::{ArchHistory, polyglot_history};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Release};
use gitaverse_ports::{DocumentStorePort, FileSystemPort, GitEngine, VersionedDocument};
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

/// The default analysis settings (flows are not used here).
struct DefaultAnalysis;

impl gitaverse_app_analysis::AnalysisSettingsSource for DefaultAnalysis {
    fn read(&self, _repo_path: &str) -> gitaverse_app_analysis::AnalysisSettings {
        gitaverse_app_analysis::AnalysisSettings::default()
    }
}

/// Fixed random bytes (flows are not used here).
struct ZeroRandom;

impl gitaverse_ports::SecureRandomPort for ZeroRandom {
    fn bytes(&self, length: usize) -> gitaverse_kernel::Result<Vec<u8>> {
        Ok(vec![0; length])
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
    rig_with(Arc::new(InMemoryDocumentStore::new())).await
}

/// A rig whose service keeps its cache in `documents`.
async fn rig_with(
    documents: Arc<dyn DocumentStorePort>,
) -> (Rig, gitaverse_application_testing::RealGitEngineFactory) {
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
        documents,
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(DefaultAnalysis),
        random: Arc::new(ZeroRandom),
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

/// Runs git in the fixture's isolated environment, in the repository at `root`.
fn git(r: &Rig, root: &Path, args: &[&str], date: Option<i64>) {
    let mut cmd = r.env.command(root);
    cmd.args(args);
    if let Some(t) = date {
        cmd.env("GIT_AUTHOR_DATE", format!("@{t} +0000"))
            .env("GIT_COMMITTER_DATE", format!("@{t} +0000"));
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// The review's count of the models `ages` reads: three on the first call (HEAD, the root
/// commit, and the middle one the bisection asks for), none on the second (the stored answer),
/// and after one more commit two (the new HEAD, and the stored head's model from the cache),
/// dating only the part that commit added.
#[test]
fn ages_read_three_models_then_none_then_two_after_one_more_commit() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let first = r.service.ages(&r.id, &o()).await.unwrap();
        assert_eq!(first.probes, 3);
        let second = r.service.ages(&r.id, &o()).await.unwrap();
        assert_eq!(second, first, "the stored answer");

        let [_, _, c3] = &r.history.commits;
        let t3 = r.service.discover_at(&r.id, c3, &o()).await.unwrap().time;
        let root = r.env.root().join("shop");
        let compose = root.join("docker-compose.yml");
        let text = std::fs::read_to_string(&compose).unwrap();
        let more = text.replacen(
            "\nvolumes:\n",
            "\n  search:\n    image: elasticsearch:8\nvolumes:\n",
            1,
        );
        assert_ne!(more, text);
        std::fs::write(&compose, more).unwrap();
        git(&r, &root, &["add", "docker-compose.yml"], None);
        git(
            &r,
            &root,
            &["commit", "-q", "-m", "Search"],
            Some(t3 + 3_600),
        );

        let next = r.service.ages(&r.id, &o()).await.unwrap();
        assert_ne!(&next.head, c3);
        assert_eq!(next.probes, 2);
        let head = r.at("HEAD").await;
        let search = id_of(&head, "container", "search");
        let seen = &next.parts[&search];
        assert_eq!(
            (
                seen.by.oid.as_str(),
                seen.after.as_ref().map(|a| a.oid.as_str()),
                seen.exact
            ),
            (next.head.as_str(), Some(c3.as_str()), true)
        );
        let mut rest = next.parts.clone();
        rest.remove(&search);
        assert_eq!(rest, first.parts);
        engines.dispose().await;
    });
}

/// The folder home's indicator is only as good as the quick read: a model saved from a full
/// read of the shop, then summarised by a quick read of the same files, has drifted nowhere.
#[test]
fn a_model_saved_from_a_full_read_shows_no_drift_on_a_quick_read_of_the_same_folder() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let root = r.env.root().join("shop");
        let root = root.to_str().unwrap();
        let found = r
            .service
            .discover(root, Some(&r.id), &|_: Progress| {}, &o())
            .await
            .unwrap();
        let document = ArchDocument::new(found.model);
        r.service.write_saved(root, &document, &o()).await.unwrap();
        let out = r.service.summaries(&[root.to_owned()], &o()).await.unwrap();
        assert_eq!(out[0].source, SummarySource::Saved);
        assert_eq!(out[0].drift, Some(Drift::default()));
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
        assert_eq!(gone.code(), ErrorCode::NotFound);
        engines.dispose().await;
    });
}

/// Seconds in a day.
const DAY: i64 = 86_400;

/// The commit `rev` names in the repository at `root`.
fn rev_parse(r: &Rig, root: &Path, rev: &str) -> String {
    let out = r
        .env
        .command(root)
        .args(["rev-parse", "--verify", rev])
        .output()
        .unwrap();
    assert!(out.status.success(), "git rev-parse {rev}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A merge whose second parent holds the newest commit before the cutoff: 7 and 30 days ago
/// answer the commit of HEAD's first-parent chain, as `git log --first-parent --until` does.
#[test]
fn a_day_based_baseline_answers_the_first_parent_commit_across_a_merge() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let [_, _, c3] = &r.history.commits;
        let t3 = r.service.discover_at(&r.id, c3, &o()).await.unwrap().time;
        let root = r.env.root().join("shop");
        // A side branch from the shop's HEAD with one commit on day 9 after it.
        git(&r, &root, &["switch", "-q", "-c", "side"], None);
        std::fs::write(root.join("SIDE.md"), "side\n").unwrap();
        git(&r, &root, &["add", "SIDE.md"], None);
        git(
            &r,
            &root,
            &["commit", "-q", "-m", "Side work"],
            Some(t3 + 9 * DAY),
        );
        let side = rev_parse(&r, &root, "HEAD");
        // Back on the first branch: one commit on day 5, then the merge on day 40.
        git(&r, &root, &["switch", "-q", "-"], None);
        std::fs::write(root.join("MAIN.md"), "main\n").unwrap();
        git(&r, &root, &["add", "MAIN.md"], None);
        git(
            &r,
            &root,
            &["commit", "-q", "-m", "Main work"],
            Some(t3 + 5 * DAY),
        );
        let main = rev_parse(&r, &root, "HEAD");
        git(
            &r,
            &root,
            &["merge", "-q", "--no-ff", "--no-edit", "side"],
            Some(t3 + 40 * DAY),
        );
        let merge = rev_parse(&r, &root, "HEAD");
        assert_eq!(rev_parse(&r, &root, "HEAD^2"), side);

        let b = r.service.baselines(&r.id, &o()).await.unwrap();
        assert_eq!(b.head.as_ref().unwrap().oid, merge);
        // 7 days before the merge is day 33 and 30 days is day 10: the side commit (day 9) is
        // the newest of HEAD's whole history before both, "Main work" (day 5) of its first
        // parents.
        let days: Vec<(u32, &str, i64)> = b
            .days_ago
            .iter()
            .take(2)
            .map(|(d, rev)| (*d, rev.oid.as_str(), rev.time))
            .collect();
        assert_eq!(
            days,
            [
                (7, main.as_str(), t3 + 5 * DAY),
                (30, main.as_str(), t3 + 5 * DAY)
            ]
        );
        assert!(
            b.days_ago.iter().all(|(_, rev)| rev.oid != side),
            "the side branch's commit is offered: {:?}",
            b.days_ago
        );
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

/// The search for what removed the parts of `v1`: the mailer went in v3 (its last commit is
/// v2's), the api is still there, a baseline off HEAD's first-parent chain gives nothing.
#[test]
fn the_mailer_of_v1_is_removed_by_v3_exactly_and_a_part_still_there_is_not_listed() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let [c1, c2, c3] = &r.history.commits;
        let v1 = r.at("v1").await;
        let mailer = id_of(&v1, "container", "mailer");
        let api = id_of(&v1, "container", "api");
        let out = r
            .service
            .removals(&r.id, "v1", &[mailer.clone(), api.clone()], &o())
            .await
            .unwrap();
        assert_eq!((&out.head, &out.base), (c3, c1));
        assert_eq!(out.parts.keys().collect::<Vec<_>>(), [&mailer]);
        let gone = &out.parts[&mailer];
        assert_eq!(
            (gone.by.oid.as_str(), gone.last.oid.as_str(), gone.exact),
            (c3.as_str(), c2.as_str(), true)
        );
        let at3 = r.service.discover_at(&r.id, c3, &o()).await.unwrap();
        assert_eq!(gone.by.time, at3.time);
        assert_eq!(gone.by.summary, "Shop v3");

        // A side branch from v2 with one commit: it holds the mailer, HEAD lacks it, but it is
        // not on HEAD's first-parent chain.
        let root = r.env.root().join("shop");
        git(&r, &root, &["switch", "-q", "-c", "side", "v2"], None);
        std::fs::write(root.join("SIDE.md"), "side\n").unwrap();
        git(&r, &root, &["add", "SIDE.md"], None);
        git(&r, &root, &["commit", "-q", "-m", "Side work"], None);
        let side = rev_parse(&r, &root, "HEAD");
        git(&r, &root, &["switch", "-q", "-"], None);
        assert_eq!(&rev_parse(&r, &root, "HEAD"), c3);
        let off = r
            .service
            .removals(&r.id, &side, std::slice::from_ref(&mailer), &o())
            .await
            .unwrap();
        assert_eq!(off.base, side);
        assert!(off.parts.is_empty(), "{off:?}");
        engines.dispose().await;
    });
}

/// An in-memory store that cancels `token` once the cache has written the first model it keeps
/// (its index names it before it is written).
struct CancelAfterFirstModel {
    inner: InMemoryDocumentStore,
    token: CancellationToken,
}

impl DocumentStorePort for CancelAfterFirstModel {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, gitaverse_kernel::Result<Option<VersionedDocument>>> {
        self.inner.read(name, opts)
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, gitaverse_kernel::Result<u64>> {
        Box::pin(async move {
            let out = self.inner.write(name, doc, expected_version, opts).await;
            if name.starts_with("architecture/m/") {
                self.token.cancel();
            }
            out
        })
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, gitaverse_kernel::Result<()>> {
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, gitaverse_kernel::Result<Vec<String>>> {
        self.inner.read_lines(name, opts)
    }

    fn remove<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, gitaverse_kernel::Result<()>> {
        self.inner.remove(name, opts)
    }
}

#[test]
fn a_cancelled_search_for_removals_stops_between_two_models() {
    smol::block_on(async {
        let token = CancellationToken::new();
        let store = Arc::new(CancelAfterFirstModel {
            inner: InMemoryDocumentStore::new(),
            token: token.clone(),
        });
        let (r, engines) = rig_with(Arc::clone(&store) as Arc<dyn DocumentStorePort>).await;
        let mailer = ElementId::container("services/mailer", "mailer");
        let e = r
            .service
            .removals(
                &r.id,
                "v1",
                &[mailer],
                &CallOptions::with_cancel(token.clone()),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert!(token.is_cancelled());
        let models: Vec<String> = store
            .inner
            .names()
            .into_iter()
            .filter(|n| n.starts_with("architecture/m/"))
            .collect();
        assert_eq!(models.len(), 1, "HEAD's model only: {models:?}");
        engines.dispose().await;
    });
}

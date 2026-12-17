//! Summaries of folders: saved, quick and nothing, a failing folder beside good ones; the drift
//! of a saved model; the names of data stores; `caches_only`; the bounded walk of a quick read.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_app_analysis::{InlinePool, RepoResolver};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{FileSystemPort, GitEngine};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};

use super::*;
use crate::fs_tests::Probe;
use crate::model::{Confidence, Container, External, ExternalCategory};
use crate::service::{ArchSettingsSource, ArchitectureDeps};

struct NoRepos;

impl RepoResolver for NoRepos {
    fn resolve(&self, _id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        None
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

fn service(fs: &Arc<Probe>) -> ArchitectureService {
    ArchitectureService::new(ArchitectureDeps {
        fs: Arc::clone(fs) as Arc<dyn FileSystemPort>,
        repos: Arc::new(NoRepos),
        settings: Arc::new(NoLayers),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(crate::fakes_tests::FixedAnalysis::default()),
        random: Arc::new(crate::fakes_tests::CountingRandom::default()),
    })
}

/// A compose file of `services` (`name: image`; an empty image is built from the folder).
fn compose(services: &[(&str, &str)]) -> String {
    let mut text = String::from("services:\n");
    for (name, image) in services {
        let how = if image.is_empty() {
            "build: .".to_owned()
        } else {
            format!("image: {image}")
        };
        text.push_str(&["  ", name, ":\n    ", &how, "\n"].concat());
    }
    text
}

fn seed_compose(fs: &Probe, root: &str, services: &[(&str, &str)]) {
    fs.inner
        .seed([(format!("{root}/docker-compose.yml"), compose(services))]);
}

fn summaries(s: &ArchitectureService, roots: &[&str]) -> Vec<RootSummary> {
    let roots: Vec<String> = roots.iter().map(|r| (*r).to_owned()).collect();
    smol::block_on(s.summaries(&roots, &o())).unwrap()
}

/// Saves the full discovery of `root` with `overrides`.
fn save(s: &ArchitectureService, root: &str, overrides: BTreeMap<ElementId, Override>) {
    let found = smol::block_on(s.discover(root, None, &quiet, &o())).unwrap();
    let mut document = ArchDocument::new(found.model);
    document.overrides = overrides;
    smol::block_on(s.write_saved(root, &document, &o())).unwrap();
}

#[test]
fn saved_quick_and_nothing_and_a_failing_folder_never_fails_the_call() {
    let fs = Probe::new();
    seed_compose(&fs, "/quick", &[("api", ""), ("db", "postgres:16")]);
    seed_compose(&fs, "/saved", &[("web", ""), ("cache", "redis:7")]);
    seed_compose(&fs, "/denied", &[("api", "")]);
    fs.unreadable("/denied");
    fs.inner.seed([("/file.txt", "not a folder")]);
    let s = service(&fs);
    save(&s, "/saved", BTreeMap::new());
    let out = summaries(
        &s,
        &["/quick", "/saved", "/missing", "/denied", "/file.txt"],
    );
    let sources: Vec<(&str, SummarySource)> =
        out.iter().map(|r| (r.root.as_str(), r.source)).collect();
    assert_eq!(
        sources,
        [
            ("/quick", SummarySource::Quick),
            ("/saved", SummarySource::Saved),
            ("/missing", SummarySource::Nothing),
            ("/denied", SummarySource::Nothing),
            ("/file.txt", SummarySource::Nothing),
        ]
    );
    let quick = &out[0];
    assert_eq!(quick.services, ["api"]);
    assert_eq!(quick.data_stores, ["PostgreSQL"]);
    assert!(!quick.caches_only);
    assert_eq!(quick.counts.services, 1);
    assert_eq!(quick.counts.data_stores, 1);
    assert_eq!(quick.drift, None);
    let saved = &out[1];
    assert_eq!(saved.services, ["web"]);
    assert_eq!(saved.data_stores, ["Redis"]);
    assert!(saved.caches_only);
    assert_eq!(
        saved.drift,
        Some(Drift::default()),
        "it agrees with the folder"
    );
    let nothing = &out[2];
    assert_eq!(nothing.services, Vec::<String>::new());
    assert_eq!(nothing.counts, ArchSummary::default());
    assert_eq!(nothing.drift, None);
}

#[test]
fn more_folders_than_run_at_once_keep_their_order() {
    let fs = Probe::new();
    let roots: Vec<String> = (0..9).map(|i| format!("/r{i}")).collect();
    for (i, r) in roots.iter().enumerate() {
        seed_compose(&fs, r, &[(&format!("svc{i}"), "")]);
    }
    let s = service(&fs);
    let refs: Vec<&str> = roots.iter().map(String::as_str).collect();
    let out = summaries(&s, &refs);
    let services: Vec<String> = out.iter().map(|r| r.services.concat()).collect();
    let expected: Vec<String> = (0..9).map(|i| format!("svc{i}")).collect();
    assert_eq!(services, expected);
}

#[test]
fn a_saved_model_shows_its_overrides_and_its_drift_from_the_manifests() {
    let fs = Probe::new();
    seed_compose(
        &fs,
        "/shop",
        &[("api", ""), ("mailer", "busybox:1"), ("db", "postgres:16")],
    );
    let s = service(&fs);
    let found = smol::block_on(s.discover("/shop", None, &quiet, &o())).unwrap();
    let api = found
        .model
        .containers
        .iter()
        .find(|c| &*c.name == "api")
        .unwrap()
        .id
        .clone();
    let db = found
        .model
        .containers
        .iter()
        .find(|c| &*c.name == "db")
        .unwrap()
        .id
        .clone();
    let mut overrides = BTreeMap::new();
    overrides.insert(
        api,
        Override {
            hidden: true,
            ..Override::default()
        },
    );
    overrides.insert(
        db,
        Override {
            name: Some(Arc::from("orders")),
            ..Override::default()
        },
    );
    save(&s, "/shop", overrides);
    // The manifests no longer declare the mailer, and now declare a worker.
    seed_compose(
        &fs,
        "/shop",
        &[("api", ""), ("worker", "busybox:1"), ("db", "postgres:16")],
    );
    let out = summaries(&s, &["/shop"]);
    let shop = &out[0];
    assert_eq!(shop.source, SummarySource::Saved);
    // The hidden api is not counted; the renamed database keeps its new name.
    assert_eq!(shop.services, ["mailer"]);
    assert_eq!(shop.counts.services, 1);
    assert_eq!(shop.data_stores, ["orders"]);
    assert_eq!(
        shop.drift,
        Some(Drift {
            added: 1,
            removed: 1
        })
    );
}

/// A data store of `kind` named `name`, running `image` (whose catalogue product is `product`).
fn store(name: &str, kind: ContainerKind, image: &str, product: Option<&str>) -> Container {
    Container {
        id: ElementId::container("docker-compose.yml", name),
        name: Arc::from(name),
        kind,
        root: None,
        technology: Vec::new(),
        image: Some(Arc::from(image)),
        product: product.map(Arc::from),
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        evidence: Vec::new(),
        confidence: Confidence::Exact,
        note: None,
    }
}

fn model_of(containers: Vec<Container>) -> ArchModel {
    ArchModel {
        containers,
        ..ArchModel::default()
    }
}

fn names_of(containers: Vec<Container>, overrides: &BTreeMap<ElementId, Override>) -> Vec<String> {
    let m = model_of(containers);
    let (shown, _) = apply_overrides(&m, overrides);
    summarise("/x", SummarySource::Saved, &shown, overrides).data_stores
}

#[test]
fn a_data_store_is_named_by_its_product_unless_that_would_not_tell_it_apart() {
    let none = BTreeMap::new();
    let pg = |name: &str| {
        store(
            name,
            ContainerKind::Database,
            "postgres:16",
            Some("postgresql"),
        )
    };
    // By its product.
    assert_eq!(names_of(vec![pg("db")], &none), ["PostgreSQL"]);
    // By its own name when the user renamed it.
    let mut renamed = BTreeMap::new();
    renamed.insert(
        pg("db").id,
        Override {
            name: Some(Arc::from("orders")),
            ..Override::default()
        },
    );
    assert_eq!(names_of(vec![pg("db")], &renamed), ["orders"]);
    // By its own name when the catalogue does not know its image.
    let odd = store(
        "store",
        ContainerKind::Database,
        "example.invalid/our-store:1",
        Some("postgresql"),
    );
    assert_eq!(names_of(vec![odd], &none), ["store"]);
    let bare = store("plain", ContainerKind::Database, "postgres:16", None);
    assert_eq!(names_of(vec![bare], &none), ["plain"]);
    // By their own names when two run the same product; one name per data store.
    let redis = store("cache", ContainerKind::Cache, "redis:7", Some("redis"));
    assert_eq!(
        names_of(vec![pg("users-db"), pg("orders-db"), redis], &none),
        ["Redis", "orders-db", "users-db"]
    );
}

#[test]
fn a_compose_database_reads_as_its_product_through_a_quick_read() {
    let fs = Probe::new();
    seed_compose(&fs, "/shop", &[("db", "postgres:16")]);
    let s = service(&fs);
    assert_eq!(summaries(&s, &["/shop"])[0].data_stores, ["PostgreSQL"]);
}

#[test]
fn caches_only_judges_every_data_store_of_the_folder() {
    let none = BTreeMap::new();
    let cache = |name: &str| store(name, ContainerKind::Cache, "redis:7", Some("redis"));
    let only = |containers: Vec<Container>| {
        summarise("/x", SummarySource::Quick, &model_of(containers), &none).caches_only
    };
    assert!(only(vec![cache("cache")]));
    assert!(!only(vec![
        cache("cache"),
        store(
            "db",
            ContainerKind::Database,
            "postgres:16",
            Some("postgresql")
        ),
    ]));
    assert!(!only(Vec::new()));
    // Seven caches: six are named, all seven are judged and counted.
    let seven: Vec<Container> = (0..7).map(|i| cache(&format!("c{i}"))).collect();
    let s = summarise("/x", SummarySource::Quick, &model_of(seven.clone()), &none);
    assert!(s.caches_only);
    assert_eq!(s.data_stores.len(), MAX_NAMES);
    assert_eq!(s.counts.data_stores, 7);
    // A database beyond the six names still counts.
    let mut six_and_db: Vec<Container> = seven.into_iter().take(6).collect();
    six_and_db.push(store(
        "zz-db",
        ContainerKind::Database,
        "postgres:16",
        Some("postgresql"),
    ));
    let s = summarise("/x", SummarySource::Quick, &model_of(six_and_db), &none);
    assert!(!s.caches_only);
    assert_eq!(s.data_stores.len(), MAX_NAMES);
}

#[test]
fn names_are_sorted_and_cut_at_six_while_the_counts_are_full() {
    let mut m = ArchModel::default();
    for i in (0..8).rev() {
        m.externals.push(External {
            id: ElementId::external_product(&format!("ext{i}")),
            name: Arc::from(format!("Ext {i}")),
            category: ExternalCategory::Other,
            product: None,
            evidence: Vec::new(),
            confidence: Confidence::Exact,
            note: None,
        });
    }
    let s = summarise("/x", SummarySource::Quick, &m, &BTreeMap::new());
    assert_eq!(
        s.externals,
        ["Ext 0", "Ext 1", "Ext 2", "Ext 3", "Ext 4", "Ext 5"]
    );
    assert_eq!(s.counts.external_systems, 8);
}

/// A folder with a compose file at the top and `n` folders below it.
fn wide(fs: &Probe, root: &str, n: usize) -> Vec<PathBuf> {
    seed_compose(fs, root, &[("api", ""), ("db", "postgres:16")]);
    let mut dirs = vec![PathBuf::from(root)];
    for i in 0..n {
        let dir = format!("{root}/pkg{i}");
        fs.inner.seed([(format!("{dir}/notes.txt"), "notes")]);
        dirs.push(PathBuf::from(dir));
    }
    dirs
}

#[test]
fn a_quick_read_stops_at_its_directory_limit_and_then_says_nothing_of_drift() {
    let fs = Probe::new();
    let dirs = wide(&fs, "/big", 6);
    let mut s = service(&fs);
    s.quick_limits = Limits {
        max_dirs: 3,
        max_files: 2_000,
    };
    let listed = |fs: &Probe| fs.reads().iter().filter(|p| dirs.contains(p)).count();

    let out = summaries(&s, &["/big"]);
    assert!(listed(&fs) <= 3, "{}", listed(&fs));
    assert_eq!(out[0].source, SummarySource::Quick);
    assert_eq!(out[0].data_stores, ["PostgreSQL"]);

    // Discovery walks every folder.
    let before = listed(&fs);
    smol::block_on(s.discover("/big", None, &quiet, &o())).unwrap();
    assert_eq!(listed(&fs) - before, dirs.len());

    // As the quick read of a saved folder, a cut read gives no drift.
    save(&s, "/big", BTreeMap::new());
    let out = summaries(&s, &["/big"]);
    assert_eq!(out[0].source, SummarySource::Saved);
    assert_eq!(out[0].drift, None);
}

#[test]
fn the_quick_walk_lists_two_thousand_directories_and_files_by_default() {
    let fs = Probe::new();
    let s = service(&fs);
    assert_eq!(
        s.quick_limits,
        Limits {
            max_dirs: 2_000,
            max_files: 2_000
        }
    );
    assert_eq!(QUICK_LIMITS, s.quick_limits);
}

#[test]
fn a_cancelled_call_fails() {
    let fs = Probe::new();
    seed_compose(&fs, "/a", &[("api", "")]);
    let s = service(&fs);
    let token = CancellationToken::new();
    token.cancel();
    let e = smol::block_on(s.summaries(&["/a".to_owned()], &CallOptions::with_cancel(token)))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

//! The service over an in-memory file system, a resolver with no open repository, fixed layers
//! and the inline pool.

use std::path::PathBuf;
use std::sync::Mutex;

use gitaverse_app_analysis::InlinePool;
use gitaverse_arch_export::{END_MARKER, START_MARKER};
use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::CancellationToken;
use gitaverse_ports::GitEngine;
use gitaverse_testing::{
    DocumentStoreOp, FakeClock, InMemoryDocumentStore, InMemoryFileSystem,
    InMemoryFileSystemOptions,
};

use super::*;
use crate::fs_tests::{Call, Jittery, Probe};
use crate::model::{Evidence, LineSpan, Override, REDACTED_MATCH};
use crate::records::{ExportChange, ExportChanges, ExportChoice, MAX_SINCE_CHARS};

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

const VALUE: &str = "placeholder-value";

fn o() -> CallOptions {
    CallOptions::default()
}

fn quiet(_: Progress) {}

/// A small shop: a package with a server, a compose file with a database, env files with
/// values and a short README.
fn shop() -> Arc<Probe> {
    let fs = Probe::new();
    fs.inner.seed([
        (
            "/repo/package.json",
            "{\n  \"name\": \"demo\",\n  \"version\": \"1.0.0\",\n  \"scripts\": { \"start\": \"node src/server.js\" },\n  \"dependencies\": { \"express\": \"4.18.0\", \"stripe\": \"12.0.0\" }\n}\n",
        ),
        (
            "/repo/src/server.js",
            "const express = require('express');\nconst Stripe = require('stripe');\nconst stripe = new Stripe(process.env.STRIPE_SECRET_KEY);\nconst app = express();\napp.listen(process.env.PORT);\n",
        ),
        (
            "/repo/docker-compose.yml",
            "services:\n  api:\n    build: .\n    environment:\n      DATABASE_URL: ${DATABASE_URL}\n  db:\n    image: postgres:16\n",
        ),
        ("/repo/Dockerfile", "FROM node:20\nCMD [\"node\", \"src/server.js\"]\n"),
        (
            "/repo/.env",
            "# local values\nSTRIPE_SECRET_KEY=placeholder-value-stripe\nexport PORT=placeholder-value-port\n",
        ),
        (
            "/repo/.env.example",
            "STRIPE_SECRET_KEY=placeholder-value\nDATABASE_URL=placeholder-value\n",
        ),
        ("/repo/README.md", "# Demo\n\nA demo shop.\n"),
    ]);
    fs
}

fn service(fs: &Arc<Probe>) -> ArchitectureService {
    service_over(Arc::clone(fs) as Arc<dyn FileSystemPort>)
}

/// The service over any file system, with an empty document store.
fn service_over(fs: Arc<dyn FileSystemPort>) -> ArchitectureService {
    ArchitectureService::new(ArchitectureDeps {
        fs,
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

fn discover(s: &ArchitectureService) -> Discovered {
    smol::block_on(s.discover("/repo", None, &quiet, &o())).unwrap()
}

fn export(
    s: &ArchitectureService,
    model: &ArchModel,
    choice: Option<ExportChoice>,
) -> Result<ExportPlan> {
    let request = ExportRequest {
        choice,
        ..ExportRequest::default()
    };
    smol::block_on(s.export_preview("/repo", model, &request, &o()))
}

fn export_write(
    s: &ArchitectureService,
    model: &ArchModel,
    choice: Option<ExportChoice>,
) -> Result<Vec<String>> {
    let request = ExportRequest {
        choice,
        ..ExportRequest::default()
    };
    smol::block_on(s.export_write("/repo", model, &request, &o()))
}

fn changes(plan: &ExportPlan) -> Vec<(&str, ExportChange)> {
    plan.files
        .iter()
        .map(|f| (f.path.as_str(), f.change))
        .collect()
}

// --------------------------------------------------------------------------------- discover

#[test]
fn discovery_reports_its_phases_and_returns_the_model_beside_a_missing_saved_file() {
    let fs = shop();
    let s = service(&fs);
    let seen = Mutex::new(Vec::new());
    let record = |p: Progress| seen.lock().unwrap().push(p.phase);
    let d = smol::block_on(s.discover("/repo", None, &record, &o())).unwrap();
    let mut phases = seen.into_inner().unwrap();
    phases.dedup();
    assert_eq!(phases, [Phase::Listing, Phase::Reading, Phase::Assembling]);
    assert_eq!(d.saved, SavedFile::Missing);
    assert_eq!(d.saved_document, None);
    assert_eq!(&*d.model.system.name, "demo");
    assert!(d.model.coverage.files_listed >= 7);
    assert!(d.model.coverage.files_read >= 5);
    assert!(
        d.model.coverage.cuts.is_empty(),
        "{:?}",
        d.model.coverage.cuts
    );
    assert!(d.model.containers.iter().any(|c| c.kind.is_data_store()));
    // Discovery writes nothing.
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
}

#[test]
fn the_folder_name_is_the_system_name_when_no_manifest_names_it() {
    let fs = Probe::new();
    fs.inner
        .seed([("/work/my-tool/Dockerfile", "FROM alpine\n")]);
    let s = service(&fs);
    let d = smol::block_on(s.discover("/work/my-tool", None, &quiet, &o())).unwrap();
    assert_eq!(&*d.model.system.name, "my-tool");
}

#[test]
fn env_values_never_reach_the_model_the_saved_file_the_export_or_an_excerpt() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let json = serde_json::to_string(&d.model).unwrap();
    assert!(!json.contains(VALUE), "a value reached the model");
    assert!(
        d.model
            .config
            .iter()
            .any(|k| &*k.name == "STRIPE_SECRET_KEY"),
        "the names are kept"
    );

    smol::block_on(s.write_saved("/repo", &ArchDocument::new(d.model.clone()), &o())).unwrap();
    let saved = fs
        .inner
        .peek_text("/repo/.gitaverse/architecture.json")
        .unwrap();
    assert!(saved.contains("STRIPE_SECRET_KEY"));
    assert!(!saved.contains(VALUE));

    let written = export_write(&s, &d.model, Some(ExportChoice::Docs)).unwrap();
    for path in &written {
        let text = fs.inner.peek_text(&format!("/repo/{path}")).unwrap();
        assert!(!text.contains(VALUE), "a value reached {path}");
    }
    let plan = export(&s, &d.model, None).unwrap();
    assert!(!plan.preview.contains(VALUE));

    let e = smol::block_on(s.excerpt("/repo", ".env", 2, 2, &o())).unwrap();
    assert!(e.masked);
    assert_eq!(e.lines, ["", "STRIPE_SECRET_KEY=", "PORT="]);
}

#[test]
fn ignore_rules_that_cannot_be_read_are_a_cut_and_the_walk_goes_on() {
    let fs = shop();
    let s = service(&fs);
    let id = RepoId::parse("repo-1").unwrap();
    let d = smol::block_on(s.discover("/repo", Some(&id), &quiet, &o())).unwrap();
    let cut = d
        .model
        .coverage
        .cuts
        .iter()
        .find(|c| &*c.limit == LIMIT_IGNORE_RULES)
        .unwrap();
    assert!(cut.detail.contains("could not be read"));
    assert_eq!(&*d.model.system.name, "demo");
}

#[test]
fn a_cancelled_discovery_answers_cancelled() {
    let fs = shop();
    let s = service(&fs);
    let token = CancellationToken::new();
    fs.cancel_on("/repo/src", token.clone());
    let e = smol::block_on(s.discover("/repo", None, &quiet, &CallOptions::with_cancel(token)))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);

    let token = CancellationToken::new();
    token.cancel();
    let e = smol::block_on(s.discover("/repo", None, &quiet, &CallOptions::with_cancel(token)))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
fn the_root_must_be_an_absolute_existing_folder() {
    let fs = shop();
    let s = service(&fs);
    let code = |root: &str| {
        smol::block_on(s.discover(root, None, &quiet, &o()))
            .unwrap_err()
            .code()
    };
    assert_eq!(code("repo"), ErrorCode::InvalidArgument);
    assert_eq!(code("/nowhere"), ErrorCode::NotFound);
    assert_eq!(code("/repo/README.md"), ErrorCode::InvalidArgument);
}

#[test]
fn the_budgets_of_the_walk_reach_the_coverage() {
    let fs = shop();
    let s = service(&fs);
    let d = smol::block_on(s.discover_with(
        "/repo",
        None,
        Limits {
            max_dirs: 1,
            max_files: 3,
        },
        Budget::default(),
        true,
        &quiet,
        &o(),
    ))
    .unwrap();
    let limits: Vec<&str> = d
        .model
        .coverage
        .cuts
        .iter()
        .map(|c| c.limit.as_ref())
        .collect();
    assert!(limits.contains(&"directories"), "{limits:?}");
    assert!(limits.contains(&"files listed"), "{limits:?}");
}

#[test]
fn an_unreadable_folder_reaches_the_coverage() {
    let fs = shop();
    fs.unreadable("/repo/src");
    let d = discover(&service(&fs));
    assert!(
        d.model
            .coverage
            .cuts
            .iter()
            .any(|c| &*c.limit == "unreadable directories")
    );
}

// ------------------------------------------------------------------------ reading at once

/// The shop's files at `root`, with `n` more source files beside its server.
fn seed_shop(fs: &InMemoryFileSystem, root: &str, n: usize) {
    let shop = shop();
    for entry in shop.inner.list() {
        if let (Some(rel), Some(bytes)) = (
            entry.path.strip_prefix("/repo/"),
            shop.inner.peek(&entry.path),
        ) {
            fs.seed_file(&format!("{root}/{rel}"), bytes);
        }
    }
    for i in 0..n {
        fs.seed_file(
            &format!("{root}/src/routes/r{i:02}.js"),
            format!("const express = require('express');\nmodule.exports = {i};\n"),
        );
    }
}

#[test]
fn a_discovery_over_calls_that_finish_in_any_order_gives_the_same_model() {
    let plain = Probe::new();
    seed_shop(&plain.inner, "/repo", 40);
    let expected = discover(&service(&plain));
    assert!(expected.model.coverage.files_read > 40);
    for seed in 0..6_u64 {
        for slots in [1, 3, 32] {
            let fs = Jittery::new(seed);
            seed_shop(&fs.inner, "/repo", 40);
            let mut s = service_over(Arc::clone(&fs) as Arc<dyn FileSystemPort>);
            s.read_slots = Slots::new(slots);
            s.meta_slots = Slots::new(slots);
            let d = smol::block_on(s.discover("/repo", None, &quiet, &o())).unwrap();
            assert_eq!(d.model, expected.model, "seed {seed}, {slots} slots");
        }
    }
}

#[test]
fn a_scan_and_the_quick_summaries_share_the_slots() {
    let fs = Jittery::new(29);
    let roots: Vec<String> = (0..6).map(|i| format!("/work/p{i}")).collect();
    for root in &roots {
        seed_shop(&fs.inner, root, 12);
    }
    let mut s = service_over(Arc::clone(&fs) as Arc<dyn FileSystemPort>);
    s.read_slots = Slots::new(4);
    s.meta_slots = Slots::new(4);
    let (found, summaries) = smol::block_on(futures_lite::future::zip(
        s.discover("/work", None, &quiet, &o()),
        s.summaries(&roots, &o()),
    ));
    let found = found.unwrap();
    assert!(found.model.coverage.files_read > 60);
    let summaries = summaries.unwrap();
    assert_eq!(summaries.len(), 6);
    assert!(
        summaries
            .iter()
            .all(|r| r.source == crate::records::SummarySource::Quick)
    );
    assert!(
        fs.most(Call::Read) <= 4,
        "{} reads at once",
        fs.most(Call::Read)
    );
    assert!(
        fs.most_meta() <= 4,
        "{} stats and listings at once",
        fs.most_meta()
    );
    assert!(fs.most(Call::Read) > 1 && fs.most(Call::Stat) > 1 && fs.most(Call::List) > 1);
}

// -------------------------------------------------------------------------------- reuse

/// A clock in 2033: every file seeded before it is older.
fn later() -> FakeClock {
    FakeClock::starting_at(Duration::from_secs(2_000_000_000), Duration::ZERO)
}

/// The service over `fs` and `store`, on `clock`.
fn service_in(
    fs: Arc<dyn FileSystemPort>,
    store: &Arc<InMemoryDocumentStore>,
    clock: &FakeClock,
) -> ArchitectureService {
    ArchitectureService::new(ArchitectureDeps {
        fs,
        repos: Arc::new(NoRepos),
        settings: Arc::new(NoLayers),
        documents: Arc::clone(store) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(clock.clone()),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(crate::fakes_tests::FixedAnalysis::default()),
        random: Arc::new(crate::fakes_tests::CountingRandom::default()),
    })
}

/// The shop with 130 more source files, and its service on a store of its own, in 2033.
fn reuse_rig() -> (Arc<Probe>, ArchitectureService, Arc<InMemoryDocumentStore>) {
    let fs = Probe::new();
    seed_shop(&fs.inner, "/repo", 130);
    let store = Arc::new(InMemoryDocumentStore::new());
    let s = service_in(Arc::clone(&fs) as Arc<dyn FileSystemPort>, &store, &later());
    (fs, s, store)
}

/// A discovery of `/repo` and its progress.
fn discover_recorded(s: &ArchitectureService) -> (Discovered, Vec<Progress>) {
    let seen = Mutex::new(Vec::new());
    let record = |p: Progress| seen.lock().unwrap().push(p);
    let d = smol::block_on(s.discover("/repo", None, &record, &o())).unwrap();
    (d, seen.into_inner().unwrap())
}

/// The files (not the folders) the probe read after its first `from` calls.
fn files_read_since(fs: &Probe, from: usize) -> Vec<PathBuf> {
    fs.reads()
        .get(from..)
        .unwrap_or_default()
        .iter()
        .filter(|p| fs.inner.peek(&p.to_string_lossy()).is_some())
        .cloned()
        .collect()
}

/// The keys of the folder entries kept.
fn kept(s: &ArchitectureService) -> Vec<String> {
    smol::block_on(s.cache.folder_keys(&o())).unwrap()
}

fn gone() -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("testing.gone", "It is gone."),
    )
}

#[test]
fn a_second_discovery_with_nothing_changed_reads_no_planned_file() {
    let (fs, s, store) = reuse_rig();
    let (first, first_progress) = discover_recorded(&s);
    assert!(first.model.coverage.files_read > 100);
    assert_eq!(kept(&s).len(), 1);
    let writes = store.writes().len();
    let from = fs.reads().len();
    let (second, second_progress) = discover_recorded(&s);
    assert_eq!(files_read_since(&fs, from), Vec::<PathBuf>::new());
    assert!(fs.reads().len() > from, "the walk lists the folders again");
    assert_eq!(second.model, first.model);
    assert_eq!(
        second_progress, first_progress,
        "the progress of the reading is the same"
    );
    let reading: Vec<u32> = second_progress
        .iter()
        .filter(|p| p.phase != Phase::Listing)
        .map(|p| p.files)
        .collect();
    let n = u32::try_from(first.model.coverage.files_read).unwrap();
    assert_eq!(reading, [50, 100, n, n]);
    assert_eq!(second.saved, first.saved);
    assert_eq!(store.writes().len(), writes, "a hit writes nothing");
}

#[test]
fn a_rediscovery_reads_every_planned_file_again_and_keeps_what_it_read() {
    let (fs, s, _) = reuse_rig();
    let (first, first_progress) = discover_recorded(&s);
    assert_eq!(kept(&s).len(), 1);
    // Refresh: the kept model is not answered, every planned file is read again.
    let from = fs.reads().len();
    let seen = Mutex::new(Vec::new());
    let record = |p: Progress| seen.lock().unwrap().push(p);
    let refreshed = smol::block_on(s.rediscover("/repo", None, &record, &o())).unwrap();
    let read = files_read_since(&fs, from);
    assert_eq!(
        u64::try_from(read.len()).unwrap(),
        first.model.coverage.files_read
    );
    assert_eq!(refreshed.model, first.model);
    assert_eq!(seen.into_inner().unwrap(), first_progress);
    // Its model is kept: the next discovery reads nothing.
    assert_eq!(kept(&s).len(), 1);
    let from = fs.reads().len();
    let (again, _) = discover_recorded(&s);
    assert_eq!(files_read_since(&fs, from), Vec::<PathBuf>::new());
    assert_eq!(again.model, first.model);
}

#[test]
fn a_planned_file_whose_time_moved_is_read_again_and_the_model_shows_its_change() {
    let (fs, s, _) = reuse_rig();
    let (first, _) = discover_recorded(&s);
    let image = |d: &Discovered| {
        d.model
            .containers
            .iter()
            .find(|c| &*c.name == "db")
            .and_then(|c| c.image.as_deref().map(str::to_owned))
    };
    assert_eq!(image(&first).as_deref(), Some("postgres:16"));
    // The same size: only its time and its bytes change.
    let compose = fs.inner.peek_text("/repo/docker-compose.yml").unwrap();
    fs.inner.seed([(
        "/repo/docker-compose.yml",
        compose.replace("postgres:16", "postgres:17").as_str(),
    )]);
    let from = fs.reads().len();
    let (second, _) = discover_recorded(&s);
    assert!(
        files_read_since(&fs, from).len() > 100,
        "everything is read again"
    );
    assert_eq!(image(&second).as_deref(), Some("postgres:17"));
}

#[test]
fn an_unplanned_file_added_or_removed_reads_everything_again() {
    let (fs, s, _) = reuse_rig();
    let (first, _) = discover_recorded(&s);
    fs.inner.seed([("/repo/notes/todo.txt", "later")]);
    let from = fs.reads().len();
    let (with_notes, _) = discover_recorded(&s);
    assert!(files_read_since(&fs, from).len() > 100);
    assert_eq!(
        with_notes.model.coverage.files_listed,
        first.model.coverage.files_listed + 1
    );
    smol::block_on(fs.inner.remove(
        Path::new("/repo/notes/todo.txt"),
        &gitaverse_ports::RemoveOptions::default(),
        &o(),
    ))
    .unwrap();
    let from = fs.reads().len();
    let (without, _) = discover_recorded(&s);
    assert!(files_read_since(&fs, from).len() > 100);
    assert_eq!(without.model, first.model);
}

#[test]
fn a_scan_with_an_unreadable_folder_or_file_or_a_vanished_file_is_never_kept() {
    // A folder.
    let (fs, s, _) = reuse_rig();
    fs.unreadable("/repo/src/routes");
    let (d, _) = discover_recorded(&s);
    assert!(
        d.model
            .coverage
            .cuts
            .iter()
            .any(|c| &*c.limit == LIMIT_UNREADABLE_DIRS)
    );
    assert_eq!(kept(&s), Vec::<String>::new());

    // A file.
    let (fs, s, _) = reuse_rig();
    fs.unreadable("/repo/package.json");
    let (d, _) = discover_recorded(&s);
    assert!(
        d.model
            .coverage
            .cuts
            .iter()
            .any(|c| &*c.limit == LIMIT_UNREADABLE_FILES)
    );
    assert_eq!(kept(&s), Vec::<String>::new());
    let from = fs.reads().len();
    discover_recorded(&s);
    assert_ne!(
        files_read_since(&fs, from),
        Vec::<PathBuf>::new(),
        "read again"
    );

    // A file the stat found that is gone when it is read.
    let fs = Jittery::new(31);
    seed_shop(&fs.inner, "/repo", 3);
    fs.fail(Call::Read, "/repo/package.json", gone());
    let s = service_in(
        Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        &Arc::new(InMemoryDocumentStore::new()),
        &later(),
    );
    smol::block_on(s.discover("/repo", None, &quiet, &o())).unwrap();
    assert_eq!(kept(&s), Vec::<String>::new());
    // The next scan finds it again and keeps its model.
    smol::block_on(s.discover("/repo", None, &quiet, &o())).unwrap();
    assert_eq!(kept(&s).len(), 1);
}

#[test]
fn ignore_rules_that_cannot_be_read_are_never_kept() {
    let (fs, s, _) = reuse_rig();
    let id = RepoId::parse("repo-1").unwrap();
    let d = smol::block_on(s.discover("/repo", Some(&id), &quiet, &o())).unwrap();
    assert!(
        d.model
            .coverage
            .cuts
            .iter()
            .any(|c| &*c.limit == LIMIT_IGNORE_RULES)
    );
    assert_eq!(kept(&s), Vec::<String>::new());
    let from = fs.reads().len();
    smol::block_on(s.discover("/repo", Some(&id), &quiet, &o())).unwrap();
    assert_ne!(files_read_since(&fs, from), Vec::<PathBuf>::new());
}

#[test]
fn a_file_written_within_two_seconds_is_kept_only_once_it_settled() {
    let clock = later();
    let fs = Probe::over(InMemoryFileSystem::with_options(
        InMemoryFileSystemOptions {
            clock: Some(Arc::new(clock.clone())),
            ..InMemoryFileSystemOptions::default()
        },
    ));
    seed_shop(&fs.inner, "/repo", 3);
    let s = service_in(
        Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        &Arc::new(InMemoryDocumentStore::new()),
        &clock,
    );
    discover_recorded(&s);
    assert_eq!(kept(&s), Vec::<String>::new(), "written just now");
    clock.advance(Duration::from_secs(1));
    discover_recorded(&s);
    assert_eq!(kept(&s), Vec::<String>::new(), "written a second ago");
    clock.advance(Duration::from_secs(2));
    discover_recorded(&s);
    assert_eq!(kept(&s).len(), 1, "written three seconds ago");
    let from = fs.reads().len();
    discover_recorded(&s);
    assert_eq!(files_read_since(&fs, from), Vec::<PathBuf>::new());
}

#[test]
fn a_quick_summary_and_a_discovery_of_one_folder_keep_entries_of_their_own() {
    let (fs, s, _) = reuse_rig();
    let roots = vec!["/repo".to_owned()];
    let first = smol::block_on(s.summaries(&roots, &o())).unwrap();
    let (found, _) = discover_recorded(&s);
    assert_eq!(kept(&s).len(), 2);
    let from = fs.reads().len();
    let again = smol::block_on(s.summaries(&roots, &o())).unwrap();
    let (found_again, _) = discover_recorded(&s);
    assert_eq!(files_read_since(&fs, from), Vec::<PathBuf>::new());
    assert_eq!(again, first);
    assert_eq!(found_again.model, found.model);
}

#[test]
fn a_stop_during_the_check_or_the_reading_keeps_nothing() {
    // During the walk.
    let (fs, s, store) = reuse_rig();
    let token = CancellationToken::new();
    fs.cancel_on("/repo/src", token.clone());
    let e = smol::block_on(s.discover("/repo", None, &quiet, &CallOptions::with_cancel(token)))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(store.writes(), Vec::new());

    // During the reading.
    let fs = Jittery::new(37);
    seed_shop(&fs.inner, "/repo", 40);
    let store = Arc::new(InMemoryDocumentStore::new());
    let s = service_in(Arc::clone(&fs) as Arc<dyn FileSystemPort>, &store, &later());
    let token = CancellationToken::new();
    fs.cancel_on_read(5, token.clone());
    let e = smol::block_on(s.discover("/repo", None, &quiet, &CallOptions::with_cancel(token)))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(store.writes(), Vec::new());
    assert_eq!(kept(&s), Vec::<String>::new());
}

#[test]
fn after_the_cache_is_cleared_the_next_discovery_reads_again() {
    let (fs, s, _) = reuse_rig();
    discover_recorded(&s);
    assert_eq!(kept(&s).len(), 1);
    smol::block_on(s.clear_cache(&o())).unwrap();
    assert_eq!(kept(&s), Vec::<String>::new());
    let from = fs.reads().len();
    discover_recorded(&s);
    assert!(files_read_since(&fs, from).len() > 100);
}

#[test]
fn a_model_kept_by_one_build_is_never_reused_by_another() {
    let fs = Probe::new();
    seed_shop(&fs.inner, "/repo", 3);
    let store = Arc::new(InMemoryDocumentStore::new());
    let one = service_in(Arc::clone(&fs) as Arc<dyn FileSystemPort>, &store, &later())
        .with_build("0.0.0+aaaaaaaaaaaa");
    discover_recorded(&one);
    let from = fs.reads().len();
    discover_recorded(&one);
    assert_eq!(
        files_read_since(&fs, from),
        Vec::<PathBuf>::new(),
        "the same build reuses it"
    );
    let other = service_in(Arc::clone(&fs) as Arc<dyn FileSystemPort>, &store, &later())
        .with_build("0.0.0+bbbbbbbbbbbb");
    let from = fs.reads().len();
    discover_recorded(&other);
    assert_ne!(
        files_read_since(&fs, from),
        Vec::<PathBuf>::new(),
        "another build reads again"
    );
}

#[test]
fn a_store_that_fails_never_fails_the_scan() {
    let (fs, s, store) = reuse_rig();
    store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    let (d, _) = discover_recorded(&s);
    assert_eq!(&*d.model.system.name, "demo");
    assert_eq!(kept(&s), Vec::<String>::new());
    // Nothing was kept, so the next scan reads again, and keeps it.
    let from = fs.reads().len();
    let (again, _) = discover_recorded(&s);
    assert_ne!(files_read_since(&fs, from), Vec::<PathBuf>::new());
    assert_eq!(again.model, d.model);
    assert_eq!(kept(&s).len(), 1);
    // A store that cannot be read is a miss: the folder is read.
    store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    let from = fs.reads().len();
    let (third, _) = discover_recorded(&s);
    assert_ne!(files_read_since(&fs, from), Vec::<PathBuf>::new());
    assert_eq!(third.model, d.model);
}

// ---------------------------------------------------------------------- the second barrier

fn evidence(matched: &str) -> Evidence {
    Evidence {
        path: "src/server.js".into(),
        lines: Some(LineSpan { start: 1, lines: 1 }),
        matched: matched.into(),
        detector: "npm.package".into(),
        confidence: crate::model::Confidence::Exact,
    }
}

#[test]
fn the_second_barrier_redacts_a_matched_text_the_scanner_flags_and_names_only_the_rule() {
    // Credential-shaped text is built at run time from split literals.
    let token = format!("{}{}{}", "AK", "IA", "Q".repeat(16));
    let mut model = ArchModel::default();
    model.system.name = "demo".into();
    model.system.evidence = vec![
        evidence(&format!("uses {token}")),
        evidence("package \"demo\""),
    ];
    let hits = redact_matched(&mut model);
    assert_eq!(hits, 1);
    let matched: Vec<&str> = model
        .system
        .evidence
        .iter()
        .map(|e| e.matched.as_ref())
        .collect();
    assert!(matched.contains(&REDACTED_MATCH));
    assert!(matched.contains(&"package \"demo\""));
    let json = serde_json::to_string(&model).unwrap();
    assert!(!json.contains(&token));
    let cuts: Vec<(&str, &str)> = model
        .coverage
        .cuts
        .iter()
        .map(|c| (c.limit.as_ref(), c.detail.as_ref()))
        .collect();
    assert_eq!(
        cuts,
        [(
            "credentials",
            "1 evidence text matched the credential rule aws-access-key and was redacted"
        )]
    );

    let mut clean = ArchModel::default();
    clean.system.evidence = vec![evidence("package \"demo\"")];
    let before = clean.clone();
    assert_eq!(redact_matched(&mut clean), 0);
    assert_eq!(clean, before);
}

// ------------------------------------------------------------------------------- saved file

fn newer_json(model: &ArchModel) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(&ArchDocument::new(model.clone()).to_json().unwrap()).unwrap();
    value["version"] = serde_json::json!(99);
    serde_json::to_string_pretty(&value).unwrap()
}

#[test]
fn the_saved_document_round_trips_and_an_unchanged_one_is_not_written_again() {
    let fs = shop();
    let s = service(&fs);
    assert_eq!(smol::block_on(s.read_saved("/repo", &o())).unwrap(), None);
    let d = discover(&s);
    let mut document = ArchDocument::new(d.model);
    document.overrides.insert(
        document.model.system.id.clone(),
        Override {
            name: Some("Renamed".into()),
            ..Override::default()
        },
    );
    smol::block_on(s.write_saved("/repo", &document, &o())).unwrap();
    assert_eq!(fs.inner.writes().len(), 1);
    let text = fs
        .inner
        .peek_text("/repo/.gitaverse/architecture.json")
        .unwrap();
    assert_eq!(text, document.to_json().unwrap());
    let back = smol::block_on(s.read_saved("/repo", &o())).unwrap();
    assert_eq!(back.as_ref(), Some(&document));
    smol::block_on(s.write_saved("/repo", &document, &o())).unwrap();
    assert_eq!(
        fs.inner.writes().len(),
        1,
        "the same bytes are not written again"
    );
}

#[test]
fn a_newer_saved_file_is_refused_on_read_and_never_overwritten() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let newer = newer_json(&d.model);
    fs.inner
        .seed([("/repo/.gitaverse/architecture.json", newer.as_str())]);
    let e = smol::block_on(s.read_saved("/repo", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert_eq!(e.message().key, "architecture.document.newer");
    let e = smol::block_on(s.write_saved("/repo", &ArchDocument::new(d.model), &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
    assert_eq!(
        fs.inner
            .peek_text("/repo/.gitaverse/architecture.json")
            .as_deref(),
        Some(newer.as_str())
    );
}

#[test]
fn an_invalid_saved_file_is_a_parse_error_and_may_be_replaced() {
    let fs = shop();
    let s = service(&fs);
    fs.inner
        .seed([("/repo/.gitaverse/architecture.json", "not json")]);
    let e = smol::block_on(s.read_saved("/repo", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    let d = discover(&s);
    smol::block_on(s.write_saved("/repo", &ArchDocument::new(d.model), &o())).unwrap();
    assert_eq!(fs.inner.writes().len(), 1);
}

#[test]
fn discovery_reports_the_saved_file_in_its_four_states_and_returns_the_model_as_discovered() {
    let fs = shop();
    let s = service(&fs);
    let first = discover(&s);
    assert_eq!(first.saved, SavedFile::Missing);

    let mut document = ArchDocument::new(first.model.clone());
    document.overrides.insert(
        first.model.system.id.clone(),
        Override {
            name: Some("Renamed".into()),
            hidden: false,
            ..Override::default()
        },
    );
    smol::block_on(s.write_saved("/repo", &document, &o())).unwrap();
    let present = discover(&s);
    assert_eq!(present.saved, SavedFile::Present);
    assert_eq!(present.saved_document.as_ref(), Some(&document));
    assert_eq!(
        &*present.model.system.name, "demo",
        "overrides are not applied"
    );
    assert!(same_architecture(&present.model, &first.model));

    fs.inner.seed([(
        "/repo/.gitaverse/architecture.json",
        newer_json(&first.model).as_str(),
    )]);
    let newer = discover(&s);
    assert_eq!(
        (newer.saved, newer.saved_document),
        (SavedFile::Newer, None)
    );

    fs.inner
        .seed([("/repo/.gitaverse/architecture.json", "{ broken")]);
    let invalid = discover(&s);
    assert_eq!(
        (invalid.saved, invalid.saved_document),
        (SavedFile::Invalid, None)
    );
}

#[test]
fn a_saved_file_behind_a_link_out_of_the_folder_is_refused() {
    let fs = shop();
    fs.inner.seed_dir("/outside/store");
    fs.inner.symlink("/repo/.gitaverse", "/outside/store");
    let s = service(&fs);
    let d = discover(&s);
    assert_eq!(d.saved, SavedFile::Invalid);
    let e = smol::block_on(s.write_saved("/repo", &ArchDocument::new(d.model), &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "architecture.outsideFolder");
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
    assert_eq!(fs.inner.peek("/outside/store/architecture.json"), None);
}

use crate::model::same_architecture;

// ----------------------------------------------------------------------------------- export

#[test]
fn the_default_export_goes_into_a_short_readme_and_a_second_export_writes_nothing() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let plan = export(&s, &d.model, None).unwrap();
    assert_eq!(plan.recommended, ExportChoice::Readme);
    assert_eq!(plan.readme_lines, Some(3));
    assert_eq!(changes(&plan), [("README.md", ExportChange::RegionAdded)]);
    let file = plan.files.first().unwrap();
    assert!(file.exists);
    assert!(file.region_lines > 10);
    assert!(file.lines > file.region_lines);
    assert!(plan.preview.starts_with(START_MARKER));
    assert!(plan.preview.trim_end().ends_with(END_MARKER));
    assert!(fs.inner.writes().is_empty(), "a preview writes nothing");

    let written = export_write(&s, &d.model, None).unwrap();
    assert_eq!(written, ["README.md"]);
    let readme = fs.inner.peek_text("/repo/README.md").unwrap();
    assert!(readme.starts_with("# Demo\n\nA demo shop.\n"));
    assert!(readme.contains(START_MARKER));

    let again = export(&s, &d.model, None).unwrap();
    assert_eq!(changes(&again), [("README.md", ExportChange::Unchanged)]);
    let writes = fs.inner.writes().len();
    assert_eq!(
        export_write(&s, &d.model, None).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(fs.inner.writes().len(), writes);
}

#[test]
fn the_docs_choice_writes_the_document_and_a_link_line_in_the_readme() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let plan = export(&s, &d.model, Some(ExportChoice::Docs)).unwrap();
    assert_eq!(
        changes(&plan),
        [
            ("docs/architecture.md", ExportChange::NewFile),
            ("README.md", ExportChange::LinkAdded)
        ]
    );
    assert_eq!(plan.files.get(1).map(|f| f.region_lines), Some(1));
    let written = export_write(&s, &d.model, Some(ExportChoice::Docs)).unwrap();
    assert_eq!(written, ["docs/architecture.md", "README.md"]);
    let doc = fs.inner.peek_text("/repo/docs/architecture.md").unwrap();
    assert!(doc.starts_with("# Architecture\n"));
    let readme = fs.inner.peek_text("/repo/README.md").unwrap();
    assert!(readme.contains("docs/architecture.md"));
    let again = export(&s, &d.model, Some(ExportChoice::Docs)).unwrap();
    assert_eq!(
        changes(&again),
        [
            ("docs/architecture.md", ExportChange::Unchanged),
            ("README.md", ExportChange::Unchanged)
        ]
    );
}

#[test]
fn without_a_readme_only_the_document_is_written() {
    let fs = shop();
    fs.inner
        .remove(
            Path::new("/repo/README.md"),
            &gitaverse_ports::RemoveOptions::default(),
            &o(),
        )
        .now_or_never_ok();
    let s = service(&fs);
    let d = discover(&s);
    let plan = export(&s, &d.model, None).unwrap();
    assert_eq!(plan.recommended, ExportChoice::Docs);
    assert_eq!(plan.readme_lines, None);
    assert_eq!(
        changes(&plan),
        [("docs/architecture.md", ExportChange::NewFile)]
    );
    assert_eq!(
        export_write(&s, &d.model, None).unwrap(),
        ["docs/architecture.md"]
    );
    assert_eq!(fs.inner.peek("/repo/README.md"), None);
}

#[test]
fn a_custom_path_is_a_document_of_its_own_and_one_outside_the_folder_is_refused() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let custom = ExportChoice::Other("docs/system.md".to_owned());
    let plan = export(&s, &d.model, Some(custom.clone())).unwrap();
    assert_eq!(
        changes(&plan),
        [
            ("docs/system.md", ExportChange::NewFile),
            ("README.md", ExportChange::LinkAdded)
        ]
    );
    assert_eq!(
        export_write(&s, &d.model, Some(custom)).unwrap(),
        ["docs/system.md", "README.md"]
    );
    for bad in ["../system.md", "/tmp/system.md", "docs/system.txt"] {
        let e = export(&s, &d.model, Some(ExportChoice::Other(bad.to_owned()))).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad}");
    }
}

#[test]
fn the_saved_preferences_choose_the_recommended_target() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let mut document = ArchDocument::new(d.model.clone());
    document.export.target = Some("docs/system.md".into());
    smol::block_on(s.write_saved("/repo", &document, &o())).unwrap();
    let plan = export(&s, &d.model, None).unwrap();
    assert_eq!(
        plan.recommended,
        ExportChoice::Other("docs/system.md".to_owned())
    );
    assert_eq!(
        plan.files.first().map(|f| f.path.as_str()),
        Some("docs/system.md")
    );
}

#[test]
fn a_docs_folder_linked_out_of_the_folder_and_a_linked_readme_are_refused_and_nothing_is_written() {
    let fs = shop();
    fs.inner.seed_dir("/outside/docs");
    fs.inner.symlink("/repo/docs", "/outside/docs");
    let s = service(&fs);
    let d = discover(&s);
    for e in [
        export(&s, &d.model, Some(ExportChoice::Docs)).unwrap_err(),
        export_write(&s, &d.model, Some(ExportChoice::Docs)).unwrap_err(),
    ] {
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "architecture.outsideFolder");
    }
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
    assert_eq!(fs.inner.peek("/outside/docs/architecture.md"), None);

    let fs = shop();
    fs.inner.seed([("/repo/notes/readme.md", "# Notes\n")]);
    fs.inner
        .remove(
            Path::new("/repo/README.md"),
            &gitaverse_ports::RemoveOptions::default(),
            &o(),
        )
        .now_or_never_ok();
    fs.inner.symlink("/repo/README.md", "/repo/notes/readme.md");
    let s = service(&fs);
    let e = export_write(&s, &d.model, None).unwrap_err();
    assert_eq!(e.message().key, "architecture.outsideFolder");
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
    assert_eq!(
        fs.inner.peek_text("/repo/notes/readme.md").as_deref(),
        Some("# Notes\n")
    );
}

#[test]
fn a_start_marker_without_its_end_is_the_planners_invalid_argument() {
    let fs = shop();
    fs.inner.seed([(
        "/repo/README.md",
        format!("# Demo\n\n{START_MARKER}\nhand-written\n").as_str(),
    )]);
    let s = service(&fs);
    let d = discover(&s);
    let e = export_write(&s, &d.model, None).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "architecture.export.markers");
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
}

// ---------------------------------------------------------------------------- what changed

/// The shop's model as it was "before": its db on an older image, a legacy container since
/// removed, and Stripe not used yet.
fn before(head: &ArchModel) -> ArchModel {
    let mut base = head.clone();
    let stripe = crate::model::ElementId::external_product("stripe");
    base.externals.retain(|e| e.id != stripe);
    base.relations
        .retain(|r| r.from != stripe && r.to != stripe);
    let db = base
        .containers
        .iter_mut()
        .find(|c| &*c.name == "db")
        .unwrap();
    db.image = Some(Arc::from("postgres:15"));
    let mut legacy = db.clone();
    legacy.id = crate::model::ElementId::container("compose", "legacy");
    legacy.name = Arc::from("legacy");
    base.containers.push(legacy);
    base
}

fn with_changes(base: &ArchModel, since: &str) -> ExportRequest {
    ExportRequest {
        changes: Some(ExportChanges {
            since: since.to_owned(),
            base: base.clone(),
        }),
        ..ExportRequest::default()
    }
}

#[test]
fn an_export_with_changes_starts_with_the_section_and_a_second_one_is_unchanged() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let request = with_changes(&before(&d.model), "v1");
    let plan = smol::block_on(s.export_preview("/repo", &d.model, &request, &o())).unwrap();
    let doc = &plan.preview;
    let section = doc.find("### What changed since v1\n").unwrap();
    let legend = doc.find("### Legend").unwrap();
    let context = doc.find("### System context").unwrap();
    assert!(legend < section && section < context, "the first section");
    let part = doc.get(section..context).unwrap();
    for wanted in [
        "_new fill:",
        "_changed fill:",
        "classDef removed ",
        "NEW · ",
        "CHANGED · ",
        "REMOVED · ",
        "| Part | Status | What changed |",
        "| db (container) | CHANGED | Image: postgres:15 → postgres:16 |",
        "| legacy (container) | REMOVED |",
        "| Stripe (external system) | NEW |",
    ] {
        assert!(part.contains(wanted), "{wanted} missing from\n{part}");
    }
    assert_eq!(gitaverse_arch_export::lint(doc), Vec::new());

    let written = smol::block_on(s.export_write("/repo", &d.model, &request, &o())).unwrap();
    assert_eq!(written, ["README.md"]);
    let readme = fs.inner.peek_text("/repo/README.md").unwrap();
    assert!(readme.contains("### What changed since v1\n"));
    let again = smol::block_on(s.export_preview("/repo", &d.model, &request, &o())).unwrap();
    assert_eq!(changes(&again), [("README.md", ExportChange::Unchanged)]);
    let writes = fs.inner.writes().len();
    let none = smol::block_on(s.export_write("/repo", &d.model, &request, &o())).unwrap();
    assert_eq!(none, Vec::<String>::new());
    assert_eq!(fs.inner.writes().len(), writes);
}

/// A flow of the shop from its package (demo) to db, found by Claude (`Origin::Model`) or detected.
fn flow_of(model: &ArchModel, title: &str, origin: crate::model::Origin) -> crate::model::Flow {
    use crate::model::{Confidence, ElementId, Flow, FlowKind, FlowStep, StepKind};
    let id_of = |name: &str| {
        model
            .containers
            .iter()
            .find(|c| &*c.name == name)
            .unwrap_or_else(|| panic!("no {name} in {:?}", model.containers))
            .id
            .clone()
    };
    let (api, db) = (id_of("demo"), id_of("db"));
    Flow {
        id: ElementId::flow(&title.to_lowercase().replace(' ', "-")),
        title: Arc::from(title),
        kind: FlowKind::Payment,
        participants: vec![api.clone(), db.clone()],
        steps: vec![FlowStep {
            from: api,
            to: db,
            message: Arc::from("insert order"),
            kind: StepKind::Request,
            evidence: vec![evidence("app.listen")],
        }],
        branches: Vec::new(),
        origin,
        confidence: Confidence::Heuristic,
        note: None,
    }
}

#[test]
fn a_flow_found_by_claude_is_never_listed_in_what_changed() {
    use crate::model::Origin;
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let mut model = d.model.clone();
    model
        .flows
        .push(flow_of(&d.model, "Pay an order", Origin::Model));
    crate::model::canonicalize(&mut model);
    crate::model::validate(&model).unwrap();

    let request = with_changes(&d.model, "v1");
    let plan = smol::block_on(s.export_preview("/repo", &model, &request, &o())).unwrap();
    let doc = &plan.preview;
    let section = doc.find("### What changed since v1\n").unwrap();
    let context = doc.find("### System context").unwrap();
    let part = doc.get(section..context).unwrap();
    assert!(part.contains("Nothing changed since v1."), "{part}");
    assert!(!part.contains("Pay an order"), "{part}");

    // With other changes, the flow from Claude is still not a row, and a detected flow is.
    model
        .flows
        .push(flow_of(&d.model, "Ship it", Origin::Detected));
    crate::model::canonicalize(&mut model);
    let request = with_changes(&before(&d.model), "v1");
    let plan = smol::block_on(s.export_preview("/repo", &model, &request, &o())).unwrap();
    let doc = &plan.preview;
    let section = doc.find("### What changed since v1\n").unwrap();
    let context = doc.find("### System context").unwrap();
    let part = doc.get(section..context).unwrap();
    assert!(part.contains("| Ship it (flow) | NEW |"), "{part}");
    assert!(
        part.contains("| Stripe (external system) | NEW |"),
        "{part}"
    );
    assert!(!part.contains("Pay an order"), "{part}");
}

#[test]
fn without_changes_the_document_is_the_one_of_wave_3() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let plan = export(&s, &d.model, None).unwrap();
    let request = ExportRequest::default();
    assert_eq!(request.changes, None);
    assert_eq!(plan.preview, render(&d.model, &request.sections, "", None));
    assert!(!plan.preview.contains("What changed"));
}

#[test]
fn the_label_of_a_baseline_is_one_line_of_at_most_80_characters() {
    let fs = shop();
    let s = service(&fs);
    let d = discover(&s);
    let base = before(&d.model);
    let longest = "a".repeat(MAX_SINCE_CHARS);
    let wide = "é".repeat(MAX_SINCE_CHARS);
    for ok in ["v1", "a1b2c3d, 9 Nov 2026", longest.as_str(), wide.as_str()] {
        let request = with_changes(&base, ok);
        assert!(
            smol::block_on(s.export_preview("/repo", &d.model, &request, &o())).is_ok(),
            "{ok}"
        );
    }
    let too_long = "a".repeat(MAX_SINCE_CHARS + 1);
    for bad in ["v1\nv2", "v1\r", "", "v1\u{2028}v2", too_long.as_str()] {
        let request = with_changes(&base, bad);
        let e = smol::block_on(s.export_preview("/repo", &d.model, &request, &o())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad:?}");
        assert_eq!(e.message().key, "architecture.export.since");
        let e = smol::block_on(s.export_write("/repo", &d.model, &request, &o())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad:?}");
    }
    assert_eq!(fs.inner.writes(), Vec::<String>::new());
}

// ---------------------------------------------------------------------------------- excerpt

#[test]
fn an_excerpt_has_context_and_is_refused_for_links_parents_binaries_and_large_files() {
    let fs = shop();
    let lines: String = (1..=30)
        .map(|i| format!("// line {i}\n"))
        .collect::<Vec<_>>()
        .concat();
    fs.inner.seed([
        ("/repo/src/long.ts", lines.as_str()),
        ("/outside/secret.txt", "outside\n"),
    ]);
    fs.inner
        .seed([("/repo/logo.png", b"\x89PNG\0\0".as_slice())]);
    fs.inner
        .seed([("/repo/huge.txt", vec![b'a'; 2 * 1024 * 1024 + 1].as_slice())]);
    fs.inner.symlink("/repo/linked.txt", "/outside/secret.txt");
    fs.inner.symlink("/repo/inside.ts", "/repo/src/long.ts");
    let s = service(&fs);
    let x = |path: &str, start: u32, lines: u32| {
        smol::block_on(s.excerpt("/repo", path, start, lines, &o()))
    };

    let e = x("src/long.ts", 10, 2).unwrap();
    assert_eq!((e.first_line, e.cited_start, e.cited_lines), (7, 10, 2));
    assert_eq!(e.lines.len(), 8);
    assert_eq!(e.lines.first().map(String::as_str), Some("// line 7"));
    assert!(!e.masked);

    let key = |r: Result<Excerpt>| r.unwrap_err().message().key;
    assert_eq!(key(x("linked.txt", 1, 1)), "architecture.outsideFolder");
    assert_eq!(key(x("inside.ts", 1, 1)), "architecture.outsideFolder");
    assert_eq!(
        key(x("../outside/secret.txt", 1, 1)),
        "architecture.invalidPath"
    );
    assert_eq!(
        key(x("/outside/secret.txt", 1, 1)),
        "architecture.invalidPath"
    );
    assert_eq!(key(x("logo.png", 1, 1)), "architecture.excerpt.binary");
    assert_eq!(key(x("huge.txt", 1, 1)), "architecture.excerpt.tooLarge");
    assert_eq!(key(x("src", 1, 1)), "architecture.excerpt.notFile");
    assert_eq!(x("gone.ts", 1, 1).unwrap_err().code(), ErrorCode::NotFound);
    assert!(
        !fs.reads().iter().any(|p| p.starts_with("/outside")),
        "nothing outside the folder is read"
    );
}

/// Runs a future of the in-memory file system, which is always ready, and drops its answer.
trait NowOrNever {
    fn now_or_never_ok(self);
}

impl<F: Future<Output = Result<()>>> NowOrNever for F {
    fn now_or_never_ok(self) {
        smol::block_on(self).unwrap();
    }
}

// --------------------------------------------------------------------------------- settings

#[test]
fn the_settings_give_the_layers_of_a_folder_and_none_when_unset() {
    use gitaverse_app_settings::{DiffLayer, SettingsServiceDeps, SettingsWriteOptions};
    use gitaverse_ports::Platform;

    let settings = SettingsService::new(SettingsServiceDeps {
        store: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        platform: Platform::Linux,
        known_commands: None,
    });
    smol::block_on(settings.load(&o())).unwrap();
    assert!(ArchSettingsSource::layers(&settings, "/repo").is_none());
    let layers = vec![DiffLayer {
        name: "Core".to_owned(),
        patterns: vec!["src/**".to_owned()],
    }];
    smol::block_on(settings.set(
        setting::UI_DIFF_LAYERS,
        &layers,
        &SettingsWriteOptions::repo("/repo"),
    ))
    .unwrap();
    assert!(ArchSettingsSource::layers(&settings, "/repo").is_some());
    assert!(ArchSettingsSource::layers(&settings, "/other").is_none());
}

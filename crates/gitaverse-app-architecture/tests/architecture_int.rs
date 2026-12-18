//! `ArchitectureService` on real files (the OS file system adapter) and real git (an isolated
//! environment): the shop of the architecture fixtures as a repository, with a folder git
//! ignores. Discovery gives the golden model of the detectors' own tests, never reads the
//! ignored folder, and the saved file and the export write exactly the files they name.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the fixture is edited with std::fs (the crate under \
              test still does no I/O)"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_app_analysis::{InlinePool, RepoResolver};
use gitaverse_app_architecture::model::{ArchDocument, ArchModel, same_architecture};
use gitaverse_app_architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService, Discovered, ExportChange,
    ExportChoice, ExportRequest, Progress, SAVED_PATH, SavedFile,
};
use gitaverse_application_testing::{RealGitEngineOptions, real_git_engine_factory};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_git_fixtures::arch::polyglot_repo;
use gitaverse_git_fixtures::{FixtureEnv, GitRunOptions, IsolatedGitEnv, run_git_ok, text};
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{DirEntry, FileStat, FileSystemPort, GitEngine, RemoveOptions};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};
use serde_json::Value;

/// The folder git ignores in the fixture, with a manifest inside.
const IGNORED: &str = "vendor-cache";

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
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        Ok(vec![0; length])
    }
}

struct NoLayers;

impl ArchSettingsSource for NoLayers {
    fn layers(&self, _root: &str) -> Option<LayerMap> {
        None
    }
}

/// The OS file system, recording every folder listed and every file read.
struct Recording {
    inner: OsFileSystem,
    reads: Mutex<Vec<PathBuf>>,
}

impl Recording {
    fn record(&self, path: &Path) {
        self.reads.lock().unwrap().push(path.to_path_buf());
    }

    fn take(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }
}

impl FileSystemPort for Recording {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.record(path);
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.record(path);
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        self.record(path);
        self.inner.read_dir(path, opts)
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn quiet(_: Progress) {}

fn git(env: &IsolatedGitEnv, root: &Path, args: &[&str]) -> String {
    let env = FixtureEnv::from(env);
    let options = GitRunOptions {
        cwd: Some(root),
        ..GitRunOptions::new(env.env())
    };
    text(&run_git_ok(env.git(), args, &options).unwrap())
}

/// The golden model of the shop's third version, without its coverage.
fn golden_without_coverage() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../gitaverse-arch-detect/tests/golden/models/polyglot-v3.expected.json");
    let mut golden: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    golden.as_object_mut().unwrap().remove("coverage");
    golden
}

fn without_coverage(model: &ArchModel) -> Value {
    let mut value = serde_json::to_value(model).unwrap();
    value.as_object_mut().unwrap().remove("coverage");
    value
}

struct Rig {
    env: IsolatedGitEnv,
    root: PathBuf,
    root_text: String,
    fs: Arc<Recording>,
    service: ArchitectureService,
    id: RepoId,
}

impl Rig {
    async fn discover(&self, repo: Option<&RepoId>) -> Discovered {
        self.service
            .discover(&self.root_text, repo, &quiet, &o())
            .await
            .unwrap()
    }

    /// A discovery that reads every planned file again (Refresh).
    async fn rediscover(&self, repo: Option<&RepoId>) -> Discovered {
        self.service
            .rediscover(&self.root_text, repo, &quiet, &o())
            .await
            .unwrap()
    }

    fn status(&self) -> Vec<String> {
        let mut lines: Vec<String> = git(
            &self.env,
            &self.root,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )
        .lines()
        .map(str::to_owned)
        .collect();
        lines.sort();
        lines
    }
}

/// The shop v3 as a repository, with a `.gitignore` (committed) that ignores a folder holding a
/// manifest, and the service over the OS file system and the real engine.
async fn rig() -> (Rig, gitaverse_application_testing::RealGitEngineFactory) {
    rig_at(FakeClock::new()).await
}

/// [`rig`] with the service on `clock`. With the fake clock's default time, in 2024, every file
/// written now is in the future, so no scan's model is kept for reuse.
async fn rig_at(clock: FakeClock) -> (Rig, gitaverse_application_testing::RealGitEngineFactory) {
    let env = IsolatedGitEnv::new();
    let root = env.root().join("shop");
    polyglot_repo(&env, &root, "v3").unwrap();
    std::fs::write(root.join(".gitignore"), format!("{IGNORED}/\n")).unwrap();
    std::fs::create_dir_all(root.join(IGNORED).join("tool")).unwrap();
    std::fs::write(
        root.join(IGNORED).join("tool/package.json"),
        "{ \"name\": \"ignored-tool\", \"version\": \"1.0.0\" }\n",
    )
    .unwrap();
    std::fs::write(
        root.join(IGNORED).join("Dockerfile"),
        "FROM busybox\nCMD [\"true\"]\n",
    )
    .unwrap();
    git(&env, &root, &["add", ".gitignore"]);
    git(
        &env,
        &root,
        &["commit", "-q", "-m", "Ignore the vendor cache"],
    );

    let engines = real_git_engine_factory(&env, RealGitEngineOptions::default())
        .await
        .unwrap();
    let engine = engines.engine();
    let info = engine.discovery.discover(&root, &o()).await.unwrap();
    let id = info.id.clone();
    let fs = Arc::new(Recording {
        inner: OsFileSystem::new(),
        reads: Mutex::default(),
    });
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        repos: Arc::new(Fixed { info, engine }),
        settings: Arc::new(NoLayers),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(clock),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(DefaultAnalysis),
        random: Arc::new(ZeroRandom),
    });
    let root_text = root.to_string_lossy().into_owned();
    (
        Rig {
            env,
            root,
            root_text,
            fs,
            service,
            id,
        },
        engines,
    )
}

#[test]
fn the_shop_gives_the_golden_model_and_the_ignored_folder_is_never_read() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let d = r.discover(Some(&r.id)).await;
        assert_eq!(without_coverage(&d.model), golden_without_coverage());
        assert_eq!(d.saved, SavedFile::Missing);
        assert!(
            !d.model
                .coverage
                .cuts
                .iter()
                .any(|c| &*c.limit == "ignore rules"),
            "{:?}",
            d.model.coverage.cuts
        );
        let reads = r.fs.take();
        assert_ne!(reads, Vec::<PathBuf>::new());
        let ignored = r.root.join(IGNORED);
        assert!(
            !reads.iter().any(|p| p.starts_with(&ignored)),
            "the ignored folder was read"
        );
        let json = serde_json::to_string(&d.model).unwrap();
        assert!(!json.contains("ignored-tool"));
        assert!(
            !json.contains("placeholder-value"),
            "an env value reached the model"
        );

        // Without the repository its ignore rules are unknown, and the folder is walked.
        let d = r.discover(None).await;
        assert!(r.fs.take().iter().any(|p| p.starts_with(&ignored)));
        assert!(
            serde_json::to_string(&d.model)
                .unwrap()
                .contains("ignored-tool")
        );
        engines.dispose().await;
    });
}

#[test]
fn a_folder_read_again_with_nothing_changed_opens_no_planned_file_until_a_manifest_changes() {
    smol::block_on(async {
        // The service's clock is an hour after the files were written: they are settled.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let (r, engines) = rig_at(FakeClock::starting_at(
            now + Duration::from_secs(3_600),
            Duration::ZERO,
        ))
        .await;
        let compose = r.root.join("docker-compose.yml");
        let first = r.discover(None).await;
        assert!(r.fs.take().contains(&compose));

        let second = r.discover(None).await;
        let reads = r.fs.take();
        assert_ne!(reads, Vec::<PathBuf>::new(), "the walk lists the folders");
        assert!(
            reads.iter().all(|p| p.is_dir()),
            "only folders are listed, no file is opened: {reads:?}"
        );
        assert_eq!(second.model, first.model);

        // The compose file rewritten, its time set 10 s after the old one (whatever the file
        // system's timestamp granularity).
        let old = std::fs::metadata(&compose).unwrap().modified().unwrap();
        let text = std::fs::read_to_string(&compose).unwrap().replacen(
            "\nvolumes:\n",
            "\n  search:\n    image: elasticsearch:8.13.0\nvolumes:\n",
            1,
        );
        assert!(text.contains("search:"));
        std::fs::write(&compose, text).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&compose)
            .unwrap()
            .set_modified(old + Duration::from_secs(10))
            .unwrap();
        let third = r.discover(None).await;
        assert!(r.fs.take().contains(&compose), "read again");
        assert!(!same_architecture(&third.model, &first.model));
        assert!(third.model.containers.iter().any(|c| &*c.name == "search"));
        engines.dispose().await;
    });
}

/// Sets the modification time of the file at `path`.
fn set_modified(path: &Path, time: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// The image of the container named `db`.
fn db_image(d: &Discovered) -> Option<String> {
    d.model
        .containers
        .iter()
        .find(|c| &*c.name == "db")
        .and_then(|c| c.image.as_deref().map(str::to_owned))
}

#[test]
fn a_rewrite_of_the_same_size_with_the_old_time_is_read_again_as_a_new_file_or_by_refresh() {
    smol::block_on(async {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let (r, engines) = rig_at(FakeClock::starting_at(
            now + Duration::from_secs(3_600),
            Duration::ZERO,
        ))
        .await;
        let compose = r.root.join("docker-compose.yml");
        let first = r.discover(None).await;
        assert_eq!(db_image(&first).as_deref(), Some("postgres:16"));
        let old = std::fs::metadata(&compose).unwrap().modified().unwrap();
        let v16 = std::fs::read_to_string(&compose).unwrap();
        let v17 = v16.replace("image: postgres:16", "image: postgres:17");
        assert_eq!(v16.len(), v17.len());

        // Replaced by a new file of the same size with the old time, as an archive's extraction
        // or a save that writes beside the file and renames over it leaves it: another inode.
        let beside = r.root.join(".docker-compose.yml.new");
        std::fs::write(&beside, &v17).unwrap();
        set_modified(&beside, old);
        std::fs::rename(&beside, &compose).unwrap();
        let replaced = r.discover(None).await;
        assert_eq!(db_image(&replaced).as_deref(), Some("postgres:17"));

        // Rewritten in place, the same size and the old time put back: only the content
        // changed, which the fingerprint stands for by the stat, so the kept model is answered.
        std::fs::write(&compose, &v16).unwrap();
        set_modified(&compose, old);
        let reopened = r.discover(None).await;
        assert_eq!(db_image(&reopened).as_deref(), Some("postgres:17"));
        // Refresh reads every planned file again, and keeps what it read.
        let refreshed = r.rediscover(None).await;
        assert_eq!(db_image(&refreshed).as_deref(), Some("postgres:16"));
        let after = r.discover(None).await;
        assert_eq!(db_image(&after).as_deref(), Some("postgres:16"));
        assert_eq!(after.model, refreshed.model);
        engines.dispose().await;
    });
}

#[test]
fn a_saved_model_is_present_on_the_next_discovery_until_the_compose_file_changes() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let first = r.discover(Some(&r.id)).await;
        r.service
            .write_saved(&r.root_text, &ArchDocument::new(first.model.clone()), &o())
            .await
            .unwrap();
        assert!(r.root.join(SAVED_PATH).is_file());

        let again = r.discover(Some(&r.id)).await;
        assert_eq!(again.saved, SavedFile::Present);
        let saved = again.saved_document.unwrap();
        assert!(same_architecture(&saved.model, &again.model));

        let compose = r.root.join("docker-compose.yml");
        let text = std::fs::read_to_string(&compose).unwrap().replacen(
            "\nvolumes:\n",
            "\n  search:\n    image: elasticsearch:8.13.0\nvolumes:\n",
            1,
        );
        assert!(text.contains("search:"));
        std::fs::write(&compose, text).unwrap();
        let changed = r.discover(Some(&r.id)).await;
        assert_eq!(changed.saved, SavedFile::Present);
        assert!(!same_architecture(&saved.model, &changed.model));
        engines.dispose().await;
    });
}

#[test]
fn the_default_export_changes_only_the_readme_and_the_docs_export_adds_one_readme_line() {
    smol::block_on(async {
        let (r, engines) = rig().await;
        let d = r.discover(Some(&r.id)).await;
        let request = ExportRequest::default();

        let plan = r
            .service
            .export_preview(&r.root_text, &d.model, &request, &o())
            .await
            .unwrap();
        assert_eq!(plan.recommended, ExportChoice::Readme);
        let written = r
            .service
            .export_write(&r.root_text, &d.model, &request, &o())
            .await
            .unwrap();
        assert_eq!(written, ["README.md"]);
        assert_eq!(r.status(), [" M README.md"]);
        // Exporting again writes nothing.
        let again = r
            .service
            .export_write(&r.root_text, &d.model, &request, &o())
            .await
            .unwrap();
        assert_eq!(again, Vec::<String>::new());

        git(&r.env, &r.root, &["checkout", "--", "README.md"]);
        r.service
            .write_saved(&r.root_text, &ArchDocument::new(d.model.clone()), &o())
            .await
            .unwrap();
        let docs = ExportRequest {
            choice: Some(ExportChoice::Docs),
            ..ExportRequest::default()
        };
        let plan = r
            .service
            .export_preview(&r.root_text, &d.model, &docs, &o())
            .await
            .unwrap();
        let changes: Vec<(&str, ExportChange, u32)> = plan
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.change, f.region_lines))
            .collect();
        assert_eq!(changes.len(), 2);
        assert_eq!(
            changes.first().map(|c| (c.0, c.1)),
            Some(("docs/architecture.md", ExportChange::NewFile))
        );
        assert_eq!(
            changes.get(1),
            Some(&("README.md", ExportChange::LinkAdded, 1))
        );
        let written = r
            .service
            .export_write(&r.root_text, &d.model, &docs, &o())
            .await
            .unwrap();
        assert_eq!(written, ["docs/architecture.md", "README.md"]);
        let readme = std::fs::read_to_string(r.root.join("README.md")).unwrap();
        assert_eq!(
            readme
                .lines()
                .filter(|l| l.contains("docs/architecture.md"))
                .count(),
            1
        );
        assert_eq!(
            r.status(),
            [
                " M README.md",
                "?? .gitaverse/architecture.json",
                "?? docs/architecture.md"
            ]
        );
        let doc = std::fs::read_to_string(r.root.join("docs/architecture.md")).unwrap();
        assert!(!doc.contains("placeholder-value"));
        engines.dispose().await;
    });
}

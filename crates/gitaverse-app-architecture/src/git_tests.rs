//! Repositories for the unit tests: the in-memory read model of `gitaverse-testing` as the git
//! engine of one open repository, an in-memory document store (the cache), the inline pool and
//! a fake clock, and scripted histories of a compose file.

use std::sync::Arc;

use gitaverse_app_analysis::{InlinePool, RepoResolver};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{Oid, RepoId, RepositoryInfo};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{DocumentStorePort, FileSystemPort, GitEngine};
use gitaverse_testing::read_model::{
    InMemoryReadModel, ReadModelMethod, ScenarioBuilder, ScenarioCommit, ScenarioData,
};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore, InMemoryFileSystem};

use crate::model::{ArchModel, ElementId};
use crate::service::{ArchSettingsSource, ArchitectureDeps, ArchitectureService};

/// Seconds in a day.
pub(crate) const DAY: i64 = 86_400;

struct OneRepo {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl RepoResolver for OneRepo {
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

/// A service over one scripted repository.
pub(crate) struct Rig {
    pub(crate) git: InMemoryReadModel,
    pub(crate) store: Arc<InMemoryDocumentStore>,
    pub(crate) service: ArchitectureService,
    pub(crate) id: RepoId,
}

pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// A rig over `data`.
pub(crate) fn rig(data: &ScenarioData) -> Rig {
    rig_with(data, |_| {})
}

/// A rig over `data` whose engine `change` adjusts (a port replaced by a wrapper).
pub(crate) fn rig_with(data: &ScenarioData, change: impl FnOnce(&mut GitEngine)) -> Rig {
    let git = InMemoryReadModel::new(data);
    let mut engine = GitEngine::from(git.engine());
    change(&mut engine);
    let store = Arc::new(InMemoryDocumentStore::new());
    let info = data.repo.clone();
    let id = info.id.clone();
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::new(InMemoryFileSystem::default()) as Arc<dyn FileSystemPort>,
        repos: Arc::new(OneRepo { info, engine }),
        settings: Arc::new(NoLayers),
        documents: Arc::clone(&store) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(crate::fakes_tests::FixedAnalysis::default()),
        random: Arc::new(crate::fakes_tests::CountingRandom::default()),
    });
    Rig {
        git,
        store,
        service,
        id,
    }
}

impl Rig {
    /// Calls of `method` so far.
    pub(crate) fn count(&self, method: ReadModelMethod) -> usize {
        self.git.call_count(Some(method))
    }

    /// The commits whose models are in the cache.
    pub(crate) fn cached_commits(&self) -> Vec<String> {
        self.store
            .names()
            .into_iter()
            .filter_map(|n| {
                let rest = n.strip_prefix("architecture/m/")?;
                let mut parts = rest.split('-');
                let _repo = parts.next()?;
                parts.next().map(str::to_owned)
            })
            .collect()
    }

    /// The model at `oid`.
    pub(crate) fn model(&self, oid: &str) -> ArchModel {
        smol::block_on(self.service.discover_at(&self.id, oid, &o()))
            .unwrap()
            .model
    }
}

/// The compose service of each name used by the scripted histories.
fn service_text(name: &str) -> String {
    let image = match name {
        "cache" => "redis:7",
        "queue" => "rabbitmq:3",
        "db" => "postgres:16",
        "search" => "elasticsearch:8",
        "mail" => "mailhog/mailhog:1",
        _ => "busybox:1",
    };
    format!("  {name}:\n    image: {image}\n")
}

/// A compose file declaring `api` (built from the folder) and `services`.
pub(crate) fn compose(services: &[&str]) -> String {
    let mut text =
        String::from("services:\n  api:\n    build: .\n    ports:\n      - \"8080:8080\"\n");
    for s in services {
        text.push_str(&service_text(s));
    }
    text
}

/// A commit labelled `label` whose compose file declares `services`, and whose README says
/// `label` (so every commit changes a file).
pub(crate) fn step(services: &[&str], label: &str) -> ScenarioCommit {
    ScenarioCommit::new()
        .file("docker-compose.yml", compose(services))
        .file("README.md", format!("# Shop\n\n{label}\n"))
        .message(&format!("Commit {label}"))
}

/// A history of `steps` (label, services), oldest first, on `main`.
pub(crate) fn history(steps: &[(&str, &[&str])]) -> ScenarioBuilder {
    steps
        .iter()
        .fold(ScenarioBuilder::new(), |b, (label, services)| {
            b.commit(label, step(services, label))
        })
}

/// Sets the author time of the commit `oid` to `author` and its committer time to `committer`.
pub(crate) fn set_times(data: &mut ScenarioData, oid: &Oid, author: i64, committer: i64) {
    for c in &mut data.commits {
        if &c.oid == oid {
            c.author.time = author;
            c.committer.time = committer;
        }
    }
}

/// The id of the container named `name` in `model`.
pub(crate) fn container(model: &ArchModel, name: &str) -> ElementId {
    model
        .containers
        .iter()
        .find(|c| &*c.name == name)
        .unwrap_or_else(|| panic!("no container {name}"))
        .id
        .clone()
}

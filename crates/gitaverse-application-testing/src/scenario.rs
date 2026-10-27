//! `scenario()`: a builder over real fixture repositories that opens a [`TestSession`] with
//! run/undo/redo/state helpers (port of `scenario.ts`).
//!
//! Differences from TypeScript: the helpers (`run`, `undo`, `redo`, `state`) are methods of
//! every [`TestSession`], so `open()` returns a plain `TestSession`; `repo(...)` takes a
//! [`ScenarioRepo`] (a scenario name, a `RepoFixtureBuilder` or a [`RepoSource`] closure).

use std::sync::Arc;

use gitaverse_app_session::{EngineFactory, PartialEngine};
use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, RepoFixtureBuilder, ScenarioName};
use gitaverse_kernel::Result;
use gitaverse_ports::ProcessSpawnerPort;
use gitaverse_testing::{FakeClock, FakeFileWatcher, InMemoryDocumentStore};

use crate::local_stack::RepoBuilder;
use crate::repo_model::read_model_of_repo;
use crate::test_session::{
    CommandRunnerFactory, SessionRepo, TestSession, TestSessionOptions, create_test_session,
};

/// A fixture builder as a closure (TS `RepoSource`: anything with `build()`); the caller owns
/// the environment the repository lives in.
pub struct RepoSource(Box<dyn FnOnce() -> Result<Repo> + Send>);

impl RepoSource {
    /// A source that builds with `build`.
    pub fn new(build: impl FnOnce() -> Result<Repo> + Send + 'static) -> Self {
        Self(Box::new(build))
    }
}

impl std::fmt::Debug for RepoSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RepoSource")
    }
}

impl RepoBuilder for RepoSource {
    fn build_repo(self) -> Result<Repo> {
        (self.0)()
    }
}

impl From<RepoFixtureBuilder> for RepoSource {
    fn from(builder: RepoFixtureBuilder) -> Self {
        Self::new(move || builder.build())
    }
}

/// What `scenario().repo(...)` opens: a named scenario of git-fixtures (built in a new isolated
/// environment the scenario owns) or a source (the caller owns its environment).
#[derive(Debug)]
pub enum ScenarioRepo {
    /// A named scenario.
    Named(ScenarioName),
    /// A fixture builder.
    Source(RepoSource),
}

impl From<ScenarioName> for ScenarioRepo {
    fn from(name: ScenarioName) -> Self {
        Self::Named(name)
    }
}

impl From<RepoSource> for ScenarioRepo {
    fn from(source: RepoSource) -> Self {
        Self::Source(source)
    }
}

impl From<RepoFixtureBuilder> for ScenarioRepo {
    fn from(builder: RepoFixtureBuilder) -> Self {
        Self::Source(builder.into())
    }
}

/// Session options a scenario may override (TS `ScenarioSessionOptions`).
#[derive(Default)]
pub struct ScenarioSessionOptions {
    /// The fake clock.
    pub clock: Option<FakeClock>,
    /// The fake watcher.
    pub watcher: Option<Arc<FakeFileWatcher>>,
    /// The document store.
    pub store: Option<Arc<InMemoryDocumentStore>>,
    /// Write ports installed over the engine.
    pub write: Option<PartialEngine>,
    /// The process spawner.
    pub spawner: Option<Arc<dyn ProcessSpawnerPort>>,
}

impl std::fmt::Debug for ScenarioSessionOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScenarioSessionOptions")
            .finish_non_exhaustive()
    }
}

/// Fluent description of a scenario; nothing runs until [`open`](Self::open) (TS
/// `ScenarioBuilder`).
pub struct ScenarioBuilder {
    source: ScenarioRepo,
    factory: Option<Arc<dyn EngineFactory>>,
    commands: Option<CommandRunnerFactory>,
    extra: ScenarioSessionOptions,
}

impl std::fmt::Debug for ScenarioBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScenarioBuilder")
            .field("source", &self.source)
            .field("real_git", &self.factory.is_some())
            .finish_non_exhaustive()
    }
}

/// Starts a scenario description: `scenario().repo(ScenarioName::Basic).with_fakes().open()`.
pub fn scenario() -> ScenarioBuilder {
    ScenarioBuilder {
        source: ScenarioRepo::Named(ScenarioName::Basic),
        factory: None,
        commands: None,
        extra: ScenarioSessionOptions::default(),
    }
}

impl ScenarioBuilder {
    /// A named scenario of git-fixtures, or a fixture builder (the caller owns its
    /// environment). Default: `basic`.
    #[must_use]
    pub fn repo(mut self, repo: impl Into<ScenarioRepo>) -> Self {
        self.source = repo.into();
        self
    }

    /// Serve the repository from an `InMemoryReadModel` built from its snapshot (default).
    #[must_use]
    pub fn with_fakes(mut self) -> Self {
        self.factory = None;
        self
    }

    /// Serve it from a real engine created by `factory` (for example
    /// [`RealGitEngineFactory`](crate::RealGitEngineFactory)).
    #[must_use]
    pub fn with_real_git(mut self, factory: Arc<dyn EngineFactory>) -> Self {
        self.factory = Some(factory);
        self
    }

    /// Bind the command pipeline to the opened session.
    #[must_use]
    pub fn with_commands(
        mut self,
        factory: impl FnOnce(&TestSession) -> Arc<dyn crate::CommandRunner> + Send + Sync + 'static,
    ) -> Self {
        self.commands = Some(Box::new(factory));
        self
    }

    /// Extra session options (clock, watcher, store, write stubs, ...); each given option
    /// replaces an earlier one.
    #[must_use]
    pub fn configure(mut self, opts: ScenarioSessionOptions) -> Self {
        let e = &mut self.extra;
        e.clock = opts.clock.or(e.clock.take());
        e.watcher = opts.watcher.or(e.watcher.take());
        e.store = opts.store.or(e.store.take());
        e.write = opts.write.or(e.write.take());
        e.spawner = opts.spawner.or(e.spawner.take());
        self
    }

    /// Builds the repository, opens the session and adds the helpers. Disposing the session
    /// removes the repository (and the git environment when the scenario created it); a failed
    /// open removes them before returning.
    ///
    /// # Errors
    ///
    /// The fixture's error when the repository cannot be built; the error of
    /// [`create_test_session`].
    pub async fn open(self) -> Result<TestSession> {
        let Self {
            source,
            factory,
            commands,
            extra,
        } = self;
        let (repo, env) = match source {
            ScenarioRepo::Named(name) => {
                let env = IsolatedGitEnv::new();
                let repo = name.build(&env)?;
                (repo, Some(env))
            }
            ScenarioRepo::Source(source) => (source.build_repo()?, None),
        };
        let repo = Arc::new(repo);
        let read_model = match &factory {
            Some(_) => None,
            None => Some(read_model_of_repo(&repo)?.into()),
        };
        let path = repo.path().to_path_buf();
        let env = std::sync::Mutex::new(env);
        let cleanup = move || {
            let removed = gitaverse_git_fixtures::remove_with_retry(&path);
            drop(env);
            removed
        };
        create_test_session(TestSessionOptions {
            read_model,
            write: extra.write,
            spawner: extra.spawner,
            clock: extra.clock,
            watcher: extra.watcher,
            store: extra.store,
            repo: Some(repo as Arc<dyn SessionRepo>),
            engine: None,
            engine_factory: factory,
            fs: None,
            commands,
            on_dispose: Some(Box::new(cleanup)),
        })
        .await
    }
}

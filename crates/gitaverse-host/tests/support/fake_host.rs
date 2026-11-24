//! The fake host of the unit tests (TS `fakeHost` of `__fixtures__/helpers.ts`): every OS port
//! is a fake, so a core over it starts without touching the machine. `PATH` holds a fake git
//! 2.43.0 at `/usr/bin/git`.

use std::sync::Arc;

use gitaverse_api::Spawner;
use gitaverse_host::test_support::RecordingSink;
use gitaverse_host::{CoreOptions, CoreSink, LogThreshold};
use gitaverse_kernel::LogLevel;
use gitaverse_ports::Platform;
use gitaverse_testing::process::{ArgvMatcherSpec, ArgvToken, FakeProcessSpawner};
use gitaverse_testing::{
    FakeClock, FakeEnv, FakeEnvOptions, FakeFileWatcher, FakeLanguageModel, InMemoryDocumentStore,
    InMemoryFileSystem, InMemorySecretStore,
};

/// Everything fake (TS `FakeHost`).
pub struct FakeHost {
    pub env: Arc<FakeEnv>,
    pub fs: Arc<InMemoryFileSystem>,
    pub spawner: FakeProcessSpawner,
    pub clock: Arc<FakeClock>,
    pub store: Arc<InMemoryDocumentStore>,
    pub watcher: Arc<FakeFileWatcher>,
    pub sink: Arc<RecordingSink>,
    /// The log level the options set (`None`: left to `GITAVERSE_LOG`, TS `null`).
    pub log_level: Option<LogThreshold>,
}

/// Answers `<executable> --version` with `git version <version>` (every time).
pub fn answer_version(spawner: &FakeProcessSpawner, executable: &str, version: &str) {
    spawner
        .on(ArgvMatcherSpec {
            args: vec![ArgvToken::from("--version")],
            exact: true,
            executable: Some(ArgvToken::from(executable)),
            cwd: None,
        })
        .stdout(format!("git version {version}\n"))
        .exit(0)
        .persist();
}

impl FakeHost {
    /// A Linux host (TS `fakeHost(envOptions)`): `vars` default to `PATH=/usr/bin`, level
    /// `debug`.
    pub fn new(env_options: FakeEnvOptions) -> Self {
        Self::with_level(env_options, Some(LogThreshold::At(LogLevel::Debug)))
    }

    /// The default host.
    pub fn default_host() -> Self {
        Self::new(FakeEnvOptions::default())
    }

    /// A host with `env_options` and `log_level` (TS third argument).
    pub fn with_level(mut env_options: FakeEnvOptions, log_level: Option<LogThreshold>) -> Self {
        if env_options.platform.is_none() {
            env_options.platform = Some(Platform::Linux);
        }
        if env_options.vars.is_empty() {
            env_options.vars = vec![("PATH".to_owned(), Some("/usr/bin".to_owned()))];
        }
        let env = Arc::new(FakeEnv::with_options(env_options));
        let fs = Arc::new(InMemoryFileSystem::new());
        fs.seed([("/usr/bin/git", "bin")]);
        let spawner = FakeProcessSpawner::new();
        answer_version(&spawner, "/usr/bin/git", "2.43.0");
        Self {
            env,
            fs,
            spawner,
            clock: Arc::new(FakeClock::new()),
            store: Arc::new(InMemoryDocumentStore::new()),
            watcher: Arc::new(FakeFileWatcher::new()),
            sink: Arc::new(RecordingSink::new()),
            log_level,
        }
    }

    /// The core options over the fakes (TS `host.options`).
    pub fn options(&self, spawn: &Spawner) -> CoreOptions {
        let mut o = CoreOptions::new(Arc::clone(spawn));
        o.env = Some(Arc::clone(&self.env) as _);
        o.sinks = Some(vec![Arc::clone(&self.sink) as Arc<dyn CoreSink>]);
        o.log_level = self.log_level;
        o.overrides.fs = Some(Arc::clone(&self.fs) as _);
        o.overrides.spawner = Some(Arc::new(self.spawner.clone()) as _);
        o.overrides.clock = Some(Arc::clone(&self.clock) as _);
        o.overrides.store = Some(Arc::clone(&self.store) as _);
        o.overrides.watcher = Some(Arc::clone(&self.watcher) as _);
        // Never the real Anthropic client or the OS keychain, whatever a test calls.
        o.overrides.features.language_model = Some(Arc::new(FakeLanguageModel::new()) as _);
        o.overrides.features.claude_code = Some(Arc::new(FakeLanguageModel::new()) as _);
        o.overrides.features.secret_store = Some(Arc::new(InMemorySecretStore::new()) as _);
        // The fake spawner answers only what a test scripts: the profiles' first read of the
        // global identity must not spawn git.
        o.overrides.features.global_git_config = Some(Arc::new(EmptyGlobalGitConfig) as _);
        o
    }
}

/// A global git config with nothing in it that accepts every write (the fake host's profiles).
pub struct EmptyGlobalGitConfig;

impl gitaverse_application::GlobalGitConfig for EmptyGlobalGitConfig {
    fn get<'a>(
        &'a self,
        _key: &'a str,
        _opts: &'a gitaverse_kernel::CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, gitaverse_kernel::Result<Option<String>>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn set<'a>(
        &'a self,
        _key: &'a str,
        _value: &'a str,
        _opts: &'a gitaverse_kernel::CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, gitaverse_kernel::Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn unset<'a>(
        &'a self,
        _key: &'a str,
        _opts: &'a gitaverse_kernel::CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, gitaverse_kernel::Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

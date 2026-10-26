//! Unit-test stack (port of `write/__fixtures__/fake-stack.ts`): the write engine over a
//! scripted `FakeProcessSpawner`, an in-memory file system and a manual clock.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, ProcessScheduler,
    ProcessSchedulerOptions, StderrClassifier, capabilities_for, parse_git_version,
};
use gitaverse_git_parsers::FormatSpec;
use gitaverse_kernel::{AppError, CallOptions, NoopMetrics, Result};
use gitaverse_ports::{Platform, WriteEngine};
use gitaverse_testing::process::{FakeProcessSpawner, RecordedSpawn};
use gitaverse_testing::{
    FakeClock, InMemoryFileSystem, InMemoryFileSystemOptions, RecordingLogger,
};

use crate::internal::format_capabilities;
use crate::test_support::{FakePools, fake_repo, sha, strip_argv_prefix};
use crate::{GitCliWriteEngineDeps, create_git_cli_write_engine};

pub(crate) use crate::test_support::{oid_a, oid_b, oid_c};

/// Options of [`FakeStack::with`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct StackOptions {
    pub(crate) platform: Platform,
    pub(crate) bare: bool,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            platform: Platform::Linux,
            bare: false,
        }
    }
}

/// The write engine over fakes, and the fakes for scripting and assertions.
pub(crate) struct FakeStack {
    pub(crate) spawner: FakeProcessSpawner,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) logger: RecordingLogger,
    pub(crate) pools: FakePools,
    pub(crate) installation: GitInstallation,
    pub(crate) engine: WriteEngine,
    pub(crate) repo: RepositoryInfo,
}

impl FakeStack {
    /// A Linux stack with a non-bare repository.
    pub(crate) fn new() -> Self {
        Self::with(StackOptions::default())
    }

    pub(crate) fn with(o: StackOptions) -> Self {
        let fs = Arc::new(InMemoryFileSystem::with_options(
            InMemoryFileSystemOptions {
                windows: o.platform == Platform::Win32,
                clock: None,
            },
        ));
        Self::with_fs(o, Arc::clone(&fs), fs)
    }

    /// A stack whose engine uses `engine_fs` (a wrapper around `fs`, for failure injection).
    pub(crate) fn with_fs(
        o: StackOptions,
        fs: Arc<InMemoryFileSystem>,
        engine_fs: Arc<dyn gitaverse_ports::FileSystemPort>,
    ) -> Self {
        let clock = Arc::new(FakeClock::new());
        let spawner = FakeProcessSpawner::with_clock(clock.clone());
        let logger = RecordingLogger::new();
        let pools = FakePools::new();
        let version = parse_git_version("git version 2.43.0").expect("a version");
        let executable = PathBuf::from(if o.platform == Platform::Win32 {
            "C:\\Git\\cmd\\git.exe"
        } else {
            "/usr/bin/git"
        });
        let installation = GitInstallation {
            executable: executable.clone(),
            capabilities: capabilities_for(&version, executable, o.platform),
            version,
            env: BTreeMap::from([
                ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                ("HOME".to_owned(), "/home/test".to_owned()),
            ]),
            platform: o.platform,
            env_policy: EnvPolicy::default(),
        };
        let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
            max_concurrent: 4,
            reserved_interactive: 1,
            per_repo_max: 4,
            clock: clock.clone(),
            metrics: Arc::new(NoopMetrics),
            aging: None,
            class_max: ClassMax::default(),
        })
        .expect("valid scheduler options");
        let executor = GitExecutor::new(GitExecutorDeps {
            spawner: Arc::new(spawner.clone()),
            scheduler,
            clock: clock.clone(),
            metrics: Arc::new(NoopMetrics),
            classifier: Arc::new(StderrClassifier::new()),
            index_lock_retry_delay: Some(Duration::ZERO),
            exit_grace: None,
        });
        let engine = create_git_cli_write_engine(GitCliWriteEngineDeps {
            installation: installation.clone(),
            executor: Arc::new(executor),
            fs: engine_fs,
            clock,
            pools: Arc::new(pools.clone()),
        });
        Self {
            spawner,
            fs,
            logger,
            pools,
            installation,
            engine,
            repo: fake_repo(o.platform, o.bare),
        }
    }

    /// Argument lists after the fixed prefix, one per spawn.
    pub(crate) fn argvs(&self) -> Vec<Vec<String>> {
        self.spawner
            .argvs()
            .iter()
            .map(|a| strip_argv_prefix(a))
            .collect()
    }

    pub(crate) fn calls(&self) -> Vec<RecordedSpawn> {
        self.spawner.calls()
    }

    /// Stdin bytes of spawn `i` as text.
    pub(crate) fn stdin_of(&self, i: usize) -> String {
        String::from_utf8_lossy(&self.stdin_bytes(i)).into_owned()
    }

    /// Stdin bytes of spawn `i`.
    pub(crate) fn stdin_bytes(&self, i: usize) -> Vec<u8> {
        self.calls().get(i).expect("a spawn").stdin()
    }

    /// Environment of spawn `i`.
    pub(crate) fn env_of(&self, i: usize) -> BTreeMap<String, String> {
        self.calls().get(i).expect("a spawn").spec.env.clone()
    }

    /// A for-each-ref record for `name` in the `FormatSpec` base layout.
    pub(crate) fn ref_record(
        &self,
        name: &str,
        oid: &Oid,
        object_type: &str,
        head: &str,
    ) -> String {
        let enrich: &[gitaverse_git_parsers::RefEnrichName] = if name.starts_with("refs/tags/") {
            &[gitaverse_git_parsers::RefEnrichName::Annotation]
        } else {
            &[]
        };
        let spec = FormatSpec::for_each_ref(
            &format_capabilities(&self.installation.capabilities),
            enrich,
        );
        let values: Vec<&str> = spec
            .atoms
            .iter()
            .map(|a| match a.as_str() {
                "refname" => name,
                "objectname" => oid.as_str(),
                "objecttype" => object_type,
                "HEAD" => head,
                _ => "",
            })
            .collect();
        format!("{}\0\x1e\n", values.join("\0"))
    }
}

/// Runs a future to completion on this thread.
pub(crate) fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

/// `"ok"` or the error code's name.
pub(crate) fn code<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.code().as_str().to_owned(),
    }
}

/// `code:reason` of an error (`ok` for success).
pub(crate) fn code_reason<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => format!("{}:{}", e.code().as_str(), reason(e)),
    }
}

/// `details.reason` (`""` when absent).
pub(crate) fn reason(e: &AppError) -> String {
    e.details()
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned()
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Call options whose token is already cancelled.
pub(crate) fn cancelled() -> CallOptions {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    opts
}

/// An oid made of `c`.
pub(crate) fn oid(c: char) -> Oid {
    sha(c)
}

//! Port of `src/__fixtures__/unit-rig.ts`: the real command pipeline (executor, registry,
//! services, lock, events) over an in-memory repository, with a recording fake handler
//! registered for every command kind. A test sees exactly the parameters the services built
//! from a method call, and scripts what the handler does (emit output, fail).
//!
//! Difference from TS: the Rust services decode the handler's value into their typed results,
//! so the fake handler answers a sample value of the right shape for each kind
//! ([`sample_result`]) instead of echoing `{ type, params }`.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    InProcessTransport, ReadDeps, ReadRegistry, ReposOpenParams, Spawner, Transport, methods,
    read_methods,
};
use gitaverse_api_local::{LocalDeps, LocalJournal, LocalSessions, local_methods};
use gitaverse_application::{
    AllowDuringOperation, COMMAND_KINDS, CancellationClass, CommandCategory, CommandContext,
    CommandExecutor, CommandExecutorDeps, CommandHandler, CommandRegistry, CommandResult,
    JournalEntry, JournalKeep, LocalInitDeps, LocalServicesDeps, PartialEngine, RefsTouched,
    RepositorySession, SigningService, SigningServiceDeps, SnapshotStore, SnapshotStoreOptions,
    UndoJournal, Warning, create_local_services,
};
use gitaverse_application_testing::{TestSession, TestSessionOptions, create_test_session};
use gitaverse_domain::{ChangeArea, HeadState, RepositoryInfo, RepositoryOperationState};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Metrics, Release, Result,
};
use gitaverse_ports::{
    ClockPort, FileSystemPort, GpgKey, GpgKeySpec, GpgPort, InitOptions, Pathspec,
    RepositoryDiscoveryPort,
};
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions, ScenarioData, files};
use gitaverse_testing::{FakeEnv, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem};
use serde_json::{Value, json};

use super::{Recorded, must};

gitaverse_testing::scripted_port! {
    /// A scripted `GpgPort` (TS `scriptedPort<GpgPort>('gpg')`).
    pub(crate) struct ScriptedGpg: GpgPort {
        fn list_secret_keys<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<GpgKey>>>;
        fn generate_key<'a>(&'a self, spec: &'a GpgKeySpec, opts: &'a CallOptions) -> BoxFuture<'a, Result<GpgKey>>;
        fn version<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<String>>>;
    }
}

/// A command a fake handler executed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Executed {
    pub(crate) kind: String,
    pub(crate) params: Value,
}

/// What a test scripts for the handlers: runs inside the handler (inside the write lock); may
/// emit output or progress; `Some` replaces the handler's answer.
pub(crate) type OnExecute =
    Arc<dyn Fn(&CommandContext, &Executed) -> Option<Result<Value>> + Send + Sync>;

/// A value of the shape the service of `kind` decodes (its typed result).
pub(crate) fn sample_result(kind: &str) -> Value {
    let oid = "c".repeat(40);
    let entry = json!({ "index": 0, "oid": oid, "message": "m" });
    match kind {
        "clean" => json!([]),
        "commit" | "commit.amendMessage" => json!(oid),
        "branch.create" | "tag.create" | "tag.rename" => {
            json!({ "ref": "refs/heads/x", "oid": oid })
        }
        "branch.delete" | "tag.delete" => json!({ "deleted": [] }),
        "branch.rename" => json!({ "from": "a", "to": "b", "oid": oid }),
        "branch.checkout" => {
            json!({ "head": { "kind": "branch", "ref": "refs/heads/main", "oid": oid } })
        }
        "branch.setUpstream" => json!({ "branch": "main", "previous": null, "upstream": null }),
        "tag.move" => json!({ "ref": "refs/tags/v1", "oid": oid, "previous": oid }),
        "stash.push" => json!({ "oid": null }),
        "stash.apply" | "stash.pop" | "stash.applyPaths" => json!({ "entry": entry }),
        "stash.drop" => json!({ "dropped": [] }),
        "stash.rename" => json!({ "previous": entry, "renamed": entry }),
        "reset" => json!({ "from": oid, "to": oid }),
        "revert" => json!({ "head": oid }),
        "worktree.add" | "worktree.remove" => json!({ "path": "/wt/new" }),
        "worktree.lock" | "worktree.unlock" => json!({ "path": "/wt/new", "wasLocked": false }),
        "submodule.add" | "submodule.remove" => json!({ "name": "lib", "path": "vendor/lib" }),
        "submodule.init" => json!({ "initialized": [] }),
        "ignore.add" => {
            json!({ "file": ".gitignore", "line": null, "previous": null, "content": "" })
        }
        "hooks.setHooksPath" => json!({ "previous": null, "path": null }),
        "hooks.setEnabled" => json!({ "name": "pre-commit", "wasEnabled": false, "enabled": true }),
        _ => Value::Null,
    }
}

struct FakeHandler {
    kind: String,
    executed: Arc<Mutex<Vec<Executed>>>,
    script: Arc<Mutex<Option<OnExecute>>>,
}

impl CommandHandler for FakeHandler {
    // The fake accepts any parameters: the wire schemas and the services are what is under test.
    type Params = Value;
    type Output = Value;

    fn command_type(&self) -> &str {
        &self.kind
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Never
    }

    fn describe(&self, _params: &Value) -> Message {
        Message::new("test.command", format!("Test {}", self.kind))
    }

    fn touches(&self, _params: &Value) -> Vec<ChangeArea> {
        Vec::new()
    }

    fn refs_touched(&self, _params: &Value) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _params: &Value) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _params: &'a Value,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        let e = Executed {
            kind: self.kind.clone(),
            params: params.clone(),
        };
        self.executed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(e.clone());
        let script = self
            .script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let out = script
            .and_then(|f| f(ctx, &e))
            .unwrap_or_else(|| Ok(sample_result(&self.kind)));
        Box::pin(std::future::ready(out))
    }
}

/// The fake journal: what the unit tests need of `UndoJournal`.
#[derive(Default)]
pub(crate) struct FakeJournal {
    pub(crate) entries: Mutex<Vec<JournalEntry>>,
    /// `(method, keep of prune)`.
    pub(crate) calls: Mutex<Vec<(String, Option<JournalKeep>)>>,
}

impl FakeJournal {
    fn call(&self, method: &str, keep: Option<JournalKeep>) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((method.to_owned(), keep));
    }

    /// Seeds the entries.
    pub(crate) fn set(&self, entries: Vec<JournalEntry>) {
        *self.entries.lock().unwrap_or_else(PoisonError::into_inner) = entries;
    }

    /// The names of the methods called, in order.
    pub(crate) fn methods(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(m, _)| m.clone())
            .collect()
    }

    fn last(&self, op_id: &str) -> Result<CommandResult<JournalEntry>> {
        let entry = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last()
            .cloned()
            .expect("the fake journal has no entry (seed it)");
        Ok(CommandResult {
            op_id: op_id.to_owned(),
            value: entry,
            warnings: Vec::new(),
            journal_entry_id: None,
        })
    }
}

impl LocalJournal for FakeJournal {
    fn load<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<JournalEntry>>> {
        self.call("load", None);
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(std::future::ready(Ok(entries)))
    }

    fn undo<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _executor: &'a CommandExecutor,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<JournalEntry>>> {
        self.call("undo", None);
        Box::pin(std::future::ready(self.last("u1")))
    }

    fn redo<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _executor: &'a CommandExecutor,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<JournalEntry>>> {
        self.call("redo", None);
        Box::pin(std::future::ready(self.last("r1")))
    }

    fn prune<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        keep: JournalKeep,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.call("prune", Some(keep));
        Box::pin(std::future::ready(Ok(())))
    }
}

/// What `init.create` reaches: `init` answers `init` (default: a failure, init is not part of
/// most unit tests); nothing else is called.
struct FakeDiscovery {
    init: Option<AppError>,
}

fn not_here() -> AppError {
    AppError::internal("init is not part of this unit test")
}

impl RepositoryDiscoveryPort for FakeDiscovery {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(std::future::ready(Err(not_here())))
    }

    fn head<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        Box::pin(std::future::ready(Err(not_here())))
    }

    fn operation_state<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        Box::pin(std::future::ready(Err(not_here())))
    }

    fn init<'a>(
        &'a self,
        _path: &'a Path,
        _init: &'a InitOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(std::future::ready(Err(self
            .init
            .clone()
            .unwrap_or_else(not_here))))
    }
}

/// Options of [`boot_unit`] (TS `UnitOptions`).
#[derive(Default)]
pub(crate) struct UnitOptions {
    /// Scripted write ports to install on the session engine (worktree, hooks, ...).
    pub(crate) write: Option<PartialEngine>,
    /// Repository data (default: one commit with `a.txt` and `src/x.ts` at `/repo`).
    pub(crate) data: Option<ScenarioData>,
    /// What `init.create`'s `git init` answers (default: an internal failure).
    pub(crate) init_error: Option<AppError>,
}

/// The booted unit rig (TS `UnitRig`).
pub(crate) struct UnitRig {
    pub(crate) s: TestSession,
    pub(crate) executed: Arc<Mutex<Vec<Executed>>>,
    script: Arc<Mutex<Option<OnExecute>>>,
    pub(crate) journal: Arc<FakeJournal>,
    pub(crate) gpg: Arc<ScriptedGpg>,
    pub(crate) server: ApiServer,
    pub(crate) client: ApiClient,
    pub(crate) repo_id: String,
    pub(crate) registry: Arc<CommandRegistry>,
    pub(crate) executor: Arc<CommandExecutor>,
    pub(crate) events: Recorded,
    spawn: Spawner,
    clients: Mutex<Vec<ApiClient>>,
    attachments: Mutex<Vec<Release>>,
}

impl UnitRig {
    /// What the fake handlers executed so far.
    pub(crate) fn executed(&self) -> Vec<Executed> {
        self.executed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Scripts the handlers (TS `rig.script.onExecute = ...`).
    pub(crate) fn on_execute(
        &self,
        f: impl Fn(&CommandContext, &Executed) -> Option<Result<Value>> + Send + Sync + 'static,
    ) {
        *self.script.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// Another connection that did not open the repository.
    pub(crate) fn connect(&self) -> ApiClient {
        let (c, t) = InProcessTransport::pair();
        self.attachments
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self.server.attach(t as Arc<dyn Transport>));
        let client = ApiClient::new(
            c as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&self.spawn)),
        );
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(client.clone());
        client
    }

    /// Tears everything down.
    pub(crate) async fn dispose(&self) {
        for c in self
            .clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            c.dispose();
        }
        self.client.dispose();
        self.server.dispose().await;
        self.s.dispose().await;
    }
}

/// The default repository: one commit with `a.txt` and `src/x.ts` at `/repo`.
pub(crate) fn default_data() -> ScenarioData {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/repo".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("a.txt", "a\n"), ("src/x.ts", "x\n")]))
    .build()
}

/// Boots the rig (TS `bootUnit`).
pub(crate) async fn boot_unit(spawn: &Spawner, o: UnitOptions) -> UnitRig {
    let data = o.data.unwrap_or_else(default_data);
    let s = create_test_session(TestSessionOptions {
        read_model: Some(data.into()),
        write: o.write,
        ..TestSessionOptions::default()
    })
    .await
    .expect("test session");
    let executed: Arc<Mutex<Vec<Executed>>> = Arc::default();
    let script: Arc<Mutex<Option<OnExecute>>> = Arc::default();
    let registry = Arc::new(CommandRegistry::new());
    for kind in COMMAND_KINDS {
        registry
            .register(Arc::new(FakeHandler {
                kind: kind.to_owned(),
                executed: Arc::clone(&executed),
                script: Arc::clone(&script),
            }))
            .expect("register a fake handler")
            .detach();
    }
    let clock: Arc<dyn ClockPort> = Arc::new(s.clock.clone());
    let fs: Arc<dyn FileSystemPort> = Arc::new(InMemoryFileSystem::new());
    let real_journal = Arc::new(UndoJournal::new(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::clone(&clock),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry: Arc::clone(&registry),
        journal: real_journal,
        snapshots: Arc::new(SnapshotStore::new(
            Arc::clone(&clock),
            SnapshotStoreOptions::default(),
        )),
        clock: Arc::clone(&clock),
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs: Arc::clone(&fs),
    }));
    let services = create_local_services(&LocalServicesDeps {
        executor: Arc::clone(&executor),
        fs: Arc::clone(&fs),
        env: None,
        init: LocalInitDeps {
            discovery: Arc::new(FakeDiscovery { init: o.init_error }),
            clock: Arc::clone(&clock),
        },
    });
    let gpg = Arc::new(ScriptedGpg::new("gpg"));
    let signing = Arc::new(SigningService::new(SigningServiceDeps {
        gpg: Arc::clone(&gpg) as Arc<dyn GpgPort>,
        fs: Arc::clone(&fs),
        env: Arc::new(FakeEnv::new()),
        executor: Some(Arc::clone(&executor)),
    }));
    let journal = Arc::new(FakeJournal::default());
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(ReadDeps::new(
                Arc::clone(&s.registry) as Arc<dyn ReadRegistry>,
                Arc::new(s.clock.clone()),
                "0.2.0-unit",
            )),
            local_methods(LocalDeps {
                executor: Arc::clone(&executor),
                registry: Arc::clone(&registry),
                journal: Arc::clone(&journal) as Arc<dyn LocalJournal>,
                services,
                signing,
                sessions: Arc::clone(&s.registry) as Arc<dyn LocalSessions>,
            }),
        ],
        clock: Arc::new(s.clock.clone()),
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let (c, t) = InProcessTransport::pair();
    let attachments = Mutex::new(vec![server.attach(t as Arc<dyn Transport>)]);
    let client = ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    );
    let events = Recorded::on(&client);
    let opened = must(
        client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: "/repo".to_owned(),
                    visibility: None,
                },
                &ApiCallOptions::default(),
            )
            .await,
    );
    UnitRig {
        s,
        executed,
        script,
        journal,
        gpg,
        server,
        client,
        repo_id: opened.repo_id,
        registry,
        executor,
        events,
        spawn: Arc::clone(spawn),
        clients: Mutex::new(Vec::new()),
        attachments,
    }
}

/// An error with `code`.
pub(crate) fn app_error(code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

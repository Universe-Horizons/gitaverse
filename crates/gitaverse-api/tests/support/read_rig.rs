//! Port of `src/__fixtures__/read-rig.ts`: a server with the read and app-state groups over a
//! test session (the in-memory read model) and connected clients.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps, AppStateDeps,
    InProcessTransport, LogEventSink, LogSource, ReadDeps, ReposOpenParams, Spawner, Transport,
    app_state_methods, methods, read_methods,
};
use gitaverse_application::AppStateService;
use gitaverse_application_testing::{
    SessionRepo, TestSession, TestSessionOptions, create_test_session, observable_state_of_scenario,
};
use gitaverse_domain::Identity;
use gitaverse_kernel::{CallOptions, LogLevel, Release, Result};
use gitaverse_testing::InMemoryDocumentStore;
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, ScenarioBuilderOptions, ScenarioCommit, ScenarioData,
    changes, files,
};

/// A small repository: two branches, a merge, a tag, a remote branch, a stash, dirty files.
pub(crate) fn rich_scenario() -> ScenarioData {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/work/my repo".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit(
        "a",
        files(&[
            ("README.md", "hello\n"),
            ("dir with space/ñ.txt", "unicode\n"),
        ]),
    )
    .commit(
        "b",
        ScenarioCommit::new()
            .file("README.md", "hello\nworld\n")
            .file("bin.dat", [0u8, 1, 2, 0, 255])
            .author(Identity::new("Bob Ünïcode", "bob@example.com"))
            .message("Second commit\n\nBody text.\n\nCo-authored-by: Carol <carol@example.com>"),
    )
    .branch("feature", None, true)
    .commit("c", files(&[("src/x.ts", "export {};\n")]))
    .checkout("main")
    .commit("d", files(&[("README.md", "hello\nworld\nagain\n")]))
    .merge("m", &["feature"], Some("Merge feature"))
    .tag("v1.0.0", Some("b"), Some("release"))
    .remote_branch("origin", "main", Some("b"))
    .upstream("main", "origin", None)
    .stash(Some("wip"), changes(&[("README.md", Some("stashed\n"))]))
    .worktree(changes(&[
        ("README.md", Some("dirty\r\n")),
        ("new file.txt", Some("new\n")),
    ]))
    .config("user.name", "Zoë", None)
    .build()
}

/// The repository of a session built on a custom engine: its path and the model's state.
pub(crate) struct ModelRepo {
    pub(crate) path: PathBuf,
    pub(crate) model: Arc<InMemoryReadModel>,
}

impl SessionRepo for ModelRepo {
    fn path(&self) -> &Path {
        &self.path
    }

    fn state(&self) -> Result<gitaverse_git_fixtures::ObservableState> {
        Ok(observable_state_of_scenario(&self.model.data()))
    }
}

/// Options of [`read_rig`] (TS `ReadRigOptions`).
pub(crate) struct ReadRigOptions {
    pub(crate) data: Option<ScenarioData>,
    pub(crate) limits: ApiLimits,
    pub(crate) deps: Option<Box<dyn FnOnce(&mut ReadDeps)>>,
    pub(crate) open: bool,
    /// Builds the session itself (custom engines).
    pub(crate) session: Option<TestSessionOptions>,
}

impl Default for ReadRigOptions {
    fn default() -> Self {
        Self {
            data: None,
            limits: ApiLimits::default(),
            deps: None,
            open: true,
            session: None,
        }
    }
}

/// TS `ReadRig`.
pub(crate) struct ReadRig {
    pub(crate) s: TestSession,
    pub(crate) data: ScenarioData,
    pub(crate) server: ApiServer,
    pub(crate) logs: Arc<LogEventSink>,
    pub(crate) app_state: Arc<AppStateService>,
    pub(crate) client: ApiClient,
    pub(crate) repo_id: String,
    pub(crate) spawn: Spawner,
    attachments: Mutex<Vec<Release>>,
}

impl ReadRig {
    /// Connects another client.
    pub(crate) fn connect(&self) -> ApiClient {
        connect(&self.server, &self.spawn, &self.attachments)
    }

    /// Tears everything down (TS `dispose`).
    pub(crate) async fn dispose(&self) {
        self.server.dispose().await;
        self.app_state.dispose();
        self.s.dispose().await;
    }
}

fn connect(server: &ApiServer, spawn: &Spawner, attachments: &Mutex<Vec<Release>>) -> ApiClient {
    let (c, t) = InProcessTransport::pair();
    attachments
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(server.attach(t as Arc<dyn Transport>));
    ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    )
}

/// A read rig (TS `readRig`).
pub(crate) async fn read_rig(spawn: &Spawner, o: ReadRigOptions) -> ReadRig {
    let data = o.data.unwrap_or_else(rich_scenario);
    let s = create_test_session(o.session.unwrap_or_else(|| TestSessionOptions {
        read_model: Some(data.clone().into()),
        ..TestSessionOptions::default()
    }))
    .await
    .expect("test session");
    let logs = Arc::new(LogEventSink::new(Some(LogLevel::Warn)));
    let app_state = Arc::new(AppStateService::new(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::new(s.clock.clone()),
    ));
    app_state
        .load(&CallOptions::default())
        .await
        .expect("app state");
    let mut deps = ReadDeps::new(
        Arc::clone(&s.registry) as Arc<dyn gitaverse_api::ReadRegistry>,
        Arc::new(s.clock.clone()),
        "0.1.0-test",
    );
    deps.logs = Some(Arc::clone(&logs) as Arc<dyn LogSource>);
    if let Some(change) = o.deps {
        change(&mut deps);
    }
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![
            read_methods(deps),
            app_state_methods(AppStateDeps {
                app_state: Arc::clone(&app_state),
            }),
        ],
        clock: Arc::new(s.clock.clone()),
        limits: o.limits,
        spawn: Arc::clone(spawn),
    })
    .expect("server");
    let attachments = Mutex::new(Vec::new());
    let client = connect(&server, spawn, &attachments);
    let mut rig = ReadRig {
        repo_id: s.session.id.to_string(),
        s,
        data,
        server,
        logs,
        app_state,
        client,
        spawn: Arc::clone(spawn),
        attachments,
    };
    if o.open {
        let path = rig
            .data
            .repo
            .worktree
            .as_ref()
            .unwrap_or(&rig.data.repo.git_dir)
            .to_string();
        let opened = rig
            .client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path,
                    visibility: None,
                },
                &ApiCallOptions::default(),
            )
            .await
            .expect("repos.open");
        rig.repo_id = opened.repo_id;
    }
    rig
}

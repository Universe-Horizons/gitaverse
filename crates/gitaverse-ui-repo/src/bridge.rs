//! The in-process [`GitBridge`]: the repository handlers of `electron/main.ts` and the preload's
//! `window.gitaverse` (`preload.ts`), without the IPC between them.
//!
//! TS started the core lazily on the first request (`ensureService`) and answered every request
//! with `Unavailable` ("The Git engine could not start: ...") when it failed. [`RepoBridge`] is
//! created before the core and waits for it the same way: the embedder calls
//! [`RepoBridge::attach`] with the core's client once `create_core` resolved, or
//! [`RepoBridge::fail`] with the reason it did not. The window half of the bridge (folder
//! picker, command-line paths, terminal) is a [`WindowHost`] the embedder supplies.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_channel::{Receiver, Sender};
use gitaverse_api::ApiClient;
use gitaverse_api::events::{RepoChanged, RepoDegraded};
use gitaverse_api_analysis::events::{AnalysisCacheOffer, AnalysisProgress};
use gitaverse_api_architecture::events::{ArchitectureFlowsProgress, ArchitectureProgress};
use gitaverse_api_productivity::events::{FoldersScanProgress, ProfileChanged};
use gitaverse_api_remote::NetworkProgressPayload;
use gitaverse_api_remote::events::{CredentialRequested, NetworkProgress};
use gitaverse_domain::{CHANGE_AREAS, ChangeArea};
use gitaverse_kernel::{BoxFuture, CallOptions, EventBus, Release, Secret};
use gitaverse_ports::{AskpassKind, FileSystemPort};
use gitaverse_ui_model::{
    BridgeError, BridgeEvent, BridgeListener, BridgeResult, ChangedAreas, Churn, CommitDetail,
    CredentialAnswer, CredentialKind, CredentialPrompt, DiffTarget, FileArea, FileDiff,
    FilePickRequest, FileStat, FileVersions, FolderRepoSummaries, FolderScan, FolderSummary,
    GitBridge, InitDone, InitError, InitRequest, InitTemplates, OpOutcome, PathCommit, ProfileEdit,
    ProfileSaveError, ProfileView, RecentRepository, RepoIdentityOverride, RepoOp, RepoSnapshot,
    SshKeyChoice, SshKeyFiles, StatusSnapshot, Worktree, WorktreeLoss,
};

use gitaverse_ui_model::analysis::{
    Analysis, AnalysisError, AnalysisPlan, AnalysisSettingChange, AnalysisSettings, AnalysisTarget,
    CliStatus, KeyStatus, Mark,
};

use gitaverse_ui_model::architecture::{
    ArchAges, ArchBaseline, ArchBaselines, ArchCachedFlows, ArchDiscovery, ArchDocument,
    ArchExportPlan, ArchExportRequest, ArchFlows, ArchFlowsPlan, ArchModel, ArchRemovals,
    ArchRootSummary, ElementId, Excerpt,
};

use crate::service::{
    DEFAULT_LIMIT, RepoService, arch_phase_of, folder_repo, phase_of, repo_generations,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The code of the errors the bridge itself answers (TS `unavailable`).
pub const UNAVAILABLE: &str = "Unavailable";

/// A failure the bridge answers itself, without the core (TS `unavailable(message)`).
pub fn unavailable(message: impl Into<String>) -> BridgeError {
    BridgeError {
        code: UNAVAILABLE.to_owned(),
        message: message.into(),
    }
}

/// The window half of [`GitBridge`], supplied by the embedder (`gitaverse-desktop`; TS
/// `electron/main.ts` `launchPaths`, `pickFolder` and `openTerminal`).
pub trait WindowHost: Send + Sync {
    /// Repositories passed on the command line.
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>>;
    /// Asks the user for a folder; `None` when cancelled.
    fn pick_folder(&self) -> BoxFuture<'static, Option<String>>;
    /// Opens the platform terminal in a folder.
    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>>;
    /// Asks the user for one file (Rust addition, F-141): `Ok(None)` when cancelled, `Err`
    /// when no picker can open. The default answers `Ok(None)` (no window).
    fn pick_file(
        &self,
        request: FilePickRequest,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        let _ = request;
        Box::pin(async { Ok(None) })
    }
}

/// A [`WindowHost`] without a window (tests, headless runs): no launch paths, the picker is
/// always cancelled and there is no terminal.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoWindow;

impl WindowHost for NoWindow {
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>> {
        Box::pin(async { Vec::new() })
    }

    fn pick_folder(&self) -> BoxFuture<'static, Option<String>> {
        Box::pin(async { None })
    }

    fn open_terminal(&self, _path: String) -> BoxFuture<'static, BridgeResult<()>> {
        Box::pin(async { Err(unavailable("No terminal program was found.")) })
    }
}

/// Where the core stands (TS `starting`, `service`).
enum Backend {
    /// `create_core` has not resolved yet.
    Starting,
    /// The core serves the window.
    Ready(Arc<RepoService>),
    /// The core could not start: every repository call answers `Unavailable`.
    Failed(String),
}

struct Inner {
    window: Arc<dyn WindowHost>,
    backend: Mutex<Backend>,
    /// Closed (by dropping the sender) once the backend is settled; waiters wake then.
    settled_tx: Mutex<Option<Sender<()>>>,
    settled_rx: Receiver<()>,
    events: EventBus<BridgeEvent>,
    /// The core event registrations (dropped with the bridge).
    subscriptions: Mutex<Vec<Release>>,
    /// Commits loaded when a repository opens (see [`RepoBridge::set_initial_limit`]).
    initial_limit: AtomicUsize,
    /// The files of the working copy, for the diff pane's pictures of a changed image (see
    /// [`RepoBridge::set_worktree_files`]).
    files: Mutex<Option<Arc<dyn FileSystemPort>>>,
    /// The user's home folder, which a folder tab asks before opening (see
    /// [`RepoBridge::set_home_dir`]).
    home: Mutex<Option<String>>,
}

/// The real-repository [`GitBridge`] over the core's in-process client (TS `electron/main.ts`
/// handlers plus `preload.ts`). Cheap to clone.
#[derive(Clone)]
pub struct RepoBridge {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for RepoBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match &*lock(&self.inner.backend) {
            Backend::Starting => "starting",
            Backend::Ready(_) => "ready",
            Backend::Failed(_) => "failed",
        };
        f.debug_struct("RepoBridge")
            .field("backend", &state)
            .finish_non_exhaustive()
    }
}

impl RepoBridge {
    /// A bridge waiting for the core: repository calls wait until [`attach`](Self::attach) or
    /// [`fail`](Self::fail) settles it (TS `ensureService` while `createCore` runs).
    pub fn new(window: Arc<dyn WindowHost>) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        Self {
            inner: Arc::new(Inner {
                window,
                backend: Mutex::new(Backend::Starting),
                settled_tx: Mutex::new(Some(tx)),
                settled_rx: rx,
                events: EventBus::new(),
                subscriptions: Mutex::default(),
                initial_limit: AtomicUsize::new(DEFAULT_LIMIT),
                files: Mutex::new(None),
                home: Mutex::new(None),
            }),
        }
    }

    /// Loads `limit` commits instead of [`DEFAULT_LIMIT`] when a repository opens (the
    /// `GITAVERSE_MEMORY_HISTORY_LIMIT` knob of `cargo xtask measure-memory`). It takes effect
    /// when the core attaches, so it is set before [`attach`](Self::attach).
    pub fn set_initial_limit(&self, limit: usize) {
        self.inner.initial_limit.store(limit, Ordering::Relaxed);
    }

    /// Reads the working copy's files through `files` for
    /// [`GitBridge::file_versions`](gitaverse_ui_model::GitBridge::file_versions) (an image
    /// changed on disk); without it only text files are read, through the core (Rust addition).
    pub fn set_worktree_files(&self, files: Arc<dyn FileSystemPort>) {
        *lock(&self.inner.files) = Some(files);
    }

    /// The user's home folder: [`GitBridge::folder_summary`] reports it as such, so opening
    /// it as a folder asks first (Rust addition).
    pub fn set_home_dir(&self, home: impl Into<String>) {
        *lock(&self.inner.home) = Some(home.into());
    }

    /// A bridge over a running core's client.
    pub fn with_client(client: ApiClient, window: Arc<dyn WindowHost>) -> Self {
        let bridge = Self::new(window);
        bridge.attach(client);
        bridge
    }

    /// A bridge over a running core (TS `new RepoService(core.client)` in `ensureService`).
    pub fn for_core(core: &gitaverse_host::Core, window: Arc<dyn WindowHost>) -> Self {
        Self::with_client(core.client.clone(), window)
    }

    /// Serves the window with the core behind `client`, and forwards its `repo.changed`,
    /// `repo.degraded`, `credential.requested`, `profile.changed` and `network.progress` events as [`BridgeEvent`]s (TS
    /// `client.on(...)` in `ensureService`). A second call (or one after [`fail`](Self::fail))
    /// is ignored.
    pub fn attach(&self, client: ApiClient) {
        {
            let mut backend = lock(&self.inner.backend);
            if !matches!(*backend, Backend::Starting) {
                return;
            }
            let weak = Arc::downgrade(&self.inner);
            let emit = move |e: BridgeEvent| {
                if let Some(inner) = weak.upgrade() {
                    inner.events.emit(&e);
                }
            };
            let changed = {
                let emit = emit.clone();
                client.on::<RepoChanged>(move |p| {
                    emit(BridgeEvent::Changed {
                        repo_id: p.repo_id.clone(),
                        generations: Some(repo_generations(&p.generations)),
                        areas: changed_areas(&p.areas),
                    });
                })
            };
            let degraded = {
                let emit = emit.clone();
                client.on::<RepoDegraded>(move |p| {
                    emit(BridgeEvent::Degraded {
                        repo_id: p.repo_id.clone(),
                        reason: p.reason.clone(),
                    });
                })
            };
            let credential = {
                let emit = emit.clone();
                client.on::<CredentialRequested>(move |p| {
                    emit(BridgeEvent::Credential(CredentialPrompt {
                        request_id: p.request_id.clone(),
                        kind: credential_kind(p.kind),
                        prompt: p.prompt.clone(),
                        host: p.host.clone(),
                        username: p.username.clone(),
                    }));
                })
            };
            let analysis = {
                let emit = emit.clone();
                client.on::<AnalysisProgress>(move |p| {
                    emit(BridgeEvent::AnalysisProgress {
                        repo_id: p.repo_id.clone(),
                        plan_id: p.plan_id.clone(),
                        phase: phase_of(p.phase),
                    });
                })
            };
            let cache_offer = {
                let emit = emit.clone();
                client.on::<AnalysisCacheOffer>(move |p| {
                    emit(BridgeEvent::AnalysisCacheOffer {
                        repo_path: p.repo_path.clone(),
                    });
                })
            };
            let architecture = {
                let emit = emit.clone();
                client.on::<ArchitectureProgress>(move |p| {
                    emit(BridgeEvent::ArchitectureProgress {
                        root: p.root.clone(),
                        phase: arch_phase_of(p.phase),
                        files: p.files,
                    });
                })
            };
            let flows = {
                let emit = emit.clone();
                client.on::<ArchitectureFlowsProgress>(move |p| {
                    emit(BridgeEvent::ArchitectureFlowsProgress {
                        plan_id: p.plan_id.clone(),
                        phase: phase_of(p.phase),
                    });
                })
            };
            let profile = {
                let emit = emit.clone();
                client.on::<ProfileChanged>(move |_| emit(BridgeEvent::ProfileChanged))
            };
            let folder_scan = {
                let emit = emit.clone();
                client.on::<FoldersScanProgress>(move |p| {
                    emit(BridgeEvent::FolderScanProgress {
                        scan_id: p.scan_id.clone(),
                        directories: p.directories,
                        found: p.found.iter().map(folder_repo).collect(),
                    });
                })
            };
            let progress = client.on::<NetworkProgress>(move |p| {
                if let Some(e) = progress_event(p) {
                    emit(e);
                }
            });
            lock(&self.inner.subscriptions).extend([
                changed,
                degraded,
                credential,
                analysis,
                cache_offer,
                architecture,
                flows,
                profile,
                folder_scan,
                progress,
            ]);
            let limit = self.inner.initial_limit.load(Ordering::Relaxed);
            *backend = Backend::Ready(Arc::new(RepoService::new(client).with_initial_limit(limit)));
        }
        lock(&self.inner.settled_tx).take();
    }

    /// Records that the core could not start: every repository call answers `Unavailable` with
    /// "The Git engine could not start: {reason}" (TS `ensureService` resolving with a message).
    pub fn fail(&self, reason: impl Into<String>) {
        {
            let mut backend = lock(&self.inner.backend);
            if !matches!(*backend, Backend::Starting) {
                return;
            }
            *backend = Backend::Failed(reason.into());
        }
        lock(&self.inner.settled_tx).take();
    }

    /// The service once the core is attached.
    pub fn service(&self) -> Option<Arc<RepoService>> {
        match &*lock(&self.inner.backend) {
            Backend::Ready(s) => Some(Arc::clone(s)),
            _ => None,
        }
    }

    /// The service, waiting for the core to start (TS `await ensureService()`).
    async fn ready(inner: &Inner) -> BridgeResult<Arc<RepoService>> {
        loop {
            match &*lock(&inner.backend) {
                Backend::Ready(s) => return Ok(Arc::clone(s)),
                Backend::Failed(reason) => {
                    return Err(unavailable(format!(
                        "The Git engine could not start: {reason}"
                    )));
                }
                Backend::Starting => {}
            }
            // Ends (with an error) once the sender is dropped: the backend settled.
            let _closed = inner.settled_rx.recv().await;
        }
    }

    /// [`with_service`](Self::with_service) for the analysis calls that fail with an
    /// [`AnalysisError`].
    fn with_analysis<T, F, Fut>(&self, f: F) -> BoxFuture<'static, Result<T, AnalysisError>>
    where
        T: Send + 'static,
        F: FnOnce(Arc<RepoService>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AnalysisError>> + Send,
    {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            match Self::ready(&inner).await {
                Ok(s) => f(s).await,
                Err(e) => Err(AnalysisError {
                    message: e.message,
                    ..AnalysisError::default()
                }),
            }
        })
    }

    /// Runs `f` on the service once the core is up; `Unavailable` when it could not start.
    fn with_service<T, F, Fut>(&self, f: F) -> BoxFuture<'static, BridgeResult<T>>
    where
        T: Send + 'static,
        F: FnOnce(Arc<RepoService>) -> Fut + Send + 'static,
        Fut: Future<Output = BridgeResult<T>> + Send,
    {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let service = Self::ready(&inner).await?;
            f(service).await
        })
    }
}

/// The areas of a `repo.changed` as the window compares them (in `CHANGE_AREAS` order); all of
/// them when the event names none.
pub fn changed_areas(areas: &[ChangeArea]) -> ChangedAreas {
    let bits = CHANGE_AREAS
        .iter()
        .enumerate()
        .filter(|(_, a)| areas.contains(a))
        .fold(0_u8, |bits, (i, _)| bits | (1 << i));
    if bits == 0 {
        ChangedAreas::ALL
    } else {
        ChangedAreas(bits)
    }
}

fn credential_kind(kind: AskpassKind) -> CredentialKind {
    match kind {
        AskpassKind::Username => CredentialKind::Username,
        AskpassKind::Password => CredentialKind::Password,
        AskpassKind::Passphrase => CredentialKind::Passphrase,
        AskpassKind::HostKey => CredentialKind::HostKey,
        AskpassKind::Other => CredentialKind::Other,
    }
}

/// The progress of a network operation of a repository: the phase title and 0 to 100, or -1
/// when unknown (TS `p.done ? 100 : (p.percent ?? -1)`); messages and operations without a
/// repository are not forwarded.
fn progress_event(p: &NetworkProgressPayload) -> Option<BridgeEvent> {
    let NetworkProgressPayload::Progress(m) = p else {
        return None;
    };
    let repo_id = m.repo_id.clone()?;
    let pct = if m.done {
        100
    } else {
        m.percent
            .map_or(-1, |p| i32::try_from(p.min(100)).unwrap_or(100))
    };
    Some(BridgeEvent::Progress {
        repo_id,
        label: m.title.clone(),
        pct,
    })
}

impl GitBridge for RepoBridge {
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>> {
        self.inner.window.launch_paths()
    }

    fn profile(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<ProfileView>> {
        self.with_service(|s| async move { s.profile(&opts).await })
    }

    fn save_profile(
        &self,
        id: String,
        edit: ProfileEdit,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ProfileView, ProfileSaveError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            match Self::ready(&inner).await {
                Ok(s) => s.save_profile(&id, &edit, &opts).await,
                Err(e) => Err(ProfileSaveError {
                    field: None,
                    message: e.message,
                }),
            }
        })
    }

    fn repo_identity_override(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<RepoIdentityOverride>>> {
        self.with_service(move |s| async move { s.repo_identity_override(&repo_id, &opts).await })
    }

    fn pick_folder(&self) -> BoxFuture<'static, Option<String>> {
        self.inner.window.pick_folder()
    }

    fn pick_file(
        &self,
        request: FilePickRequest,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        self.inner.window.pick_file(request)
    }

    fn ssh_keys(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<Vec<SshKeyChoice>>> {
        self.with_service(|s| async move { s.ssh_keys(&opts).await })
    }

    fn inspect_ssh_key_files(
        &self,
        private_key: Option<String>,
        public_key: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<SshKeyFiles>> {
        self.with_service(move |s| async move {
            s.inspect_ssh_key_files(private_key, public_key, &opts)
                .await
        })
    }

    fn init_templates(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<InitTemplates>> {
        self.with_service(move |s| async move { s.init_templates(&opts).await })
    }

    fn init_repository(
        &self,
        request: InitRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<InitDone, InitError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            match Self::ready(&inner).await {
                Ok(s) => s.init_repository(&request, &opts).await,
                Err(e) => Err(InitError::general(e.message)),
            }
        })
    }

    fn folder_summary(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderSummary>> {
        let files = lock(&self.inner.files).clone();
        let home = lock(&self.inner.home).clone();
        Box::pin(async move {
            let Some(files) = files else {
                return Err(BridgeError {
                    code: "Unsupported".to_owned(),
                    message: "Folders cannot be read here.".to_owned(),
                });
            };
            crate::folders::folder_summary(files.as_ref(), &path, home.as_deref(), &opts).await
        })
    }

    fn scan_folder_repos(
        &self,
        path: String,
        scan_id: String,
        deeper: u8,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderScan>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let s = Self::ready(&inner).await?;
            s.scan_folder_repos(&path, &scan_id, deeper, &opts).await
        })
    }

    fn folder_repo_summaries(
        &self,
        paths: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderRepoSummaries>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let s = Self::ready(&inner).await?;
            s.folder_repo_summaries(&paths, &opts).await
        })
    }

    fn remember_folder(&self, path: String, opts: CallOptions) -> BoxFuture<'static, ()> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if let Ok(s) = Self::ready(&inner).await {
                s.remember_folder(&path, &opts).await;
            }
        })
    }

    fn recents(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<RecentRepository>>> {
        self.with_service(|s| async move { s.recents(&opts).await })
    }

    fn open(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>> {
        self.with_service(move |s| async move { s.open(&path, &opts).await })
    }

    fn load_session(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<gitaverse_ui_model::SessionState>>> {
        self.with_service(|s| async move { s.load_session(&opts).await })
    }

    fn save_session(
        &self,
        session: gitaverse_ui_model::SessionState,
        previous: Option<gitaverse_ui_model::SessionState>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move {
            s.save_session(&session, previous.as_ref(), &opts).await
        })
    }

    fn whats_new_seen(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<gitaverse_ui_model::SeenNotes>>> {
        self.with_service(|s| async move { s.whats_new_seen(&opts).await })
    }

    fn record_whats_new(
        &self,
        seen: gitaverse_ui_model::SeenNotes,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.record_whats_new(&seen, &opts).await })
    }

    fn close(&self, repo_id: String, opts: CallOptions) -> BoxFuture<'static, ()> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if let Ok(s) = Self::ready(&inner).await {
                s.close(&repo_id, &opts).await;
            }
        })
    }

    fn refresh(
        &self,
        repo_id: String,
        limit: Option<usize>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>> {
        self.with_service(move |s| async move { s.snapshot(&repo_id, limit, &opts).await })
    }

    fn refresh_status(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<StatusSnapshot>> {
        self.with_service(move |s| async move { s.status_snapshot(&repo_id, &opts).await })
    }

    fn check(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        self.with_service(move |s| async move { s.check(&repo_id, &opts).await })
    }

    fn details(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CommitDetail>> {
        self.with_service(move |s| async move { s.details(&repo_id, &oid, &opts).await })
    }

    fn churn(
        &self,
        repo_id: String,
        oids: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Churn>>> {
        self.with_service(move |s| async move { s.churn(&repo_id, &oids, &opts).await })
    }

    fn diff(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        full: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FileDiff>> {
        self.with_service(
            move |s| async move { s.diff(&repo_id, &target, &path, full, &opts).await },
        )
    }

    fn path_history(
        &self,
        repo_path: String,
        path: String,
        limit: usize,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<PathCommit>>> {
        self.with_service(
            move |s| async move { s.path_history(&repo_path, &path, limit, &opts).await },
        )
    }

    fn read_at(
        &self,
        repo_path: String,
        rev: String,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Vec<u8>>>> {
        self.with_service(move |s| async move { s.read_at(&repo_path, &rev, &path, &opts).await })
    }

    fn uncommitted_paths(
        &self,
        repo_path: String,
        prefix: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        self.with_service(
            move |s| async move { s.uncommitted_paths(&repo_path, &prefix, &opts).await },
        )
    }

    fn file_versions(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FileVersions>> {
        let files = lock(&self.inner.files).clone();
        self.with_service(move |s| async move {
            s.file_versions(&repo_id, &target, &path, files, &opts)
                .await
        })
    }

    fn run(
        &self,
        repo_id: String,
        op: RepoOp,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<OpOutcome>> {
        self.with_service(move |s| async move { s.run(&repo_id, &op, &opts).await })
    }

    fn worktrees(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<Worktree>>> {
        let files = lock(&self.inner.files).clone();
        self.with_service(move |s| async move { s.worktrees(&repo_id, files, &opts).await })
    }

    fn worktree_changes(
        &self,
        repo_id: String,
        paths: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Vec<Option<u32>>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            match Self::ready(&inner).await {
                Ok(s) => s.worktree_changes(&repo_id, &paths, &opts).await,
                Err(_) => vec![None; paths.len()],
            }
        })
    }

    fn worktree_loss(
        &self,
        repo_id: String,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<WorktreeLoss>> {
        self.with_service(move |s| async move { s.worktree_loss(&repo_id, &path, &opts).await })
    }

    fn worktree_gone(&self, path: String, opts: CallOptions) -> BoxFuture<'static, bool> {
        let files = lock(&self.inner.files).clone();
        Box::pin(async move {
            // Without its `.git` file a folder is no worktree; one that is being deleted loses
            // it before it is gone.
            let dot_git = std::path::Path::new(&path).join(".git");
            match files {
                Some(files) => matches!(files.stat(&dot_git, &opts).await, Ok(None)),
                None => false,
            }
        })
    }

    fn worktree_moved(
        &self,
        was: Worktree,
        main: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, Option<String>> {
        let files = lock(&self.inner.files).clone();
        Box::pin(async move { crate::service::moved_to(files?.as_ref(), &was, &main, &opts).await })
    }

    fn free_folder(
        &self,
        path: String,
        taken: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<String>> {
        let files = lock(&self.inner.files).clone();
        Box::pin(async move {
            let Some(files) = files else {
                return Err(unavailable("Folders cannot be read here."));
            };
            crate::service::free_folder(files.as_ref(), &path, &taken, &opts).await
        })
    }

    fn respond_credential(
        &self,
        request_id: String,
        answer: CredentialAnswer,
        opts: CallOptions,
    ) -> BoxFuture<'static, ()> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if let Ok(s) = Self::ready(&inner).await {
                s.respond_credential(&request_id, &answer, &opts).await;
            }
        })
    }

    fn show_merged_work(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<bool>> {
        self.with_service(move |s| async move { Ok(s.show_merged_work(&opts).await) })
    }

    fn set_show_merged_work(
        &self,
        on: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.set_show_merged_work(on, &opts).await })
    }

    fn wip_stats(
        &self,
        repo_id: String,
        area: FileArea,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<[FileStat]>>> {
        self.with_service(move |s| async move { s.wip_stats(&repo_id, area, &opts).await })
    }

    fn diff_layers(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<gitaverse_ui_model::LayerSpec>> {
        self.with_service(move |s| async move { Ok(s.diff_layers(&repo_id, &opts).await) })
    }

    fn tests_nested(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<bool>> {
        self.with_service(move |s| async move { Ok(s.tests_nested(&opts).await) })
    }

    fn set_tests_nested(
        &self,
        on: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.set_tests_nested(on, &opts).await })
    }

    fn imagination_settings(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        self.with_service(move |s| async move { Ok(s.imagination_settings(&opts).await) })
    }

    fn set_imagination_settings(
        &self,
        json: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.set_imagination_settings(&json, &opts).await })
    }

    fn analysis_prepare(
        &self,
        repo_id: String,
        target: AnalysisTarget,
        excluded: Vec<String>,
        probe: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<AnalysisPlan, AnalysisError>> {
        self.with_analysis(move |s| async move {
            s.analysis_prepare(&repo_id, target, excluded, probe, &opts)
                .await
        })
    }

    fn analysis_preview(
        &self,
        plan_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<str>>> {
        self.with_service(move |s| async move { s.analysis_preview(&plan_id, &opts).await })
    }

    fn analysis_run(
        &self,
        repo_id: String,
        plan_id: String,
        accept_consent: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<Analysis, AnalysisError>> {
        self.with_analysis(move |s| async move {
            s.analysis_run(&repo_id, &plan_id, accept_consent, &opts)
                .await
        })
    }

    fn analysis_cached_commit(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Analysis>>> {
        self.with_service(
            move |s| async move { s.analysis_cached_commit(&repo_id, &oid, &opts).await },
        )
    }

    fn analysis_cached_wip(
        &self,
        repo_id: String,
        area: FileArea,
        probe: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Analysis>>> {
        self.with_service(move |s| async move {
            s.analysis_cached_wip(&repo_id, area, &probe, &opts).await
        })
    }

    fn analysis_cli_status(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CliStatus>> {
        self.with_service(move |s| async move { s.analysis_cli_status(&opts).await })
    }

    fn analysis_key_status(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<KeyStatus>> {
        self.with_service(move |s| async move { s.analysis_key_status(&opts).await })
    }

    fn analysis_set_key(
        &self,
        key: Secret,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.analysis_set_key(key, &opts).await })
    }

    fn analysis_clear_key(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.analysis_clear_key(&opts).await })
    }

    fn analysis_set_mark(
        &self,
        repo_id: String,
        result_key: String,
        claim_id: String,
        mark: Mark,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move {
            s.analysis_set_mark(&repo_id, &result_key, &claim_id, mark, &opts)
                .await
        })
    }

    fn analysis_marks(
        &self,
        repo_id: String,
        result_key: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Mark>>> {
        self.with_service(
            move |s| async move { s.analysis_marks(&repo_id, &result_key, &opts).await },
        )
    }

    fn architecture_discover(
        &self,
        root: String,
        repo_id: Option<String>,
        fresh: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchDiscovery>> {
        self.with_service(move |s| async move {
            s.architecture_discover(&root, repo_id.as_deref(), fresh, &opts)
                .await
        })
    }

    fn architecture_save(
        &self,
        root: String,
        document: ArchDocument,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.architecture_save(&root, document, &opts).await })
    }

    fn architecture_export_preview(
        &self,
        root: String,
        model: Arc<ArchModel>,
        request: ArchExportRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchExportPlan>> {
        self.with_service(move |s| async move {
            s.architecture_export_preview(&root, &model, &request, &opts)
                .await
        })
    }

    fn architecture_export_write(
        &self,
        root: String,
        model: Arc<ArchModel>,
        request: ArchExportRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        self.with_service(move |s| async move {
            s.architecture_export_write(&root, &model, &request, &opts)
                .await
        })
    }

    fn architecture_excerpt(
        &self,
        root: String,
        path: String,
        start: u32,
        lines: u32,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Excerpt>> {
        self.with_service(move |s| async move {
            s.architecture_excerpt(&root, &path, start, lines, &opts)
                .await
        })
    }

    fn architecture_at(
        &self,
        repo_path: String,
        rev: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchBaseline>> {
        self.with_service(move |s| async move { s.architecture_at(&repo_path, &rev, &opts).await })
    }

    fn architecture_baselines(
        &self,
        repo_path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchBaselines>> {
        self.with_service(move |s| async move { s.architecture_baselines(&repo_path, &opts).await })
    }

    fn architecture_ages(
        &self,
        repo_path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchAges>> {
        self.with_service(move |s| async move { s.architecture_ages(&repo_path, &opts).await })
    }

    fn architecture_removals(
        &self,
        repo_path: String,
        base: String,
        ids: Vec<ElementId>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchRemovals>> {
        self.with_service(move |s| async move {
            s.architecture_removals(&repo_path, &base, ids, &opts).await
        })
    }

    fn architecture_summaries(
        &self,
        roots: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<ArchRootSummary>>> {
        self.with_service(move |s| async move { s.architecture_summaries(&roots, &opts).await })
    }

    fn architecture_excerpt_at(
        &self,
        repo_path: String,
        rev: String,
        path: String,
        start: u32,
        lines: u32,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Excerpt>> {
        self.with_service(move |s| async move {
            s.architecture_excerpt_at(&repo_path, &rev, &path, start, lines, &opts)
                .await
        })
    }

    fn architecture_flows_prepare(
        &self,
        repo_path: String,
        model: Arc<ArchModel>,
        excluded: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ArchFlowsPlan, AnalysisError>> {
        self.with_analysis(move |s| async move {
            s.architecture_flows_prepare(&repo_path, &model, excluded, &opts)
                .await
        })
    }

    fn architecture_flows_preview(
        &self,
        plan_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<str>>> {
        self.with_service(
            move |s| async move { s.architecture_flows_preview(&plan_id, &opts).await },
        )
    }

    fn architecture_flows_run(
        &self,
        plan_id: String,
        accept_consent: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ArchFlows, AnalysisError>> {
        self.with_analysis(move |s| async move {
            s.architecture_flows_run(&plan_id, accept_consent, &opts)
                .await
        })
    }

    fn architecture_flows_cached(
        &self,
        repo_path: String,
        model: Arc<ArchModel>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<ArchCachedFlows>>> {
        self.with_service(move |s| async move {
            s.architecture_flows_cached(&repo_path, &model, &opts).await
        })
    }

    fn analysis_cache_count(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<u64>> {
        self.with_service(move |s| async move { s.analysis_cache_count(&opts).await })
    }

    fn analysis_clear_cache(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move { s.analysis_clear_cache(&opts).await })
    }

    fn analysis_settings(
        &self,
        repo_id: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<AnalysisSettings>> {
        self.with_service(move |s| async move {
            Ok(s.analysis_settings(repo_id.as_deref(), &opts).await)
        })
    }

    fn set_analysis_setting(
        &self,
        repo_id: Option<String>,
        change: AnalysisSettingChange,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        self.with_service(move |s| async move {
            s.set_analysis_setting(repo_id.as_deref(), &change, &opts)
                .await
        })
    }

    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>> {
        self.inner.window.open_terminal(path)
    }

    fn subscribe(&self, listener: BridgeListener) -> Release {
        self.inner.events.on(move |e| listener(e))
    }
}

#[cfg(test)]
mod tests;

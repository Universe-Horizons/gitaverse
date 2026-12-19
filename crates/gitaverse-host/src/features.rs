//! Round 2 wiring of `create_core` (port of `features.ts`): the remote (0.3), rewrite (0.4),
//! hosting (0.5), productivity (0.6) and maintenance (1.0) stacks over the core's command
//! pipeline, plus the method groups that serve them (`gitaverse-api-remote`, `-rewrite`,
//! `-hosting`, `-productivity`).
//!
//! One instance of each engine serves every repository: the remote engine (M-25) with the askpass
//! bridge, the rewrite engine (M-29, one `cat-file` pool per repository it touches) and the blame
//! port (M-41, cached). Their handlers are registered on the core's `CommandRegistry`, so every
//! command they run is journaled by the same `UndoJournal` as the local commands.
//!
//! Rust additions: "Analyse with Claude" (`gitaverse-api-analysis` over `AnalysisService`, with
//! the Messages API client and the OS keychain; ADR-0007), the architecture of a repository or folder
//! (`gitaverse-api-architecture` over `ArchitectureService`; ADR-0009; its flows with Claude send
//! through the analysis' own model gateway, so they share its backends, key, consent rules and
//! spending cap), and the long-running loops of these services (auto-fetch, search index, author
//! index, settings, profiles and workspaces reloads) are spawned here on the core's spawner, each
//! with a child of the core's cancellation token.

use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_adapter_claude::{ClaudeClient, ClaudeCodeCli, ClaudeOptions};
use gitaverse_adapter_credentials::{GitCredentialStore, GitCredentialStoreDeps};
use gitaverse_adapter_hosting_azure::AzureProviderFactory;
use gitaverse_adapter_hosting_bitbucket_cloud::BitbucketCloudFactory;
use gitaverse_adapter_hosting_bitbucket_dc::bitbucket_dc_provider;
use gitaverse_adapter_hosting_gitea::GiteaProviderFactory;
use gitaverse_adapter_hosting_github::GithubProviderFactory;
use gitaverse_adapter_hosting_gitlab::gitlab_provider;
use gitaverse_adapter_keyring::KeyringSecretStore;
use gitaverse_adapter_pty::{PortablePty, select_shell};
use gitaverse_api::{MethodGroup, Spawner};
use gitaverse_api_analysis::{AnalysisApiDeps, analysis_methods};
use gitaverse_api_architecture::{ArchitectureApiDeps, architecture_methods};
use gitaverse_api_hosting::{HostingApiServices, HostingDeps, HostingSessions, hosting_methods};
use gitaverse_api_productivity::{
    ProductivityDeps, ProductivityServices, ProductivitySessions, productivity_methods,
};
use gitaverse_api_remote::{RemoteDeps, RemoteSessions, remote_methods};
use gitaverse_api_rewrite::{RewriteDeps, RewriteSessions, rewrite_methods};
use gitaverse_application::analysis::{
    AnalysisDeps, AnalysisService, AnalysisSettingsSource, BlockingPool, RepoResolver,
};
use gitaverse_application::architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService,
};
use gitaverse_application::{
    AppStateService, AuthorIndex, BulkPuller, CommandExecutor, CommandProviderOptions,
    CommandRegistry, FileProviderOptions, GlobalGitConfig, IntegrationServices,
    IntegrationServicesDeps, ListWorktrees, LocalServices, MaintenanceServices,
    MaintenanceServicesDeps, NotificationService, OAuthClientSource, ProfileService,
    ProfileServiceDeps, RefsService, RegistryEvent, RegistryView, RemoteFetcher, RemoteServices,
    RemoteServicesDeps, RepositoryRegistry, RewriteHandlerDeps, RewritePorts, RewriteServices,
    RewriteServicesDeps, SearchIndex, SearchIndexOptions, SessionProvider, SettingsService,
    SettingsServiceDeps, TerminalCloseReason, TerminalService, TerminalServiceDeps, UndoJournal,
    WorkingFileHandlerDeps, WorkingFileService, WorkingFileServiceDeps, WorkspaceServices,
    WorkspaceServicesDeps, WorkspaceSessions, branch_provider, command_provider,
    create_integration_services, create_maintenance_services, create_remote_services,
    create_rewrite_handlers, create_rewrite_services, create_workspace_services, file_provider,
    register_working_file_handlers, remote_port_ref_fetcher, repo_provider, tag_provider,
};
use gitaverse_domain::{RepoPath, RepositoryInfo};
use gitaverse_git_engine::read::PoolFactory;
use gitaverse_git_engine::remote::{
    AskpassBridge, AskpassBridgeDeps, AskpassRuntime, GitCliRemoteEngineDeps,
    create_git_cli_remote_engine,
};
use gitaverse_git_engine::{
    GitCliBlame, GitCliBlameDeps, GitCliRewriteEngineDeps, PoolRegistry, RewriteEngine,
    create_git_cli_blame, create_git_cli_rewrite_engine,
};
use gitaverse_git_exec::{GitInstallation, GitRunner};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Release, Result};
use gitaverse_ports::{
    AskpassStarterPort, ClockPort, CredentialStorePort, DocumentStorePort, EnvPort, FileSystemPort,
    HttpClientPort, LanguageModelPort, LoopbackListenerPort, ProcessSpawnerPort, ProviderFactory,
    PtyPort, SecretStorePort, SecureRandomPort, ShellSpec, StallTimeout,
};

use crate::config::CoreLimits;
use crate::global_git_config::HostGlobalGitConfig;
use crate::random::OsRandom;

/// Every hosting provider the core ships (GitHub, GitLab, Bitbucket Cloud and Data Center,
/// Azure DevOps, Gitea; TS `defaultHostingProviders`).
pub fn default_hosting_providers() -> Vec<Arc<dyn ProviderFactory>> {
    vec![
        Arc::new(GithubProviderFactory::new()),
        Arc::new(gitlab_provider()),
        Arc::new(BitbucketCloudFactory::new()),
        Arc::new(bitbucket_dc_provider()),
        Arc::new(AzureProviderFactory::new()),
        Arc::new(GiteaProviderFactory::new()),
    ]
}

/// Options of the Round 2 features (`CoreOptions::features`; TS `FeatureOptions`). All
/// optional.
#[derive(Clone, Default)]
pub struct FeatureOptions {
    /// Hosting providers (default [`default_hosting_providers`]).
    pub hosting_providers: Option<Vec<Arc<dyn ProviderFactory>>>,
    /// OAuth applications per provider and host (default none: token sign-in only).
    pub oauth_clients: Option<OAuthClientSource>,
    /// OAuth redirect listener on 127.0.0.1 (default none: the device flow only).
    pub loopback: Option<Arc<dyn LoopbackListenerPort>>,
    /// How long a credential prompt waits for the client (default 2 minutes).
    pub credential_timeout: Option<Duration>,
    /// Network watchdog (engine default 120 s).
    pub stall_timeout: Option<Duration>,
    /// The shell of the integrated terminal (default: from the environment, `select_shell`).
    pub shell: Option<ShellSpec>,
    /// The app's build (its version and commit, as the "What's new" record names it). The
    /// Architecture service reuses the last model of a working folder only when the same build
    /// made it, so a new build reads every folder once again; the running executable's size and
    /// modification time are part of the build too, so a rebuilt executable is another build
    /// whatever this says (default: none, the executable alone).
    pub build_id: Option<String>,
}

impl std::fmt::Debug for FeatureOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureOptions")
            .field(
                "hosting_providers",
                &self.hosting_providers.as_ref().map(Vec::len),
            )
            .field("oauth_clients", &self.oauth_clients.is_some())
            .field("loopback", &self.loopback.is_some())
            .field("credential_timeout", &self.credential_timeout)
            .field("stall_timeout", &self.stall_timeout)
            .field("shell", &self.shell)
            .field("build_id", &self.build_id)
            .finish()
    }
}

/// Test seams of the Round 2 features (part of `CorePortOverrides`; TS `FeatureOverrides`).
#[derive(Clone, Default)]
pub struct FeatureOverrides {
    /// Where git credentials and hosting tokens are stored (default: `GitCredentialStore`, the
    /// user's git credential helpers).
    pub credential_store: Option<Arc<dyn CredentialStorePort>>,
    /// Pseudo-terminals (default: `PortablePty`).
    pub pty: Option<Arc<dyn PtyPort>>,
    /// Randomness of OAuth flows and askpass sessions (default: the OS generator).
    pub random: Option<Arc<dyn SecureRandomPort>>,
    /// Credential prompts of git and ssh (default: the `AskpassBridge` over the helper
    /// program). Rust addition.
    pub askpass: Option<Arc<dyn AskpassStarterPort>>,
    /// The `api-key` backend of "Analyse with Claude" (default: `ClaudeClient` over the core's
    /// HTTP client and `api.anthropic.com`). Rust addition; tests pass a scripted fake.
    pub language_model: Option<Arc<dyn LanguageModelPort>>,
    /// The `claude-code` backend of "Analyse with Claude", the default backend (default:
    /// `ClaudeCodeCli`, the user's `claude` through the core's process spawner). Rust
    /// addition; tests pass a scripted fake (`check-test-egress` requires it next to
    /// `language_model`).
    pub claude_code: Option<Arc<dyn LanguageModelPort>>,
    /// Where the Anthropic API key is stored (default: `KeyringSecretStore`, the OS keychain,
    /// which probes nothing until used). Rust addition; tests pass an in-memory store.
    pub secret_store: Option<Arc<dyn SecretStorePort>>,
    /// The user's global git config, which the profiles read their first identity from and
    /// write it to while their sync is on (default: [`HostGlobalGitConfig`], `git config
    /// --global` through the core's runner). Rust addition.
    pub global_git_config: Option<Arc<dyn GlobalGitConfig>>,
}

impl std::fmt::Debug for FeatureOverrides {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureOverrides")
            .field("credential_store", &self.credential_store.is_some())
            .field("pty", &self.pty.is_some())
            .field("random", &self.random.is_some())
            .field("askpass", &self.askpass.is_some())
            .field("language_model", &self.language_model.is_some())
            .field("claude_code", &self.claude_code.is_some())
            .field("secret_store", &self.secret_store.is_some())
            .field("global_git_config", &self.global_git_config.is_some())
            .finish()
    }
}

/// The productivity services, served by `gitaverse-api-productivity` (TS `ProductivityStack`).
#[derive(Clone)]
pub struct ProductivityStack {
    /// Blame (cached).
    pub blame: Arc<GitCliBlame>,
    /// The search index.
    pub search: Arc<SearchIndex>,
    /// Authors per repository.
    pub authors: Arc<AuthorIndex>,
    /// Settings.
    pub settings: Arc<SettingsService>,
    /// Profiles.
    pub profiles: Arc<ProfileService>,
    /// Notifications.
    pub notifications: Arc<NotificationService>,
    /// Workspaces, inbox and WIP.
    pub workspaces: Arc<WorkspaceServices>,
    /// Working files.
    pub files: Arc<WorkingFileService>,
    /// The integrated terminal.
    pub terminal: Arc<TerminalService>,
}

impl std::fmt::Debug for ProductivityStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProductivityStack").finish_non_exhaustive()
    }
}

/// Everything the Round 2 features add to the core (`CoreDeps::features`; TS `CoreFeatures`).
#[derive(Clone)]
pub struct CoreFeatures {
    /// Remotes, fetch, pull, push, clone, credentials, auto-fetch.
    pub remote: Arc<RemoteServices>,
    /// Merge, rebase, cherry-pick, conflicts, operation state.
    pub rewrite: Arc<RewriteServices>,
    /// Hosting accounts, providers, pull requests and issues.
    pub integrations: Arc<IntegrationServices>,
    /// The productivity services.
    pub productivity: ProductivityStack,
    /// Maintenance (`maintenance.run`).
    pub maintenance: Arc<MaintenanceServices>,
    /// The credential store shared by git credentials and hosting tokens.
    pub credentials: Arc<dyn CredentialStorePort>,
    /// "Analyse with Claude" (Rust addition).
    pub analysis: Arc<AnalysisService>,
    /// The architecture of a repository or folder (Rust addition).
    pub architecture: Arc<ArchitectureService>,
}

impl std::fmt::Debug for CoreFeatures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreFeatures").finish_non_exhaustive()
    }
}

/// Runs the analysis's per-file parsing on the `blocking` pool, off the executor.
struct UnblockPool;

impl BlockingPool for UnblockPool {
    fn run(&self, job: Box<dyn FnOnce() + Send + 'static>) -> BoxFuture<'static, ()> {
        Box::pin(blocking::unblock(job))
    }
}

/// Closes the `cat-file` pools of a repository's read engine (before fetch and gc on Windows).
pub type DisposePools = Arc<dyn Fn(&RepositoryInfo) -> BoxFuture<'static, ()> + Send + Sync>;

/// What [`create_features`] needs from the core (TS `FeatureDeps`).
#[derive(Clone)]
pub struct FeatureDeps {
    /// The located git.
    pub installation: GitInstallation,
    /// The decorated executor.
    pub runner: Arc<dyn GitRunner>,
    /// Platform, home and temporary directories.
    pub env: Arc<dyn EnvPort>,
    /// Files.
    pub fs: Arc<dyn FileSystemPort>,
    /// Processes (credential helpers, external merge tools).
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// Timers.
    pub clock: Arc<dyn ClockPort>,
    /// Documents.
    pub store: Arc<dyn DocumentStorePort>,
    /// HTTP for the hosting providers.
    pub http: Arc<dyn HttpClientPort>,
    /// The effective limits.
    pub limits: CoreLimits,
    /// The repository registry.
    pub registry: Arc<RepositoryRegistry>,
    /// The one command registry.
    pub command_registry: Arc<CommandRegistry>,
    /// The command executor.
    pub executor: Arc<CommandExecutor>,
    /// The undo journal.
    pub journal: Arc<UndoJournal>,
    /// The local facades.
    pub local: LocalServices,
    /// App state (profiles keep their tabs there).
    pub app_state: Arc<AppStateService>,
    /// Refs (search providers).
    pub refs: Arc<RefsService>,
    /// Closes a repository's `cat-file` pools.
    pub dispose_pools: DisposePools,
    /// The `cat-file` pools of the rewrite engine.
    pub pool: PoolFactory,
    /// Feature options.
    pub options: FeatureOptions,
    /// Test seams.
    pub overrides: FeatureOverrides,
    /// The askpass helper program (default: `gitaverse-askpass` next to the executable).
    pub askpass_helper: Option<PathBuf>,
    /// Arguments before the prompt when `askpass_helper` is given (helper mode of a host
    /// executable); unused for the default helper.
    pub askpass_helper_args: Vec<String>,
    /// The core's spawner: the remote engine's network drivers, the askpass listener and the
    /// services' loops run on it.
    pub spawn: Spawner,
    /// Cancelled by `Core::dispose`; each loop gets a child.
    pub cancel: CancellationToken,
}

impl std::fmt::Debug for FeatureDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureDeps")
            .field("executable", &self.installation.executable)
            .field("limits", &self.limits)
            .field("options", &self.options)
            .field("overrides", &self.overrides)
            .finish_non_exhaustive()
    }
}

type Cleanup = Box<dyn FnOnce() -> BoxFuture<'static, ()> + Send>;

/// The running features: services, method groups and shutdown (TS `FeatureStack`).
pub struct FeatureStack {
    /// The services.
    pub features: CoreFeatures,
    /// The method groups, in registration order (remote, rewrite, hosting, productivity, analysis,
    /// architecture).
    pub groups: Vec<MethodGroup>,
    cleanups: Mutex<Vec<Cleanup>>,
}

impl std::fmt::Debug for FeatureStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureStack")
            .field("groups", &self.groups.len())
            .finish_non_exhaustive()
    }
}

/// Runs the cleanups in reverse order; a panicking one is logged
/// (`core.features.disposeFailed`) and the others still run (TS caught a throwing cleanup).
async fn run_cleanups(cleanups: Vec<Cleanup>) {
    for cleanup in cleanups.into_iter().rev() {
        let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(cleanup));
        let outcome = match started {
            Ok(fut) => {
                futures_lite::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(fut)).await
            }
            Err(panic) => Err(panic),
        };
        if let Err(panic) = outcome {
            tracing::error!(error = %panic_text(&*panic), "core.features.disposeFailed");
        }
    }
}

/// The message of a panic payload.
pub(crate) fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

impl FeatureStack {
    /// Stops every service and engine pool. Idempotent; never fails.
    pub async fn dispose(&self) {
        let cleanups =
            std::mem::take(&mut *self.cleanups.lock().unwrap_or_else(PoisonError::into_inner));
        run_cleanups(cleanups).await;
    }

    /// Splits the stack into its services, its groups (handed to the server) and its shutdown
    /// (run by `Core::dispose`, or by `create_core`'s rollback).
    pub(crate) fn split(self) -> (CoreFeatures, Vec<MethodGroup>, FeatureCleanups) {
        let cleanups = self
            .cleanups
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        (
            self.features,
            self.groups,
            FeatureCleanups(Mutex::new(cleanups)),
        )
    }
}

/// The shutdown of a [`FeatureStack`] once its groups went to the server.
pub(crate) struct FeatureCleanups(Mutex<Vec<Cleanup>>);

impl FeatureCleanups {
    /// See [`FeatureStack::dispose`].
    pub(crate) async fn dispose(&self) {
        let cleanups = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        run_cleanups(cleanups).await;
    }
}

/// Collects cleanups while the features are built.
struct Cleanups(Vec<Cleanup>);

impl Cleanups {
    fn push_sync(&mut self, f: impl FnOnce() + Send + 'static) {
        self.0.push(Box::new(move || {
            f();
            Box::pin(std::future::ready(()))
        }));
    }

    fn push_async(&mut self, f: impl FnOnce() -> BoxFuture<'static, ()> + Send + 'static) {
        self.0.push(Box::new(f));
    }
}

/// Spawns `run` with a child of `cancel` (the token's registration lives as long as the task).
pub(crate) fn spawn_loop<F, Fut>(spawn: &Spawner, cancel: &CancellationToken, run: F)
where
    F: FnOnce(CancellationToken) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let child = cancel.child();
    spawn(Box::pin(async move {
        let token = child.token().clone();
        run(token).await;
        drop(child);
    }));
}

/// The build the Architecture service is told: `build_id` (the embedder's, if any) and the
/// identity of the running executable, its size and modification time. A folder's last model is
/// reused only by the build that made it, and the version is the same in every build
/// (`0.0.0`): with the executable's identity, a rebuilt executable never reuses a model another
/// one made, whether a detector changed without a version bump, a development build carries a
/// change that is not committed, or the embedder names no build (the command line).
fn architecture_build(build_id: Option<&str>) -> String {
    let exe = std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("exe {} {modified}", meta.len())
        })
        .unwrap_or_default();
    format!("{} {exe}", build_id.unwrap_or_default())
}

/// The askpass helper program next to the current executable (`gitaverse-askpass`), if it
/// exists.
fn default_askpass_helper() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        "gitaverse-askpass.exe"
    } else {
        "gitaverse-askpass"
    };
    let candidate = exe.parent()?.join(name);
    candidate.is_file().then_some(candidate)
}

struct DisposePoolsRegistry(DisposePools);

impl PoolRegistry for DisposePoolsRegistry {
    fn dispose_for<'a>(&'a self, repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        let closing = (self.0)(repo);
        Box::pin(async move {
            closing.await;
            Ok(())
        })
    }
}

/// Logs a document that could not be read; the service starts from defaults.
fn load_or_warn(name: &str, loaded: Result<()>) {
    if let Err(e) = loaded {
        tracing::warn!(
            module = "features",
            name,
            code = e.code().as_str(),
            "core.features.loadFailed"
        );
    }
}

/// Builds the Round 2 services and method groups (TS `createFeatures`). Loads the persisted
/// settings, profiles and workspaces; a document that cannot be read is logged and the service
/// starts from defaults.
///
/// # Errors
///
/// A handler that cannot be registered or a service that cannot be built (`Internal`,
/// `InvalidArgument`); whatever was built is stopped first.
pub async fn create_features(d: FeatureDeps) -> Result<FeatureStack> {
    let mut cleanups = Cleanups(Vec::new());
    match build(&d, &mut cleanups).await {
        Ok((features, groups)) => Ok(FeatureStack {
            features,
            groups,
            cleanups: Mutex::new(cleanups.0),
        }),
        Err(e) => {
            run_cleanups(cleanups.0).await;
            Err(e)
        }
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "one composition root: the order of the wiring is the documentation"
)]
async fn build(
    d: &FeatureDeps,
    cleanups: &mut Cleanups,
) -> Result<(CoreFeatures, Vec<MethodGroup>)> {
    let o = &d.options;
    let ov = &d.overrides;
    let call = CallOptions::default();
    let stall = o
        .stall_timeout
        .map_or(StallTimeout::EngineDefault, StallTimeout::After);

    // -- Engines ------------------------------------------------------------------------------
    let mut remote_deps = GitCliRemoteEngineDeps::new(
        d.installation.clone(),
        Arc::clone(&d.runner),
        Arc::clone(&d.fs),
        Arc::clone(&d.clock),
        Arc::new(DisposePoolsRegistry(Arc::clone(&d.dispose_pools))),
    );
    remote_deps.stall_timeout = stall;
    // Network commands drain git's output and clean up stale locks without being polled.
    remote_deps.spawn = Some(Arc::clone(&d.spawn));
    let remote_port = create_git_cli_remote_engine(remote_deps).remote;
    let random: Arc<dyn SecureRandomPort> = ov.random.clone().unwrap_or_else(|| Arc::new(OsRandom));
    let askpass: Option<Arc<dyn AskpassStarterPort>> = if let Some(a) = &ov.askpass {
        Some(Arc::clone(a))
    } else if let Some(runtime) = d
        .askpass_helper
        .clone()
        .map(|executable| AskpassRuntime {
            executable,
            args: d.askpass_helper_args.clone(),
        })
        .or_else(|| {
            default_askpass_helper().map(|executable| AskpassRuntime {
                executable,
                args: Vec::new(),
            })
        })
    {
        Some(Arc::new(AskpassBridge::new(AskpassBridgeDeps {
            tmp_dir: d.env.tmp_dir().to_path_buf(),
            runtime,
            platform: d.env.platform(),
            clock: Arc::clone(&d.clock) as _,
            random: Arc::clone(&random),
            spawn: Arc::clone(&d.spawn),
            request_timeout: None,
        })))
    } else {
        tracing::info!(module = "features", "core.askpass.unavailable");
        None
    };
    let rewrite_engine: Arc<RewriteEngine> =
        Arc::new(create_git_cli_rewrite_engine(GitCliRewriteEngineDeps {
            installation: d.installation.clone(),
            executor: Arc::clone(&d.runner),
            fs: Arc::clone(&d.fs),
            clock: Arc::clone(&d.clock),
            pool: Arc::clone(&d.pool),
            spawner: Some(Arc::clone(&d.spawner)),
        }));
    {
        let engine = Arc::clone(&rewrite_engine);
        cleanups.push_async(move || Box::pin(async move { engine.dispose().await }));
    }
    let blame = Arc::new(create_git_cli_blame(GitCliBlameDeps {
        installation: d.installation.clone(),
        executor: Arc::clone(&d.runner),
        fs: Arc::clone(&d.fs),
        clock: Arc::clone(&d.clock),
        capabilities_override: gitaverse_git_engine::read::CapabilitiesOverride::default(),
        cache_max_bytes: None,
    }));
    {
        let blame = Arc::clone(&blame);
        cleanups.push_sync(move || blame.cache().clear());
    }

    let credentials: Arc<dyn CredentialStorePort> = match &ov.credential_store {
        Some(store) => Arc::clone(store),
        None => Arc::new(GitCredentialStore::new(
            GitCredentialStoreDeps {
                spawner: Arc::clone(&d.spawner),
                env: Arc::clone(&d.env),
                documents: Arc::clone(&d.store),
                clock: Some(Arc::clone(&d.clock) as _),
            },
            gitaverse_adapter_credentials::GitCredentialStoreOptions::default(),
        )),
    };

    // -- Remote (0.3) and rewrite (0.4) -------------------------------------------------------
    let rewrite_ports = RewritePorts {
        merge: Arc::clone(&rewrite_engine.merge),
        rebase: Arc::clone(&rewrite_engine.rebase),
        cherry_pick: Arc::clone(&rewrite_engine.cherry_pick),
        sequencer: Arc::clone(&rewrite_engine.sequencer),
        conflicts: Arc::clone(&rewrite_engine.conflicts),
        merge_tool: Some(Arc::clone(&rewrite_engine.merge_tool)),
    };
    let mut remote_services = RemoteServicesDeps::new(
        Arc::clone(&d.executor),
        Arc::clone(&remote_port),
        Arc::clone(&d.clock),
        Arc::clone(&d.fs),
    );
    remote_services.askpass = askpass;
    remote_services.credential_store = Some(Arc::clone(&credentials));
    remote_services.credential_timeout = o.credential_timeout;
    remote_services.merge = Some(Arc::clone(&rewrite_ports.merge));
    remote_services.rebase = Some(Arc::clone(&rewrite_ports.rebase));
    remote_services.stall_timeout = stall;
    let remote = Arc::new(create_remote_services(&remote_services));
    {
        let remote = Arc::clone(&remote);
        cleanups.push_sync(move || remote.dispose());
    }
    for h in &remote.handlers {
        d.command_registry.register(Arc::clone(h))?.detach();
    }
    for h in create_rewrite_handlers(&RewriteHandlerDeps {
        ports: Some(rewrite_ports.clone().into()),
        fs: Some(Arc::clone(&d.fs)),
        published: None,
    }) {
        d.command_registry.register(h)?.detach();
    }
    let rewrite = Arc::new(create_rewrite_services(&RewriteServicesDeps {
        executor: Arc::clone(&d.executor),
        journal: Arc::clone(&d.journal),
        ports: Some(rewrite_ports.into()),
        fs: Some(Arc::clone(&d.fs)),
        clock: Some(Arc::clone(&d.clock) as _),
    }));
    {
        let remote = Arc::clone(&remote);
        spawn_loop(&d.spawn, &d.cancel, move |cancel| async move {
            remote.auto_fetch.run(cancel).await;
        });
    }

    // -- Hosting (0.5) ------------------------------------------------------------------------
    let integrations = Arc::new(create_integration_services(&IntegrationServicesDeps {
        http: Arc::clone(&d.http),
        clock: Arc::clone(&d.clock),
        store: Arc::clone(&d.store),
        tokens: Arc::clone(&credentials),
        random: Arc::clone(&random),
        oauth_clients: o.oauth_clients.clone(),
        loopback: o.loopback.clone(),
        remotes: Arc::new(remote.remotes.clone()),
        fetch: Arc::clone(&remote.fetch) as Arc<dyn RemoteFetcher>,
        branches: Arc::new(d.local.branch.clone()),
        worktrees: Arc::new(d.local.worktree.clone()),
        ref_fetcher: Some(remote_port_ref_fetcher(Arc::clone(&remote_port))),
        providers: o
            .hosting_providers
            .clone()
            .unwrap_or_else(default_hosting_providers),
        breaker: None,
        oauth_timeout: None,
    })?);
    {
        let integrations = Arc::clone(&integrations);
        cleanups.push_sync(move || integrations.dispose());
    }

    // -- Productivity (0.6) -------------------------------------------------------------------
    let settings = Arc::new(SettingsService::new(SettingsServiceDeps {
        store: Arc::clone(&d.store),
        clock: Arc::clone(&d.clock),
        platform: d.env.platform(),
        known_commands: None,
    }));
    {
        let settings = Arc::clone(&settings);
        cleanups.push_sync(move || settings.dispose());
    }
    load_or_warn("settings", settings.load(&call).await);
    let profiles = Arc::new(ProfileService::new(ProfileServiceDeps {
        store: Arc::clone(&d.store),
        clock: Arc::clone(&d.clock),
        tabs: Arc::clone(&d.app_state) as _,
        settings: Some(Arc::clone(&settings)),
        git_config: Some(ov.global_git_config.clone().unwrap_or_else(|| {
            Arc::new(HostGlobalGitConfig::new(
                d.installation.clone(),
                Arc::clone(&d.runner),
            ))
        })),
    }));
    {
        let profiles = Arc::clone(&profiles);
        cleanups.push_sync(move || profiles.dispose());
    }
    load_or_warn("profiles", profiles.load(&call).await);
    let notifications = Arc::new(NotificationService::new(
        Arc::clone(&settings),
        Arc::clone(&d.clock),
    ));
    {
        let notifications = Arc::clone(&notifications);
        cleanups.push_sync(move || notifications.events().clear());
    }

    let workspaces = Arc::new(create_workspace_services(WorkspaceServicesDeps {
        store: Arc::clone(&d.store),
        clock: Arc::clone(&d.clock),
        fs: Arc::clone(&d.fs),
        sessions: WorkspaceSessions::new(Arc::clone(&d.registry) as Arc<dyn SessionProvider>),
        fetch: Some(Arc::clone(&remote.fetch) as Arc<dyn RemoteFetcher>),
        pull: Some(Arc::new(remote.pull.clone()) as Arc<dyn BulkPuller>),
        concurrency: None,
        status: None,
        pull_requests: Arc::clone(&integrations.pull_requests) as _,
        issues: Arc::clone(&integrations.issues) as _,
        home: Some(d.env.home_dir().to_string_lossy().into_owned()),
    }));
    {
        let workspaces = Arc::clone(&workspaces);
        cleanups.push_sync(move || workspaces.dispose());
    }
    load_or_warn("workspaces", workspaces.load(&call).await);

    let search = Arc::new(SearchIndex::new(SearchIndexOptions {
        providers: vec![
            branch_provider(Arc::clone(&d.refs) as _),
            tag_provider(Arc::clone(&d.refs) as _),
            file_provider(FileProviderOptions::default()),
            repo_provider(Arc::clone(&d.registry) as Arc<dyn RegistryView>),
            command_provider(
                Arc::clone(&d.command_registry) as _,
                CommandProviderOptions::default(),
            ),
        ],
        clock: Some(Arc::clone(&d.clock) as _),
        max_entries_per_segment: None,
    })?);
    {
        let search = Arc::clone(&search);
        cleanups.push_sync(move || search.dispose());
    }
    let authors = Arc::new(AuthorIndex::default());

    let file_handlers = register_working_file_handlers(
        &d.command_registry,
        &WorkingFileHandlerDeps::new(Arc::clone(&d.fs)),
    )?;
    file_handlers.detach();
    let files = Arc::new(WorkingFileService::new(WorkingFileServiceDeps {
        executor: Arc::clone(&d.executor),
        fs: Arc::clone(&d.fs),
        max_file_bytes: None,
    }));

    let pty: Arc<dyn PtyPort> = match &ov.pty {
        Some(pty) => Arc::clone(pty),
        None => Arc::new(PortablePty::new(Arc::clone(&d.env))),
    };
    let shell = o.shell.clone().unwrap_or_else(|| select_shell(&*d.env));
    let mut terminal_deps = TerminalServiceDeps::new(pty, shell, Arc::clone(&d.clock) as _);
    let list_worktrees: ListWorktrees = Arc::new(|session, opts| {
        let port = session.engine.worktree.clone();
        let info = session.info.clone();
        let opts = opts.clone();
        Box::pin(async move {
            let Some(port) = port else {
                return Ok(Vec::new());
            };
            let listed = port.list(&info, &opts).await?;
            Ok(listed
                .into_iter()
                .map(|w| w.path)
                .collect::<Vec<RepoPath>>())
        })
    });
    terminal_deps.list_worktrees = Some(list_worktrees);
    let terminal = Arc::new(TerminalService::new(terminal_deps));
    {
        let terminal = Arc::clone(&terminal);
        cleanups.push_async(move || Box::pin(async move { terminal.dispose().await }));
    }

    // -- Maintenance (1.0) --------------------------------------------------------------------
    let maintenance = Arc::new(create_maintenance_services(MaintenanceServicesDeps {
        executor: Arc::clone(&d.executor),
        clock: Arc::clone(&d.clock),
        extras: None,
        fs: Some(Arc::clone(&d.fs)),
    }));
    for h in &maintenance.handlers {
        d.command_registry.register(Arc::clone(h))?.detach();
    }

    // -- Session lifecycle: what a closed repository leaves behind ----------------------------
    let closed: Release = {
        let remote = Arc::clone(&remote);
        let integrations = Arc::clone(&integrations);
        let authors = Arc::clone(&authors);
        let search = Arc::clone(&search);
        let blame = Arc::clone(&blame);
        let terminal = Arc::downgrade(&terminal);
        let spawn = Arc::clone(&d.spawn);
        d.registry.events.on(move |event| {
            if let RegistryEvent::Closed { id } = event {
                remote.auto_fetch.unregister(id);
                integrations.forget_decorations(id);
                authors.forget(id);
                search.forget(id);
                blame.cache().invalidate_repo(id.as_str());
                if let Some(terminal) = terminal.upgrade() {
                    let id = id.clone();
                    spawn(Box::pin(async move {
                        terminal
                            .close_session(&id, TerminalCloseReason::SessionClosed)
                            .await;
                    }));
                }
            }
        })
    };
    cleanups.push_sync(move || drop(closed));

    // -- Background loops (Rust addition: TS ran them on the event loop) ----------------------
    {
        let search = Arc::clone(&search);
        spawn_loop(
            &d.spawn,
            &d.cancel,
            move |c| async move { search.run(c).await },
        );
        let authors = Arc::clone(&authors);
        spawn_loop(
            &d.spawn,
            &d.cancel,
            move |c| async move { authors.run(c).await },
        );
        let settings = Arc::clone(&settings);
        spawn_loop(&d.spawn, &d.cancel, move |c| async move {
            settings.run(c).await;
        });
        let profiles = Arc::clone(&profiles);
        spawn_loop(&d.spawn, &d.cancel, move |c| async move {
            profiles.run(c).await;
        });
        let workspaces = Arc::clone(&workspaces);
        spawn_loop(&d.spawn, &d.cancel, move |c| async move {
            workspaces.run(c).await;
        });
    }

    let productivity = ProductivityStack {
        blame: Arc::clone(&blame),
        search: Arc::clone(&search),
        authors: Arc::clone(&authors),
        settings: Arc::clone(&settings),
        profiles: Arc::clone(&profiles),
        notifications: Arc::clone(&notifications),
        workspaces: Arc::clone(&workspaces),
        files: Arc::clone(&files),
        terminal: Arc::clone(&terminal),
    };
    // -- Analyse with Claude (Rust addition, ADR-0007) ------------------------------------------
    let model: Arc<dyn LanguageModelPort> = match &ov.language_model {
        Some(m) => Arc::clone(m),
        None => Arc::new(ClaudeClient::new(
            Arc::clone(&d.http),
            Arc::clone(&d.clock),
            ClaudeOptions::default(),
        )?),
    };
    let claude_code: Arc<dyn LanguageModelPort> = match &ov.claude_code {
        Some(m) => Arc::clone(m),
        None => Arc::new(ClaudeCodeCli::new(
            Arc::clone(&d.spawner),
            Arc::clone(&d.env),
            Arc::clone(&d.clock),
        )),
    };
    let analysis = Arc::new(AnalysisService::new(AnalysisDeps {
        repos: Arc::clone(&d.registry) as Arc<dyn RepoResolver>,
        settings: Arc::clone(&settings) as Arc<dyn AnalysisSettingsSource>,
        model,
        claude_code,
        secrets: ov
            .secret_store
            .clone()
            .unwrap_or_else(|| Arc::new(KeyringSecretStore::new())),
        env: Arc::clone(&d.env),
        documents: Arc::clone(&d.store),
        clock: Arc::clone(&d.clock),
        random: Arc::clone(&random),
        pool: Arc::new(UnblockPool),
    }));
    let analysis_settings = Arc::clone(&settings);
    // -- Architecture (Rust addition, ADR-0009) -------------------------------------------------
    let architecture = Arc::new(
        ArchitectureService::new(ArchitectureDeps {
            fs: Arc::clone(&d.fs),
            repos: Arc::clone(&d.registry) as Arc<dyn RepoResolver>,
            settings: Arc::clone(&settings) as Arc<dyn ArchSettingsSource>,
            documents: Arc::clone(&d.store),
            clock: Arc::clone(&d.clock),
            pool: Arc::new(UnblockPool),
            gateway: Some(analysis.gateway()),
            analysis_settings: Arc::clone(&settings) as Arc<dyn AnalysisSettingsSource>,
            random: Arc::clone(&random),
        })
        .with_build(architecture_build(o.build_id.as_deref())),
    );

    let groups = vec![
        remote_methods(RemoteDeps {
            services: Arc::clone(&remote) as _,
            sessions: Arc::clone(&d.registry) as Arc<dyn RemoteSessions>,
            clock: Arc::clone(&d.clock),
        }),
        rewrite_methods(RewriteDeps {
            services: Arc::clone(&rewrite) as _,
            sessions: Arc::clone(&d.registry) as Arc<dyn RewriteSessions>,
        }),
        hosting_methods(HostingDeps {
            services: HostingApiServices::from_integration(&integrations),
            sessions: Arc::clone(&d.registry) as Arc<dyn HostingSessions>,
        }),
        productivity_methods(ProductivityDeps {
            services: ProductivityServices {
                blame: Some(blame as _),
                search: Some(search),
                authors: Some(authors),
                settings: Some(settings),
                profiles: Some(profiles),
                workspaces: Some(Arc::clone(&workspaces.workspaces)),
                inbox: Some(Arc::clone(&workspaces) as _),
                wip: Some(Arc::clone(&workspaces) as _),
                files: Some(files as _),
                terminal: Some(terminal),
                notifications: Some(notifications),
                folders: Some(Arc::clone(&workspaces) as _),
            },
            sessions: Arc::clone(&d.registry) as Arc<dyn ProductivitySessions>,
        }),
        analysis_methods(AnalysisApiDeps {
            service: Arc::clone(&analysis),
            settings: Some(analysis_settings),
        }),
        architecture_methods(ArchitectureApiDeps {
            service: Arc::clone(&architecture),
        }),
    ];
    Ok((
        CoreFeatures {
            remote,
            rewrite,
            integrations,
            productivity,
            maintenance,
            credentials,
            analysis,
            architecture,
        },
        groups,
    ))
}

#[cfg(test)]
mod tests {
    //! The cleanup half of TS `a cleanup that throws is logged and the others still run`.

    use std::sync::atomic::{AtomicUsize, Ordering};

    use gitaverse_testing::RecordingLogger;

    use super::*;

    #[test]
    fn the_architecture_build_names_the_embedders_build_and_this_executable() {
        let exe = std::fs::metadata(std::env::current_exe().unwrap()).unwrap();
        let named = architecture_build(Some("0.0.0+0123456789ab"));
        assert!(named.starts_with("0.0.0+0123456789ab "), "{named}");
        assert!(named.contains(&format!("exe {} ", exe.len())), "{named}");
        // Without a build id the executable alone tells builds apart.
        let unnamed = architecture_build(None);
        assert!(
            unnamed.contains(&format!("exe {} ", exe.len())),
            "{unnamed}"
        );
        assert_ne!(unnamed, named);
        // The same executable is the same build.
        assert_eq!(architecture_build(None), unnamed);
    }

    #[test]
    fn a_cleanup_that_throws_is_logged_and_the_others_still_run() {
        let ran = Arc::new(AtomicUsize::new(0));
        let mut cleanups = Cleanups(Vec::new());
        for i in 0..3 {
            let ran = Arc::clone(&ran);
            cleanups.push_sync(move || {
                assert!(i != 1, "release failed");
                ran.fetch_add(1, Ordering::SeqCst);
            });
        }
        let ran_async = Arc::clone(&ran);
        cleanups.push_async(move || {
            Box::pin(async move {
                ran_async.fetch_add(1, Ordering::SeqCst);
            })
        });
        let logger = RecordingLogger::new();
        logger.with_default(|| futures_lite::future::block_on(run_cleanups(cleanups.0)));
        assert_eq!(ran.load(Ordering::SeqCst), 3);
        let failed = logger.find("core.features.disposeFailed");
        assert_eq!(failed.len(), 1);
        assert!(
            serde_json::to_string(&failed[0].fields)
                .unwrap_or_default()
                .contains("release failed")
        );
    }
}

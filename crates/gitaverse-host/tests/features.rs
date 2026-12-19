//! Port of `features.test.ts`: the Round 2 wiring of `create_core` over the fake host (the
//! groups and command handlers it registers, the bundled-git choice of F-155, the maintenance
//! group's paths and the features' lifecycle). The flows themselves run end to end in the
//! `e2e_*` tests.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "test assertions"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_adapter_git_bundled::BundledGitOptions;
use gitaverse_api::{ApiLimits, EventSink, MethodSpec, Payload, RequestContext, RequestParts};
use gitaverse_application::{
    BundleLogs, CommandRegistry, DiagnosticsBundle, DiagnosticsOptions, MaintenanceCapabilities,
    MaintenanceReport, MaintenanceRunOptions, MaintenanceStatus, MaintenanceTask,
    MaintenanceTaskStatus, RepositorySession, TaskResult,
};
use gitaverse_application_testing::{TestSessionOptions, create_test_session};
use gitaverse_domain::RepoId;
use gitaverse_git_engine::read::ObjectPool;
use gitaverse_git_exec::{ObjectContent, ObjectInfo, ObjectReadOptions};
use gitaverse_host::methods::DiagnosticsExport;
use gitaverse_host::test_support::must;
use gitaverse_host::{
    Core, DiagnosticsApi, FeatureDeps, FeatureOptions, FeatureOverrides, MaintenanceApi,
    MaintenanceMethodsDeps, MaintenanceSessions, create_core, create_features, maintenance_methods,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_testing::{FakeEnvOptions, FakeHttpClient};
use serde_json::{Value, json};
use support::fake_host::{FakeHost, answer_version};
use support::{call, lock, run};

async fn start(host: &FakeHost, spawn: &gitaverse_api::Spawner) -> Core {
    must(create_core(host.options(spawn)).await)
}

// --- Round 2 groups and handlers -----------------------------------------------------------------

#[test]
fn serves_the_remote_rewrite_hosting_productivity_and_maintenance_groups() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let names = core.server.method_names();
        for m in [
            "fetch.run",
            "pull.run",
            "push.run",
            "clone.run",
            "credential.respond",
            "merge.run",
            "rebase.run",
            "conflicts.resolve",
            "operation.continue",
            "hosting.account.connect",
            "hosting.pull.list",
            "blame.file",
            "search.query",
            "settings.set",
            "profiles.switch",
            "workspaces.create",
            "files.write",
            "terminal.open",
            "maintenance.run",
            "maintenance.capabilities",
            "diagnostics.export",
        ] {
            assert!(names.iter().any(|n| n == m), "missing {m}");
        }
        core.dispose().await;
    });
}

#[test]
fn registers_every_round_2_command_kind_on_the_one_command_registry() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let r = &core.deps.commands.registry;
        for kind in [
            "remote.add",
            "fetch",
            "pull",
            "push",
            "merge",
            "rebase",
            "cherryPick",
            "conflict.resolve",
            "file.write",
            "maintenance.run",
        ] {
            assert!(r.get(kind).is_some(), "{kind}");
        }
        // Rust addition: every kind of the fully built core has an undo guarantee row that
        // agrees with its handler about being undoable (rust-coding-standards.md §13.4).
        assert_eq!(
            gitaverse_application::undo_guarantee_gaps(r),
            Vec::<String>::new()
        );
        // TS listed the feature keys; the Rust struct names them.
        let f = &core.deps.features;
        let _ = (
            &f.credentials,
            &f.integrations,
            &f.maintenance,
            &f.productivity,
            &f.remote,
            &f.rewrite,
        );
        let factories = f.integrations.registry.factories();
        let mut ids: Vec<&str> = factories.iter().map(|p| p.id()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            [
                "azure",
                "bitbucketCloud",
                "bitbucketDc",
                "gitea",
                "github",
                "gitlab"
            ]
        );
        core.dispose().await;
    });
}

#[test]
fn hosting_providers_are_configurable() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.features.hosting_providers = Some(Vec::new());
        let core = must(create_core(o).await);
        assert!(
            core.deps
                .features
                .integrations
                .registry
                .factories()
                .is_empty()
        );
        core.dispose().await;
    });
}

// --- bundled git (F-155) -------------------------------------------------------------------------

const BUNDLED: &str = "/bundle/linux-x64/bin/git";

fn bundled(host: &FakeHost, version: &str) {
    host.fs.seed([(BUNDLED, "bin")]);
    answer_version(&host.spawner, BUNDLED, version);
}

fn bundle(root: Option<&str>) -> BundledGitOptions {
    BundledGitOptions {
        bundle_root: root.map(str::to_owned),
        arch: Some("x64".to_owned()),
        ..BundledGitOptions::default()
    }
}

fn executable(core: &Core) -> String {
    core.deps
        .installation
        .executable
        .to_string_lossy()
        .into_owned()
}

#[test]
fn a_usable_bundle_is_preferred_to_the_system_git() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        bundled(&host, "2.47.1");
        let mut o = host.options(&spawn);
        o.bundled_git = Some(bundle(Some("/bundle")));
        let core = must(create_core(o).await);
        assert_eq!(executable(&core), BUNDLED);
        core.dispose().await;
    });
}

#[test]
fn the_root_may_come_from_gitaverse_bundled_git_the_system_git_toggle_skips_it() {
    run(|spawn| async move {
        let host = FakeHost::new(FakeEnvOptions {
            vars: vec![
                ("PATH".to_owned(), Some("/usr/bin".to_owned())),
                (
                    "GITAVERSE_BUNDLED_GIT".to_owned(),
                    Some("/bundle".to_owned()),
                ),
            ],
            ..FakeEnvOptions::default()
        });
        bundled(&host, "2.47.1");
        let mut o = host.options(&spawn);
        o.bundled_git = Some(bundle(None));
        let via_env = must(create_core(o).await);
        assert_eq!(executable(&via_env), BUNDLED);
        let mut o = host.options(&spawn);
        o.bundled_git = Some(BundledGitOptions {
            use_system_git: true,
            ..bundle(None)
        });
        let toggled = must(create_core(o).await);
        assert_eq!(executable(&toggled), "/usr/bin/git");
        via_env.dispose().await;
        toggled.dispose().await;
    });
}

#[test]
fn a_missing_or_mismatching_bundle_falls_back_to_the_system_git_git_path_skips_the_bundle() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.bundled_git = Some(bundle(Some("/nowhere")));
        let missing = must(create_core(o).await);
        assert_eq!(executable(&missing), "/usr/bin/git");

        bundled(&host, "2.40.0");
        let mut o = host.options(&spawn);
        o.bundled_git = Some(BundledGitOptions {
            expected_version: Some("2.47.1".to_owned()),
            ..bundle(Some("/bundle"))
        });
        let pinned = must(create_core(o).await);
        assert_eq!(executable(&pinned), "/usr/bin/git");

        let mut o = host.options(&spawn);
        o.git_path = Some("/usr/bin/git".to_owned());
        o.bundled_git = Some(bundle(Some("/bundle")));
        let explicit = must(create_core(o).await);
        assert_eq!(executable(&explicit), "/usr/bin/git");
        for c in [missing, pinned, explicit] {
            c.dispose().await;
        }
    });
}

// --- maintenance group ---------------------------------------------------------------------------

fn report() -> MaintenanceReport {
    MaintenanceReport {
        status: MaintenanceStatus::Ok,
        tasks: vec![TaskResult::new(
            MaintenanceTask::Gc,
            MaintenanceTaskStatus::Done,
            1,
        )],
        duration_ms: 1,
        objects_bytes_before: None,
        objects_bytes_after: None,
    }
}

fn bundle_with(app: Value) -> DiagnosticsBundle {
    DiagnosticsBundle {
        schema: 1,
        created_at: 0,
        app,
        logs: BundleLogs {
            available: 0,
            included: 0,
            records: Vec::new(),
        },
        doctor: json!([]),
        scheduler: json!({}),
        governor: json!({}),
        repositories: Vec::new(),
        warnings: Vec::new(),
    }
}

/// What the fake maintenance group answers.
#[derive(Default)]
struct Script {
    run: Option<AppError>,
    capabilities: Option<AppError>,
    exported: Option<std::result::Result<DiagnosticsBundle, AppError>>,
}

struct Fakes {
    script: Script,
    seen: Mutex<Vec<MaintenanceRunOptions>>,
}

impl MaintenanceApi for Fakes {
    fn run<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _tasks: &'a [MaintenanceTask],
        o: &'a MaintenanceRunOptions,
    ) -> BoxFuture<'a, Result<MaintenanceReport>> {
        lock(&self.seen).push(o.clone());
        let r = self.script.run.clone().map_or_else(|| Ok(report()), Err);
        Box::pin(std::future::ready(r))
    }

    fn capabilities<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MaintenanceCapabilities>> {
        let r = self.script.capabilities.clone().map_or_else(
            || {
                Ok(MaintenanceCapabilities {
                    supported: vec![MaintenanceTask::Gc],
                    commit_graph: None,
                })
            },
            Err,
        );
        Box::pin(std::future::ready(r))
    }
}

impl DiagnosticsApi for Fakes {
    fn export<'a>(
        &'a self,
        _o: &'a DiagnosticsOptions,
    ) -> BoxFuture<'a, Result<DiagnosticsBundle>> {
        let r = self
            .script
            .exported
            .clone()
            .unwrap_or_else(|| Ok(bundle_with(json!({}))));
        Box::pin(std::future::ready(r))
    }
}

struct Sessions(Option<Arc<RepositorySession>>);

impl MaintenanceSessions for Sessions {
    fn get(&self, _id: &RepoId) -> Option<Arc<RepositorySession>> {
        self.0.clone()
    }
}

struct Group {
    methods: Vec<MethodSpec>,
    fakes: Arc<Fakes>,
}

impl Group {
    async fn call(&self, name: &str, params: Value) -> Result<Value> {
        let spec = self.methods.iter().find(|m| m.name() == name).unwrap();
        let ctx = RequestContext::new(RequestParts {
            options: CallOptions {
                correlation_id: Some("corr-1".to_owned()),
                ..CallOptions::default()
            },
            limits: ApiLimits::default(),
            sink: EventSink::discard(),
            connection: None,
        });
        let running = spec
            .invoke(ctx, Payload::Json(params))
            .unwrap_or_else(|issues| panic!("{name}: {issues:?}"));
        running.await.map(|p| p.to_json().unwrap())
    }
}

async fn group(script: Script, known: bool) -> Group {
    let session = if known {
        Some(Arc::clone(
            &must(create_test_session(TestSessionOptions::default()).await).session,
        ))
    } else {
        None
    };
    let fakes = Arc::new(Fakes {
        script,
        seen: Mutex::default(),
    });
    let g = maintenance_methods(MaintenanceMethodsDeps {
        maintenance: Arc::clone(&fakes) as _,
        diagnostics: Arc::clone(&fakes) as _,
        sessions: Arc::new(Sessions(session)),
    });
    Group {
        methods: g.methods().to_vec(),
        fakes,
    }
}

fn repo_id() -> String {
    "a".repeat(16)
}

#[test]
fn passes_only_the_task_options_the_client_sent_and_answers_the_report_with_the_op_id() {
    run(|_spawn| async move {
        let g = group(Script::default(), true).await;
        let r = must(
            g.call(
                "maintenance.run",
                json!({ "repoId": repo_id(), "tasks": ["gc", "commit-graph"], "gc": { "prune": "now" }, "commitGraph": {} }),
            )
            .await,
        );
        assert_eq!(
            r,
            json!({ "opId": "corr-1", "report": serde_json::to_value(report()).unwrap() })
        );
        let seen = |i: usize| {
            let o = lock(&g.fakes.seen)[i].clone();
            json!({
                "opId": o.op_id,
                "gc": o.gc,
                "commitGraph": o.commit_graph,
            })
        };
        assert_eq!(
            seen(0),
            json!({ "opId": "corr-1", "gc": { "prune": "now" }, "commitGraph": {} })
        );
        must(
            g.call(
                "maintenance.run",
                json!({ "repoId": repo_id(), "tasks": ["gc"], "gc": { "auto": true }, "commitGraph": { "changedPaths": false } }),
            )
            .await,
        );
        assert_eq!(
            seen(1),
            json!({ "opId": "corr-1", "gc": { "auto": true }, "commitGraph": { "changedPaths": false } })
        );
        must(
            g.call(
                "maintenance.run",
                json!({ "repoId": repo_id(), "tasks": ["gc"] }),
            )
            .await,
        );
        assert_eq!(
            seen(2),
            json!({ "opId": "corr-1", "gc": null, "commitGraph": null })
        );
    });
}

#[test]
fn a_repository_that_is_not_open_is_not_found_an_invalid_id_is_refused() {
    run(|_spawn| async move {
        let g = group(Script::default(), false).await;
        for (name, params) in [
            (
                "maintenance.run",
                json!({ "repoId": repo_id(), "tasks": ["gc"] }),
            ),
            ("maintenance.capabilities", json!({ "repoId": repo_id() })),
        ] {
            let r = g.call(name, params).await;
            assert_eq!(r.unwrap_err().code(), ErrorCode::NotFound, "{name}");
        }
        let bad = group(Script::default(), true)
            .await
            .call(
                "maintenance.capabilities",
                json!({ "repoId": "not a repo id" }),
            )
            .await;
        assert!(bad.is_err());
    });
}

#[test]
fn service_errors_are_answered_as_they_are() {
    run(|_spawn| async move {
        let failure = AppError::new(ErrorCode::OperationInProgress, Message::new("x", "busy"));
        let g = group(
            Script {
                run: Some(failure.clone()),
                capabilities: Some(failure.clone()),
                exported: Some(Err(AppError::cancelled())),
            },
            true,
        )
        .await;
        assert_eq!(
            g.call(
                "maintenance.run",
                json!({ "repoId": repo_id(), "tasks": ["gc"] })
            )
            .await
            .unwrap_err(),
            failure
        );
        assert_eq!(
            g.call("maintenance.capabilities", json!({ "repoId": repo_id() }))
                .await
                .unwrap_err(),
            failure
        );
        let d = g.call("diagnostics.export", json!({})).await;
        assert_eq!(d.unwrap_err().code(), ErrorCode::Cancelled);
    });
}

#[test]
fn diagnostics_the_bundle_as_json_with_its_size_a_bundle_that_cannot_fit_is_refused() {
    run(|_spawn| async move {
        let small = must(
            group(Script::default(), true)
                .await
                .call(
                    "diagnostics.export",
                    json!({ "includeLogs": false, "minLevel": "warn" }),
                )
                .await,
        );
        let text = small["json"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["schema"], 1);
        assert_eq!(small["bytes"], json!(text.len()));
        let huge = group(
            Script {
                exported: Some(Ok(bundle_with(json!({ "blob": "x".repeat(200_000) })))),
                ..Script::default()
            },
            true,
        )
        .await
        .call("diagnostics.export", json!({ "maxBytes": 64 * 1024 }))
        .await;
        assert_eq!(huge.unwrap_err().code(), ErrorCode::InvalidArgument);
    });
}

#[test]
fn diagnostics_export_through_a_core_lists_no_repository_and_no_home_directory() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let r = must(call::<DiagnosticsExport>(&core.client, json!({})).await);
        let parsed: Value = serde_json::from_str(r["json"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["repositories"], json!([]));
        assert!(!r["json"].as_str().unwrap().contains("/home/test"));
        core.dispose().await;
    });
}

// --- features lifecycle --------------------------------------------------------------------------

/// A pool that is never used by these tests.
struct NoPool;

impl ObjectPool for NoPool {
    fn info<'a>(
        &'a self,
        _spec: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectInfo>> {
        Box::pin(std::future::ready(Err(AppError::cancelled())))
    }

    fn read<'a>(
        &'a self,
        _spec: &'a str,
        _read: ObjectReadOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectContent>> {
        Box::pin(std::future::ready(Err(AppError::cancelled())))
    }

    fn dispose(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

fn feature_deps(core: &Core, host: &FakeHost, registry: Arc<CommandRegistry>) -> FeatureDeps {
    let d = &core.deps;
    FeatureDeps {
        installation: d.installation.clone(),
        runner: Arc::clone(&d.runner),
        env: Arc::clone(&host.env) as _,
        fs: Arc::clone(&host.fs) as _,
        spawner: Arc::new(host.spawner.clone()),
        clock: Arc::clone(&d.clock),
        store: Arc::clone(&d.store),
        http: Arc::new(FakeHttpClient::new()),
        limits: core.limits,
        registry: Arc::clone(&d.registry),
        command_registry: registry,
        executor: Arc::clone(&d.commands.executor),
        journal: Arc::clone(&d.commands.journal),
        local: d.commands.services.clone(),
        app_state: Arc::clone(&d.app_state),
        refs: Arc::clone(&d.queries.refs),
        dispose_pools: Arc::new(|_| Box::pin(std::future::ready(()))),
        pool: Arc::new(|_| Arc::new(NoPool) as Arc<dyn ObjectPool>),
        options: FeatureOptions::default(),
        overrides: FeatureOverrides::default(),
        askpass_helper: None,
        askpass_helper_args: Vec::new(),
        spawn: Arc::clone(&d.spawn),
        cancel: CancellationToken::new(),
    }
}

/// Adapted: TS replaced the registry with one whose `register` threw after three handlers; the
/// Rust registry refuses a second handler of one kind, so `remote.add` is taken beforehand.
#[test]
fn a_failure_while_wiring_stops_what_was_built_and_rejects() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let registry = Arc::new(CommandRegistry::new());
        let taken = core.deps.commands.registry.get("remote.add").unwrap();
        registry.register(taken).unwrap().detach();
        let d = feature_deps(&core, &host, registry);
        let cancel = d.cancel.clone();
        let r = create_features(d).await;
        assert!(r.is_err());
        cancel.cancel();
        core.dispose().await;
    });
}

/// The other half of TS `a cleanup that throws is logged and the others still run` (a panicking
/// cleanup) is a unit test of the cleanup runner in `src/features.rs`; here the stack is built
/// on a fresh registry and disposed twice.
#[test]
fn a_cleanup_that_throws_is_logged_and_the_others_still_run() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let d = feature_deps(&core, &host, Arc::new(CommandRegistry::new()));
        let cancel = d.cancel.clone();
        let stack = must(create_features(d).await);
        let names: Vec<&str> = stack
            .groups
            .iter()
            .map(gitaverse_api::MethodGroup::name)
            .collect();
        assert_eq!(
            names,
            [
                "remote",
                "rewrite",
                "hosting",
                "productivity",
                "analysis",
                "architecture"
            ]
        );
        stack.dispose().await;
        stack.dispose().await;
        cancel.cancel();
        core.dispose().await;
    });
}

// --- Rust additions: what the feature types show in `Debug` ----------------------------------------

/// The feature types hold ports and services; their `Debug` output names the options and which
/// seams are set, never the values behind them.
#[test]
fn the_feature_types_debug_output_names_options_and_seams_only() {
    run(|spawn| async move {
        let options = FeatureOptions {
            hosting_providers: Some(gitaverse_host::default_hosting_providers()),
            credential_timeout: Some(std::time::Duration::from_secs(5)),
            build_id: Some("0.0.0+0123456789ab".to_owned()),
            ..FeatureOptions::default()
        };
        let text = format!("{options:?}");
        assert!(text.contains("hosting_providers: Some(6)"), "{text}");
        assert!(text.contains("oauth_clients: false"), "{text}");
        assert!(text.contains("credential_timeout: Some(5s)"), "{text}");
        assert!(
            text.contains("build_id: Some(\"0.0.0+0123456789ab\")"),
            "{text}"
        );
        assert!(
            format!("{:?}", FeatureOptions::default()).contains("build_id: None"),
            "{text}"
        );
        let overrides = FeatureOverrides {
            random: Some(Arc::new(gitaverse_host::OsRandom)),
            ..FeatureOverrides::default()
        };
        let text = format!("{overrides:?}");
        assert!(text.contains("random: true"), "{text}");
        assert!(text.contains("pty: false"), "{text}");

        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let features = &core.deps.features;
        assert!(format!("{features:?}").starts_with("CoreFeatures"));
        assert!(format!("{:?}", features.productivity).starts_with("ProductivityStack"));
        let d = feature_deps(&core, &host, Arc::new(CommandRegistry::new()));
        let text = format!("{d:?}");
        assert!(text.starts_with("FeatureDeps"), "{text}");
        assert!(text.contains("FeatureOptions"), "{text}");
        assert!(text.contains("FeatureOverrides"), "{text}");
        let cancel = d.cancel.clone();
        let stack = must(create_features(d).await);
        assert!(format!("{stack:?}").contains("groups: 6"));
        stack.dispose().await;
        cancel.cancel();
        core.dispose().await;
    });
}

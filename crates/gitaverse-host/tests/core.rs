//! Port of `core.test.ts`: `create_core` over the fake host (fake environment, file system,
//! processes, clock, store and watcher): the wiring, the failures, the options and `dispose`.
//!
//! Adapted cases (see `PARITY.md`): TS spied on `dispose` methods with `vi.spyOn`; Rust checks
//! the observable effects (the step log, the state after dispose) instead. A failing step is a
//! panicking one (Rust steps return nothing to fail with); a throwing sink is a sink whose
//! `write` returns `Err`; a hostile option getter is a group factory that panics.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "test assertions"
)]

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::{AppVersionResult, MethodGroup, NoParams, api_method};
use gitaverse_git_exec::SchedulerKey;
use gitaverse_host::events::Log;
use gitaverse_host::methods::{
    AppDoctor, AppVersion, AppstateGet, AppstateSet, CommandsList, ReposList,
};
use gitaverse_host::test_support::{RecordingSink, must, must_err};
use gitaverse_host::{
    CORE_VERSION, Core, CoreDeps, CoreLimitsInput, CoreSink, DISPOSE_STEPS, LogThreshold,
    create_core,
};
use gitaverse_kernel::{
    AppError, CancellationToken, ErrorCode, LogLevel, LogRecord, LogSink, Message, Priority,
    Release, TimerSource,
};
use gitaverse_ports::Platform;
use gitaverse_testing::FakeEnvOptions;
use serde_json::{Value, json};
use support::fake_host::{FakeHost, answer_version};
use support::{call, lock, run, settle};

api_method! {
    ZzOne = "zz.one" (NoParams) -> AppVersionResult;
    ZzTwo = "zz.two" (NoParams) -> AppVersionResult;
    AaThree = "aa.three" (NoParams) -> AppVersionResult;
    DupVersion = "app.version" (NoParams) -> AppVersionResult;
}

/// A group answering `{ name, version: 'x', protocol: 0 }` (TS `group(name, ...methods)`).
fn group_of(
    name: &'static str,
    add: impl FnOnce(
        gitaverse_api::MethodGroupBuilder,
        &'static str,
    ) -> gitaverse_api::MethodGroupBuilder,
) -> MethodGroup {
    add(MethodGroup::builder(name), name).build()
}

fn answer(
    name: &'static str,
) -> impl Fn(
    gitaverse_api::RequestContext,
    NoParams,
) -> std::future::Ready<gitaverse_kernel::Result<AppVersionResult>>
+ Send
+ Sync
+ 'static {
    move |_ctx, _p| {
        std::future::ready(Ok(AppVersionResult {
            name: name.to_owned(),
            version: "x".to_owned(),
            protocol: 0,
        }))
    }
}

async fn start(host: &FakeHost, spawn: &gitaverse_api::Spawner) -> Core {
    must(create_core(host.options(spawn)).await)
}

fn fields(r: &LogRecord) -> Value {
    serde_json::to_value(&r.fields).unwrap()
}

fn msgs(sink: &RecordingSink) -> Vec<String> {
    sink.records().into_iter().map(|r| r.msg).collect()
}

fn names(core: &Core) -> Vec<String> {
    core.server.method_names()
}

fn contains_all(have: &[String], want: &[&str]) {
    for w in want {
        assert!(have.iter().any(|h| h == w), "missing {w}");
    }
}

// --- createCore wiring ---------------------------------------------------------------------------

#[test]
fn serves_the_read_and_app_state_groups_and_answers_app_version() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        contains_all(
            &names(&core),
            &[
                "app.version",
                "repos.open",
                "graph.open",
                "appstate.get",
                "appstate.set",
            ],
        );
        let v = must(call::<AppVersion>(&core.client, json!({})).await);
        assert_eq!(v["name"], "gitaverse");
        assert_eq!(v["version"], CORE_VERSION);
        core.dispose().await;
    });
}

#[test]
fn serves_the_local_group_commands_undo_journal_signing_over_one_command_pipeline() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        contains_all(
            &names(&core),
            &[
                "commands.run",
                "undo.undo",
                "undo.redo",
                "staging.stageHunks",
                "commit.create",
                "branch.checkout",
                "stash.pop",
                "history.reset",
                "signing.status",
            ],
        );
        let c = &core.deps.commands;
        assert!(c.registry.get("commit").is_some());
        assert!(c.registry.get("signing.configure").is_some());
        // TS compared `Object.keys(services)`; the Rust struct's fields are fixed at compile
        // time, so each facade is named once here.
        let s = &c.services;
        let _ = (
            &s.branch,
            &s.commit,
            &s.history,
            &s.hooks,
            &s.ignore,
            &s.init,
            &s.stash,
            &s.staging,
            &s.submodule,
            &s.tag,
            &s.worktree,
        );
        let listed = must(call::<CommandsList>(&core.client, json!({})).await);
        assert!(!listed.is_null());
        core.dispose().await;
    });
}

#[test]
fn exposes_the_dependencies_the_later_groups_need() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let d = &core.deps;
        assert_eq!(d.installation.executable.to_string_lossy(), "/usr/bin/git");
        assert_eq!(d.installation.version.raw, "2.43.0");
        assert!(std::ptr::addr_eq(
            Arc::as_ptr(&d.clock),
            Arc::as_ptr(&host.clock)
        ));
        assert!(std::ptr::addr_eq(
            Arc::as_ptr(&d.store),
            Arc::as_ptr(&host.store)
        ));
        // TS listed the query services by key: the Rust struct names them.
        let q = &d.queries;
        let _ = (
            &q.blob, &q.details, &q.diff, &q.graph, &q.history, &q.refs, &q.search, &q.status,
        );
        assert!(d.registry.list().is_empty());
        assert_eq!(d.scheduler.stats().running, 0);
        assert_eq!(
            d.governor.stats().cat_file.max,
            core.limits.max_cat_file_processes
        );
        assert!(d.app_state.recents().list().is_empty());
        core.dispose().await;
    });
}

#[test]
fn git_is_probed_once_with_the_preferred_path_when_given() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        host.fs.seed([("/opt/mine/git", "bin")]);
        answer_version(&host.spawner, "/opt/mine/git", "2.50.0");
        let mut o = host.options(&spawn);
        o.git_path = Some("/opt/mine/git".to_owned());
        let core = must(create_core(o).await);
        assert_eq!(
            core.deps.installation.executable.to_string_lossy(),
            "/opt/mine/git"
        );
        let executables: Vec<String> = host
            .spawner
            .calls()
            .iter()
            .map(|c| c.spec.executable.to_string_lossy().into_owned())
            .collect();
        assert_eq!(executables, ["/opt/mine/git"]);
        core.dispose().await;
    });
}

#[test]
fn registers_the_extra_groups_after_the_built_in_ones_in_the_given_order_with_the_deps() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let seen: Arc<Mutex<Vec<Arc<CoreDeps>>>> = Arc::default();
        let order: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let mut o = host.options(&spawn);
        {
            let (seen, order) = (Arc::clone(&seen), Arc::clone(&order));
            o.groups.push(Box::new(move |deps| {
                lock(&seen).push(Arc::clone(deps));
                lock(&order).push("first");
                Ok(group_of("first", |b, n| {
                    b.method::<ZzOne, _, _>(answer(n))
                        .method::<ZzTwo, _, _>(answer(n))
                }))
            }));
        }
        {
            let (seen, order) = (Arc::clone(&seen), Arc::clone(&order));
            o.groups.push(Box::new(move |deps| {
                lock(&seen).push(Arc::clone(deps));
                lock(&order).push("second");
                Ok(group_of("second", |b, n| {
                    b.method::<AaThree, _, _>(answer(n))
                }))
            }));
        }
        let core = must(create_core(o).await);
        assert_eq!(*lock(&order), ["first", "second"]);
        assert_eq!(lock(&seen).len(), 2);
        assert!(lock(&seen).iter().all(|d| Arc::ptr_eq(d, &core.deps)));
        contains_all(
            &names(&core),
            &[
                "zz.one",
                "zz.two",
                "aa.three",
                "app.version",
                "appstate.get",
            ],
        );
        let r = must(call::<ZzOne>(&core.client, json!({})).await);
        assert_eq!(r, json!({ "name": "first", "version": "x", "protocol": 0 }));
        core.dispose().await;
    });
}

#[test]
fn a_group_that_clashes_with_a_built_in_method_makes_create_core_fail_cleanly() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.groups.push(Box::new(|_| {
            Ok(group_of("dup", |b, n| {
                b.method::<DupVersion, _, _>(answer(n))
            }))
        }));
        let e = must_err(create_core(o).await);
        assert_eq!(e.code(), ErrorCode::Internal);
        assert_eq!(e.message().key, "error.host.startup");
        // Nothing leaks: the sinks were flushed on the way out.
        assert_eq!(host.sink.flushes(), 1);
    });
}

#[test]
fn a_group_factory_that_throws_makes_create_core_fail_with_internal() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.groups.push(Box::new(|_| Err(AppError::internal("boom"))));
        let e = must_err(create_core(o).await);
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(
            serde_json::to_string(&e.details())
                .unwrap()
                .contains("boom")
        );
    });
}

#[test]
fn app_doctor_reports_the_host_checks_through_the_api() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let d = must(call::<AppDoctor>(&core.client, json!({})).await);
        assert_eq!(d["version"], CORE_VERSION);
        let ids: Vec<&str> = d["checks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["git", "scheduler", "watcher", "platform", "appData"]);
        let check = |id: &str| {
            d["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(check("watcher")["details"], json!({ "backend": "fs" }));
        assert_eq!(check("git")["details"]["version"], "2.43.0");
        core.dispose().await;
    });
}

#[test]
fn app_state_is_backed_by_the_document_store_under_the_state_directory() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        must(
            call::<AppstateSet>(
                &core.client,
                json!({ "key": "recents", "op": "touch", "path": "/work/my repo" }),
            )
            .await,
        );
        assert!(!host.store.writes().is_empty());
        let got = must(call::<AppstateGet>(&core.client, json!({ "key": "recents" })).await);
        assert_eq!(got["key"], "recents");
        assert_eq!(got["value"][0]["path"], "/work/my repo");
        core.dispose().await;
    });
}

#[test]
fn unusable_stored_documents_do_not_stop_the_core_the_other_keys_work() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        host.store
            .seed_raw("appstate/recents", "{ this is not json", 1);
        let core = start(&host, &spawn).await;
        assert_eq!(host.sink.find("core.appState.loadFailed").len(), 1);
        let tabs = must(call::<AppstateGet>(&core.client, json!({ "key": "tabs" })).await);
        assert_eq!(tabs["key"], "tabs");
        assert_eq!(tabs["value"], json!([]));
        core.dispose().await;
    });
}

#[test]
fn log_records_reach_the_sinks_and_the_ring_buffer_the_level_filters() {
    run(|spawn| async move {
        let host = FakeHost::with_level(
            FakeEnvOptions::default(),
            Some(LogThreshold::At(LogLevel::Info)),
        );
        let core = start(&host, &spawn).await;
        assert!(
            host.sink
                .records()
                .iter()
                .all(|r| r.level != LogLevel::Debug)
        );
        core.in_scope(|| {
            tracing::info!(n = 1, "hello");
            tracing::debug!("hidden");
        });
        let hello = host.sink.find("hello");
        assert_eq!(fields(&hello[0]), json!({ "n": 1 }));
        assert!(host.sink.find("hidden").is_empty());
        assert!(core.recent_logs.snapshot().iter().any(|r| r.msg == "hello"));
        assert_eq!(hello[0].time, Some(host.clock.now()));
        core.dispose().await;
    });
}

#[test]
fn log_records_are_redacted_before_they_reach_the_sinks() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        core.in_scope(|| {
            tracing::warn!(
                url = "https://me:s3cr3t@example.com/x",
                "fetch https://me:s3cr3t@example.com/x"
            );
        });
        assert!(!host.sink.records_json().contains("s3cr3t"));
        core.dispose().await;
    });
}

#[test]
fn warn_level_records_are_republished_as_log_events_to_api_clients() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let got: Arc<Mutex<Vec<Value>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = core.client.on::<Log>(move |e| {
            lock(&into).push(serde_json::to_value(e).unwrap());
        });
        core.in_scope(|| {
            tracing::warn!("careful");
            tracing::info!("quiet");
        });
        settle().await;
        let got = lock(&got).clone();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["level"], "warn");
        assert_eq!(got[0]["msg"], "careful");
        core.dispose().await;
    });
}

// --- createCore failures -------------------------------------------------------------------------

#[test]
fn no_git_git_not_found_nothing_else_started_sinks_flushed() {
    run(|spawn| async move {
        let bare = FakeHost::new(FakeEnvOptions {
            vars: vec![("PATH".to_owned(), Some("/nowhere".to_owned()))],
            ..FakeEnvOptions::default()
        });
        bare.fs.seed([("/usr/bin/git", "")]);
        must(
            gitaverse_ports::FileSystemPort::remove(
                &*bare.fs,
                std::path::Path::new("/usr/bin/git"),
                &gitaverse_ports::RemoveOptions::default(),
                &gitaverse_kernel::CallOptions::default(),
            )
            .await,
        );
        let e = must_err(create_core(bare.options(&spawn)).await);
        assert_eq!(e.code(), ErrorCode::GitNotFound);
        assert_eq!(bare.sink.flushes(), 1);
        assert_eq!(bare.watcher.active(), 0);
    });
}

#[test]
fn a_preferred_git_that_is_too_old_git_version_unsupported() {
    run(|spawn| async move {
        let old = FakeHost::default_host();
        answer_version(&old.spawner, "/old/git", "2.30.0");
        old.fs.seed([("/old/git", "bin")]);
        let mut o = old.options(&spawn);
        o.git_path = Some("/old/git".to_owned());
        let e = must_err(create_core(o).await);
        assert_eq!(e.code(), ErrorCode::GitVersionUnsupported);
    });
}

#[test]
fn an_explicit_git_path_that_does_not_exist_never_falls_back_to_path() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.git_path = Some("/missing/git".to_owned());
        let e = must_err(create_core(o).await);
        assert_eq!(e.code(), ErrorCode::GitNotFound);
        assert!(host.spawner.calls().is_empty());
    });
}

/// TS rows `logLevel`, `limits.maxConcurrentGit` and `appDataDir`. A typed log level cannot be
/// invalid, so the first row sets `GITAVERSE_LOG` instead (its field is the variable's name).
#[test]
fn invalid_option_invalid_argument_before_anything_runs() {
    run(|spawn| async move {
        for (field, case) in [
            ("GITAVERSE_LOG", 0),
            ("limits.maxConcurrentGit", 1),
            ("appDataDir", 2),
        ] {
            let host = if case == 0 {
                FakeHost::with_level(
                    FakeEnvOptions {
                        vars: vec![
                            ("PATH".to_owned(), Some("/usr/bin".to_owned())),
                            ("GITAVERSE_LOG".to_owned(), Some("loud".to_owned())),
                        ],
                        ..FakeEnvOptions::default()
                    },
                    None,
                )
            } else {
                FakeHost::default_host()
            };
            let mut o = host.options(&spawn);
            match case {
                1 => {
                    o.limits = CoreLimitsInput {
                        max_concurrent_git: Some(0),
                        ..CoreLimitsInput::default()
                    };
                }
                2 => o.app_data_dir = Some(std::path::PathBuf::new()),
                _ => {}
            }
            let e = must_err(create_core(o).await);
            assert_eq!(e.code(), ErrorCode::InvalidArgument, "{field}");
            assert_eq!(
                e.details().get("field").and_then(|v| v.as_str()),
                Some(field)
            );
            assert!(host.spawner.calls().is_empty());
        }
    });
}

/// Adapted: TS passed an option object whose getter threw; the Rust counterpart of hostile
/// input is a group factory that panics, which yields an `Err` too.
#[test]
fn never_throws_even_a_hostile_option_object_yields_an_err_or_a_core() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.groups.push(Box::new(|_| panic!("getter exploded")));
        let e = must_err(create_core(o).await);
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(
            serde_json::to_string(&e.details())
                .unwrap()
                .contains("getter exploded")
        );
    });
}

// --- options and defaults ------------------------------------------------------------------------

#[test]
fn limits_defaults_from_the_cpu_count_overrides_merged() {
    run(|spawn| async move {
        let host = FakeHost::new(FakeEnvOptions {
            cpu_count: Some(4),
            ..FakeEnvOptions::default()
        });
        let mut o = host.options(&spawn);
        o.limits.cache_bytes = Some(4096);
        let core = must(create_core(o).await);
        assert_eq!(core.limits.max_concurrent_git, 3);
        assert_eq!(core.limits.cache_bytes, 4096);
        assert_eq!(core.deps.governor.stats().cat_file.max, 4);
        core.dispose().await;
    });
}

fn app_data_path(doctor: &Value) -> Value {
    doctor["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "appData")
        .unwrap()["details"]["path"]
        .clone()
}

#[test]
fn the_app_data_directory_comes_from_the_environment_per_platform() {
    run(|spawn| async move {
        for platform in [Platform::Linux, Platform::Darwin] {
            let host = FakeHost::new(FakeEnvOptions {
                platform: Some(platform),
                ..FakeEnvOptions::default()
            });
            let core = start(&host, &spawn).await;
            let doctor = must(call::<AppDoctor>(&core.client, json!({})).await);
            let expected = gitaverse_ports::EnvPort::app_data_dir(&*host.env)
                .to_string_lossy()
                .into_owned();
            assert_eq!(app_data_path(&doctor), json!(expected), "{platform:?}");
            core.dispose().await;
        }
    });
}

#[test]
fn an_explicit_app_data_dir_is_used_for_the_state() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.app_data_dir = Some("/data/custom dir".into());
        let core = must(create_core(o).await);
        let doctor = must(call::<AppDoctor>(&core.client, json!({})).await);
        assert_eq!(app_data_path(&doctor), json!("/data/custom dir"));
        core.dispose().await;
    });
}

#[test]
fn git_trace_reaches_git_only_with_inherit_git_trace_gnupghome_always_does() {
    run(|spawn| async move {
        let vars = || {
            vec![
                ("PATH".to_owned(), Some("/usr/bin".to_owned())),
                ("GNUPGHOME".to_owned(), Some("/home/u/.gnupg".to_owned())),
                ("GIT_TRACE".to_owned(), Some("/tmp/t.log".to_owned())),
            ]
        };
        let plain_host = FakeHost::new(FakeEnvOptions {
            vars: vars(),
            ..FakeEnvOptions::default()
        });
        let plain = start(&plain_host, &spawn).await;
        let env: Vec<(String, String)> = plain.deps.installation.env.clone().into_iter().collect();
        assert_eq!(
            env,
            [
                ("GNUPGHOME".to_owned(), "/home/u/.gnupg".to_owned()),
                ("PATH".to_owned(), "/usr/bin".to_owned()),
            ]
        );
        let traced_host = FakeHost::new(FakeEnvOptions {
            vars: vars(),
            ..FakeEnvOptions::default()
        });
        let mut o = traced_host.options(&spawn);
        o.inherit_git_trace = true;
        let traced = must(create_core(o).await);
        assert_eq!(
            traced
                .deps
                .installation
                .env
                .get("GIT_TRACE")
                .map(String::as_str),
            Some("/tmp/t.log")
        );
        assert!(traced.deps.installation.env_policy.inherit_trace);
        let first = &traced_host.spawner.calls()[0];
        assert_eq!(
            first.spec.env.get("GIT_TRACE_REDACT").map(String::as_str),
            Some("1")
        );
        plain.dispose().await;
        traced.dispose().await;
    });
}

#[test]
fn the_log_level_defaults_to_gitaverse_log_else_warn() {
    run(|spawn| async move {
        let quiet = FakeHost::with_level(FakeEnvOptions::default(), None);
        let core = start(&quiet, &spawn).await;
        core.in_scope(|| {
            tracing::info!("not shown");
            tracing::warn!("shown");
        });
        assert_eq!(msgs(&quiet.sink), ["shown"]);
        let loud = FakeHost::with_level(
            FakeEnvOptions {
                vars: vec![
                    ("PATH".to_owned(), Some("/usr/bin".to_owned())),
                    ("GITAVERSE_LOG".to_owned(), Some("debug".to_owned())),
                ],
                ..FakeEnvOptions::default()
            },
            None,
        );
        let second = start(&loud, &spawn).await;
        second.in_scope(|| tracing::debug!("now shown"));
        assert_eq!(loud.sink.find("now shown").len(), 1);
        core.dispose().await;
        second.dispose().await;
    });
}

// --- dispose -------------------------------------------------------------------------------------

fn steps(sink: &RecordingSink) -> Vec<String> {
    sink.steps()
}

fn all_steps() -> Vec<String> {
    DISPOSE_STEPS.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn runs_the_steps_in_order_and_flushes_the_sinks_last() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        core.dispose().await;
        assert_eq!(steps(&host.sink), all_steps());
        assert_eq!(
            DISPOSE_STEPS,
            [
                "server",
                "registry",
                "pools",
                "scheduler",
                "services",
                "sinks"
            ]
        );
        let timeline = host.sink.timeline();
        assert_eq!(timeline.last().map(String::as_str), Some("flush"));
        assert_eq!(host.sink.flushes(), 1);
        // The step records of the sinks step itself precede the flush it announces.
        let last_step = timeline
            .iter()
            .rposition(|t| t == "core.dispose.step")
            .unwrap();
        let last_flush = timeline.iter().rposition(|t| t == "flush").unwrap();
        assert!(last_step < last_flush);
    });
}

/// Adapted from the spies of TS: the server step stops the groups (a group's start guard is
/// released) before the registry closes anything and before the services stop (the graph
/// service no longer knows a handle). The real-git test `core_int` checks the registry half
/// with an open repository.
#[test]
fn the_server_stops_before_the_registry_the_registry_before_the_pools() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut o = host.options(&spawn);
        {
            let calls = Arc::clone(&calls);
            o.groups.push(Box::new(move |_| {
                Ok(MethodGroup::builder("probe")
                    .on_start(move |_sink| {
                        Release::new(move || lock(&calls).push("server".to_owned()))
                    })
                    .build())
            }));
        }
        let core = must(create_core(o).await);
        let probe = Arc::clone(&calls);
        let _closed = core.deps.registry.events.on(move |_e| {
            lock(&probe).push("registry".to_owned());
        });
        core.dispose().await;
        assert_eq!(*lock(&calls), ["server"]);
        let steps = steps(&host.sink);
        let at = |s: &str| steps.iter().position(|x| x == s).unwrap();
        assert!(at("server") < at("registry") && at("registry") < at("pools"));
        assert!(at("pools") < at("services"));
    });
}

#[test]
fn is_idempotent_concurrent_and_repeated_calls_share_one_run() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        futures_lite::future::zip(core.dispose(), core.dispose()).await;
        core.dispose().await;
        assert_eq!(steps(&host.sink), all_steps());
        assert_eq!(host.sink.flushes(), 1);
    });
}

#[test]
fn after_dispose_the_client_answers_an_error_instead_of_hanging_or_throwing() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        core.dispose().await;
        let r = call::<AppVersion>(&core.client, json!({})).await;
        assert!(r.is_err());
    });
}

/// Adapted: a Rust step has no error to return, so the failure is a panic (here: a group whose
/// start guard panics when the server step releases it).
#[test]
fn a_failing_step_is_logged_and_the_later_steps_still_run() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.groups.push(Box::new(|_| {
            Ok(MethodGroup::builder("broken")
                .on_start(|_sink| Release::new(|| panic!("server broke")))
                .build())
        }));
        let core = must(create_core(o).await);
        core.dispose().await;
        let failed = host.sink.find("core.dispose.stepFailed");
        assert_eq!(failed.len(), 1);
        assert_eq!(fields(&failed[0])["step"], "server");
        assert_eq!(steps(&host.sink), all_steps());
        assert_eq!(host.sink.flushes(), 1);
    });
}

#[test]
fn a_sink_whose_flush_fails_does_not_make_dispose_reject() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        host.sink.set_fail_flush(true);
        let core = start(&host, &spawn).await;
        core.dispose().await;
        assert_eq!(host.sink.find("core.sink.flushFailed").len(), 1);
    });
}

#[test]
fn every_sink_is_flushed_also_when_the_first_one_fails() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let second = Arc::new(RecordingSink::new());
        host.sink.set_fail_flush(true);
        let mut o = host.options(&spawn);
        o.sinks = Some(vec![
            Arc::clone(&host.sink) as Arc<dyn CoreSink>,
            Arc::clone(&second) as Arc<dyn CoreSink>,
        ]);
        let core = must(create_core(o).await);
        core.dispose().await;
        assert_eq!(second.flushes(), 1);
    });
}

/// A sink that fails once armed (TS: a sink whose `write` throws).
struct HostileSink(AtomicBool);

impl LogSink for HostileSink {
    fn write(&self, _record: &LogRecord) -> gitaverse_kernel::Result<()> {
        if self.0.load(Ordering::SeqCst) {
            Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.sink", "sink exploded"),
            ))
        } else {
            Ok(())
        }
    }
}

impl CoreSink for HostileSink {}

#[test]
fn a_sink_that_throws_while_the_shutdown_logs_does_not_stop_it() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let hostile = Arc::new(HostileSink(AtomicBool::new(false)));
        let mut o = host.options(&spawn);
        o.sinks = Some(vec![
            Arc::clone(&hostile) as Arc<dyn CoreSink>,
            Arc::clone(&host.sink) as Arc<dyn CoreSink>,
        ]);
        let core = must(create_core(o).await);
        hostile.0.store(true, Ordering::SeqCst);
        core.dispose().await;
        assert_eq!(steps(&host.sink), all_steps());
    });
}

async fn acquire(core: &Core) -> Release {
    must(
        core.deps
            .scheduler
            .acquire(
                SchedulerKey {
                    repo_id: None,
                    priority: Priority::Visible,
                },
                &CancellationToken::new(),
            )
            .await,
    )
}

#[test]
fn waits_for_the_scheduler_to_drain_polling_the_clock() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = Arc::new(start(&host, &spawn).await);
        let slot = acquire(&core).await;
        let done = Arc::new(AtomicBool::new(false));
        {
            let (core, done) = (Arc::clone(&core), Arc::clone(&done));
            spawn(Box::pin(async move {
                core.dispose().await;
                done.store(true, Ordering::SeqCst);
            }));
        }
        settle().await;
        host.clock.advance(Duration::from_millis(50));
        settle().await;
        assert!(!done.load(Ordering::SeqCst));
        assert!(!steps(&host.sink).iter().any(|s| s == "services"));
        slot.release();
        host.clock.advance(Duration::from_millis(10));
        support::eventually_within(5_000, || done.load(Ordering::SeqCst)).await;
        assert_eq!(steps(&host.sink), all_steps());
        assert!(
            host.sink
                .find("core.dispose.schedulerNotDrained")
                .is_empty()
        );
    });
}

#[test]
fn gives_up_draining_after_the_grace_period_and_says_so() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.limits.shutdown_grace = Some(Duration::from_millis(100));
        let core = Arc::new(must(create_core(o).await));
        let _slot = acquire(&core).await;
        let done = Arc::new(AtomicBool::new(false));
        {
            let (core, done) = (Arc::clone(&core), Arc::clone(&done));
            spawn(Box::pin(async move {
                core.dispose().await;
                done.store(true, Ordering::SeqCst);
            }));
        }
        settle().await;
        host.clock.advance(Duration::from_millis(100));
        settle().await;
        host.clock.advance(Duration::from_millis(20));
        support::eventually_within(5_000, || done.load(Ordering::SeqCst)).await;
        let warn = host.sink.find("core.dispose.schedulerNotDrained");
        assert_eq!(warn.len(), 1);
        assert_eq!(fields(&warn[0])["running"], 1);
        assert_eq!(steps(&host.sink), all_steps());
    });
}

#[test]
fn with_a_zero_grace_period_it_does_not_wait_at_all() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let mut o = host.options(&spawn);
        o.limits.shutdown_grace = Some(Duration::ZERO);
        let core = must(create_core(o).await);
        let _slot = acquire(&core).await;
        core.dispose().await;
        assert_eq!(host.sink.find("core.dispose.schedulerNotDrained").len(), 1);
    });
}

/// Adapted from spies: after dispose the app-state service is disposed (its `Debug` says so),
/// the background loops (the graph service's handle replacements among them) are cancelled
/// and the graph service holds no handle or session. The fake host cannot open a repository,
/// so the graph half with a live handle is
/// `core_int.rs::dispose_stops_the_graph_service_and_closes_its_handles` (real git).
#[test]
fn stops_the_app_state_watcher_and_the_graph_service() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let graph = Arc::clone(&core.deps.queries.graph);
        assert!(format!("{:?}", core.deps.app_state).contains("disposed: false"));
        core.dispose().await;
        assert!(format!("{:?}", core.deps.app_state).contains("disposed: true"));
        assert!(core.deps.cancel.is_cancelled());
        let shown = format!("{graph:?}");
        assert!(
            shown.contains("handles: 0") && shown.contains("sessions: 0"),
            "{shown}"
        );
    });
}

#[test]
fn an_error_value_from_a_closed_core_carries_no_raw_throw() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        core.dispose().await;
        let r = call::<ReposList>(&core.client, json!({})).await;
        let e = r.unwrap_err();
        assert!(!e.code.as_str().is_empty());
    });
}

/// Rust addition: a core dropped without `dispose` stops its background loops (the root
/// cancellation token is cancelled), so the executor does not keep driving them.
#[test]
fn a_core_dropped_without_dispose_stops_its_background_loops() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let core = start(&host, &spawn).await;
        let deps = Arc::clone(&core.deps);
        assert!(!deps.cancel.is_cancelled());
        drop(core);
        assert!(deps.cancel.is_cancelled());
    });
}

/// Rust addition: a JSON-lines file sink given to the core is a `CoreSink` whose `flush` writes
/// the buffered records out; `dispose` flushes it last, so the file holds the record.
#[test]
fn a_json_lines_file_sink_is_flushed_on_dispose() {
    run(|spawn| async move {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("logs").join("core.jsonl");
        let json_sink = Arc::new(gitaverse_adapter_os::JsonLinesSink::new(
            gitaverse_adapter_os::JsonLinesSinkOptions {
                file: Some(file.clone()),
                level: Some(LogLevel::Info),
            },
        ));
        let host = FakeHost::with_level(
            FakeEnvOptions::default(),
            Some(LogThreshold::At(LogLevel::Info)),
        );
        let mut options = host.options(&spawn);
        options
            .sinks
            .get_or_insert_with(Vec::new)
            .push(Arc::clone(&json_sink) as Arc<dyn CoreSink>);
        let core = must(create_core(options).await);
        core.in_scope(|| tracing::info!(n = 7, "written to the file"));
        core.dispose().await;
        let text = std::fs::read_to_string(&file).unwrap();
        let line = text
            .lines()
            .find(|l| l.contains("written to the file"))
            .unwrap();
        let record: Value = serde_json::from_str(line).unwrap();
        assert_eq!(record["n"], json!(7));
        assert_eq!(record["level"], json!(30));
        // Flushing again through the trait is harmless.
        assert!(CoreSink::flush(&*json_sink).await.is_ok());
    });
}

/// Rust addition: the core's option and dependency types hold ports and services; their `Debug`
/// output names the options and which seams are set, never the values behind them.
#[test]
fn the_core_types_debug_output_names_options_and_seams_only() {
    run(|spawn| async move {
        let host = FakeHost::default_host();
        let options = host.options(&spawn);
        let text = format!("{options:?}");
        assert!(text.starts_with("CoreOptions"), "{text}");
        assert!(text.contains("sinks: Some(1)"), "{text}");
        assert!(text.contains("CorePortOverrides"), "{text}");
        assert!(text.contains("FeatureOptions"), "{text}");
        let core = start(&host, &spawn).await;
        let text = format!("{core:?}");
        assert!(text.starts_with("Core {"), "{text}");
        assert!(text.contains("limits"), "{text}");
        assert!(format!("{:?}", core.deps).starts_with("CoreDeps"));
        assert!(format!("{:?}", core.deps.queries).starts_with("QueryServices"));
        assert!(format!("{:?}", core.deps.commands).starts_with("CoreCommands"));
        core.dispose().await;
    });
}

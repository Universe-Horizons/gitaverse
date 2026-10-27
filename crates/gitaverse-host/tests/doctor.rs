//! Port of `doctor.test.ts`: the host checks of `app.doctor` (git, scheduler, watcher, platform
//! and app data) over fake ports.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use std::path::PathBuf;
use std::sync::Arc;

use futures_lite::future::block_on;
use gitaverse_api::DoctorCheck;
use gitaverse_git_exec::{EnvPolicy, GitInstallation, capabilities_for, parse_git_version};
use gitaverse_host::test_support::must;
use gitaverse_host::{DoctorInputs, default_core_limits, doctor_checks};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message};
use gitaverse_ports::{Platform, WatcherBackend};
use gitaverse_testing::fs::FileSystemOp;
use gitaverse_testing::{FakeEnv, FakeEnvOptions, FakeFileWatcher, InMemoryFileSystem};
use serde_json::{Value, json};

const APP_DATA: &str = "/home/test/.config/gitaverse";

fn installation(raw: &str, executable: &str) -> GitInstallation {
    let version = parse_git_version(&format!("git version {raw}")).unwrap();
    GitInstallation {
        executable: executable.into(),
        capabilities: capabilities_for(&version, executable, Platform::Linux),
        version,
        env: std::collections::BTreeMap::new(),
        platform: Platform::Linux,
        env_policy: EnvPolicy::default(),
    }
}

fn env(platform: Platform, cpus: usize) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        cpu_count: Some(cpus),
        ..FakeEnvOptions::default()
    })
}

fn inputs() -> DoctorInputs {
    let e = env(Platform::Linux, 8);
    DoctorInputs {
        installation: installation("2.43.0", "/usr/bin/git"),
        limits: default_core_limits(&e),
        watcher: Arc::new(FakeFileWatcher::with_backend(WatcherBackend::Parcel)),
        env: Arc::new(e),
        fs: Arc::new(InMemoryFileSystem::new()),
        app_data_dir: PathBuf::from(APP_DATA),
    }
}

fn checks(d: &DoctorInputs) -> Vec<DoctorCheck> {
    must(block_on(doctor_checks(d, &CallOptions::default())))
}

fn find<'a>(checks: &'a [DoctorCheck], id: &str) -> &'a DoctorCheck {
    checks.iter().find(|c| c.id == id).unwrap()
}

fn details(c: &DoctorCheck) -> Value {
    Value::Object(c.details.clone().unwrap_or_default())
}

fn params(c: &DoctorCheck) -> Value {
    serde_json::to_value(c.message.params.clone().unwrap_or_default()).unwrap()
}

#[test]
fn reports_git_scheduler_watcher_platform_and_app_data_in_that_order() {
    let c = checks(&inputs());
    let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["git", "scheduler", "watcher", "platform", "appData"]);
    assert!(c.iter().all(|c| c.ok));
}

#[test]
fn git_path_version_and_capabilities() {
    let mut d = inputs();
    d.installation = installation("2.45.2", "/opt/g/git");
    let c = checks(&d);
    let git = find(&c, "git");
    assert_eq!(
        params(git),
        json!({ "version": "2.45.2", "executable": "/opt/g/git" })
    );
    let det = details(git);
    assert_eq!(det["executable"], "/opt/g/git");
    assert_eq!(det["version"], "2.45.2");
    assert_eq!(det["capabilities"]["aheadBehindFormat"], true);
    assert_eq!(det["capabilities"]["reftable"], true);
}

#[test]
fn scheduler_defaults_come_from_the_limits() {
    let mut d = inputs();
    d.limits.max_concurrent_git = 5;
    d.limits.reserved_interactive = 2;
    let c = checks(&d);
    let s = find(&c, "scheduler");
    assert_eq!(details(s)["maxConcurrent"], 5);
    assert_eq!(details(s)["reservedInteractive"], 2);
    assert_eq!(params(s), json!({ "maxConcurrent": 5, "reserved": 2 }));
}

#[test]
fn watcher_the_backend_and_a_failing_check_for_none() {
    for (backend, name) in [
        (WatcherBackend::Parcel, "parcel"),
        (WatcherBackend::Fs, "fs"),
    ] {
        let mut d = inputs();
        d.watcher = Arc::new(FakeFileWatcher::with_backend(backend));
        let c = checks(&d);
        let w = find(&c, "watcher");
        assert!(w.ok);
        assert_eq!(details(w), json!({ "backend": name }));
    }
    let mut d = inputs();
    d.watcher = Arc::new(FakeFileWatcher::with_backend(WatcherBackend::None));
    assert!(!find(&checks(&d), "watcher").ok);
}

#[test]
fn platform_and_cpu_count() {
    let mut d = inputs();
    d.env = Arc::new(env(Platform::Win32, 12));
    let c = checks(&d);
    assert_eq!(
        details(find(&c, "platform")),
        json!({ "platform": "win32", "cpuCount": 12 })
    );
}

#[test]
fn app_data_missing_is_fine_created_on_first_use_a_directory_exists_a_file_is_a_failure() {
    let fs = Arc::new(InMemoryFileSystem::new());
    let mut d = inputs();
    d.fs = Arc::clone(&fs) as _;
    let c = checks(&d);
    let missing = find(&c, "appData");
    assert!(missing.ok);
    assert_eq!(details(missing)["exists"], false);
    assert!(
        params(missing)["state"]
            .as_str()
            .unwrap()
            .contains("created on first use")
    );
    fs.seed_dir(APP_DATA);
    let c = checks(&d);
    let dir = find(&c, "appData");
    assert!(dir.ok);
    assert_eq!(details(dir)["exists"], true);
    assert_eq!(params(dir)["state"], "");
    let file = Arc::new(InMemoryFileSystem::new());
    file.seed([(APP_DATA, "not a dir")]);
    d.fs = file;
    assert!(!find(&checks(&d), "appData").ok);
}

#[test]
fn a_stat_error_is_a_failing_check_not_an_err() {
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.fail_next(
        FileSystemOp::Stat,
        AppError::new(ErrorCode::Io, Message::new("k", "denied")),
    );
    let mut d = inputs();
    d.fs = fs;
    let c = checks(&d);
    let a = find(&c, "appData");
    assert!(!a.ok);
    assert_eq!(details(a)["exists"], false);
}

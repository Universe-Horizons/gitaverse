//! Host checks reported by `app.doctor` and the `doctor` command: the git installation and its
//! capabilities, the scheduler defaults, the watcher backend, the platform and the app data
//! directory (port of `doctor.ts`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_api::{DoctorCheck, MessageDto};
use gitaverse_git_exec::GitInstallation;
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{
    EnvPort, FileKind, FileSystemPort, FileWatcherPort, Platform, WatcherBackend,
};
use serde_json::{Map, Value, json};

use crate::config::CoreLimits;

/// What the checks read (TS `DoctorInputs`).
#[derive(Clone)]
pub struct DoctorInputs {
    /// The located git.
    pub installation: GitInstallation,
    /// The effective limits.
    pub limits: CoreLimits,
    /// The file watcher (its backend is reported).
    pub watcher: Arc<dyn FileWatcherPort>,
    /// Platform and CPU count.
    pub env: Arc<dyn EnvPort>,
    /// Stats the app data directory.
    pub fs: Arc<dyn FileSystemPort>,
    /// The per-user data directory.
    pub app_data_dir: PathBuf,
}

impl std::fmt::Debug for DoctorInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoctorInputs")
            .field("executable", &self.installation.executable)
            .field("limits", &self.limits)
            .field("app_data_dir", &self.app_data_dir)
            .finish_non_exhaustive()
    }
}

/// The TS name of a platform (`linux`, `darwin`, `win32`).
pub(crate) const fn platform_name(p: Platform) -> &'static str {
    match p {
        Platform::Linux => "linux",
        Platform::Darwin => "darwin",
        Platform::Win32 => "win32",
    }
}

/// The TS name of a watcher backend.
const fn backend_name(b: WatcherBackend) -> &'static str {
    match b {
        WatcherBackend::Parcel => "parcel",
        WatcherBackend::Fs => "fs",
        WatcherBackend::Polling => "polling",
        WatcherBackend::None => "none",
    }
}

fn message(key: &str, fallback: &str, params: Value) -> MessageDto {
    let params: BTreeMap<String, Value> = match params {
        Value::Object(map) => map.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    MessageDto {
        key: key.to_owned(),
        fallback: fallback.to_owned(),
        params: Some(params),
    }
}

fn object(v: Value) -> Option<Map<String, Value>> {
    match v {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Runs the host checks (TS `doctorChecks`): `git`, `scheduler`, `watcher`, `platform` and
/// `appData`, in that order. A failing check is reported (`ok: false`), never an `Err`.
///
/// # Errors
///
/// None today: the signature keeps the TS `AsyncResult` so a check may fail the call later.
pub async fn doctor_checks(d: &DoctorInputs, o: &CallOptions) -> Result<Vec<DoctorCheck>> {
    let caps = &d.installation.capabilities;
    let executable = d.installation.executable.to_string_lossy().into_owned();
    let version = d.installation.version.raw.clone();
    let backend = backend_name(d.watcher.backend());
    let platform = platform_name(d.env.platform());
    let cpus = d.env.cpu_count();
    let mut checks = vec![
        DoctorCheck {
            id: "git".to_owned(),
            ok: true,
            message: message(
                "doctor.git",
                "git {version} at {executable}",
                json!({ "version": version, "executable": executable }),
            ),
            details: object(json!({
                "executable": executable,
                "version": version,
                "capabilities": {
                    "aheadBehindFormat": caps.ahead_behind_format,
                    "reftable": caps.reftable,
                    "fsmonitorBuiltin": caps.fsmonitor_builtin,
                    "sparseCone": caps.sparse_cone,
                },
            })),
        },
        DoctorCheck {
            id: "scheduler".to_owned(),
            ok: true,
            message: message(
                "doctor.scheduler",
                "up to {maxConcurrent} git processes at once ({reserved} reserved for interactive work)",
                json!({
                    "maxConcurrent": d.limits.max_concurrent_git,
                    "reserved": d.limits.reserved_interactive,
                }),
            ),
            details: object(json!({
                "maxConcurrent": d.limits.max_concurrent_git,
                "reservedInteractive": d.limits.reserved_interactive,
                "perRepoMax": d.limits.per_repo_max,
                "maxCatFileProcesses": d.limits.max_cat_file_processes,
                "cacheBytes": d.limits.cache_bytes,
            })),
        },
        DoctorCheck {
            id: "watcher".to_owned(),
            ok: backend != "none",
            message: message(
                "doctor.watcher",
                "file watcher backend: {backend}",
                json!({ "backend": backend }),
            ),
            details: object(json!({ "backend": backend })),
        },
        DoctorCheck {
            id: "platform".to_owned(),
            ok: true,
            message: message(
                "doctor.platform",
                "{platform}, {cpus} CPUs",
                json!({ "platform": platform, "cpus": cpus }),
            ),
            details: object(json!({ "platform": platform, "cpuCount": cpus })),
        },
    ];
    let stat = d.fs.stat(&d.app_data_dir, o).await;
    let exists = matches!(&stat, Ok(Some(_)));
    // A missing directory is created on first write; only an unreadable path is a problem.
    let ok = match &stat {
        Ok(None) => true,
        Ok(Some(s)) => s.kind == FileKind::Directory,
        Err(_) => false,
    };
    let path = d.app_data_dir.to_string_lossy().into_owned();
    checks.push(DoctorCheck {
        id: "appData".to_owned(),
        ok,
        message: message(
            "doctor.appData",
            "app data directory {path}{state}",
            json!({
                "path": path,
                "state": if exists { "" } else { " (created on first use)" },
            }),
        ),
        details: object(json!({ "path": path, "exists": exists })),
    });
    Ok(checks)
}

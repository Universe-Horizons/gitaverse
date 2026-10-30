//! `EnvPort` backed by the process environment (port of `env/node-env.ts`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{EnvPort, PathSeparator, Platform};

/// The process facts [`OsEnv`] reads (TS `ProcessShim`); tests pass a snapshot to resolve paths
/// for any platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessFacts {
    /// `std::env::consts::OS` style name (`linux`, `windows`/`win32`, `macos`/`darwin`, ...).
    pub platform: String,
    /// Environment variables (`None` values are dropped, like Node's `undefined`).
    pub env: Vec<(String, Option<String>)>,
    /// The user's home directory.
    pub home_dir: String,
    /// The temporary directory.
    pub tmp_dir: String,
    /// Logical CPUs available (0 counts as 1).
    pub cpu_count: usize,
}

/// Set by the desktop binary when it ran itself again with a narrowed GPU driver set (`1`) or,
/// after that failed, with the inherited environment (`fallback`); see
/// `gitaverse_desktop::gpu_env`.
pub const RELAUNCH_ENV: &str = "GITAVERSE_REEXEC";
/// The variables the narrowed relaunch (`RELAUNCH_ENV=1`) added. It adds them only when the
/// user set none of them, so dropping them restores the user's environment.
pub const RELAUNCH_ADDED_ENV: [&str; 2] =
    ["VK_LOADER_DRIVERS_SELECT", "__EGL_VENDOR_LIBRARY_FILENAMES"];
/// glibc's cap on its malloc arenas, which the narrowed relaunch also sets when the user set
/// neither it nor `GLIBC_TUNABLES` (`gitaverse_desktop::gpu_env`).
pub const MALLOC_ARENA_ENV: &str = "MALLOC_ARENA_MAX";
/// `1` when the relaunch added [`MALLOC_ARENA_ENV`] (a user's own value is kept for children).
pub const RELAUNCH_MALLOC_ENV: &str = "GITAVERSE_REEXEC_MALLOC";

/// The variables of the desktop's relaunch that child processes must not inherit, given the
/// process's environment `get`: the markers, the narrowed driver set, and the malloc arena cap
/// when the relaunch added it.
pub fn relaunch_only_env(get: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    let mut out = vec![RELAUNCH_ENV, RELAUNCH_MALLOC_ENV];
    if get(RELAUNCH_ENV).as_deref() == Some("1") {
        out.extend(RELAUNCH_ADDED_ENV);
    }
    if get(RELAUNCH_MALLOC_ENV).as_deref() == Some("1") {
        out.push(MALLOC_ARENA_ENV);
    }
    out
}

/// `env` without the relaunch's own variables ([`relaunch_only_env`]): child processes (git,
/// editors, the terminal) get the user's driver set and allocator settings, not the window's.
pub fn without_relaunch_env(env: Vec<(String, Option<String>)>) -> Vec<(String, Option<String>)> {
    let drop = relaunch_only_env(|key| {
        env.iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.clone())
    });
    env.into_iter()
        .filter(|(k, _)| !drop.contains(&k.as_str()))
        .collect()
}

impl ProcessFacts {
    /// The facts of the running process. Variables that are not valid Unicode are left out, and
    /// so are the desktop's relaunch variables ([`without_relaunch_env`]).
    pub fn live() -> Self {
        let env = without_relaunch_env(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, Some(v.into_string().ok()?))))
                .collect(),
        );
        Self {
            platform: std::env::consts::OS.to_owned(),
            env,
            home_dir: std::env::home_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            tmp_dir: std::env::temp_dir().to_string_lossy().into_owned(),
            cpu_count: std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        }
    }
}

/// Maps an OS name to a supported [`Platform`]; other POSIX systems behave like Linux.
pub fn to_platform(name: &str) -> Platform {
    match name {
        "win32" | "windows" => Platform::Win32,
        "darwin" | "macos" => Platform::Darwin,
        _ => Platform::Linux,
    }
}

/// The platform this binary runs on.
pub fn host_platform() -> Platform {
    to_platform(std::env::consts::OS)
}

fn is_valid_app_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn non_empty(s: Option<&String>) -> Option<&str> {
    s.map(String::as_str).filter(|s| !s.is_empty())
}

fn win32_is_absolute(p: &str) -> bool {
    let bytes = p.as_bytes();
    match bytes {
        [b'\\' | b'/', ..] => true,
        [drive, b':', b'\\' | b'/', ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

/// `path.win32.join` for the simple cases used here (no normalisation of `..`).
fn win32_join(base: &str, parts: &[&str]) -> String {
    let mut out = base.trim_end_matches(['\\', '/']).to_owned();
    for part in parts {
        out.push('\\');
        out.push_str(part);
    }
    out
}

fn posix_join(base: &str, parts: &[&str]) -> String {
    let mut out = base.trim_end_matches('/').to_owned();
    for part in parts {
        out.push('/');
        out.push_str(part);
    }
    out
}

/// Host environment. `app_data_dir` is per user and per application:
///
/// - Linux and other POSIX: `$XDG_CONFIG_HOME/<app>` (when absolute) or `~/.config/<app>`;
/// - Windows: `%APPDATA%\<app>` or `~\AppData\Roaming\<app>`;
/// - macOS: `~/Library/Application Support/<app>`.
///
/// Values are read once at construction: the environment is a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsEnv {
    platform: Platform,
    cpu_count: usize,
    home_dir: PathBuf,
    app_data_dir: PathBuf,
    tmp_dir: PathBuf,
    inherited: BTreeMap<String, String>,
    by_upper_name: HashMap<String, String>,
}

impl OsEnv {
    /// The environment of the running process for application `app_name` (`gitaverse`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when `app_name` is not a single safe segment (letters, digits, `.`,
    /// `_` and `-`, starting with a letter or digit).
    pub fn new(app_name: &str) -> Result<Self> {
        Self::from_facts(app_name, ProcessFacts::live())
    }

    /// The environment described by `facts` (tests resolve paths for any platform).
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn from_facts(app_name: &str, facts: ProcessFacts) -> Result<Self> {
        if !is_valid_app_name(app_name) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new("error.env.appName", "Invalid application name \"{name}\".")
                    .with_param("name", app_name),
            ));
        }
        let platform = to_platform(&facts.platform);
        let mut inherited = BTreeMap::new();
        let mut by_upper_name = HashMap::new();
        for (name, value) in facts.env {
            let Some(value) = value else {
                continue;
            };
            by_upper_name
                .entry(name.to_uppercase())
                .or_insert_with(|| value.clone());
            inherited.insert(name, value);
        }
        let mut env = Self {
            platform,
            cpu_count: facts.cpu_count.max(1),
            home_dir: PathBuf::from(&facts.home_dir),
            app_data_dir: PathBuf::new(),
            tmp_dir: PathBuf::from(&facts.tmp_dir),
            inherited,
            by_upper_name,
        };
        env.app_data_dir = PathBuf::from(env.resolve_app_data(app_name, &facts.home_dir));
        Ok(env)
    }

    fn resolve_app_data(&self, app_name: &str, home: &str) -> String {
        match self.platform {
            Platform::Win32 => {
                let app_data = self.get("APPDATA");
                let base = match non_empty(app_data.as_ref()) {
                    Some(dir) if win32_is_absolute(dir) => dir.to_owned(),
                    _ => win32_join(home, &["AppData", "Roaming"]),
                };
                win32_join(&base, &[app_name])
            }
            Platform::Darwin => posix_join(home, &["Library", "Application Support", app_name]),
            Platform::Linux => {
                // XDG Base Directory spec: relative values are invalid and must be ignored.
                let xdg = self.get("XDG_CONFIG_HOME");
                let base = match non_empty(xdg.as_ref()) {
                    Some(dir) if dir.starts_with('/') => dir.to_owned(),
                    _ => posix_join(home, &[".config"]),
                };
                posix_join(&base, &[app_name])
            }
        }
    }
}

impl EnvPort for OsEnv {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn cpu_count(&self) -> usize {
        self.cpu_count
    }

    /// One environment variable; the lookup ignores case on Windows.
    fn get(&self, name: &str) -> Option<String> {
        if self.platform == Platform::Win32 {
            return self.by_upper_name.get(&name.to_uppercase()).cloned();
        }
        self.inherited.get(name).cloned()
    }

    fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    fn app_data_dir(&self) -> &Path {
        &self.app_data_dir
    }

    fn tmp_dir(&self) -> &Path {
        &self.tmp_dir
    }

    fn path_separator(&self) -> PathSeparator {
        self.platform.path_separator()
    }

    fn inherited(&self) -> &BTreeMap<String, String> {
        &self.inherited
    }
}

#[cfg(test)]
#[path = "env_tests.rs"]
mod tests;

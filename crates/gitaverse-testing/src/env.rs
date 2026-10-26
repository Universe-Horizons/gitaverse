//! Configurable [`EnvPort`] (port of `env/fake-env.ts`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gitaverse_ports::{EnvPort, PathSeparator, Platform};

/// Options of [`FakeEnv::with_options`]; every field has a platform-appropriate default.
#[derive(Debug, Clone, Default)]
pub struct FakeEnvOptions {
    /// The platform (default Linux).
    pub platform: Option<Platform>,
    /// Logical CPUs (default 4, at least 1).
    pub cpu_count: Option<usize>,
    /// Environment variables (also `inherited`); `None` values are dropped.
    pub vars: Vec<(String, Option<String>)>,
    /// Home directory.
    pub home_dir: Option<PathBuf>,
    /// Application data directory.
    pub app_data_dir: Option<PathBuf>,
    /// Temporary directory.
    pub tmp_dir: Option<PathBuf>,
}

struct Defaults {
    home: &'static str,
    app_data: &'static str,
    tmp: &'static str,
}

fn defaults(platform: Platform) -> Defaults {
    match platform {
        Platform::Linux => Defaults {
            home: "/home/test",
            app_data: "/home/test/.config/gitaverse",
            tmp: "/tmp",
        },
        Platform::Darwin => Defaults {
            home: "/Users/test",
            app_data: "/Users/test/Library/Application Support/gitaverse",
            tmp: "/private/tmp",
        },
        Platform::Win32 => Defaults {
            home: "C:\\Users\\test",
            app_data: "C:\\Users\\test\\AppData\\Roaming\\gitaverse",
            tmp: "C:\\Users\\test\\AppData\\Local\\Temp",
        },
    }
}

/// A fixed environment. Variable lookup is case-insensitive on `win32` (an exact match first,
/// then the first case-insensitive match in key order), exact elsewhere. [`set`](Self::set)
/// changes both `get` and `inherited`.
#[derive(Debug, Clone)]
pub struct FakeEnv {
    platform: Platform,
    cpu_count: usize,
    home_dir: PathBuf,
    app_data_dir: PathBuf,
    tmp_dir: PathBuf,
    vars: BTreeMap<String, String>,
}

impl Default for FakeEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeEnv {
    /// A Linux environment with the defaults and no variables.
    pub fn new() -> Self {
        Self::with_options(FakeEnvOptions::default())
    }

    /// A default environment of `platform`.
    pub fn for_platform(platform: Platform) -> Self {
        Self::with_options(FakeEnvOptions {
            platform: Some(platform),
            ..FakeEnvOptions::default()
        })
    }

    /// An environment from `options`.
    pub fn with_options(options: FakeEnvOptions) -> Self {
        let platform = options.platform.unwrap_or(Platform::Linux);
        let d = defaults(platform);
        let vars = options
            .vars
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect();
        Self {
            platform,
            cpu_count: options.cpu_count.unwrap_or(4).max(1),
            home_dir: options.home_dir.unwrap_or_else(|| PathBuf::from(d.home)),
            app_data_dir: options
                .app_data_dir
                .unwrap_or_else(|| PathBuf::from(d.app_data)),
            tmp_dir: options.tmp_dir.unwrap_or_else(|| PathBuf::from(d.tmp)),
            vars,
        }
    }

    /// Sets (or with `None`, removes) a variable. On `win32` every case variant of `name` is
    /// replaced.
    pub fn set(&mut self, name: &str, value: Option<&str>) {
        if self.platform == Platform::Win32 {
            let lower = name.to_lowercase();
            self.vars.retain(|k, _| k.to_lowercase() != lower);
        }
        match value {
            Some(v) => {
                self.vars.insert(name.to_owned(), v.to_owned());
            }
            None => {
                self.vars.remove(name);
            }
        }
    }
}

impl EnvPort for FakeEnv {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn cpu_count(&self) -> usize {
        self.cpu_count
    }

    fn get(&self, name: &str) -> Option<String> {
        if let Some(v) = self.vars.get(name) {
            return Some(v.clone());
        }
        if self.platform != Platform::Win32 {
            return None;
        }
        let lower = name.to_lowercase();
        self.vars
            .iter()
            .find(|(k, _)| k.to_lowercase() == lower)
            .map(|(_, v)| v.clone())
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
        &self.vars
    }
}

#[cfg(test)]
mod tests {
    //! Port of `env/fake-env.test.ts`.

    use super::*;

    fn vars(pairs: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
            .collect()
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn has_linux_defaults() {
        let e = FakeEnv::new();
        assert_eq!(e.platform(), Platform::Linux);
        assert_eq!(e.path_separator(), PathSeparator::Colon);
        assert_eq!(e.cpu_count(), 4);
        assert_eq!(e.home_dir(), Path::new("/home/test"));
        assert_eq!(e.app_data_dir(), Path::new("/home/test/.config/gitaverse"));
        assert_eq!(e.tmp_dir(), Path::new("/tmp"));
        assert!(e.inherited().is_empty());
    }

    #[test]
    fn has_platform_specific_defaults_for_windows_and_macos() {
        let w = FakeEnv::for_platform(Platform::Win32);
        assert_eq!(w.path_separator(), PathSeparator::Semicolon);
        assert_eq!(w.home_dir(), Path::new("C:\\Users\\test"));
        assert!(
            w.app_data_dir()
                .to_string_lossy()
                .starts_with("C:\\Users\\test\\AppData\\Roaming")
        );
        let m = FakeEnv::for_platform(Platform::Darwin);
        assert_eq!(m.path_separator(), PathSeparator::Colon);
        assert!(
            m.app_data_dir()
                .to_string_lossy()
                .contains("Library/Application Support")
        );
    }

    #[test]
    fn accepts_overrides_and_clamps_the_cpu_count_to_at_least_1() {
        let e = FakeEnv::with_options(FakeEnvOptions {
            cpu_count: Some(0),
            home_dir: Some("/h".into()),
            app_data_dir: Some("/a".into()),
            tmp_dir: Some("/t".into()),
            ..FakeEnvOptions::default()
        });
        assert_eq!(e.cpu_count(), 1);
        let seven = FakeEnv::with_options(FakeEnvOptions {
            cpu_count: Some(7),
            ..FakeEnvOptions::default()
        });
        assert_eq!(seven.cpu_count(), 7);
        assert_eq!(
            [e.home_dir(), e.app_data_dir(), e.tmp_dir()],
            [Path::new("/h"), Path::new("/a"), Path::new("/t")]
        );
    }

    #[test]
    fn drops_undefined_variables_and_exposes_the_rest_as_inherited() {
        let e = FakeEnv::with_options(FakeEnvOptions {
            vars: vars(&[
                ("PATH", Some("/usr/bin")),
                ("EMPTY", Some("")),
                ("GONE", None),
            ]),
            ..FakeEnvOptions::default()
        });
        assert_eq!(*e.inherited(), map(&[("PATH", "/usr/bin"), ("EMPTY", "")]));
        assert_eq!(e.get("EMPTY").as_deref(), Some(""));
        assert_eq!(e.get("GONE"), None);
    }

    #[test]
    fn is_case_sensitive_on_posix_and_case_insensitive_on_windows() {
        let posix = FakeEnv::with_options(FakeEnvOptions {
            vars: vars(&[("Path", Some("x"))]),
            ..FakeEnvOptions::default()
        });
        assert_eq!(posix.get("PATH"), None);
        let win = FakeEnv::with_options(FakeEnvOptions {
            platform: Some(Platform::Win32),
            vars: vars(&[("Path", Some("C:\\Windows"))]),
            ..FakeEnvOptions::default()
        });
        assert_eq!(win.get("PATH").as_deref(), Some("C:\\Windows"));
        assert_eq!(win.get("path").as_deref(), Some("C:\\Windows"));
        assert_eq!(win.get("missing"), None);
    }

    #[test]
    fn set_replaces_all_case_variants_on_windows_and_undefined_removes() {
        let mut win = FakeEnv::with_options(FakeEnvOptions {
            platform: Some(Platform::Win32),
            vars: vars(&[("Path", Some("a")), ("PATH", Some("b"))]),
            ..FakeEnvOptions::default()
        });
        win.set("path", Some("c"));
        assert_eq!(*win.inherited(), map(&[("path", "c")]));
        win.set("PATH", None);
        assert!(win.inherited().is_empty());
        let mut posix = FakeEnv::with_options(FakeEnvOptions {
            vars: vars(&[("A", Some("1")), ("a", Some("2"))]),
            ..FakeEnvOptions::default()
        });
        posix.set("A", None);
        assert_eq!(*posix.inherited(), map(&[("a", "2")]));
        posix.set("HOME", Some("/home/x y"));
        assert_eq!(posix.get("HOME").as_deref(), Some("/home/x y"));
    }

    #[test]
    fn inherited_is_a_snapshot() {
        let mut e = FakeEnv::with_options(FakeEnvOptions {
            vars: vars(&[("A", Some("1"))]),
            ..FakeEnvOptions::default()
        });
        let snap = e.inherited().clone();
        e.set("B", Some("2"));
        assert_eq!(snap, map(&[("A", "1")]));
    }
}

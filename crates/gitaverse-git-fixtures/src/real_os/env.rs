//! `RealEnv` (port of `realEnv` in `real-os.ts`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gitaverse_ports::{EnvPort, PathSeparator, Platform};

use crate::hooks::host_platform;

/// An [`EnvPort`] over a fixed variable map (usually the isolated environment's), on the host
/// platform, with 4 CPUs. Lookups are case-insensitive on Windows. `app_data_dir` and `tmp_dir`
/// are empty, as in TypeScript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealEnv {
    vars: BTreeMap<String, String>,
    platform: Platform,
    home: PathBuf,
    empty: PathBuf,
}

impl RealEnv {
    /// An environment over `vars` on the host platform; `HOME` is the home directory.
    pub fn new(vars: BTreeMap<String, String>) -> Self {
        Self::with_platform(vars, host_platform())
    }

    /// An environment over `vars` reporting `platform` (Windows lookups are case-insensitive).
    pub fn with_platform(vars: BTreeMap<String, String>, platform: Platform) -> Self {
        let home = PathBuf::from(vars.get("HOME").cloned().unwrap_or_default());
        Self {
            vars,
            platform,
            home,
            empty: PathBuf::new(),
        }
    }
}

impl EnvPort for RealEnv {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn cpu_count(&self) -> usize {
        4
    }

    fn get(&self, name: &str) -> Option<String> {
        if self.platform != Platform::Win32 {
            return self.vars.get(name).cloned();
        }
        self.vars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }

    fn home_dir(&self) -> &Path {
        &self.home
    }

    fn app_data_dir(&self) -> &Path {
        &self.empty
    }

    fn tmp_dir(&self) -> &Path {
        &self.empty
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
    use super::*;

    fn vars() -> BTreeMap<String, String> {
        [("HOME", "/h"), ("Path", "/bin")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    #[test]
    fn reads_the_fixed_map_case_sensitively_except_on_windows() {
        let env = RealEnv::with_platform(vars(), Platform::Linux);
        assert_eq!(env.get("Path").as_deref(), Some("/bin"));
        assert_eq!(env.get("PATH"), None);
        assert_eq!(env.home_dir(), Path::new("/h"));
        assert_eq!(env.cpu_count(), 4);
        assert_eq!(env.path_separator(), PathSeparator::Colon);
        assert_eq!(env.inherited(), &vars());
        assert_eq!(env.app_data_dir(), Path::new(""));
        assert_eq!(env.tmp_dir(), Path::new(""));
        let win = RealEnv::with_platform(vars(), Platform::Win32);
        assert_eq!(win.get("PATH").as_deref(), Some("/bin"));
        assert_eq!(win.path_separator(), PathSeparator::Semicolon);
        assert_eq!(RealEnv::new(vars()).platform(), host_platform());
    }
}

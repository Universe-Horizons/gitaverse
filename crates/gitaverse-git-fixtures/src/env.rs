//! The isolated environment every fixture runs git in (port of `env.ts`).
//!
//! [`IsolatedGitEnv`] itself is `gitaverse-test-support`'s (wave 1): a temporary `HOME` with the
//! pinned global config, no inherited `GIT_*` variable and an environment-wide date counter. It
//! removes everything it created when dropped (the TypeScript `dispose()`), unless
//! `GITAVERSE_TEST_KEEP_TMP=1`.
//!
//! [`FixtureEnv`] is the shareable view of it that builders, repositories and the large-repo
//! generator hold: the root directory, the git executable and the child environment, behind an
//! `Arc`, so it is `Send + Sync + Clone` (the `IsolatedGitEnv` date counter is a `Cell`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use gitaverse_test_support::git_env::{
    IsolatedGitEnv, IsolatedGitEnvOptions, PINNED_ENV_KEYS, assemble_env, render_global_config,
};

/// What fixtures need from an [`IsolatedGitEnv`]: where to put repositories, which git to run
/// and the exact child environment. Cheap to clone; `Send + Sync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureEnv {
    inner: Arc<Inner>,
}

#[derive(Debug, PartialEq, Eq)]
struct Inner {
    root: PathBuf,
    home: PathBuf,
    git: OsString,
    env: BTreeMap<String, String>,
}

impl FixtureEnv {
    /// A view with explicit parts (for tests of the fixtures themselves).
    pub fn new(
        root: impl Into<PathBuf>,
        home: impl Into<PathBuf>,
        git: impl Into<OsString>,
        env: BTreeMap<String, String>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                root: root.into(),
                home: home.into(),
                git: git.into(),
                env,
            }),
        }
    }

    /// Directory that holds `home` and every repository created in the environment (TypeScript
    /// `envRoot`). Repositories go to `<root>/repos`.
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// The temporary `HOME` with the pinned global config.
    pub fn home(&self) -> &Path {
        &self.inner.home
    }

    /// The git executable.
    pub fn git(&self) -> &OsStr {
        &self.inner.git
    }

    /// The complete child environment; it contains no inherited `GIT_*` variable.
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.inner.env
    }

    /// `<root>/repos`, where builders and the large-repo generator create repositories.
    pub fn repos_dir(&self) -> PathBuf {
        self.inner.root.join("repos")
    }
}

impl From<&IsolatedGitEnv> for FixtureEnv {
    fn from(env: &IsolatedGitEnv) -> Self {
        Self::new(
            env.root(),
            env.home(),
            env.git_program().clone(),
            env.env().clone(),
        )
    }
}

impl From<&FixtureEnv> for FixtureEnv {
    fn from(env: &FixtureEnv) -> Self {
        env.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent() -> BTreeMap<String, String> {
        [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/real"),
            ("GIT_DIR", "/elsewhere"),
            ("GIT_AUTHOR_NAME", "Mallory"),
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "user.name"),
            ("GIT_CONFIG_VALUE_0", "Mallory"),
            ("GIT_SSH_COMMAND", "ssh -i key"),
            ("GIT_EXEC_PATH", "/nonsense"),
            ("SECRET_TOKEN", "abc"),
            ("TMPDIR", "/tmp"),
            ("EDITOR", "vim"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    fn env() -> BTreeMap<String, String> {
        assemble_env(
            Path::new("/tmp/h"),
            Path::new("/tmp/h/.gitconfig"),
            &parent(),
        )
    }

    fn get<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
        env.get(key).map(String::as_str)
    }

    // assembleEnv

    #[test]
    fn contains_every_pinned_key() {
        let env = env();
        for key in PINNED_ENV_KEYS {
            assert!(env.contains_key(*key), "{key}");
        }
    }

    #[test]
    fn contains_no_inherited_git_variable() {
        let env = env();
        for key in [
            "GIT_DIR",
            "GIT_AUTHOR_NAME",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_SSH_COMMAND",
            "GIT_EXEC_PATH",
        ] {
            assert!(!env.contains_key(key), "{key}");
        }
        for key in env.keys().filter(|k| k.starts_with("GIT_")) {
            assert!(PINNED_ENV_KEYS.contains(&key.as_str()), "{key}");
        }
    }

    #[test]
    fn drops_unrelated_parent_variables_but_keeps_path_and_tmpdir() {
        let env = env();
        assert!(!env.contains_key("SECRET_TOKEN"));
        assert!(!env.contains_key("EDITOR"));
        assert_eq!(get(&env, "PATH"), Some("/usr/bin"));
        assert_eq!(get(&env, "TMPDIR"), Some("/tmp"));
    }

    #[test]
    fn points_home_xdg_and_the_global_config_into_the_temporary_directory() {
        let env = env();
        assert_eq!(get(&env, "HOME"), Some("/tmp/h"));
        assert_eq!(get(&env, "USERPROFILE"), Some("/tmp/h"));
        assert!(get(&env, "XDG_CONFIG_HOME").is_some_and(|v| v.starts_with("/tmp/h")));
        assert_eq!(get(&env, "GIT_CONFIG_GLOBAL"), Some("/tmp/h/.gitconfig"));
        assert_eq!(get(&env, "GIT_CONFIG_NOSYSTEM"), Some("1"));
    }

    #[test]
    fn disables_prompts_pagers_and_editors_and_pins_locale_and_time_zone() {
        let env = env();
        assert_eq!(get(&env, "GIT_TERMINAL_PROMPT"), Some("0"));
        assert_eq!(get(&env, "GIT_EDITOR"), Some("true"));
        assert_eq!(get(&env, "GIT_PAGER"), Some("cat"));
        assert_eq!(get(&env, "LC_ALL"), Some("C"));
        assert_eq!(get(&env, "TZ"), Some("UTC"));
    }

    #[test]
    fn passes_the_windows_program_lookup_variables_through() {
        let parent: BTreeMap<String, String> = [
            ("Path", "C:\\Windows"),
            ("SystemRoot", "C:\\Windows"),
            ("PATHEXT", ".EXE"),
            ("ComSpec", "cmd.exe"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let w = assemble_env(Path::new("C:\\h"), Path::new("C:\\h\\.gitconfig"), &parent);
        assert_eq!(get(&w, "Path"), Some("C:\\Windows"));
        assert_eq!(get(&w, "SystemRoot"), Some("C:\\Windows"));
        assert_eq!(get(&w, "PATHEXT"), Some(".EXE"));
        assert_eq!(get(&w, "ComSpec"), Some("cmd.exe"));
    }

    #[test]
    fn works_with_an_empty_parent_environment() {
        let e = assemble_env(Path::new("/h"), Path::new("/h/c"), &BTreeMap::new());
        assert!(!e.contains_key("PATH"));
        assert_eq!(get(&e, "HOME"), Some("/h"));
    }

    // renderGlobalConfig

    #[test]
    fn pins_identity_default_branch_and_no_signing() {
        let c = render_global_config(false);
        assert!(c.contains("name = Fixture User"));
        assert!(c.contains("defaultBranch = main"));
        assert!(c.contains("gpgsign = false"));
        assert!(c.contains("autocrlf = false"));
    }

    #[test]
    fn renders_autocrlf_true_on_request() {
        assert!(render_global_config(true).contains("autocrlf = true"));
    }

    #[test]
    fn allows_the_file_protocol_for_local_submodules_and_ends_with_a_newline() {
        let c = render_global_config(false);
        assert!(c.contains("[protocol \"file\"]"));
        assert!(c.ends_with('\n'));
    }

    // FixtureEnv

    #[test]
    fn a_fixture_env_is_a_cheap_shareable_view() {
        fn send_sync<T: Send + Sync>() {}
        let env = FixtureEnv::new("/r", "/r/home", "git", BTreeMap::new());
        let copy = FixtureEnv::from(&env);
        assert_eq!(copy, env);
        assert_eq!(copy.repos_dir(), Path::new("/r/repos"));
        assert_eq!(copy.git(), "git");
        assert_eq!(copy.home(), Path::new("/r/home"));
        send_sync::<FixtureEnv>();
    }
}

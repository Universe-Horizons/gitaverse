//! Port of `__fixtures__/credential-home.ts`: an isolated git environment whose only credential
//! helper is a fake `sh` script keeping its records in a text file. Never touches the user's
//! global git config, keychain or helpers. The real spawner is `gitaverse-git-fixtures`'
//! `RealProcessSpawner` (TS `__fixtures__/real-spawner.ts`).

#![allow(
    dead_code,
    reason = "each integration test file uses part of the support module"
)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_adapter_credentials::{
    GitCredentialStore, GitCredentialStoreDeps, GitCredentialStoreOptions,
};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::real_os::RealProcessSpawner;
use gitaverse_testing::{FakeEnv, FakeEnvOptions, InMemoryDocumentStore};
use tempfile::TempDir;

const HELPER: &str = r#"#!/bin/sh
dir=$(dirname "$0")
db="$dir/creds.db"
log="$dir/calls.log"
op="$1"
proto=; host=; user=; pass=; path=
while IFS= read -r line; do
  [ -z "$line" ] && break
  case "$line" in
    protocol=*) proto=${line#protocol=};;
    host=*) host=${line#host=};;
    username=*) user=${line#username=};;
    password=*) pass=${line#password=};;
    path=*) path=${line#path=};;
  esac
done
printf '%s|argc=%s|%s|%s|%s|%s|%s\n' "$op" "$#" "$proto" "$host" "$path" "$user" "$([ -n "$pass" ] && echo pw || echo nopw)" >> "$log"
touch "$db"
case "$op" in
  get)
    awk -F '\t' -v p="$proto" -v h="$host" -v u="$user" '$1==p && $2==h && (u=="" || $3==u) {line=$0} END { if (line != "") { split(line, f, "\t"); print "username=" f[3]; print "password=" f[4] } }' "$db"
    ;;
  store)
    tmp="$db.tmp"
    awk -F '\t' -v p="$proto" -v h="$host" -v u="$user" '!($1==p && $2==h && $3==u)' "$db" > "$tmp"
    printf '%s\t%s\t%s\t%s\n' "$proto" "$host" "$user" "$pass" >> "$tmp"
    mv "$tmp" "$db"
    ;;
  erase)
    tmp="$db.tmp"
    awk -F '\t' -v p="$proto" -v h="$host" -v u="$user" '!($1==p && $2==h && (u=="" || $3==u))' "$db" > "$tmp"
    mv "$tmp" "$db"
    ;;
esac
exit 0
"#;

/// Which credential helper the home configures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Helper {
    /// The fake helper above.
    Fake,
    /// A helper that prints to stderr and exits 7.
    Failing,
    /// No helper at all.
    None,
}

/// The isolated environment (TS `CredentialHome`); dropping it removes every file.
pub(crate) struct CredentialHome {
    pub(crate) git: IsolatedGitEnv,
    /// Complete child environment for `git credential`.
    pub(crate) vars: BTreeMap<String, String>,
    pub(crate) env: FakeEnv,
    /// Explicit extras for `GitCredentialStoreOptions::env`. The store never inherits
    /// `GIT_CONFIG*` (ADR-0002 allowlist), so the isolation variables (no system config, the
    /// temporary global config) must be passed explicitly or git would read the machine's
    /// `/etc/gitconfig` helpers.
    pub(crate) extras: BTreeMap<String, String>,
    pub(crate) helper_dir: PathBuf,
    _helper_tmp: TempDir,
}

impl CredentialHome {
    pub(crate) fn new(helper: Helper) -> Self {
        let git = IsolatedGitEnv::new();
        let helper_tmp = tempfile::Builder::new()
            .prefix("cred-helper-")
            .tempdir()
            .unwrap();
        let helper_dir = fs::canonicalize(helper_tmp.path()).unwrap();
        if helper != Helper::None {
            let script = helper_dir.join("helper.sh");
            let text = if helper == Helper::Failing {
                "#!/bin/sh\necho \"helper exploded\" >&2\nexit 7\n"
            } else {
                HELPER
            };
            fs::write(&script, text).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            let config = git.home().join(".gitconfig");
            let current = fs::read_to_string(&config).unwrap();
            fs::write(
                &config,
                format!("{current}[credential]\n\thelper = {}\n", script.display()),
            )
            .unwrap();
        }
        let vars = git.env().clone();
        let env = fake_env(&vars, git.home());
        let extras = [
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_ATTR_NOSYSTEM",
        ]
        .iter()
        .filter_map(|k| vars.get(*k).map(|v| ((*k).to_owned(), v.clone())))
        .collect();
        Self {
            git,
            vars,
            env,
            extras,
            helper_dir,
            _helper_tmp: helper_tmp,
        }
    }

    fn read(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.helper_dir.join(name))
            .map(|text| {
                text.split('\n')
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Lines of the fake helper's call log: `op|argc=N|proto|host|path|user|pw`.
    pub(crate) fn calls(&self) -> Vec<String> {
        self.read("calls.log")
    }

    /// The helper's records (`proto<TAB>host<TAB>user<TAB>password`).
    pub(crate) fn records(&self) -> Vec<String> {
        self.read("creds.db")
    }

    /// A store over the real spawner, this environment and `documents`.
    pub(crate) fn store_with(
        &self,
        env: FakeEnv,
        documents: Arc<InMemoryDocumentStore>,
        opts: GitCredentialStoreOptions,
    ) -> GitCredentialStore {
        GitCredentialStore::new(
            GitCredentialStoreDeps {
                spawner: Arc::new(RealProcessSpawner::new()),
                env: Arc::new(env),
                documents,
                clock: None,
            },
            GitCredentialStoreOptions {
                env: self.extras.clone(),
                ..opts
            },
        )
    }

    /// A store with a fresh document store and the default options.
    pub(crate) fn store(&self) -> GitCredentialStore {
        self.store_with(
            self.env.clone(),
            Arc::new(InMemoryDocumentStore::new()),
            GitCredentialStoreOptions::default(),
        )
    }
}

/// A Linux-or-macOS `FakeEnv` with exactly `vars` and `home`.
pub(crate) fn fake_env(vars: &BTreeMap<String, String>, home: &Path) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(host_platform()),
        vars: vars
            .iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect(),
        home_dir: Some(home.to_path_buf()),
        ..FakeEnvOptions::default()
    })
}

/// The platform the tests run on.
pub(crate) fn host_platform() -> gitaverse_ports::Platform {
    if cfg!(target_os = "macos") {
        gitaverse_ports::Platform::Darwin
    } else {
        gitaverse_ports::Platform::Linux
    }
}

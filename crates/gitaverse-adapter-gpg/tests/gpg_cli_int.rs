//! Port of `gpg-cli.int.test.ts`: integration tests against a real gpg with a throwaway
//! `GNUPGHOME` (and `HOME`) in a temporary directory, and the `GpgPort` contract bound to it.
//! Every test returns early (reporting the skip) when gpg is missing, like the TS
//! `describe.skipIf(!hasGpg)`. The developer's keyring is never touched: gpg only ever runs with
//! a temporary `GNUPGHOME` and `HOME`, and each keyring's agent is stopped afterwards.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[macro_use]
mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};

use gitaverse_adapter_gpg::{GpgCli, GpgCliOptions};
use gitaverse_git_fixtures::real_os::RealProcessSpawner;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result, Secret};
use gitaverse_ports::{
    ChildProcessHandle, GpgAlgorithm, GpgKeySpec, GpgValidity, ProcessSpawnerPort, ProcessSpec,
};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use tempfile::TempDir;

use support::Subject;

fn path_var() -> String {
    std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
}

/// gpg is installed (checked once, with a throwaway `GNUPGHOME` and `HOME`).
fn has_gpg() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| {
        let tmp = tempfile::tempdir().unwrap();
        Command::new("gpg")
            .arg("--version")
            .env_clear()
            .env("PATH", path_var())
            .env("HOME", tmp.path())
            .env("GNUPGHOME", tmp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn skip() -> bool {
    if has_gpg() {
        return false;
    }
    #[expect(clippy::print_stderr, reason = "the test harness has no skip channel")]
    {
        eprintln!("skipped: requires the gpg tool");
    }
    true
}

fn block<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn env_for(home: &Path) -> Arc<FakeEnv> {
    Arc::new(FakeEnv::with_options(FakeEnvOptions {
        vars: vec![
            ("PATH".to_owned(), Some(path_var())),
            ("HOME".to_owned(), Some(home.to_string_lossy().into_owned())),
        ],
        ..FakeEnvOptions::default()
    }))
}

/// A fresh keyring in a short temp path (agent sockets have a ~100 character limit). Dropping
/// it stops the keyring's agent and deletes the directory.
struct Home {
    dir: PathBuf,
    env: Arc<FakeEnv>,
    base: TempDir,
}

impl Home {
    fn new() -> Self {
        Self::with_subdir("gh")
    }

    fn with_subdir(subdir: &str) -> Self {
        let base = tempfile::Builder::new().prefix("gpg-").tempdir().unwrap();
        let dir = base.path().join(subdir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&dir).unwrap();
        let env = env_for(base.path());
        Self { dir, env, base }
    }

    fn gpg(&self) -> GpgCli {
        self.gpg_over(Arc::new(RealProcessSpawner::new()))
    }

    fn gpg_over(&self, spawner: Arc<dyn ProcessSpawnerPort>) -> GpgCli {
        GpgCli::new(
            spawner,
            self.env.clone(),
            GpgCliOptions {
                home_dir: Some(self.dir.clone()),
                ..GpgCliOptions::default()
            },
        )
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(&self.dir)
            .args(["--kill", "all"])
            .env_clear()
            .env("PATH", path_var())
            .env("HOME", self.base.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn spec(name: &str, email: &str) -> GpgKeySpec {
    GpgKeySpec {
        name: name.to_owned(),
        email: email.to_owned(),
        ..GpgKeySpec::default()
    }
}

fn opts() -> CallOptions {
    CallOptions::default()
}

#[test]
#[ignore = "real-git"]
fn reports_the_installed_version() {
    if skip() {
        return;
    }
    let home = Home::new();
    let v = block(home.gpg().version(&opts())).unwrap().unwrap();
    let mut parts = v.split('.');
    let major = parts.next().unwrap();
    let minor = parts.next().unwrap_or("");
    assert!(
        major.bytes().all(|b| b.is_ascii_digit()) && !major.is_empty(),
        "{v}"
    );
    assert!(
        minor.bytes().take_while(u8::is_ascii_digit).count() > 0,
        "{v}"
    );
}

#[test]
#[ignore = "real-git"]
fn lists_an_empty_keyring_as_an_empty_list() {
    if skip() {
        return;
    }
    let home = Home::new();
    assert_eq!(block(home.gpg().list_secret_keys(&opts())), Ok(vec![]));
}

#[test]
#[ignore = "real-git"]
fn generates_and_lists_an_ed25519_key_round_trip() {
    if skip() {
        return;
    }
    let home = Home::new();
    let gpg = home.gpg();
    let made = block(gpg.generate_key(
        &GpgKeySpec {
            comment: Some("test".to_owned()),
            ..spec("Round Trip", "round@example.org")
        },
        &opts(),
    ))
    .unwrap();
    assert_eq!(made.user_ids, ["Round Trip (test) <round@example.org>"]);
    assert_eq!(made.algorithm, "ed25519");
    assert!(made.can_sign);
    assert_eq!(made.validity, GpgValidity::Valid);
    assert_eq!(made.expires, None);
    assert_eq!(block(gpg.list_secret_keys(&opts())), Ok(vec![made]));
}

#[test]
#[ignore = "real-git"]
fn generates_an_expiring_rsa_key() {
    if skip() {
        return;
    }
    let home = Home::new();
    let made = block(home.gpg().generate_key(
        &GpgKeySpec {
            algorithm: GpgAlgorithm::Rsa3072,
            expires_in_days: Some(30),
            ..spec("Rsa User", "rsa@example.org")
        },
        &opts(),
    ))
    .unwrap();
    assert_eq!(made.algorithm, "rsa3072");
    let expires = made.expires.expect("an expiry");
    assert_eq!(expires - made.created, 30 * 86_400);
}

#[test]
#[ignore = "real-git"]
fn generates_a_passphrase_protected_key_without_prompting() {
    if skip() {
        return;
    }
    let home = Home::new();
    let made = block(home.gpg().generate_key(
        &GpgKeySpec {
            passphrase: Some(Secret::new("s3cret pass:phrase%")),
            ..spec("Protected", "prot@example.org")
        },
        &opts(),
    ));
    assert!(made.is_ok(), "{made:?}");
}

#[test]
#[ignore = "real-git"]
fn keeps_unicode_names_and_a_keyring_path_with_spaces() {
    if skip() {
        return;
    }
    let home = Home::with_subdir("key ring ñ");
    let gpg = home.gpg();
    let made =
        block(gpg.generate_key(&spec("Álvaro Núñez 日本", "a@example.org"), &opts())).unwrap();
    assert_eq!(made.user_ids, ["Álvaro Núñez 日本 <a@example.org>"]);
    let listed = block(gpg.list_secret_keys(&opts())).unwrap();
    assert_eq!(listed[0].user_ids, ["Álvaro Núñez 日本 <a@example.org>"]);
}

#[test]
#[ignore = "real-git"]
fn lists_several_keys() {
    if skip() {
        return;
    }
    let home = Home::new();
    let gpg = home.gpg();
    block(gpg.generate_key(&spec("First Key", "one@example.org"), &opts())).unwrap();
    block(gpg.generate_key(&spec("Second Key", "two@example.org"), &opts())).unwrap();
    let listed = block(gpg.list_secret_keys(&opts())).unwrap();
    assert_eq!(listed.len(), 2);
    let firsts: Vec<&str> = listed.iter().map(|k| k.user_ids[0].as_str()).collect();
    assert!(
        firsts.contains(&"First Key <one@example.org>"),
        "{firsts:?}"
    );
    assert!(
        firsts.contains(&"Second Key <two@example.org>"),
        "{firsts:?}"
    );
}

/// Cancels the caller's token as soon as gpg has been started: deterministic, no timer race
/// with key generation.
struct AbortOnSpawn {
    inner: RealProcessSpawner,
    caller: CancellationToken,
}

impl ProcessSpawnerPort for AbortOnSpawn {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        let started = self.inner.spawn(spec, opts);
        if started.is_ok() {
            self.caller.cancel();
        }
        started
    }
}

#[test]
#[ignore = "real-git"]
fn cancels_a_running_generation() {
    if skip() {
        return;
    }
    let home = Home::new();
    let caller = CancellationToken::new();
    let gpg = home.gpg_over(Arc::new(AbortOnSpawn {
        inner: RealProcessSpawner::new(),
        caller: caller.clone(),
    }));
    let r = block(gpg.generate_key(
        &GpgKeySpec {
            algorithm: GpgAlgorithm::Rsa4096,
            ..spec("Slow Key", "slow@example.org")
        },
        &CallOptions::with_cancel(caller),
    ));
    assert_eq!(r.map_err(|e| e.code()), Err(ErrorCode::Cancelled));
    // The keyring must not contain a half-made key.
    assert_eq!(block(home.gpg().list_secret_keys(&opts())), Ok(vec![]));
}

#[test]
#[ignore = "real-git"]
fn maps_a_nonexistent_program_to_not_found_and_version_to_null() {
    if skip() {
        return;
    }
    let env = Arc::new(FakeEnv::with_options(FakeEnvOptions {
        vars: vec![("PATH".to_owned(), Some("/usr/bin".to_owned()))],
        ..FakeEnvOptions::default()
    }));
    let gpg = GpgCli::new(
        Arc::new(RealProcessSpawner::new()),
        env,
        GpgCliOptions {
            program: Some(PathBuf::from("definitely-not-gpg-xyz")),
            ..GpgCliOptions::default()
        },
    );
    let l = block(gpg.list_secret_keys(&opts()));
    assert_eq!(l.map_err(|e| e.code()), Err(ErrorCode::NotFound));
    assert_eq!(block(gpg.version(&opts())), Ok(None));
    let g = block(gpg.generate_key(&spec("No Gpg", "n@example.org"), &opts()));
    assert_eq!(g.map_err(|e| e.code()), Err(ErrorCode::NotFound));
}

#[test]
#[ignore = "real-git"]
fn fails_with_io_for_a_home_dir_gpg_cannot_use() {
    if skip() {
        return;
    }
    // HOME is still a throwaway directory, so gpg cannot fall back to the real one.
    let scratch = tempfile::tempdir().unwrap();
    let gpg = GpgCli::new(
        Arc::new(RealProcessSpawner::new()),
        env_for(scratch.path()),
        GpgCliOptions {
            home_dir: Some(PathBuf::from("/proc/definitely/not/writable")),
            ..GpgCliOptions::default()
        },
    );
    let r = block(gpg.generate_key(&spec("Bad Home", "bad@example.org"), &opts()));
    assert_eq!(r.map_err(|e| e.code()), Err(ErrorCode::Io));
}

fn real_gpg() -> Subject {
    if !has_gpg() {
        return Subject {
            port: Arc::new(GpgCli::new(
                Arc::new(RealProcessSpawner::new()),
                Arc::new(FakeEnv::new()),
                GpgCliOptions::default(),
            )),
            available: false,
            guard: None,
        };
    }
    let home = Home::new();
    Subject {
        port: Arc::new(home.gpg()),
        available: true,
        guard: Some(Box::new(home)),
    }
}

gpg_port_contract!(real_gpg_contract, [#[ignore = "real-git"]], real_gpg);

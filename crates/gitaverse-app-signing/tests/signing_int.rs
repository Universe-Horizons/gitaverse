//! Port of `signing/signing.int.test.ts`: the signing service on real temporary repositories
//! (isolated git environment from `gitaverse-git-fixtures`), with real gpg (keyring inside the
//! isolated `HOME`) and `ssh-keygen`, through the real git CLI engine and command pipeline.
//!
//! TS opens its session with the root `createTestSession` and `realGitEngineFactory` of
//! `@gitaverse/application-testing`; here `open_real_session` of
//! `gitaverse_application_testing::commands` stands in for them. The TS fixture
//! `__fixtures__/shell-gpg.ts` is [`ShellGpg`] below (application tests may not use the gpg
//! adapter). Every test makes its own isolated environment (HOME, keyring, `~/.ssh`, global
//! config), as in TS; nothing reads the user's GPG or SSH configuration.
//!
//! Deviation from TS: the keyring is `<env root>/gnupg` (not `$HOME/.gnupg`), exported as
//! `GNUPGHOME` to every child (git included). gpg treats `$HOME/.gnupg` as its *default* home
//! and then uses the per-user agent socket (`/run/user/<uid>/gnupg/S.gpg-agent`), shared by
//! every test running in parallel and by the user's own agent; a non-default home gets a private
//! agent socket directory, which `ShellGpg::stop` kills and removes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::print_stderr,
    reason = "real-git tests: assertions, skip notes on stderr, and the tests run gpg/ssh-keygen \
              and read the fixture files with std (the crate under test still does no I/O)"
)]

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use gitaverse_app_commands::{
    CommandExecutor, CommandExecutorDeps, CommandRegistry, SnapshotStore, SnapshotStoreOptions,
    UndoBackupStrategy, UndoJournal,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_app_signing::{
    SigningConfig, SigningFormat, SigningProblemCode, SigningScope, SigningService,
    SigningServiceDeps, SigningStatusFormat, SshKeyFileKind, signing_handlers,
};
use gitaverse_application_testing::commands::{
    FakeSession, file_document_store, open_real_session,
};
use gitaverse_domain::{Identity, Oid, SignatureState};
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{
    CommitOptions as FixtureCommit, FixtureEnv, GitCallOptions, IsolatedGitEnv, Repo, RepoFixture,
    skip_unless_tool,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Metrics, Result};
use gitaverse_ports::{
    ClockPort, CommitOptions, FileSystemPort, GpgAlgorithm, GpgKey, GpgKeySpec, GpgPort,
    GpgValidity,
};
use gitaverse_testing::{FakeEnv, FakeEnvOptions, FakeMetrics};

/// A `sec` record of `gpg --with-colons` being read.
struct Cur {
    created: i64,
    algo: String,
    fpr: Option<String>,
    uid: Vec<String>,
}

// --- shell-gpg.ts -----------------------------------------------------------------------------

/// A `GpgPort` over the real gpg, with the keyring of the repo's isolated `HOME` (TS
/// `shellGpg`).
struct ShellGpg {
    gnupg_home: PathBuf,
    env: BTreeMap<String, String>,
}

impl fmt::Debug for ShellGpg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellGpg")
            .field("gnupg_home", &self.gnupg_home)
            .finish_non_exhaustive()
    }
}

impl ShellGpg {
    /// The gpg of `repo`, whose environment names the keyring (`GNUPGHOME`, see [`open`]).
    fn new(repo: &Repo) -> Self {
        let gnupg_home = PathBuf::from(repo.env().get("GNUPGHOME").expect("GNUPGHOME is set"));
        Self {
            gnupg_home,
            env: repo.env().clone(),
        }
    }

    fn command(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env_clear().envs(&self.env).stdin(Stdio::null());
        c
    }

    fn gpg(&self, args: &[&str]) -> Option<Output> {
        self.command("gpg")
            .args(["--batch", "--no-tty"])
            .args(args)
            .output()
            .ok()
    }

    /// Kills the agent of the temporary keyring and removes its socket directory.
    fn stop(&self) {
        for args in [&["--kill", "all"][..], &["--remove-socketdir"][..]] {
            let _ = self
                .command("gpgconf")
                .arg("--homedir")
                .arg(&self.gnupg_home)
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn keys(&self) -> Vec<GpgKey> {
        let Some(r) = self
            .gpg(&["--list-secret-keys", "--with-colons"])
            .filter(|r| r.status.success())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let flush = |cur: Option<Cur>, out: &mut Vec<GpgKey>| {
            if let Some(Cur {
                created,
                algo,
                fpr: Some(fpr),
                uid,
            }) = cur
            {
                out.push(GpgKey {
                    key_id: fpr[fpr.len().saturating_sub(16)..].to_owned(),
                    fingerprint: fpr,
                    user_ids: uid,
                    algorithm: algo,
                    created,
                    expires: None,
                    can_sign: true,
                    validity: GpgValidity::Valid,
                });
            }
        };
        let mut cur: Option<Cur> = None;
        for line in String::from_utf8_lossy(&r.stdout).split('\n') {
            let f: Vec<&str> = line.split(':').collect();
            let field = |i: usize| f.get(i).copied().unwrap_or_default().to_owned();
            match f[0] {
                "sec" => {
                    flush(cur.take(), &mut out);
                    cur = Some(Cur {
                        created: field(5).parse().unwrap_or(0),
                        algo: field(3),
                        fpr: None,
                        uid: Vec::new(),
                    });
                }
                "fpr" => {
                    if let Some(c) = cur.as_mut().filter(|c| c.fpr.is_none()) {
                        c.fpr = Some(field(9));
                    }
                }
                "uid" => {
                    if let Some(c) = cur.as_mut() {
                        c.uid.push(field(9));
                    }
                }
                _ => {}
            }
        }
        flush(cur, &mut out);
        out
    }

    fn generate(&self, spec: &GpgKeySpec) -> Result<GpgKey> {
        std::fs::create_dir_all(&self.gnupg_home).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.gnupg_home, std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let uid = format!("{} <{}>", spec.name, spec.email);
        let algo = match spec.algorithm {
            GpgAlgorithm::Ed25519 => "ed25519",
            GpgAlgorithm::Rsa3072 => "rsa3072",
            GpgAlgorithm::Rsa4096 => "rsa4096",
        };
        let r = self.gpg(&[
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-generate-key",
            &uid,
            algo,
            "sign",
            "never",
        ]);
        let key = self.keys().into_iter().find(|k| k.user_ids.contains(&uid));
        match (r, key) {
            (Some(r), Some(key)) if r.status.success() => Ok(key),
            (r, _) => Err(AppError::new(
                ErrorCode::Io,
                Message::new(
                    "test.gpg",
                    r.map_or_else(String::new, |r| {
                        String::from_utf8_lossy(&r.stderr).into_owned()
                    }),
                ),
            )),
        }
    }
}

impl GpgPort for ShellGpg {
    fn list_secret_keys<'a>(
        &'a self,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<GpgKey>>> {
        Box::pin(std::future::ready(Ok(self.keys())))
    }

    fn generate_key<'a>(
        &'a self,
        spec: &'a GpgKeySpec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GpgKey>> {
        Box::pin(std::future::ready(self.generate(spec)))
    }

    fn version<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<String>>> {
        let v = self
            .gpg(&["--version"])
            .filter(|r| r.status.success())
            .and_then(|r| {
                String::from_utf8_lossy(&r.stdout)
                    .split('\n')
                    .next()
                    .map(str::to_owned)
            });
        Box::pin(std::future::ready(Ok(v)))
    }
}

// --- rig --------------------------------------------------------------------------------------

struct Rig {
    service: SigningService,
    gpg: Arc<ShellGpg>,
    executor: Arc<CommandExecutor>,
    journal: Arc<UndoJournal>,
    home: PathBuf,
    opened: FakeSession,
    repo: Repo,
    _env: IsolatedGitEnv,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.gpg.stop();
        smol::block_on(self.opened.registry.dispose());
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "{}: {} {:?}",
            e.code().as_str(),
            e.message().fallback,
            e.details()
        )
    })
}

impl Rig {
    fn session(&self) -> &Arc<RepositorySession> {
        &self.opened.session
    }

    /// `git <args>` in the repository, stdout trimmed (failures allowed: empty output).
    fn git(&self, args: &[&str]) -> String {
        let r = self
            .repo
            .git_with(args, &GitCallOptions::expect_fail())
            .unwrap();
        String::from_utf8_lossy(&r.stdout).trim().to_owned()
    }

    async fn configure(&self, cfg: &SigningConfig) -> Result<()> {
        self.service
            .configure(self.session(), cfg, &o())
            .await
            .map(|_| ())
    }

    async fn undo(&self) -> Result<()> {
        self.journal
            .undo(self.session(), &*self.executor, &o())
            .await
            .map(|_| ())
    }

    async fn redo(&self) -> Result<()> {
        self.journal
            .redo(self.session(), &*self.executor, &o())
            .await
            .map(|_| ())
    }

    async fn commit_empty(&self, message: &str) -> Oid {
        let c = self
            .session()
            .engine
            .commit
            .as_ref()
            .expect("no commit port");
        must(
            c.commit(
                &self.session().info,
                &CommitOptions {
                    message: message.to_owned(),
                    allow_empty: true,
                    ..CommitOptions::default()
                },
                &o(),
            )
            .await,
        )
    }

    /// TS `sshKey`: `ssh-keygen` an ed25519 key `~/.ssh/id_ed25519` (comment `ada@host`).
    fn ssh_key(&self) -> PathBuf {
        let dir = self.home.join(".ssh");
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = dir.join("id_ed25519");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "ada@host", "-f"])
            .arg(&file)
            .env_clear()
            .envs(self.repo.env())
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        file
    }
}

/// TS `open`: one isolated environment (HOME, keyring, `~/.ssh`, global config) per test, a
/// repository with commit `a` and the identity Ada Tester <ada@example.com>, the signing
/// handlers on a file-backed journal, and the service with the shell gpg.
async fn open() -> Rig {
    let env = IsolatedGitEnv::new();
    let gnupg_home = env.root().join("gnupg");
    let mut vars = env.env().clone();
    vars.insert(
        "GNUPGHOME".to_owned(),
        gnupg_home.to_string_lossy().into_owned(),
    );
    let fixture_env = FixtureEnv::new(env.root(), env.home(), env.git_program().clone(), vars);
    let repo = RepoFixture::in_env(fixture_env)
        .commit("a", FixtureCommit::with_files([("README.md", "hello\n")]))
        .build()
        .unwrap();
    // The author/committer identity is the principal of SSH signatures.
    repo.git(&["config", "user.name", "Ada Tester"]).unwrap();
    repo.git(&["config", "user.email", "ada@example.com"])
        .unwrap();
    let store_dir = env.root().join("gitaverse-signing");
    std::fs::create_dir_all(&store_dir).unwrap();
    let opened = open_real_session(&repo).await;
    let fs: Arc<dyn FileSystemPort> = Arc::new(RealFileSystem);
    let clock: Arc<dyn ClockPort> = Arc::new(RealClock::new());
    let registry = Arc::new(CommandRegistry::new());
    for h in signing_handlers() {
        registry.register(h).expect("register a handler").detach();
    }
    let journal = Arc::new(UndoJournal::new(
        file_document_store(&store_dir),
        Arc::clone(&clock),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry,
        journal: Arc::clone(&journal),
        snapshots: Arc::new(SnapshotStore::new(
            Arc::clone(&clock),
            SnapshotStoreOptions {
                backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
                max_backup_bytes: None,
                max_walk: None,
            },
        )),
        clock,
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs: Arc::clone(&fs),
    }));
    let gpg = Arc::new(ShellGpg::new(&repo));
    let home = PathBuf::from(repo.env().get("HOME").cloned().unwrap_or_default());
    let fake_env = FakeEnv::with_options(FakeEnvOptions {
        home_dir: Some(home.clone()),
        vars: vec![("HOME".to_owned(), Some(home.to_string_lossy().into_owned()))],
        ..FakeEnvOptions::default()
    });
    let service = SigningService::new(SigningServiceDeps {
        gpg: Arc::clone(&gpg) as Arc<dyn GpgPort>,
        fs,
        env: Arc::new(fake_env),
        executor: Some(Arc::clone(&executor)),
    });
    Rig {
        service,
        gpg,
        executor,
        journal,
        home,
        opened,
        repo,
        _env: env,
    }
}

fn openpgp(key: &str, sign_commits: bool, sign_tags: bool) -> SigningConfig {
    SigningConfig {
        format: SigningFormat::Openpgp,
        key: key.to_owned(),
        program: None,
        sign_commits,
        sign_tags,
        scope: SigningScope::Local,
        allowed_signers_file: None,
    }
}

fn ssh(key: &str, sign_tags: bool) -> SigningConfig {
    SigningConfig {
        format: SigningFormat::Ssh,
        key: key.to_owned(),
        program: None,
        sign_commits: true,
        sign_tags,
        scope: SigningScope::Local,
        allowed_signers_file: None,
    }
}

fn ada() -> Identity {
    Identity {
        name: "Ada Tester".to_owned(),
        email: "ada@example.com".to_owned(),
    }
}

// --- signing with real gpg --------------------------------------------------------------------

#[test]
fn generates_a_key_configures_signing_commits_through_the_engine_and_verifies_good() {
    if let Some(skip) = skip_unless_tool("gpg") {
        skip.report();
        return;
    }
    smol::block_on(async {
        let rig = open().await;
        let key = must(
            rig.service
                .generate_gpg_key(
                    &GpgKeySpec {
                        name: "Ada Tester".into(),
                        email: "ada@example.com".into(),
                        ..GpgKeySpec::default()
                    },
                    &o(),
                )
                .await,
        );
        let listed = must(rig.service.list_gpg_keys(&o()).await);
        assert_eq!(
            listed.iter().map(|k| k.key_id.clone()).collect::<Vec<_>>(),
            [key.key_id.as_str()]
        );

        must(rig.configure(&openpgp(&key.key_id, true, false)).await);
        assert_eq!(
            rig.git(&["config", "--local", "user.signingkey"]),
            key.key_id
        );
        assert_eq!(rig.git(&["config", "--local", "commit.gpgsign"]), "true");
        assert_eq!(rig.git(&["config", "--local", "tag.gpgsign"]), "false");

        let status = must(rig.service.status(rig.session(), &o()).await);
        assert_eq!(status.format, SigningStatusFormat::Openpgp);
        assert!(status.sign_commits);
        assert!(status.problems.is_empty(), "{:?}", status.problems);
        assert!(status.gpg.available);

        let oid = rig.commit_empty("signed commit").await;
        let verdict = must(rig.service.verify(rig.session(), &oid, &o()).await);
        assert_eq!(verdict.state, SignatureState::Good);
        assert!(
            verdict
                .signer
                .as_deref()
                .is_some_and(|s| s.contains("ada@example.com")),
            "{verdict:?}"
        );
    });
}

#[test]
fn reports_none_for_an_unsigned_commit_bad_key_problems_in_status_and_undoes_the_preset() {
    if let Some(skip) = skip_unless_tool("gpg") {
        skip.report();
        return;
    }
    smol::block_on(async {
        let rig = open().await;
        let unsigned = rig.commit_empty("plain").await;
        let v = must(rig.service.verify(rig.session(), &unsigned, &o()).await);
        assert_eq!(v.state, SignatureState::None);

        let r = must(
            rig.service
                .configure(
                    rig.session(),
                    &openpgp("DEADBEEFDEADBEEF", true, true),
                    &o(),
                )
                .await,
        );
        assert!(r.journal_entry_id.is_some());
        let status = must(rig.service.status(rig.session(), &o()).await);
        assert_eq!(
            status.problems.iter().map(|p| p.code).collect::<Vec<_>>(),
            [SigningProblemCode::KeyNotInKeyring]
        );

        must(rig.undo().await);
        assert_eq!(
            rig.git(&[
                "config",
                "--local",
                "--get-regexp",
                "^(user.signingkey|gpg.format|commit.gpgsign|tag.gpgsign)$",
            ]),
            ""
        );
        must(rig.redo().await);
        assert_eq!(
            rig.git(&["config", "--local", "user.signingkey"]),
            "DEADBEEFDEADBEEF"
        );
    });
}

#[test]
fn undo_restores_previously_set_values_and_refuses_after_a_manual_change() {
    smol::block_on(async {
        let rig = open().await;
        rig.git(&["config", "--local", "user.signingkey", "OLDKEY"]);
        rig.git(&["config", "--local", "commit.gpgsign", "false"]);
        must(rig.configure(&openpgp("NEWKEY01", true, false)).await);
        must(rig.undo().await);
        assert_eq!(rig.git(&["config", "--local", "user.signingkey"]), "OLDKEY");
        assert_eq!(rig.git(&["config", "--local", "commit.gpgsign"]), "false");
        assert_eq!(
            rig.git(&["config", "--local", "--get-all", "gpg.format"]),
            ""
        );

        must(rig.redo().await);
        rig.git(&["config", "--local", "user.signingkey", "MANUAL"]);
        let refused = rig.undo().await;
        assert_eq!(
            refused.expect_err("undo must refuse").code(),
            ErrorCode::UndoConflict
        );
        assert_eq!(rig.git(&["config", "--local", "user.signingkey"]), "MANUAL");
    });
}

#[test]
fn writes_global_scope_into_the_isolated_global_config_only() {
    smol::block_on(async {
        let rig = open().await;
        must(
            rig.configure(&SigningConfig {
                program: Some("gpg".to_owned()),
                scope: SigningScope::Global,
                ..openpgp("GLOBALKEY1", false, false)
            })
            .await,
        );
        assert_eq!(
            rig.git(&["config", "--global", "user.signingkey"]),
            "GLOBALKEY1"
        );
        assert_eq!(rig.git(&["config", "--global", "gpg.program"]), "gpg");
        assert_eq!(
            rig.git(&["config", "--local", "--get-all", "user.signingkey"]),
            ""
        );
        let status = must(rig.service.status(rig.session(), &o()).await);
        assert_eq!(status.signing_key.as_deref(), Some("GLOBALKEY1"));
        assert_eq!(status.program.as_deref(), Some("gpg"));
    });
}

#[test]
fn answers_invalid_params_through_the_pipeline_without_touching_config() {
    smol::block_on(async {
        let rig = open().await;
        let r = rig.configure(&openpgp("", true, true)).await;
        assert_eq!(r.expect_err("invalid").code(), ErrorCode::InvalidArgument);
        assert_eq!(
            rig.git(&["config", "--local", "--get-all", "user.signingkey"]),
            ""
        );
    });
}

// --- SSH signing with ssh-keygen --------------------------------------------------------------

/// TS probes for the binary (`ssh-keygen -?`): ssh-keygen has no `--version`, so
/// `skip_unless_tool` would always report it missing.
fn has_ssh_keygen() -> bool {
    let present = Command::new("ssh-keygen")
        .arg("-?")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();
    if !present {
        eprintln!("skipped: requires the ssh-keygen tool");
    }
    present
}

#[test]
fn lists_the_key_configures_ssh_signing_adds_the_signer_and_verifies_good() {
    if !has_ssh_keygen() {
        return;
    }
    smol::block_on(async {
        let rig = open().await;
        let file = rig.ssh_key();
        let keys = must(rig.service.list_ssh_keys(&o()).await);
        assert_eq!(
            keys.iter().map(|k| k.name.clone()).collect::<Vec<_>>(),
            ["id_ed25519"]
        );
        let key = &keys[0];
        assert_eq!(key.key_type, "ssh-ed25519");

        let pub_file = format!("{}.pub", file.to_string_lossy());
        must(rig.configure(&ssh(&pub_file, true)).await);
        let signers_file = rig.repo.common_dir().join("allowed_signers");
        assert_eq!(
            rig.git(&["config", "--local", "gpg.ssh.allowedSignersFile"]),
            signers_file.to_string_lossy()
        );
        assert_eq!(std::fs::read_to_string(&signers_file).unwrap(), "");

        let status = must(rig.service.status(rig.session(), &o()).await);
        assert!(status.problems.is_empty(), "{:?}", status.problems);

        must(
            rig.service
                .allowed_signers()
                .add(rig.session(), &ada(), &key.public_key, &o())
                .await,
        );
        let signers = must(
            rig.service
                .allowed_signers()
                .read(rig.session(), &o())
                .await,
        );
        assert_eq!(
            signers
                .iter()
                .map(|s| s.principals.clone())
                .collect::<Vec<_>>(),
            [vec!["ada@example.com".to_owned()]]
        );

        let oid = rig.commit_empty("ssh signed").await;
        let good = must(rig.service.verify(rig.session(), &oid, &o()).await);
        assert_eq!(good.state, SignatureState::Good);

        // Removing the signer makes the same commit unverifiable.
        must(
            rig.service
                .allowed_signers()
                .remove(rig.session(), &ada(), &o())
                .await,
        );
        assert_eq!(std::fs::read_to_string(&signers_file).unwrap(), "");
        let after = must(rig.service.verify(rig.session(), &oid, &o()).await);
        assert_ne!(after.state, SignatureState::Good);
        assert_ne!(after.state, SignatureState::None);
    });
}

#[test]
fn accepts_a_literal_public_key_as_signing_key() {
    if !has_ssh_keygen() {
        return;
    }
    smol::block_on(async {
        let rig = open().await;
        rig.ssh_key();
        let keys = must(rig.service.list_ssh_keys(&o()).await);
        let key = keys.first().expect("no key");
        must(rig.configure(&ssh(&key.public_key, false)).await);
        assert!(
            rig.git(&["config", "--local", "user.signingkey"])
                .starts_with("key::ssh-ed25519 ")
        );
    });
}

#[test]
fn keeps_hand_written_lines_of_an_existing_allowed_signers_file() {
    if !has_ssh_keygen() {
        return;
    }
    smol::block_on(async {
        let rig = open().await;
        rig.ssh_key();
        let path = rig.repo.common_dir().join("signers with space");
        let path_text = path.to_string_lossy().into_owned();
        rig.git(&[
            "config",
            "--local",
            "gpg.ssh.allowedSignersFile",
            &path_text,
        ]);
        std::fs::write(
            &path,
            "# team keys\r\nother@example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOther\r\n",
        )
        .unwrap();
        let keys = must(rig.service.list_ssh_keys(&o()).await);
        let key = keys.first().expect("no key");
        must(
            rig.service
                .allowed_signers()
                .add(
                    rig.session(),
                    &Identity {
                        name: "A".to_owned(),
                        email: "ada@example.com".to_owned(),
                    },
                    &key.public_key,
                    &o(),
                )
                .await,
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# team keys\r\nother@example.com"));
        assert_eq!(text.split("\r\n").count(), 4);
    });
}

/// Not in TS (Rust addition): the key list names the private key next to the `.pub`, and
/// `inspect_ssh_key_files` reads a real ssh-keygen pair end to end.
#[test]
fn inspects_a_real_ssh_keygen_pair() {
    if !has_ssh_keygen() {
        return;
    }
    smol::block_on(async {
        let rig = open().await;
        let file = rig.ssh_key();
        let private = file.to_string_lossy().into_owned();
        let public = format!("{private}.pub");
        let keys = must(rig.service.list_ssh_keys(&o()).await);
        assert_eq!(keys[0].private_key.as_deref(), Some(private.as_str()));

        let files = must(
            rig.service
                .inspect_ssh_key_files(Some(&private), Some(&public), &o())
                .await,
        );
        let checked = files.private_key.as_ref().expect("private checked");
        assert_eq!(checked.kind, SshKeyFileKind::PrivateKey);
        assert_eq!(
            files.public_key.as_ref().map(|c| c.kind),
            Some(SshKeyFileKind::PublicKey)
        );
        assert_eq!(files.same_key, Some(true));
        assert_eq!(files.sibling_public.as_deref(), Some(public.as_str()));

        let swapped = must(
            rig.service
                .inspect_ssh_key_files(Some(&public), Some(&private), &o())
                .await,
        );
        assert_eq!(
            swapped.private_key.map(|c| c.kind),
            Some(SshKeyFileKind::PublicKey)
        );
        assert_eq!(
            swapped.public_key.map(|c| c.kind),
            Some(SshKeyFileKind::PrivateKey)
        );
    });
}

//! `SigningService`: Facade over GPG, SSH keys, git signing config and allowed signers (port of
//! `signing/service.ts`).

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gitaverse_app_commands::{
    CommandExecutor, CommandResult, CommandSpec, RecordedMessage, RunOptions, Warning,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{Identity, Oid, RepositoryInfo, SignatureStatus};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{EnvPort, FileSystemPort, GitEngine, GpgKey, GpgKeySpec, GpgPort};

use crate::allowed_signers::{
    add_signer, parse_allowed_signers, parse_public_key, remove_signer, validate_principal,
};
use crate::configure::{apply_preset, invalid_config, signing_keys, validate_signing_config};
use crate::errors::{check_cancelled, fail, signing_error};
use crate::paths::{join_native, parent_dir, resolve_configured};
use crate::ssh_key_files::inspect_ssh_key_files;
use crate::ssh_keys::list_ssh_public_keys;
use crate::text::{is_control, is_js_space, js_trim};
use crate::types::{
    AllowedSigner, GpgAvailability, SigningConfig, SigningFormat, SigningProblem,
    SigningProblemCode, SigningScope, SigningStatus, SigningStatusFormat, SshKeyFiles,
    SshPublicKey,
};

/// What the service uses of a session (TS `SigningSession = Pick<RepositorySession, 'info' |
/// 'engine'>`); every `Arc<RepositorySession>` is one.
pub trait SigningSession: Send + Sync {
    /// The repository.
    fn info(&self) -> &RepositoryInfo;
    /// Its engine.
    fn engine(&self) -> &GitEngine;
    /// The full session, which the command executor needs to run `signing.configure`; `None`
    /// for a partial session (the default).
    fn repository_session(&self) -> Option<&Arc<RepositorySession>> {
        None
    }
}

impl SigningSession for Arc<RepositorySession> {
    fn info(&self) -> &RepositoryInfo {
        &self.as_ref().info
    }

    fn engine(&self) -> &GitEngine {
        &self.as_ref().engine
    }

    fn repository_session(&self) -> Option<&Arc<RepositorySession>> {
        Some(self)
    }
}

/// Dependencies of [`SigningService`] (TS `SigningServiceDeps`).
#[derive(Clone)]
pub struct SigningServiceDeps {
    /// GPG.
    pub gpg: Arc<dyn GpgPort>,
    /// Files (`~/.ssh`, the allowed signers file).
    pub fs: Arc<dyn FileSystemPort>,
    /// The platform and the home directory.
    pub env: Arc<dyn EnvPort>,
    /// Additive: the command pipeline. With it `configure` runs as the journaled, undoable
    /// `signing.configure` command inside the write lock; without it the preset is applied
    /// directly (no lock, no journal).
    pub executor: Option<Arc<CommandExecutor>>,
}

impl fmt::Debug for SigningServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningServiceDeps")
            .field("executor", &self.executor.is_some())
            .finish_non_exhaustive()
    }
}

/// Facade over GPG, SSH keys, git signing config and allowed signers (F-049, F-050, F-054; TS
/// `SigningService`).
pub struct SigningService {
    deps: SigningServiceDeps,
    /// Counter for the fabricated `op_id` of presets applied without an executor.
    direct_ops: AtomicU64,
}

impl fmt::Debug for SigningService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningService")
            .field("deps", &self.deps)
            .finish_non_exhaustive()
    }
}

/// `^(?:0x)?[0-9A-Fa-f]{8,64}$`.
fn is_hex_key(s: &str) -> bool {
    let digits = s.strip_prefix("0x").unwrap_or(s);
    (8..=64).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `/^(?:true|yes|on|1)$/i` on the trimmed value.
fn is_true(v: Option<&str>) -> bool {
    v.is_some_and(|v| {
        let t = js_trim(v);
        ["true", "yes", "on", "1"]
            .iter()
            .any(|w| t.eq_ignore_ascii_case(w))
    })
}

fn key_matches(k: &GpgKey, wanted: &str) -> bool {
    let w = if wanted.len() >= 2 && wanted[..2].eq_ignore_ascii_case("0x") {
        &wanted[2..]
    } else {
        wanted
    };
    let w = w.to_uppercase();
    k.fingerprint.to_uppercase().ends_with(&w) || k.key_id.to_uppercase().ends_with(&w)
}

/// `[\u0000-\u001f\u007f<>]`.
fn is_unsafe(s: &str) -> bool {
    s.chars().any(|c| is_control(c) || c == '<' || c == '>')
}

/// `^[^\s@<>]+@[^\s@<>]+$`.
fn is_email(s: &str) -> bool {
    let ok = |part: &str| {
        !part.is_empty()
            && !part
                .chars()
                .any(|c| is_js_space(c) || matches!(c, '@' | '<' | '>'))
    };
    s.split_once('@').is_some_and(|(a, b)| ok(a) && ok(b))
}

fn invalid_spec(fallback: &'static str) -> Result<()> {
    fail(
        ErrorCode::InvalidArgument,
        "signing.invalidKeySpec",
        fallback,
    )
}

fn validate_spec(spec: &GpgKeySpec) -> Result<()> {
    if js_trim(&spec.name).is_empty() || is_unsafe(&spec.name) {
        return invalid_spec("The key name is empty or has illegal characters.");
    }
    if !is_email(js_trim(&spec.email)) {
        return invalid_spec("The key e-mail address is not valid.");
    }
    if spec.comment.as_deref().is_some_and(is_unsafe) {
        return invalid_spec("The key comment has illegal characters.");
    }
    if spec
        .expires_in_days
        .is_some_and(|d| !(1..=36_500).contains(&d))
    {
        return invalid_spec("The expiry must be 1 to 36500 days.");
    }
    Ok(())
}

fn problem(code: SigningProblemCode, message: impl Into<String>) -> SigningProblem {
    SigningProblem {
        code,
        message: message.into(),
    }
}

impl SigningService {
    /// A service over `deps`.
    pub fn new(deps: SigningServiceDeps) -> Self {
        Self {
            deps,
            direct_ops: AtomicU64::new(0),
        }
    }

    /// Operations on the allowed signers file of a repository (TS `allowedSigners`).
    pub fn allowed_signers(&self) -> AllowedSignersApi<'_> {
        AllowedSignersApi { service: self }
    }

    fn home(&self) -> String {
        self.deps.env.home_dir().to_string_lossy().into_owned()
    }

    /// The effective signing configuration and what is missing for it to work (TS `status`).
    ///
    /// # Errors
    ///
    /// `Cancelled`; failures of the config listing, of gpg other than `NotFound`, of the
    /// keyring listing and of the allowed signers file `stat`.
    pub async fn status(
        &self,
        session: &dyn SigningSession,
        opts: &CallOptions,
    ) -> Result<SigningStatus> {
        check_cancelled(opts)?;
        let info = session.info();
        let listed = session.engine().config.list(Some(info), opts).await?;
        let mut cfg: HashMap<String, String> = HashMap::new();
        for e in listed {
            cfg.insert(e.key.to_lowercase(), e.value);
        }
        let get = |k: &str| cfg.get(&k.to_lowercase()).cloned();

        let raw_format = get(signing_keys::FORMAT)
            .unwrap_or_else(|| "openpgp".to_owned())
            .to_lowercase();
        let format = match raw_format.as_str() {
            "openpgp" => SigningStatusFormat::Openpgp,
            "ssh" => SigningStatusFormat::Ssh,
            "x509" => SigningStatusFormat::X509,
            _ => SigningStatusFormat::Unknown,
        };
        let signing_key = get(signing_keys::SIGNING_KEY);
        let sign_commits = is_true(get(signing_keys::COMMIT_SIGN).as_deref());
        let sign_tags = is_true(get(signing_keys::TAG_SIGN).as_deref());
        let program = if format == SigningStatusFormat::Ssh {
            get(signing_keys::SSH_PROGRAM)
        } else {
            get(signing_keys::GPG_PROGRAM)
        };
        let allowed = get(signing_keys::ALLOWED_SIGNERS);

        let mut problems = Vec::new();
        let wants_signing = sign_commits || sign_tags || signing_key.is_some();
        let version = match self.deps.gpg.version(opts).await {
            Ok(v) => v,
            Err(e) if e.code() == ErrorCode::NotFound => None,
            Err(e) => return Err(e),
        };
        let gpg = GpgAvailability {
            available: version.is_some(),
            version,
        };

        if format == SigningStatusFormat::Unknown {
            problems.push(problem(
                SigningProblemCode::UnsupportedFormat,
                format!("Unsupported gpg.format \"{raw_format}\"."),
            ));
        }
        if wants_signing && signing_key.is_none() && format != SigningStatusFormat::X509 {
            problems.push(problem(
                SigningProblemCode::NoSigningKey,
                "Signing is enabled but user.signingkey is not set.",
            ));
        }
        if format == SigningStatusFormat::Openpgp && wants_signing {
            if !gpg.available {
                problems.push(problem(
                    SigningProblemCode::GpgMissing,
                    "GnuPG was not found; commits cannot be signed.",
                ));
            } else if let Some(key) = signing_key.as_deref().filter(|k| is_hex_key(k)) {
                let keys = self.deps.gpg.list_secret_keys(opts).await?;
                if !keys.iter().any(|k| key_matches(k, key)) {
                    problems.push(problem(
                        SigningProblemCode::KeyNotInKeyring,
                        "The signing key is not in the GnuPG secret keyring.",
                    ));
                }
            }
        }
        if format == SigningStatusFormat::Ssh && wants_signing {
            match &allowed {
                None => problems.push(problem(
                    SigningProblemCode::AllowedSignersNotConfigured,
                    "gpg.ssh.allowedSignersFile is not set; signatures cannot be verified.",
                )),
                Some(allowed) => {
                    let file = resolve_configured(
                        self.deps.env.platform(),
                        allowed,
                        &self.home(),
                        base_dir(info),
                    );
                    if self.deps.fs.stat(Path::new(&file), opts).await?.is_none() {
                        problems.push(problem(
                            SigningProblemCode::AllowedSignersFileMissing,
                            "The allowed signers file does not exist.",
                        ));
                    }
                }
            }
        }
        Ok(SigningStatus {
            format,
            signing_key,
            sign_commits,
            sign_tags,
            program,
            allowed_signers_file: allowed,
            gpg,
            problems,
        })
    }

    /// Secret GPG keys (TS `listGpgKeys`).
    ///
    /// # Errors
    ///
    /// `Cancelled`; `NotFound` when gpg is missing; the port's failures.
    pub async fn list_gpg_keys(&self, opts: &CallOptions) -> Result<Vec<GpgKey>> {
        check_cancelled(opts)?;
        self.deps.gpg.list_secret_keys(opts).await
    }

    /// Generates a key after checking the spec (TS `generateGpgKey`).
    ///
    /// # Errors
    ///
    /// `Cancelled`; `InvalidArgument` (`signing.invalidKeySpec`) for an empty or unsafe name,
    /// an invalid e-mail address, an unsafe comment or an expiry outside 1 to 36500 days; the
    /// port's failures.
    pub async fn generate_gpg_key(&self, spec: &GpgKeySpec, opts: &CallOptions) -> Result<GpgKey> {
        check_cancelled(opts)?;
        validate_spec(spec)?;
        self.deps.gpg.generate_key(spec, opts).await
    }

    /// Public keys of `~/.ssh` (TS `listSshKeys`).
    ///
    /// # Errors
    ///
    /// `Cancelled`, `Timeout`; directory errors other than `NotFound`.
    pub async fn list_ssh_keys(&self, opts: &CallOptions) -> Result<Vec<SshPublicKey>> {
        list_ssh_public_keys(&*self.deps.fs, &*self.deps.env, opts).await
    }

    /// Checks the two halves of an SSH key pair: what each file is, the file next to each and
    /// whether they are the same key (Rust addition, `signing.inspectSshKeyFiles`). Never
    /// returns file content.
    ///
    /// # Errors
    ///
    /// `Cancelled`, `Timeout`.
    pub async fn inspect_ssh_key_files(
        &self,
        private_key: Option<&str>,
        public_key: Option<&str>,
        opts: &CallOptions,
    ) -> Result<SshKeyFiles> {
        inspect_ssh_key_files(
            &*self.deps.fs,
            &*self.deps.env,
            private_key,
            public_key,
            opts,
        )
        .await
    }

    /// Writes the signing preset (`gpg.format`, `user.signingkey`, the program key, for SSH
    /// `gpg.ssh.allowedSignersFile`, `commit.gpgsign`, `tag.gpgsign`) at `cfg.scope` (TS
    /// `configure`). For SSH without an allowed signers file in `cfg` or in git's config, a
    /// default is configured (`<home>/.config/git/allowed_signers` globally,
    /// `<commonDir>/allowed_signers` locally) and created empty; a failure to create it is a
    /// warning (`signing.allowedSignersNotCreated`). Undoable through the journal when an
    /// executor is wired.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`signing.invalidConfig`) for an invalid `cfg`; `Cancelled`; config
    /// failures (a failed write rolls back the keys already written); with an executor, its
    /// errors, and `Unsupported` (`signing.sessionRequired`) for a session that is not a
    /// `RepositorySession`.
    pub async fn configure(
        &self,
        session: &dyn SigningSession,
        cfg: &SigningConfig,
        opts: &CallOptions,
    ) -> Result<CommandResult<()>> {
        let issues = validate_signing_config(cfg);
        if !issues.is_empty() {
            return Err(invalid_config(&issues));
        }
        let mut config = cfg.clone();
        let mut created_default = None;
        if config.format == SigningFormat::Ssh && config.allowed_signers_file.is_none() {
            let existing = session
                .engine()
                .config
                .get(session.info(), signing_keys::ALLOWED_SIGNERS, opts)
                .await?;
            if existing.as_deref().is_none_or(str::is_empty) {
                let file = self.default_signers_file(session, config.scope);
                config.allowed_signers_file = Some(file.clone());
                created_default = Some(file);
            }
        }
        tracing::debug!(
            format = config.format.as_str(),
            scope = config.scope.as_str(),
            journaled = self.deps.executor.is_some(),
            "signing.configure"
        );
        let mut result = if let Some(executor) = &self.deps.executor {
            let Some(repo) = session.repository_session() else {
                return fail(
                    ErrorCode::Unsupported,
                    "signing.sessionRequired",
                    "Configuring signing through the command pipeline needs a repository session.",
                );
            };
            let params = serde_json::to_value(&config)
                .map_err(|_| gitaverse_kernel::AppError::internal("SigningConfig is not JSON"))?;
            let r = executor
                .run(
                    repo,
                    &CommandSpec::new("signing.configure", params),
                    &RunOptions::from(opts.clone()),
                )
                .await?;
            CommandResult {
                op_id: r.op_id,
                value: (),
                warnings: r.warnings,
                journal_entry_id: r.journal_entry_id,
            }
        } else {
            apply_preset(&*session.engine().config, session.info(), &config, opts).await?;
            let n = self.direct_ops.fetch_add(1, Ordering::Relaxed) + 1;
            CommandResult {
                op_id: format!("signing-{n}"),
                value: (),
                warnings: Vec::new(),
                journal_entry_id: None,
            }
        };
        if let Some(file) = created_default
            && let Some(w) = self.ensure_file(&file, opts).await
        {
            result.warnings.push(w);
        }
        Ok(result)
    }

    /// Verification state of a commit, the badge of F-054 (TS `verify`).
    ///
    /// # Errors
    ///
    /// `Cancelled`; `Unsupported` (`signing.verifyUnsupported`) when the engine has no commit
    /// port; the engine's failures.
    pub async fn verify(
        &self,
        session: &dyn SigningSession,
        oid: &Oid,
        opts: &CallOptions,
    ) -> Result<SignatureStatus> {
        check_cancelled(opts)?;
        let Some(commit) = &session.engine().commit else {
            return fail(
                ErrorCode::Unsupported,
                "signing.verifyUnsupported",
                "The repository engine cannot verify signatures.",
            );
        };
        commit.verify(session.info(), oid, opts).await
    }

    fn default_signers_file(&self, session: &dyn SigningSession, scope: SigningScope) -> String {
        let platform = self.deps.env.platform();
        match scope {
            SigningScope::Global => join_native(
                platform,
                &self.home(),
                &[".config", "git", "allowed_signers"],
            ),
            SigningScope::Local => join_native(
                platform,
                session.info().common_dir.as_str(),
                &["allowed_signers"],
            ),
        }
    }

    /// Creates an empty file (and its directory) when missing; a warning when that fails.
    async fn ensure_file(&self, file: &str, opts: &CallOptions) -> Option<Warning> {
        let fs = &self.deps.fs;
        let path = Path::new(file);
        if fs.exists(path, opts).await {
            return None;
        }
        let created = match fs.mkdirp(Path::new(parent_dir(file)), opts).await {
            Ok(()) => fs.write_file_atomic(path, b"", opts).await.is_ok(),
            Err(_) => false,
        };
        (!created).then(|| {
            Warning::new(
                "signing.allowedSignersNotCreated",
                RecordedMessage::new(
                    "signing.allowedSignersNotCreated",
                    "The allowed signers file could not be created.",
                ),
            )
            .with_detail("path", file)
        })
    }

    async fn signers_file(
        &self,
        session: &dyn SigningSession,
        opts: &CallOptions,
    ) -> Result<String> {
        let v = session
            .engine()
            .config
            .get(session.info(), signing_keys::ALLOWED_SIGNERS, opts)
            .await?;
        match v.filter(|v| !v.is_empty()) {
            None => Err(signing_error(
                ErrorCode::PreconditionFailed,
                "signing.allowedSignersNotConfigured",
                "gpg.ssh.allowedSignersFile is not set; configure SSH signing first.",
            )),
            Some(v) => Ok(resolve_configured(
                self.deps.env.platform(),
                &v,
                &self.home(),
                base_dir(session.info()),
            )),
        }
    }

    async fn read_text(&self, file: &str, opts: &CallOptions) -> Result<String> {
        match self.deps.fs.read_text(Path::new(file), opts).await {
            Err(e) if e.code() == ErrorCode::NotFound => Ok(String::new()),
            r => r,
        }
    }
}

/// The directory relative configured paths resolve against: the worktree, or the git dir of a
/// bare repository.
fn base_dir(info: &RepositoryInfo) -> &str {
    info.worktree.as_ref().unwrap_or(&info.git_dir).as_str()
}

/// Operations on the allowed signers file of a repository (TS `AllowedSignersApi`), from
/// [`SigningService::allowed_signers`]. The file is the configured `gpg.ssh.allowedSignersFile`
/// (`~/` against the home directory, a relative path against the worktree).
#[derive(Debug, Clone, Copy)]
pub struct AllowedSignersApi<'a> {
    service: &'a SigningService,
}

impl AllowedSignersApi<'_> {
    /// The entries of the file; a missing file has none.
    ///
    /// # Errors
    ///
    /// `Cancelled`; `PreconditionFailed` (`signing.allowedSignersNotConfigured`) when no file is
    /// configured; read failures other than `NotFound`.
    pub async fn read(
        &self,
        session: &dyn SigningSession,
        opts: &CallOptions,
    ) -> Result<Vec<AllowedSigner>> {
        check_cancelled(opts)?;
        let file = self.service.signers_file(session, opts).await?;
        let text = self.service.read_text(&file, opts).await?;
        Ok(parse_allowed_signers(&text))
    }

    /// Adds `key` (an SSH public key line) for `identity.email`; a no-op when already present.
    /// Creates the file and its directory when missing.
    ///
    /// # Errors
    ///
    /// `Cancelled`; `InvalidArgument` for an unusable e-mail (`signing.invalidPrincipal`) or
    /// key (`signing.invalidKey`); `PreconditionFailed` when no file is configured; file
    /// failures.
    pub async fn add(
        &self,
        session: &dyn SigningSession,
        identity: &Identity,
        key: &str,
        opts: &CallOptions,
    ) -> Result<()> {
        check_cancelled(opts)?;
        let principal = validate_principal(&identity.email)?;
        let public = parse_public_key(key)?;
        let file = self.service.signers_file(session, opts).await?;
        let text = self.service.read_text(&file, opts).await?;
        let next = add_signer(&text, principal, &public);
        if !next.added {
            return Ok(());
        }
        let fs = &self.service.deps.fs;
        fs.mkdirp(Path::new(parent_dir(&file)), opts).await?;
        fs.write_file_atomic(Path::new(&file), next.text.as_bytes(), opts)
            .await
    }

    /// Removes `identity.email` from the file; a no-op when absent.
    ///
    /// # Errors
    ///
    /// `Cancelled`; `InvalidArgument` (`signing.invalidPrincipal`); `PreconditionFailed` when
    /// no file is configured; file failures.
    pub async fn remove(
        &self,
        session: &dyn SigningSession,
        identity: &Identity,
        opts: &CallOptions,
    ) -> Result<()> {
        check_cancelled(opts)?;
        let principal = validate_principal(&identity.email)?;
        let file = self.service.signers_file(session, opts).await?;
        let text = self.service.read_text(&file, opts).await?;
        let next = remove_signer(&text, principal);
        if next.removed == 0 {
            return Ok(());
        }
        self.service
            .deps
            .fs
            .write_file_atomic(Path::new(&file), next.text.as_bytes(), opts)
            .await
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_ports::{GpgAlgorithm, GpgValidity};

    use super::*;

    fn spec(name: &str, email: &str) -> GpgKeySpec {
        GpgKeySpec {
            name: name.into(),
            email: email.into(),
            comment: None,
            algorithm: GpgAlgorithm::default(),
            expires_in_days: None,
            passphrase: None,
        }
    }

    #[test]
    fn helpers_follow_the_ts_patterns() {
        assert!(is_hex_key("0x0123ABCD") && is_hex_key("deadbeef"));
        assert!(!is_hex_key("0X0123ABCD") && !is_hex_key("1234567") && !is_hex_key("ada@x"));
        assert!(is_true(Some(" Yes ")) && is_true(Some("1")) && is_true(Some("ON")));
        assert!(!is_true(Some("2")) && !is_true(None));
        assert!(is_email("a@b") && !is_email("a@b@c") && !is_email("@b") && !is_email("a@"));
        let key = GpgKey {
            key_id: "0123456789ABCDEF".into(),
            fingerprint: "FEDCBA98765432100123456789ABCDEF".into(),
            user_ids: Vec::new(),
            algorithm: "ed25519".into(),
            created: 0,
            expires: None,
            can_sign: true,
            validity: GpgValidity::Valid,
        };
        assert!(key_matches(&key, "0X0123456789abcdef"));
        assert!(!key_matches(&key, "DEADBEEF"));
        assert!(validate_spec(&spec("A", "a@b.c")).is_ok());
        let mut s = spec("A", "a@b.c");
        s.expires_in_days = Some(36_501);
        assert!(validate_spec(&s).is_err());
    }
}

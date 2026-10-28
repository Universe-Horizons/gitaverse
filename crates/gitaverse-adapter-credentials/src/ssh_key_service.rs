//! `SshKeyService`: list `~/.ssh` keys, generate key pairs with `ssh-keygen`, detect SSH
//! agents. Port of `ssh-key-service.ts`.
//!
//! Nothing here configures ssh: `GIT_SSH_COMMAND` (and every other variable of the host) is
//! passed through to children untouched and only reported by `agent_status`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, Secret, TimerSource};
use gitaverse_ports::{EnvPort, FileSystemPort, Platform, ProcessSpawnerPort, RemoveOptions};

use crate::askpass::{AskpassFactory, AskpassScript, PASSPHRASE_VARIABLE, default_askpass_factory};
use crate::js::{is_js_whitespace, is_line_terminator, js_trim, random_hex, utf16_len};
use crate::run::{Captured, RunSpec, run_to_completion, without_variables};
use crate::ssh_keys::{describe_key, is_private_key_encrypted, join_native, list_ssh_keys};
use crate::types::{
    AgentKey, ServiceState, SshAgentInfo, SshAgentKind, SshAgentStatus, SshKeyInfo, SshKeySpec,
    SshKeyType,
};

/// How often `generate` runs ssh-keygen before giving up on a key that came out unprotected.
const MAX_PROTECTED_ATTEMPTS: u32 = 3;

/// What an [`SshKeyService`] is built from.
#[derive(Clone)]
pub struct SshKeyServiceDeps {
    /// Runs `ssh-keygen`, `ssh-add`, `sc.exe` and `tasklist.exe`.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// Home, temporary directory, platform and the inherited environment.
    pub env: Arc<dyn EnvPort>,
    /// Reads and changes `~/.ssh`.
    pub fs: Arc<dyn FileSystemPort>,
    /// Enforces `opts.timeout` (failing with `Timeout`); without it the spawner enforces it.
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for SshKeyServiceDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshKeyServiceDeps")
            .field("clock", &self.clock.is_some())
            .finish_non_exhaustive()
    }
}

/// Options of an [`SshKeyService`].
#[derive(Clone, Default)]
pub struct SshKeyServiceOptions {
    /// Default `ssh-keygen`.
    pub ssh_keygen: Option<String>,
    /// Default `ssh-add`.
    pub ssh_add: Option<String>,
    /// Replaces the temporary askpass script creation (tests).
    pub askpass: Option<AskpassFactory>,
}

impl std::fmt::Debug for SshKeyServiceOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshKeyServiceOptions")
            .field("ssh_keygen", &self.ssh_keygen)
            .field("ssh_add", &self.ssh_add)
            .field("askpass", &self.askpass.is_some())
            .finish()
    }
}

fn invalid(field: &'static str, why: &'static str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.ssh.invalidSpec",
            "Cannot create an SSH key: {field} {why}.",
        )
        .with_param("field", field)
        .with_param("why", why),
    )
    .with_detail("field", field)
}

const MIN_PASSPHRASE: usize = 5;
const MAX_PASSPHRASE: usize = 1024;

/// `\p{L}` / `\p{N}` (Rust's `Alphabetic` is a close superset of `\p{L}`).
fn is_letter_or_number(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric()
}

/// `^[\p{L}\p{N}][\p{L}\p{N}._ -]*[\p{L}\p{N}_-]$|^[\p{L}\p{N}]$`.
fn is_plain_name(name: &str) -> bool {
    let chars: Vec<char> = name.chars().collect();
    match chars.as_slice() {
        [only] => is_letter_or_number(*only),
        [first, middle @ .., last] => {
            is_letter_or_number(*first)
                && middle
                    .iter()
                    .all(|c| is_letter_or_number(*c) || matches!(c, '.' | '_' | ' ' | '-'))
                && (is_letter_or_number(*last) || matches!(last, '_' | '-'))
        }
        [] => false,
    }
}

/// `/[\p{Cc}  ]/u`.
fn has_control(s: &str) -> bool {
    s.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// Exact, as in TS: `key.PUB` is an acceptable name.
fn has_pub_suffix(name: &str) -> bool {
    name.as_bytes().ends_with(b".pub")
}

/// A validated [`SshKeySpec`] with its defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedKeySpec {
    /// Key algorithm.
    pub key_type: SshKeyType,
    /// Key size (`None` for ed25519).
    pub bits: Option<u32>,
    /// File name in `~/.ssh`.
    pub name: String,
    /// Key comment, when given.
    pub comment: Option<String>,
}

/// Validates a spec and resolves defaults.
///
/// # Errors
///
/// `InvalidArgument` naming the offending field in the `field` detail (never a passphrase).
pub fn resolve_key_spec(spec: &SshKeySpec) -> Result<ResolvedKeySpec> {
    let key_type = spec.key_type.unwrap_or_default();
    let bits = match key_type {
        SshKeyType::Ed25519 => None,
        SshKeyType::Rsa => {
            let bits = spec.bits.unwrap_or(3072);
            if !(2048..=16384).contains(&bits) {
                return Err(invalid(
                    "bits",
                    "must be a whole number between 2048 and 16384 for RSA",
                ));
            }
            Some(bits)
        }
        SshKeyType::Ecdsa => {
            let bits = spec.bits.unwrap_or(256);
            if !matches!(bits, 256 | 384 | 521) {
                return Err(invalid("bits", "must be 256, 384 or 521 for ECDSA"));
            }
            Some(bits)
        }
    };
    let name = spec
        .name
        .clone()
        .unwrap_or_else(|| format!("id_{}", key_type.as_str()));
    if utf16_len(&name) > 100
        || !is_plain_name(&name)
        || name.contains("..")
        || has_pub_suffix(&name)
    {
        return Err(invalid(
            "name",
            "must be a plain file name of letters, digits, dot, dash, underscore or space",
        ));
    }
    if let Some(comment) = &spec.comment
        && (utf16_len(comment) > 256 || has_control(comment))
    {
        return Err(invalid(
            "comment",
            "must be a single line of at most 256 characters",
        ));
    }
    if let Some(pass) = spec.passphrase.as_ref().map(Secret::expose)
        && !pass.is_empty()
    {
        let length = utf16_len(pass);
        if !(MIN_PASSPHRASE..=MAX_PASSPHRASE).contains(&length) || has_control(pass) {
            return Err(invalid(
                "passphrase",
                "must be 5 to 1024 characters without line breaks",
            ));
        }
    }
    Ok(ResolvedKeySpec {
        key_type,
        bits,
        name,
        comment: spec.comment.clone(),
    })
}

/// `^(\d+)\s+(\S+)\s+(.*)\s+\(([A-Za-z0-9-]+)\)\s*$` on one line of `ssh-add -l`.
fn parse_agent_line(line: &str) -> Option<AgentKey> {
    let digits_end = line
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(line.len());
    if digits_end == 0 {
        return None;
    }
    let (bits, rest) = line.split_at(digits_end);
    let after_bits = rest.trim_start_matches(is_js_whitespace);
    if after_bits.len() == rest.len() {
        return None;
    }
    let fpr_end = after_bits
        .find(is_js_whitespace)
        .unwrap_or(after_bits.len());
    let (fingerprint, rest) = after_bits.split_at(fpr_end);
    if fingerprint.is_empty() {
        return None;
    }
    let tail = rest.trim_start_matches(is_js_whitespace);
    let gap = rest.len() - tail.len();
    if gap == 0 {
        return None;
    }
    let body = tail.trim_end_matches(is_js_whitespace).strip_suffix(')')?;
    let open = body.rfind('(')?;
    let key_type = &body[open + 1..];
    if key_type.is_empty()
        || !key_type
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let before = &body[..open];
    let comment = if before.is_empty() {
        // The comment is empty: the whitespace before `(` is borrowed from the gap after the
        // fingerprint, which must then be at least two characters wide.
        if gap < 2 {
            return None;
        }
        ""
    } else {
        // `.*` is greedy and stops at a line terminator; `\s+` takes the rest before `(`.
        if let Some(at) = before.find(is_line_terminator) {
            let (comment, ws) = before.split_at(at);
            if !ws.chars().all(is_js_whitespace) {
                return None;
            }
            comment
        } else {
            let last = before.chars().next_back()?;
            if !is_js_whitespace(last) {
                return None;
            }
            &before[..before.len() - last.len_utf8()]
        }
    };
    Some(AgentKey {
        bits: bits.parse().unwrap_or(u64::MAX),
        fingerprint: fingerprint.to_owned(),
        comment: comment.to_owned(),
        key_type: key_type.to_owned(),
    })
}

/// Parses `ssh-add -l` output; lines that do not look like identities are skipped.
pub fn parse_agent_list(text: &str) -> Vec<AgentKey> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter_map(parse_agent_line)
        .collect()
}

/// Puts set-aside files back, newest first (best effort).
async fn restore(fs: &dyn FileSystemPort, backups: Vec<(String, String)>) {
    let none = CallOptions::default();
    for (backup, original) in backups.into_iter().rev() {
        let _ = fs
            .rename(Path::new(&backup), Path::new(&original), &none)
            .await;
    }
}

fn is_stop(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout)
}

fn failure(program: &str, run: &Captured, args: &[String]) -> AppError {
    let mut error = AppError::new(
        ErrorCode::Io,
        Message::new("error.ssh.failed", "{program} failed.").with_param("program", program),
    )
    .with_command(args)
    .with_stderr_tail(&run.stderr);
    if let Some(code) = run.code {
        error = error.with_exit_code(code);
    }
    if let Some(signal) = &run.signal {
        error = error.with_detail("signal", signal.as_str());
    }
    error
}

/// `GIT_SSH` names `PuTTY`'s `plink` (`/(?:^|[\\/])(?:tortoise)?plink(?:\.exe)?$/i`).
fn is_plink(git_ssh: &str) -> bool {
    let lower = js_trim(git_ssh).to_lowercase();
    ["plink", "plink.exe", "tortoiseplink", "tortoiseplink.exe"]
        .iter()
        .any(|name| {
            lower.strip_suffix(name).is_some_and(|prefix| {
                prefix.is_empty() || prefix.ends_with('/') || prefix.ends_with('\\')
            })
        })
}

/// `/STATE\s*:\s*\d+\s+<word>/i` on `sc.exe query` output.
fn service_state_is(output: &str, words: &[&str]) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.match_indices("state").any(|(at, _)| {
        let rest = lower[at + 5..].trim_start_matches(is_js_whitespace);
        let Some(rest) = rest.strip_prefix(':') else {
            return false;
        };
        let rest = rest.trim_start_matches(is_js_whitespace);
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 {
            return false;
        }
        let rest = &rest[digits..];
        let word = rest.trim_start_matches(is_js_whitespace);
        word.len() < rest.len() && words.iter().any(|w| word.starts_with(w))
    })
}

/// What `ssh-add -l` said.
enum AgentList {
    /// Agent reachable; these identities.
    Keys(Vec<AgentKey>),
    /// `ssh-add` could not be run.
    Unknown,
    /// No agent answered.
    NoAgent,
}

/// SSH keys and agents of the current user.
pub struct SshKeyService {
    deps: SshKeyServiceDeps,
    opts: SshKeyServiceOptions,
}

impl std::fmt::Debug for SshKeyService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshKeyService")
            .field("opts", &self.opts)
            .finish_non_exhaustive()
    }
}

impl SshKeyService {
    /// A service over `deps` with `opts`.
    pub fn new(deps: SshKeyServiceDeps, opts: SshKeyServiceOptions) -> Self {
        Self { deps, opts }
    }

    /// Key pairs with a usable `.pub` file in `~/.ssh`, sorted by name.
    ///
    /// # Errors
    ///
    /// A listing failure other than `NotFound` (`Io`), `Cancelled` / `Timeout`.
    pub async fn list(&self, opts: &CallOptions) -> Result<Vec<SshKeyInfo>> {
        list_ssh_keys(self.deps.fs.as_ref(), self.deps.env.as_ref(), opts).await
    }

    /// Generates a key pair in `~/.ssh` with `ssh-keygen`.
    ///
    /// The pair is created under a hidden staging name and moved into place only when
    /// ssh-keygen succeeded, so a failure or cancellation leaves `~/.ssh` as it was. Under
    /// `overwrite` the old pair is renamed aside, put back if moving the new pair fails, and
    /// deleted on success. A passphrase reaches ssh-keygen through a temporary askpass script
    /// (`SSH_ASKPASS_REQUIRE=force`, OpenSSH 8.4+), never through argv; `~/.ssh` is created
    /// with the file system port's defaults (the port has no mode).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (bad spec), `WouldOverwrite` (pair exists and no `overwrite`),
    /// `NotFound` (no ssh-keygen), `Io`, `Cancelled`, `Timeout`.
    pub async fn generate(&self, spec: &SshKeySpec, opts: &CallOptions) -> Result<SshKeyInfo> {
        opts.cancel.check()?;
        let resolved = resolve_key_spec(spec)?;
        let fs = self.deps.fs.as_ref();
        let env = self.deps.env.as_ref();
        let platform = env.platform();
        let home = env.home_dir().to_string_lossy();
        let dir = join_native(platform, &[&home, ".ssh"]);
        let final_path = join_native(platform, &[&dir, &resolved.name]);
        let final_pub = format!("{final_path}.pub");
        if !spec.overwrite {
            for p in [&final_path, &final_pub] {
                if fs.stat(Path::new(p), opts).await?.is_some() {
                    return Err(AppError::new(
                        ErrorCode::WouldOverwrite,
                        Message::new(
                            "error.ssh.exists",
                            "An SSH key named {name} already exists.",
                        )
                        .with_param("name", resolved.name.as_str()),
                    )
                    .with_path(p));
                }
            }
        }
        fs.mkdirp(Path::new(&dir), opts).await?;

        let staging = join_native(
            platform,
            &[&dir, &format!(".{}.new-{}", resolved.name, random_hex(6))],
        );
        let passphrase = spec
            .passphrase
            .as_ref()
            .map(Secret::expose)
            .filter(|p| !p.is_empty());
        let mut args: Vec<String> =
            vec!["-q".into(), "-t".into(), resolved.key_type.as_str().into()];
        if let Some(bits) = resolved.bits {
            args.extend(["-b".to_owned(), bits.to_string()]);
        }
        args.extend([
            "-C".to_owned(),
            resolved.comment.clone().unwrap_or_default(),
            "-f".to_owned(),
            staging.clone(),
        ]);
        if passphrase.is_none() {
            args.extend(["-N".to_owned(), String::new()]);
        }
        // ssh-keygen falls back to an empty passphrase when it cannot run the askpass script
        // (on Linux a concurrent fork can still hold the script open for writing: ETXTBSY), so a
        // key asked to be protected is checked and generated again with a fresh script.
        let mut attempts = 0;
        loop {
            attempts += 1;
            let mut child_env = without_variables(
                env.inherited(),
                &[PASSPHRASE_VARIABLE],
                platform == Platform::Win32,
            );
            let mut script: Option<AskpassScript> = None;
            if let Some(passphrase) = passphrase {
                let factory = self
                    .opts
                    .askpass
                    .clone()
                    .unwrap_or_else(default_askpass_factory);
                let created = factory(env.tmp_dir().to_path_buf(), platform).await?;
                child_env.insert(
                    "SSH_ASKPASS".to_owned(),
                    created.path().to_string_lossy().into_owned(),
                );
                child_env.insert("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned());
                child_env
                    .entry("DISPLAY".to_owned())
                    .or_insert_with(|| ":0".to_owned());
                child_env.insert(PASSPHRASE_VARIABLE.to_owned(), passphrase.to_owned());
                script = Some(created);
            }
            let result = self
                .keygen_and_install(
                    spec,
                    &resolved,
                    &dir,
                    &staging,
                    child_env,
                    args.clone(),
                    passphrase.is_some(),
                    opts,
                )
                .await;
            if let Some(mut script) = script {
                script.dispose();
            }
            match result {
                Ok(Some(info)) => return Ok(info),
                Ok(None) if attempts < MAX_PROTECTED_ATTEMPTS => {}
                Ok(None) => {
                    return Err(AppError::new(
                        ErrorCode::Io,
                        Message::new(
                            "error.ssh.notProtected",
                            "ssh-keygen did not protect the key with the passphrase.",
                        ),
                    )
                    .with_path(&final_path));
                }
                Err(e) => return Err(e),
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the second half of `generate`, split off so the askpass script is disposed on every path"
    )]
    async fn keygen_and_install(
        &self,
        spec: &SshKeySpec,
        resolved: &ResolvedKeySpec,
        dir: &str,
        staging: &str,
        child_env: BTreeMap<String, String>,
        args: Vec<String>,
        protected: bool,
        opts: &CallOptions,
    ) -> Result<Option<SshKeyInfo>> {
        let fs = self.deps.fs.as_ref();
        let platform = self.deps.env.platform();
        let final_path = join_native(platform, &[dir, &resolved.name]);
        let final_pub = format!("{final_path}.pub");
        let staging_pub = format!("{staging}.pub");
        let none = CallOptions::default();
        let once = RemoveOptions { recursive: false };
        let cleanup = || async {
            for p in [staging, staging_pub.as_str()] {
                let _ = fs.remove(Path::new(p), &once, &none).await;
            }
        };
        let program = self.opts.ssh_keygen.as_deref().unwrap_or("ssh-keygen");
        let run = run_to_completion(
            RunSpec {
                spawner: self.deps.spawner.as_ref(),
                clock: self.deps.clock.as_deref(),
                executable: program,
                args: args.clone(),
                env: child_env,
                cwd: None,
                stdin: Some(Vec::new()),
            },
            opts,
        )
        .await;
        let run = match run {
            Ok(run) => run,
            Err(e) => {
                cleanup().await;
                return Err(e);
            }
        };
        if run.code != Some(0) {
            cleanup().await;
            return Err(failure("ssh-keygen", &run, &args));
        }
        if protected {
            let unprotected = match fs.read_text(Path::new(staging), &none).await {
                Ok(text) => is_private_key_encrypted(&text) == Some(false),
                Err(_) => false,
            };
            if unprotected {
                cleanup().await;
                return Ok(None);
            }
        }
        // Under `overwrite`, the existing pair is set aside first and put back on any failure,
        // so the user never ends up with neither the old key nor the new one.
        let mut backups: Vec<(String, String)> = Vec::new();
        if spec.overwrite {
            for (original, suffix) in [(&final_path, ""), (&final_pub, ".pub")] {
                let backup = format!("{staging}.old{suffix}");
                let set = match fs.stat(Path::new(original), &none).await {
                    Err(e) => Err(e),
                    Ok(None) => Ok(false),
                    Ok(Some(_)) => fs
                        .rename(Path::new(original), Path::new(&backup), &none)
                        .await
                        .map(|()| true),
                };
                match set {
                    Ok(true) => backups.push((backup, original.clone())),
                    Ok(false) => {}
                    Err(e) => {
                        restore(fs, backups).await;
                        cleanup().await;
                        return Err(e);
                    }
                }
            }
        }
        if let Err(e) = fs
            .rename(Path::new(staging), Path::new(&final_path), &none)
            .await
        {
            restore(fs, backups).await;
            cleanup().await;
            return Err(e);
        }
        if let Err(e) = fs
            .rename(Path::new(&staging_pub), Path::new(&final_pub), &none)
            .await
        {
            // Do not leave a private key without its public half behind.
            let _ = fs.remove(Path::new(&final_path), &once, &none).await;
            restore(fs, backups).await;
            cleanup().await;
            return Err(e);
        }
        for (backup, _) in &backups {
            let _ = fs.remove(Path::new(backup), &once, &none).await;
        }
        describe_key(fs, platform, dir, &resolved.name, &none)
            .await?
            .map(Some)
            .ok_or_else(|| {
                AppError::new(
                    ErrorCode::Io,
                    Message::new(
                        "error.ssh.noKey",
                        "ssh-keygen did not produce a readable key.",
                    ),
                )
                .with_path(&final_pub)
            })
    }

    /// Looks for running SSH agents: `SSH_AUTH_SOCK` agents everywhere, the Windows OpenSSH
    /// agent (service or named pipe) and Pageant on Windows. Never fails because an agent is
    /// missing.
    ///
    /// # Errors
    ///
    /// Only `Cancelled` / `Timeout`.
    pub async fn agent_status(&self, opts: &CallOptions) -> Result<SshAgentStatus> {
        opts.cancel.check()?;
        let env = self.deps.env.as_ref();
        let platform = env.platform();
        let mut agents = Vec::new();
        match env.get("SSH_AUTH_SOCK").filter(|s| !s.is_empty()) {
            Some(sock) => {
                let kind = if platform == Platform::Win32 {
                    SshAgentKind::WindowsOpenssh
                } else {
                    SshAgentKind::SshAgent
                };
                agents.push(self.socket_agent(sock, kind, opts).await?);
            }
            None if platform == Platform::Win32 => {
                agents.push(self.windows_openssh(opts).await?);
            }
            None => {}
        }
        let uses_plink = env.get("GIT_SSH").is_some_and(|s| is_plink(&s));
        if platform == Platform::Win32
            && let Some(pageant) = self.pageant(opts).await?
        {
            agents.push(pageant);
        }
        let available = agents.iter().any(|a| a.running);
        Ok(SshAgentStatus {
            platform,
            agents,
            available,
            git_ssh_command: env.get("GIT_SSH_COMMAND").filter(|c| !c.is_empty()),
            uses_plink,
        })
    }

    async fn run(&self, executable: &str, args: &[&str], opts: &CallOptions) -> Result<Captured> {
        let mut env = self.deps.env.inherited().clone();
        env.insert("LC_ALL".to_owned(), "C".to_owned());
        run_to_completion(
            RunSpec {
                spawner: self.deps.spawner.as_ref(),
                clock: self.deps.clock.as_deref(),
                executable,
                args: args.iter().map(|a| (*a).to_owned()).collect(),
                env,
                cwd: None,
                stdin: Some(Vec::new()),
            },
            opts,
        )
        .await
    }

    /// `ssh-add -l`. A failure to start other than `NotFound` is an error.
    async fn list_agent(&self, opts: &CallOptions) -> Result<AgentList> {
        let program = self.opts.ssh_add.as_deref().unwrap_or("ssh-add");
        match self.run(program, &["-l", "-E", "sha256"], opts).await {
            Err(e) if e.code() == ErrorCode::NotFound => Ok(AgentList::Unknown),
            Err(e) => Err(e),
            Ok(run) => Ok(match run.code {
                Some(0) => AgentList::Keys(parse_agent_list(&run.stdout)),
                // Agent reachable, no identities.
                Some(1) => AgentList::Keys(Vec::new()),
                _ => AgentList::NoAgent,
            }),
        }
    }

    async fn socket_agent(
        &self,
        socket: String,
        kind: SshAgentKind,
        opts: &CallOptions,
    ) -> Result<SshAgentInfo> {
        let exists = match self.deps.fs.stat(Path::new(&socket), opts).await {
            Err(e) if is_stop(e.code()) => return Err(e),
            Err(_) => false,
            Ok(stat) => stat.is_some(),
        };
        let info = |running: bool, keys: Option<Vec<AgentKey>>| SshAgentInfo {
            kind,
            running,
            socket: Some(socket.clone()),
            keys,
            service: None,
        };
        if !exists && self.deps.env.platform() != Platform::Win32 {
            return Ok(info(false, None));
        }
        match self.list_agent(opts).await {
            Err(e) if is_stop(e.code()) => Err(e),
            Err(_) | Ok(AgentList::Unknown) => Ok(info(exists, None)),
            Ok(AgentList::NoAgent) => Ok(info(false, None)),
            Ok(AgentList::Keys(keys)) => Ok(info(true, Some(keys))),
        }
    }

    async fn windows_openssh(&self, opts: &CallOptions) -> Result<SshAgentInfo> {
        let listed = match self.list_agent(opts).await {
            Err(e) if is_stop(e.code()) => return Err(e),
            // Any other failure to run ssh-add leaves the identities unknown; not an error.
            Err(_) => AgentList::Unknown,
            Ok(listed) => listed,
        };
        let service = self.service_state(opts).await?;
        let kind = SshAgentKind::WindowsOpenssh;
        Ok(match listed {
            AgentList::Keys(keys) => SshAgentInfo {
                kind,
                running: true,
                socket: None,
                keys: Some(keys),
                service: Some(service),
            },
            // Unknown: ssh-add is missing, so the service state is all there is; NoAgent:
            // nothing answered.
            other => SshAgentInfo {
                kind,
                running: matches!(other, AgentList::Unknown) && service == ServiceState::Running,
                socket: None,
                keys: None,
                service: Some(service),
            },
        })
    }

    async fn service_state(&self, opts: &CallOptions) -> Result<ServiceState> {
        let run = match self.run("sc.exe", &["query", "ssh-agent"], opts).await {
            Ok(run) => run,
            Err(e) if is_stop(e.code()) => return Err(e),
            Err(_) => return Ok(ServiceState::Unknown),
        };
        let out = format!("{}{}", run.stdout, run.stderr);
        if service_state_is(&out, &["running"]) {
            return Ok(ServiceState::Running);
        }
        if service_state_is(&out, &["stopped", "stop_pending", "paused"]) {
            return Ok(ServiceState::Stopped);
        }
        let lower = out.to_lowercase();
        if lower.contains("1060") || lower.contains("does not exist") {
            return Ok(ServiceState::NotInstalled);
        }
        Ok(ServiceState::Unknown)
    }

    async fn pageant(&self, opts: &CallOptions) -> Result<Option<SshAgentInfo>> {
        let args = ["/FI", "IMAGENAME eq pageant.exe", "/FO", "CSV", "/NH"];
        let run = match self.run("tasklist.exe", &args, opts).await {
            Ok(run) => run,
            Err(e) if is_stop(e.code()) => return Err(e),
            Err(_) => return Ok(None),
        };
        Ok(run
            .stdout
            .to_lowercase()
            .contains("\"pageant.exe\"")
            .then_some(SshAgentInfo {
                kind: SshAgentKind::Pageant,
                running: true,
                socket: None,
                keys: None,
                service: None,
            }))
    }
}

#[cfg(test)]
#[path = "ssh_key_service_tests.rs"]
mod tests;

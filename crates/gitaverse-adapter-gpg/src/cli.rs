//! [`GpgPort`] over the `gpg` command line, run through a [`ProcessSpawnerPort`]. Port of
//! `packages/adapter-gpg/src/gpg-cli.ts`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use futures_lite::StreamExt as _;
use futures_lite::future::zip;
use gitaverse_kernel::{
    AppError, BoxFuture, BoxStream, CallOptions, CancellationToken, ErrorCode, Message, Result,
    TimerSource,
};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, EnvPort, GpgKey, GpgKeySpec, GpgPort, KillMode, Platform,
    ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};

use crate::colons::parse_colons;
use crate::js::{decode_utf8, is_js_whitespace, js_trim};
use crate::params::render_key_parameters;

/// Stdout kept per gpg run; more makes the call fail (`Io`) instead of exhausting memory.
pub const MAX_STDOUT_BYTES: usize = 64 * 1024 * 1024;
/// Stderr kept per gpg run (its last bytes).
pub const MAX_STDERR_BYTES: usize = 256 * 1024;

/// Options of [`GpgCli`].
#[derive(Clone, Default)]
pub struct GpgCliOptions {
    /// Executable name or absolute path; default `gpg`.
    pub program: Option<PathBuf>,
    /// Keyring directory, passed as `GNUPGHOME` to the child. `None`: gpg's own default (or an
    /// inherited `GNUPGHOME`).
    pub home_dir: Option<PathBuf>,
    /// Clock used to enforce [`CallOptions::timeout`] (the call then fails with `Timeout`).
    /// Without a clock the timeout is handed to the spawner, whose kill surfaces as `Io`. Hosts
    /// should pass their `ClockPort`.
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for GpgCliOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpgCliOptions")
            .field("program", &self.program)
            .field("home_dir", &self.home_dir)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

/// Variables this adapter sets itself; inherited values (any casing on Windows) are replaced.
const LC_ALL: &str = "LC_ALL";
const GNUPGHOME: &str = "GNUPGHOME";

struct Captured {
    stdout: String,
    stderr: String,
}

fn io_error(key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::Io, Message::new(key, fallback))
}

/// Kills the child's process tree when a run future is dropped before the child ended.
struct KillOnDrop {
    control: Arc<dyn ChildControl>,
    armed: bool,
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.control.kill(KillMode::Tree);
        }
    }
}

/// Reads stdout up to `limit` bytes; past it, kills the child and discards the rest.
async fn drain_stdout(
    mut stream: BoxStream<'static, Vec<u8>>,
    limit: usize,
    control: &dyn ChildControl,
) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    let mut overflow = false;
    while let Some(chunk) = stream.next().await {
        if overflow {
            continue;
        }
        if bytes.len() + chunk.len() > limit {
            overflow = true;
            bytes = Vec::new();
            control.kill(KillMode::Tree);
            continue;
        }
        bytes.extend_from_slice(&chunk);
    }
    (bytes, overflow)
}

/// Reads stderr to its end, keeping only the last `limit` bytes.
async fn drain_tail(mut stream: BoxStream<'static, Vec<u8>>, limit: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > limit.saturating_mul(2) {
            bytes.drain(..bytes.len() - limit);
        }
    }
    if bytes.len() > limit {
        bytes.drain(..bytes.len() - limit);
    }
    bytes
}

/// `/no secret key|secret key not available/i`.
fn says_no_secret_key(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("no secret key") || lower.contains("secret key not available")
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The fingerprint of `/^\[GNUPG:\] KEY_CREATED \S+ ([0-9A-Fa-f]{16,64})\b/m` in the status
/// output of `--gen-key --status-fd 1`.
fn created_fingerprint(status: &str) -> Option<&str> {
    status
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .find_map(|line| {
            let rest = line.strip_prefix("[GNUPG:] KEY_CREATED ")?;
            let kind_len = rest.find(is_js_whitespace).unwrap_or(rest.len());
            if kind_len == 0 {
                return None;
            }
            let after = rest.get(kind_len..)?.strip_prefix(' ')?;
            let hex_len = after.bytes().take_while(u8::is_ascii_hexdigit).count();
            let boundary = after
                .as_bytes()
                .get(hex_len)
                .is_none_or(|b| !is_word_byte(*b));
            ((16..=64).contains(&hex_len) && boundary)
                .then(|| after.get(..hex_len))
                .flatten()
        })
}

/// The version of the first line of `gpg --version`: the token after `gpg (GnuPG) `
/// (`/^gpg(?:\.exe)?\s+\([^)]*\)\s+(\S+)/i`), or else the whole trimmed line.
fn parse_version(stdout: &str) -> Result<String> {
    let first = stdout.split('\n').next().unwrap_or("");
    let first = first.strip_suffix('\r').unwrap_or(first);
    let matched = (|| {
        let lower = first.get(..3)?;
        if !lower.eq_ignore_ascii_case("gpg") {
            return None;
        }
        let mut rest = first.get(3..)?;
        if rest
            .get(..4)
            .is_some_and(|e| e.eq_ignore_ascii_case(".exe"))
            && rest
                .get(4..)
                .is_some_and(|r| r.starts_with(is_js_whitespace))
        {
            rest = rest.get(4..)?;
        }
        let rest = rest.strip_prefix(is_js_whitespace)?;
        let rest = rest.trim_start_matches(is_js_whitespace);
        let rest = rest.strip_prefix('(')?;
        let rest = rest.get(rest.find(')')? + 1..)?;
        let rest = rest.strip_prefix(is_js_whitespace)?;
        let rest = rest.trim_start_matches(is_js_whitespace);
        let end = rest.find(is_js_whitespace).unwrap_or(rest.len());
        rest.get(..end).filter(|v| !v.is_empty())
    })();
    let version = matched.unwrap_or_else(|| js_trim(first));
    if version.is_empty() {
        return Err(AppError::new(
            ErrorCode::ParseError,
            Message::new("error.gpg.version", "Unexpected output of gpg --version."),
        ));
    }
    Ok(version.to_owned())
}

/// [`GpgPort`] over the `gpg` command line.
///
/// Every call spawns `gpg` with `--batch --no-tty` through the [`ProcessSpawnerPort`]; the
/// child environment is the host's inherited environment ([`EnvPort::inherited`]) plus
/// `LC_ALL=C` (stable messages) and, only when `home_dir` is set, `GNUPGHOME`. Key parameters
/// (including a passphrase) travel on stdin, never in argv or the environment.
///
/// Cancellation: `opts.cancel` kills the running gpg (through the spawner) and the call fails
/// with `Cancelled` (or the `Timeout` the cancellation reason carries). `opts.timeout` bounds
/// each gpg invocation separately (`generate_key` runs two) and fails with `Timeout` when a
/// clock was injected. Dropping a call's future kills its gpg process tree.
pub struct GpgCli {
    spawner: Arc<dyn ProcessSpawnerPort>,
    env: Arc<dyn EnvPort>,
    program: PathBuf,
    home_dir: Option<PathBuf>,
    clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for GpgCli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpgCli")
            .field("program", &self.program)
            .field("home_dir", &self.home_dir)
            .field("clock", &self.clock.is_some())
            .finish_non_exhaustive()
    }
}

impl GpgCli {
    /// A gpg adapter spawning through `spawner`, with the child environment built from `env`.
    pub fn new(
        spawner: Arc<dyn ProcessSpawnerPort>,
        env: Arc<dyn EnvPort>,
        opts: GpgCliOptions,
    ) -> Self {
        Self {
            spawner,
            env,
            program: opts.program.unwrap_or_else(|| PathBuf::from("gpg")),
            home_dir: opts.home_dir,
            clock: opts.clock,
        }
    }

    /// The secret keys of the keyring.
    ///
    /// # Errors
    ///
    /// `NotFound` when gpg is missing, `Io` when it fails, `ParseError` for an unexpected
    /// listing, `Cancelled`/`Timeout`.
    pub async fn list_secret_keys(&self, opts: &CallOptions) -> Result<Vec<GpgKey>> {
        self.list(None, opts).await
    }

    /// Generates a key (parameters on stdin), then lists and returns it.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an unusable spec (nothing is spawned), `NotFound` when gpg is
    /// missing, `Io` when gpg fails or does not report the new key, `Cancelled`/`Timeout`.
    pub async fn generate_key(&self, spec: &GpgKeySpec, opts: &CallOptions) -> Result<GpgKey> {
        let params = render_key_parameters(spec)?;
        let mut args: Vec<String> = ["--batch", "--no-tty", "--status-fd", "1"]
            .map(str::to_owned)
            .into();
        if spec.passphrase.is_some() {
            args.extend(["--pinentry-mode".to_owned(), "loopback".to_owned()]);
        }
        args.push("--gen-key".to_owned());
        let run = self
            .run(&args, opts, Some(params.into_bytes()), false)
            .await?;
        let Some(fingerprint) = created_fingerprint(&run.stdout) else {
            return Err(io_error(
                "error.gpg.noKeyCreated",
                "gpg did not report a created key.",
            )
            .with_command(&args)
            .with_stderr_tail(&run.stderr));
        };
        let listed = self.list(Some(fingerprint), opts).await?;
        listed
            .into_iter()
            .find(|k| k.fingerprint.eq_ignore_ascii_case(fingerprint))
            .ok_or_else(|| {
                io_error(
                    "error.gpg.keyMissing",
                    "The generated key was not found in the keyring.",
                )
                .with_detail("fingerprint", fingerprint)
            })
    }

    /// The gpg version (`2.4.4`), or `None` when gpg is not installed.
    ///
    /// # Errors
    ///
    /// `Io` when gpg exists but fails, `ParseError` for empty output, `Cancelled`/`Timeout`.
    pub async fn version(&self, opts: &CallOptions) -> Result<Option<String>> {
        match self.run(&["--version".to_owned()], opts, None, false).await {
            Ok(run) => parse_version(&run.stdout).map(Some),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn list(&self, fingerprint: Option<&str>, opts: &CallOptions) -> Result<Vec<GpgKey>> {
        let mut args: Vec<String> = [
            "--batch",
            "--no-tty",
            "--with-colons",
            "--fixed-list-mode",
            "--fingerprint",
            "--list-secret-keys",
        ]
        .map(str::to_owned)
        .into();
        if let Some(f) = fingerprint {
            args.push(f.to_owned());
        }
        let run = self.run(&args, opts, None, true).await?;
        parse_colons(&run.stdout)
    }

    /// The inherited environment with this adapter's own variables replaced, whatever their
    /// case on Windows.
    fn child_env(&self) -> Result<BTreeMap<String, String>> {
        let home = match &self.home_dir {
            None => None,
            Some(dir) => Some(dir.to_str().map(str::to_owned).ok_or_else(|| {
                AppError::new(
                    ErrorCode::InvalidArgument,
                    Message::new(
                        "error.gpg.homeDir",
                        "The GnuPG home directory path is not valid Unicode.",
                    ),
                )
                .with_path(dir.to_string_lossy())
            })?),
        };
        let fold_case = self.env.platform() == Platform::Win32;
        let is_own = |name: &str| {
            let name = if fold_case {
                name.to_uppercase()
            } else {
                name.to_owned()
            };
            name == LC_ALL || (home.is_some() && name == GNUPGHOME)
        };
        let mut env: BTreeMap<String, String> = self
            .env
            .inherited()
            .iter()
            .filter(|(k, _)| !is_own(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        env.insert(LC_ALL.to_owned(), "C".to_owned());
        if let Some(home) = home {
            env.insert(GNUPGHOME.to_owned(), home);
        }
        Ok(env)
    }

    /// Runs gpg to completion under the caller's token and, with a clock, its deadline.
    /// `empty_keyring_ok` maps the exit status old gpg versions use for "no secret keys" to
    /// success.
    async fn run(
        &self,
        args: &[String],
        opts: &CallOptions,
        stdin: Option<Vec<u8>>,
        empty_keyring_ok: bool,
    ) -> Result<Captured> {
        let deadline = match (&self.clock, opts.timeout) {
            (Some(clock), Some(timeout)) => {
                Some(CancellationToken::with_timeout(clock.as_ref(), timeout))
            }
            _ => None,
        };
        let linked = match &deadline {
            Some(d) => CancellationToken::linked(&[&opts.cancel, d.token()]),
            None => CancellationToken::linked(&[&opts.cancel]),
        };
        let child_opts = CallOptions {
            cancel: linked.token().clone(),
            priority: opts.priority,
            timeout: if deadline.is_some() {
                None
            } else {
                opts.timeout
            },
            correlation_id: opts.correlation_id.clone(),
        };
        let result = self
            .capture(args, &child_opts, stdin, empty_keyring_ok)
            .await;
        drop(linked);
        drop(deadline);
        result
    }

    async fn capture(
        &self,
        args: &[String],
        opts: &CallOptions,
        stdin: Option<Vec<u8>>,
        empty_keyring_ok: bool,
    ) -> Result<Captured> {
        opts.cancel.check()?;
        let spec = ProcessSpec {
            executable: self.program.clone(),
            args: args.to_vec(),
            cwd: None,
            env: self.child_env()?,
            stdin: stdin.map_or(ProcessStdin::Ignore, ProcessStdin::Bytes),
            windows_hide: Some(true),
        };
        let child = match self.spawner.spawn(&spec, opts) {
            Ok(child) => child,
            Err(e) => {
                return Err(match e.code() {
                    ErrorCode::NotFound | ErrorCode::Cancelled | ErrorCode::Timeout => e,
                    _ => io_error("error.gpg.spawn", "Could not start gpg.")
                        .with_command(args)
                        .with_cause(&e),
                });
            }
        };
        let ChildProcessHandle {
            stdout,
            stderr,
            exit,
            control,
            ..
        } = child;
        let mut guard = KillOnDrop {
            control: Arc::clone(&control),
            armed: true,
        };
        let ((out, overflow), (err, status)) = zip(
            drain_stdout(stdout, MAX_STDOUT_BYTES, control.as_ref()),
            zip(drain_tail(stderr, MAX_STDERR_BYTES), exit),
        )
        .await;
        guard.armed = false;
        if let Some(reason) = opts.cancel.reason() {
            return Err(reason);
        }
        if overflow {
            return Err(io_error(
                "error.gpg.tooMuchOutput",
                "gpg produced too much output.",
            ));
        }
        let captured = Captured {
            stdout: decode_utf8(&out),
            stderr: decode_utf8(&err),
        };
        if status.code == Some(0) {
            return Ok(captured);
        }
        if empty_keyring_ok
            && js_trim(&captured.stdout).is_empty()
            && says_no_secret_key(&captured.stderr)
        {
            return Ok(captured);
        }
        tracing::debug!(
            exit_code = status.code,
            signal = status.signal.as_deref(),
            "gpg failed"
        );
        let mut error = io_error("error.gpg.failed", "gpg failed.");
        if let Some(code) = status.code {
            error = error.with_exit_code(code);
        }
        if let Some(signal) = status.signal {
            error = error.with_detail("signal", signal);
        }
        Err(error.with_command(args).with_stderr_tail(&captured.stderr))
    }
}

impl GpgPort for GpgCli {
    fn list_secret_keys<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<GpgKey>>> {
        Box::pin(GpgCli::list_secret_keys(self, opts))
    }

    fn generate_key<'a>(
        &'a self,
        spec: &'a GpgKeySpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GpgKey>> {
        Box::pin(GpgCli::generate_key(self, spec, opts))
    }

    fn version<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(GpgCli::version(self, opts))
    }
}

#[cfg(test)]
mod tests;

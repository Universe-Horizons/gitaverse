//! `ConfigCli`: [`ConfigPort`] over `git config` (`--list -z --show-scope --show-origin`,
//! `--get`, scoped `set` and `--unset-all`). Port of `read/config.ts`.

use std::sync::Arc;

use gitaverse_domain::{ConfigEntry, ConfigScope as EntryScope, RepositoryInfo};
use gitaverse_git_parsers::ConfigListParser;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{ConfigPort, ConfigScope};

use crate::internal::{
    ReadContext, aborted_result, decode_text, read_command, run_git, valid_config_key,
    write_command,
};
use crate::read_engine_error;

/// A missing system or global file is an empty scope, not a failure.
const UNREADABLE_FILE: &str = "unable to read config file";

/// Key names that hold credentials; their values must never travel in argv
/// (`(?:password|passwd|token|secret|^credential\.(?:.*\.)?(?:username|helper))$`, case
/// insensitive).
fn is_credential_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if ["password", "passwd", "token", "secret"]
        .iter()
        .any(|s| lower.ends_with(s))
    {
        return true;
    }
    lower.strip_prefix("credential.").is_some_and(|rest| {
        ["username", "helper"]
            .iter()
            .any(|n| rest == *n || rest.ends_with(&format!(".{n}")))
    })
}

fn scope_flag(scope: ConfigScope) -> &'static str {
    match scope {
        ConfigScope::Local => "--local",
        ConfigScope::Global => "--global",
        ConfigScope::Worktree => "--worktree",
    }
}

/// A locked config file is an I/O condition for this port, not a locked index.
fn locked_as_io(e: AppError) -> AppError {
    if e.code() != ErrorCode::IndexLocked {
        return e;
    }
    let mut io = AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.readEngine.config.locked",
            "The configuration file is locked by another process.",
        ),
    )
    .retryable(true)
    .with_cause(&e);
    let d = e.details();
    if let Some(code) = d.exit_code() {
        io = io.with_exit_code(code);
    }
    if let Some(tail) = d.stderr_tail() {
        io = io.with_stderr_tail(tail);
    }
    if let Some(version) = d.git_version() {
        io = io.with_git_version(version);
    }
    if let Some(command) = d.command() {
        io = io.with_command(command);
    }
    if let Some(path) = d.path() {
        io = io.with_path(path);
    }
    for (k, v) in d.extra() {
        io = io.with_detail(k.clone(), v.clone());
    }
    io
}

/// Git configuration.
///
/// - `list(repo)`: every entry with scope and origin. The `command` scope (the engine's own
///   pinned `-c` overrides) is dropped. `list(None)` reads `--system` and `--global` separately
///   (a missing file is an empty scope), so a repository around the process's working
///   directory can never leak in.
/// - `get`: `config -z --get` (last value wins; exit 1 is `None`).
/// - `set`/`unset`: `config --local|--global|--worktree [--unset-all]`; a locked config file is
///   `Io`; unsetting a missing key succeeds. Keys that look like credentials are refused
///   (`InvalidArgument`), and the builder refuses any credential-looking value in argv.
pub(crate) struct ConfigCli {
    ctx: Arc<ReadContext>,
}

impl ConfigCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }

    async fn list_impl(
        &self,
        repo: Option<&RepositoryInfo>,
        opts: &CallOptions,
    ) -> Result<Vec<ConfigEntry>> {
        aborted_result(opts)?;
        if let Some(repo) = repo {
            return self.list_scope(Some(repo), None, opts).await;
        }
        let mut entries = self.list_scope(None, Some("--system"), opts).await?;
        entries.extend(self.list_scope(None, Some("--global"), opts).await?);
        Ok(entries)
    }

    async fn get_impl(
        &self,
        repo: &RepositoryInfo,
        key: &str,
        opts: &CallOptions,
    ) -> Result<Option<String>> {
        aborted_result(opts)?;
        valid_config_key(key)?;
        let b = read_command(&self.ctx, Some(repo))
            .sub("config")
            .flag("-z")
            .flag("--get")
            .arg(key)
            .expect_exit(&[0, 1]);
        let run = run_git(&self.ctx, &b, opts).await?;
        if run.exit_code == 1 {
            return Ok(None);
        }
        let text = decode_text(&run.stdout);
        Ok(Some(match text.strip_suffix('\0') {
            Some(value) => value.to_owned(),
            None => text,
        }))
    }

    async fn set_impl(
        &self,
        repo: &RepositoryInfo,
        key: &str,
        value: &str,
        scope: ConfigScope,
        opts: &CallOptions,
    ) -> Result<()> {
        aborted_result(opts)?;
        check_write(key)?;
        if value.contains('\0') {
            return Err(read_engine_error!(
                ErrorCode::InvalidArgument,
                "config.value",
                "A configuration value must not contain NUL."
            ));
        }
        let b = write_command(&self.ctx, Some(repo))
            .sub("config")
            .flag(scope_flag(scope))
            .arg(key)
            .arg(value);
        run_git(&self.ctx, &b, opts)
            .await
            .map(|_| ())
            .map_err(locked_as_io)
    }

    async fn unset_impl(
        &self,
        repo: &RepositoryInfo,
        key: &str,
        scope: ConfigScope,
        opts: &CallOptions,
    ) -> Result<()> {
        aborted_result(opts)?;
        check_write(key)?;
        let b = write_command(&self.ctx, Some(repo))
            .sub("config")
            .flag(scope_flag(scope))
            .flag("--unset-all")
            .arg(key)
            // 5: the key was not set, which is what the caller wants.
            .expect_exit(&[0, 5]);
        run_git(&self.ctx, &b, opts)
            .await
            .map(|_| ())
            .map_err(locked_as_io)
    }

    async fn list_scope(
        &self,
        repo: Option<&RepositoryInfo>,
        scope: Option<&'static str>,
        opts: &CallOptions,
    ) -> Result<Vec<ConfigEntry>> {
        let mut b = read_command(&self.ctx, repo).sub("config");
        if let Some(scope) = scope {
            b = b.flag(scope).expect_exit(&[0, 128]);
        }
        b = b
            .flag("--list")
            .flag("-z")
            .flag("--show-scope")
            .flag("--show-origin");
        let run = run_git(&self.ctx, &b, opts).await?;
        if run.exit_code != 0 {
            if run.stderr.contains(UNREADABLE_FILE) {
                return Ok(Vec::new());
            }
            // The error model keeps at most 4 KB of stderr (architecture.md §10).
            return Err(AppError::new(
                ErrorCode::GitFailed,
                Message::new("error.readEngine.config.list", "git config failed."),
            )
            .with_exit_code(run.exit_code)
            .with_stderr_tail(&run.stderr));
        }
        let parsed = ConfigListParser::new().parse_all(&run.stdout)?;
        Ok(parsed
            .into_iter()
            .filter(|e| e.scope != EntryScope::Command)
            .collect())
    }
}

/// The checks of a write: a valid key that does not look like a credential. (TypeScript also
/// refuses an unknown scope; the Rust scope is an enum.)
fn check_write(key: &str) -> Result<()> {
    valid_config_key(key)?;
    if is_credential_key(key) {
        return Err(read_engine_error!(
            ErrorCode::InvalidArgument,
            "config.credential",
            "Credential settings are not written through the configuration port."
        ));
    }
    Ok(())
}

impl ConfigPort for ConfigCli {
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        Box::pin(self.list_impl(repo, opts))
    }

    fn get<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(self.get_impl(repo, key, opts))
    }

    fn set<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.set_impl(repo, key, value, scope, opts))
    }

    fn unset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.unset_impl(repo, key, scope, opts))
    }
}

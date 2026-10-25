//! [`GitCommand`]: the fully resolved description of one git invocation, and the run-time
//! validation the executor applies to every command it receives. Port of
//! `command/git-command.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use gitaverse_kernel::{AppError, ErrorCode, Message, MessageParam, Result, redact};
use gitaverse_ports::Platform;
use serde::{Deserialize, Serialize};

use super::config_keys::{PINNED_CONFIG, is_allowed_config_key};
use super::env::{EnvPolicy, PINNED_ENV, READ_ONLY_ENV, TRACE_ENV, is_allowlisted_env_key};
use super::subcommands::{
    forbidden_options_for, is_git_subcommand, option_name_of, subcommand_tokens,
};

/// What happens when the caller cancels a command that is already running (architecture.md
/// §12). A queued command is always dropped without spawning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CancelMode {
    /// The process tree is killed and the call returns `Cancelled` (reads, network).
    #[serde(rename = "kill")]
    Kill,
    /// The process gets a graceful termination request; the outcome is `Cancelled` unless it
    /// finished successfully anyway.
    #[serde(rename = "cooperative")]
    Cooperative,
    /// The process runs to completion and the call returns its real outcome (local writes:
    /// interrupting them could leave the repository half-updated).
    #[serde(rename = "queued-only")]
    QueuedOnly,
}

/// One fully built git invocation, produced by
/// [`GitCommandBuilder::build`](crate::GitCommandBuilder::build).
///
/// The fields are public (it is plain data, and tests build tampered commands), so the executor
/// re-validates every command with [`validate_command`] before spawning. `Debug` prints the
/// redacted argv and the environment's names only, never its values or stdin.
#[derive(Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent command flags, as in TypeScript"
)]
pub struct GitCommand {
    /// Absolute path of the git executable.
    pub executable: PathBuf,
    /// Complete argv after the executable.
    pub args: Vec<String>,
    /// Working directory.
    pub cwd: Option<PathBuf>,
    /// Complete child environment (allowlisted inherited ∪ extras ∪ pinned).
    pub env: BTreeMap<String, String>,
    /// Bytes written to stdin, which is then closed.
    pub stdin: Option<Vec<u8>>,
    /// Execution deadline from spawn; `None` for none.
    pub timeout: Option<Duration>,
    /// Exit codes that count as success.
    pub expected_exit: Vec<i32>,
    /// The command only reads (`GIT_OPTIONAL_LOCKS=0`; retried once on `IndexLocked`).
    pub read_only: bool,
    /// `["git", ...args]` with credentials redacted, for logs and error details.
    pub redacted_argv: Vec<String>,
    /// The subcommand (`status`, `stash push`), for metrics, classification and validation.
    pub subcommand: String,
    /// Repository the command runs in (per-repository scheduling quota).
    pub repo_id: Option<String>,
    /// Behaviour when the caller cancels while the process runs.
    pub cancellable: CancelMode,
    /// Stdin stays open for the caller to write (`cat-file --batch-command`).
    pub interactive_stdin: bool,
    /// `--progress` was requested (stderr carries progress lines).
    pub progress: bool,
    /// Names of the variables explicitly passed with `env()` (they bypass the allowlist).
    pub extra_env_keys: Vec<String>,
    /// The installation's trace opt-in was on, so inherited `GIT_TRACE*` variables may be
    /// present and `GIT_TRACE_REDACT=1` must be.
    pub inherit_trace: bool,
    /// `git --version` text of the installation, copied into error details.
    pub git_version: Option<String>,
    /// Set when the builder refused a value; the executor returns it without spawning.
    pub rejected: Option<AppError>,
}

impl fmt::Debug for GitCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitCommand")
            .field("executable", &self.executable)
            .field("redacted_argv", &self.redacted_argv)
            .field("cwd", &self.cwd)
            .field("env_keys", &self.env.keys().collect::<Vec<_>>())
            .field("stdin_len", &self.stdin.as_ref().map(Vec::len))
            .field("timeout", &self.timeout)
            .field("expected_exit", &self.expected_exit)
            .field("read_only", &self.read_only)
            .field("subcommand", &self.subcommand)
            .field("repo_id", &self.repo_id)
            .field("cancellable", &self.cancellable)
            .field("interactive_stdin", &self.interactive_stdin)
            .field("progress", &self.progress)
            .field("extra_env_keys", &self.extra_env_keys)
            .field("inherit_trace", &self.inherit_trace)
            .field("git_version", &self.git_version)
            .field("rejected", &self.rejected.as_ref().map(AppError::code))
            .finish_non_exhaustive()
    }
}

/// `redact` as an owned string.
pub(crate) fn redact_arg(s: &str) -> String {
    redact(s).into_owned()
}

/// True when `s` contains a registered `Secret` or a credential pattern `redact` removes.
pub(crate) fn contains_secret(s: &str) -> bool {
    redact(s) != s
}

/// An `InvalidArgument` error about a git command (`error.gitCommand.<key>`).
pub(crate) fn invalid_command(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> AppError {
    let mut message = Message::new(key, fallback);
    for (name, value) in params {
        message = message.with_param(name, value.clone());
    }
    AppError::new(ErrorCode::InvalidArgument, message)
}

/// Shorthand for a text message parameter.
pub(crate) fn text(value: impl Into<String>) -> MessageParam {
    MessageParam::Text(value.into())
}

/// Re-checks a command at run time (anyone can construct one): it must not be `rejected`; the
/// subcommand must be allowlisted and present in `args`; every `-c` before it pinned or
/// allowlisted; no NUL anywhere; no credential in argv or in extra env values; env keys only
/// from the allowlist, the pinned set or the declared extras; `GIT_TRACE*` only with the trace
/// opt-in, which also requires `GIT_TRACE_REDACT=1`.
///
/// # Errors
///
/// `InvalidArgument` naming the first violation (or the builder's own rejection).
pub fn validate_command(cmd: &GitCommand) -> Result<()> {
    if let Some(rejected) = &cmd.rejected {
        return Err(rejected.clone());
    }
    if !is_git_subcommand(&cmd.subcommand) {
        return Err(invalid_command(
            "error.gitCommand.subcommand",
            "The git subcommand \"{name}\" is not allowed.",
            &[("name", text(cmd.subcommand.as_str()))],
        ));
    }
    let tokens = subcommand_tokens(&cmd.subcommand);
    let Some(sub_at) = find_run(&cmd.args, &tokens) else {
        return Err(invalid_command(
            "error.gitCommand.subcommandMissing",
            "The git arguments do not name the subcommand.",
            &[],
        ));
    };
    validate_global_options(&cmd.args, sub_at)?;
    // Options of the subcommand itself, up to the first positional marker (after it, "-x" is
    // data).
    let forbidden = forbidden_options_for(&cmd.subcommand);
    if !forbidden.is_empty() {
        for a in cmd.args.iter().skip(sub_at + tokens.len()) {
            if a == "--" || a == "--end-of-options" {
                break;
            }
            let name = option_name_of(a);
            if a.starts_with('-') && forbidden.contains(&name) {
                return Err(invalid_command(
                    "error.gitCommand.optionDangerous",
                    "The option {name} is not allowed.",
                    &[("name", text(name))],
                ));
            }
        }
    }
    for a in &cmd.args {
        if a.contains('\0') {
            return Err(invalid_command(
                "error.gitCommand.nul",
                "A git argument contains a NUL character.",
                &[],
            ));
        }
        if contains_secret(a) {
            return Err(invalid_command(
                "error.gitCommand.secretInArgv",
                "A credential must never be passed in git arguments.",
                &[],
            ));
        }
    }
    validate_env(cmd)
}

/// Checks the global options before the subcommand at `sub_at` (the value of a trailing `-c`
/// is read from the full argv, as in TypeScript).
fn validate_global_options(args: &[String], sub_at: usize) -> Result<()> {
    let mut i = 0;
    while i < sub_at {
        let a = args.get(i).map_or("", String::as_str);
        if a == "-c" {
            let kv = args.get(i + 1).map_or("", String::as_str);
            let key = kv.split_once('=').map_or("", |(k, _)| k);
            let pinned = PINNED_CONFIG
                .iter()
                .any(|(k, v)| kv.strip_prefix(k).and_then(|r| r.strip_prefix('=')) == Some(v));
            if !pinned && !is_allowed_config_key(key) {
                let shown = if key.is_empty() { kv } else { key };
                return Err(invalid_command(
                    "error.gitCommand.configKey",
                    "The git configuration key \"{key}\" is not allowed.",
                    &[("key", text(shown))],
                ));
            }
            i += 2;
        } else if a == "--no-pager" || a == "--literal-pathspecs" {
            i += 1;
        } else {
            return Err(invalid_command(
                "error.gitCommand.globalOption",
                "The global git option \"{option}\" is not allowed.",
                &[("option", text(redact_arg(a)))],
            ));
        }
    }
    Ok(())
}

fn validate_env(cmd: &GitCommand) -> Result<()> {
    let extras: BTreeSet<&str> = cmd.extra_env_keys.iter().map(String::as_str).collect();
    let trace = cmd.inherit_trace;
    let (redact_key, redact_value) = TRACE_ENV[0];
    if trace && cmd.env.get(redact_key).map(String::as_str) != Some(redact_value) {
        return Err(invalid_command(
            "error.gitCommand.traceRedact",
            "Git tracing requires GIT_TRACE_REDACT={value}.",
            &[("value", text(redact_value))],
        ));
    }
    let policy = EnvPolicy {
        inherit_trace: trace,
    };
    for (k, v) in &cmd.env {
        if k.contains('\0') || k.contains('=') || v.contains('\0') {
            return Err(invalid_command(
                "error.gitCommand.envSyntax",
                "An environment variable for git is malformed.",
                &[],
            ));
        }
        let pinned = PINNED_ENV.iter().any(|(p, _)| p == k)
            || READ_ONLY_ENV.iter().any(|(p, _)| p == k)
            || (trace && TRACE_ENV.iter().any(|(p, _)| p == k));
        if extras.contains(k.as_str()) {
            if contains_secret(v) {
                return Err(invalid_command(
                    "error.gitCommand.secretInEnv",
                    "A credential must never be passed in the git environment.",
                    &[("name", text(k.as_str()))],
                ));
            }
            continue;
        }
        // The command does not record its platform; a name allowed on either rule set is
        // accepted (Windows matching is the case-insensitive superset of the POSIX one).
        if !pinned
            && !is_allowlisted_env_key(k, Platform::Linux, policy)
            && !is_allowlisted_env_key(k, Platform::Win32, policy)
        {
            return Err(invalid_command(
                "error.gitCommand.envKey",
                "The environment variable {name} may not be passed to git.",
                &[("name", text(k.as_str()))],
            ));
        }
    }
    Ok(())
}

/// Index of the first occurrence of `run` as a contiguous sequence in `args`.
fn find_run(args: &[String], run: &[&str]) -> Option<usize> {
    if run.len() > args.len() {
        return None;
    }
    (0..=args.len() - run.len())
        .find(|&i| args[i..i + run.len()].iter().zip(run).all(|(a, r)| a == r))
}

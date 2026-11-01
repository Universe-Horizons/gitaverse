//! [`GitCommandBuilder`]: immutable, validated construction of git argv and environment
//! (architecture.md §11, coding-standards §7). Port of `command/builder.ts`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::{RefName, RepositoryInfo, Revspec};
use gitaverse_kernel::{AppError, Result, Secret};
use gitaverse_ports::{Pathspec, PathspecMagic, Platform};

use super::config_keys::{PINNED_CONFIG, is_allowed_config_key, is_allowed_config_value};
use super::env::{filter_inherited_env, is_valid_env_name, pinned_env_for, pinned_names};
use super::git_command::{
    CancelMode, GitCommand, contains_secret, invalid_command, redact_arg, text,
};
use super::subcommands::{
    forbidden_options_for, is_git_subcommand, option_name_of, subcommand_tokens,
    supports_end_of_options, supports_literal_pathspecs, supports_pathspec_from_file,
    supports_progress,
};
use crate::locate::GitInstallation;

/// Default execution deadline of a command (from spawn); `progress()` commands have none.
pub const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_millis(120_000);

/// Above this many UTF-16 code units of pathspecs, commands that support it read their
/// pathspecs from stdin (`--pathspec-from-file=- --pathspec-file-nul`): Windows limits a command
/// line to 32 767 characters.
pub const PATHSPEC_ARGV_BUDGET: usize = 24_000;

/// Options the builder manages itself; passing them through `flag`/`opt` is refused.
const MANAGED_OPTIONS: &[&str] = &[
    "--",
    "--end-of-options",
    "--literal-pathspecs",
    "--glob-pathspecs",
    "--noglob-pathspecs",
    "--icase-pathspecs",
    "--pathspec-from-file",
    "--pathspec-file-nul",
    "--progress",
    "--no-pager",
    "--paginate",
];

/// Options that make git run a program or redirect the repository; never allowed.
const DANGEROUS_OPTIONS: &[&str] = &[
    "--upload-pack",
    "--receive-pack",
    "--exec",
    "--config",
    "--config-env",
    "--template",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--super-prefix",
];

/// Control characters other than TAB; never valid in an option or a `-c` value.
fn has_control_char(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{a}'..='\u{1f}' | '\u{7f}'))
}

/// Environment variable names are case-insensitive on Windows.
fn env_key_of(name: &str, platform: Platform) -> String {
    if platform == Platform::Win32 {
        name.to_uppercase()
    } else {
        name.to_owned()
    }
}

fn magic_name(magic: PathspecMagic) -> &'static str {
    match magic {
        PathspecMagic::Literal => "literal",
        PathspecMagic::Glob => "glob",
        PathspecMagic::Exclude => "exclude",
        PathspecMagic::Top => "top",
        PathspecMagic::Icase => "icase",
    }
}

fn render_pathspec(p: &Pathspec, literal_mode: bool) -> String {
    if literal_mode {
        return p.path.clone();
    }
    format!(
        ":({}){}",
        magic_name(p.magic.unwrap_or(PathspecMagic::Literal)),
        p.path
    )
}

/// Validation shared by `flag` and the name of `opt`.
fn check_option(f: &str, what: &'static str) -> Option<AppError> {
    if f.len() < 2 || !f.starts_with('-') || f == "--" {
        return Some(invalid_command(
            "error.gitCommand.optionSyntax",
            "A git {what} must start with \"-\": \"{value}\".",
            &[("what", text(what)), ("value", text(redact_arg(f)))],
        ));
    }
    if has_control_char(f) {
        return Some(invalid_command(
            "error.gitCommand.optionControl",
            "A git {what} contains a control character.",
            &[("what", text(what))],
        ));
    }
    let name = option_name_of(f);
    if MANAGED_OPTIONS.contains(&name) {
        return Some(invalid_command(
            "error.gitCommand.optionManaged",
            "The option {name} is managed by the command builder.",
            &[("name", text(name))],
        ));
    }
    if DANGEROUS_OPTIONS.contains(&name) {
        return Some(invalid_command(
            "error.gitCommand.optionDangerous",
            "The option {name} is not allowed.",
            &[("name", text(name))],
        ));
    }
    if contains_secret(f) {
        return Some(secret_in_argv());
    }
    None
}

fn secret_in_argv() -> AppError {
    invalid_command(
        "error.gitCommand.secretInArgv",
        "A credential must never be passed in git arguments.",
        &[],
    )
}

fn nul_in(what: &'static str) -> AppError {
    invalid_command(
        "error.gitCommand.nul",
        "The {what} contains a NUL character.",
        &[("what", text(what))],
    )
}

fn check_value(value: &str, what: &'static str) -> Option<AppError> {
    if value.contains('\0') {
        return Some(nul_in(what));
    }
    if contains_secret(value) {
        return Some(secret_in_argv());
    }
    None
}

/// The deadline setting of a builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeoutSetting {
    /// [`DEFAULT_GIT_TIMEOUT`], or none for `progress()` commands.
    Default,
    /// No deadline.
    Never,
    /// This deadline.
    After(Duration),
}

#[derive(Clone)]
struct State {
    repo: Option<Arc<RepositoryInfo>>,
    inst: Arc<GitInstallation>,
    sub: Option<String>,
    options: Vec<String>,
    /// The option names in `options` (checked against the subcommand's forbidden set at build).
    option_names: Vec<String>,
    positionals: Vec<String>,
    configs: Vec<(String, String)>,
    pathspecs: Option<Vec<Pathspec>>,
    stdin: Option<Vec<u8>>,
    /// Explicit extras in insertion order (a repeated name replaces the value in place).
    extra_env: Vec<(String, String)>,
    cwd: Option<PathBuf>,
    timeout: TimeoutSetting,
    expected_exit: Vec<i32>,
    read_only: bool,
    progress: bool,
    cancellable: Option<CancelMode>,
    interactive_stdin: bool,
    problem: Option<AppError>,
}

/// Immutable builder of a [`GitCommand`]. Every method returns a new builder; the receiver is
/// never modified, so a partially configured builder can be shared and extended.
///
/// Invariants of every built command:
/// - argv starts with `--no-pager -c core.quotepath=false -c color.ui=never
///   -c i18n.logOutputEncoding=UTF-8`, then `--literal-pathspecs` unless a pathspec asks for
///   magic (or the subcommand refuses it: `check-ignore`), then the allowlisted `-c` overrides, then the subcommand and its options;
/// - revisions, refs and positional arguments follow `--end-of-options` (where the subcommand
///   understands it) and never start with `-` otherwise; pathspecs always follow `--`;
/// - a [`Secret`] (or any registered secret / URL credential) never appears in argv or env;
/// - env = allowlisted inherited variables ∪ explicit extras ∪ `GIT_TERMINAL_PROMPT=0`,
///   `LC_ALL=C`, `GIT_FLUSH=1` (+ `GIT_OPTIONAL_LOCKS=0` for `read_only()`).
///
/// Invalid input does not panic: the first problem is kept and [`build`](Self::build) returns
/// a command whose `rejected` error the executor reports without spawning
/// ([`try_build`](Self::try_build) returns it directly). A `Secret` has no string view, so it
/// can only reach git through [`stdin_secret`](Self::stdin_secret).
#[derive(Clone)]
pub struct GitCommandBuilder {
    s: State,
}

impl std::fmt::Debug for GitCommandBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCommandBuilder")
            .field("sub", &self.s.sub)
            .field("problem", &self.s.problem.as_ref().map(AppError::code))
            .finish_non_exhaustive()
    }
}

impl GitCommandBuilder {
    /// Starts a command for `repo` (`None`: outside any repository) run by `inst`.
    pub fn new(repo: Option<&RepositoryInfo>, inst: &GitInstallation) -> Self {
        Self {
            s: State {
                repo: repo.map(|r| Arc::new(r.clone())),
                inst: Arc::new(inst.clone()),
                sub: None,
                options: Vec::new(),
                option_names: Vec::new(),
                positionals: Vec::new(),
                configs: Vec::new(),
                pathspecs: None,
                stdin: None,
                extra_env: Vec::new(),
                cwd: None,
                timeout: TimeoutSetting::Default,
                expected_exit: vec![0],
                read_only: false,
                progress: false,
                cancellable: None,
                interactive_stdin: false,
                problem: None,
            },
        }
    }

    fn with(&self, patch: impl FnOnce(&mut State)) -> Self {
        let mut s = self.s.clone();
        patch(&mut s);
        Self { s }
    }

    fn fail(&self, problem: AppError) -> Self {
        self.with(|s| {
            if s.problem.is_none() {
                s.problem = Some(problem);
            }
        })
    }

    /// The subcommand (once): a root of [`GIT_SUBCOMMANDS`](crate::GIT_SUBCOMMANDS) or
    /// `<family> <action>` (`stash push`). Anything else is rejected.
    #[must_use]
    pub fn sub(&self, name: &str) -> Self {
        if self.s.sub.is_some() {
            return self.fail(invalid_command(
                "error.gitCommand.subcommandTwice",
                "The git subcommand is already set.",
                &[],
            ));
        }
        if !is_git_subcommand(name) {
            return self.fail(invalid_command(
                "error.gitCommand.subcommand",
                "The git subcommand \"{name}\" is not allowed.",
                &[("name", text(name))],
            ));
        }
        self.with(|s| s.sub = Some(name.to_owned()))
    }

    /// A subcommand option without a separate value (`-z`, `--porcelain=v2`).
    #[must_use]
    pub fn flag(&self, f: &str) -> Self {
        if let Some(problem) = check_option(f, "flag") {
            return self.fail(problem);
        }
        self.with(|s| {
            s.options.push(f.to_owned());
            s.option_names.push(option_name_of(f).to_owned());
        })
    }

    /// An option with a value: `--name=value` for long options, `-n value` for short ones. The
    /// value may start with `-` (it is bound to the option).
    #[must_use]
    pub fn opt(&self, name: &str, value: &str) -> Self {
        let problem = check_option(name, "option")
            .or_else(|| {
                name.contains('=').then(|| {
                    invalid_command(
                        "error.gitCommand.optionName",
                        "An option name must not contain \"=\".",
                        &[],
                    )
                })
            })
            .or_else(|| check_value(value, "option value"));
        if let Some(problem) = problem {
            return self.fail(problem);
        }
        self.with(|s| {
            if name.starts_with("--") {
                s.options.push(format!("{name}={value}"));
            } else {
                s.options.push(name.to_owned());
                s.options.push(value.to_owned());
            }
            s.option_names.push(name.to_owned());
        })
    }

    /// A `-c key=value` override; `key` must be in
    /// [`ALLOWED_CONFIG_KEYS`](crate::ALLOWED_CONFIG_KEYS) (case-insensitively).
    #[must_use]
    pub fn config(&self, key: &str, value: &str) -> Self {
        if !is_allowed_config_key(key) {
            return self.fail(invalid_command(
                "error.gitCommand.configKey",
                "The git configuration key \"{key}\" is not allowed.",
                &[("key", text(key))],
            ));
        }
        let problem = check_value(value, "configuration value")
            .or_else(|| {
                has_control_char(value).then(|| {
                    invalid_command(
                        "error.gitCommand.configControl",
                        "A configuration value contains a control character.",
                        &[],
                    )
                })
            })
            .or_else(|| {
                (!is_allowed_config_value(key, value)).then(|| {
                    invalid_command(
                        "error.gitCommand.configValue",
                        "The value of {key} is not allowed.",
                        &[("key", text(key))],
                    )
                })
            });
        if let Some(problem) = problem {
            return self.fail(problem);
        }
        self.with(|s| s.configs.push((key.to_owned(), value.to_owned())))
    }

    /// A revision (placed after `--end-of-options`). [`Revspec`] already rules out empty,
    /// dash-led and control-character values; credentials are refused here.
    #[must_use]
    pub fn rev(&self, r: &Revspec) -> Self {
        if let Some(problem) = check_value(r.as_str(), "revision") {
            return self.fail(problem);
        }
        self.with(|s| s.positionals.push(r.as_str().to_owned()))
    }

    /// A full reference name (placed after `--end-of-options`); credentials are refused.
    #[must_use]
    pub fn ref_name(&self, r: &RefName) -> Self {
        if let Some(problem) = check_value(r.as_str(), "reference") {
            return self.fail(problem);
        }
        self.with(|s| s.positionals.push(r.as_str().to_owned()))
    }

    /// A positional argument that is neither a revision nor a pathspec (a config key, a
    /// worktree path, a stash message...). Placed after `--end-of-options`; a value starting
    /// with `-` is refused for subcommands that do not understand that marker.
    #[must_use]
    pub fn arg(&self, value: &str) -> Self {
        let problem = check_value(value, "argument").or_else(|| {
            value.is_empty().then(|| {
                invalid_command("error.gitCommand.argEmpty", "A git argument is empty.", &[])
            })
        });
        if let Some(problem) = problem {
            return self.fail(problem);
        }
        self.with(|s| s.positionals.push(value.to_owned()))
    }

    /// Pathspecs, always after `--`. Literal unless one of them asks for magic (then every
    /// pathspec carries explicit magic, `:(literal)` by default). Calling it with an empty list
    /// still emits `--` (to disambiguate revisions from paths). Repeated calls append.
    #[must_use]
    pub fn pathspecs(&self, p: &[Pathspec]) -> Self {
        for spec in p {
            if spec.path.is_empty() {
                return self.fail(invalid_command(
                    "error.gitCommand.pathspecEmpty",
                    "A pathspec is empty.",
                    &[],
                ));
            }
            if spec.path.contains('\0') {
                return self.fail(nul_in("pathspec"));
            }
            if contains_secret(&spec.path) {
                return self.fail(secret_in_argv());
            }
        }
        self.with(|s| {
            s.pathspecs
                .get_or_insert_with(Vec::new)
                .extend_from_slice(p);
        })
    }

    /// Bytes for stdin (a string is UTF-8 encoded).
    #[must_use]
    pub fn stdin(&self, data: impl Into<Vec<u8>>) -> Self {
        let bytes = data.into();
        self.with(|s| s.stdin = Some(bytes))
    }

    /// A [`Secret`] for stdin, UTF-8 encoded. Secrets reach git only this way (or through
    /// askpass).
    #[must_use]
    pub fn stdin_secret(&self, secret: &Secret) -> Self {
        self.stdin(secret.expose().as_bytes())
    }

    /// Extra environment variables (explicit, so they bypass the inherited allowlist — e.g.
    /// `GIT_INDEX_FILE` for the undo backup). Pinned hardening variables cannot be overridden,
    /// and the Anthropic credentials (`gitaverse_kernel::env::SCRUBBED_VARS`) are refused.
    #[must_use]
    pub fn env<K: AsRef<str>, V: AsRef<str>>(&self, extra: &[(K, V)]) -> Self {
        let platform = self.s.inst.platform;
        let pinned: BTreeSet<String> = pinned_names().map(|k| env_key_of(k, platform)).collect();
        let mut next = self.s.extra_env.clone();
        for (k, v) in extra {
            let (k, v) = (k.as_ref(), v.as_ref());
            if !is_valid_env_name(k) {
                return self.fail(invalid_command(
                    "error.gitCommand.envName",
                    "Invalid environment variable name.",
                    &[],
                ));
            }
            if gitaverse_kernel::env::is_scrubbed_var(k) {
                return self.fail(invalid_command(
                    "error.gitCommand.scrubbedEnv",
                    "The environment variable {name} is never passed to git.",
                    &[("name", text(k))],
                ));
            }
            if pinned.contains(&env_key_of(k, platform)) {
                return self.fail(invalid_command(
                    "error.gitCommand.envPinned",
                    "The environment variable {name} is set by the builder.",
                    &[("name", text(k))],
                ));
            }
            if v.contains('\0') {
                return self.fail(invalid_command(
                    "error.gitCommand.envValue",
                    "Invalid value for {name}.",
                    &[("name", text(k))],
                ));
            }
            if contains_secret(v) {
                return self.fail(invalid_command(
                    "error.gitCommand.secretInEnv",
                    "A credential must never be passed in the git environment.",
                    &[("name", text(k))],
                ));
            }
            match next.iter_mut().find(|(name, _)| name == k) {
                Some(slot) => v.clone_into(&mut slot.1),
                None => next.push((k.to_owned(), v.to_owned())),
            }
        }
        self.with(|s| s.extra_env = next)
    }

    /// Working directory (default: the worktree, or the git directory of a bare repository).
    #[must_use]
    pub fn cwd(&self, p: impl Into<PathBuf>) -> Self {
        let p = p.into();
        let bytes = p.as_os_str().as_encoded_bytes();
        if bytes.is_empty() || bytes.contains(&0) {
            return self.fail(invalid_command(
                "error.gitCommand.cwd",
                "Invalid working directory.",
                &[],
            ));
        }
        self.with(|s| s.cwd = Some(p))
    }

    /// Execution deadline from spawn (must be positive).
    #[must_use]
    pub fn timeout(&self, timeout: Duration) -> Self {
        if timeout.is_zero() {
            return self.fail(invalid_command(
                "error.gitCommand.timeout",
                "A timeout must be a positive number of ms.",
                &[],
            ));
        }
        self.with(|s| s.timeout = TimeoutSetting::After(timeout))
    }

    /// No execution deadline (TypeScript `timeout(Infinity)`).
    #[must_use]
    pub fn no_timeout(&self) -> Self {
        self.with(|s| s.timeout = TimeoutSetting::Never)
    }

    /// Exit codes that count as success (replaces the default `[0]`; deduplicated).
    #[must_use]
    pub fn expect_exit(&self, codes: &[i32]) -> Self {
        if codes.is_empty() || codes.iter().any(|c| !(0..=255).contains(c)) {
            return self.fail(invalid_command(
                "error.gitCommand.expectExit",
                "Expected exit codes must be 0..255.",
                &[],
            ));
        }
        let mut unique: Vec<i32> = Vec::with_capacity(codes.len());
        for c in codes {
            if !unique.contains(c) {
                unique.push(*c);
            }
        }
        self.with(|s| s.expected_exit = unique)
    }

    /// The command only reads: `GIT_OPTIONAL_LOCKS=0`, cancellation kills it.
    #[must_use]
    pub fn read_only(&self) -> Self {
        self.with(|s| s.read_only = true)
    }

    /// Requests `--progress` output on stderr and lifts the default timeout.
    #[must_use]
    pub fn progress(&self) -> Self {
        self.with(|s| s.progress = true)
    }

    /// Overrides the cancellation class (default `Kill` for reads, `QueuedOnly` otherwise).
    #[must_use]
    pub fn cancellable(&self, mode: CancelMode) -> Self {
        self.with(|s| s.cancellable = Some(mode))
    }

    /// Keeps stdin open for [`GitStream::stdin`](crate::GitStream::stdin) (long-lived
    /// processes).
    #[must_use]
    pub fn interactive_stdin(&self) -> Self {
        self.with(|s| s.interactive_stdin = true)
    }

    /// Builds the command, or the first validation problem.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (or the domain error of a value) when the builder recorded a problem.
    pub fn try_build(&self) -> Result<GitCommand> {
        let mut cmd = self.build();
        match cmd.rejected.take() {
            Some(problem) => Err(problem),
            None => Ok(cmd),
        }
    }

    /// Builds the command. Never fails: an invalid builder yields a command carrying `rejected`,
    /// which the executor returns as `Err(InvalidArgument)` without spawning.
    pub fn build(&self) -> GitCommand {
        let s = &self.s;
        let mut problem = s.problem.clone();
        if problem.is_none() && s.sub.is_none() {
            problem = Some(invalid_command(
                "error.gitCommand.subcommandMissing",
                "A git command needs a subcommand.",
                &[],
            ));
        }
        let subcommand = s.sub.clone().unwrap_or_else(|| "version".to_owned());
        let eoo = supports_end_of_options(&subcommand);
        if problem.is_none() && !eoo && s.positionals.iter().any(|p| p.starts_with('-')) {
            problem = Some(invalid_command(
                "error.gitCommand.argDash",
                "An argument of \"{sub}\" must not start with \"-\".",
                &[("sub", text(subcommand.as_str()))],
            ));
        }
        let forbidden = forbidden_options_for(&subcommand);
        if problem.is_none()
            && let Some(name) = s
                .option_names
                .iter()
                .find(|n| forbidden.contains(&n.as_str()))
        {
            problem = Some(invalid_command(
                "error.gitCommand.optionDangerous",
                "The option {name} is not allowed.",
                &[("name", text(name.as_str()))],
            ));
        }
        if problem.is_none() && s.progress && !supports_progress(&subcommand) {
            problem = Some(invalid_command(
                "error.gitCommand.progress",
                "\"{sub}\" does not report progress.",
                &[("sub", text(subcommand.as_str()))],
            ));
        }
        if problem.is_none() && s.interactive_stdin && s.stdin.is_some() {
            problem = Some(invalid_command(
                "error.gitCommand.stdinTwice",
                "Interactive stdin cannot be combined with stdin bytes.",
                &[],
            ));
        }

        let specs: &[Pathspec] = s.pathspecs.as_deref().unwrap_or(&[]);
        // `check-ignore` takes path names and refuses pathspec magic: its paths go as they are.
        let plain_paths = !supports_literal_pathspecs(&subcommand);
        let literal_mode = !plain_paths
            && specs
                .iter()
                .all(|p| matches!(p.magic, None | Some(PathspecMagic::Literal)));
        let rendered: Vec<String> = specs
            .iter()
            .map(|p| render_pathspec(p, literal_mode || plain_paths))
            .collect();
        let mut args: Vec<String> = vec!["--no-pager".to_owned()];
        for (k, v) in PINNED_CONFIG {
            args.push("-c".to_owned());
            args.push(format!("{k}={v}"));
        }
        if literal_mode {
            args.push("--literal-pathspecs".to_owned());
        }
        for (k, v) in &s.configs {
            args.push("-c".to_owned());
            args.push(format!("{k}={v}"));
        }
        args.extend(
            subcommand_tokens(&subcommand)
                .into_iter()
                .map(str::to_owned),
        );
        args.extend(s.options.iter().cloned());
        if s.progress {
            args.push("--progress".to_owned());
        }
        let mut stdin = s.stdin.clone();
        let mut tail: Vec<String> = Vec::new();
        let spec_length: usize = rendered.iter().map(|p| p.encode_utf16().count() + 1).sum();
        if spec_length > PATHSPEC_ARGV_BUDGET
            && supports_pathspec_from_file(&subcommand)
            && stdin.is_none()
            && !s.interactive_stdin
        {
            args.push("--pathspec-from-file=-".to_owned());
            args.push("--pathspec-file-nul".to_owned());
            stdin = Some(rendered.join("\0").into_bytes());
        } else if s.pathspecs.is_some() {
            tail.push("--".to_owned());
            tail.extend(rendered);
        }
        if !s.positionals.is_empty() && eoo {
            args.push("--end-of-options".to_owned());
        }
        args.extend(s.positionals.iter().cloned());
        args.extend(tail);

        let platform = s.inst.platform;
        let policy = s.inst.env_policy;
        // An extra replaces an inherited variable of the same (on Windows: case-insensitive)
        // name, so the child never sees two spellings of one variable.
        let overridden: BTreeSet<String> = s
            .extra_env
            .iter()
            .map(|(k, _)| env_key_of(k, platform))
            .collect();
        let mut env: std::collections::BTreeMap<String, String> =
            filter_inherited_env(&s.inst.env, platform, policy)
                .into_iter()
                .filter(|(k, _)| !overridden.contains(&env_key_of(k, platform)))
                .collect();
        env.extend(s.extra_env.iter().cloned());
        env.extend(pinned_env_for(s.read_only, policy));
        let cwd = s.cwd.clone().or_else(|| {
            s.repo.as_ref().map(|r| {
                PathBuf::from(
                    r.worktree
                        .as_ref()
                        .map_or_else(|| r.git_dir.as_str(), |w| w.as_str()),
                )
            })
        });
        let timeout = match s.timeout {
            TimeoutSetting::After(t) => Some(t),
            TimeoutSetting::Never => None,
            TimeoutSetting::Default if s.progress => None,
            TimeoutSetting::Default => Some(DEFAULT_GIT_TIMEOUT),
        };
        let redacted_argv = std::iter::once("git".to_owned())
            .chain(args.iter().map(|a| redact_arg(a)))
            .collect();
        GitCommand {
            executable: s.inst.executable.clone(),
            args,
            cwd,
            env,
            stdin,
            timeout,
            expected_exit: s.expected_exit.clone(),
            read_only: s.read_only,
            redacted_argv,
            subcommand,
            repo_id: s.repo.as_ref().map(|r| r.id.as_str().to_owned()),
            cancellable: s.cancellable.unwrap_or(if s.read_only {
                CancelMode::Kill
            } else {
                CancelMode::QueuedOnly
            }),
            interactive_stdin: s.interactive_stdin,
            progress: s.progress,
            extra_env_keys: s.extra_env.iter().map(|(k, _)| k.clone()).collect(),
            inherit_trace: policy.inherit_trace,
            git_version: Some(s.inst.version.raw.clone()),
            rejected: problem,
        }
    }
}

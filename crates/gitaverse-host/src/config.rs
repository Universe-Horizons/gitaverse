//! Option resolution of [`create_core`](crate::create_core): defaults (app data directory, log
//! level, limits) and their validation (port of `config.ts`). Pure (no I/O): every platform's
//! defaults are unit-testable with a fake environment.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gitaverse_api::{ApiLimits, MAX_WINDOW_ROWS_LIMIT};
use gitaverse_git_exec::default_max_concurrent;
use gitaverse_kernel::{AppError, ErrorCode, LOG_LEVELS, LogLevel, Message, Result};
use gitaverse_ports::{EnvPort, Platform};

/// Name of the per-user directory (`~/.config/gitaverse`, ...) (TS `appName`).
pub const APP_NAME: &str = "gitaverse";

/// Environment variable that sets the log level when the option is absent (TS
/// `logLevelEnvVar`).
pub const LOG_LEVEL_ENV_VAR: &str = "GITAVERSE_LOG";

/// Log threshold when neither option nor environment sets one (TS `defaultLogLevel`).
pub const DEFAULT_LOG_LEVEL: LogThreshold = LogThreshold::At(LogLevel::Warn);

const MIB: u64 = 1024 * 1024;

/// A log threshold: records at or above a level, or nothing (TS `LogLevel | 'silent'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogThreshold {
    /// Nothing is logged (TS `'silent'`).
    Silent,
    /// Records at or above the level.
    At(LogLevel),
}

impl LogThreshold {
    /// Parses a TS level name (`trace`, `debug`, `info`, `warn`, `error`, `silent`; exact
    /// case).
    pub fn parse(text: &str) -> Option<Self> {
        if text == "silent" {
            return Some(Self::Silent);
        }
        LOG_LEVELS
            .into_iter()
            .find(|l| l.as_str() == text)
            .map(Self::At)
    }

    /// The level the kernel subscriber takes (`None`: silent).
    pub const fn level(self) -> Option<LogLevel> {
        match self {
            Self::Silent => None,
            Self::At(l) => Some(l),
        }
    }

    /// The TS name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::At(l) => l.as_str(),
        }
    }
}

impl From<LogLevel> for LogThreshold {
    fn from(level: LogLevel) -> Self {
        Self::At(level)
    }
}

/// Resource limits of a core (architecture.md §9; TS `CoreLimits`). TS numbers of
/// milliseconds are [`Duration`]s, counts are integers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreLimits {
    /// Git processes running at once (scheduler budget).
    pub max_concurrent_git: usize,
    /// Scheduler slots only `interactive` requests may use.
    pub reserved_interactive: usize,
    /// Git processes running at once for one repository.
    pub per_repo_max: usize,
    /// Bytes shared by every session's diff and blob caches.
    pub cache_bytes: u64,
    /// Long-lived `cat-file` processes across all repositories.
    pub max_cat_file_processes: usize,
    /// `cat-file` processes alive at once in one repository's pool.
    pub cat_file_per_repo: usize,
    /// An idle `cat-file` process is stopped after this long.
    pub cat_file_idle: Duration,
    /// Objects up to this size are read through the pool.
    pub cat_file_inline_max_bytes: u64,
    /// A hidden session becomes `background` after this long.
    pub background_after: Duration,
    /// How long `dispose()` waits for git processes to end after cancelling them.
    pub shutdown_grace: Duration,
    /// Rows window and event throttling of the API server.
    pub api: ApiLimits,
}

/// Overrides of the API limits (TS `Partial<ApiLimits>`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ApiLimitsInput {
    /// See [`ApiLimits::max_window_rows`].
    pub max_window_rows: Option<u32>,
    /// See [`ApiLimits::progress_throttle`].
    pub progress_throttle: Option<Duration>,
    /// See [`ApiLimits::changed_coalesce`].
    pub changed_coalesce: Option<Duration>,
}

/// Overrides accepted by `create_core`; `None` keeps the default (TS `CoreLimitsInput`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoreLimitsInput {
    /// See [`CoreLimits::max_concurrent_git`].
    pub max_concurrent_git: Option<usize>,
    /// See [`CoreLimits::reserved_interactive`].
    pub reserved_interactive: Option<usize>,
    /// See [`CoreLimits::per_repo_max`].
    pub per_repo_max: Option<usize>,
    /// See [`CoreLimits::cache_bytes`].
    pub cache_bytes: Option<u64>,
    /// See [`CoreLimits::max_cat_file_processes`].
    pub max_cat_file_processes: Option<usize>,
    /// See [`CoreLimits::cat_file_per_repo`].
    pub cat_file_per_repo: Option<usize>,
    /// See [`CoreLimits::cat_file_idle`].
    pub cat_file_idle: Option<Duration>,
    /// See [`CoreLimits::cat_file_inline_max_bytes`].
    pub cat_file_inline_max_bytes: Option<u64>,
    /// See [`CoreLimits::background_after`].
    pub background_after: Option<Duration>,
    /// See [`CoreLimits::shutdown_grace`].
    pub shutdown_grace: Option<Duration>,
    /// The API limits.
    pub api: ApiLimitsInput,
}

/// The limits of `env` (architecture.md §9.2: scheduler budget by CPU count; TS
/// `defaultCoreLimits`).
pub fn default_core_limits(env: &dyn EnvPort) -> CoreLimits {
    let max_concurrent_git = default_max_concurrent(env);
    let reserved_interactive = usize::from(max_concurrent_git >= 3);
    CoreLimits {
        max_concurrent_git,
        reserved_interactive,
        per_repo_max: max_concurrent_git,
        cache_bytes: 256 * MIB,
        max_cat_file_processes: env.cpu_count().clamp(2, 8),
        cat_file_per_repo: 2,
        cat_file_idle: Duration::from_secs(30),
        cat_file_inline_max_bytes: MIB,
        background_after: Duration::from_secs(60),
        shutdown_grace: Duration::from_secs(5),
        api: ApiLimits::default(),
    }
}

/// What `create_core` needs after defaults are applied (TS `CoreConfig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreConfig {
    /// The per-user data directory.
    pub app_data_dir: PathBuf,
    /// Directory of the JSON document store (`<app data>/state`).
    pub state_dir: PathBuf,
    /// The log threshold.
    pub log_level: LogThreshold,
    /// The effective limits.
    pub limits: CoreLimits,
}

/// The part of `CoreOptions` that resolution reads (TS `ConfigInput`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigInput {
    /// Per-user data directory (default: the environment's).
    pub app_data_dir: Option<PathBuf>,
    /// Log threshold (default: `GITAVERSE_LOG`, else `warn`).
    pub log_level: Option<LogThreshold>,
    /// Limit overrides.
    pub limits: CoreLimitsInput,
}

/// `InvalidArgument` `error.host.invalidOption` naming `field` (TS `invalid`).
pub(crate) fn invalid(field: &str, why: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.host.invalidOption",
            "Invalid core option {field}: {why}.",
        )
        .with_param("field", field.to_owned())
        .with_param("why", why.to_owned()),
    )
    .with_detail("field", field.to_owned())
}

/// Validates the merged limits (TS `checkLimits`). Rust types already rule out the fractional,
/// negative and non-finite values TS checked.
fn check_limits(l: &CoreLimits) -> Option<AppError> {
    let positive = [
        ("maxConcurrentGit", l.max_concurrent_git),
        ("perRepoMax", l.per_repo_max),
        ("maxCatFileProcesses", l.max_cat_file_processes),
        ("catFilePerRepo", l.cat_file_per_repo),
    ];
    for (name, value) in positive {
        if value < 1 {
            return Some(invalid(
                &format!("limits.{name}"),
                "must be an integer of at least 1",
            ));
        }
    }
    if l.reserved_interactive >= l.max_concurrent_git {
        return Some(invalid(
            "limits.reservedInteractive",
            "must be smaller than maxConcurrentGit",
        ));
    }
    if l.cat_file_idle.is_zero() {
        return Some(invalid("limits.catFileIdleMs", "must be positive"));
    }
    if !(1..=MAX_WINDOW_ROWS_LIMIT).contains(&l.api.max_window_rows) {
        return Some(invalid(
            "limits.api.maxWindowRows",
            "must be an integer from 1 to 1000",
        ));
    }
    None
}

/// Merges `input` over `base` (TS spread of the defined values).
fn merge(base: CoreLimits, input: &CoreLimitsInput) -> CoreLimits {
    CoreLimits {
        max_concurrent_git: input.max_concurrent_git.unwrap_or(base.max_concurrent_git),
        reserved_interactive: input
            .reserved_interactive
            .unwrap_or(base.reserved_interactive),
        per_repo_max: input.per_repo_max.unwrap_or(base.per_repo_max),
        cache_bytes: input.cache_bytes.unwrap_or(base.cache_bytes),
        max_cat_file_processes: input
            .max_cat_file_processes
            .unwrap_or(base.max_cat_file_processes),
        cat_file_per_repo: input.cat_file_per_repo.unwrap_or(base.cat_file_per_repo),
        cat_file_idle: input.cat_file_idle.unwrap_or(base.cat_file_idle),
        cat_file_inline_max_bytes: input
            .cat_file_inline_max_bytes
            .unwrap_or(base.cat_file_inline_max_bytes),
        background_after: input.background_after.unwrap_or(base.background_after),
        shutdown_grace: input.shutdown_grace.unwrap_or(base.shutdown_grace),
        api: ApiLimits {
            max_window_rows: input
                .api
                .max_window_rows
                .unwrap_or(base.api.max_window_rows),
            progress_throttle: input
                .api
                .progress_throttle
                .unwrap_or(base.api.progress_throttle),
            changed_coalesce: input
                .api
                .changed_coalesce
                .unwrap_or(base.api.changed_coalesce),
        },
    }
}

/// `dir` joined with `state` the way Node's `path.win32`/`path.posix` join does for a plain
/// child (trailing separators collapse).
fn state_dir_of(dir: &Path, platform: Platform) -> PathBuf {
    let text = dir.to_string_lossy();
    if platform == Platform::Win32 {
        let trimmed = text.trim_end_matches(['\\', '/']);
        PathBuf::from(format!("{trimmed}\\state"))
    } else {
        let trimmed = text.trim_end_matches('/');
        PathBuf::from(format!("{trimmed}/state"))
    }
}

/// Applies the defaults: `app_data_dir` from the environment, the log level from
/// `GITAVERSE_LOG` (any case; empty counts as unset) or `warn`, the limits from the CPU count
/// (TS `resolveCoreConfig`).
///
/// # Errors
///
/// `InvalidArgument` (`error.host.invalidOption`, `details.field` the offending option).
pub fn resolve_core_config(input: &ConfigInput, env: &dyn EnvPort) -> Result<CoreConfig> {
    let log_level = if let Some(level) = input.log_level {
        level
    } else {
        let from_env = env.get(LOG_LEVEL_ENV_VAR).unwrap_or_default();
        let lower = from_env.to_lowercase();
        if lower.is_empty() {
            DEFAULT_LOG_LEVEL
        } else {
            LogThreshold::parse(&lower).ok_or_else(|| {
                invalid(
                    LOG_LEVEL_ENV_VAR,
                    &format!("\"{from_env}\" is not a log level"),
                )
            })?
        }
    };
    let app_data_dir = input
        .app_data_dir
        .clone()
        .unwrap_or_else(|| env.app_data_dir().to_path_buf());
    if app_data_dir.as_os_str().is_empty() {
        return Err(invalid("appDataDir", "must not be empty"));
    }
    let mut limits = merge(default_core_limits(env), &input.limits);
    // A limits override of the budget alone must not trip over the derived reserved slots.
    if input.limits.reserved_interactive.is_none()
        && limits.reserved_interactive >= limits.max_concurrent_git
    {
        limits.reserved_interactive = limits.max_concurrent_git.saturating_sub(1);
    }
    if let Some(bad) = check_limits(&limits) {
        return Err(bad);
    }
    let state_dir = state_dir_of(&app_data_dir, env.platform());
    Ok(CoreConfig {
        app_data_dir,
        state_dir,
        log_level,
        limits,
    })
}

//! Pull strategy selection (Strategy pattern, F-075): which of fast-forward-only, merge and
//! rebase a pull uses, from the requested mode and git's configuration (`branch.<name>.rebase`,
//! `pull.rebase`, `pull.ff`). Pure. Port of `remote/strategy.ts`.

use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::FastForwardMode;
use serde::{Deserialize, Serialize};

use crate::support::remote_error;
use crate::types::{PullMode, PullStrategyKind};

/// The configuration values a pull consults (`None` when unset).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullConfig {
    /// `branch.<name>.rebase` of the branch being pulled.
    pub branch_rebase: Option<String>,
    /// `pull.rebase`.
    pub pull_rebase: Option<String>,
    /// `pull.ff`.
    pub pull_ff: Option<String>,
}

/// Where the decision came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PullStrategySource {
    /// The requested mode.
    #[serde(rename = "mode")]
    Mode,
    /// `branch.<name>.rebase`.
    #[serde(rename = "branch.rebase")]
    BranchRebase,
    /// `pull.rebase`.
    #[serde(rename = "pull.rebase")]
    PullRebase,
    /// `pull.ff`.
    #[serde(rename = "pull.ff")]
    PullFf,
    /// Nothing configured.
    #[serde(rename = "default")]
    Default,
}

/// The strategy a pull uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullStrategy {
    /// Fast-forward only, merge or rebase.
    pub kind: PullStrategyKind,
    /// For merges: `Auto` fast-forwards when possible, `No` always creates a merge commit.
    pub ff: FastForwardMode,
    /// `--rebase-merges` (`pull.rebase = merges`).
    pub rebase_merges: bool,
    /// Where the decision came from.
    pub source: PullStrategySource,
}

/// git's boolean spelling (`git config --type=bool`): `true`/`yes`/`on`/`1` and
/// `false`/`no`/`off`/`0`, case-insensitive; an empty value is a key written without
/// `= value`, which git reads as true. `None` for anything else.
pub fn parse_git_bool(value: &str) -> Option<bool> {
    let v = js_trim(value).to_lowercase();
    match v.as_str() {
        "" | "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// JavaScript `trim()` (white space and line terminators).
fn js_trim(s: &str) -> &str {
    s.trim_matches(crate::support::js_is_space)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RebaseValue {
    False,
    True,
    Merges,
}

/// `pull.rebase` / `branch.<name>.rebase`: a boolean, `merges`/`m` or `interactive`/`i`.
fn parse_rebase(value: &str) -> Option<RebaseValue> {
    let v = js_trim(value).to_lowercase();
    match v.as_str() {
        "merges" | "m" => Some(RebaseValue::Merges),
        // Interactive pulls need an editor; the core runs them as plain rebases.
        "interactive" | "i" => Some(RebaseValue::True),
        _ => parse_git_bool(&v).map(|b| {
            if b {
                RebaseValue::True
            } else {
                RebaseValue::False
            }
        }),
    }
}

/// `pull.ff`: a boolean or `only`.
fn parse_ff(value: &str) -> Option<FastForwardMode> {
    let v = js_trim(value).to_lowercase();
    if v == "only" {
        return Some(FastForwardMode::Only);
    }
    parse_git_bool(&v).map(|b| {
        if b {
            FastForwardMode::Auto
        } else {
            FastForwardMode::No
        }
    })
}

fn invalid(key: &str, value: &str) -> gitaverse_kernel::AppError {
    remote_error(
        ErrorCode::InvalidArgument,
        "remote.pull.invalidConfig",
        "The git configuration has an invalid value for {key}.",
    )
    .with_detail("key", key)
    .with_detail("value", value)
}

/// Selects the strategy.
///
/// - An explicit mode wins: `ff-only`; `merge` (a merge commit is forced only when `pull.ff`
///   is false); `rebase` (with `--rebase-merges` when the rebase setting says `merges`).
/// - `auto`: `branch.<name>.rebase`, else `pull.rebase`, when true → rebase; otherwise
///   `pull.ff = only` → fast-forward only; otherwise merge (`pull.ff = false` → always a merge
///   commit, else fast-forward when possible). An explicit rebase setting wins over
///   `pull.ff = only`.
///
/// # Errors
///
/// `InvalidArgument` (`details.key`) when a consulted value is not one git accepts.
pub fn select_pull_strategy(mode: PullMode, cfg: &PullConfig) -> Result<PullStrategy> {
    let ff = match &cfg.pull_ff {
        Some(v) => Some(parse_ff(v).ok_or_else(|| invalid("pull.ff", v))?),
        None => None,
    };
    let (rebase, rebase_source) = match (&cfg.branch_rebase, &cfg.pull_rebase) {
        (Some(v), _) => (
            Some(parse_rebase(v).ok_or_else(|| invalid("branch.<name>.rebase", v))?),
            PullStrategySource::BranchRebase,
        ),
        (None, Some(v)) => (
            Some(parse_rebase(v).ok_or_else(|| invalid("pull.rebase", v))?),
            PullStrategySource::PullRebase,
        ),
        (None, None) => (None, PullStrategySource::Default),
    };
    let rebase_merges = rebase == Some(RebaseValue::Merges);
    let strategy = |kind, ff, rebase_merges, source| PullStrategy {
        kind,
        ff,
        rebase_merges,
        source,
    };
    Ok(match mode {
        PullMode::FfOnly => strategy(
            PullStrategyKind::FfOnly,
            FastForwardMode::Only,
            false,
            PullStrategySource::Mode,
        ),
        PullMode::Merge => strategy(
            PullStrategyKind::Merge,
            if ff == Some(FastForwardMode::No) {
                FastForwardMode::No
            } else {
                FastForwardMode::Auto
            },
            false,
            PullStrategySource::Mode,
        ),
        PullMode::Rebase => strategy(
            PullStrategyKind::Rebase,
            FastForwardMode::Auto,
            rebase_merges,
            PullStrategySource::Mode,
        ),
        PullMode::Auto => {
            if rebase.is_some_and(|r| r != RebaseValue::False) {
                strategy(
                    PullStrategyKind::Rebase,
                    FastForwardMode::Auto,
                    rebase_merges,
                    rebase_source,
                )
            } else if ff == Some(FastForwardMode::Only) {
                strategy(
                    PullStrategyKind::FfOnly,
                    FastForwardMode::Only,
                    false,
                    PullStrategySource::PullFf,
                )
            } else {
                let source = match (ff, rebase) {
                    (Some(_), _) => PullStrategySource::PullFf,
                    (None, None) => PullStrategySource::Default,
                    (None, Some(_)) => rebase_source,
                };
                strategy(
                    PullStrategyKind::Merge,
                    ff.unwrap_or(FastForwardMode::Auto),
                    false,
                    source,
                )
            }
        }
    })
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod tests;

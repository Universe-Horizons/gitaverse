//! The failures of an analysis. Each carries the detail `analysis` with a stable reason the API
//! maps to its error codes (`consent_required`, `already_running`, ...), plus the facts its
//! status card shows (usage and cost of a failed run). Never a key, never repository text.

use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message};
use gitaverse_ports::ModelUsage;

/// The detail that names the failure.
pub const REASON: &str = "analysis";

fn reason(error: AppError, reason: &str) -> AppError {
    error.with_detail(REASON, reason)
}

/// The stable reason of an analysis error, when it is one.
pub fn analysis_reason(error: &AppError) -> Option<&str> {
    error.details().get(REASON).and_then(DetailValue::as_str)
}

fn usage_detail(usage: &ModelUsage) -> DetailValue {
    DetailValue::Map(
        [
            ("input", usage.input),
            ("output", usage.output),
            ("cacheCreation", usage.cache_creation),
            ("cacheRead", usage.cache_read),
        ]
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_owned(),
                DetailValue::from(i64::try_from(v).unwrap_or(i64::MAX)),
            )
        })
        .collect(),
    )
}

fn cost_detail(cost: Option<f64>) -> DetailValue {
    // Micro-dollars as an integer (details hold no floats); null when the price is unknown.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a cost of at most a few hundred dollars, in micro-dollars"
    )]
    let micro = |c: f64| (c * 1_000_000.0).round() as i64;
    cost.map_or(DetailValue::Null, |c| DetailValue::from(micro(c)))
}

/// Analysis is turned off.
pub fn disabled(repo_only: bool) -> AppError {
    reason(
        AppError::new(
            ErrorCode::PreconditionFailed,
            if repo_only {
                Message::new(
                    "analysis.disabledRepo",
                    "Analyse with Claude is turned off for this repository.",
                )
            } else {
                Message::new("analysis.disabled", "Analyse with Claude is turned off.")
            },
        ),
        "disabled",
    )
}

/// No API key.
pub fn no_key() -> AppError {
    reason(
        AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new(
                "analysis.noKey",
                "Add an Anthropic API key in the analysis settings, or set ANTHROPIC_API_KEY.",
            ),
        ),
        "no_key",
    )
}

/// The user has not confirmed this send.
pub fn consent_required() -> AppError {
    reason(
        AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new(
                "analysis.consentRequired",
                "Confirm what will be sent before analysing.",
            ),
        ),
        "consent_required",
    )
}

/// The same change is already being analysed.
pub fn already_running() -> AppError {
    reason(
        AppError::new(
            ErrorCode::OperationInProgress,
            Message::new(
                "analysis.alreadyRunning",
                "This change is already being analysed.",
            ),
        ),
        "already_running",
    )
}

/// The plan is unknown or expired; prepare again.
pub fn plan_expired() -> AppError {
    reason(
        AppError::new(
            ErrorCode::Stale,
            Message::new(
                "analysis.planExpired",
                "The prepared analysis expired; review what will be sent again.",
            ),
        ),
        "plan_expired",
    )
}

/// The answer hit the output cap: incomplete, never used, but charged.
pub fn cut_off(usage: &ModelUsage, cost: Option<f64>) -> AppError {
    reason(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "analysis.cutOff",
                "The answer was cut off at the output limit and was not used. Retry at a lower effort.",
            ),
        ),
        "cut_off",
    )
    .with_detail("usage", usage_detail(usage))
    .with_detail("costMicroUsd", cost_detail(cost))
}

/// The model declined.
pub fn refused(category: Option<&str>, usage: &ModelUsage, cost: Option<f64>) -> AppError {
    reason(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "analysis.refused",
                "The model declined to analyse this change ({category}).",
            )
            .with_param("category", category.unwrap_or("no category").to_owned()),
        ),
        "refused",
    )
    .with_detail(
        "category",
        category.map_or(DetailValue::Null, DetailValue::from),
    )
    .with_detail("usage", usage_detail(usage))
    .with_detail("costMicroUsd", cost_detail(cost))
}

/// The answer was not usable JSON, after the model was paid for: [`bad_answer`] with the usage
/// and cost of the request.
pub fn bad_answer_spent(usage: &ModelUsage, cost: Option<f64>) -> AppError {
    bad_answer()
        .with_detail("usage", usage_detail(usage))
        .with_detail("costMicroUsd", cost_detail(cost))
}

/// The Claude Code CLI is not installed or not on the searched path.
pub fn cli_not_found(cause: &AppError) -> AppError {
    reason(
        AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "analysis.cliNotFound",
                "Claude Code CLI not found. Install Claude Code, run `claude` once to log in, and make sure `claude` is on PATH (or in ~/.local/bin or ~/.claude/local). Or choose the API key backend in the analysis settings.",
            ),
        ),
        "cli_not_found",
    )
    .with_cause_message(cause.message().fallback.as_ref())
}

/// The Claude Code CLI is not logged in.
pub fn cli_not_logged_in() -> AppError {
    reason(
        AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "analysis.cliNotLoggedIn",
                "Claude Code is not logged in. Run `claude` in a terminal and log in, then analyse again.",
            ),
        ),
        "cli_not_logged_in",
    )
}

/// The answer was not usable JSON.
pub fn bad_answer() -> AppError {
    reason(
        AppError::new(
            ErrorCode::ParseError,
            Message::new(
                "analysis.badAnswer",
                "The model's answer was not the expected JSON; nothing was saved.",
            ),
        ),
        "bad_answer",
    )
}

/// Still above the input limit after leaving files out.
pub fn too_large(left_out: usize) -> AppError {
    reason(
        AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "analysis.tooLarge",
                "Too large for the input limit even after leaving out {count} files; exclude more files or raise the limit.",
            )
            .with_param("count", left_out),
        ),
        "too_large",
    )
}

/// A secret-looking text outside the excluded files would be sent: nothing is sent.
pub fn secret_in_prompt(source: &str, rule: &str) -> AppError {
    reason(
        AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new(
                "analysis.secretInPrompt",
                "Not sent: a {source} looks like it contains a credential (rule {rule}).",
            )
            .with_param("source", source.to_owned())
            .with_param("rule", rule.to_owned()),
        ),
        "secret_in_prompt",
    )
    .with_detail("source", source)
    .with_detail("rule", rule)
}

/// The repository's ignore rules could not be checked: nothing is sent.
pub fn ignore_check_failed(cause: &AppError) -> AppError {
    reason(
        AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new(
                "analysis.ignoreCheck",
                "Could not check the repository's ignore rules, so nothing can be sent.",
            ),
        ),
        "ignore_check_failed",
    )
    .with_cause_message(cause.message().fallback.as_ref())
}

/// The change kind cannot be analysed.
pub fn unsupported_spec() -> AppError {
    reason(
        AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "analysis.spec",
                "Only a commit, the staged changes or the unstaged changes can be analysed.",
            ),
        ),
        "unsupported_spec",
    )
}

/// The repository is not open.
pub fn unknown_repo(repo: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("analysis.repo", "The repository {repo} is not open.")
            .with_param("repo", repo.to_owned()),
    )
}

/// The keychain cannot store the key.
pub fn keychain_unavailable(reason_text: &str) -> AppError {
    reason(
        AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "analysis.keychainUnavailable",
                "No keychain is available ({reason}); set ANTHROPIC_API_KEY instead. The key is never stored in plain text.",
            )
            .with_param("reason", reason_text.to_owned()),
        ),
        "keychain_unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_failure_names_its_reason_and_charged_failures_carry_usage() {
        assert_eq!(analysis_reason(&disabled(false)), Some("disabled"));
        assert_eq!(analysis_reason(&no_key()), Some("no_key"));
        assert_eq!(
            analysis_reason(&consent_required()),
            Some("consent_required")
        );
        assert_eq!(analysis_reason(&already_running()), Some("already_running"));
        let usage = ModelUsage {
            input: 10,
            output: 20,
            ..ModelUsage::default()
        };
        let e = cut_off(&usage, Some(0.0042));
        assert_eq!(analysis_reason(&e), Some("cut_off"));
        assert_eq!(
            e.details()
                .get("costMicroUsd")
                .and_then(DetailValue::as_i64),
            Some(4200)
        );
        let s = secret_in_prompt("commit message", "anthropic-key");
        assert_eq!(
            s.details().get("rule").and_then(DetailValue::as_str),
            Some("anthropic-key")
        );
        assert_eq!(analysis_reason(&AppError::cancelled()), None);
        assert_eq!(
            analysis_reason(&cli_not_logged_in()),
            Some("cli_not_logged_in")
        );
        assert_eq!(
            analysis_reason(&cli_not_found(&AppError::cancelled())),
            Some("cli_not_found")
        );
        let spent = bad_answer_spent(&usage, Some(0.01));
        assert_eq!(analysis_reason(&spent), Some("bad_answer"));
        assert_eq!(
            spent
                .details()
                .get("costMicroUsd")
                .and_then(DetailValue::as_i64),
            Some(10_000)
        );
    }
}

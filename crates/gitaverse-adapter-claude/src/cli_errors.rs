//! The failures of the Claude Code CLI backend. Each carries the detail `claudeCode` with a
//! stable reason (`not_found`, `not_logged_in`, ...), so the service and the UI can show a state
//! rather than a message; a failure after the prompt may have reached the service carries
//! `maybeCharged: true`, and the cost and usage the CLI reported when it reported them. Texts
//! from the CLI pass through `redact` and are cut; never a prompt, never a key.

use std::time::Duration;

use gitaverse_kernel::{AppError, DetailValue, ErrorCode, Message, redact};
use gitaverse_ports::ModelUsage;

use crate::errors::MAYBE_CHARGED;

/// The detail that names a CLI failure.
pub const CLI_REASON: &str = "claudeCode";

/// Longest CLI text kept in a message.
const MAX_TEXT: usize = 300;

/// `text` redacted and cut to [`MAX_TEXT`] characters, on one line.
pub(crate) fn clean(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let redacted = redact(&one_line).into_owned();
    if redacted.chars().count() <= MAX_TEXT {
        return redacted;
    }
    let mut cut: String = redacted.chars().take(MAX_TEXT).collect();
    cut.push('…');
    cut
}

fn tagged(error: AppError, reason: &str, charged: bool) -> AppError {
    error
        .with_detail(CLI_REASON, reason)
        .with_detail(MAYBE_CHARGED, charged)
}

/// What the CLI reported spending on a failed run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Spent {
    pub(crate) usage: Option<ModelUsage>,
    pub(crate) cost_micro_usd: Option<u64>,
}

impl Spent {
    fn attach(self, mut error: AppError) -> AppError {
        if let Some(u) = self.usage {
            let map = [
                ("input", u.input),
                ("output", u.output),
                ("cacheCreation", u.cache_creation),
                ("cacheRead", u.cache_read),
            ]
            .into_iter()
            .map(|(k, v)| {
                (
                    k.to_owned(),
                    DetailValue::from(i64::try_from(v).unwrap_or(i64::MAX)),
                )
            })
            .collect();
            error = error.with_detail("usage", DetailValue::Map(map));
        }
        if let Some(c) = self.cost_micro_usd {
            error = error.with_detail("costMicroUsd", i64::try_from(c).unwrap_or(i64::MAX));
        }
        error
    }
}

/// The `claude` program is not installed or not on the searched path.
pub(crate) fn not_found() -> AppError {
    tagged(
        AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "claude.cli.notFound",
                "Claude Code CLI not found. Install Claude Code (see https://docs.claude.com/en/docs/claude-code/setup), run `claude` once to log in, and make sure `claude` is on PATH, in ~/.local/bin or in ~/.claude/local.",
            ),
        ),
        "not_found",
        false,
    )
}

/// The CLI is not logged in (or its login was rejected).
pub(crate) fn not_logged_in() -> AppError {
    tagged(
        AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "claude.cli.notLoggedIn",
                "Claude Code is not logged in. Run `claude` in a terminal and log in, then try again.",
            ),
        ),
        "not_logged_in",
        false,
    )
}

/// The run stopped at the spending cap (`--max-budget-usd`).
pub(crate) fn over_budget(budget: &str, spent: Spent) -> AppError {
    spent.attach(tagged(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.budget",
                "Claude Code stopped at the spending cap of ${budget} for this analysis; nothing was saved. Raise analysis.confirmAboveUsd or lower the effort.",
            )
            .with_param("budget", budget.to_owned()),
        ),
        "over_budget",
        true,
    ))
}

/// The run used up its turns without an answer.
pub(crate) fn max_turns(spent: Spent) -> AppError {
    spent.attach(tagged(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.maxTurns",
                "Claude Code ran out of turns before producing the answer; nothing was saved.",
            ),
        ),
        "max_turns",
        true,
    ))
}

/// The service answered with an error status (`api_error_status`).
pub(crate) fn api_status(status: u16, text: &str, spent: Spent) -> AppError {
    let message = clean(text);
    let error = match status {
        404 => AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "claude.cli.model",
                "Claude Code could not use this model: {message}",
            )
            .with_param("message", message),
        ),
        400 | 413 | 422 => AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "claude.cli.invalid",
                "Claude Code's request was refused: {message}",
            )
            .with_param("message", message),
        ),
        429 => AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.rateLimited",
                "Claude Code hit a usage or rate limit; try again later. {message}",
            )
            .with_param("message", message),
        ),
        _ => AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.status",
                "Claude Code reported a service error ({status}): {message}",
            )
            .with_param("status", i64::from(status))
            .with_param("message", message),
        ),
    };
    spent.attach(tagged(
        error.with_detail("status", i64::from(status)),
        "api_error",
        true,
    ))
}

/// Any other error the CLI reported (`is_error` or an unknown error subtype).
pub(crate) fn failed(subtype: &str, text: &str, spent: Spent) -> AppError {
    spent.attach(tagged(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.failed",
                "Claude Code reported an error ({subtype}): {message}",
            )
            .with_param("subtype", clean(subtype))
            .with_param("message", clean(text)),
        ),
        "failed",
        true,
    ))
}

/// The CLI exited without a result it could explain.
pub(crate) fn exited(code: Option<i32>, signal: Option<&str>, stderr: &str) -> AppError {
    let how = match (code, signal) {
        (Some(c), _) => format!("code {c}"),
        (None, Some(s)) => format!("signal {s}"),
        (None, None) => "an unknown status".to_owned(),
    };
    tagged(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.exit",
                "Claude Code exited with {how}: {stderr}. The request may have been charged.",
            )
            .with_param("how", how)
            .with_param("stderr", clean(stderr)),
        ),
        "exited",
        true,
    )
}

/// The CLI's output was not the JSON result.
pub(crate) fn bad_output(what: &str) -> AppError {
    tagged(
        AppError::new(
            ErrorCode::ParseError,
            Message::new(
                "claude.cli.output",
                "Claude Code's output was not the expected JSON result ({what}). The request may have been charged.",
            )
            .with_param("what", what.to_owned()),
        ),
        "bad_output",
        true,
    )
}

/// No answer in time: the child was killed.
pub(crate) fn timed_out(timeout: Duration) -> AppError {
    tagged(
        AppError::new(
            ErrorCode::Timeout,
            Message::new(
                "claude.cli.timeout",
                "Claude Code did not answer within {seconds} s and was stopped. The request may have been charged.",
            )
            .with_param("seconds", i64::try_from(timeout.as_secs()).unwrap_or(i64::MAX)),
        ),
        "timeout",
        true,
    )
}

/// The argument list would exceed what the OS accepts.
pub(crate) fn argv_too_large(bytes: usize, limit: usize) -> AppError {
    tagged(
        AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "claude.cli.argv",
                "The system prompt and schema ({bytes} bytes) exceed the {limit}-byte command-line limit; nothing was sent.",
            )
            .with_param("bytes", bytes)
            .with_param("limit", limit),
        ),
        "argv_too_large",
        false,
    )
}

/// `count_tokens` does not exist for the CLI; the service uses a local estimate instead.
pub(crate) fn no_count() -> AppError {
    tagged(
        AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "claude.cli.noCount",
                "Claude Code cannot count tokens; use the local estimate.",
            ),
        ),
        "no_count",
        false,
    )
}

/// The private working directory could not be made.
pub(crate) fn workdir(cause: &std::io::Error) -> AppError {
    tagged(
        AppError::new(
            ErrorCode::Io,
            Message::new(
                "claude.cli.workdir",
                "Could not create a private temporary directory for Claude Code.",
            ),
        )
        .with_cause(cause),
        "workdir",
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(e: &AppError) -> Option<&str> {
        e.details().get(CLI_REASON).and_then(DetailValue::as_str)
    }

    fn charged(e: &AppError) -> Option<bool> {
        e.details()
            .get(MAYBE_CHARGED)
            .and_then(DetailValue::as_bool)
    }

    #[test]
    fn every_failure_names_its_reason_and_whether_it_may_be_charged() {
        assert_eq!(reason(&not_found()), Some("not_found"));
        assert_eq!(not_found().code(), ErrorCode::NotFound);
        assert_eq!(charged(&not_found()), Some(false));
        assert_eq!(not_logged_in().code(), ErrorCode::AuthFailed);
        assert_eq!(charged(&timed_out(Duration::from_secs(1))), Some(true));
        assert_eq!(timed_out(Duration::from_secs(1)).code(), ErrorCode::Timeout);
        let spent = Spent {
            usage: Some(ModelUsage {
                input: 3,
                ..ModelUsage::default()
            }),
            cost_micro_usd: Some(1234),
        };
        let e = over_budget("0.50", spent);
        assert_eq!(
            e.details()
                .get("costMicroUsd")
                .and_then(DetailValue::as_i64),
            Some(1234)
        );
        assert_eq!(api_status(429, "slow", spent).code(), ErrorCode::Io);
        assert!(
            !api_status(529, "busy", spent).is_retryable(),
            "never retried"
        );
        assert_eq!(api_status(404, "x", spent).code(), ErrorCode::NotFound);
        assert_eq!(charged(&argv_too_large(1, 1)), Some(false));
    }

    #[test]
    fn cli_text_is_redacted_cut_and_kept_on_one_line() {
        let key = format!("sk-ant-api03-{}", "A1b2".repeat(20));
        // A registered secret, as every key the app holds is.
        let _secret = gitaverse_kernel::Secret::new(key.clone());
        let text = clean(&format!("bad\nkey {key} here"));
        assert!(!text.contains("sk-ant-api03"), "{text}");
        assert!(!text.contains('\n'));
        let long = clean(&"x".repeat(1000));
        assert_eq!(long.chars().count(), MAX_TEXT + 1);
    }
}

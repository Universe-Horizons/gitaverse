//! HTTP response to `AppError` mapping, following the conventions of the hosting port (TS
//! `errors.ts`).

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::{date_parse, trim, utf16_len, utf16_prefix};
use gitaverse_hosting_common::json::{JsonExt, parse_json};
use gitaverse_kernel::{AppError, ErrorCode, Message};
use gitaverse_ports::HttpResponse;

/// Longest server message kept, in UTF-16 code units (TS `MAX_MESSAGE`).
const MAX_MESSAGE: usize = 300;
const MAX_RETRY_AFTER_MS: i64 = 3_600_000;
const DEFAULT_RATE_LIMIT_MS: i64 = 60_000;

/// Milliseconds a `Retry-After` header asks to wait (seconds or HTTP date); `None` if none
/// (TS `retryAfterMs`).
pub(crate) fn retry_after_ms(headers: &BTreeMap<String, String>, now_ms: i64) -> Option<i64> {
    let raw = trim(headers.get("retry-after")?);
    if raw.is_empty() {
        return None;
    }
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        // Digits only: a count of seconds. A count too large for u64 is above the cap anyway.
        let ms = raw
            .parse::<u64>()
            .ok()
            .and_then(|s| s.checked_mul(1000))
            .and_then(|ms| i64::try_from(ms).ok())
            .unwrap_or(MAX_RETRY_AFTER_MS);
        return Some(ms.min(MAX_RETRY_AFTER_MS));
    }
    if !raw.bytes().any(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let at = date_parse(raw)?;
    Some(at.saturating_sub(now_ms).clamp(0, MAX_RETRY_AFTER_MS))
}

/// The server's message (`error.message` plus detail and field errors), shortened; `None` if
/// none (TS `serverMessage`).
///
/// Field errors come in key order: `serde_json` keeps object keys sorted, where JavaScript's
/// `Object.entries` keeps the server's order (see `PARITY.md`).
pub(crate) fn server_message(body: &[u8]) -> Option<String> {
    let json = parse_json(body)?;
    let json = json.as_obj()?;
    let e = json.obj("error");
    let mut parts: Vec<String> = Vec::new();
    if let Some(message) = e
        .and_then(|e| e.str("message"))
        .or_else(|| json.str("message"))
    {
        parts.push(message.to_owned());
    }
    if let Some(detail) = e.and_then(|e| e.str("detail")) {
        parts.push(detail.to_owned());
    }
    if let Some(fields) = e.and_then(|e| e.obj("fields")) {
        for (key, value) in fields {
            let text = value
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            if !text.is_empty() {
                parts.push(format!("{key}: {text}"));
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" ");
    Some(if utf16_len(&joined) > MAX_MESSAGE {
        format!("{}...", utf16_prefix(&joined, MAX_MESSAGE))
    } else {
        joined
    })
}

fn rate_limited(res: &HttpResponse, now_ms: i64, what: &str) -> AppError {
    let wait = retry_after_ms(&res.headers, now_ms).unwrap_or(DEFAULT_RATE_LIMIT_MS);
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "hosting.bitbucketCloud.rateLimited",
            "Bitbucket Cloud rate limit reached; retry in {seconds} s.",
        )
        .with_param("seconds", (wait + 999) / 1000),
    )
    .retryable(true)
    .with_detail("reason", "rateLimited")
    .with_detail("retryAfterMs", wait)
    .with_detail("status", u32::from(res.status))
    .with_detail("request", what)
}

/// Whether the response is a rate-limit answer (429, or 403 carrying `Retry-After`).
pub(crate) fn is_rate_limited(res: &HttpResponse) -> bool {
    res.status == 429 || (res.status == 403 && res.headers.contains_key("retry-after"))
}

/// TS `/no issue tracker|issue tracker (is )?(not|disabled)/i`.
fn says_no_issue_tracker(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("no issue tracker")
        || [
            "issue tracker not",
            "issue tracker is not",
            "issue tracker disabled",
            "issue tracker is disabled",
        ]
        .iter()
        .any(|p| lower.contains(p))
}

/// TS `/already|exists|in use|duplicate/i`.
fn says_already_exists(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["already", "exists", "in use", "duplicate"]
        .iter()
        .any(|p| lower.contains(p))
}

/// Maps a non-2xx response; `what` names the request for diagnostics (no query, no secrets)
/// (TS `errorFromResponse`).
pub(crate) fn error_from_response(res: &HttpResponse, now_ms: i64, what: &str) -> AppError {
    if is_rate_limited(res) {
        return rate_limited(res, now_ms, what);
    }
    let text = server_message(&res.body);
    let fallback = |base: &str| match &text {
        None => base.to_owned(),
        Some(t) => format!("{base} {t}"),
    };
    let with_details = |error: AppError| {
        error
            .with_detail("status", u32::from(res.status))
            .with_detail("request", what)
    };
    match res.status {
        401 => with_details(AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "hosting.bitbucketCloud.authFailed",
                fallback("Bitbucket Cloud rejected the credentials."),
            ),
        )),
        403 => with_details(AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "hosting.bitbucketCloud.forbidden",
                fallback("Bitbucket Cloud refused access (missing permission or token scope)."),
            ),
        )),
        404 => {
            if text.as_deref().is_some_and(says_no_issue_tracker) {
                return with_details(AppError::new(
                    ErrorCode::Unsupported,
                    Message::new(
                        "hosting.bitbucketCloud.noIssueTracker",
                        "The repository has no issue tracker enabled.",
                    ),
                ))
                .with_detail("feature", "issues");
            }
            with_details(AppError::new(
                ErrorCode::NotFound,
                Message::new("hosting.bitbucketCloud.notFound", fallback("Not found.")),
            ))
        }
        400 => {
            if let Some(t) = text.as_deref().filter(|t| says_already_exists(t)) {
                return with_details(AppError::new(
                    ErrorCode::PreconditionFailed,
                    Message::new("hosting.bitbucketCloud.exists", t.to_owned()),
                ))
                .with_detail("reason", "alreadyExists");
            }
            with_details(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "hosting.bitbucketCloud.badRequest",
                    fallback("Bad request."),
                ),
            ))
        }
        409 => with_details(AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new("hosting.bitbucketCloud.conflict", fallback("Conflict.")),
        ))
        .with_detail("reason", "conflict"),
        422 => with_details(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new("hosting.bitbucketCloud.invalid", fallback("Invalid input.")),
        )),
        status => {
            let retryable = status >= 500 || status == 408;
            with_details(
                AppError::new(
                    ErrorCode::Io,
                    Message::new(
                        "hosting.bitbucketCloud.http",
                        fallback("Bitbucket Cloud answered HTTP {status}."),
                    )
                    .with_param("status", u32::from(status)),
                )
                .retryable(retryable),
            )
        }
    }
}

#[cfg(test)]
mod tests;

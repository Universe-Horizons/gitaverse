//! Error mapping of GitLab REST responses to [`AppError`] (the conventions of
//! `HostingProviderPort`). Port of `errors.ts`.

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::{date_parse, is_js_whitespace, utf16_len, utf16_prefix};
use gitaverse_kernel::{AppError, ErrorCode, Message};
use serde_json::Value;

/// What the error mapper needs of a response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawResponse {
    /// Status code.
    pub status: u16,
    /// Header names in lower case.
    pub headers: BTreeMap<String, String>,
    /// The body, decoded as UTF-8 (lossy, as `TextDecoder` does).
    pub text: String,
}

impl RawResponse {
    /// A response with `status`, `text` and the given lower-case headers.
    pub fn new(status: u16, text: &str, headers: &[(&str, &str)]) -> Self {
        Self {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            text: text.to_owned(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// Longest server explanation kept, in UTF-16 code units (TS `MAX_MESSAGE`).
const MAX_MESSAGE: usize = 300;
/// Wait assumed when a rate-limited response says nothing (TS `DEFAULT_RETRY_AFTER_MS`).
const DEFAULT_RETRY_AFTER_MS: i64 = 60_000;
/// Longest wait a `Retry-After` can ask for (TS `MAX_RETRY_AFTER_MS`).
pub(crate) const MAX_RETRY_AFTER_MS: i64 = 3_600_000;

/// An [`AppError`] with a `hosting.gitlab.*` message and the detail `provider: gitlab` (TS
/// `gitlabError`; the retryable flag is the code's default unless the caller overrides it).
pub(crate) fn gitlab_error(code: ErrorCode, message: Message) -> AppError {
    AppError::new(code, message).with_detail("provider", "gitlab")
}

/// `InvalidArgument` with a `hosting.gitlab.*` message (TS `invalid`).
pub(crate) fn invalid(key: &'static str, fallback: &'static str) -> AppError {
    gitlab_error(ErrorCode::InvalidArgument, Message::new(key, fallback))
}

/// `ParseError` with the key `hosting.gitlab.badPayload`.
pub(crate) fn bad_payload(fallback: &'static str) -> AppError {
    gitlab_error(
        ErrorCode::ParseError,
        Message::new("hosting.gitlab.badPayload", fallback),
    )
}

fn flatten(value: &Value, depth: usize, out: &mut Vec<String>) {
    if let Value::String(s) = value {
        out.push(s.clone());
        return;
    }
    if depth > 3 {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                flatten(item, depth + 1, out);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                let mut parts = Vec::new();
                flatten(v, depth + 1, &mut parts);
                out.extend(parts.into_iter().map(|p| format!("{k} {p}")));
            }
        }
        _ => {}
    }
}

/// Replaces every run of JavaScript whitespace with one space and trims (TS
/// `.replace(/\s+/g, ' ').trim()`).
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars() {
        if is_js_whitespace(c) {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
        }
    }
    out
}

/// The server's explanation (`message`, `error`, `error_description`), whitespace-collapsed
/// and capped at 300 UTF-16 units (plus `...`); empty when the body is not a JSON object
/// (HTML error pages are noise).
pub(crate) fn server_message(text: &str) -> String {
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return String::new();
    };
    let Some(rec) = parsed.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for key in ["message", "error", "error_description"] {
        if let Some(v) = rec.get(key) {
            flatten(v, 0, &mut parts);
        }
    }
    let joined = collapse_whitespace(&parts.join("; "));
    if utf16_len(&joined) > MAX_MESSAGE {
        format!("{}...", utf16_prefix(&joined, MAX_MESSAGE))
    } else {
        joined
    }
}

fn is_digits(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `text` holds three ASCII letters in a row (TS `/[a-z]{3}/i`).
fn has_three_letters(text: &str) -> bool {
    text.as_bytes()
        .windows(3)
        .any(|w| w.iter().all(u8::is_ascii_alphabetic))
}

fn clamp_wait(ms: i64) -> i64 {
    ms.clamp(0, MAX_RETRY_AFTER_MS)
}

/// Milliseconds a `Retry-After` header asks for (delta seconds or an HTTP date, clamped to
/// 0..=1 h), or `None` for a missing or unreadable value. `now_ms` is the current Unix time in
/// milliseconds.
pub fn parse_retry_after(value: Option<&str>, now_ms: i64) -> Option<i64> {
    let trimmed = value?.trim_matches(is_js_whitespace);
    if is_digits(trimmed, 1, 9) {
        let seconds: i64 = trimmed.parse().ok()?;
        return Some(clamp_wait(seconds * 1000));
    }
    // Only HTTP dates (`Wed, 21 Oct 2026 07:28:00 GMT`); Date.parse also accepts things like
    // "-5".
    if !has_three_letters(trimmed) {
        return None;
    }
    date_parse(trimmed).map(|date| clamp_wait(date.saturating_sub(now_ms)))
}

/// How long a rate-limited response asks to wait, in milliseconds (`Retry-After`, then
/// `RateLimit-Reset` in epoch seconds, then a minute).
pub(crate) fn retry_after_ms(headers: &BTreeMap<String, String>, now_ms: i64) -> i64 {
    if let Some(direct) = parse_retry_after(headers.get("retry-after").map(String::as_str), now_ms)
    {
        return direct;
    }
    if let Some(reset) = headers.get("ratelimit-reset") {
        let reset = reset.trim_matches(is_js_whitespace);
        if is_digits(reset, 1, 12)
            && let Ok(seconds) = reset.parse::<i64>()
        {
            return clamp_wait(seconds * 1000 - now_ms);
        }
    }
    DEFAULT_RETRY_AFTER_MS
}

/// Whether the response signals a rate limit (429, or 403 with `Retry-After`).
pub(crate) fn is_rate_limited(res: &RawResponse) -> bool {
    res.status == 429 || (res.status == 403 && res.header("retry-after").is_some())
}

/// Case-insensitive ASCII search (TS regular expressions with `/i` and ASCII patterns: a
/// non-ASCII character never folds into an ASCII one).
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_ascii_lowercase().contains(needle)
}

/// TS `/already (?:been )?(?:taken|exists?)|has already|duplicate/i`.
fn is_taken(detail: &str) -> bool {
    [
        "already taken",
        "already been taken",
        "already exist",
        "has already",
        "duplicate",
    ]
    .iter()
    .any(|n| contains_ascii_ci(detail, n))
}

/// A message without (`plain`) or with (`with_server`, `{server}` placeholder) the server's
/// explanation, and the `status` parameter.
fn message(
    key: &'static str,
    plain: &'static str,
    with_server: &'static str,
    status: u16,
    detail: &str,
) -> Message {
    if detail.is_empty() {
        Message::new(key, plain).with_param("status", u32::from(status))
    } else {
        Message::new(key, with_server)
            .with_param("status", u32::from(status))
            .with_param("server", detail)
    }
}

/// Maps a non-2xx response. Convention: 401 and 403 are `AuthFailed`, 404 `NotFound`, 400/422
/// `InvalidArgument` (a duplicate is `PreconditionFailed`/`alreadyExists`), 405/406/409
/// `PreconditionFailed`, 429 and 5xx retryable `Io` (rate limits carry `retryAfterMs`), 3xx a
/// non-retryable `Io` naming the base URL. `now_ms` is the current Unix time in milliseconds.
pub fn map_http_error(res: &RawResponse, now_ms: i64) -> AppError {
    let detail = server_message(&res.text);
    let with_base = |e: AppError| {
        let e = e.with_detail("status", u32::from(res.status));
        if detail.is_empty() {
            e
        } else {
            e.with_detail("server", detail.as_str())
        }
    };
    if is_rate_limited(res) {
        let wait = retry_after_ms(&res.headers, now_ms);
        let seconds = (wait + 999) / 1000;
        return with_base(
            gitlab_error(
                ErrorCode::Io,
                Message::new(
                    "hosting.gitlab.rateLimited",
                    "GitLab rate limit reached; retry in {seconds} s.",
                )
                .with_param("seconds", seconds),
            )
            .retryable(true),
        )
        .with_detail("reason", "rateLimited")
        .with_detail("retryAfterMs", wait);
    }
    let status = res.status;
    match status {
        401 | 403 => with_base(gitlab_error(
            ErrorCode::AuthFailed,
            message(
                "hosting.gitlab.authFailed",
                "GitLab refused the credentials (HTTP {status})",
                "GitLab refused the credentials (HTTP {status}): {server}",
                status,
                &detail,
            ),
        )),
        404 => with_base(gitlab_error(
            ErrorCode::NotFound,
            message(
                "hosting.gitlab.notFound",
                "Not found on GitLab",
                "Not found on GitLab: {server}",
                status,
                &detail,
            ),
        )),
        400 | 422 => {
            if is_taken(&detail) {
                with_base(gitlab_error(
                    ErrorCode::PreconditionFailed,
                    message(
                        "hosting.gitlab.alreadyExists",
                        "Already exists on GitLab",
                        "Already exists on GitLab: {server}",
                        status,
                        &detail,
                    ),
                ))
                .with_detail("reason", "alreadyExists")
            } else {
                with_base(gitlab_error(
                    ErrorCode::InvalidArgument,
                    message(
                        "hosting.gitlab.invalid",
                        "GitLab rejected the request",
                        "GitLab rejected the request: {server}",
                        status,
                        &detail,
                    ),
                ))
            }
        }
        405 | 406 => {
            let draft = contains_ascii_ci(&detail, "draft")
                || contains_ascii_ci(&detail, "work in progress");
            with_base(gitlab_error(
                ErrorCode::PreconditionFailed,
                message(
                    "hosting.gitlab.notAllowed",
                    "GitLab does not allow this change",
                    "GitLab does not allow this change: {server}",
                    status,
                    &detail,
                ),
            ))
            .with_detail("reason", if draft { "draft" } else { "notMergeable" })
        }
        409 => with_base(gitlab_error(
            ErrorCode::PreconditionFailed,
            message(
                "hosting.gitlab.conflict",
                "GitLab conflict",
                "GitLab conflict: {server}",
                status,
                &detail,
            ),
        ))
        .with_detail(
            "reason",
            if is_taken(&detail) {
                "alreadyExists"
            } else {
                "conflict"
            },
        ),
        500.. => with_base(
            gitlab_error(
                ErrorCode::Io,
                Message::new(
                    "hosting.gitlab.serverError",
                    "GitLab server error (HTTP {status})",
                )
                .with_param("status", u32::from(status)),
            )
            .retryable(true),
        ),
        300..400 => with_base(
            gitlab_error(
                ErrorCode::Io,
                Message::new(
                    "hosting.gitlab.redirect",
                    "GitLab answered with a redirect (HTTP {status}); check the base URL (https?).",
                )
                .with_param("status", u32::from(status)),
            )
            .retryable(false),
        ),
        _ => with_base(
            gitlab_error(
                ErrorCode::Io,
                message(
                    "hosting.gitlab.unexpected",
                    "Unexpected GitLab answer (HTTP {status})",
                    "Unexpected GitLab answer (HTTP {status}): {server}",
                    status,
                    &detail,
                ),
            )
            .retryable(false),
        ),
    }
}

#[cfg(test)]
#[path = "errors_tests.rs"]
mod tests;

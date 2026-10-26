//! HTTP status to `AppError` mapping (port of `errors.ts`), following the conventions of the
//! hosting port: 401/403 are `AuthFailed`, 404/410 `NotFound`, 422 `InvalidArgument`, rate
//! limits and 5xx retryable `Io`. Messages carry the server's own text (length-bounded); the
//! `AppError` constructor redacts secrets.

use std::collections::BTreeMap;
use std::time::Duration;

use gitaverse_hosting_common::js::{
    date_parse, decode_utf8, is_js_whitespace, number, utf16_len, utf16_prefix,
};
use gitaverse_kernel::{AppError, ErrorCode, Message, MessageParam};
use serde_json::Value;

/// The parts of a response the mapper needs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FailedResponse<'a> {
    pub(crate) status: u16,
    pub(crate) headers: &'a BTreeMap<String, String>,
    pub(crate) body: &'a [u8],
}

/// What a Gitea error body says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ApiMessage {
    pub(crate) message: String,
    /// `errors[]` entries flattened to short strings.
    pub(crate) errors: Vec<String>,
}

impl ApiMessage {
    /// A message without field errors.
    pub(crate) fn text(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            errors: Vec::new(),
        }
    }
}

const MAX_MESSAGE: usize = 300;
const MAX_ERROR_BODY: usize = 65_536;
const DEFAULT_RATE_LIMIT_WAIT_MS: u64 = 60_000;
const MAX_RATE_LIMIT_WAIT_MS: u64 = 3_600_000;

/// At most 300 UTF-16 code units, then `...`.
fn clip(text: &str) -> String {
    if utf16_len(text) <= MAX_MESSAGE {
        text.to_owned()
    } else {
        format!("{}...", utf16_prefix(text, MAX_MESSAGE))
    }
}

/// Decodes bytes as UTF-8 text (invalid sequences become U+FFFD; TS `TextDecoder`).
pub(crate) fn text_of(body: &[u8]) -> String {
    decode_utf8(body)
}

/// `text.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim()`.
fn strip_html(text: &str) -> String {
    let mut no_tags = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        no_tags.push_str(rest.get(..open).unwrap_or_default());
        let after = rest.get(open + 1..).unwrap_or_default();
        if let Some(close) = after.find('>') {
            no_tags.push(' ');
            rest = after.get(close + 1..).unwrap_or_default();
        } else {
            no_tags.push('<');
            rest = after;
        }
    }
    no_tags.push_str(rest);
    let mut out = String::with_capacity(no_tags.len());
    let mut in_space = false;
    for c in no_tags.chars() {
        if is_js_whitespace(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out.trim_matches(is_js_whitespace).to_owned()
}

/// Extracts the message and error list of an error body; tolerates HTML and empty bodies.
/// Only the first 64 KiB of the body are read.
pub(crate) fn api_message(body: &[u8]) -> ApiMessage {
    let text = text_of(body.get(..MAX_ERROR_BODY).unwrap_or(body));
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return ApiMessage::text(clip(&strip_html(&text)));
    };
    let Some(obj) = parsed.as_object() else {
        return ApiMessage::default();
    };
    let message = obj
        .get("message")
        .and_then(Value::as_str)
        .map(clip)
        .unwrap_or_default();
    let errors = obj
        .get("errors")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .take(10)
                .filter_map(|e| {
                    e.as_str()
                        .or_else(|| e.get("message").and_then(Value::as_str))
                        .map(clip)
                })
                .collect()
        })
        .unwrap_or_default();
    ApiMessage { message, errors }
}

/// Case-insensitive (ASCII) substring test.
pub(crate) fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_ascii_lowercase().contains(needle)
}

/// Whether a response signals a rate limit.
pub(crate) fn is_rate_limited(res: &FailedResponse<'_>, msg: &ApiMessage) -> bool {
    if res.status == 429 {
        return true;
    }
    if res.status != 403 && res.status != 503 {
        return false;
    }
    if res
        .headers
        .get("x-ratelimit-remaining")
        .is_some_and(|v| v == "0")
    {
        return true;
    }
    if res.status == 403 && res.headers.contains_key("retry-after") {
        return true;
    }
    res.status == 403
        && (contains_ci(&msg.message, "rate limit")
            || contains_ci(&msg.message, "too many requests"))
}

/// `Math.min(max, Math.max(0, Math.ceil(ms)))`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=3_600_000 first"
)]
fn clamp_ms(ms: f64) -> u64 {
    if ms.is_nan() {
        return 0;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "one hour in milliseconds is exactly representable"
    )]
    let max = MAX_RATE_LIMIT_WAIT_MS as f64;
    ms.ceil().clamp(0.0, max) as u64
}

/// Milliseconds to wait before retrying a rate-limited request: `Retry-After` (seconds or an
/// HTTP date), else `X-RateLimit-Reset` (epoch seconds), else one minute. Never negative,
/// capped at one hour.
#[expect(
    clippy::cast_precision_loss,
    reason = "JavaScript computes these in doubles; epoch milliseconds fit exactly"
)]
pub(crate) fn retry_after_ms(headers: &BTreeMap<String, String>, now_ms: u64) -> u64 {
    let now = now_ms as f64;
    if let Some(ra) = headers.get("retry-after") {
        let secs = number(ra);
        if !ra.trim_matches(is_js_whitespace).is_empty()
            && let Some(secs) = secs
            && secs.is_finite()
        {
            return clamp_ms(secs * 1000.0);
        }
        if let Some(at) = date_parse(ra) {
            return clamp_ms(at as f64 - now);
        }
    }
    if let Some(reset) = headers.get("x-ratelimit-reset")
        && !reset.is_empty()
        && reset.bytes().all(|b| b.is_ascii_digit())
        && let Some(seconds) = number(reset)
    {
        return clamp_ms(seconds * 1000.0 - now);
    }
    DEFAULT_RATE_LIMIT_WAIT_MS
}

/// Context of a failed call, used for messages.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FailureContext<'a> {
    pub(crate) what: &'a str,
    pub(crate) now_ms: u64,
}

fn text_param(value: &str) -> MessageParam {
    MessageParam::Text(value.to_owned())
}

/// The default mapping of a non-2xx response.
pub(crate) fn map_failure(res: &FailedResponse<'_>, ctx: FailureContext<'_>) -> AppError {
    let msg = api_message(res.body);
    let text = if msg.message.is_empty() {
        format!("HTTP {}", res.status)
    } else {
        msg.message.clone()
    };
    let base = |e: AppError| {
        e.with_detail("status", u32::from(res.status))
            .with_detail("what", ctx.what)
    };
    if is_rate_limited(res, &msg) {
        let wait = retry_after_ms(res.headers, ctx.now_ms);
        return base(
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "gitea.rateLimited",
                    "The Gitea server rate limit was reached while {what}; retry in {seconds} s.",
                )
                .with_param("what", text_param(ctx.what))
                .with_param("seconds", wait.div_ceil(1000)),
            )
            .retryable(true),
        )
        .with_detail("reason", "rateLimited")
        .with_detail("retryAfterMs", wait);
    }
    match res.status {
        401 => base(AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "gitea.authFailed",
                "The Gitea server refused the credentials while {what}: {text}",
            )
            .with_param("what", text_param(ctx.what))
            .with_param("text", text),
        )),
        403 => {
            let e = base(AppError::new(
                ErrorCode::AuthFailed,
                Message::new(
                    "gitea.forbidden",
                    "The Gitea server denied access while {what}: {text}",
                )
                .with_param("what", text_param(ctx.what))
                .with_param("text", text),
            ));
            if contains_ci(&msg.message, "scope") {
                e.with_detail("reason", "missingScope")
            } else {
                e
            }
        }
        404 | 410 => base(AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "gitea.notFound",
                "Not found on the Gitea server while {what}: {text}",
            )
            .with_param("what", text_param(ctx.what))
            .with_param("text", text),
        )),
        422 => {
            let mut parts = vec![text];
            parts.extend(msg.errors.iter().cloned());
            base(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "gitea.invalid",
                    "The Gitea server rejected the input while {what}: {text}",
                )
                .with_param("what", text_param(ctx.what))
                .with_param("text", parts.join("; ")),
            ))
            .with_detail("errors", msg.errors)
        }
        status if status >= 500 => base(
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "gitea.serverError",
                    "The Gitea server answered {status} while {what}.",
                )
                .with_param("status", u32::from(status))
                .with_param("what", text_param(ctx.what)),
            )
            .retryable(true),
        ),
        status => base(
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "gitea.unexpectedStatus",
                    "The Gitea server answered {status} while {what}: {text}",
                )
                .with_param("status", u32::from(status))
                .with_param("what", text_param(ctx.what))
                .with_param("text", text),
            )
            .retryable(false),
        ),
    }
}

/// The message key of a `PreconditionFailed` reason (TS `gitea.precondition.<reason>`; Rust
/// keys are static).
fn precondition_key(reason: &str) -> &'static str {
    match reason {
        "alreadyExists" => "gitea.precondition.alreadyExists",
        "alreadyMerged" => "gitea.precondition.alreadyMerged",
        "closed" => "gitea.precondition.closed",
        "conflict" => "gitea.precondition.conflict",
        "draft" => "gitea.precondition.draft",
        "headChanged" => "gitea.precondition.headChanged",
        "notMergeable" => "gitea.precondition.notMergeable",
        _ => "gitea.precondition",
    }
}

/// A `PreconditionFailed` error with a machine-readable `reason`.
pub(crate) fn precondition(reason: &str, what: &str, msg: &ApiMessage, status: u16) -> AppError {
    let text = if msg.message.is_empty() {
        reason
    } else {
        msg.message.as_str()
    };
    AppError::new(
        ErrorCode::PreconditionFailed,
        Message::new(
            precondition_key(reason),
            "The Gitea server refused the change while {what}: {text}",
        )
        .with_param("what", text_param(what))
        .with_param("text", text_param(text)),
    )
    .with_detail("reason", reason)
    .with_detail("status", u32::from(status))
    .with_detail("what", what)
}

/// A malformed or unexpected payload.
pub(crate) fn bad_payload(what: &str, detail: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "gitea.badPayload",
            "Unexpected Gitea response while {what}: {detail}",
        )
        .with_param("what", text_param(what))
        .with_param("detail", text_param(detail)),
    )
    .with_detail("what", what)
}

/// Milliseconds as a `Duration`.
pub(crate) fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[cfg(test)]
#[path = "errors_tests.rs"]
mod tests;

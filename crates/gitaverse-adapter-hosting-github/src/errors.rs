//! HTTP status to `AppError` mapping following the conventions of the hosting port (port of
//! `errors.ts`): 401/403 are `AuthFailed`, 404/410 `NotFound`, 422 `InvalidArgument`, rate
//! limits and 5xx retryable `Io`. Messages carry GitHub's own text (length-bounded);
//! `AppError::new` redacts secrets.

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::{
    date_parse, decode_utf8, is_js_whitespace, number, utf16_len, utf16_prefix,
};
use gitaverse_hosting_common::json::JsonExt;
use gitaverse_kernel::{AppError, ErrorCode, Message};
use serde_json::Value;

use crate::config::js_trim;

/// The parts of a failed response the mapper needs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FailedResponse<'a> {
    /// Status code.
    pub(crate) status: u16,
    /// Lower-case header names.
    pub(crate) headers: &'a BTreeMap<String, String>,
    /// Response body.
    pub(crate) body: &'a [u8],
}

/// What a GitHub error body says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ApiMessage {
    /// The `message` field (or the text of an HTML page), clipped.
    pub(crate) message: String,
    /// `errors[]` entries flattened to short strings.
    pub(crate) errors: Vec<String>,
}

impl ApiMessage {
    /// The message and the errors joined by spaces (TS `failText` of the provider).
    pub(crate) fn fail_text(&self) -> String {
        std::iter::once(self.message.as_str())
            .chain(self.errors.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Longest message kept, in UTF-16 code units (TS `text.length`).
const MAX_MESSAGE: usize = 300;
/// Bodies are read up to this many bytes for their message.
const MAX_ERROR_BODY: usize = 65_536;
/// Wait when a rate limit names no reset time.
const DEFAULT_RATE_LIMIT_WAIT_MS: u64 = 60_000;
/// Longest wait reported for a rate limit.
const MAX_RATE_LIMIT_WAIT_MS: u64 = 3_600_000;

fn clip(text: &str) -> String {
    if utf16_len(text) <= MAX_MESSAGE {
        text.to_owned()
    } else {
        format!("{}...", utf16_prefix(text, MAX_MESSAGE))
    }
}

/// Decodes bytes as UTF-8 text (invalid sequences become U+FFFD, a BOM is dropped).
pub(crate) fn text_of(body: &[u8]) -> String {
    decode_utf8(body)
}

/// `text.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim()`.
fn strip_html(text: &str) -> String {
    let mut no_tags = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let (before, from_open) = rest.split_at(open);
        no_tags.push_str(before);
        if let Some(close) = from_open.find('>') {
            no_tags.push(' ');
            rest = from_open.get(close + 1..).unwrap_or_default();
        } else {
            // No closing `>`: the regex does not match, the rest stays as it is.
            no_tags.push_str(from_open);
            rest = "";
        }
    }
    no_tags.push_str(rest);
    let mut collapsed = String::with_capacity(no_tags.len());
    let mut in_space = false;
    for c in no_tags.chars() {
        if is_js_whitespace(c) {
            if !in_space {
                collapsed.push(' ');
            }
            in_space = true;
        } else {
            collapsed.push(c);
            in_space = false;
        }
    }
    js_trim(&collapsed).to_owned()
}

/// Extracts the message and error list of an error body; tolerates HTML and empty bodies.
pub(crate) fn api_message(body: &[u8]) -> ApiMessage {
    let text = text_of(body.get(..MAX_ERROR_BODY).unwrap_or(body));
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return ApiMessage {
            message: clip(&strip_html(&text)),
            errors: Vec::new(),
        };
    };
    let Some(object) = parsed.as_obj() else {
        return ApiMessage::default();
    };
    let message = object.str("message").map(clip).unwrap_or_default();
    let mut errors = Vec::new();
    for entry in object.array("errors").iter().take(10) {
        match entry {
            Value::String(text) => errors.push(clip(text)),
            Value::Object(e) => {
                let parts: Vec<&str> = ["resource", "field", "code", "message"]
                    .iter()
                    .filter_map(|k| e.str(k))
                    .filter(|v| !v.is_empty())
                    .collect();
                if !parts.is_empty() {
                    errors.push(clip(&parts.join(" ")));
                }
            }
            _ => {}
        }
    }
    ApiMessage { message, errors }
}

/// Whether a response signals a rate limit (primary or secondary).
pub(crate) fn is_rate_limited(res: &FailedResponse<'_>, msg: &ApiMessage) -> bool {
    match res.status {
        429 => true,
        403 => {
            res.headers.get("x-ratelimit-remaining").map(String::as_str) == Some("0")
                || res.headers.contains_key("retry-after")
                || {
                    let lower = msg.message.to_lowercase();
                    lower.contains("rate limit")
                        || lower.contains("abuse detection")
                        || lower.contains("too many requests")
                }
        }
        _ => false,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "the value is clamped to 0..=3_600_000 first, as JavaScript's Math.min/max/ceil"
)]
fn clamp_wait(ms: f64) -> u64 {
    // `f64::max` returns the other operand for NaN, as `Math.max(0, NaN)` would not: no NaN
    // reaches here (finite seconds, integer dates and resets).
    ms.ceil().max(0.0).min(MAX_RATE_LIMIT_WAIT_MS as f64) as u64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "JavaScript computes these differences in doubles"
)]
fn as_f64(ms: i64) -> f64 {
    ms as f64
}

/// Milliseconds to wait before retrying a rate-limited request: `Retry-After` (seconds or an
/// HTTP date), else `X-RateLimit-Reset` (epoch seconds), else one minute. Never negative,
/// capped at one hour.
pub(crate) fn retry_after_ms(headers: &BTreeMap<String, String>, now_ms: i64) -> u64 {
    if let Some(ra) = headers.get("retry-after") {
        if !js_trim(ra).is_empty()
            && let Some(secs) = number(ra).filter(|s| s.is_finite())
        {
            return clamp_wait(secs * 1000.0);
        }
        if let Some(at) = date_parse(ra) {
            return clamp_wait(as_f64(at) - as_f64(now_ms));
        }
    }
    if let Some(reset) = headers.get("x-ratelimit-reset")
        && !reset.is_empty()
        && reset.bytes().all(|b| b.is_ascii_digit())
        && let Some(secs) = number(reset)
    {
        return clamp_wait(secs * 1000.0 - as_f64(now_ms));
    }
    DEFAULT_RATE_LIMIT_WAIT_MS
}

/// Context of a failed call, used for messages.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FailureContext<'a> {
    /// Short phrase ("listing pull requests").
    pub(crate) what: &'a str,
    /// The wall clock in milliseconds since the Unix epoch.
    pub(crate) now_ms: i64,
}

/// The default mapping of a non-2xx response.
pub(crate) fn map_failure(res: &FailedResponse<'_>, ctx: FailureContext<'_>) -> AppError {
    let msg = api_message(res.body);
    let text = if msg.message.is_empty() {
        format!("HTTP {}", res.status)
    } else {
        msg.message.clone()
    };
    let status = u32::from(res.status);
    let with_base = |e: AppError| -> AppError {
        e.with_detail("status", status)
            .with_detail("what", ctx.what)
    };
    if is_rate_limited(res, &msg) {
        let wait = retry_after_ms(res.headers, ctx.now_ms);
        return with_base(
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "github.rateLimited",
                    "GitHub rate limit reached while {what}; retry in {seconds} s.",
                )
                .with_param("what", ctx.what)
                .with_param("seconds", wait.div_ceil(1000)),
            )
            .retryable(true),
        )
        .with_detail("reason", "rateLimited")
        .with_detail("retryAfterMs", wait);
    }
    match res.status {
        401 => with_base(AppError::new(
            ErrorCode::AuthFailed,
            Message::new(
                "github.authFailed",
                "GitHub refused the credentials while {what}: {text}",
            )
            .with_param("what", ctx.what)
            .with_param("text", text),
        )),
        403 => {
            let e = with_base(AppError::new(
                ErrorCode::AuthFailed,
                Message::new(
                    "github.forbidden",
                    "GitHub denied access while {what}: {text}",
                )
                .with_param("what", ctx.what)
                .with_param("text", text),
            ));
            if res.headers.contains_key("x-github-sso") {
                e.with_detail("ssoRequired", true)
            } else {
                e
            }
        }
        404 | 410 => with_base(AppError::new(
            ErrorCode::NotFound,
            Message::new(
                "github.notFound",
                "Not found on GitHub while {what}: {text}",
            )
            .with_param("what", ctx.what)
            .with_param("text", text),
        )),
        422 => {
            let joined = std::iter::once(text.as_str())
                .chain(msg.errors.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join("; ");
            with_base(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "github.invalid",
                    "GitHub rejected the input while {what}: {text}",
                )
                .with_param("what", ctx.what)
                .with_param("text", joined),
            ))
            .with_detail("errors", msg.errors)
        }
        s if s >= 500 => with_base(
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "github.serverError",
                    "GitHub answered {status} while {what}.",
                )
                .with_param("status", status)
                .with_param("what", ctx.what),
            )
            .retryable(true),
        ),
        _ => with_base(
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "github.unexpectedStatus",
                    "GitHub answered {status} while {what}: {text}",
                )
                .with_param("status", status)
                .with_param("what", ctx.what)
                .with_param("text", text),
            )
            .retryable(false),
        ),
    }
}

/// The `PreconditionFailed` reasons the adapter reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Precondition {
    /// The repository, pull request or key exists already.
    AlreadyExists,
    /// The repository does not allow draft pull requests.
    Draft,
    /// The pull request cannot be merged.
    NotMergeable,
    /// The head moved since the caller looked.
    HeadChanged,
    /// The diff is too large to render.
    DiffTooLarge,
}

impl Precondition {
    fn reason(self) -> &'static str {
        match self {
            Self::AlreadyExists => "alreadyExists",
            Self::Draft => "draft",
            Self::NotMergeable => "notMergeable",
            Self::HeadChanged => "headChanged",
            Self::DiffTooLarge => "diffTooLarge",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::AlreadyExists => "github.precondition.alreadyExists",
            Self::Draft => "github.precondition.draft",
            Self::NotMergeable => "github.precondition.notMergeable",
            Self::HeadChanged => "github.precondition.headChanged",
            Self::DiffTooLarge => "github.precondition.diffTooLarge",
        }
    }
}

/// A `PreconditionFailed` error with a machine-readable `reason`.
pub(crate) fn precondition(
    reason: Precondition,
    what: &str,
    msg: &ApiMessage,
    status: u16,
) -> AppError {
    let text = if msg.message.is_empty() {
        reason.reason().to_owned()
    } else {
        msg.message.clone()
    };
    AppError::new(
        ErrorCode::PreconditionFailed,
        Message::new(
            reason.key(),
            "GitHub refused the change while {what}: {text}",
        )
        .with_param("what", what)
        .with_param("text", text),
    )
    .with_detail("reason", reason.reason())
    .with_detail("status", u32::from(status))
    .with_detail("what", what)
}

/// A malformed or unexpected payload.
pub(crate) fn bad_payload(what: &str, detail: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "github.badPayload",
            "Unexpected GitHub response while {what}: {detail}",
        )
        .with_param("what", what)
        .with_param("detail", detail),
    )
    .with_detail("what", what)
}

#[cfg(test)]
mod tests;

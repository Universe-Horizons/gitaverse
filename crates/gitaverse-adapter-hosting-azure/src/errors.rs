//! Maps Azure DevOps HTTP failures onto the shared `AppError` conventions of hosting providers
//! (port of `errors.ts`).

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::{is_js_whitespace, number, utf16_len, utf16_prefix};
use gitaverse_hosting_common::json::{JsonExt, parse_json};
use gitaverse_kernel::{AppError, ErrorCode, Message};

use crate::util::{decode_uri_component, js_trim};

/// What an Azure error body says (all optional; the service is inconsistent across endpoints).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AzureFailure {
    /// HTTP status.
    pub(crate) status: u16,
    /// One-line message, at most 400 UTF-16 code units.
    pub(crate) message: String,
    /// `typeKey` of the service exception (`GitPullRequestExistsException`), if any.
    pub(crate) type_key: Option<String>,
    /// Seconds from `Retry-After` (or `X-RateLimit-Delay`), if present.
    pub(crate) retry_after_seconds: Option<f64>,
}

const MAX_MESSAGE: usize = 400;

/// Collapses white space runs to one space, trims, and cuts to 400 UTF-16 code units (with an
/// ellipsis).
fn clip(text: &str) -> String {
    let mut one_line = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_js_whitespace(c) {
            in_space = true;
        } else {
            if in_space && !one_line.is_empty() {
                one_line.push(' ');
            }
            in_space = false;
            one_line.push(c);
        }
    }
    if utf16_len(&one_line) <= MAX_MESSAGE {
        one_line
    } else {
        format!("{}…", utf16_prefix(&one_line, MAX_MESSAGE - 1))
    }
}

fn header_seconds(headers: &BTreeMap<String, String>) -> Option<f64> {
    ["retry-after", "x-ratelimit-delay"]
        .iter()
        .filter_map(|name| headers.get(*name))
        .filter_map(|raw| number(js_trim(raw)))
        .find(|n| n.is_finite() && *n >= 0.0)
}

/// `^\s*<(!doctype|html)` (case-insensitive).
fn looks_html(body: &str) -> bool {
    let rest = body.trim_start_matches(is_js_whitespace);
    let Some(tag) = rest.strip_prefix('<') else {
        return false;
    };
    ["!doctype", "html"].iter().any(|name| {
        tag.get(..name.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(name))
    })
}

/// Reads the failure description of a non-success response.
pub(crate) fn read_failure(
    status: u16,
    headers: &BTreeMap<String, String>,
    body_text: &str,
) -> AzureFailure {
    let json = parse_json(body_text.as_bytes()).filter(serde_json::Value::is_object);
    let service_error = headers.get("x-tfs-serviceerror");
    let message = json
        .as_ref()
        .and_then(|j| j.str("message"))
        .map(str::to_owned)
        .or_else(|| {
            service_error.map(|raw| decode_uri_component(raw).unwrap_or_else(|| raw.clone()))
        })
        .or_else(|| {
            (!js_trim(body_text).is_empty() && !looks_html(body_text) && json.is_none())
                .then(|| body_text.to_owned())
        })
        .unwrap_or_else(|| format!("HTTP {status}"));
    AzureFailure {
        status,
        message: clip(&message),
        type_key: json
            .as_ref()
            .and_then(|j| j.str("typeKey"))
            .map(str::to_owned),
        retry_after_seconds: header_seconds(headers),
    }
}

/// `Math.ceil(ms / 1000)` for a non-negative millisecond count.
fn ceil_seconds(ms: i64) -> i64 {
    if ms <= 0 { 0 } else { (ms + 999) / 1000 }
}

/// The `Io` error of a rate-limited call.
pub(crate) fn rate_limited_error(retry_after_ms: i64, failure: Option<&AzureFailure>) -> AppError {
    let error = AppError::new(
        ErrorCode::Io,
        Message::new(
            "hosting.azure.rateLimited",
            "Azure DevOps is rate limiting requests; retry in {seconds} s.",
        )
        .with_param("seconds", ceil_seconds(retry_after_ms)),
    )
    .retryable(true)
    .with_detail("reason", "rateLimited")
    .with_detail("retryAfterMs", retry_after_ms);
    match failure {
        Some(f) => error.with_detail("status", i64::from(f.status)),
        None => error,
    }
}

/// `/_signin|\/_login|login\.microsoftonline/i`.
fn is_sign_in_location(location: &str) -> bool {
    let lower = location.to_ascii_lowercase();
    lower.contains("_signin")
        || lower.contains("/_login")
        || lower.contains("login.microsoftonline")
}

/// Whether a failure is the sign-in page Azure serves for a bad PAT instead of a 401.
pub(crate) fn is_sign_in_response(status: u16, headers: &BTreeMap<String, String>) -> bool {
    if status == 203 {
        return true;
    }
    if (300..400).contains(&status) {
        return is_sign_in_location(headers.get("location").map_or("", String::as_str));
    }
    false
}

fn message_key(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::AuthFailed => "hosting.azure.AuthFailed",
        ErrorCode::NotFound => "hosting.azure.NotFound",
        ErrorCode::InvalidArgument => "hosting.azure.InvalidArgument",
        ErrorCode::PreconditionFailed => "hosting.azure.PreconditionFailed",
        _ => "hosting.azure.Io",
    }
}

/// `NotFoundException$|DoesNotExist` (case-insensitive).
fn is_not_found_type(type_key: &str) -> bool {
    let lower = type_key.to_ascii_lowercase();
    lower.ends_with("notfoundexception") || lower.contains("doesnotexist")
}

/// The `round(seconds * 1000)` of a `Retry-After` value.
pub(crate) fn seconds_to_ms(seconds: f64) -> i64 {
    let ms = (seconds * 1000.0).round();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "saturating float-to-int conversion of a non-negative finite delay"
    )]
    let ms = ms as i64;
    ms
}

/// The generic mapping; operations refine it through `on_error` before this runs.
pub(crate) fn error_from_failure(f: &AzureFailure, fallback_retry_ms: i64) -> AppError {
    let make = |code: ErrorCode| {
        let error = AppError::new(
            code,
            Message::new(message_key(code), "Azure DevOps: {message}")
                .with_param("message", f.message.clone()),
        )
        .with_detail("status", i64::from(f.status));
        match &f.type_key {
            Some(key) => error.with_detail("typeKey", key.clone()),
            None => error,
        }
    };

    if f.status == 429 || (f.status == 403 && f.retry_after_seconds.is_some()) {
        let ms = f
            .retry_after_seconds
            .map_or(fallback_retry_ms, seconds_to_ms);
        return rate_limited_error(ms, Some(f));
    }
    if f.type_key.as_deref().is_some_and(is_not_found_type) {
        return make(ErrorCode::NotFound);
    }
    match f.status {
        401 | 403 | 203 => make(ErrorCode::AuthFailed),
        404 | 410 => make(ErrorCode::NotFound),
        400 | 422 => make(ErrorCode::InvalidArgument),
        409 => {
            let exists = f
                .type_key
                .as_deref()
                .is_some_and(|k| k.to_ascii_lowercase().contains("exists"));
            let lower = f.message.to_ascii_lowercase();
            let reason = if exists || lower.contains("already exists") || lower.contains("tf401179")
            {
                "alreadyExists"
            } else {
                "conflict"
            };
            make(ErrorCode::PreconditionFailed).with_detail("reason", reason)
        }
        412 => make(ErrorCode::PreconditionFailed).with_detail("reason", "stale"),
        status => make(ErrorCode::Io).retryable(status >= 500),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn reads_messages_from_json_the_tfs_header_or_plain_text() {
        let none = headers(&[]);
        assert_eq!(
            read_failure(400, &none, r#"{"message":"bad","typeKey":"X"}"#),
            AzureFailure {
                status: 400,
                message: "bad".into(),
                type_key: Some("X".into()),
                retry_after_seconds: None,
            }
        );
        let tfs = headers(&[
            ("x-tfs-serviceerror", "TF1%3A%20no"),
            ("retry-after", " 2 "),
        ]);
        let f = read_failure(403, &tfs, "");
        assert_eq!(f.message, "TF1: no");
        assert_eq!(f.retry_after_seconds, Some(2.0));
        let broken = headers(&[("x-tfs-serviceerror", "100%")]);
        assert_eq!(read_failure(403, &broken, "").message, "100%");
        assert_eq!(
            read_failure(500, &none, "oops\n  there").message,
            "oops there"
        );
        assert_eq!(
            read_failure(500, &none, " <!DOCTYPE html><p>x</p>").message,
            "HTTP 500"
        );
        assert_eq!(read_failure(500, &none, "[1]").message, "[1]");
        let bad_delay = headers(&[("retry-after", "soon"), ("x-ratelimit-delay", "-1")]);
        assert_eq!(read_failure(429, &bad_delay, "").retry_after_seconds, None);
    }

    #[test]
    fn clips_long_messages_to_400_code_units() {
        let long = "é".repeat(500);
        let clipped = clip(&long);
        assert_eq!(utf16_len(&clipped), 400);
        assert!(clipped.ends_with('…'));
        assert_eq!(clip("  a \t b  "), "a b");
    }

    #[test]
    fn recognises_sign_in_responses() {
        assert!(is_sign_in_response(203, &headers(&[])));
        assert!(is_sign_in_response(
            302,
            &headers(&[("location", "https://login.microsoftonline.com/x")])
        ));
        assert!(!is_sign_in_response(
            302,
            &headers(&[("location", "/acme/_apis")])
        ));
        assert!(!is_sign_in_response(401, &headers(&[])));
    }

    #[test]
    fn rate_limits_round_up_the_seconds_of_the_message() {
        let e = rate_limited_error(1500, None);
        assert_eq!(
            e.message().param("seconds"),
            Some(&gitaverse_kernel::MessageParam::Number(2))
        );
        assert!(e.details().get("status").is_none());
        assert!(e.is_retryable());
    }
}

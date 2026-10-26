//! Small shared helpers: error construction, JSON narrowing and input validation (port of
//! `util.ts`).

use std::borrow::Cow;

pub(crate) use gitaverse_hosting_common::js::{decode_uri_component, trim as js_trim};
use gitaverse_hosting_common::js::{utf16_len, utf16_prefix};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde_json::Value;

/// An adapter error (redacted by `AppError::new`); `retryable` overrides the code's default.
pub(crate) fn dc_error(
    code: ErrorCode,
    key: &'static str,
    fallback: impl Into<Cow<'static, str>>,
    retryable: Option<bool>,
) -> AppError {
    let error = AppError::new(code, Message::new(key, fallback));
    match retryable {
        Some(r) => error.retryable(r),
        None => error,
    }
}

/// `Err(Unsupported)` naming the missing feature (`details.feature`).
pub(crate) fn unsupported<T>(feature: &str, fallback: &'static str) -> Result<T> {
    Err(dc_error(
        ErrorCode::Unsupported,
        "bitbucketDc.unsupported",
        fallback,
        None,
    )
    .with_detail("feature", feature))
}

/// `Err(InvalidArgument)` with `key` and `fallback`.
pub(crate) fn invalid<T>(key: &'static str, fallback: impl Into<Cow<'static, str>>) -> Result<T> {
    Err(dc_error(ErrorCode::InvalidArgument, key, fallback, None))
}

/// A response did not have the documented shape (TS `MalformedResponse`); [`guard`] turns it
/// into `Err(Io)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Malformed(pub(crate) String);

impl Malformed {
    pub(crate) fn new(what: impl Into<String>) -> Self {
        Self(what.into())
    }
}

/// The result of a mapper.
pub(crate) type Mapped<T> = std::result::Result<T, Malformed>;

/// Turns a [`Malformed`] into `Err(Io)` naming the response (never retried).
pub(crate) fn guard<T>(what: &str, mapped: Mapped<T>) -> Result<T> {
    mapped.map_err(|m| {
        dc_error(
            ErrorCode::Io,
            "bitbucketDc.malformed",
            format!("Bitbucket sent an unexpected {what} response."),
            None,
        )
        .with_detail("problem", m.0)
    })
}

/// Required object (TS `reqRec`).
pub(crate) fn req_rec<'a>(x: Option<&'a Value>, what: &str) -> Mapped<&'a JsonObject> {
    x.and_then(Value::as_object)
        .ok_or_else(|| Malformed::new(format!("{what} is not an object")))
}

/// Required array (TS `reqArr`).
pub(crate) fn req_arr<'a>(x: Option<&'a Value>, what: &str) -> Mapped<&'a [Value]> {
    x.and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| Malformed::new(format!("{what} is not an array")))
}

/// Optional string field of an optional object (TS `optStr`).
pub(crate) fn opt_str<'a>(r: Option<&'a JsonObject>, k: &str) -> Option<&'a str> {
    r.and_then(|r| r.str(k))
}

/// Required non-empty string field (TS `reqStr`).
pub(crate) fn req_str<'a>(r: &'a JsonObject, k: &str, what: &str) -> Mapped<&'a str> {
    match r.str(k) {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(Malformed::new(format!("{what}.{k} is missing"))),
    }
}

/// Optional boolean field (TS `optBool`).
pub(crate) fn opt_bool(r: Option<&JsonObject>, k: &str) -> Option<bool> {
    r.and_then(|r| r.bool(k))
}

/// The largest integer JavaScript represents exactly (`Number.MAX_SAFE_INTEGER`).
pub(crate) const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// `n` as a `u64` when it is a safe integer (TS `Number.isSafeInteger(n) && n >= 0`).
pub(crate) fn safe_uint(n: f64) -> Option<u64> {
    if n.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&n) {
        return None;
    }
    format!("{n:.0}").parse().ok()
}

/// `String(n)` for the numbers the server sends (integers print without a fraction).
pub(crate) fn js_number_string(n: f64) -> String {
    format!("{n}")
}

/// Whether `s` contains a C0 control character or DEL.
pub(crate) fn has_control_char(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// Epoch milliseconds to whole Unix seconds (0 for anything unusable).
pub(crate) fn to_seconds(ms: Option<f64>) -> i64 {
    match ms {
        Some(ms) if ms >= 0.0 => {
            let secs = (ms / 1000.0).floor();
            format!("{secs:.0}").parse().unwrap_or(0)
        }
        _ => 0,
    }
}

/// Lower-case host without trailing dot.
pub(crate) fn normalize_host(host: &str) -> String {
    let h = js_trim(host).to_lowercase();
    match h.strip_suffix('.') {
        Some(stripped) => stripped.to_owned(),
        None => h,
    }
}

/// The host name without `:port`.
pub(crate) fn host_name(host: &str) -> &str {
    if host.starts_with('[') {
        return match host.find(']') {
            Some(close) => host.get(..=close).unwrap_or(host),
            None => host,
        };
    }
    match host.rfind(':') {
        Some(colon) => host.get(..colon).unwrap_or(host),
        None => host,
    }
}

/// Truncates to `max` UTF-16 units without splitting a surrogate pair, adding `…` when cut.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    if utf16_len(text) <= max {
        return text.to_owned();
    }
    format!("{}…", utf16_prefix(text, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_convert_like_javascript() {
        assert_eq!(safe_uint(7.0), Some(7));
        assert_eq!(safe_uint(1.5), None);
        assert_eq!(safe_uint(-1.0), None);
        assert_eq!(safe_uint(9_007_199_254_740_992.0), None);
        assert_eq!(js_number_string(7.0), "7");
        assert_eq!(js_number_string(1.5), "1.5");
        assert_eq!(to_seconds(Some(1_700_000_000_999.0)), 1_700_000_000);
        assert_eq!(to_seconds(Some(-1.0)), 0);
        assert_eq!(to_seconds(None), 0);
    }

    #[test]
    fn decode_uri_component_refuses_malformed_escapes() {
        assert_eq!(decode_uri_component("jos%C3%A9").as_deref(), Some("josé"));
        assert_eq!(decode_uri_component("a%2Fb").as_deref(), Some("a/b"));
        assert_eq!(decode_uri_component("100%"), None);
        assert_eq!(decode_uri_component("%zz"), None);
        assert_eq!(decode_uri_component("%C3"), None);
        // JavaScript refuses a signed escape (`u8::from_str_radix` would read it as 0x05).
        assert_eq!(decode_uri_component("%+5"), None);
    }

    #[test]
    fn hosts_and_truncation() {
        assert_eq!(normalize_host(" Git.Example. "), "git.example");
        assert_eq!(host_name("h:7999"), "h");
        assert_eq!(host_name("[::1]:7999"), "[::1]");
        assert_eq!(host_name("[::1"), "[::1");
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abcd", 3), "abc…");
        assert_eq!(truncate("a😀", 2), "a…");
        assert!(has_control_char("a\u{7f}"));
        assert!(!has_control_char("a b"));
    }
}

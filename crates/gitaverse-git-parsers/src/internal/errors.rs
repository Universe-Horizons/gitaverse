//! The `ParseError` every parser returns. Port of `internal/errors.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Message};

use super::utf8::decode_utf8;

/// Maximum excerpt length, in UTF-16 code units (JavaScript's `String.length`) for text excerpts
/// and in bytes for byte excerpts, as in TypeScript.
const EXCERPT_MAX: usize = 80;

/// The offending input attached to a parse error.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Near<'a> {
    /// Raw bytes (decoded lossily, at most 80 bytes).
    Bytes(&'a [u8]),
    /// Text (truncated to 80 UTF-16 code units plus `...`).
    Text(&'a str),
}

impl<'a> From<&'a [u8]> for Near<'a> {
    fn from(value: &'a [u8]) -> Self {
        Self::Bytes(value)
    }
}

impl<'a> From<&'a Vec<u8>> for Near<'a> {
    fn from(value: &'a Vec<u8>) -> Self {
        Self::Bytes(value)
    }
}

impl<'a> From<&'a str> for Near<'a> {
    fn from(value: &'a str) -> Self {
        Self::Text(value)
    }
}

impl<'a> From<&'a String> for Near<'a> {
    fn from(value: &'a String) -> Self {
        Self::Text(value)
    }
}

/// The longest prefix of `text` of at most `max` UTF-16 code units, ending on a character
/// boundary.
fn utf16_prefix(text: &str, max: usize) -> Option<&str> {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return text.get(..at);
        }
    }
    None
}

fn excerpt(near: Near<'_>) -> String {
    match near {
        Near::Bytes(b) => decode_utf8(b.get(..EXCERPT_MAX).unwrap_or(b)).into_owned(),
        Near::Text(t) => match utf16_prefix(t, EXCERPT_MAX) {
            Some(prefix) => format!("{prefix}..."),
            None => t.to_owned(),
        },
    }
}

/// Builds the `ParseError` returned when git output does not match the expected grammar.
/// Parsers never guess: a mismatch is reported, not repaired.
///
/// Details: `parser`, `reason`, `record` (the 0-based record or line number, when counted) and
/// `near` (a short excerpt of the offending input, redacted by [`AppError`]).
pub(crate) fn parse_error(
    parser: &'static str,
    reason: impl Into<String>,
    record: Option<usize>,
    near: Option<Near<'_>>,
) -> AppError {
    let reason = reason.into();
    let mut e = AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.parse.gitOutput",
            "Unexpected output from git ({parser}): {reason}.",
        )
        .with_param("parser", parser)
        .with_param("reason", reason.clone()),
    )
    .with_detail("parser", parser)
    .with_detail("reason", reason);
    if let Some(record) = record {
        e = e.with_detail("record", record);
    }
    if let Some(near) = near {
        e = e.with_detail("near", excerpt(near));
    }
    e
}

/// `Err(parse_error(...))`.
pub(crate) fn parse_fail<T>(
    parser: &'static str,
    reason: impl Into<String>,
    record: Option<usize>,
    near: Option<Near<'_>>,
) -> gitaverse_kernel::Result<T> {
    Err(parse_error(parser, reason, record, near))
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::{DetailValue, MessageParam};

    use super::*;

    #[test]
    fn builds_a_parse_error_with_parser_reason_record_and_a_truncated_excerpt() {
        let long = "x".repeat(200);
        let e = parse_error(
            "p",
            "bad thing",
            Some(3),
            Some(Near::Bytes(long.as_bytes())),
        );
        assert_eq!(e.code(), ErrorCode::ParseError);
        assert!(!e.is_retryable());
        assert_eq!(
            e.message().param("parser"),
            Some(&MessageParam::Text("p".into()))
        );
        assert_eq!(
            e.message().param("reason"),
            Some(&MessageParam::Text("bad thing".into()))
        );
        assert_eq!(e.message().params.len(), 2);
        assert_eq!(e.details().get("record"), Some(&DetailValue::Int(3)));
        let near = e
            .details()
            .get("near")
            .and_then(DetailValue::as_str)
            .unwrap();
        assert!(near.len() <= 80);
    }

    #[test]
    fn truncates_a_long_string_excerpt_with_an_ellipsis_and_omits_absent_context() {
        let long = "y".repeat(100);
        let e = parse_error("p", "r", None, Some(Near::Text(&long)));
        assert_eq!(
            e.details().get("near").and_then(DetailValue::as_str),
            Some(format!("{}...", "y".repeat(80)).as_str())
        );
        assert_eq!(e.details().get("record"), None);
        let bare = parse_error("p", "r", None, None);
        let keys: Vec<_> = bare.details().extra().keys().cloned().collect();
        assert_eq!(keys, ["parser", "reason"]);
        assert_eq!(
            bare.details().get("parser").and_then(DetailValue::as_str),
            Some("p")
        );
    }

    #[test]
    fn parse_fail_wraps_it_in_err() {
        let r: gitaverse_kernel::Result<()> = parse_fail("p", "r", None, None);
        assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError);
    }

    #[test]
    fn counts_the_excerpt_limit_in_utf16_units() {
        // 40 emoji are 80 UTF-16 units: no ellipsis; 41 are cut after 40.
        let forty = "😀".repeat(40);
        assert_eq!(excerpt(Near::Text(&forty)), forty);
        let forty_one = "😀".repeat(41);
        assert_eq!(excerpt(Near::Text(&forty_one)), format!("{forty}..."));
    }
}

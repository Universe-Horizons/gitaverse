//! Error constructors shared by the workspaces module (all messages are translatable keys), plus
//! the string rules the TS code got from JavaScript (`trim`, `\s`, UTF-16 lengths and
//! comparisons). Port of `workspaces/internal/errors.ts`.

use std::cmp::Ordering;

use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message};

/// A [`Message`] with an `error.workspaces.*` key (TS `fail`/`invalid` prefixed the key).
macro_rules! ws_message {
    ($key:literal, $fallback:expr) => {
        gitaverse_kernel::Message::new(concat!("error.workspaces.", $key), $fallback)
    };
}
pub(crate) use ws_message;

/// `InvalidArgument` with an `error.workspaces.*` message.
pub(crate) fn invalid(message: Message) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

/// An error of any code with an `error.workspaces.*` message.
pub(crate) fn fail(code: ErrorCode, message: Message) -> AppError {
    AppError::new(code, message)
}

/// The cancellation error when `o` is already cancelled (TS `abortedError`).
pub(crate) fn aborted_error(o: &CallOptions) -> Option<AppError> {
    o.cancel.check().err()
}

/// `Internal` for a defect caught at a boundary (TS `error.workspaces.unexpected`).
pub(crate) fn unexpected() -> AppError {
    AppError::new(
        ErrorCode::Internal,
        ws_message!("unexpected", "An unexpected error occurred."),
    )
}

/// The message of a caught panic payload (`panic!("...")` carries a `&str` or a `String`).
pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

/// The `reason` detail of an error (TS `e.details['reason']`).
pub(crate) fn reason_of(e: &AppError) -> Option<&str> {
    e.details()
        .get("reason")
        .and_then(gitaverse_kernel::DetailValue::as_str)
}

/// True for strings containing ASCII control characters (including NUL, CR, LF, DEL).
pub(crate) fn has_control_chars(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')
}

/// JavaScript `WhiteSpace` and `LineTerminator` (what `\s` and `String.prototype.trim` match).
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// JavaScript `String.prototype.trim`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JavaScript `length`: UTF-16 code units (what zod's `.min`/`.max` count).
pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JavaScript `a < b` on strings: UTF-16 code unit order.
pub(crate) fn js_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The milliseconds of a clock reading (the TS `clock.now()` unit).
pub(crate) fn millis(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_string_helpers() {
        assert_eq!(js_trim("\u{feff} a \u{3000}"), "a");
        assert_eq!(js_len("\u{1F600}"), 2);
        assert!(has_control_chars("a\u{7f}"));
        assert!(has_control_chars("a\nb"));
        assert!(!has_control_chars("é"));
        assert_eq!(js_cmp("a", "b"), Ordering::Less);
        // U+FF5E sorts before U+1F600 by code point, after it by UTF-16 code unit.
        assert_eq!(js_cmp("\u{ff5e}", "\u{1F600}"), Ordering::Greater);
        assert_eq!(panic_text(&"boom"), "boom");
        assert_eq!(panic_text(&String::from("bang")), "bang");
        assert_eq!(panic_text(&1_u8), "panic");
    }
}

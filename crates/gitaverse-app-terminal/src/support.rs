//! Errors and text measures of the terminal module. Port of `terminal/support.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Message};

/// An `AppError` with a `terminal.*` message key (TS `terminalError`). `key` is the full key,
/// `terminal.` prefix included, because message keys are `&'static str`.
pub(crate) fn terminal_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
) -> AppError {
    debug_assert!(
        key.starts_with("terminal."),
        "invariant: terminal message keys"
    );
    AppError::new(code, Message::new(key, fallback))
}

/// Length of `s` in UTF-16 code units: the unit TS measured with `string.length`, kept so caps,
/// offsets and counts have the same values in both builds.
pub(crate) fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

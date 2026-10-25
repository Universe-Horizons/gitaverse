//! The `InvalidArgument` error of the smart constructors. Port of `model/errors.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Message};

/// Longest input echoed in `details.input`, in characters.
const MAX_ECHO: usize = 200;

/// Builds the `InvalidArgument` error returned by every smart constructor in this module.
///
/// The offending input is echoed (truncated to [`MAX_ECHO`] characters plus `...`) in the
/// `input` detail for diagnostics; [`AppError::with_detail`] redacts it.
pub(crate) fn invalid_argument(message: Message, input: &str) -> AppError {
    let echo = match input.char_indices().nth(MAX_ECHO) {
        Some((cut, _)) => format!("{}...", input.get(..cut).unwrap_or_default()),
        None => input.to_owned(),
    };
    AppError::new(ErrorCode::InvalidArgument, message).with_detail("input", echo)
}

/// True when `s` contains a NUL or any other ASCII control character (U+0000-U+001F, U+007F).
pub(crate) fn has_control_char(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echoes_short_inputs_verbatim_and_truncates_long_ones() {
        let short = invalid_argument(Message::new("k", "f"), "abc");
        assert_eq!(
            short.details().get("input").and_then(|v| v.as_str()),
            Some("abc")
        );
        let long = invalid_argument(Message::new("k", "f"), &"é".repeat(500));
        let echoed = long
            .details()
            .get("input")
            .and_then(|v| v.as_str())
            .unwrap();
        assert_eq!(echoed.chars().count(), MAX_ECHO + 3);
        assert!(echoed.ends_with("..."));
        assert_eq!(long.code(), ErrorCode::InvalidArgument);
    }

    #[test]
    fn detects_control_characters() {
        assert!(has_control_char("a\0b"));
        assert!(has_control_char("\u{7f}"));
        assert!(has_control_char("\u{1f}"));
        assert!(!has_control_char("é 日 \u{80}"));
    }
}

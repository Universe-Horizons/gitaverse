//! git's C-style path quoting (`quote_c_style` in git's `quote.c`). Port of `text/c-quote.ts`.
//!
//! Used in patch headers and in every non `-z` output. With `core.quotepath=false` (always set
//! by the git command builder) bytes >= 0x80 are written raw; control characters, `"` and `\`
//! are escaped.

use std::fmt::Write as _;

use crate::internal::bytes::{BACKSLASH, DQUOTE};
use crate::internal::utf8::decode_utf8_checked;

/// A path decoded by [`unquote_c_path`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnquotedPath {
    /// The decoded path.
    pub path: String,
    /// The bytes were not valid UTF-8 (invalid sequences became U+FFFD), or the quoted form had
    /// a malformed escape (kept verbatim).
    pub lossy: bool,
}

/// The byte a single-letter escape stands for (`\a \b \t \n \v \f \r \" \\`).
fn letter_escape(c: u8) -> Option<u8> {
    match c {
        b'a' => Some(0x07),
        b'b' => Some(0x08),
        b't' => Some(0x09),
        b'n' => Some(0x0a),
        b'v' => Some(0x0b),
        b'f' => Some(0x0c),
        b'r' => Some(0x0d),
        DQUOTE => Some(DQUOTE),
        BACKSLASH => Some(BACKSLASH),
        _ => None,
    }
}

/// The letter git writes for a byte, if it has a single-letter escape.
fn escape_letter(c: char) -> Option<char> {
    match c {
        '\x07' => Some('a'),
        '\x08' => Some('b'),
        '\t' => Some('t'),
        '\n' => Some('n'),
        '\x0b' => Some('v'),
        '\x0c' => Some('f'),
        '\r' => Some('r'),
        '"' => Some('"'),
        '\\' => Some('\\'),
        _ => None,
    }
}

fn octal_digit(c: Option<&u8>) -> Option<u16> {
    match c {
        Some(&d @ b'0'..=b'7') => Some(u16::from(d - b'0')),
        _ => None,
    }
}

/// Decodes a path as git printed it: a `"`-enclosed C-quoted string (escapes `\a \b \t \n \v
/// \f \r \" \\` and three-digit octal `\ooo` bytes, so arbitrary bytes are representable) or,
/// when not enclosed in quotes, the raw bytes.
///
/// The resulting bytes are decoded as UTF-8. `lossy` is true when they were not valid UTF-8
/// (invalid sequences became U+FFFD) or when the quoted form had a malformed escape (kept
/// verbatim). Never fails.
pub fn unquote_c_path(bytes: &[u8]) -> UnquotedPath {
    let [DQUOTE, inner @ .., DQUOTE] = bytes else {
        let raw = decode_utf8_checked(bytes);
        return UnquotedPath {
            path: raw.text,
            lossy: raw.lossy,
        };
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut malformed = false;
    let mut i = 0;
    while let Some(&c) = inner.get(i) {
        i += 1;
        if c != BACKSLASH {
            if c == DQUOTE {
                malformed = true;
            }
            out.push(c);
            continue;
        }
        // Escape payload bytes must lie inside the quotes.
        let octal = (
            octal_digit(inner.get(i)),
            octal_digit(inner.get(i + 1)),
            octal_digit(inner.get(i + 2)),
        );
        if let (Some(a), Some(b), Some(d)) = octal {
            if let Ok(value) = u8::try_from((a << 6) | (b << 3) | d) {
                out.push(value);
                i += 3;
            } else {
                // Above 0xff: keep the backslash, report it.
                malformed = true;
                out.push(c);
            }
            continue;
        }
        if let Some(byte) = inner.get(i).copied().and_then(letter_escape) {
            out.push(byte);
            i += 1;
        } else {
            // A lone or unknown escape: keep the backslash, report it.
            malformed = true;
            out.push(c);
        }
    }
    let decoded = decode_utf8_checked(&out);
    UnquotedPath {
        path: decoded.text,
        lossy: decoded.lossy || malformed,
    }
}

fn needs_quoting(c: char) -> bool {
    c < '\x20' || c == '\x7f' || c == '"' || c == '\\'
}

/// Quotes a path the way git does with `core.quotepath=false`: unchanged when it has no control
/// character, `"` or `\`; otherwise enclosed in `"` with letter escapes for `\a \b \t \n \v \f
/// \r \" \\` and three-digit octal escapes for the other control characters and DEL. Non-ASCII
/// characters stay as they are. `unquote_c_path(cquote_path(p).as_bytes()).path == p` for every
/// string `p`.
pub fn cquote_path(path: &str) -> String {
    if !path.chars().any(needs_quoting) {
        return path.to_owned();
    }
    let mut out = String::with_capacity(path.len() + 8);
    out.push('"');
    for c in path.chars() {
        if !needs_quoting(c) {
            out.push(c);
            continue;
        }
        out.push('\\');
        match escape_letter(c) {
            Some(letter) => out.push(letter),
            None => {
                let _ = write!(out, "{:03o}", u32::from(c));
            }
        }
    }
    out.push('"');
    out
}

/// Length of the `"`-enclosed C-quoted token at the start of `bytes` (both quotes included), or
/// `None` when `bytes` does not start with a complete quoted token.
pub(crate) fn quoted_length(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&DQUOTE) {
        return None;
    }
    let mut i = 1;
    while let Some(&c) = bytes.get(i) {
        if c == BACKSLASH {
            i += 1;
        } else if c == DQUOTE {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::bytes;

    fn up(path: &str, lossy: bool) -> UnquotedPath {
        UnquotedPath {
            path: path.to_owned(),
            lossy,
        }
    }

    #[test]
    fn returns_unquoted_input_as_raw_utf_8() {
        assert_eq!(
            unquote_c_path(b"dir/file name.txt"),
            up("dir/file name.txt", false)
        );
        assert_eq!(unquote_c_path("café".as_bytes()), up("café", false));
        assert_eq!(unquote_c_path(b""), up("", false));
        // A single quote character is not a quoted string.
        assert_eq!(unquote_c_path(b"\""), up("\"", false));
        assert_eq!(unquote_c_path(b"\"abc"), up("\"abc", false));
    }

    #[test]
    fn decodes_letter_escapes() {
        assert_eq!(
            unquote_c_path(br#""a\tb\nc\"d\\e\a\b\v\f\r""#).path,
            "a\tb\nc\"d\\e\x07\x08\x0b\x0c\r"
        );
    }

    #[test]
    fn decodes_octal_escapes_into_utf_8_byte_sequences() {
        assert_eq!(
            unquote_c_path(br#""caf\303\251.txt""#),
            up("café.txt", false)
        );
        assert_eq!(unquote_c_path(br#""\360\237\230\200""#), up("😀", false));
        assert_eq!(unquote_c_path(br#""\001x""#).path, "\x01x");
    }

    #[test]
    fn flags_invalid_utf_8_bytes_as_lossy() {
        assert_eq!(unquote_c_path(br#""bad\377""#), up("bad\u{fffd}", true));
        assert_eq!(
            unquote_c_path(&bytes!("raw", [0xff])),
            up("raw\u{fffd}", true)
        );
    }

    #[test]
    fn keeps_malformed_escapes_verbatim_and_flags_them() {
        assert_eq!(unquote_c_path(br#""a\qb""#), up("a\\qb", true));
        // A backslash right before the closing quote has no payload inside the quotes.
        assert_eq!(unquote_c_path(br#""a\""#), up("a\\", true));
        // Octal above 0xff.
        assert_eq!(unquote_c_path(br#""\777""#), up("\\777", true));
        // Too few octal digits: not an octal escape, unknown letter.
        assert_eq!(unquote_c_path(br#""\12""#), up("\\12", true));
        // An unescaped quote inside the quotes.
        assert_eq!(unquote_c_path(br#""a"b""#), up("a\"b", true));
    }

    #[test]
    fn decodes_an_empty_quoted_string() {
        assert_eq!(unquote_c_path(b"\"\""), up("", false));
    }

    #[test]
    fn leaves_plain_and_non_ascii_names_unchanged_core_quotepath_false() {
        assert_eq!(cquote_path("dir/file name.txt"), "dir/file name.txt");
        assert_eq!(cquote_path("日本語/ファイル.md"), "日本語/ファイル.md");
        assert_eq!(cquote_path("it's #1"), "it's #1");
    }

    #[test]
    fn quotes_control_characters_quotes_and_backslashes_like_git() {
        assert_eq!(cquote_path("a\tb"), r#""a\tb""#);
        assert_eq!(cquote_path("line\nbreak"), r#""line\nbreak""#);
        assert_eq!(cquote_path("say \"hi\""), r#""say \"hi\"""#);
        assert_eq!(cquote_path("back\\slash"), r#""back\\slash""#);
        assert_eq!(cquote_path("\x01\x7f"), r#""\001\177""#);
        assert_eq!(cquote_path("\x07\x08\x0b\x0c\r"), r#""\a\b\v\f\r""#);
        assert_eq!(cquote_path("é\tü"), r#""é\tü""#);
    }

    #[test]
    fn round_trips_through_unquote_c_path() {
        for p in ["a\tb", "x\"y", "q\\", "é\n😀", "\x1f", "plain"] {
            assert_eq!(unquote_c_path(cquote_path(p).as_bytes()), up(p, false));
        }
    }

    #[test]
    fn quoted_length_measures_a_leading_quoted_token_including_escapes() {
        assert_eq!(quoted_length(b"\"a b\" rest"), Some(5));
        assert_eq!(quoted_length(br#""a\"b" rest"#), Some(6));
        assert_eq!(quoted_length(b"\"unterminated"), None);
        assert_eq!(quoted_length(b"plain"), None);
        assert_eq!(quoted_length(b""), None);
    }
}

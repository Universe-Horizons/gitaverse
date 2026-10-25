//! UTF-8 decoding helpers. Port of `internal/utf8.ts`.
//!
//! git output is decoded exactly once, here, with an explicit rule (coding standards §6): invalid
//! sequences become U+FFFD (the WHATWG "maximal subpart" replacement, which is what
//! `String::from_utf8_lossy` implements, so the text equals TypeScript's `TextDecoder` output);
//! a leading BOM is kept as U+FEFF. Callers that must report a replacement use
//! [`decode_utf8_checked`].

use std::borrow::Cow;

/// Decodes UTF-8 leniently (invalid sequences become U+FFFD).
pub(crate) fn decode_utf8(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

/// Decodes UTF-8 leniently into an owned string.
pub(crate) fn decode_owned(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// True when `bytes` is well-formed UTF-8 (RFC 3629: no overlong forms, no surrogates, nothing
/// above U+10FFFF).
#[cfg(test)]
pub(crate) fn is_valid_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok()
}

/// Text decoded from bytes, and whether any sequence had to be replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub(crate) text: String,
    pub(crate) lossy: bool,
}

/// Decodes UTF-8 and reports whether any byte sequence had to be replaced.
pub(crate) fn decode_utf8_checked(bytes: &[u8]) -> Decoded {
    match String::from_utf8_lossy(bytes) {
        Cow::Borrowed(text) => Decoded {
            text: text.to_owned(),
            lossy: false,
        },
        Cow::Owned(text) => Decoded { text, lossy: true },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ascii_and_non_ascii() {
        assert_eq!(decode_utf8(b""), "");
        assert_eq!(decode_utf8(b"plain"), "plain");
        assert_eq!(decode_utf8("café 😀".as_bytes()), "café 😀");
        let long = "x".repeat(1000);
        assert_eq!(decode_utf8(long.as_bytes()), long);
    }

    #[test]
    fn keeps_a_leading_bom_and_replaces_invalid_bytes() {
        assert_eq!(decode_utf8(&[0xef, 0xbb, 0xbf, 0x41]), "\u{feff}A");
        assert_eq!(
            decode_utf8_checked(&[0x41, 0xff]),
            Decoded {
                text: "A\u{fffd}".into(),
                lossy: true
            }
        );
        assert_eq!(
            decode_utf8_checked("ok é".as_bytes()),
            Decoded {
                text: "ok é".into(),
                lossy: false
            }
        );
    }

    #[test]
    fn is_valid_utf8_follows_rfc_3629() {
        let cases: [(&[u8], bool); 15] = [
            (&[0xc2, 0xa9], true),
            (&[0xe2, 0x82, 0xac], true),
            (&[0xf0, 0x9f, 0x98, 0x80], true),
            (&[0xc0, 0x80], false),             // overlong
            (&[0xc1, 0xbf], false),             // overlong
            (&[0xe0, 0x80, 0x80], false),       // overlong 3-byte
            (&[0xed, 0xa0, 0x80], false),       // surrogate
            (&[0xf0, 0x80, 0x80, 0x80], false), // overlong 4-byte
            (&[0xf4, 0x90, 0x80, 0x80], false), // above U+10FFFF
            (&[0xf5, 0x80, 0x80, 0x80], false),
            (&[0x80], false), // lone continuation
            (&[0xc2], false), // truncated
            (&[0xe2, 0x82], false),
            (&[0xe2, 0x41, 0x41], false), // bad continuation
            (&[0xf0, 0x9f, 0x98, 0x41], false),
        ];
        for (input, valid) in cases {
            assert_eq!(is_valid_utf8(input), valid, "{input:02x?}");
        }
    }
}

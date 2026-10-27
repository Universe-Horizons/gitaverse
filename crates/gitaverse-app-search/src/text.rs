//! JavaScript string semantics the TS module relies on: `\s` white space, `trim`, `<` on strings
//! (UTF-16 code unit order) and `normalize('NFC')`.

use std::cmp::Ordering;

use unicode_normalization::UnicodeNormalization;

/// JavaScript `\s` (the ECMAScript `WhiteSpace` and `LineTerminator` characters).
pub(crate) fn is_js_whitespace(c: char) -> bool {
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
    s.trim_matches(is_js_whitespace)
}

/// JavaScript `s.split(/\s+/)` without the empty parts.
pub(crate) fn js_words(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_js_whitespace).filter(|w| !w.is_empty())
}

/// JavaScript `a < b` on strings: UTF-16 code unit order.
pub(crate) fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// JavaScript `s.normalize('NFC')`.
pub(crate) fn nfc(s: &str) -> String {
    s.nfc().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_follows_javascript() {
        assert!(is_js_whitespace('\u{feff}'));
        assert!(!is_js_whitespace('\u{85}'));
        assert_eq!(js_trim("\u{feff} a b\u{3000}"), "a b");
        assert_eq!(
            js_words("  a \t b\u{a0}c ").collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn compares_in_code_unit_order() {
        // U+FF5E sorts before U+1F600 by code point but after it by UTF-16 code unit.
        assert_eq!(cmp_utf16("\u{ff5e}", "\u{1f600}"), Ordering::Greater);
        assert_eq!(cmp_utf16("a", "b"), Ordering::Less);
        assert_eq!(nfc("e\u{301}"), "\u{e9}");
    }
}

//! JavaScript string semantics the TS module relies on (`\s`, `trim`, `String.length`), so that
//! parsing and validation accept exactly what TypeScript accepts.

/// JavaScript `\s` (and the characters `String.prototype.trim` removes): Unicode `White_Space`
/// without U+0085 (NEL), plus U+FEFF (BOM).
pub(crate) fn is_js_space(c: char) -> bool {
    c != '\u{85}' && (c.is_whitespace() || c == '\u{feff}')
}

/// `s.trim()`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// `s.trimStart()`.
pub(crate) fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_space)
}

/// `s.length` (UTF-16 code units).
pub(crate) fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// A control character of `[\u0000-\u001f\u007f]`.
pub(crate) fn is_control(c: char) -> bool {
    c <= '\u{1f}' || c == '\u{7f}'
}

/// JavaScript's default `sort()` order (UTF-16 code units).
pub(crate) fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_whitespace_matches_the_ecmascript_set() {
        for c in [
            ' ', '\t', '\n', '\r', '\u{b}', '\u{c}', '\u{a0}', '\u{2028}', '\u{feff}',
        ] {
            assert!(is_js_space(c), "{c:?}");
        }
        assert!(!is_js_space('\u{85}'));
        assert!(!is_js_space('x'));
        assert_eq!(js_trim("\u{feff} a b \u{a0}"), "a b");
        assert_eq!(js_trim_start("\t a "), "a ");
        assert_eq!(utf16_len("a😀"), 3);
        assert!(is_control('\0') && is_control('\u{7f}') && !is_control(' '));
        assert_eq!(js_cmp("\u{ff61}", "😀"), std::cmp::Ordering::Greater);
    }
}

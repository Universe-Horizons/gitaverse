//! The few JavaScript text semantics the TypeScript adapter relied on: the `\s` class,
//! `String.prototype.trim` and `TextDecoder` (lossy UTF-8, leading BOM stripped).

/// JavaScript `\s` (`WhiteSpace` and `LineTerminator`): tab to carriage return, the `Zs`
/// spaces, U+2028, U+2029 and U+FEFF. Unlike [`char::is_whitespace`] it includes U+FEFF and
/// excludes U+0085.
pub(crate) fn is_js_whitespace(c: char) -> bool {
    const OTHERS: [char; 9] = [
        ' ', '\u{A0}', '\u{1680}', '\u{2028}', '\u{2029}', '\u{202F}', '\u{205F}', '\u{3000}',
        '\u{FEFF}',
    ];
    ('\u{9}'..='\u{D}').contains(&c)
        || ('\u{2000}'..='\u{200A}').contains(&c)
        || OTHERS.contains(&c)
}

/// `String.prototype.trim`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// `new TextDecoder('utf-8', { fatal: false }).decode(bytes)`: invalid sequences become
/// U+FFFD (maximal subparts, as WHATWG specifies) and a leading BOM is dropped.
pub(crate) fn decode_utf8(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_owned(),
        None => text.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_like_javascript() {
        assert_eq!(js_trim("\u{FEFF} a b\u{3000}\n"), "a b");
        assert_eq!(js_trim("\u{85}x"), "\u{85}x");
        assert!(is_js_whitespace('\u{2028}'));
        assert!(!is_js_whitespace('x'));
    }

    #[test]
    fn decodes_lossily_and_drops_a_leading_bom() {
        assert_eq!(decode_utf8(b"\xEF\xBB\xBFabc"), "abc");
        assert_eq!(decode_utf8(b"a\xFFb"), "a\u{FFFD}b");
        assert_eq!(decode_utf8(b"a\xEF\xBB\xBF"), "a\u{FEFF}");
    }
}

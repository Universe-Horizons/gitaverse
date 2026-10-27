//! Error constructors and JavaScript string semantics shared by the settings module. Port of
//! `settings/internal/errors.ts`, plus the string rules the TS code got from JavaScript
//! (`trim`, `\s`, UTF-16 lengths, `slice`).

use gitaverse_kernel::{AppError, ErrorCode, Message};

/// `InvalidArgument` with an `error.settings.*` message.
pub(crate) fn invalid(message: Message) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

/// An error of any code with an `error.settings.*` message.
pub(crate) fn fail(code: ErrorCode, message: Message) -> AppError {
    AppError::new(code, message)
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

/// JavaScript `s.slice(0, n)`, cut before a character that would be split.
pub(crate) fn js_prefix(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return s.get(..i).unwrap_or(s);
        }
    }
    s
}

/// Compatibility decomposition (NFKD) of the characters that decompose to ASCII letters and
/// digits: Latin letters with diacritics, ligatures, full-width forms and super- and subscript
/// digits. Every other character is kept as it is (the slug then drops it).
fn fold_to_ascii(c: char) -> Option<&'static str> {
    let s = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ª' => "a",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' | 'ǧ' => "g",
        'ĥ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ǐ' => "i",
        'ĳ' => "ij",
        'ĵ' | 'ǰ' => "j",
        'ķ' | 'ǩ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' | 'ŏ' | 'ő' | 'ǒ' | 'º' => "o",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ſ' => "s",
        'ţ' | 'ť' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ǔ' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'ﬀ' => "ff",
        'ﬁ' => "fi",
        'ﬂ' => "fl",
        'ﬃ' => "ffi",
        'ﬄ' => "ffl",
        'ﬅ' | 'ﬆ' => "st",
        '⁰' | '₀' => "0",
        '¹' | '₁' => "1",
        '²' | '₂' => "2",
        '³' | '₃' => "3",
        '⁴' | '₄' => "4",
        '⁵' | '₅' => "5",
        '⁶' | '₆' => "6",
        '⁷' | '₇' => "7",
        '⁸' | '₈' => "8",
        '⁹' | '₉' => "9",
        _ => return None,
    };
    Some(s)
}

/// A full-width ASCII letter or digit as its ASCII form.
fn fold_fullwidth(c: char) -> Option<char> {
    let u = c as u32;
    let ascii = match u {
        0xFF10..=0xFF19 => u - 0xFF10 + u32::from(b'0'),
        0xFF41..=0xFF5A => u - 0xFF41 + u32::from(b'a'),
        _ => return None,
    };
    char::from_u32(ascii)
}

/// `name.toLowerCase().normalize('NFKD').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '')
/// .slice(0, max)`, or `fallback` when that is empty (profile and template ids).
pub(crate) fn slug(name: &str, max: usize, fallback: &str) -> String {
    let mut folded = String::with_capacity(name.len());
    for c in name.to_lowercase().chars() {
        if let Some(s) = fold_to_ascii(c) {
            folded.push_str(s);
        } else if let Some(a) = fold_fullwidth(c) {
            folded.push(a);
        } else {
            folded.push(c);
        }
    }
    let mut out = String::with_capacity(folded.len());
    let mut gap = false;
    for c in folded.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    // A trailing run of separators is trimmed (`gap` is never flushed); leading ones too.
    out.truncate(max);
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out
    }
}

/// `^[first][rest]{0,max_rest}$` over ASCII classes (the TS id regexes).
pub(crate) fn matches_id(
    s: &str,
    first: fn(u8) -> bool,
    rest: fn(u8) -> bool,
    max_rest: usize,
) -> bool {
    match s.as_bytes().split_first() {
        Some((f, tail)) => first(*f) && tail.len() <= max_rest && tail.iter().all(|b| rest(*b)),
        None => false,
    }
}

/// `[a-z0-9]`.
pub(crate) fn is_lower_alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

/// `[a-z0-9-]`.
pub(crate) fn is_lower_alnum_dash(b: u8) -> bool {
    is_lower_alnum(b) || b == b'-'
}

/// The milliseconds of a clock reading (the TS `clock.now()` unit).
pub(crate) fn millis(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The message of a caught panic payload (`panic!("...")` carries a `&str` or a `String`).
pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_folds_diacritics_and_trims_separators() {
        assert_eq!(slug("Zoë & Co.", 40, "x"), "zoe-co");
        assert_eq!(slug("  日本語", 40, "profile"), "profile");
        assert_eq!(slug("--A  B!--", 40, "x"), "a-b");
        assert_eq!(slug("Ｆｕｌｌ ﬁle²", 40, "x"), "full-file2");
        assert_eq!(slug(&"a".repeat(100), 40, "x"), "a".repeat(40));
    }

    #[test]
    fn js_string_helpers() {
        assert_eq!(js_trim("\u{feff} a \u{3000}"), "a");
        assert_eq!(js_len("\u{1F600}"), 2);
        assert_eq!(js_prefix("ab\u{1F600}c", 3), "ab");
        assert_eq!(js_prefix("abc", 10), "abc");
        assert!(has_control_chars("a\u{7f}"));
        assert!(!has_control_chars("é"));
        assert!(!is_js_space('\u{85}'));
    }

    #[test]
    fn id_matcher() {
        assert!(matches_id("a-1", is_lower_alnum, is_lower_alnum_dash, 2));
        assert!(!matches_id("a-12", is_lower_alnum, is_lower_alnum_dash, 2));
        assert!(!matches_id("-a", is_lower_alnum, is_lower_alnum_dash, 2));
        assert!(!matches_id("", is_lower_alnum, is_lower_alnum_dash, 2));
    }
}

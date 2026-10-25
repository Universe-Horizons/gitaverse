//! Internal helpers of the graph engine (port of `graph/typed.ts`, not re-exported).

use std::cmp::Ordering;

/// Sentinel for "no row": a parent that is not loaded, an unresolved target.
pub(crate) const NO_ROW: u32 = u32::MAX;

/// Smallest power of two that is `>= n` (and at least `min`, itself a power of two).
pub(crate) fn next_pow2(n: usize, min: usize) -> usize {
    n.max(min).next_power_of_two()
}

/// A row number as stored in the `u32` columns. Rows are bounded by the store (which refuses to
/// grow past `u32::MAX - 1` rows), so the fallback is never taken in practice.
pub(crate) fn row32(row: usize) -> u32 {
    u32::try_from(row).unwrap_or(NO_ROW)
}

/// A stored `u32` (row, offset) as an index.
pub(crate) fn idx(v: u32) -> usize {
    // u32 always fits in usize on the 32- and 64-bit targets Gitaverse supports.
    usize::try_from(v).unwrap_or(usize::MAX)
}

/// JavaScript string order (UTF-16 code units), as `a < b` and `Array.prototype.sort` compare.
pub(crate) fn js_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// ECMAScript `String.prototype.trimEnd`: removes trailing white space and line terminators.
pub(crate) fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_whitespace)
}

fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_array_helpers_read_in_bounds_and_fall_back_out_of_bounds() {
        assert_eq!(next_pow2(17, 16), 32);
        assert_eq!(next_pow2(3, 16), 16);
        assert_eq!(next_pow2(16, 16), 16);
        assert_eq!(row32(7), 7);
        assert_eq!(idx(NO_ROW), usize::try_from(u32::MAX).unwrap());
    }

    #[test]
    fn js_helpers_follow_ecmascript() {
        assert_eq!(js_cmp("a", "b"), Ordering::Less);
        // U+FF5E (one unit) sorts after U+1F389 (a surrogate pair starting 0xD83C) in UTF-16.
        assert_eq!(js_cmp("\u{1F389}", "\u{FF5E}"), Ordering::Less);
        assert_eq!(js_trim_end("x \u{FEFF}\t\n"), "x");
        assert_eq!(js_trim_end("x\u{0085}"), "x\u{0085}");
    }
}

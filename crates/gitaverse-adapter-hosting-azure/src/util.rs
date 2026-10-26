//! JavaScript string and number semantics the Azure code relies on beyond what
//! `gitaverse-hosting-common` provides: `localeCompare`, integer checks of JSON numbers and
//! `String(number)`. `trim` and `decodeURIComponent` are re-exported from
//! `gitaverse_hosting_common::js` (ADR-0005: the JavaScript built-ins are ported once).

use std::cmp::Ordering;

pub(crate) use gitaverse_hosting_common::js::{decode_uri_component, trim as js_trim};
use serde_json::Value;

/// JavaScript line terminators (what `.` in a regular expression does not match).
pub(crate) fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// An approximation of `a.localeCompare(b)` (ICU root collation) for the identifiers and file
/// names the adapter sorts: case-insensitive first, then lower case before upper case.
pub(crate) fn locale_compare(a: &str, b: &str) -> Ordering {
    let primary = a.to_lowercase().cmp(&b.to_lowercase());
    if primary != Ordering::Equal {
        return primary;
    }
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            // ICU tertiary order: the lower-case variant sorts first.
            return match (x.is_lowercase(), y.is_lowercase()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => x.cmp(&y),
            };
        }
    }
    a.len().cmp(&b.len())
}

/// `Number.isInteger(n)` for a JSON number, as an `i64` (`None` for other values, fractions and
/// integers beyond the `i64` range).
pub(crate) fn js_integer(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        return Some(n);
    }
    let f = value.as_f64()?;
    integral_f64(f)
}

/// `f` as an `i64` when it is a whole number within the safe-integer range.
pub(crate) fn integral_f64(f: f64) -> Option<i64> {
    const SAFE: f64 = 9_007_199_254_740_991.0;
    // A whole number is its own `trunc`, bit for bit (`-0.0` included).
    if !f.is_finite() || f.trunc().to_bits() != f.to_bits() || f.abs() > SAFE {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "checked above: a whole number within the safe-integer range"
    )]
    let n = f as i64;
    Some(n)
}

/// `String(n)` for a JSON number (ids put into URLs and review ids).
pub(crate) fn js_number_string(value: &Value) -> String {
    if let Some(n) = value.as_i64() {
        return n.to_string();
    }
    if let Some(n) = value.as_u64() {
        return n.to_string();
    }
    match value.as_f64() {
        Some(f) => integral_f64(f).map_or_else(|| f.to_string(), |n| n.to_string()),
        None => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn decodes_uri_components_like_javascript() {
        assert_eq!(decode_uri_component("a%20b").as_deref(), Some("a b"));
        assert_eq!(decode_uri_component("%C3%BC+").as_deref(), Some("ü+"));
        assert_eq!(decode_uri_component("%E0%A4%A"), None);
        assert_eq!(decode_uri_component("%zz"), None);
        assert_eq!(decode_uri_component("%C3"), None);
        assert_eq!(decode_uri_component("ünï").as_deref(), Some("ünï"));
    }

    #[test]
    fn compares_case_insensitively_then_lower_case_first() {
        assert_eq!(
            locale_compare("Feature.MD", "default.md"),
            Ordering::Greater
        );
        assert_eq!(locale_compare("a", "B"), Ordering::Less);
        assert_eq!(locale_compare("a", "A"), Ordering::Less);
        assert_eq!(locale_compare("app", "app-fork"), Ordering::Less);
        assert_eq!(locale_compare("x", "x"), Ordering::Equal);
    }

    #[test]
    fn reads_whole_numbers_and_prints_them_as_javascript_does() {
        assert_eq!(js_integer(Some(&json!(7))), Some(7));
        assert_eq!(js_integer(Some(&json!(7.0))), Some(7));
        assert_eq!(js_integer(Some(&json!(-0.0))), Some(0));
        assert_eq!(js_integer(Some(&json!(1.5))), None);
        assert_eq!(js_integer(Some(&json!("7"))), None);
        assert_eq!(js_integer(None), None);
        assert_eq!(js_number_string(&json!(100)), "100");
        assert_eq!(js_number_string(&json!(100.0)), "100");
        assert_eq!(js_number_string(&json!(1.5)), "1.5");
        assert_eq!(js_trim("\u{a0} x \n"), "x");
    }
}

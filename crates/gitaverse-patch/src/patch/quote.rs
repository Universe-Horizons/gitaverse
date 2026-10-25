//! Path quoting for patch headers, after git's `quote_c_style` (quote.c). Port of
//! `patch/quote.ts`.
//!
//! A name is quoted when it contains `"`, `\` or an ASCII control character. Non-ASCII
//! characters are written as raw UTF-8 even inside quotes: `git apply` accepts them, and the
//! output does not depend on `core.quotePath`.

use std::borrow::Cow;
use std::fmt::Write as _;

fn must_escape(c: char) -> bool {
    let code = u32::from(c);
    code < 0x20 || code == 0x7f || c == '"' || c == '\\'
}

fn named_escape(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{7}' => "\\a",
        '\u{8}' => "\\b",
        '\t' => "\\t",
        '\n' => "\\n",
        '\u{b}' => "\\v",
        '\u{c}' => "\\f",
        '\r' => "\\r",
        '"' => "\\\"",
        '\\' => "\\\\",
        _ => return None,
    })
}

/// True when git would C-quote `name` in a patch header.
pub(crate) fn needs_quoting(name: &str) -> bool {
    name.chars().any(must_escape)
}

/// `name` as it appears in a patch header: unchanged, or C-quoted when needed.
pub(crate) fn quote_name(name: &str) -> Cow<'_, str> {
    if !needs_quoting(name) {
        return Cow::Borrowed(name);
    }
    let mut out = String::with_capacity(name.len() + 8);
    out.push('"');
    for c in name.chars() {
        if !must_escape(c) {
            out.push(c);
        } else if let Some(escape) = named_escape(c) {
            out.push_str(escape);
        } else {
            // Writing into a String cannot fail.
            let _ = write!(out, "\\{:03o}", u32::from(c));
        }
    }
    out.push('"');
    Cow::Owned(out)
}

/// A `---`/`+++` name: quoted when needed, followed by a TAB when the unquoted name contains a
/// space, as git writes it (diff.c) so that tools reading traditional patches find its end.
pub(crate) fn line_name(prefixed: &str) -> String {
    let mut out = quote_name(prefixed).into_owned();
    if prefixed.contains(' ') {
        out.push('\t');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_names_that_git_quotes() {
        assert!(!needs_quoting("plain name.txt"));
        assert!(!needs_quoting("ünïcödé"));
        for s in ["a\"b", "a\\b", "a\tb", "a\nb", "\u{1}", "\u{7f}", "\u{1f}"] {
            assert!(needs_quoting(s), "{s:?}");
        }
    }

    #[test]
    fn c_quotes_with_named_and_octal_escapes_keeping_utf_8_raw() {
        assert_eq!(quote_name("plain"), "plain");
        assert_eq!(
            quote_name("\u{7}\u{8}\t\n\u{b}\u{c}\r\"\\"),
            "\"\\a\\b\\t\\n\\v\\f\\r\\\"\\\\\""
        );
        assert_eq!(quote_name("x\u{1}y\u{7f}z\u{1b}"), "\"x\\001y\\177z\\033\"");
        assert_eq!(quote_name("日\t本"), "\"日\\t本\"");
        assert_eq!(quote_name("😀\n"), "\"😀\\n\"");
    }

    #[test]
    fn line_name_adds_a_tab_after_names_with_spaces() {
        assert_eq!(line_name("a/x y"), "a/x y\t");
        assert_eq!(line_name("a/x\"y z"), "\"a/x\\\"y z\"\t");
        assert_eq!(line_name("a/xy"), "a/xy");
    }
}

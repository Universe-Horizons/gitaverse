//! Commit message trailers. Port of `model/trailers.ts`.

use serde::{Deserialize, Serialize};

use crate::js;

/// A `Token: value` line of a commit message trailer block (git-interpret-trailers(1)).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Trailer {
    /// The token, e.g. `Signed-off-by`.
    pub token: String,
    /// The value; folded continuation lines are kept after a `\n` with their leading
    /// whitespace.
    pub value: String,
}

impl Trailer {
    /// A trailer from its parts.
    pub fn new(token: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            value: value.into(),
        }
    }
}

/// Result of [`parse_trailers`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedTrailers {
    /// The trailers, in order (empty when there are none).
    pub trailers: Vec<Trailer>,
    /// The body without the trailer block and the blank lines that separated it.
    pub body_without_trailers: String,
}

/// One line of a body split at `\r\n` or `\n`: its text and the byte offset where the text
/// ends (before the line break).
struct Line<'a> {
    text: &'a str,
    end: usize,
}

/// Splits like `body.split(/(\r\n|\n)/)`: always at least one (possibly empty) line, and a
/// break directly after the last line yields an empty final line.
fn split_lines(body: &str) -> Vec<Line<'_>> {
    let bytes = body.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    for nl in memchr::memchr_iter(b'\n', bytes) {
        let end = if nl > start && bytes.get(nl - 1) == Some(&b'\r') {
            nl - 1
        } else {
            nl
        };
        lines.push(Line {
            text: body.get(start..end).unwrap_or_default(),
            end,
        });
        start = nl + 1;
    }
    lines.push(Line {
        text: body.get(start..).unwrap_or_default(),
        end: body.len(),
    });
    lines
}

/// Blank per git's `is_blank_line` (ASCII `isspace` only; non-ASCII whitespace is content).
fn is_blank(text: &str) -> bool {
    text.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b'))
}

/// `^[ \t]+\S`
fn is_continuation(text: &str) -> bool {
    let rest = text.trim_start_matches([' ', '\t']);
    rest.len() < text.len()
        && rest
            .chars()
            .next()
            .is_some_and(|c| !js::is_js_whitespace(c))
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

/// Splits `Token: value` like git's `find_separator`: a token of letters, digits and `-`
/// (starting with a letter or digit, stricter than git), optional spaces or tabs, then the `:`
/// separator. Returns `None` for any other line.
fn split_trailer_line(text: &str) -> Option<Trailer> {
    let bytes = text.as_bytes();
    if bytes.first() == Some(&b'-') {
        return None;
    }
    let token_len = bytes.iter().take_while(|b| is_token_char(**b)).count();
    if token_len == 0 {
        return None;
    }
    let spaces = bytes
        .get(token_len..)?
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    let colon = token_len + spaces;
    if bytes.get(colon) != Some(&b':') {
        return None;
    }
    Some(Trailer::new(
        text.get(..token_len)?,
        js::trim(text.get(colon + 1..)?),
    ))
}

/// Splits trailers from a commit message body (the text after the subject).
///
/// The trailer block is the last paragraph (text after the last blank line, trailing blank
/// lines ignored). It counts only when EVERY line is either `Token: value` (token: letters,
/// digits, `-`) or a continuation line (starts with whitespace, follows a trailer). This is
/// stricter than git's heuristic, which also accepts mixed blocks containing a known
/// `Signed-off-by` line; prose is never reinterpreted as trailers. A trailer line directly below
/// prose with no blank line is therefore not a trailer. LF and CRLF are accepted;
/// `body_without_trailers` is always a prefix of `body` (line endings are preserved as they
/// were); folded values use LF.
///
/// Returns the trailers (empty when none) and the body without them (the input unchanged when
/// there are no trailers).
pub fn parse_trailers(body: &str) -> ParsedTrailers {
    let unchanged = || ParsedTrailers {
        trailers: Vec::new(),
        body_without_trailers: body.to_owned(),
    };
    let lines = split_lines(body);
    let blank_at = |i: usize| lines.get(i).is_none_or(|l| is_blank(l.text));

    let mut end = lines.len();
    while end > 0 && blank_at(end - 1) {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && !blank_at(start - 1) {
        start -= 1;
    }
    if start == end {
        return unchanged();
    }

    let mut trailers: Vec<Trailer> = Vec::new();
    for line in lines.get(start..end).unwrap_or_default() {
        if let Some(trailer) = split_trailer_line(line.text) {
            trailers.push(trailer);
            continue;
        }
        match trailers.last_mut() {
            Some(last) if is_continuation(line.text) => {
                last.value.push('\n');
                last.value.push_str(js::trim_end(line.text));
            }
            _ => return unchanged(),
        }
    }

    let mut keep = start;
    while keep > 0 && blank_at(keep - 1) {
        keep -= 1;
    }
    // Lines 0..keep with the breaks between them; the break after the last kept line is
    // dropped.
    let cut = keep
        .checked_sub(1)
        .and_then(|last| lines.get(last))
        .map_or(0, |l| l.end);
    ParsedTrailers {
        trailers,
        body_without_trailers: body.get(..cut).unwrap_or_default().to_owned(),
    }
}

/// Formats trailers as `Token: value` lines joined by `\n` (no trailing newline). Empty input
/// gives `""`.
pub fn format_trailers(trailers: &[Trailer]) -> String {
    trailers
        .iter()
        .map(|t| {
            if t.value.is_empty() {
                format!("{}:", t.token)
            } else {
                format!("{}: {}", t.token, t.value)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(token: &str, value: &str) -> Trailer {
        Trailer::new(token, value)
    }

    fn none(body: &str) -> ParsedTrailers {
        ParsedTrailers {
            trailers: Vec::new(),
            body_without_trailers: body.to_owned(),
        }
    }

    #[test]
    fn parses_a_trailer_block_after_prose() {
        let r = parse_trailers("Explain why.\n\nSigned-off-by: A <a@b>\nFixes: #12\n");
        assert_eq!(
            r.trailers,
            [t("Signed-off-by", "A <a@b>"), t("Fixes", "#12")]
        );
        assert_eq!(r.body_without_trailers, "Explain why.");
    }

    #[test]
    fn parses_co_authored_by_several_same_token() {
        let r = parse_trailers("Body\n\nCo-authored-by: A <a@x>\nCo-authored-by: B <b@x>");
        let tokens: Vec<_> = r.trailers.iter().map(|t| t.token.as_str()).collect();
        assert_eq!(tokens, ["Co-authored-by", "Co-authored-by"]);
        assert_eq!(r.trailers[1].value, "B <b@x>");
    }

    #[test]
    fn handles_folded_continuation_lines() {
        let r = parse_trailers("Body\n\nFixes: first\n  second\n\tthird\nSigned-off-by: A <a@b>");
        assert_eq!(
            r.trailers,
            [
                t("Fixes", "first\n  second\n\tthird"),
                t("Signed-off-by", "A <a@b>")
            ]
        );
    }

    #[test]
    fn accepts_a_body_that_is_only_trailers() {
        let r = parse_trailers("Signed-off-by: A <a@b>\n");
        assert_eq!(r.trailers.len(), 1);
        assert_eq!(r.body_without_trailers, "");
    }

    #[test]
    fn keeps_earlier_paragraphs_and_separators_intact() {
        let r = parse_trailers("P1\n\nP2 line\nline2\n\n\nA: b");
        assert_eq!(r.body_without_trailers, "P1\n\nP2 line\nline2");
    }

    #[test]
    fn ignores_a_non_trailer_last_paragraph() {
        let body = "Signed-off-by: A <a@b>\n\nJust closing words.";
        assert_eq!(parse_trailers(body), none(body));
    }

    #[test]
    fn rejects_a_block_mixing_prose_and_trailers() {
        let body = "Some prose\nSigned-off-by: A <a@b>";
        assert_eq!(parse_trailers(body), none(body));
    }

    #[test]
    fn requires_a_blank_line_before_the_trailers_missing_blank_line() {
        assert_eq!(
            parse_trailers("Fix the thing.\nFixes: #1").trailers.len(),
            0
        );
    }

    #[test]
    fn does_not_treat_a_leading_continuation_line_as_a_trailer() {
        assert_eq!(parse_trailers("Body\n\n  indented\nA: b").trailers.len(), 0);
    }

    #[test]
    fn returns_no_trailers_for_bodies_without_a_block() {
        for body in [
            "",
            "\n",
            "\n\n  \n",
            "plain text",
            "Subject-ish: no\n\nand more",
        ] {
            assert_eq!(parse_trailers(body), none(body), "{body:?}");
        }
    }

    #[test]
    fn allows_spaces_before_the_colon_and_empty_values() {
        assert_eq!(
            parse_trailers("x\n\nKey : v\nEmpty:\nAlso:   ").trailers,
            [t("Key", "v"), t("Empty", ""), t("Also", "")]
        );
    }

    #[test]
    fn rejects_tokens_with_spaces_or_invalid_characters() {
        assert_eq!(parse_trailers("x\n\nNot a token: v").trailers.len(), 0);
        assert_eq!(parse_trailers("x\n\n-Lead: v").trailers.len(), 0);
        assert_eq!(parse_trailers("x\n\nUnder_score: v").trailers.len(), 0);
    }

    #[test]
    fn handles_crlf() {
        let r = parse_trailers("Body\r\n\r\nSigned-off-by: A <a@b>\r\nFixes: 1\r\n");
        assert_eq!(r.trailers, [t("Signed-off-by", "A <a@b>"), t("Fixes", "1")]);
        assert_eq!(r.body_without_trailers, "Body");
    }

    #[test]
    fn preserves_crlf_in_the_remaining_body() {
        assert_eq!(
            parse_trailers("a\r\nb\r\n\r\nK: v").body_without_trailers,
            "a\r\nb"
        );
    }

    #[test]
    fn keeps_mixed_line_endings_byte_for_byte() {
        assert_eq!(
            parse_trailers("a\r\nb\n\r\n\nK: v\r\n").body_without_trailers,
            "a\r\nb"
        );
        assert_eq!(
            parse_trailers("a\nb\r\n\nK: v").body_without_trailers,
            "a\nb"
        );
    }

    #[test]
    fn treats_a_line_of_non_ascii_whitespace_as_content_not_as_a_paragraph_break_git_isspace() {
        let body = "x\n\u{00a0}\nK: v";
        assert_eq!(parse_trailers(body), none(body));
        assert_eq!(parse_trailers("x\n\x0c\nK: v").trailers, [t("K", "v")]);
    }

    #[test]
    fn keeps_unicode_values() {
        assert_eq!(
            parse_trailers("x\n\nReviewed-by: Jos\u{00e9} <j@x>").trailers[0].value,
            "Jos\u{00e9} <j@x>"
        );
    }

    #[test]
    fn handles_very_large_bodies() {
        let prose = "line\n".repeat(200_000);
        let r = parse_trailers(&format!("{prose}\nA: b\n"));
        assert_eq!(r.trailers, [t("A", "b")]);
        assert_eq!(r.body_without_trailers.len(), prose.len() - 1);
    }

    #[test]
    fn formats_lines() {
        assert_eq!(format_trailers(&[t("A", "b"), t("E", "")]), "A: b\nE:");
    }

    #[test]
    fn returns_an_empty_string_for_no_trailers() {
        assert_eq!(format_trailers(&[]), "");
    }

    #[test]
    fn keeps_folded_values() {
        assert_eq!(format_trailers(&[t("A", "x\n  y")]), "A: x\n  y");
    }

    #[test]
    fn serialises_with_camel_case_keys() {
        assert_eq!(
            serde_json::to_value(parse_trailers("x\n\nA: b")).unwrap(),
            serde_json::json!({
                "trailers": [{ "token": "A", "value": "b" }],
                "bodyWithoutTrailers": "x"
            })
        );
    }
}

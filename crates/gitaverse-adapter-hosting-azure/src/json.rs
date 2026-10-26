//! Azure-specific readers of REST JSON (port of `json.ts`): ISO-8601 timestamps and the
//! rich-text (HTML) fields of work items. The generic total readers (`str`, `num`, `obj`,
//! `objects`, `parseJson`) come from `gitaverse_hosting_common::json`.

use crate::util::{is_line_terminator, js_trim};
use gitaverse_hosting_common::js::is_js_whitespace;

/// Unix seconds of an ISO-8601 timestamp (Azure writes `2024-03-05T10:20:30.123Z`, sometimes
/// with 7 fractional digits); 0 for absent or unparsable values and for dates before 1970 (the
/// `0001-01-01` "unset" date). A date-time without a zone is read as UTC.
pub(crate) fn iso_seconds(value: Option<&str>) -> i64 {
    value.and_then(parse_iso).unwrap_or(0)
}

/// `^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:\d{2})?$`.
fn parse_iso(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let digits = b.get(from..from + len)?;
        let mut n = 0_i64;
        for d in digits {
            if !d.is_ascii_digit() {
                return None;
            }
            n = n * 10 + i64::from(d - b'0');
        }
        Some(n)
    };
    let sep = |at: usize, c: u8| b.get(at) == Some(&c);
    if !(sep(4, b'-') && sep(7, b'-') && sep(10, b'T') && sep(13, b':') && sep(16, b':')) {
        return None;
    }
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut rest = b.get(19..)?;
    if let Some(after_dot) = rest.strip_prefix(b".") {
        let digits = after_dot.iter().take_while(|d| d.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        rest = after_dot.get(digits..)?;
    }
    let offset = match rest {
        [] | [b'Z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let two = |a: u8, b: u8| -> Option<i64> {
                (a.is_ascii_digit() && b.is_ascii_digit())
                    .then(|| i64::from(a - b'0') * 10 + i64::from(b - b'0'))
            };
            let seconds = two(*h1, *h2)? * 3600 + two(*m1, *m2)? * 60;
            if *sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    if year < 1970 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    (seconds >= 0).then_some(seconds)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's algorithm).
fn days_from_civil(y0: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y0 - 1 } else { y0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2).div_euclid(5) + d - 1;
    let doe = yoe * 365 + yoe.div_euclid(4) - yoe.div_euclid(100) + doy;
    era * 146_097 + doe - 719_468
}

/// Escapes text for an HTML element body.
pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// `\r\n?` to `\n`.
fn normalise_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether `text` starts with `prefix`, ASCII case-insensitively.
fn starts_with_ci(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Replaces every match of a tag pattern: `matcher` gets the text from a `<` on and returns the
/// byte length of the match there (the regular expression's leftmost match), or `None`.
fn replace_tags(text: &str, replacement: &str, matcher: impl Fn(&str) -> Option<usize>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        if let Some(len) = matcher(from) {
            out.push_str(replacement);
            rest = from.get(len..).unwrap_or_default();
        } else {
            out.push('<');
            rest = from.get(1..).unwrap_or_default();
        }
    }
    out.push_str(rest);
    out
}

/// `<br\s*\/?>` (case-insensitive).
fn match_br(s: &str) -> Option<usize> {
    if !starts_with_ci(s, "<br") {
        return None;
    }
    let mut at = 3;
    for c in s.get(3..)?.chars() {
        if !is_js_whitespace(c) {
            break;
        }
        at += c.len_utf8();
    }
    if s.get(at..)?.starts_with('/') {
        at += 1;
    }
    s.get(at..)?.starts_with('>').then_some(at + 1)
}

/// `<\/(p|div|li|h[1-6]|tr|pre|blockquote)>` (case-insensitive).
fn match_block_end(s: &str) -> Option<usize> {
    const NAMES: [&str; 12] = [
        "p",
        "div",
        "li",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "tr",
        "pre",
        "blockquote",
    ];
    if !s.starts_with("</") {
        return None;
    }
    NAMES.iter().find_map(|name| {
        let tag = format!("</{name}>");
        starts_with_ci(s, &tag).then_some(tag.len())
    })
}

/// `<li[^>]*>` (case-insensitive).
fn match_li(s: &str) -> Option<usize> {
    if !starts_with_ci(s, "<li") {
        return None;
    }
    s.find('>').map(|end| end + 1)
}

/// `<[^>]*>`.
fn match_any_tag(s: &str) -> Option<usize> {
    s.find('>').map(|end| end + 1)
}

/// The entity `&<name>;` at the start of `s` (`#x<hex>`, `#<digits>` or letters, ASCII
/// case-insensitive) and its byte length.
fn entity_at(s: &str) -> Option<(&str, usize)> {
    let body = s.strip_prefix('&')?;
    let bytes = body.as_bytes();
    let len = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let n = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
        (n > 0).then_some(2 + n)
    } else if let Some(dec) = body.strip_prefix('#') {
        let n = dec.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then_some(1 + n)
    } else {
        let n = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        (n > 0).then_some(n)
    }?;
    (bytes.get(len) == Some(&b';')).then(|| (body.get(..len).unwrap_or_default(), len + 2))
}

/// The text of one entity name, or `None` to keep the entity as written.
fn decode_entity(name: &str) -> Option<char> {
    let lower = name.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("#x") {
        return u32::from_str_radix(hex, 16).ok().and_then(code_point);
    }
    if let Some(dec) = lower.strip_prefix('#') {
        return dec.parse::<u32>().ok().and_then(code_point);
    }
    match lower.as_str() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => None,
    }
}

/// `String.fromCodePoint(cp)` for 1..=0x10FFFF outside the surrogates.
fn code_point(cp: u32) -> Option<char> {
    if cp == 0 {
        return None;
    }
    char::from_u32(cp)
}

/// Decodes the HTML entities Azure DevOps rich text uses.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        if let Some((name, len)) = entity_at(from) {
            match decode_entity(name) {
                Some(c) => out.push(c),
                None => out.push_str(from.get(..len).unwrap_or_default()),
            }
            rest = from.get(len..).unwrap_or_default();
        } else {
            out.push('&');
            rest = from.get(1..).unwrap_or_default();
        }
    }
    out.push_str(rest);
    out
}

/// Rich-text (HTML) work item fields to plain text: line breaks kept, tags dropped.
pub(crate) fn html_to_text(html: &str) -> String {
    let text = normalise_newlines(html);
    let text = replace_tags(&text, "\n", match_br);
    let text = replace_tags(&text, "\n", match_block_end);
    let text = replace_tags(&text, "- ", match_li);
    let text = replace_tags(&text, "", match_any_tag);
    let decoded = decode_entities(&text);
    // `\n{3,}` to `\n\n`, then leading and trailing newlines removed.
    let mut squeezed = String::with_capacity(decoded.len());
    let mut run = 0;
    for c in decoded.chars() {
        if c == '\n' {
            run += 1;
            if run <= 2 {
                squeezed.push('\n');
            }
        } else {
            run = 0;
            squeezed.push(c);
        }
    }
    squeezed.trim_matches('\n').to_owned()
}

/// Plain text to the HTML Azure DevOps stores in rich-text fields.
pub(crate) fn text_to_html(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let escaped = escape_html(&normalise_newlines(text));
    format!("<div>{}</div>", escaped.replace('\n', "<br>"))
}

/// The pattern `^(.*?)\s*<([^>]+)>$` of a legacy identity string (`Name <login>`), applied to
/// trimmed text: the name (trimmed) and the login.
pub(crate) fn split_identity(text: &str) -> Option<(&str, &str)> {
    let body = text.strip_suffix('>')?;
    // `[^>]+` cannot hold a `>`, so the `<` comes after the last `>` of the body; the lazy
    // `(.*?)` takes the first such `<`.
    let floor = body.rfind('>').map_or(0, |i| i + 1);
    let lt = floor + body.get(floor..)?.find('<')?;
    let login = body.get(lt + 1..)?;
    if login.is_empty() {
        return None;
    }
    let prefix = body.get(..lt)?;
    let name = prefix.trim_end_matches(is_js_whitespace);
    // `.` does not match line terminators.
    if name.contains(is_line_terminator) {
        return None;
    }
    Some((js_trim(name), login))
}

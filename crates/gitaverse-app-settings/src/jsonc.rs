//! A small JSONC reader for user-edited files (`keybindings.json`, theme files): `//` and
//! `/* */` comments, trailing commas and a leading BOM are accepted, everything else is strict
//! JSON. Port of `settings/jsonc.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde_json::Value;

use crate::errors::js_len;

/// Largest accepted input (UTF-16 code units); user files are small.
pub const MAX_JSONC_LENGTH: usize = 1_048_576;

fn parse_error(what: &str, reason: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.settings.jsonc",
            "The {what} file is not valid JSON: {reason}",
        )
        .with_param("what", what)
        .with_param("reason", reason),
    )
}

/// Removes comments and trailing commas, keeping string contents (positions are not
/// preserved).
///
/// # Errors
///
/// `ParseError` for an unterminated comment or string; `what` names the file in the message.
pub fn strip_jsonc(text: &str, what: &str) -> Result<String> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut pending_comma = false;
    // Last significant character emitted (a comma directly after `[`, `{`, `,` or `:` is never
    // a trailing one); `None` before the first.
    let mut prev: Option<char> = None;
    let mut i = usize::from(chars.first() == Some(&'\u{feff}'));
    while i < n {
        let ch = chars.get(i).copied().unwrap_or(' ');
        let next = chars.get(i + 1).copied();
        if ch == '"' {
            if pending_comma {
                out.push(',');
                pending_comma = false;
            }
            let mut j = i + 1;
            let mut closed = false;
            while j < n {
                match chars.get(j) {
                    Some('\\') => j += 2,
                    Some('"') => {
                        closed = true;
                        break;
                    }
                    _ => j += 1,
                }
            }
            if !closed {
                return Err(parse_error(what, "unterminated string"));
            }
            out.extend(chars.get(i..=j).unwrap_or_default());
            prev = Some('"');
            i = j + 1;
            continue;
        }
        if ch == '/' && next == Some('/') {
            let mut j = i + 2;
            while j < n && !matches!(chars.get(j), Some('\n' | '\r')) {
                j += 1;
            }
            i = j;
            continue;
        }
        if ch == '/' && next == Some('*') {
            let end = (i + 2..n.saturating_sub(1))
                .find(|&k| chars.get(k) == Some(&'*') && chars.get(k + 1) == Some(&'/'));
            let Some(end) = end else {
                return Err(parse_error(what, "unterminated comment"));
            };
            i = end + 2;
            out.push(' ');
            continue;
        }
        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ',' {
            if pending_comma {
                out.push(',');
            }
            if matches!(prev, None | Some('[' | '{' | ',' | ':')) {
                // Not a trailing comma: keep it so the JSON parser reports the error.
                out.push(',');
                pending_comma = false;
                prev = Some(',');
            } else {
                pending_comma = true;
            }
            i += 1;
            continue;
        }
        if pending_comma {
            if ch != ']' && ch != '}' {
                out.push(',');
            }
            pending_comma = false;
        }
        out.push(ch);
        prev = Some(ch);
        i += 1;
    }
    if pending_comma {
        out.push(',');
    }
    Ok(out)
}

/// The UTF-16 offset of a 1-based line and column (in characters) of `text`.
fn offset_of(text: &str, line: usize, column: usize) -> usize {
    let mut offset = 0;
    for (index, l) in text.split('\n').enumerate() {
        if index + 1 == line {
            let col: usize = l
                .chars()
                .take(column.saturating_sub(1))
                .map(char::len_utf16)
                .sum();
            return offset + col;
        }
        offset += js_len(l) + 1;
    }
    offset
}

/// Parses JSONC text.
///
/// # Errors
///
/// `ParseError` (without echoing the content) when the text is not valid JSONC or is larger
/// than [`MAX_JSONC_LENGTH`]; `what` is a short name of the file for messages (`keybindings`,
/// `theme`).
pub fn parse_jsonc(text: &str, what: &str) -> Result<Value> {
    if js_len(text) > MAX_JSONC_LENGTH {
        return Err(parse_error(what, "the file is too large"));
    }
    let stripped = strip_jsonc(text, what)?;
    serde_json::from_str::<Value>(&stripped).map_err(|e| {
        if e.line() == 0 {
            parse_error(what, "syntax error")
        } else {
            let offset = offset_of(&stripped, e.line(), e.column());
            parse_error(what, &format!("syntax error at offset {offset}"))
        }
    })
}

#[cfg(test)]
#[path = "jsonc_tests.rs"]
mod tests;

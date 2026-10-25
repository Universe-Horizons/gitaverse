//! Test-only model of file content and a strict, independent patch applier (port of
//! `__fixtures__/content.ts`).
//!
//! A file is a list of lines (without LF, CR kept) plus whether the last line ends with LF. The
//! applier requires exact context at the stated position (no fuzz, no offset) and checks every
//! `\ No newline at end of file` marker against the content, so a patch it accepts is exactly
//! right, not merely acceptable to a lenient `git apply`. Mismatches panic (test failures).

use gitaverse_domain::{DiffLineKind, FileDiff};

use crate::{HunkSelection, parse_patch};

/// File content as lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Content {
    pub(crate) lines: Vec<String>,
    /// Whether the last line ends with LF; true for an empty file.
    pub(crate) eof_newline: bool,
}

/// The empty file.
pub(crate) fn empty_content() -> Content {
    Content {
        lines: Vec::new(),
        eof_newline: true,
    }
}

/// The content of `text`.
pub(crate) fn content_of(text: &str) -> Content {
    if text.is_empty() {
        return empty_content();
    }
    let eof_newline = text.ends_with('\n');
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if eof_newline {
        lines.pop();
    }
    Content { lines, eof_newline }
}

/// The text of `c`.
pub(crate) fn text_of(c: &Content) -> String {
    if c.lines.is_empty() {
        return String::new();
    }
    let mut text = c.lines.join("\n");
    if c.eof_newline {
        text.push('\n');
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    text: String,
    nl: bool,
}

fn items(c: &Content) -> Vec<Item> {
    let last = c.lines.len().saturating_sub(1);
    c.lines
        .iter()
        .enumerate()
        .map(|(i, text)| Item {
            text: text.clone(),
            nl: i < last || c.eof_newline,
        })
        .collect()
}

fn from_items(list: Vec<Item>) -> Content {
    let len = list.len();
    for (i, it) in list.iter().enumerate() {
        assert!(
            it.nl || i + 1 == len,
            "line {} lacks its newline but is not the last line",
            i + 1
        );
    }
    let eof_newline = list.last().is_none_or(|l| l.nl);
    Content {
        lines: list.into_iter().map(|i| i.text).collect(),
        eof_newline,
    }
}

fn count(range: &str) -> (usize, usize) {
    let mut parts = range.split(',');
    let start = parts.next().unwrap_or("0").parse().unwrap();
    let count = parts.next().map_or(1, |c| c.parse().unwrap());
    (start, count)
}

/// Applies the single-file patch `patch` to `c` (with `reverse`, applies it backwards).
/// Panics on any mismatch; returns the new content.
pub(crate) fn apply_patch(c: &Content, patch: &str, reverse: bool) -> Content {
    let parsed =
        parse_patch(patch).unwrap_or_else(|e| panic!("unparsable patch: {}", e.message().fallback));
    assert_eq!(parsed.files.len(), 1, "expected exactly one file section");
    let file = &parsed.files[0];
    let src = items(c);
    let mut out: Vec<Item> = Vec::new();
    let mut cursor = 0;
    for h in &file.hunks {
        let (start, n) = count(if reverse { &h.new_range } else { &h.old_range });
        let pos = if n == 0 { start } else { start - 1 };
        assert!(
            pos >= cursor && pos <= src.len(),
            "hunk at {pos} out of order or beyond end"
        );
        out.extend_from_slice(&src[cursor..pos]);
        cursor = pos;
        for (i, line) in h.body.iter().enumerate() {
            let mut m = line.chars().next();
            if m == Some('\\') {
                continue;
            }
            if reverse && m == Some('-') {
                m = Some('+');
            } else if reverse && m == Some('+') {
                m = Some('-');
            }
            let text = line.get(1..).unwrap_or_default();
            let marked = h.body.get(i + 1).is_some_and(|l| l.starts_with('\\'));
            if matches!(m, None | Some(' ' | '-')) {
                let have = src.get(cursor);
                assert!(
                    have.is_some_and(|h| h.text == text),
                    "context mismatch at line {}: {:?} != {text:?}",
                    cursor + 1,
                    have.map(|h| &h.text)
                );
                assert!(
                    have.is_some_and(|h| h.nl != marked),
                    "newline marker mismatch at line {}",
                    cursor + 1
                );
                cursor += 1;
            }
            if matches!(m, None | Some(' ' | '+')) {
                out.push(Item {
                    text: text.to_owned(),
                    nl: !marked,
                });
            }
        }
        assert_eq!(cursor, pos + n, "hunk old count does not match its body");
    }
    out.extend_from_slice(&src[cursor..]);
    from_items(out)
}

/// The content expected after applying selection `sel` of `file`: forwards (`stage`) to
/// `base` = old side, or backwards (other modes) to `base` = new side. Computed by a direct
/// walk, without any patch text.
pub(crate) fn expected_after(
    file: &FileDiff,
    base: &Content,
    sel: &HunkSelection,
    forward: bool,
) -> Content {
    let mut picked: Vec<Option<Vec<usize>>> = vec![None; file.hunks.len()];
    for e in &sel.hunks {
        let Some(h) = file.hunks.get(e.index) else {
            continue;
        };
        picked[e.index] = Some(
            e.lines
                .clone()
                .unwrap_or_else(|| (0..h.lines.len()).collect()),
        );
    }
    let src = items(base);
    let mut out: Vec<Item> = Vec::new();
    let mut cursor = 0;
    let real_kind = if forward {
        DiffLineKind::Del
    } else {
        DiffLineKind::Add
    };
    for (hi, h) in file.hunks.iter().enumerate() {
        let (start, n) = if forward {
            (h.header.old_start, h.header.old_lines)
        } else {
            (h.header.new_start, h.header.new_lines)
        };
        let pos = usize::try_from(if n == 0 { start } else { start - 1 }).unwrap();
        out.extend_from_slice(src.get(cursor..pos).unwrap_or_default());
        cursor = pos;
        let set: &[usize] = picked[hi].as_deref().unwrap_or_default();
        for (li, l) in h.lines.iter().enumerate() {
            let is_base_line = l.kind == DiffLineKind::Context || l.kind == real_kind;
            let keep = l.kind == DiffLineKind::Context
                || if set.contains(&li) {
                    l.kind != real_kind
                } else {
                    l.kind == real_kind
                };
            if is_base_line {
                let have = src.get(cursor).expect("model: hunk beyond base content");
                cursor += 1;
                if keep {
                    out.push(have.clone());
                }
            } else if keep {
                out.push(Item {
                    text: l.text.clone(),
                    nl: l.no_newline != Some(true),
                });
            }
        }
    }
    out.extend_from_slice(src.get(cursor..).unwrap_or_default());
    // Semantics: only the last line's newline matters; lines in the middle always have one.
    let eof_newline = out.last().is_none_or(|i| i.nl);
    Content {
        lines: out.into_iter().map(|i| i.text).collect(),
        eof_newline,
    }
}

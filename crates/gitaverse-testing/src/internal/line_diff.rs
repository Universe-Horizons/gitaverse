//! A small line diff (LCS) and unified-hunk builder for the fakes and strategies (port of
//! `internal/line-diff.ts`). Correct, not fast: inputs whose line-count product exceeds
//! [`MAX_CELLS`] degrade to "delete all, add all".

use std::fmt::Write as _;

use gitaverse_domain::{DiffLine, DiffLineKind, Hunk, HunkHeader};

/// Kind of one edit-script operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditOp {
    Context,
    Add,
    Del,
}

/// One line of an edit script. `text` excludes the LF but keeps the CR of a CRLF line, as git
/// prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditLine {
    pub(crate) kind: EditOp,
    pub(crate) text: String,
    /// This line is the last of its side and has no terminator.
    pub(crate) no_newline: bool,
}

/// Lines of a text and whether its final line lacks a terminator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SplitText<'a> {
    pub(crate) lines: Vec<&'a str>,
    pub(crate) no_newline: bool,
}

/// Splits `text` into lines (on LF only).
pub(crate) fn split_lines(text: &str) -> SplitText<'_> {
    if text.is_empty() {
        return SplitText {
            lines: Vec::new(),
            no_newline: false,
        };
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    let no_newline = lines.last().is_some_and(|l| !l.is_empty());
    if !no_newline {
        lines.pop();
    }
    SplitText { lines, no_newline }
}

/// Above this many LCS cells the diff degrades to delete-all/add-all.
pub(crate) const MAX_CELLS: usize = 4_000_000;

/// Edit script turning `a` into `b` (deletions before additions within a change).
#[expect(
    clippy::many_single_char_names,
    reason = "the LCS table uses the textbook n, m, w, i, j"
)]
pub(crate) fn edit_script<S: AsRef<str>>(a: &[S], b: &[S]) -> Vec<EditOp> {
    let n = a.len();
    let m = b.len();
    if n.saturating_mul(m) > MAX_CELLS {
        let mut ops = vec![EditOp::Del; n];
        ops.extend(std::iter::repeat_n(EditOp::Add, m));
        return ops;
    }
    // lcs[i * (m + 1) + j] = LCS length of a[i..] and b[j..].
    let w = m + 1;
    let mut lcs = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * w + j] = if a[i].as_ref() == b[j].as_ref() {
                lcs[(i + 1) * w + j + 1] + 1
            } else {
                lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
            };
        }
    }
    let mut ops = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i].as_ref() == b[j].as_ref() {
            ops.push(EditOp::Context);
            i += 1;
            j += 1;
        } else if j >= m || (i < n && lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
            ops.push(EditOp::Del);
            i += 1;
        } else {
            ops.push(EditOp::Add);
            j += 1;
        }
    }
    ops
}

/// Full-file edit lines from old and new text. `key` maps a line to what is compared (e.g. with
/// whitespace removed for `--ignore-all-space`); the original text is kept in the output.
pub(crate) fn diff_texts(
    old_text: &str,
    new_text: &str,
    key: &dyn Fn(&str) -> String,
) -> Vec<EditLine> {
    let a = split_lines(old_text);
    let b = split_lines(new_text);
    // A missing final newline makes the last line differ from the same text with one.
    let keyed = |s: &SplitText<'_>| -> Vec<String> {
        let last = s.lines.len().saturating_sub(1);
        s.lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if s.no_newline && i == last {
                    format!("{}\u{0}", key(l))
                } else {
                    key(l)
                }
            })
            .collect()
    };
    let ops = edit_script(&keyed(&a), &keyed(&b));
    let mut out = Vec::with_capacity(ops.len());
    let (mut i, mut j) = (0usize, 0usize);
    for op in ops {
        match op {
            EditOp::Context | EditOp::Del => {
                let text = a.lines.get(i).copied().unwrap_or_default();
                let last = a.no_newline && i + 1 == a.lines.len();
                if op == EditOp::Context {
                    j += 1;
                }
                i += 1;
                let last_new = op == EditOp::Context && j == b.lines.len() && b.no_newline;
                out.push(EditLine {
                    kind: op,
                    text: text.to_owned(),
                    no_newline: last || last_new,
                });
            }
            EditOp::Add => {
                let text = b.lines.get(j).copied().unwrap_or_default();
                let last = b.no_newline && j + 1 == b.lines.len();
                j += 1;
                out.push(EditLine {
                    kind: EditOp::Add,
                    text: text.to_owned(),
                    no_newline: last,
                });
            }
        }
    }
    out
}

/// [`diff_texts`] comparing lines as they are.
pub(crate) fn diff_texts_exact(old_text: &str, new_text: &str) -> Vec<EditLine> {
    diff_texts(old_text, new_text, &|l| l.to_owned())
}

fn n32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Groups an edit script into unified hunks with `context` lines around each change.
pub(crate) fn build_hunks(lines: &[EditLine], context: usize) -> Vec<Hunk> {
    let changed: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind != EditOp::Context)
        .map(|(i, _)| i)
        .collect();
    if changed.is_empty() {
        return Vec::new();
    }
    // Ranges [start, end) of edit lines, merged when the context of two changes overlaps or
    // touches.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &i in &changed {
        let start = i.saturating_sub(context);
        let end = (i + context + 1).min(lines.len());
        match ranges.last_mut() {
            Some(prev) if start <= prev.1 => prev.1 = prev.1.max(end),
            _ => ranges.push((start, end)),
        }
    }
    // Line numbers before each edit line.
    let mut old_before = Vec::with_capacity(lines.len());
    let mut new_before = Vec::with_capacity(lines.len());
    let (mut o, mut n) = (0usize, 0usize);
    for l in lines {
        old_before.push(o);
        new_before.push(n);
        if l.kind != EditOp::Add {
            o += 1;
        }
        if l.kind != EditOp::Del {
            n += 1;
        }
    }
    let mut hunks = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        let first = old_before[start];
        let first_new = new_before[start];
        let (mut old_no, mut new_no) = (first, first_new);
        let (mut old_lines, mut new_lines) = (0usize, 0usize);
        let mut body = Vec::with_capacity(end - start);
        for l in &lines[start..end] {
            let mut line = match l.kind {
                EditOp::Context => {
                    old_no += 1;
                    new_no += 1;
                    old_lines += 1;
                    new_lines += 1;
                    let mut d = DiffLine::new(DiffLineKind::Context, l.text.clone());
                    d.old_no = Some(n32(old_no));
                    d.new_no = Some(n32(new_no));
                    d
                }
                EditOp::Del => {
                    old_no += 1;
                    old_lines += 1;
                    let mut d = DiffLine::new(DiffLineKind::Del, l.text.clone());
                    d.old_no = Some(n32(old_no));
                    d
                }
                EditOp::Add => {
                    new_no += 1;
                    new_lines += 1;
                    let mut d = DiffLine::new(DiffLineKind::Add, l.text.clone());
                    d.new_no = Some(n32(new_no));
                    d
                }
            };
            if l.no_newline {
                line.no_newline = Some(true);
            }
            body.push(line);
        }
        hunks.push(Hunk {
            header: HunkHeader {
                // git: a side with no lines starts at the line before the hunk (0 at the top).
                old_start: n32(if old_lines == 0 { first } else { first + 1 }),
                old_lines: n32(old_lines),
                new_start: n32(if new_lines == 0 {
                    first_new
                } else {
                    first_new + 1
                }),
                new_lines: n32(new_lines),
                section: None,
            },
            lines: body,
        });
    }
    hunks
}

/// Renders hunks as unified-diff text (`@@ ... @@` headers, `+`/`-`/space markers). Line texts
/// carry their own CR, so every line ends with LF, as in git's output.
pub(crate) fn render_hunks(hunks: &[Hunk]) -> String {
    let range = |start: u32, count: u32| {
        if count == 1 {
            start.to_string()
        } else {
            format!("{start},{count}")
        }
    };
    let mut out = String::new();
    for h in hunks {
        let section = h
            .header
            .section
            .as_ref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "@@ -{} +{} @@{section}",
            range(h.header.old_start, h.header.old_lines),
            range(h.header.new_start, h.header.new_lines)
        );
        for l in &h.lines {
            let marker = match l.kind {
                DiffLineKind::Context => ' ',
                DiffLineKind::Add => '+',
                DiffLineKind::Del => '-',
            };
            out.push(marker);
            out.push_str(&l.text);
            out.push('\n');
            if l.no_newline == Some(true) {
                out.push_str("\\ No newline at end of file\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(old_start: u32, old_lines: u32, new_start: u32, new_lines: u32) -> HunkHeader {
        HunkHeader {
            old_start,
            old_lines,
            new_start,
            new_lines,
            section: None,
        }
    }

    // TS `read-model-parts.test.ts`, describe `line diff`.

    #[test]
    fn splits_lines_and_detects_a_missing_final_newline() {
        assert_eq!(
            split_lines(""),
            SplitText {
                lines: vec![],
                no_newline: false
            }
        );
        assert_eq!(
            split_lines("a\nb\n"),
            SplitText {
                lines: vec!["a", "b"],
                no_newline: false
            }
        );
        assert_eq!(
            split_lines("a\nb"),
            SplitText {
                lines: vec!["a", "b"],
                no_newline: true
            }
        );
    }

    #[test]
    fn edit_scripts_are_minimal_and_put_deletions_first() {
        use EditOp::{Add, Context, Del};
        assert_eq!(
            edit_script(&["a", "b", "c"], &["a", "x", "c"]),
            [Context, Del, Add, Context]
        );
        assert_eq!(edit_script::<&str>(&[], &["a"]), [Add]);
        assert_eq!(edit_script::<&str>(&["a"], &[]), [Del]);
    }

    #[test]
    fn degrades_to_delete_all_add_all_on_huge_inputs() {
        let a: Vec<String> = (0..3000).map(|i| format!("a{i}")).collect();
        let b: Vec<String> = (0..3000).map(|i| format!("b{i}")).collect();
        let ops = edit_script(&a, &b);
        assert!(ops[..3000].iter().all(|x| *x == EditOp::Del));
        assert_eq!(ops.len(), 6000);
    }

    #[test]
    fn builds_hunks_with_git_line_numbers_merges_nearby_changes_renders_text() {
        let lines = diff_texts_exact("1\n2\n3\n4\n5\n6\n7\n8\n9\n", "1\n2\nX\n4\n5\n6\n7\nY\n9\n");
        let one = build_hunks(&lines, 3);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].header, header(1, 9, 1, 9));
        let two = build_hunks(&lines, 1);
        let headers: Vec<_> = two.iter().map(|h| h.header.clone()).collect();
        assert_eq!(headers, [header(2, 3, 2, 3), header(7, 3, 7, 3)]);
        assert_eq!(
            render_hunks(&two),
            "@@ -2,3 +2,3 @@\n 2\n-3\n+X\n 4\n@@ -7,3 +7,3 @@\n 7\n-8\n+Y\n 9\n"
        );
        assert_eq!(build_hunks(&diff_texts_exact("same\n", "same\n"), 3), []);
    }

    #[test]
    fn new_and_deleted_files_start_at_line_0_on_the_empty_side() {
        let add = build_hunks(&diff_texts_exact("", "a\n"), 3);
        assert_eq!(add[0].header, header(0, 0, 1, 1));
        assert_eq!(render_hunks(&add), "@@ -0,0 +1 @@\n+a\n");
        let del = build_hunks(&diff_texts_exact("a\nb\n", ""), 3);
        assert_eq!(del[0].header, header(1, 2, 0, 0));
    }

    #[test]
    fn marks_a_missing_final_newline_and_renders_the_marker() {
        let h = build_hunks(&diff_texts_exact("a\nb", "a\nb\n"), 3);
        assert_eq!(
            render_hunks(&h),
            "@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n"
        );
        let both = build_hunks(&diff_texts_exact("x\nsame", "y\nsame"), 3);
        assert_eq!(
            render_hunks(&both),
            "@@ -1,2 +1,2 @@\n-x\n+y\n same\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn renders_hunk_sections_crlf_lines_keep_their_cr_in_the_text_as_git_prints_them() {
        let lines = diff_texts_exact("a\r\nkeep\r\n", "b\r\nkeep\r\n");
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a\r", "b\r", "keep\r"]);
        let mut h = build_hunks(&lines, 0);
        for x in &mut h {
            x.header.section = Some("function f()".to_owned());
        }
        assert_eq!(render_hunks(&h), "@@ -1 +1 @@ function f()\n-a\r\n+b\r\n");
    }

    #[test]
    fn a_crlf_line_and_the_same_line_with_lf_differ() {
        let kinds: Vec<EditOp> = diff_texts_exact("a\r\n", "a\n")
            .iter()
            .map(|l| l.kind)
            .collect();
        assert_eq!(kinds, [EditOp::Del, EditOp::Add]);
    }
}

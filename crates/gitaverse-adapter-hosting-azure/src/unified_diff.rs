//! Unified diff of a changed file, produced locally because Azure DevOps has no endpoint that
//! returns a pull request as a patch (port of `unified-diff.ts`; it lists changed items, and
//! the contents come from the Items API).
//!
//! Line-based Myers diff with a bounded edit distance (a larger change is reported as one
//! replacement hunk, which is always valid). Lines keep their terminators during comparison,
//! so an added final newline or a CRLF/LF change shows up as a change, as in git.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::iter::repeat_n;

use gitaverse_hosting_common::js::decode_utf8;

/// What happened to a file between the two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileChangeKind {
    Add,
    Delete,
    Edit,
    Rename,
}

/// One changed file with both contents (`None` on the side that does not exist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChange {
    pub(crate) kind: FileChangeKind,
    /// Path in the new version (the old one for deletions); repository-relative, `/`-separated.
    pub(crate) path: String,
    /// Path in the old version of a rename.
    pub(crate) old_path: Option<String>,
    pub(crate) old_content: Option<Vec<u8>>,
    pub(crate) new_content: Option<Vec<u8>>,
}

/// Context lines around each change.
pub(crate) const CONTEXT_LINES: usize = 3;
/// Edit distance above which the whole file is one replacement.
pub(crate) const MAX_EDIT_DISTANCE: usize = 1500;

/// One step of an edit script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    /// The line is in both versions.
    Equal,
    /// Old only.
    Delete,
    /// New only.
    Add,
}

/// Splits into lines that keep their terminator; the last one may lack it.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn intern<'a>(lines: &[&'a str], table: &mut HashMap<&'a str, u32>) -> Vec<u32> {
    lines
        .iter()
        .map(|l| {
            let next = u32::try_from(table.len()).unwrap_or(u32::MAX);
            *table.entry(l).or_insert(next)
        })
        .collect()
}

/// The frontier value at diagonal `k` (offset by `offset`); 0 outside the array.
fn at(v: &[isize], offset: isize, k: isize) -> isize {
    usize::try_from(offset + k)
        .ok()
        .and_then(|i| v.get(i))
        .copied()
        .unwrap_or(0)
}

fn set(v: &mut [isize], offset: isize, k: isize, x: isize) {
    if let Some(slot) = usize::try_from(offset + k).ok().and_then(|i| v.get_mut(i)) {
        *slot = x;
    }
}

#[expect(
    clippy::many_single_char_names,
    reason = "the notation of Myers' paper (a, b, n, m, v, d, k, x, y)"
)]
/// Myers shortest edit script of the middle part; `None` when it needs more than `max` edits.
fn myers(a: &[u32], b: &[u32], max: usize) -> Option<Vec<Op>> {
    let n = a.len();
    let m = b.len();
    if n == 0 {
        return Some(vec![Op::Add; m]);
    }
    if m == 0 {
        return Some(vec![Op::Delete; n]);
    }
    let limit = isize::try_from(max.min(n + m)).ok()?;
    let (ni, mi) = (isize::try_from(n).ok()?, isize::try_from(m).ok()?);
    let offset = limit + 1;
    let mut v = vec![0_isize; usize::try_from(2 * limit + 3).ok()?];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found: Option<isize> = None;
    let mut d = 0;
    while d <= limit && found.is_none() {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let down = k == -d || (k != d && at(&v, offset, k - 1) < at(&v, offset, k + 1));
            let mut x = if down {
                at(&v, offset, k + 1)
            } else {
                at(&v, offset, k - 1) + 1
            };
            let mut y = x - k;
            while x < ni
                && y < mi
                && a.get(usize::try_from(x).ok()?) == b.get(usize::try_from(y).ok()?)
            {
                x += 1;
                y += 1;
            }
            set(&mut v, offset, k, x);
            if x >= ni && y >= mi {
                found = Some(d);
                break;
            }
            k += 2;
        }
        d += 1;
    }
    let found = found?;
    // Backtrack through the saved frontiers (trace[d] holds the state before round d).
    let mut ops = Vec::new();
    let (mut x, mut y) = (ni, mi);
    let mut d = found;
    while d > 0 {
        let frame = trace.get(usize::try_from(d).ok()?)?;
        let k = x - y;
        let down = k == -d || (k != d && at(frame, offset, k - 1) < at(frame, offset, k + 1));
        let prev_k = if down { k + 1 } else { k - 1 };
        let prev_x = at(frame, offset, prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            ops.push(Op::Equal);
            x -= 1;
            y -= 1;
        }
        ops.push(if down { Op::Add } else { Op::Delete });
        x = prev_x;
        y = prev_y;
        d -= 1;
    }
    while x > 0 && y > 0 {
        ops.push(Op::Equal);
        x -= 1;
        y -= 1;
    }
    ops.reverse();
    Some(ops)
}

/// Edit script of two token sequences (common prefix and suffix trimmed first).
pub(crate) fn edit_script(a: &[u32], b: &[u32], max: usize) -> Vec<Op> {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let a_rest = a.get(prefix..).unwrap_or_default();
    let b_rest = b.get(prefix..).unwrap_or_default();
    let suffix = a_rest
        .iter()
        .rev()
        .zip(b_rest.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let ma = a.get(prefix..a.len() - suffix).unwrap_or_default();
    let mb = b.get(prefix..b.len() - suffix).unwrap_or_default();
    let middle = myers(ma, mb, max).unwrap_or_else(|| {
        let mut ops = vec![Op::Delete; ma.len()];
        ops.extend(repeat_n(Op::Add, mb.len()));
        ops
    });
    let mut ops = vec![Op::Equal; prefix];
    ops.extend(middle);
    ops.extend(repeat_n(Op::Equal, suffix));
    ops
}

fn range(start: usize, count: usize) -> String {
    // Git's convention: an empty range starts at the line before it.
    let s = if count == 0 {
        start.saturating_sub(1)
    } else {
        start
    };
    if count == 1 {
        s.to_string()
    } else {
        format!("{s},{count}")
    }
}

fn body_line(prefix: char, line: &str, out: &mut Vec<String>) {
    if let Some(text) = line.strip_suffix('\n') {
        out.push(format!("{prefix}{text}"));
    } else {
        out.push(format!("{prefix}{line}"));
        out.push("\\ No newline at end of file".to_owned());
    }
}

/// Hunks (`@@ … @@` blocks) turning `old_lines` into `new_lines`; empty when identical.
pub(crate) fn hunks(old_lines: &[&str], new_lines: &[&str]) -> Vec<String> {
    let mut table = HashMap::new();
    let a = intern(old_lines, &mut table);
    let b = intern(new_lines, &mut table);
    let ops = edit_script(&a, &b, MAX_EDIT_DISTANCE);
    // Positions (0-based) in old/new before each op.
    let mut old_pos = Vec::with_capacity(ops.len());
    let mut new_pos = Vec::with_capacity(ops.len());
    let (mut oi, mut ni) = (0, 0);
    for op in &ops {
        old_pos.push(oi);
        new_pos.push(ni);
        if *op != Op::Add {
            oi += 1;
        }
        if *op != Op::Delete {
            ni += 1;
        }
    }
    let op_at = |i: usize| ops.get(i).copied().unwrap_or(Op::Equal);
    let mut out = Vec::new();
    let mut i = 0;
    while i < ops.len() {
        if op_at(i) == Op::Equal {
            i += 1;
            continue;
        }
        // Start of a change group: extend while the gap of equal ops is within 2 * context.
        let from = i.saturating_sub(CONTEXT_LINES);
        let mut end = i;
        let mut j = i;
        while j < ops.len() {
            if op_at(j) != Op::Equal {
                end = j;
                j += 1;
                continue;
            }
            let mut gap = 0;
            while j + gap < ops.len() && op_at(j + gap) == Op::Equal {
                gap += 1;
            }
            if j + gap >= ops.len() || gap > 2 * CONTEXT_LINES {
                break;
            }
            j += gap;
        }
        let to = ops.len().min(end + 1 + CONTEXT_LINES);
        let mut lines = Vec::new();
        let (mut old_count, mut new_count) = (0, 0);
        for p in from..to {
            let old_line = old_pos
                .get(p)
                .and_then(|&o| old_lines.get(o))
                .copied()
                .unwrap_or_default();
            let new_line = new_pos
                .get(p)
                .and_then(|&n| new_lines.get(n))
                .copied()
                .unwrap_or_default();
            match op_at(p) {
                Op::Equal => {
                    body_line(' ', old_line, &mut lines);
                    old_count += 1;
                    new_count += 1;
                }
                Op::Delete => {
                    body_line('-', old_line, &mut lines);
                    old_count += 1;
                }
                Op::Add => {
                    body_line('+', new_line, &mut lines);
                    new_count += 1;
                }
            }
        }
        let old_start = old_pos.get(from).copied().unwrap_or(0) + 1;
        let new_start = new_pos.get(from).copied().unwrap_or(0) + 1;
        out.push(format!(
            "@@ -{} +{} @@",
            range(old_start, old_count),
            range(new_start, new_count)
        ));
        out.extend(lines);
        i = to;
    }
    out
}

/// Whether the bytes look binary (a NUL in the first 8000 bytes, as git decides).
pub(crate) fn is_binary(bytes: Option<&[u8]>) -> bool {
    bytes.is_some_and(|b| b.iter().take(8000).any(|&x| x == 0))
}

/// Quotes a path the way git does for names with control characters, `"` or `\`.
pub(crate) fn quote_path(path: &str) -> String {
    let needs = path
        .chars()
        .any(|c| c < '\u{20}' || c == '"' || c == '\\' || c == '\u{7f}');
    if !needs {
        return path.to_owned();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' || c == '\u{7f}' => {
                let _ = write!(out, "\\{:03o}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn labelled(prefix: &str, path: &str) -> String {
    let q = quote_path(&format!("{prefix}/{path}"));
    // Git terminates names containing spaces with a tab so patch readers find the end.
    if path.contains(' ') {
        format!("{q}\t")
    } else {
        q
    }
}

/// The `diff --git` section of one changed file.
pub(crate) fn format_file_diff(change: &FileChange) -> String {
    let old_path = change.old_path.as_deref().unwrap_or(&change.path);
    let mut lines = vec![format!(
        "diff --git {} {}",
        quote_path(&format!("a/{old_path}")),
        quote_path(&format!("b/{}", change.path))
    )];
    if change.kind == FileChangeKind::Add {
        lines.push("new file mode 100644".to_owned());
    }
    if change.kind == FileChangeKind::Delete {
        lines.push("deleted file mode 100644".to_owned());
    }
    let same = matches!(
        (&change.old_content, &change.new_content),
        (Some(a), Some(b)) if a == b
    );
    if change.kind == FileChangeKind::Rename {
        lines.push(format!(
            "similarity index {}%",
            if same { "100" } else { "50" }
        ));
        lines.push(format!("rename from {}", quote_path(old_path)));
        lines.push(format!("rename to {}", quote_path(&change.path)));
    }
    let old_side = if change.kind == FileChangeKind::Add {
        "/dev/null".to_owned()
    } else {
        labelled("a", old_path)
    };
    let new_side = if change.kind == FileChangeKind::Delete {
        "/dev/null".to_owned()
    } else {
        labelled("b", &change.path)
    };
    if is_binary(change.old_content.as_deref()) || is_binary(change.new_content.as_deref()) {
        if !same {
            lines.push(format!(
                "Binary files {} and {} differ",
                old_side.strip_suffix('\t').unwrap_or(&old_side),
                new_side.strip_suffix('\t').unwrap_or(&new_side)
            ));
        }
        return format!("{}\n", lines.join("\n"));
    }
    let old_text = change
        .old_content
        .as_deref()
        .map(decode_utf8)
        .unwrap_or_default();
    let new_text = change
        .new_content
        .as_deref()
        .map(decode_utf8)
        .unwrap_or_default();
    let body = hunks(&split_lines(&old_text), &split_lines(&new_text));
    if !body.is_empty() {
        lines.push(format!("--- {old_side}"));
        lines.push(format!("+++ {new_side}"));
        lines.extend(body);
    }
    format!("{}\n", lines.join("\n"))
}

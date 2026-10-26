//! Strategies for unified diffs (with their `FileDiff`) and hunk-line selections (port of
//! `arb/diff.ts`).

use std::fmt::Write as _;

use gitaverse_domain::{
    DiffLineKind, DiffStatus, FileDiff, FileDiffSummary, FileEol, NoNewlineAtEof, RepoRelativePath,
};
use gitaverse_patch::{HunkSelection, SelectedHunk};
use proptest::prelude::*;

use super::paths::arb_simple_path;
use crate::internal::line_diff::{EditOp, build_hunks, diff_texts_exact, render_hunks};

/// A generated file change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDiffCase {
    /// The file.
    pub path: RepoRelativePath,
    /// Old content (`""` for a new file).
    pub old_text: String,
    /// New content (`""` for a deleted file).
    pub new_text: String,
    /// `git diff` text of the change (`diff --git` header, `---`/`+++`, hunks), applicable
    /// with `git apply`.
    pub text: String,
    /// The parsed form.
    pub file: FileDiff,
}

/// Options of [`arb_unified_diff`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnifiedDiffOptions {
    /// At most this many lines per side (default 30).
    pub max_lines: usize,
    /// Context lines (default 3, as git).
    pub context: usize,
}

impl Default for UnifiedDiffOptions {
    fn default() -> Self {
        Self {
            max_lines: 30,
            context: 3,
        }
    }
}

const LINE_ALPHABET: &[&str] = &[
    "a",
    "b",
    "c",
    "foo",
    "bar",
    "",
    "  indented",
    "tab\there",
    "ünï",
    "x = 1;",
    // A CRLF line: the CR is part of the line text, as git prints it.
    "crlf\r",
];

fn eol_of(text: &str) -> FileEol {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    if crlf > 0 && lf > 0 {
        FileEol::Mixed
    } else if crlf > 0 {
        FileEol::Crlf
    } else {
        FileEol::Lf
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Modify,
    Add,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Keep,
    Drop,
    Change,
    Insert,
}

fn join(lines: &[&str], no_eol: bool) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}{}", lines.join("\n"), if no_eol { "" } else { "\n" })
    }
}

fn n32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Single-file changes: modifications (including whole-file rewrites and edits at the start or
/// end), new files and deleted files, optionally without a final newline on either side. Lines
/// come from a small alphabet so context lines repeat (the hard case for patch tools).
pub fn arb_unified_diff(o: UnifiedDiffOptions) -> BoxedStrategy<UnifiedDiffCase> {
    let line = || prop::sample::select(LINE_ALPHABET);
    let kind = prop::sample::select(vec![
        Kind::Modify,
        Kind::Modify,
        Kind::Modify,
        Kind::Add,
        Kind::Delete,
    ]);
    let op = prop::sample::select(vec![Op::Keep, Op::Keep, Op::Drop, Op::Change, Op::Insert]);
    let context = o.context;
    (
        arb_simple_path(),
        kind,
        prop::collection::vec(line(), 1..=o.max_lines.max(1)),
        prop::collection::vec((op, line()), 0..=o.max_lines),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(move |(path, kind, old, ops, old_no_eol, new_no_eol)| {
            let old_lines: Vec<&str> = if kind == Kind::Add {
                Vec::new()
            } else {
                old.clone()
            };
            let mut new_lines: Vec<String> = Vec::new();
            match kind {
                Kind::Modify => {
                    for (i, l) in old_lines.iter().enumerate() {
                        let (op, text) = ops.get(i).copied().unwrap_or((Op::Keep, l));
                        match op {
                            Op::Keep => new_lines.push((*l).to_owned()),
                            Op::Change => new_lines.push(format!("{text}*")),
                            Op::Insert => {
                                new_lines.push(text.to_owned());
                                new_lines.push((*l).to_owned());
                            }
                            Op::Drop => {}
                        }
                    }
                    for (op, text) in ops.iter().skip(old_lines.len()) {
                        if *op == Op::Insert {
                            new_lines.push((*text).to_owned());
                        }
                    }
                }
                Kind::Add => new_lines = old.iter().map(|s| (*s).to_owned()).collect(),
                Kind::Delete => {}
            }
            let new_refs: Vec<&str> = new_lines.iter().map(String::as_str).collect();
            let mut old_text = join(&old_lines, old_no_eol);
            let mut new_text = join(&new_refs, new_no_eol);
            // TypeScript filtered unchanged files; flipping a final newline makes the change
            // without rejecting the case. The new side first; when it has no lines (a deletion
            // of a single empty line without a newline), the old side.
            if old_text == new_text {
                new_text = join(&new_refs, !new_no_eol);
            }
            if old_text == new_text {
                old_text = join(&old_lines, !old_no_eol);
            }
            build_case(&path, &old_text, &new_text, context)
        })
        .boxed()
}

fn build_case(path: &str, old_text: &str, new_text: &str, context: usize) -> UnifiedDiffCase {
    let lines = diff_texts_exact(old_text, new_text);
    let hunks = build_hunks(&lines, context);
    let additions = lines.iter().filter(|l| l.kind == EditOp::Add).count();
    let deletions = lines.iter().filter(|l| l.kind == EditOp::Del).count();
    let added = old_text.is_empty();
    let deleted = new_text.is_empty();
    let status = if added {
        DiffStatus::Added
    } else if deleted {
        DiffStatus::Deleted
    } else {
        DiffStatus::Modified
    };
    let mut header = format!("diff --git a/{path} b/{path}\n");
    if added {
        header.push_str("new file mode 100644\n");
    }
    if deleted {
        header.push_str("deleted file mode 100644\n");
    }
    let _ = write!(
        header,
        "--- {}\n+++ {}\n",
        if added {
            "/dev/null".to_owned()
        } else {
            format!("a/{path}")
        },
        if deleted {
            "/dev/null".to_owned()
        } else {
            format!("b/{path}")
        }
    );
    let rel = RepoRelativePath::parse(path).expect("a simple path");
    let file = FileDiff {
        summary: FileDiffSummary {
            path: rel.clone(),
            orig_path: None,
            status,
            similarity: None,
            additions: Some(n32(additions)),
            deletions: Some(n32(deletions)),
            binary: false,
            mode_old: (!added).then(|| "100644".to_owned()),
            mode_new: (!deleted).then(|| "100644".to_owned()),
            submodule: None,
        },
        eol: eol_of(if deleted { old_text } else { new_text }),
        truncated: false,
        no_newline_at_eof: NoNewlineAtEof {
            old: !old_text.is_empty() && !old_text.ends_with('\n'),
            new: !new_text.is_empty() && !new_text.ends_with('\n'),
        },
        hunks,
    };
    UnifiedDiffCase {
        path: rel,
        old_text: old_text.to_owned(),
        new_text: new_text.to_owned(),
        text: header + &render_hunks(&file.hunks),
        file,
    }
}

/// Random selections of `fd` for the patch algebra: each hunk is left out, selected whole
/// (`lines: None`) or selected partially (a subset, possibly empty, of its `add`/`del`
/// positions).
pub fn arb_hunk_selection(fd: &FileDiff) -> BoxedStrategy<HunkSelection> {
    let per_hunk: Vec<BoxedStrategy<Option<SelectedHunk>>> = fd
        .hunks
        .iter()
        .enumerate()
        .map(|(index, h)| {
            let changed: Vec<usize> = h
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| l.kind != DiffLineKind::Context)
                .map(|(i, _)| i)
                .collect();
            let len = changed.len();
            prop_oneof![
                Just(None),
                Just(Some(SelectedHunk { index, lines: None })),
                prop::sample::subsequence(changed, 0..=len).prop_map(move |lines| Some(
                    SelectedHunk {
                        index,
                        lines: Some(lines)
                    }
                )),
            ]
            .boxed()
        })
        .collect();
    let path = fd.summary.path.clone();
    per_hunk
        .prop_map(move |picked| HunkSelection {
            path: path.clone(),
            hunks: picked.into_iter().flatten().collect(),
        })
        .boxed()
}

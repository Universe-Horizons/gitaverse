//! Diffs between two in-memory file sets, shaped like `git diff` reports them (port of
//! `read-model/diff-model.ts`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use gitaverse_domain::{
    DiffOptions, DiffStatus, FileDiff, FileDiffSummary, FileEol, IgnoreWhitespace, NoNewlineAtEof,
    sniff_binary,
};

use super::scenario_data::scenario_path;
use crate::internal::line_diff::{EditOp, build_hunks, diff_texts, render_hunks};

/// One file of a side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SideFile {
    pub(crate) content: Vec<u8>,
    pub(crate) mode: String,
}

/// A complete file set (a tree, the index or the worktree).
pub(crate) type Side = BTreeMap<String, SideFile>;

/// One changed path, before rendering.
#[derive(Debug, Clone)]
pub(crate) struct FileChange {
    pub(crate) summary: FileDiffSummary,
    pub(crate) old: Option<SideFile>,
    pub(crate) new: Option<SideFile>,
}

type LineKey = Box<dyn Fn(&str) -> String>;

fn whitespace_key(mode: Option<IgnoreWhitespace>) -> LineKey {
    match mode {
        Some(IgnoreWhitespace::All) => {
            Box::new(|l| l.chars().filter(|c| !c.is_whitespace()).collect())
        }
        Some(IgnoreWhitespace::Change) => Box::new(|l| {
            let mut out = String::with_capacity(l.len());
            let mut in_space = false;
            for c in l.chars() {
                if c.is_whitespace() {
                    if !in_space {
                        out.push(' ');
                    }
                    in_space = true;
                } else {
                    out.push(c);
                    in_space = false;
                }
            }
            out.trim_end().to_owned()
        }),
        Some(IgnoreWhitespace::Eol) => Box::new(|l| l.trim_end().to_owned()),
        Some(IgnoreWhitespace::None) | None => Box::new(str::to_owned),
    }
}

fn text_of(f: Option<&SideFile>) -> String {
    f.map(|f| String::from_utf8_lossy(&f.content).into_owned())
        .unwrap_or_default()
}

fn is_binary(f: Option<&SideFile>) -> bool {
    f.is_some_and(|f| sniff_binary(&f.content))
}

fn n32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Line counts of a text change (`git diff --numstat`).
fn line_stats(old: Option<&SideFile>, new: Option<&SideFile>, opts: &DiffOptions) -> (u32, u32) {
    let key = whitespace_key(opts.ignore_whitespace);
    let lines = diff_texts(&text_of(old), &text_of(new), &*key);
    let additions = lines.iter().filter(|l| l.kind == EditOp::Add).count();
    let deletions = lines.iter().filter(|l| l.kind == EditOp::Del).count();
    (n32(additions), n32(deletions))
}

fn summary_of(
    path: &str,
    status: DiffStatus,
    old: Option<&SideFile>,
    new: Option<&SideFile>,
    opts: &DiffOptions,
    orig_path: Option<&str>,
) -> FileDiffSummary {
    let binary = is_binary(old) || is_binary(new);
    let (additions, deletions) = if binary {
        (None, None)
    } else {
        let (a, d) = line_stats(old, new, opts);
        (Some(a), Some(d))
    };
    let first_mode = old.or(new).map(|f| f.mode.as_str());
    FileDiffSummary {
        path: scenario_path(path),
        orig_path: orig_path.map(scenario_path),
        status,
        similarity: orig_path.map(|_| 100),
        additions,
        deletions,
        binary,
        mode_old: old.map(|f| f.mode.clone()),
        mode_new: new.map(|f| f.mode.clone()),
        submodule: (first_mode == Some("160000")).then_some(true),
    }
}

fn is_symlink(f: &SideFile) -> bool {
    f.mode == "120000"
}

/// Changes from `old_side` to `new_side`, sorted by path. With renames (git's default) an added
/// file whose content equals a deleted file's is reported as a rename (`R`, similarity 100);
/// copies and inexact renames are not detected.
pub(crate) fn compare_sides(
    old_side: &Side,
    new_side: &Side,
    opts: &DiffOptions,
) -> Vec<FileChange> {
    let mut deleted: Vec<&str> = Vec::new();
    let mut added: Vec<&str> = Vec::new();
    let mut changes: Vec<FileChange> = Vec::new();
    let paths: BTreeSet<&str> = old_side
        .keys()
        .chain(new_side.keys())
        .map(String::as_str)
        .collect();
    for path in paths {
        match (old_side.get(path), new_side.get(path)) {
            (Some(a), Some(b)) => {
                if a.content == b.content && a.mode == b.mode {
                    continue;
                }
                let status = if is_symlink(a) == is_symlink(b) {
                    DiffStatus::Modified
                } else {
                    DiffStatus::TypeChanged
                };
                changes.push(FileChange {
                    summary: summary_of(path, status, Some(a), Some(b), opts, None),
                    old: Some(a.clone()),
                    new: Some(b.clone()),
                });
            }
            (Some(_), None) => deleted.push(path),
            (None, Some(_)) => added.push(path),
            (None, None) => {}
        }
    }
    let mut renamed_from: HashSet<&str> = HashSet::new();
    for path in added {
        let Some(b) = new_side.get(path) else {
            continue;
        };
        let source = if opts.renames == Some(false) {
            None
        } else {
            deleted.iter().copied().find(|d| {
                !renamed_from.contains(d)
                    && old_side.get(*d).is_some_and(|a| a.content == b.content)
            })
        };
        match source {
            Some(src) => {
                renamed_from.insert(src);
                let a = old_side.get(src);
                changes.push(FileChange {
                    summary: summary_of(path, DiffStatus::Renamed, a, Some(b), opts, Some(src)),
                    old: a.cloned(),
                    new: Some(b.clone()),
                });
            }
            None => changes.push(FileChange {
                summary: summary_of(path, DiffStatus::Added, None, Some(b), opts, None),
                old: None,
                new: Some(b.clone()),
            }),
        }
    }
    for path in deleted {
        if renamed_from.contains(path) {
            continue;
        }
        let a = old_side.get(path);
        changes.push(FileChange {
            summary: summary_of(path, DiffStatus::Deleted, a, None, opts, None),
            old: a.cloned(),
            new: None,
        });
    }
    changes.sort_by(|x, y| x.summary.path.as_str().cmp(y.summary.path.as_str()));
    changes
}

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

fn ends_without_newline(f: Option<&SideFile>) -> bool {
    f.and_then(|f| f.content.last())
        .is_some_and(|b| *b != b'\n')
}

/// The full file diff of one change, with hunks cut after `opts.max_bytes` of rendered text.
pub(crate) fn file_diff_of(change: &FileChange, opts: &DiffOptions) -> FileDiff {
    let summary = change.summary.clone();
    let no_newline_at_eof = NoNewlineAtEof {
        old: !summary.binary && ends_without_newline(change.old.as_ref()),
        new: !summary.binary && ends_without_newline(change.new.as_ref()),
    };
    let new_text = text_of(change.new.as_ref());
    let old_text = text_of(change.old.as_ref());
    let eol = eol_of(if change.new.is_none() {
        &old_text
    } else {
        &new_text
    });
    if summary.binary {
        return FileDiff {
            summary,
            hunks: Vec::new(),
            eol,
            truncated: false,
            no_newline_at_eof,
        };
    }
    let key = whitespace_key(opts.ignore_whitespace);
    let context = usize::try_from(opts.context.unwrap_or(3)).unwrap_or(usize::MAX);
    let all = build_hunks(&diff_texts(&old_text, &new_text, &*key), context);
    let mut truncated = false;
    let hunks = match opts.max_bytes {
        None => all,
        Some(max) => {
            let mut used = 0u64;
            let mut kept = Vec::new();
            for h in all {
                let rendered = render_hunks(std::slice::from_ref(&h));
                used += u64::try_from(rendered.len()).unwrap_or(u64::MAX);
                if used > max {
                    truncated = true;
                    break;
                }
                kept.push(h);
            }
            kept
        }
    };
    FileDiff {
        summary,
        hunks,
        eol,
        truncated,
        no_newline_at_eof,
    }
}

//! Test-only proptest strategies for the patch algebra (port of `__fixtures__/arb.ts`):
//! consistent file diffs together with the old and new content they describe, and selections
//! over them.
//!
//! Generated hunks follow git's conventions: line numbers and headers are consistent, every
//! change run lists deletions before additions, context separates hunks by at least one line, a
//! hunk without leading (trailing) context starts (ends) the file, and only the last line of a
//! side may lack its newline.

use gitaverse_domain::{
    DiffLine, DiffLineKind, DiffStatus, FileDiff, FileDiffSummary, FileEol, Hunk, HunkHeader,
    NoNewlineAtEof, RepoRelativePath,
};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};

use super::content::Content;
use crate::{HunkSelection, SelectedHunk};

/// A file diff with the content of both sides.
#[derive(Debug, Clone)]
pub(crate) struct DiffCase {
    pub(crate) file: FileDiff,
    pub(crate) old: Content,
    pub(crate) new: Content,
}

const TRICKY_TEXTS: [&str; 17] = [
    "",
    " ",
    "a",
    "b",
    "-x",
    "+y",
    "--- a/file",
    "+++ b/file",
    "@@ -1 +1 @@",
    "\\ not a marker",
    "tab\there",
    "trailing space ",
    "ünïcödé 日本語",
    "emoji 😀",
    "x\r",
    "\r",
    "diff --git a/x b/x",
];

fn line_text() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => select(&TRICKY_TEXTS[..]).prop_map(str::to_owned),
        1 => "[ -~\t\r\u{e9}\u{65e5}\u{1f600}]{0,12}",
    ]
}

const PATH_NAMES: [&str; 11] = [
    "file.txt",
    "dir/sub/file.ts",
    "with space.txt",
    "dir with space/a b c",
    "ünïcödé/日本.txt",
    "quote\"name",
    "back\\slash",
    "tab\tname",
    "new\nline",
    "-leading-dash",
    "a/b/c/d/e/f/g.md",
];

pub(crate) fn arb_path() -> impl Strategy<Value = RepoRelativePath> {
    select(&PATH_NAMES[..]).prop_map(|p| RepoRelativePath::parse(p).unwrap())
}

#[derive(Debug, Clone)]
struct Block {
    dels: Vec<String>,
    adds: Vec<String>,
}

#[derive(Debug, Clone)]
struct HunkSpec {
    gap: usize,
    lead: Vec<String>,
    blocks: Vec<(Block, Vec<String>)>,
}

fn block() -> impl Strategy<Value = Block> {
    (
        prop::collection::vec(line_text(), 0..=3),
        prop::collection::vec(line_text(), 0..=3),
    )
        .prop_filter("a block changes something", |(d, a)| d.len() + a.len() > 0)
        .prop_map(|(dels, adds)| Block { dels, adds })
}

fn ctx(min: usize) -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(line_text(), min..=3)
}

fn hunk_spec(first: bool) -> impl Strategy<Value = HunkSpec> {
    (
        if first { 0..=3_usize } else { 1..=3_usize },
        ctx(1),
        prop::collection::vec((block(), ctx(1)), 1..=3),
    )
        .prop_map(|(gap, lead, blocks)| HunkSpec { gap, lead, blocks })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Same,
    Del,
    Add,
}

#[derive(Debug, Clone)]
struct Item {
    kind: ItemKind,
    text: String,
    in_hunk: Option<usize>,
}

#[derive(Debug, Clone)]
struct Layout {
    items: Vec<Item>,
    hunk_count: usize,
}

fn layout() -> impl Strategy<Value = Layout> {
    (
        hunk_spec(true),
        prop::collection::vec(hunk_spec(false), 0..=3),
        any::<bool>(),
        (0..=2_usize).prop_map(|n| n > 0),
        prop::collection::vec(line_text(), 1..=2),
    )
        .prop_map(|(first, rest, at_start, at_end, tail)| {
            let specs: Vec<HunkSpec> = std::iter::once(first).chain(rest).collect();
            let mut out: Vec<Item> = Vec::new();
            let mut gap_counter = 0;
            let same = |text: String, in_hunk| Item {
                kind: ItemKind::Same,
                text,
                in_hunk,
            };
            for (hi, s) in specs.iter().enumerate() {
                let lead: &[String] = if hi == 0 && at_start { &[] } else { &s.lead };
                let gap = if hi == 0 && at_start { 0 } else { s.gap };
                for _ in 0..gap {
                    gap_counter += 1;
                    out.push(same(format!("gap {gap_counter}"), None));
                }
                for t in lead {
                    out.push(same(t.clone(), Some(hi)));
                }
                for (bi, (b, after)) in s.blocks.iter().enumerate() {
                    for t in &b.dels {
                        out.push(Item {
                            kind: ItemKind::Del,
                            text: t.clone(),
                            in_hunk: Some(hi),
                        });
                    }
                    for t in &b.adds {
                        out.push(Item {
                            kind: ItemKind::Add,
                            text: t.clone(),
                            in_hunk: Some(hi),
                        });
                    }
                    let last = hi == specs.len() - 1 && bi == s.blocks.len() - 1;
                    let after: &[String] = if last && at_end { &[] } else { after };
                    for t in after {
                        out.push(same(t.clone(), Some(hi)));
                    }
                }
            }
            if !at_end {
                for t in &tail {
                    out.push(same(format!("tail {t}"), None));
                }
            }
            Layout {
                items: out,
                hunk_count: specs.len(),
            }
        })
}

fn last_index(items: &[Item], old: bool) -> Option<usize> {
    let side = if old { ItemKind::Del } else { ItemKind::Add };
    items
        .iter()
        .rposition(|i| i.kind == ItemKind::Same || i.kind == side)
}

fn count_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap()
}

fn hunks_of(
    items: &[Item],
    hunk_count: usize,
    nn_old: Option<usize>,
    nn_new: Option<usize>,
) -> Vec<Hunk> {
    struct Current {
        lines: Vec<DiffLine>,
        old_pos: u32,
        new_pos: u32,
        id: usize,
    }
    fn close(current: &mut Option<Current>, hunks: &mut Vec<Hunk>) {
        let Some(c) = current.take() else {
            return;
        };
        let oc = count_u32(
            c.lines
                .iter()
                .filter(|l| l.kind != DiffLineKind::Add)
                .count(),
        );
        let nc = count_u32(
            c.lines
                .iter()
                .filter(|l| l.kind != DiffLineKind::Del)
                .count(),
        );
        hunks.push(Hunk {
            header: HunkHeader {
                old_start: if oc == 0 { c.old_pos } else { c.old_pos + 1 },
                old_lines: oc,
                new_start: if nc == 0 { c.new_pos } else { c.new_pos + 1 },
                new_lines: nc,
                section: (c.id % 2 == 1).then(|| format!("function f{}()", c.id)),
            },
            lines: c.lines,
        });
    }
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut o: u32 = 0;
    let mut n: u32 = 0;
    let mut current: Option<Current> = None;
    for (i, it) in items.iter().enumerate() {
        match it.in_hunk {
            None => close(&mut current, &mut hunks),
            Some(id) if current.as_ref().is_none_or(|c| c.id != id) => {
                close(&mut current, &mut hunks);
                current = Some(Current {
                    lines: Vec::new(),
                    old_pos: o,
                    new_pos: n,
                    id,
                });
            }
            Some(_) => {}
        }
        let nn = (it.kind != ItemKind::Add && Some(i) == nn_old)
            || (it.kind != ItemKind::Del && Some(i) == nn_new);
        let kind = match it.kind {
            ItemKind::Same => DiffLineKind::Context,
            ItemKind::Del => DiffLineKind::Del,
            ItemKind::Add => DiffLineKind::Add,
        };
        let line = DiffLine {
            kind,
            text: it.text.clone(),
            old_no: (it.kind != ItemKind::Add).then_some(o + 1),
            new_no: (it.kind != ItemKind::Del).then_some(n + 1),
            no_newline: nn.then_some(true),
        };
        if it.kind != ItemKind::Add {
            o += 1;
        }
        if it.kind != ItemKind::Del {
            n += 1;
        }
        if let Some(c) = current.as_mut() {
            c.lines.push(line);
        }
    }
    close(&mut current, &mut hunks);
    assert_eq!(hunks.len(), hunk_count, "arb: hunk count mismatch");
    hunks
}

fn content_of_side(items: &[Item], old: bool, eof_newline: bool) -> Content {
    let side = if old { ItemKind::Del } else { ItemKind::Add };
    let lines: Vec<String> = items
        .iter()
        .filter(|i| i.kind == ItemKind::Same || i.kind == side)
        .map(|i| i.text.clone())
        .collect();
    Content {
        eof_newline: lines.is_empty() || eof_newline,
        lines,
    }
}

fn eol_of(hunks: &[Hunk]) -> FileEol {
    let all: Vec<&DiffLine> = hunks.iter().flat_map(|h| &h.lines).collect();
    let cr = all.iter().filter(|l| l.text.ends_with('\r')).count();
    if cr == 0 {
        FileEol::Lf
    } else if cr == all.len() {
        FileEol::Crlf
    } else {
        FileEol::Mixed
    }
}

/// The summary fields a case is built with (TS `meta`).
struct Meta {
    path: RepoRelativePath,
    orig_path: Option<RepoRelativePath>,
    status: DiffStatus,
    similarity: Option<u8>,
    mode_old: Option<String>,
    mode_new: Option<String>,
}

fn case_of(items: &[Item], hunk_count: usize, old_nl: bool, new_nl: bool, meta: Meta) -> DiffCase {
    let lo = last_index(items, true);
    let ln = last_index(items, false);
    // A line shared by both sides at the end has the same newline state on both; a shared line
    // that is last on one side only is followed by more lines on the other, so it has a newline.
    let shared = |i: Option<usize>| i.is_some_and(|i| items[i].kind == ItemKind::Same);
    let old_eol = (shared(lo) && lo != ln) || old_nl;
    let new_eol = if lo == ln && lo.is_some() {
        old_eol
    } else {
        (shared(ln) && lo != ln) || new_nl
    };
    let hunks = hunks_of(
        items,
        hunk_count,
        if old_eol { None } else { lo },
        if new_eol { None } else { ln },
    );
    let count = |k: ItemKind| count_u32(items.iter().filter(|i| i.kind == k).count());
    let no_newline_at_eof = NoNewlineAtEof {
        old: hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.kind != DiffLineKind::Add && l.no_newline == Some(true)),
        new: hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.kind != DiffLineKind::Del && l.no_newline == Some(true)),
    };
    DiffCase {
        file: FileDiff {
            summary: FileDiffSummary {
                path: meta.path,
                orig_path: meta.orig_path,
                status: meta.status,
                similarity: meta.similarity,
                additions: Some(count(ItemKind::Add)),
                deletions: Some(count(ItemKind::Del)),
                binary: false,
                mode_old: meta.mode_old,
                mode_new: meta.mode_new,
                submodule: None,
            },
            eol: eol_of(&hunks),
            hunks,
            truncated: false,
            no_newline_at_eof,
        },
        old: content_of_side(items, true, old_eol),
        new: content_of_side(items, false, new_eol),
    }
}

fn crlf_map(crlf: bool, items: Vec<Item>) -> Vec<Item> {
    if !crlf {
        return items;
    }
    items
        .into_iter()
        .map(|mut i| {
            if !i.text.ends_with('\r') {
                i.text.push('\r');
            }
            i
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
enum Variant {
    Plain,
    Mode,
    Rename,
}

/// A modification (status M, optionally with a mode change or as a rename).
pub(crate) fn arb_modify_case() -> impl Strategy<Value = DiffCase> {
    (
        layout(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        arb_path(),
        select(
            &[
                Variant::Plain,
                Variant::Plain,
                Variant::Mode,
                Variant::Rename,
            ][..],
        ),
    )
        .prop_map(|(l, old_nl, new_nl, crlf, path, variant)| {
            let items = crlf_map(crlf, l.items);
            let meta = match variant {
                Variant::Rename => Meta {
                    orig_path: Some(
                        RepoRelativePath::parse(&format!("renamed from/{path}")).unwrap(),
                    ),
                    path,
                    status: DiffStatus::Renamed,
                    similarity: Some(87),
                    mode_old: Some("100644".into()),
                    mode_new: Some("100644".into()),
                },
                Variant::Plain | Variant::Mode => Meta {
                    path,
                    orig_path: None,
                    status: DiffStatus::Modified,
                    similarity: None,
                    mode_old: Some("100644".into()),
                    mode_new: Some(
                        if matches!(variant, Variant::Mode) {
                            "100755"
                        } else {
                            "100644"
                        }
                        .into(),
                    ),
                },
            };
            case_of(&items, l.hunk_count, old_nl, new_nl, meta)
        })
}

/// Plain modifications only (status M, no mode change).
pub(crate) fn arb_plain_modify_case() -> impl Strategy<Value = DiffCase> {
    (
        layout(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        arb_path(),
    )
        .prop_map(|(l, old_nl, new_nl, crlf, path)| {
            let meta = Meta {
                path,
                orig_path: None,
                status: DiffStatus::Modified,
                similarity: None,
                mode_old: Some("100644".into()),
                mode_new: Some("100644".into()),
            };
            case_of(&crlf_map(crlf, l.items), l.hunk_count, old_nl, new_nl, meta)
        })
}

/// A new (A) or deleted (D) file: one hunk with only additions or only deletions.
pub(crate) fn arb_create_delete_case() -> impl Strategy<Value = DiffCase> {
    (
        prop::collection::vec(line_text(), 1..=8),
        any::<bool>(),
        any::<bool>(),
        arb_path(),
    )
        .prop_map(|(lines, nl, create, path)| {
            let kind = if create { ItemKind::Add } else { ItemKind::Del };
            let items: Vec<Item> = lines
                .into_iter()
                .map(|text| Item {
                    kind,
                    text,
                    in_hunk: Some(0),
                })
                .collect();
            let meta = |status, mode_old: Option<&str>, mode_new: Option<&str>| Meta {
                path: path.clone(),
                orig_path: None,
                status,
                similarity: None,
                mode_old: mode_old.map(str::to_owned),
                mode_new: mode_new.map(str::to_owned),
            };
            if create {
                case_of(
                    &items,
                    1,
                    true,
                    nl,
                    meta(DiffStatus::Added, None, Some("100644")),
                )
            } else {
                case_of(
                    &items,
                    1,
                    nl,
                    true,
                    meta(DiffStatus::Deleted, Some("100644"), None),
                )
            }
        })
}

/// Modifications (weight 4) and new or deleted files (weight 1).
pub(crate) fn arb_diff_case() -> impl Strategy<Value = DiffCase> {
    prop_oneof![
        4 => arb_modify_case(),
        1 => arb_create_delete_case(),
    ]
}

/// Positions of the change lines of a hunk.
pub(crate) fn change_indices(h: &Hunk) -> Vec<usize> {
    h.lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind != DiffLineKind::Context)
        .map(|(i, _)| i)
        .collect()
}

/// A selection over `file`: each hunk unselected, whole, or a subset of its lines.
pub(crate) fn arb_selection(file: &FileDiff) -> impl Strategy<Value = HunkSelection> + use<> {
    let per_hunk: Vec<BoxedStrategy<Option<SelectedHunk>>> = file
        .hunks
        .iter()
        .enumerate()
        .map(|(index, h)| {
            let all: Vec<usize> = (0..h.lines.len()).collect();
            let n = all.len();
            prop_oneof![
                Just(None),
                Just(Some(SelectedHunk::whole(index))),
                subsequence(all, 0..=n)
                    .prop_map(move |lines| Some(SelectedHunk::with_lines(index, lines))),
            ]
            .boxed()
        })
        .collect();
    let path = file.summary.path.clone();
    per_hunk.prop_map(move |entries| HunkSelection {
        path: path.clone(),
        hunks: entries.into_iter().flatten().collect(),
    })
}

/// Two disjoint selections of change lines, as line sets per hunk.
pub(crate) fn arb_disjoint_pair(
    file: &FileDiff,
) -> impl Strategy<Value = (HunkSelection, HunkSelection)> + use<> {
    let per_hunk: Vec<_> = file
        .hunks
        .iter()
        .map(|h| prop::collection::vec(0_u8..3, h.lines.len()))
        .collect();
    let path = file.summary.path.clone();
    per_hunk.prop_map(move |assign| {
        let sel = |which: u8| HunkSelection {
            path: path.clone(),
            hunks: assign
                .iter()
                .enumerate()
                .map(|(index, a)| {
                    let lines: Vec<usize> = a
                        .iter()
                        .enumerate()
                        .filter(|&(_, &v)| v == which)
                        .map(|(i, _)| i)
                        .collect();
                    SelectedHunk::with_lines(index, lines)
                })
                .collect(),
        };
        (sel(1), sel(2))
    })
}

/// Every change line of every hunk.
pub(crate) fn whole_selection(file: &FileDiff) -> HunkSelection {
    HunkSelection {
        path: file.summary.path.clone(),
        hunks: (0..file.hunks.len()).map(SelectedHunk::whole).collect(),
    }
}

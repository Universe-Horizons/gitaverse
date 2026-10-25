//! Port of `conflicts/conflicts.prop.test.ts`.

use proptest::prelude::*;
use proptest::sample::select;

use super::markers::{DEFAULT_MARKER_SIZE, MarkerKind, match_marker};
use super::{
    BothOrder, ChunkSelector, ConflictFile, ConflictSegment, ConflictSide, ConflictStyle, LinePick,
    ParseConflictsOptions, Resolve, assemble_result, has_markers, parse_conflicts,
    render_conflicts,
};

const SIZE: usize = DEFAULT_MARKER_SIZE;

/// True when `line` would be read as a marker of the default size (any kind).
fn is_marker(line: &str) -> bool {
    match_marker(line, 0, line.len(), SIZE).is_some()
}

/// Lines that look like markers but are not (other sizes, other trailing characters).
const LOOKALIKES: [&str; 9] = [
    "<<<<<<<< eight",
    "<<<<<<x",
    ">>>>>>>>",
    ">>>>>>>x",
    "======== ",
    "======",
    "||||||||",
    " <<<<<<< ",
    "<<<<<<<\ttab",
];

/// Any single line without LF/CR that is not a marker of the default size. The TS generator
/// draws graphemes; this one draws printable ASCII, the marker characters and a few non-ASCII
/// letters, emoji and combining marks.
fn arb_line() -> impl Strategy<Value = String> {
    prop_oneof![
        5 => "[ -~<>=|\u{e9}\u{65e5}\u{1f642}\u{301}]{0,12}",
        1 => select(&LOOKALIKES[..]).prop_map(str::to_owned),
    ]
    .prop_map(|s| s.replace(['\r', '\n'], ""))
    .prop_filter("not a marker", |s| !is_marker(s))
}

fn arb_lines() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(arb_line(), 0..=5)
}

/// Context may also hold stray separator/base/close markers (rerere reads them as content).
fn arb_context_line() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => arb_line(),
        1 => select(&["=======", "|||||||", ">>>>>>> stray", ">>>>>>>"][..]).prop_map(str::to_owned),
    ]
}

fn arb_label() -> impl Strategy<Value = Option<String>> {
    proptest::option::of("[ -~\u{e9}\u{1f642}]{0,10}".prop_map(|s| s.replace(['\r', '\n'], "")))
}

#[derive(Debug, Clone)]
struct RegionPiece {
    ours: Vec<String>,
    base: Option<Vec<String>>,
    theirs: Vec<String>,
    labels: (Option<String>, Option<String>, Option<String>),
}

#[derive(Debug, Clone)]
enum Piece {
    Region(RegionPiece),
    Context(Vec<String>),
}

fn arb_region(with_base: BoxedStrategy<bool>) -> impl Strategy<Value = Piece> {
    (
        arb_lines(),
        arb_lines(),
        arb_lines(),
        with_base,
        (arb_label(), arb_label(), arb_label()),
    )
        .prop_map(|(ours, base, theirs, has_base, labels)| {
            Piece::Region(RegionPiece {
                ours,
                base: has_base.then_some(base),
                theirs,
                labels,
            })
        })
}

fn arb_context() -> impl Strategy<Value = Piece> {
    prop::collection::vec(arb_context_line(), 1..=4).prop_map(Piece::Context)
}

#[derive(Debug, Clone)]
struct DocSpec {
    pieces: Vec<Piece>,
    eol: &'static str,
    /// Drop the final line ending (only when the document ends with context).
    trim_end: bool,
}

fn arb_doc(with_base: BoxedStrategy<bool>) -> impl Strategy<Value = DocSpec> {
    (
        prop::collection::vec(prop_oneof![arb_region(with_base), arb_context()], 0..=8),
        select(&["\n", "\r\n"][..]),
        any::<bool>(),
    )
        .prop_map(|(pieces, eol, trim_end)| DocSpec {
            pieces,
            eol,
            trim_end,
        })
}

fn any_base() -> BoxedStrategy<bool> {
    any::<bool>().boxed()
}

struct Doc {
    text: String,
    ours: String,
    theirs: String,
    base: String,
    regions: Vec<RegionPiece>,
}

fn build(d: &DocSpec) -> Doc {
    let eol = d.eol;
    let ls = |xs: &[String]| -> String { xs.iter().flat_map(|l| [l.as_str(), eol]).collect() };
    let marker = |ch: char, label: &Option<String>| {
        let mut s: String = std::iter::repeat_n(ch, SIZE).collect();
        if let Some(label) = label {
            s.push(' ');
            s.push_str(label);
        }
        s.push_str(eol);
        s
    };
    let mut doc = Doc {
        text: String::new(),
        ours: String::new(),
        theirs: String::new(),
        base: String::new(),
        regions: Vec::new(),
    };
    for p in &d.pieces {
        match p {
            Piece::Context(lines) => {
                let c = ls(lines);
                doc.text.push_str(&c);
                doc.ours.push_str(&c);
                doc.theirs.push_str(&c);
                doc.base.push_str(&c);
            }
            Piece::Region(r) => {
                doc.text.push_str(&marker('<', &r.labels.0));
                doc.text.push_str(&ls(&r.ours));
                if let Some(base) = &r.base {
                    doc.text.push_str(&marker('|', &r.labels.1));
                    doc.text.push_str(&ls(base));
                }
                doc.text.push_str(&marker('=', &None));
                doc.text.push_str(&ls(&r.theirs));
                doc.text.push_str(&marker('>', &r.labels.2));
                doc.ours.push_str(&ls(&r.ours));
                doc.theirs.push_str(&ls(&r.theirs));
                doc.base
                    .push_str(&ls(r.base.as_deref().unwrap_or_default()));
                doc.regions.push(r.clone());
            }
        }
    }
    if d.trim_end && matches!(d.pieces.last(), Some(Piece::Context(_))) {
        for s in [&mut doc.text, &mut doc.ours, &mut doc.theirs, &mut doc.base] {
            s.truncate(s.len() - eol.len());
        }
    }
    doc
}

fn parse(t: &str, style: Option<ConflictStyle>) -> ConflictFile {
    parse_conflicts(t, style, ParseConflictsOptions::default()).unwrap()
}

fn assembled(f: &ConflictFile) -> String {
    assemble_result(f).unwrap()
}

fn joined(lines: &[String], eol: &str) -> String {
    lines.iter().flat_map(|l| [l.as_str(), eol]).collect()
}

proptest! {
    #[test]
    fn render_parse_is_the_identity_and_the_parse_recovers_every_region(d in arb_doc(any_base())) {
        let doc = build(&d);
        let f = parse(&doc.text, None);
        prop_assert_eq!(render_conflicts(&f), doc.text.clone());
        prop_assert_eq!(f.chunk_count(), doc.regions.len());
        for (i, (c, r)) in f.chunks().zip(&doc.regions).enumerate() {
            prop_assert_eq!(c.index, i);
            prop_assert_eq!(&c.ours, &joined(&r.ours, d.eol));
            prop_assert_eq!(&c.theirs, &joined(&r.theirs, d.eol));
            prop_assert_eq!(c.base.clone(), r.base.as_ref().map(|b| joined(b, d.eol)));
            prop_assert_eq!(&c.labels.ours, &r.labels.0);
            prop_assert_eq!(&c.labels.theirs, &r.labels.2);
            let expected_base = if r.base.is_some() { r.labels.1.clone() } else { None };
            prop_assert_eq!(&c.labels.base, &expected_base);
        }
        let non_empty_context = f.segments().iter().all(|s| match s {
            ConflictSegment::Context(c) => !c.text.is_empty(),
            ConflictSegment::Conflict(_) => true,
        });
        prop_assert!(non_empty_context);
    }

    #[test]
    fn resolving_every_chunk_to_ours_theirs_gives_the_ours_theirs_side_file(d in arb_doc(any_base())) {
        let doc = build(&d);
        let f = parse(&doc.text, None);
        prop_assert_eq!(assembled(&Resolve::take_ours(&f, ChunkSelector::All).unwrap()), doc.ours);
        prop_assert_eq!(assembled(&Resolve::take_theirs(&f, ChunkSelector::All).unwrap()), doc.theirs);
    }

    #[test]
    fn resolving_every_diff3_chunk_to_base_gives_the_base_file(d in arb_doc(Just(true).boxed())) {
        let doc = build(&d);
        let f = parse(&doc.text, Some(ConflictStyle::Diff3));
        prop_assert_eq!(assembled(&Resolve::take_base(&f, ChunkSelector::All).unwrap()), doc.base);
    }

    #[test]
    fn per_chunk_resolutions_compose_chunk_by_chunk_equals_all_at_once_in_any_order(
        d in arb_doc(any_base()),
        picks in prop::collection::vec(any::<usize>(), 40),
    ) {
        let f = parse(&build(&d).text, None);
        let mut order: Vec<usize> = (0..f.chunk_count()).collect();
        let mut it = picks.iter();
        for i in (1..order.len()).rev() {
            let j = it.next().copied().unwrap_or(0) % (i + 1);
            order.swap(i, j);
        }
        let mut g = f.clone();
        for i in order {
            g = Resolve::take_theirs(&g, i).unwrap();
        }
        prop_assert_eq!(g, Resolve::take_theirs(&f, ChunkSelector::All).unwrap());
    }

    #[test]
    fn reset_resolve_restores_the_parsed_file_take_both_and_pick_agree_with_the_sides(
        d in arb_doc(any_base()),
        order in select(&[BothOrder::OursFirst, BothOrder::TheirsFirst][..]),
    ) {
        let f = parse(&build(&d).text, None);
        let both = Resolve::take_both(&f, order, ChunkSelector::All).unwrap();
        prop_assert_eq!(&Resolve::reset(&both, ChunkSelector::All).unwrap(), &f);
        for c in both.chunks() {
            let expected = match order {
                BothOrder::OursFirst => format!("{}{}", c.ours, c.theirs),
                BothOrder::TheirsFirst => format!("{}{}", c.theirs, c.ours),
            };
            prop_assert_eq!(c.result.as_deref(), Some(expected.as_str()));
        }
        for c in f.chunks() {
            let lines = if c.ours.is_empty() { 0 } else { c.ours.split('\n').count() - 1 };
            let picks: Vec<LinePick> = (0..lines)
                .map(|line| LinePick { side: ConflictSide::Ours, line })
                .collect();
            let picked = Resolve::pick(&f, c.index, &picks).unwrap();
            prop_assert_eq!(&picked.chunk(c.index).unwrap().result, &Some(c.ours.clone()));
        }
    }

    #[test]
    fn a_generated_document_has_markers_exactly_when_it_has_regions_and_no_stray_close_marker(
        d in arb_doc(any_base()),
    ) {
        let doc = build(&d);
        let stray_close = d.pieces.iter().any(|p| match p {
            Piece::Context(lines) => lines.iter().any(|l| {
                match_marker(l, 0, l.len(), SIZE).is_some_and(|m| m.kind == MarkerKind::Close)
            }),
            Piece::Region(_) => false,
        });
        prop_assert_eq!(has_markers(&doc.text, SIZE), !doc.regions.is_empty() || stray_close);
        let ours = Resolve::take_ours(&parse(&doc.text, None), ChunkSelector::All).unwrap();
        prop_assert!(ours.chunks().all(|c| !has_markers(c.result.as_deref().unwrap_or(""), SIZE)));
    }

    #[test]
    fn never_throws_on_arbitrary_marker_heavy_text_and_every_successful_parse_is_lossless(
        atoms in prop::collection::vec(
            select(&["<<<<<<<", "<<<<<<< a", "|||||||", "||||||| b", "=======", ">>>>>>>", ">>>>>>> c", "x", "", "\r", "<<<<<<<<"][..]),
            0..=30,
        ),
        eols in prop::collection::vec(select(&["\n", "\r\n"][..]), 30),
        trim in any::<bool>(),
        style in select(&[None, Some(ConflictStyle::Merge), Some(ConflictStyle::Diff3), Some(ConflictStyle::Zdiff3)][..]),
    ) {
        let mut t: String = atoms
            .iter()
            .enumerate()
            .flat_map(|(i, a)| [*a, eols.get(i).copied().unwrap_or("\n")])
            .collect();
        if trim {
            if t.ends_with("\r\n") {
                t.truncate(t.len() - 2);
            } else if t.ends_with('\n') {
                t.truncate(t.len() - 1);
            }
        }
        match parse_conflicts(&t, style, ParseConflictsOptions::default()) {
            Ok(f) => {
                prop_assert_eq!(render_conflicts(&f), t);
                prop_assert!(Resolve::take_ours(&f, ChunkSelector::All).is_ok());
            }
            Err(e) => prop_assert_eq!(e.code(), gitaverse_kernel::ErrorCode::ParseError),
        }
    }
}

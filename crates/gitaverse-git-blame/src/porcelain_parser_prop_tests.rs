//! Port of `blame/porcelain-parser.prop.test.ts`: render/parse round trip and chunk invariance.

use std::collections::HashMap;

use gitaverse_domain::{Oid, RepoRelativePath, Signature};
use gitaverse_git_parsers::StreamingParser;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{BlameHunk, BlamePrevious};
use proptest::prelude::*;

use crate::porcelain_parser::BlamePorcelainParser;
use crate::test_util::{one_byte_chunks, render_porcelain, split_at};

fn hex(n: usize) -> impl Strategy<Value = String> {
    proptest::string::string_regex(&format!("[0-9a-f]{{{n}}}")).unwrap()
}

/// Text without LF or NUL (TS `fc.string({ unit: 'grapheme' })` filtered), up to `max`
/// characters.
fn text(max: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..=max).prop_map(|cs| {
        cs.into_iter()
            .filter(|c| *c != '\n' && *c != '\0')
            .collect()
    })
}

/// Header values must survive the line format: no LF, no leading/trailing space ambiguity.
fn header_text() -> impl Strategy<Value = String> {
    text(12).prop_map(|s| s.trim().to_owned())
}

fn person() -> impl Strategy<Value = Signature> {
    (
        header_text().prop_filter("no angle brackets", |s| !s.contains(['<', '>'])),
        proptest::string::string_regex("[a-z0-9.@+-]{0,12}").unwrap(),
        0i64..=4_000_000_000,
        (-14i32..=14, 0i32..=59),
    )
        .prop_map(|(name, email, time, (h, m))| Signature {
            name,
            email,
            time,
            offset_minutes: if h < 0 { h * 60 - m } else { h * 60 + m },
        })
}

fn segment() -> impl Strategy<Value = String> {
    proptest::string::string_regex("[A-Za-z0-9_ .-]{1,8}")
        .unwrap()
        .prop_filter("a plain segment", |s| {
            s != "." && s != ".." && s.as_str() == s.trim()
        })
}

fn path() -> impl Strategy<Value = RepoRelativePath> {
    proptest::collection::vec(segment(), 1..=3)
        .prop_map(|s| RepoRelativePath::parse(&s.join("/")).unwrap())
}

#[derive(Debug, Clone)]
struct Commit {
    oid: Oid,
    author: Signature,
    committer: Signature,
    summary: String,
    boundary: bool,
    previous: Option<BlamePrevious>,
    path: RepoRelativePath,
}

fn commit() -> impl Strategy<Value = Commit> {
    (
        prop_oneof![hex(40), hex(64)],
        person(),
        person(),
        header_text(),
        any::<bool>(),
        proptest::option::of((hex(40), path())),
        path(),
    )
        .prop_map(
            |(oid, author, committer, summary, boundary, previous, path)| Commit {
                oid: Oid::parse(&oid).unwrap(),
                author,
                committer,
                summary,
                boundary,
                previous: previous.map(|(oid, path)| BlamePrevious {
                    oid: Oid::parse(&oid).unwrap(),
                    path,
                }),
                path,
            },
        )
}

fn hunks() -> impl Strategy<Value = Vec<BlameHunk>> {
    (
        proptest::collection::vec(commit(), 1..=4),
        proptest::collection::vec(
            (
                0usize..=3,
                1u32..=5000,
                proptest::collection::vec(text(12), 1..=5),
            ),
            0..=8,
        ),
    )
        .prop_map(|(commits, entries)| {
            let mut fin = 1;
            let list: Vec<BlameHunk> = entries
                .into_iter()
                .map(|(c, orig, lines)| {
                    let c = &commits[c % commits.len()];
                    let count = u32::try_from(lines.len()).unwrap();
                    let h = BlameHunk {
                        oid: c.oid.clone(),
                        final_start: fin,
                        line_count: count,
                        orig_start: orig,
                        path: c.path.clone(),
                        author: c.author.clone(),
                        committer: c.committer.clone(),
                        summary: c.summary.clone(),
                        previous: c.previous.clone(),
                        boundary: c.boundary,
                        lines,
                    };
                    fin += count;
                    h
                })
                .collect();
            // The first rendering of a commit defines its headers; later entries reuse them.
            let mut first: HashMap<Oid, BlameHunk> = HashMap::new();
            list.into_iter()
                .map(|h| match first.get(&h.oid) {
                    None => {
                        first.insert(h.oid.clone(), h.clone());
                        h
                    }
                    Some(f) => BlameHunk {
                        author: f.author.clone(),
                        committer: f.committer.clone(),
                        summary: f.summary.clone(),
                        boundary: f.boundary,
                        previous: f.previous.clone().or(h.previous.clone()),
                        ..h
                    },
                })
                .collect()
        })
}

fn parse_chunks(chunks: &[&[u8]]) -> Vec<BlameHunk> {
    let mut p = BlamePorcelainParser::new();
    let mut out = Vec::new();
    for c in chunks {
        out.extend(p.push(c));
    }
    match p.end() {
        Ok(tail) => out.extend(tail),
        Err(e) => panic!("parse failed: {}", e.message().fallback),
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn parse_of_render_is_the_identity(list in hunks()) {
        let r = BlamePorcelainParser::new().parse_all(render_porcelain(&list).as_bytes());
        prop_assert_eq!(r.unwrap(), list);
    }

    #[test]
    fn is_invariant_under_arbitrary_chunking(
        list in hunks(),
        cuts in proptest::collection::vec(0usize..=2000, 0..=30),
    ) {
        let text = render_porcelain(&list);
        prop_assert_eq!(parse_chunks(&split_at(text.as_bytes(), &cuts)), list);
    }

    #[test]
    fn every_strict_prefix_of_a_valid_output_fails_or_yields_only_whole_hunks(
        list in hunks(),
        pct in 0usize..=100,
    ) {
        let text = render_porcelain(&list);
        let bytes = text.as_bytes();
        let cut = bytes.len() * pct / 100;
        match BlamePorcelainParser::new().parse_all(&bytes[..cut]) {
            // Only a cut at an entry boundary succeeds, and then it is a prefix of the entries.
            Ok(got) => prop_assert_eq!(&got[..], &list[..got.len()]),
            Err(e) => prop_assert_eq!(e.code(), ErrorCode::ParseError),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn is_invariant_under_1_byte_chunks(list in hunks()) {
        let text = render_porcelain(&list);
        prop_assert_eq!(parse_chunks(&one_byte_chunks(text.as_bytes())), list);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn never_panics_on_arbitrary_bytes_and_reports_either_hunks_or_parse_error(
        bytes in proptest::collection::vec(any::<u8>(), 0..=400),
    ) {
        if let Err(e) = BlamePorcelainParser::new().parse_all(&bytes) {
            prop_assert_eq!(e.code(), ErrorCode::ParseError);
        }
    }
}

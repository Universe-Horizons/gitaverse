//! Property tests (P) for the parsers: render/parse round trips, chunk invariance (any chunking,
//! including 1-byte chunks and splits inside multi-byte UTF-8), field-count mismatches that must
//! fail instead of misaligning, C-quoting identities and the streaming UTF-8 decoder. Port of
//! `src/parsers.prop.test.ts`.

use std::fmt::Debug;
use std::fmt::Write as _;

use gitaverse_domain::{
    AheadBehind, CONFLICT_KINDS, ConflictKind, HeadKind, HeadState, Oid, Ref, RefName,
    RefObjectType, RefTrack, RepoRelativePath, Signature, StatusCode, StatusEntry, StatusModes,
    SubmoduleStatus, TagAnnotation, UntrackedMode, UpstreamStatus,
};
use gitaverse_kernel::Result;
use gitaverse_test_support::chunks::{arb_cuts, byte_by_byte, split_at_cuts};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use crate::internal::utf8::is_valid_utf8;
use crate::test_util::{GraphRow, batch_rows, feed_chunks, hex_of};
use crate::{
    CatFileBatchParser, CommitRecordParser, CommitRecordParserOptions, FileHistoryParser,
    ForEachRefAtom, ForEachRefParser, FormatCapabilities, FormatSpec, GitVersion,
    GraphRecordParser, GraphRecordParserOptions, LsFilesParser, LsTreeParser, RefEnrichName,
    StashListParser, StatusV2Options, StatusV2Parser, StreamingParser, UnifiedDiffParser,
    Utf8StreamDecoder, cquote_path, unquote_c_path,
};

// ---------------------------------------------------------------------------------------------
// Strategies

fn hex_oid(len: usize) -> impl Strategy<Value = String> {
    vec(any::<u8>(), len / 2).prop_map(|b| hex_of(&b))
}

/// Path characters including the troublesome ones (space, TAB, LF, quotes, backslash, unicode).
const PATH_CHARS: [char; 16] = [
    'a', 'b', 'Z', '0', '-', '.', ' ', '\t', '\n', '"', '\\', '#', '[', 'é', '日', '😀',
];

fn segment_of(chars: &[char]) -> impl Strategy<Value = String> + use<> {
    vec(select(chars.to_vec()), 1..=6)
        .prop_map(String::from_iter)
        .prop_filter("not . or ..", |s| s != "." && s != "..")
}

fn segment() -> impl Strategy<Value = String> {
    segment_of(&PATH_CHARS)
}

fn rel_path() -> impl Strategy<Value = String> {
    vec(segment(), 1..=3).prop_map(|s| s.join("/"))
}

/// [`rel_path`] without LF, TAB, quote and backslash (the paths a unified diff header carries
/// unquoted). Drawn from the reduced alphabet instead of filtering `rel_path`, which rejected
/// about 88% of the paths and hit proptest's local reject limit at `PROPTEST_CASES=10000`.
fn plain_rel_path() -> impl Strategy<Value = String> {
    let plain: Vec<char> = PATH_CHARS
        .into_iter()
        .filter(|c| !matches!(c, '\n' | '\t' | '"' | '\\'))
        .collect();
    vec(segment_of(&plain), 1..=3).prop_map(|s| s.join("/"))
}

/// Text without NUL (names, subjects, messages).
fn text(max: usize) -> impl Strategy<Value = String> {
    vec(any::<char>(), 0..=max).prop_map(|c| c.into_iter().filter(|&c| c != '\0').collect())
}

/// Text without NUL and without the record separator RS: values of `for-each-ref` records,
/// where a value starting with `RS LF` would be a record terminator by definition.
fn ref_text(max: usize) -> impl Strategy<Value = String> {
    vec(any::<char>(), 0..=max).prop_map(|c| {
        c.into_iter()
            .filter(|&c| c != '\0' && c != '\x1e')
            .collect()
    })
}

fn ref_segment() -> impl Strategy<Value = String> {
    "[a-z0-9][a-z0-9-]{0,7}"
}

fn nat() -> impl Strategy<Value = u32> {
    0..=u32::try_from(i32::MAX).unwrap_or(u32::MAX)
}

fn one_shot<P: StreamingParser>(parser: P, input: &[u8]) -> Result<Vec<P::Record>> {
    feed_chunks(parser, &[input])
}

fn parse_chunked<P: StreamingParser>(
    parser: P,
    input: &[u8],
    cuts: &[usize],
) -> Result<Vec<P::Record>> {
    feed_chunks(parser, &split_at_cuts(input, cuts))
}

fn with_cuts(input: Vec<u8>) -> impl Strategy<Value = (Vec<u8>, Vec<usize>)> {
    let len = input.len();
    (Just(input), arb_cuts(len))
}

fn caps43() -> FormatCapabilities {
    FormatCapabilities {
        version: GitVersion {
            major: 2,
            minor: 43,
            patch: 0,
            raw: "2.43.0".into(),
        },
        ahead_behind_format: true,
    }
}

fn graph_parser(format: gitaverse_domain::ObjectFormat, batch_size: usize) -> GraphRecordParser {
    GraphRecordParser::new(GraphRecordParserOptions {
        batch_size,
        ..GraphRecordParserOptions::new(format)
    })
    .unwrap()
}

// ---------------------------------------------------------------------------------------------
// Graph records

fn graph_row(oid_len: usize) -> impl Strategy<Value = GraphRow> {
    (
        hex_oid(oid_len),
        vec(hex_oid(oid_len), 0..=4),
        0..=4_000_000_000_i64,
        text(12),
        text(12),
        text(20),
    )
        .prop_map(|(oid, parents, time, name, email, subject)| GraphRow {
            is_merge: parents.len() >= 2,
            oid,
            parents,
            time,
            name,
            email,
            subject,
        })
}

fn render_graph(rows: &[GraphRow]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in rows {
        out.push(0x1e);
        for f in [
            r.oid.clone(),
            r.parents.join(" "),
            r.time.to_string(),
            r.name.clone(),
            r.email.clone(),
            r.subject.clone(),
        ] {
            out.extend_from_slice(f.as_bytes());
            out.push(0);
        }
    }
    out
}

proptest! {
    #[test]
    fn graph_parse_render_rows_equals_rows_for_sha1_and_sha256_any_batch_size(
        (len, rows, batch_size) in prop_oneof![Just(40_usize), Just(64_usize)].prop_flat_map(|len| {
            (Just(len), vec(graph_row(len), 0..=12), 1..=5_usize)
        })
    ) {
        let format = if len == 40 {
            gitaverse_domain::ObjectFormat::Sha1
        } else {
            gitaverse_domain::ObjectFormat::Sha256
        };
        let batches = graph_parser(format, batch_size).parse_all(&render_graph(&rows)).unwrap();
        prop_assert_eq!(batch_rows(&batches), rows);
        prop_assert!(batches.iter().all(|b| b.count <= batch_size));
    }

    #[test]
    fn graph_is_chunk_invariant(
        (input, cuts) in vec(graph_row(40), 0..=6).prop_flat_map(|rows| with_cuts(render_graph(&rows)))
    ) {
        let make = || graph_parser(gitaverse_domain::ObjectFormat::Sha1, 2);
        prop_assert_eq!(
            batch_rows(&parse_chunked(make(), &input, &cuts).unwrap()),
            batch_rows(&one_shot(make(), &input).unwrap())
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Field count mismatches

fn graph_fields() -> impl Strategy<Value = Vec<String>> {
    graph_row(40).prop_map(|r| {
        vec![
            r.oid,
            r.parents.join(" "),
            r.time.to_string(),
            r.name,
            r.email,
            r.subject,
        ]
    })
}

fn commit_fields(signatures: bool) -> impl Strategy<Value = Vec<String>> {
    (
        hex_oid(40),
        hex_oid(40),
        vec(hex_oid(40), 0..=3),
        text(12),
        text(12),
        nat(),
        text(15),
        text(30),
    )
        .prop_map(move |(h, t, p, n, e, time, s, b)| {
            let mut f = vec![
                h,
                t,
                p.join(" "),
                n.clone(),
                e.clone(),
                time.to_string(),
                "2024-01-01T00:00:00+02:00".to_owned(),
                n,
                e,
                time.to_string(),
                "2024-01-01T00:00:00-03:30".to_owned(),
                s,
                b,
            ];
            if signatures {
                f.extend(["G", "Signer <s@x>", "KEYID"].map(str::to_owned));
            }
            f
        })
}

fn stash_fields() -> impl Strategy<Value = Vec<String>> {
    (
        0..=99_u32,
        hex_oid(40),
        vec(hex_oid(40), 2..=3),
        nat(),
        text(12),
    )
        .prop_map(|(i, h, p, t, m)| {
            vec![format!("stash@{{{i}}}"), h, p.join(" "), t.to_string(), m]
        })
}

/// Sentinel-framed `-z` records: `RS field NUL ... field NUL` each.
fn render_log(records: &[Vec<String>]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in records {
        out.push(0x1e);
        for f in r {
            out.extend_from_slice(f.as_bytes());
            out.push(0);
        }
    }
    out
}

/// `records` with one field removed from, or `extra` inserted into, the record `which` at `at`.
fn mutate_fields(
    records: &[Vec<String>],
    which: usize,
    at: usize,
    remove: bool,
) -> Vec<Vec<String>> {
    let mut out = records.to_vec();
    let n = out.len();
    let target = &mut out[which % n];
    if remove {
        let len = target.len();
        target.remove(at % len);
    } else {
        let len = target.len();
        target.insert(at % (len + 1), "extra".to_owned());
    }
    out
}

fn check_mismatch<P: StreamingParser>(
    make: impl Fn() -> P,
    records: &[Vec<String>],
    which: usize,
    at: usize,
    remove: bool,
) -> std::result::Result<(), TestCaseError>
where
    P::Record: Debug,
{
    prop_assert_eq!(
        one_shot(make(), &render_log(records)).unwrap().len(),
        records.len()
    );
    let mutated = render_log(&mutate_fields(records, which, at, remove));
    prop_assert!(one_shot(make(), &mutated).is_err());
    Ok(())
}

proptest! {
    #[test]
    fn graph_valid_records_parse_removing_or_adding_one_field_anywhere_fails(
        records in vec(graph_fields(), 1..=4), which in any::<usize>(), at in any::<usize>(), remove in any::<bool>()
    ) {
        // One batch per record so the output length equals the record count.
        check_mismatch(|| graph_parser(gitaverse_domain::ObjectFormat::Sha1, 1), &records, which, at, remove)?;
    }

    #[test]
    fn commit_valid_records_parse_removing_or_adding_one_field_anywhere_fails(
        records in vec(commit_fields(false), 1..=4), which in any::<usize>(), at in any::<usize>(), remove in any::<bool>()
    ) {
        check_mismatch(
            || CommitRecordParser::new(CommitRecordParserOptions { signatures: false }),
            &records, which, at, remove,
        )?;
    }

    #[test]
    fn commit_signatures_valid_records_parse_removing_or_adding_one_field_anywhere_fails(
        records in vec(commit_fields(true), 1..=4), which in any::<usize>(), at in any::<usize>(), remove in any::<bool>()
    ) {
        check_mismatch(
            || CommitRecordParser::new(CommitRecordParserOptions { signatures: true }),
            &records, which, at, remove,
        )?;
    }

    #[test]
    fn stash_valid_records_parse_removing_or_adding_one_field_anywhere_fails(
        records in vec(stash_fields(), 1..=4), which in any::<usize>(), at in any::<usize>(), remove in any::<bool>()
    ) {
        check_mismatch(StashListParser::new, &records, which, at, remove)?;
    }

    #[test]
    fn for_each_ref_valid_records_parse_a_record_with_one_field_more_or_less_fails(
        refs in vec((ref_segment(), hex_oid(40)), 1..=4),
        which in any::<usize>(), at in any::<usize>(), remove in any::<bool>()
    ) {
        let atoms = FormatSpec::for_each_ref(&caps43(), &[]).atoms;
        let render = |records: &[Vec<String>]| {
            let mut out = Vec::new();
            for v in records {
                for x in v {
                    out.extend_from_slice(x.as_bytes());
                    out.push(0);
                }
                out.extend_from_slice(b"\x1e\n");
            }
            out
        };
        let records: Vec<Vec<String>> = refs
            .iter()
            .map(|(n, oid)| {
                atoms
                    .iter()
                    .map(|a| match a {
                        ForEachRefAtom::RefName => format!("refs/heads/{n}"),
                        ForEachRefAtom::ObjectName => oid.clone(),
                        ForEachRefAtom::ObjectType => "commit".to_owned(),
                        ForEachRefAtom::Head => " ".to_owned(),
                        _ => String::new(),
                    })
                    .collect()
            })
            .collect();
        let make = || ForEachRefParser::new(&atoms).unwrap();
        prop_assert_eq!(one_shot(make(), &render(&records)).unwrap().len(), records.len());
        prop_assert!(one_shot(make(), &render(&mutate_fields(&records, which, at, remove))).is_err());
    }
}

// ---------------------------------------------------------------------------------------------
// Status porcelain v2

const MODES: [&str; 5] = ["000000", "100644", "100755", "120000", "160000"];
const ORDINARY: [char; 7] = ['.', 'M', 'T', 'A', 'D', 'R', 'C'];

fn mode() -> impl Strategy<Value = String> {
    select(MODES.to_vec()).prop_map(str::to_owned)
}

fn code(c: char) -> StatusCode {
    StatusCode::from_char(c).unwrap()
}

fn submodule_field() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("N...".to_owned()),
        (any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(c, m, u)| format!(
            "S{}{}{}",
            if c { 'C' } else { '.' },
            if m { 'M' } else { '.' },
            if u { 'U' } else { '.' }
        )),
    ]
}

fn sub_of(field: &str) -> Option<SubmoduleStatus> {
    let c: Vec<char> = field.chars().collect();
    if field == "N..." {
        return None;
    }
    Some(SubmoduleStatus {
        commit_changed: c[1] == 'C',
        tracked_changes: c[2] == 'M',
        untracked_changes: c[3] == 'U',
    })
}

fn conflict_xy(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothDeleted => "DD",
        ConflictKind::AddedByUs => "AU",
        ConflictKind::DeletedByThem => "UD",
        ConflictKind::AddedByThem => "UA",
        ConflictKind::DeletedByUs => "DU",
        ConflictKind::BothAdded => "AA",
        ConflictKind::BothModified => "UU",
    }
}

fn rel(p: &str) -> RepoRelativePath {
    RepoRelativePath::parse(p).unwrap()
}

fn modes(h: &str, i: &str, w: &str) -> StatusModes {
    StatusModes {
        head: h.into(),
        index: i.into(),
        worktree: w.into(),
    }
}

#[derive(Debug, Clone)]
struct RenderedEntry {
    tokens: Vec<String>,
    entry: StatusEntry,
}

fn status_entry() -> impl Strategy<Value = RenderedEntry> {
    let ordinary = (
        select(ORDINARY.to_vec()),
        select(ORDINARY.to_vec()),
        submodule_field(),
        (mode(), mode(), mode()),
        (hex_oid(40), hex_oid(40)),
        rel_path(),
    )
        .prop_map(|(x, y, sub, m, h, path)| RenderedEntry {
            tokens: vec![format!(
                "1 {x}{y} {sub} {} {} {} {} {} {path}",
                m.0, m.1, m.2, h.0, h.1
            )],
            entry: StatusEntry {
                path: rel(&path),
                orig_path: None,
                index: code(x),
                worktree: code(y),
                submodule: sub_of(&sub),
                modes: modes(&m.0, &m.1, &m.2),
                conflict: None,
                path_lossy: false,
            },
        });
    let renamed = (
        select(vec!['R', 'C']),
        select(ORDINARY.to_vec()),
        0..=100_u32,
        hex_oid(40),
        rel_path(),
        rel_path(),
    )
        .prop_map(|(x, y, score, h, path, orig)| RenderedEntry {
            tokens: vec![
                format!("2 {x}{y} N... 100644 100644 100644 {h} {h} {x}{score} {path}"),
                orig.clone(),
            ],
            entry: StatusEntry {
                path: rel(&path),
                orig_path: Some(rel(&orig)),
                index: code(x),
                worktree: code(y),
                submodule: None,
                modes: modes("100644", "100644", "100644"),
                conflict: None,
                path_lossy: false,
            },
        });
    let unmerged = (
        select(CONFLICT_KINDS.to_vec()),
        (mode(), mode(), mode(), mode()),
        (hex_oid(40), hex_oid(40), hex_oid(40)),
        rel_path(),
    )
        .prop_map(|(kind, m, h, path)| {
            let xy = conflict_xy(kind);
            let mut c = xy.chars();
            RenderedEntry {
                tokens: vec![format!(
                    "u {xy} N... {} {} {} {} {} {} {} {path}",
                    m.0, m.1, m.2, m.3, h.0, h.1, h.2
                )],
                entry: StatusEntry {
                    path: rel(&path),
                    orig_path: None,
                    index: code(c.next().unwrap()),
                    worktree: code(c.next().unwrap()),
                    submodule: None,
                    modes: modes(&m.1, &m.2, &m.3),
                    conflict: Some(kind),
                    path_lossy: false,
                },
            }
        });
    let untracked = (select(vec!['?', '!']), rel_path()).prop_map(|(c, path)| RenderedEntry {
        tokens: vec![format!("{c} {path}")],
        entry: StatusEntry {
            path: rel(&path),
            orig_path: None,
            index: code(c),
            worktree: code(c),
            submodule: None,
            modes: modes("000000", "000000", "000000"),
            conflict: None,
            path_lossy: false,
        },
    });
    prop_oneof![ordinary, renamed, unmerged, untracked]
}

#[derive(Debug, Clone)]
enum GenHead {
    Branch(String, String),
    Detached(String),
    Unborn(String),
}

fn gen_head() -> impl Strategy<Value = GenHead> {
    prop_oneof![
        (ref_segment(), hex_oid(40)).prop_map(|(n, o)| GenHead::Branch(n, o)),
        hex_oid(40).prop_map(GenHead::Detached),
        ref_segment().prop_map(GenHead::Unborn),
    ]
}

fn rn(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

proptest! {
    #[test]
    fn status_parse_render_status_equals_status(
        head in gen_head(),
        upstream in proptest::option::of((ref_segment(), nat(), nat())),
        stash in proptest::option::of(nat()),
        entries in vec(status_entry(), 0..=8),
    ) {
        let mut headers = match &head {
            GenHead::Branch(name, o) => vec![format!("# branch.oid {o}"), format!("# branch.head {name}")],
            GenHead::Detached(o) => vec![format!("# branch.oid {o}"), "# branch.head (detached)".to_owned()],
            GenHead::Unborn(name) => vec!["# branch.oid (initial)".to_owned(), format!("# branch.head {name}")],
        };
        if let Some((name, ahead, behind)) = &upstream {
            headers.push(format!("# branch.upstream origin/{name}"));
            headers.push(format!("# branch.ab +{ahead} -{behind}"));
        }
        if let Some(s) = stash {
            headers.push(format!("# stash {s}"));
        }
        let mut input = Vec::new();
        for t in headers.iter().chain(entries.iter().flat_map(|e| e.tokens.iter())) {
            input.extend_from_slice(t.as_bytes());
            input.push(0);
        }
        let opts = StatusV2Options {
            remotes: Some(vec!["origin".to_owned()]),
            ..StatusV2Options::new(UntrackedMode::All)
        };
        let r = StatusV2Parser::new().parse_all(&input, &opts).unwrap();
        let expected: Vec<StatusEntry> = entries.iter().map(|e| e.entry.clone()).collect();
        prop_assert_eq!(r.entries, expected);
        let expected_head = match &head {
            GenHead::Branch(name, o) => HeadState {
                kind: HeadKind::Branch,
                ref_name: Some(rn(&format!("refs/heads/{name}"))),
                oid: Some(oid(o)),
            },
            GenHead::Detached(o) => HeadState { kind: HeadKind::Detached, ref_name: None, oid: Some(oid(o)) },
            GenHead::Unborn(name) => HeadState {
                kind: HeadKind::Unborn,
                ref_name: Some(rn(&format!("refs/heads/{name}"))),
                oid: None,
            },
        };
        prop_assert_eq!(r.head, expected_head);
        prop_assert_eq!(
            r.upstream,
            upstream.map(|(name, ahead, behind)| UpstreamStatus {
                ref_name: rn(&format!("refs/remotes/origin/{name}")),
                ahead,
                behind,
            })
        );
        prop_assert_eq!(r.stash_count, stash);
    }
}

// ---------------------------------------------------------------------------------------------
// for-each-ref

#[derive(Debug, Clone)]
struct RefCase {
    values: Vec<(ForEachRefAtom, String)>,
    expected: Ref,
}

fn raw_date(time: i64, offset: i32) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.abs();
    format!("{time} {sign}{:02}{:02}", abs / 60, abs % 60)
}

fn signature() -> impl Strategy<Value = Signature> {
    (
        ref_text(8),
        "[a-z]{1,5}@[a-z]{1,5}",
        0..=4_000_000_000_i64,
        -720..=840_i32,
    )
        .prop_map(|(name, email, time, offset_minutes)| Signature {
            name,
            email,
            time,
            offset_minutes,
        })
}

#[derive(Debug, Clone)]
struct GenRef {
    kind: &'static str,
    name: String,
    oid: String,
    peeled: String,
    annotated: bool,
    is_head: bool,
    upstream: Option<(String, u32, u32, bool)>,
    worktree: Option<String>,
    tagger: Option<Signature>,
    subject: String,
    body: String,
    ahead_behind: (u32, u32),
}

fn gen_ref() -> impl Strategy<Value = GenRef> {
    (
        (
            select(vec!["heads", "remotes/origin", "tags"]),
            ref_segment(),
            hex_oid(40),
            hex_oid(40),
            any::<bool>(),
            any::<bool>(),
        ),
        (
            proptest::option::of((ref_segment(), 0..=50_u32, 0..=50_u32, any::<bool>())),
            proptest::option::of(vec(segment(), 1..=3).prop_map(|s| format!("/{}", s.join("/")))),
            proptest::option::of(signature()),
            ref_text(10).prop_map(|s| s.replace('\n', " ")),
            ref_text(20).prop_map(|s| s.trim_end_matches('\n').to_owned()),
            (0..=99_u32, 0..=99_u32),
        ),
    )
        .prop_map(
            |(
                (kind, name, oid, peeled, annotated, is_head),
                (upstream, worktree, tagger, subject, body, ahead_behind),
            )| GenRef {
                kind,
                name,
                oid,
                peeled,
                annotated,
                is_head,
                upstream,
                worktree,
                tagger,
                subject,
                body,
                ahead_behind,
            },
        )
}

fn ref_case() -> impl Strategy<Value = RefCase> {
    gen_ref().prop_map(|g| {
        use ForEachRefAtom as A;
        let tag = g.kind == "tags" && g.annotated;
        let refname = format!("refs/{}/{}", g.kind, g.name);
        let mut values = vec![
            (A::RefName, refname.clone()),
            (A::ObjectName, g.oid.clone()),
            (A::ObjectType, if tag { "tag" } else { "commit" }.to_owned()),
            (
                A::PeeledObjectName,
                if tag { g.peeled.clone() } else { String::new() },
            ),
            (A::Head, if g.is_head { "*" } else { " " }.to_owned()),
            (A::ContentsSubject, g.subject.clone()),
            (
                A::ContentsBody,
                if g.body.is_empty() {
                    String::new()
                } else {
                    format!("{}\n", g.body)
                },
            ),
            (
                A::AheadBehindHead,
                format!("{} {}", g.ahead_behind.0, g.ahead_behind.1),
            ),
        ];
        let mut r = Ref {
            name: rn(&refname),
            oid: oid(&g.oid),
            object_type: if tag {
                RefObjectType::Tag
            } else {
                RefObjectType::Commit
            },
            peeled: tag.then(|| oid(&g.peeled)),
            is_head: g.is_head,
            upstream: None,
            upstream_remote: None,
            track: None,
            worktree_path: None,
            annotation: None,
            ahead_behind_head: None,
        };
        if let (Some((name, ahead, behind, gone)), "heads") = (&g.upstream, g.kind) {
            let track = if *gone {
                "gone".to_owned()
            } else {
                [
                    (*ahead > 0).then(|| format!("ahead {ahead}")),
                    (*behind > 0).then(|| format!("behind {behind}")),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ")
            };
            let upstream = format!("refs/remotes/origin/{name}");
            values.push((A::Upstream, upstream.clone()));
            values.push((A::UpstreamRemoteName, "origin".to_owned()));
            values.push((A::UpstreamTrack, track));
            r.upstream = Some(rn(&upstream));
            r.upstream_remote = Some("origin".to_owned());
            r.track = Some(if *gone {
                RefTrack {
                    ahead: 0,
                    behind: 0,
                    gone: Some(true),
                }
            } else {
                RefTrack {
                    ahead: *ahead,
                    behind: *behind,
                    gone: None,
                }
            });
        }
        if let Some(w) = &g.worktree {
            values.push((A::WorktreePath, w.clone()));
            r.worktree_path = Some(w.clone());
        }
        if tag {
            if let Some(t) = &g.tagger {
                values.push((A::TaggerName, t.name.clone()));
                values.push((A::TaggerEmail, format!("<{}>", t.email)));
                values.push((A::TaggerDateRaw, raw_date(t.time, t.offset_minutes)));
            }
            r.annotation = Some(TagAnnotation {
                tagger: g.tagger.clone(),
                subject: g.subject.clone(),
                body: g.body.clone(),
                signature: None,
            });
        }
        r.ahead_behind_head = Some(AheadBehind {
            ahead: g.ahead_behind.0,
            behind: g.ahead_behind.1,
        });
        RefCase {
            values,
            expected: r,
        }
    })
}

fn enriched_atoms() -> Vec<ForEachRefAtom> {
    FormatSpec::for_each_ref(
        &caps43(),
        &[RefEnrichName::Annotation, RefEnrichName::AheadBehindHead],
    )
    .atoms
}

fn render_refs(cases: &[RefCase], atoms: &[ForEachRefAtom]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in cases {
        for a in atoms {
            let v = c
                .values
                .iter()
                .find(|(k, _)| k == a)
                .map_or("", |(_, v)| v.as_str());
            out.extend_from_slice(v.as_bytes());
            out.push(0);
        }
        out.extend_from_slice(b"\x1e\n");
    }
    out
}

proptest! {
    #[test]
    fn for_each_ref_parse_render_refs_equals_refs(cases in vec(ref_case(), 0..=6)) {
        let atoms = enriched_atoms();
        let parsed = ForEachRefParser::new(&atoms).unwrap().parse_all(&render_refs(&cases, &atoms)).unwrap();
        let expected: Vec<Ref> = cases.into_iter().map(|c| c.expected).collect();
        prop_assert_eq!(parsed, expected);
    }

    #[test]
    fn for_each_ref_is_chunk_invariant(
        (input, cuts) in vec(ref_case(), 0..=4).prop_flat_map(|cases| with_cuts(render_refs(&cases, &enriched_atoms())))
    ) {
        let atoms = enriched_atoms();
        let make = || ForEachRefParser::new(&atoms).unwrap();
        prop_assert_eq!(parse_chunked(make(), &input, &cuts), one_shot(make(), &input));
    }
}

// ---------------------------------------------------------------------------------------------
// Chunk invariance of the other streaming parsers

fn commit_record() -> impl Strategy<Value = Vec<u8>> {
    commit_fields(false).prop_map(|f| render_log(&[f]))
}

fn stash_record() -> impl Strategy<Value = Vec<u8>> {
    stash_fields().prop_map(|f| render_log(&[f]))
}

fn history_record() -> impl Strategy<Value = Vec<u8>> {
    (
        hex_oid(40),
        text(12),
        vec(
            (
                select(vec!["A", "M", "D", "T", "R090", "C100"]),
                rel_path(),
                rel_path(),
            ),
            0..=3,
        ),
    )
        .prop_map(|(h, s, changes)| {
            let mut out = vec![0x1e];
            for x in [h.as_str(), "", "N", "n@x", "1", "2024-01-01T00:00:00Z", &s] {
                out.extend_from_slice(x.as_bytes());
                out.push(0);
            }
            out.push(b'\n');
            for (st, a, b) in changes {
                let parts: Vec<&str> = if st.len() > 1 {
                    vec![st, &a, &b]
                } else {
                    vec![st, &a]
                };
                for p in parts {
                    out.extend_from_slice(p.as_bytes());
                    out.push(0);
                }
            }
            out
        })
}

fn ls_tree_record() -> impl Strategy<Value = Vec<u8>> {
    (
        select(vec!["100644 blob", "040000 tree", "160000 commit"]),
        hex_oid(40),
        rel_path(),
    )
        .prop_map(|(mt, oid, p)| format!("{mt} {oid}\t{p}\0").into_bytes())
}

fn ls_files_record() -> impl Strategy<Value = Vec<u8>> {
    rel_path().prop_map(|p| format!("{p}\0").into_bytes())
}

fn cat_file_record() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        (hex_oid(40), vec(any::<u8>(), 0..=30)).prop_map(|(oid, content)| {
            let mut out = format!("{oid} blob {}\n", content.len()).into_bytes();
            out.extend_from_slice(&content);
            out.push(b'\n');
            out
        }),
        "[a-z:]{1,8}".prop_map(|n| format!("{n} missing\n").into_bytes()),
    ]
}

fn diff_file() -> impl Strategy<Value = Vec<u8>> {
    (
        plain_rel_path(),
        vec(
            (
                select(vec![' ', '+', '-']),
                text(10).prop_map(|s| s.replace('\n', "")),
                any::<bool>(),
            ),
            1..=8,
        ),
    )
        .prop_map(|(path, lines)| {
            let old_lines = lines.iter().filter(|(k, _, _)| *k != '+').count();
            let new_lines = lines.iter().filter(|(k, _, _)| *k != '-').count();
            let mut out = format!(
                "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{old_lines} +1,{new_lines} @@\n"
            );
            for (k, t, crlf) in lines {
                out.push(k);
                out.push_str(&t);
                if crlf {
                    out.push('\r');
                }
                out.push('\n');
            }
            out.into_bytes()
        })
}

fn concat(records: &[Vec<u8>]) -> Vec<u8> {
    records.concat()
}

/// `name: any chunking == one chunk (and the generated input parses)` and `name: 1-byte chunks
/// == one chunk` for one streaming parser.
macro_rules! chunk_invariance {
    ($any:ident, $one_byte:ident, $record:expr, $make:expr) => {
        proptest! {
            #[test]
            fn $any(
                (input, cuts) in vec($record, 0..=5).prop_flat_map(|r| with_cuts(concat(&r)))
            ) {
                let whole = one_shot($make, &input);
                prop_assert!(whole.is_ok(), "{whole:?}");
                prop_assert_eq!(parse_chunked($make, &input, &cuts), whole);
            }

            #[test]
            fn $one_byte(records in vec($record, 0..=3)) {
                let input = concat(&records);
                prop_assert_eq!(feed_chunks($make, &byte_by_byte(&input)), one_shot($make, &input));
            }
        }
    };
}

chunk_invariance!(
    commit_record_parser_any_chunking_equals_one_chunk,
    commit_record_parser_1_byte_chunks_equal_one_chunk,
    commit_record(),
    CommitRecordParser::new(CommitRecordParserOptions::default())
);
chunk_invariance!(
    stash_list_parser_any_chunking_equals_one_chunk,
    stash_list_parser_1_byte_chunks_equal_one_chunk,
    stash_record(),
    StashListParser::new()
);
chunk_invariance!(
    file_history_parser_any_chunking_equals_one_chunk,
    file_history_parser_1_byte_chunks_equal_one_chunk,
    history_record(),
    FileHistoryParser::new()
);
chunk_invariance!(
    ls_tree_parser_any_chunking_equals_one_chunk,
    ls_tree_parser_1_byte_chunks_equal_one_chunk,
    ls_tree_record(),
    LsTreeParser::new()
);
chunk_invariance!(
    ls_files_parser_any_chunking_equals_one_chunk,
    ls_files_parser_1_byte_chunks_equal_one_chunk,
    ls_files_record(),
    LsFilesParser::default()
);
chunk_invariance!(
    cat_file_batch_parser_any_chunking_equals_one_chunk,
    cat_file_batch_parser_1_byte_chunks_equal_one_chunk,
    cat_file_record(),
    CatFileBatchParser::default()
);
chunk_invariance!(
    unified_diff_parser_any_chunking_equals_one_chunk,
    unified_diff_parser_1_byte_chunks_equal_one_chunk,
    diff_file(),
    UnifiedDiffParser::default()
);

proptest! {
    #[test]
    fn unified_diff_parser_lines_round_trip_cr_kept_marker_stripped(files in vec(diff_file(), 1..=3)) {
        let n = files.len();
        let parsed = one_shot(UnifiedDiffParser::default(), &concat(&files)).unwrap();
        prop_assert_eq!(parsed.len(), n);
        for f in parsed {
            let h = &f.hunks[0];
            let old = h.lines.iter().filter(|l| l.kind != gitaverse_domain::DiffLineKind::Add).count();
            let new = h.lines.iter().filter(|l| l.kind != gitaverse_domain::DiffLineKind::Del).count();
            prop_assert_eq!(u32::try_from(old).unwrap(), h.header.old_lines);
            prop_assert_eq!(u32::try_from(new).unwrap(), h.header.new_lines);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// C-quoting and UTF-8 decoding

/// git's `quote_c_style` with `core.quotepath=true`: every byte >= 0x80 as an octal escape.
fn quote_bytes_like_git(b: &[u8]) -> Vec<u8> {
    let mut out = String::from("\"");
    for &c in b {
        let letter = match c {
            7 => Some('a'),
            8 => Some('b'),
            9 => Some('t'),
            10 => Some('n'),
            11 => Some('v'),
            12 => Some('f'),
            13 => Some('r'),
            34 => Some('"'),
            92 => Some('\\'),
            _ => None,
        };
        if let Some(l) = letter {
            out.push('\\');
            out.push(l);
        } else if !(0x20..0x7f).contains(&c) {
            let _ = write!(out, "\\{c:03o}");
        } else {
            out.push(char::from(c));
        }
    }
    out.push('"');
    out.into_bytes()
}

fn is_control(c: char) -> bool {
    c <= '\x1f' || c == '\x7f'
}

proptest! {
    #[test]
    fn unquote_c_path_of_cquote_path_is_the_identity(p in vec(any::<char>(), 0..=40).prop_map(String::from_iter)) {
        let r = unquote_c_path(cquote_path(&p).as_bytes());
        prop_assert_eq!(r.path, p);
        prop_assert!(!r.lossy);
    }

    #[test]
    fn unquote_c_path_recovers_arbitrary_bytes_from_git_style_quoting_lossy_iff_not_utf_8(
        b in vec(1..=255_u8, 0..=40)
    ) {
        let r = unquote_c_path(&quote_bytes_like_git(&b));
        prop_assert_eq!(r.path, String::from_utf8_lossy(&b).into_owned());
        prop_assert_eq!(r.lossy, !is_valid_utf8(&b));
    }

    #[test]
    fn cquote_path_output_never_contains_raw_control_characters_and_is_quoted_iff_needed(
        p in vec(any::<char>(), 0..=30).prop_map(String::from_iter)
    ) {
        let q = cquote_path(&p);
        prop_assert!(!q.chars().any(is_control));
        prop_assert_eq!(
            q.starts_with('"'),
            p.chars().any(|c| is_control(c) || c == '"' || c == '\\')
        );
    }

    #[test]
    fn utf8_stream_decoder_equals_a_one_shot_decode_for_any_bytes_and_any_chunking(
        (b, cuts) in prop_oneof![
            vec(any::<u8>(), 0..=60),
            vec(any::<char>(), 0..=30).prop_map(|c| String::from_iter(c).into_bytes()),
        ].prop_flat_map(with_cuts)
    ) {
        let mut d = Utf8StreamDecoder::new();
        let chunks = split_at_cuts(&b, &cuts);
        let last = chunks.len() - 1;
        let mut s = String::new();
        for (i, c) in chunks.iter().enumerate() {
            s.push_str(&d.decode(c, i == last));
        }
        prop_assert_eq!(s, String::from_utf8_lossy(&b).into_owned());
    }
}

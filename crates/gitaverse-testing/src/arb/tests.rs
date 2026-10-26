//! Port of `arb/arb.prop.test.ts`: every generated value is valid and its expectation matches
//! its bytes. The status and for-each-ref outputs are checked with small reference decoders
//! written here from git's documentation.

use std::collections::BTreeSet;
use std::sync::Mutex;

use gitaverse_domain::{
    ConflictKind, HeadKind, HeadState, ObjectFormat, Oid, Ref, RefName, RefObjectType, RefTrack,
    RepoRelativePath, StatusCode, StatusEntry, StatusModes, SubmoduleStatus, UpstreamStatus,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use super::*;
use crate::read_model::{CommitIndex, WalkOrder};

// --- reference decoders -------------------------------------------------------------------------

/// Inverse of git's `quote_c_style`: the raw bytes of a possibly quoted path.
fn cunquote(text: &str) -> Vec<u8> {
    let Some(body) = text.strip_prefix('"') else {
        return text.as_bytes().to_vec();
    };
    let body = body.strip_suffix('"').expect("a closing quote");
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let next = bytes[i + 1];
        let simple: Option<u8> = match next {
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b't' => Some(0x09),
            b'n' => Some(0x0a),
            b'v' => Some(0x0b),
            b'f' => Some(0x0c),
            b'r' => Some(0x0d),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(b) = simple {
            out.push(b);
            i += 2;
        } else {
            let digits = std::str::from_utf8(&bytes[i + 1..i + 4]).expect("octal digits");
            assert!(digits.chars().all(|c| ('0'..='7').contains(&c)), "{digits}");
            out.push(u8::from_str_radix(digits, 8).expect("an octal byte"));
            i += 4;
        }
    }
    out
}

fn split_bytes(bytes: &[u8], sep: u8) -> Vec<&[u8]> {
    bytes.split(|b| *b == sep).collect()
}

/// Splits `rec` after the `n`-th space: the first `n` fields and the remainder.
fn fields_then_rest(rec: &[u8], n: usize) -> (Vec<String>, &[u8]) {
    let mut fields = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < rec.len() && fields.len() < n {
        if rec[i] == b' ' {
            fields.push(String::from_utf8_lossy(&rec[start..i]).into_owned());
            start = i + 1;
        }
        i += 1;
    }
    (fields, &rec[start..])
}

fn conflict_by_xy(xy: &str) -> Option<ConflictKind> {
    Some(match xy {
        "DD" => ConflictKind::BothDeleted,
        "AU" => ConflictKind::AddedByUs,
        "UD" => ConflictKind::DeletedByThem,
        "UA" => ConflictKind::AddedByThem,
        "DU" => ConflictKind::DeletedByUs,
        "AA" => ConflictKind::BothAdded,
        "UU" => ConflictKind::BothModified,
        _ => return None,
    })
}

struct Decoded {
    path: String,
    lossy: bool,
}

fn path_of(raw: &[u8], nul: bool) -> Decoded {
    let bytes = if nul {
        raw.to_vec()
    } else {
        cunquote(std::str::from_utf8(raw).expect("quoted paths are ASCII or UTF-8"))
    };
    match String::from_utf8(bytes.clone()) {
        Ok(path) => Decoded { path, lossy: false },
        Err(_) => Decoded {
            path: String::from_utf8_lossy(&bytes).into_owned(),
            lossy: true,
        },
    }
}

fn status_entry(fields: &[String], p: &Decoded, modes: StatusModes) -> StatusEntry {
    let xy: Vec<char> = fields[1].chars().collect();
    let sub = fields.get(2).cloned().unwrap_or_else(|| "N...".to_owned());
    let s: Vec<char> = sub.chars().collect();
    StatusEntry {
        path: RepoRelativePath::parse(&p.path).expect("a decoded path"),
        orig_path: None,
        index: StatusCode::from_char(xy[0]).expect("a status letter"),
        worktree: StatusCode::from_char(xy[1]).expect("a status letter"),
        submodule: sub.starts_with('S').then(|| SubmoduleStatus {
            commit_changed: s[1] == 'C',
            tracked_changes: s[2] == 'M',
            untracked_changes: s[3] == 'U',
        }),
        modes,
        conflict: None,
        path_lossy: p.lossy,
    }
}

fn modes(head: &str, index: &str, worktree: &str) -> StatusModes {
    StatusModes {
        head: head.to_owned(),
        index: index.to_owned(),
        worktree: worktree.to_owned(),
    }
}

/// A reference reading of `git status --porcelain=v2 --branch --show-stash [-z]`.
fn decode_status_v2(bytes: &[u8], nul: bool) -> StatusV2Expectation {
    let mut records = split_bytes(bytes, if nul { 0 } else { b'\n' });
    assert_eq!(records.pop().map(<[u8]>::len), Some(0));
    let (mut oid, mut branch, mut upstream, mut ab, mut stash) = (None, None, None, None, None);
    let mut entries = Vec::new();
    let mut i = 0;
    while i < records.len() {
        let rec = records[i];
        i += 1;
        match rec.first().copied() {
            Some(b'#') => {
                let line = String::from_utf8_lossy(rec).into_owned();
                let rest = line.strip_prefix("# ").expect("a header");
                let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match key {
                    "branch.oid" => oid = Some(value.to_owned()),
                    "branch.head" => branch = Some(value.to_owned()),
                    "branch.upstream" => upstream = Some(value.to_owned()),
                    "branch.ab" => {
                        let (a, b) = value.split_once(' ').expect("+a -b");
                        ab = Some((
                            a.trim_start_matches('+').parse::<u32>().expect("ahead"),
                            b.trim_start_matches('-').parse::<u32>().expect("behind"),
                        ));
                    }
                    "stash" => stash = Some(value.parse::<u32>().expect("a count")),
                    _ => {}
                }
            }
            Some(b'1') => {
                let (f, rest) = fields_then_rest(rec, 8);
                let p = path_of(rest, nul);
                entries.push(status_entry(&f, &p, modes(&f[3], &f[4], &f[5])));
            }
            Some(b'2') => {
                let (f, rest) = fields_then_rest(rec, 9);
                let (path_raw, orig_raw): (Vec<u8>, Vec<u8>) = if nul {
                    let orig = records[i].to_vec();
                    i += 1;
                    (rest.to_vec(), orig)
                } else {
                    let parts = split_bytes(rest, b'\t');
                    assert_eq!(parts.len(), 2);
                    (parts[0].to_vec(), parts[1].to_vec())
                };
                let p = path_of(&path_raw, nul);
                let orig = path_of(&orig_raw, nul);
                let mut e = status_entry(&f, &p, modes(&f[3], &f[4], &f[5]));
                assert!(f[8].starts_with(['R', 'C']) && f[8][1..].parse::<u32>().is_ok());
                e.orig_path = Some(RepoRelativePath::parse(&orig.path).expect("a decoded path"));
                e.path_lossy = p.lossy || orig.lossy;
                entries.push(e);
            }
            Some(b'u') => {
                let (f, rest) = fields_then_rest(rec, 10);
                let p = path_of(rest, nul);
                let mut e = status_entry(&f, &p, modes(&f[3], &f[4], &f[6]));
                e.conflict = Some(conflict_by_xy(&f[1]).expect("a conflict code"));
                entries.push(e);
            }
            Some(k @ (b'?' | b'!')) => {
                let p = path_of(&rec[2..], nul);
                let xy = format!("{}{}", char::from(k), char::from(k));
                entries.push(status_entry(
                    &[String::new(), xy],
                    &p,
                    modes("000000", "000000", "000000"),
                ));
            }
            _ => panic!("unknown record {:?}", String::from_utf8_lossy(rec)),
        }
    }
    let ref_name = |s: String| RefName::parse(&s).expect("a valid ref");
    let oid = oid
        .filter(|o| o != "(initial)")
        .map(|o| Oid::parse(&o).expect("an oid"));
    let branch = branch.unwrap_or_default();
    let head = if branch == "(detached)" {
        HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid,
        }
    } else if oid.is_none() {
        HeadState {
            kind: HeadKind::Unborn,
            ref_name: Some(ref_name(format!("refs/heads/{branch}"))),
            oid: None,
        }
    } else {
        HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(ref_name(format!("refs/heads/{branch}"))),
            oid,
        }
    };
    StatusV2Expectation {
        head,
        entries,
        upstream: match (upstream, ab) {
            (Some(u), Some((ahead, behind))) => Some(UpstreamStatus {
                ref_name: ref_name(format!("refs/remotes/{u}")),
                ahead,
                behind,
            }),
            _ => None,
        },
        stash_count: stash,
    }
}

/// A reference reading of `for-each-ref` output framed by `spec`.
fn decode_for_each_ref(bytes: &[u8], spec: &ForEachRefSpec) -> Vec<Ref> {
    let text = String::from_utf8(bytes.to_vec()).expect("UTF-8 output");
    if text.is_empty() {
        return Vec::new();
    }
    assert!(text.ends_with(&spec.record_sep));
    text[..text.len() - spec.record_sep.len()]
        .split(&spec.record_sep)
        .map(|line| {
            let values: Vec<&str> = line.split(&spec.field_sep).collect();
            assert_eq!(values.len(), spec.fields.len());
            let get = |f: ForEachRefField| {
                spec.fields
                    .iter()
                    .position(|x| *x == f)
                    .map(|i| values[i].to_owned())
                    .filter(|v| !v.is_empty())
            };
            let track = get(ForEachRefField::UpstreamTrack).map(|t| {
                if t == "[gone]" {
                    RefTrack {
                        ahead: 0,
                        behind: 0,
                        gone: Some(true),
                    }
                } else {
                    let num = |word: &str| {
                        t.split(", ")
                            .find_map(|part| {
                                part.trim_matches(['[', ']'])
                                    .strip_prefix(word)
                                    .map(|n| n.trim().parse::<u32>().expect("a count"))
                            })
                            .unwrap_or(0)
                    };
                    RefTrack {
                        ahead: num("ahead"),
                        behind: num("behind"),
                        gone: None,
                    }
                }
            });
            let object_type = match get(ForEachRefField::Objecttype).as_deref() {
                Some("tag") => RefObjectType::Tag,
                Some("tree") => RefObjectType::Tree,
                Some("blob") => RefObjectType::Blob,
                _ => RefObjectType::Commit,
            };
            Ref {
                name: RefName::parse(&get(ForEachRefField::Refname).expect("refname"))
                    .expect("a ref"),
                oid: Oid::parse(&get(ForEachRefField::Objectname).expect("objectname"))
                    .expect("an oid"),
                object_type,
                peeled: get(ForEachRefField::PeeledObjectname)
                    .map(|p| Oid::parse(&p).expect("an oid")),
                is_head: spec
                    .fields
                    .iter()
                    .position(|x| *x == ForEachRefField::Head)
                    .is_some_and(|i| values[i] == "*"),
                upstream: get(ForEachRefField::Upstream)
                    .map(|u| RefName::parse(&u).expect("a ref")),
                upstream_remote: get(ForEachRefField::UpstreamRemotename),
                track,
                worktree_path: get(ForEachRefField::Worktreepath),
                annotation: None,
                ahead_behind_head: None,
            }
        })
        .collect()
}

fn runner(cases: u32) -> TestRunner {
    TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    })
}

// --- arb primitives -----------------------------------------------------------------------------

proptest! {
    #[test]
    fn arb_oid_yields_lower_case_hex_of_the_format_length(
        a in arb_oid(OidFormat::Sha1),
        b in arb_oid(OidFormat::Sha256),
        c in arb_oid(OidFormat::Any),
    ) {
        let hex = |s: &str| s.chars().all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch));
        prop_assert!(a.as_str().len() == 40 && hex(a.as_str()));
        prop_assert!(b.as_str().len() == 64 && hex(b.as_str()));
        prop_assert!([40, 64].contains(&c.as_str().len()) && hex(c.as_str()));
    }

    #[test]
    fn arb_ref_name_passes_parse_ref_name(name in arb_ref_name()) {
        prop_assert!(RefName::parse(name.as_str()).is_ok());
        prop_assert!(name.as_str().starts_with("refs/"));
    }

    #[test]
    fn arb_ref_fragment_is_one_valid_component_that_never_starts_with_a_dash(c in arb_ref_fragment()) {
        prop_assert!(!c.contains('/'));
        prop_assert!(!c.starts_with('-'));
        prop_assert!(RefName::parse(&format!("refs/heads/{c}")).is_ok(), "{c}");
    }

    #[test]
    fn arb_branch_name_yields_refs_heads_names(n in arb_branch_name()) {
        prop_assert!(n.as_str().starts_with("refs/heads/"));
        prop_assert!(RefName::parse(n.as_str()).is_ok());
    }

    #[test]
    fn arb_generations_has_every_change_area(g in arb_generations(5)) {
        for area in gitaverse_domain::CHANGE_AREAS {
            prop_assert!(g.get(area) <= 5);
        }
    }
}

// --- arb paths and cquote -----------------------------------------------------------------------

proptest! {
    #[test]
    fn arb_repo_relative_path_passes_parse_repo_relative_path_unchanged(p in arb_repo_relative_path(4)) {
        prop_assert!(!p.contains('\0'));
        prop_assert_eq!(RepoRelativePath::parse(&p).map(|r| r.as_str().to_owned()).ok(), Some(p.clone()));
    }

    #[test]
    fn cquote_round_trips_text_paths_with_every_special_character(p in arb_repo_relative_path(6)) {
        prop_assert_eq!(String::from_utf8(cunquote(&cquote_path(&p))).ok(), Some(p.clone()));
    }

    #[test]
    fn arb_simple_path_is_plain_ascii(p in arb_simple_path()) {
        let re = regex::Regex::new("^[a-z0-9_-]+(/[a-z0-9_-]+)*$").unwrap();
        prop_assert!(re.is_match(&p), "{}", p);
        prop_assert!(!needs_cquote(p.as_bytes()));
    }
}

#[test]
fn arb_repo_relative_path_with_invalid_utf8_round_trips_through_cquote() {
    let saw_invalid = Mutex::new(false);
    runner(500)
        .run(&arb_repo_relative_path_bytes(4), |bytes| {
            prop_assert!(!bytes.contains(&0));
            if std::str::from_utf8(&bytes).is_err() {
                *saw_invalid.lock().unwrap() = true;
            }
            let quoted = cquote_path(&bytes);
            prop_assert_eq!(quoted.starts_with('"'), needs_cquote(&bytes));
            prop_assert_eq!(cunquote(&quoted), bytes);
            Ok(())
        })
        .unwrap();
    assert!(*saw_invalid.lock().unwrap());
}

#[test]
fn cquote_matches_git_for_known_cases() {
    assert_eq!(cquote_path("plain/path.txt"), "plain/path.txt");
    assert_eq!(cquote_path("with space.txt"), "with space.txt");
    assert_eq!(cquote_path("tab\there"), "\"tab\\there\"");
    assert_eq!(cquote_path("nl\nq\"b\\"), "\"nl\\nq\\\"b\\\\\"");
    assert_eq!(cquote_path("é"), "\"\\303\\251\"");
    assert_eq!(
        cquote_path([0x61, 0x01, 0x7f, 0xff]),
        "\"a\\001\\177\\377\""
    );
    assert_eq!(cquote_path("\u{7}\u{8}\u{b}\u{c}\r"), "\"\\a\\b\\v\\f\\r\"");
}

// --- arb status ---------------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn arb_status_v2_output_decodes_to_its_expectation_line_and_z_modes(
        out in arb_status_v2_output(StatusV2OutputOptions::default())
    ) {
        prop_assert_eq!(decode_status_v2(&out.bytes, out.nul), out.expected);
    }

    #[test]
    fn an_unchanged_index_column_carries_the_head_blob_id_as_git_prints_it(
        r in arb_porcelain_v2_entry(StatusArbOptions::default())
    ) {
        let zeros = |s: &str| s.chars().all(|c| c == '0');
        if r.kind == PorcelainV2Kind::Ordinary && r.xy.starts_with('.') {
            prop_assert_eq!(&r.oids[1], &r.oids[0]);
        }
        if r.kind == PorcelainV2Kind::Ordinary && r.xy.starts_with('A') {
            prop_assert!(zeros(&r.oids[0]));
        }
        if r.kind == PorcelainV2Kind::Ordinary && r.xy.starts_with('D') {
            prop_assert!(zeros(&r.oids[1]));
        }
    }
}

proptest! {
    #[test]
    fn arb_status_v2_output_with_sha256_forced_modes_and_no_invalid_utf8(
        z in arb_status_v2_output(StatusV2OutputOptions {
            entries: StatusArbOptions { object_format: ObjectFormat::Sha256, invalid_utf8: false },
            nul: Some(true),
            max_entries: 4,
        }),
        lines in arb_status_v2_output(StatusV2OutputOptions { nul: Some(false), ..StatusV2OutputOptions::default() }),
    ) {
        prop_assert!(z.nul);
        prop_assert!(!lines.nul);
        prop_assert!(z.expected.entries.len() <= 4);
        prop_assert!(z.expected.entries.iter().all(|e| !e.path_lossy));
        prop_assert_eq!(decode_status_v2(&z.bytes, true), z.expected.clone());
        prop_assert_eq!(decode_status_v2(&lines.bytes, false), lines.expected.clone());
    }

    #[test]
    fn entries_are_sorted_changed_untracked_ignored_with_unique_paths(
        out in arb_status_v2_output(StatusV2OutputOptions::default())
    ) {
        let rank = |k: PorcelainV2Kind| match k {
            PorcelainV2Kind::Untracked => 1,
            PorcelainV2Kind::Ignored => 2,
            _ => 0,
        };
        let ranks: Vec<u8> = out.records.iter().map(|r| rank(r.kind)).collect();
        let mut sorted = ranks.clone();
        sorted.sort_unstable();
        prop_assert_eq!(ranks, sorted);
        let keys: BTreeSet<&Vec<u8>> = out.records.iter().map(|r| &r.path).collect();
        prop_assert_eq!(keys.len(), out.records.len());
    }

    #[test]
    fn arb_porcelain_v2_entry_produces_consistent_modes_and_oids(
        r in arb_porcelain_v2_entry(StatusArbOptions::default())
    ) {
        match r.kind {
            PorcelainV2Kind::Unmerged => {
                prop_assert_eq!(r.modes.len(), 4);
                prop_assert_eq!(r.oids.len(), 3);
                prop_assert!(r.entry.conflict.is_some());
            }
            PorcelainV2Kind::Untracked | PorcelainV2Kind::Ignored => prop_assert!(r.modes.is_empty()),
            PorcelainV2Kind::Ordinary | PorcelainV2Kind::Renamed => {
                prop_assert_eq!(r.modes.len(), 3);
                prop_assert_eq!(r.oids.len(), 2);
            }
        }
        if r.kind == PorcelainV2Kind::Renamed {
            prop_assert!(r.entry.orig_path.is_some());
        }
    }
}

#[test]
fn every_kind_of_entry_is_generated() {
    let kinds = Mutex::new(BTreeSet::new());
    runner(300)
        .run(&arb_porcelain_v2_entry(StatusArbOptions::default()), |r| {
            kinds.lock().unwrap().insert(r.kind);
            Ok(())
        })
        .unwrap();
    assert_eq!(kinds.lock().unwrap().len(), 5);
}

// --- arb for-each-ref ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn arb_for_each_ref_output_decodes_to_its_refs_default_framing(
        out in arb_for_each_ref_output(ForEachRefSpec::default(), 10)
    ) {
        prop_assert_eq!(decode_for_each_ref(&out.bytes, &out.spec), out.refs.clone());
        prop_assert!(out.refs.iter().filter(|r| r.is_head).count() <= 1);
        let names: Vec<&str> = out.refs.iter().map(|r| r.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        prop_assert_eq!(names, sorted);
    }
}

proptest! {
    #[test]
    fn a_partial_field_list_drops_what_it_cannot_express(
        out in arb_for_each_ref_output(
            ForEachRefSpec {
                fields: vec![
                    ForEachRefField::Refname,
                    ForEachRefField::Objectname,
                    ForEachRefField::Objecttype,
                    ForEachRefField::UpstreamTrack,
                ],
                field_sep: "\u{1f}".to_owned(),
                record_sep: "\n".to_owned(),
            },
            5,
        )
    ) {
        prop_assert_eq!(decode_for_each_ref(&out.bytes, &out.spec), out.refs.clone());
        prop_assert!(out.refs.iter().all(|r| r.upstream.is_none() && r.peeled.is_none()));
    }
}

#[test]
fn render_for_each_ref_renders_nothing_for_no_refs() {
    assert!(render_for_each_ref(&[], &ForEachRefSpec::default()).is_empty());
    assert_eq!(FOR_EACH_REF_FIELDS[3].as_str(), "*objectname");
}

// --- arb.commitDag ------------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn is_acyclic_with_valid_distinct_parent_indices(
        dag in arb_commit_dag(CommitDagOptions { max_commits: 40, octopus: true, criss_cross: true, multiple_roots: true })
    ) {
        prop_assert!(dag.parents[0].is_empty());
        for (i, ps) in dag.parents.iter().enumerate() {
            prop_assert!(ps.iter().all(|p| *p < i));
            let distinct: BTreeSet<&usize> = ps.iter().collect();
            prop_assert_eq!(distinct.len(), ps.len());
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20))]

    #[test]
    fn respects_max_commits_criss_cross_adds_four_commits_and_multiple_roots(
        max in 1..=20usize,
        roots in any::<bool>(),
    ) {
        let options = CommitDagOptions { max_commits: max, multiple_roots: roots, ..CommitDagOptions::default() };
        runner(10).run(&arb_commit_dag(options), |dag| {
            prop_assert!(dag.parents.len() <= max);
            prop_assert!(!dag.parents.is_empty());
            if !roots {
                prop_assert!(dag.parents[1..].iter().all(|ps| !ps.is_empty()));
            }
            Ok(())
        }).unwrap();
    }
}

#[test]
fn octopus_and_criss_cross_shapes_are_generated() {
    let octopus = Mutex::new(false);
    let options = CommitDagOptions {
        octopus: true,
        criss_cross: true,
        ..CommitDagOptions::default()
    };
    runner(200)
        .run(&arb_commit_dag(options), |dag| {
            if dag.parents.iter().any(|ps| ps.len() > 2) {
                *octopus.lock().unwrap() = true;
            }
            let n = dag.parents.len();
            // The last two commits are merges of the same two parents in swapped order.
            prop_assert_eq!(&dag.parents[n - 2], &vec![n - 4, n - 3]);
            prop_assert_eq!(&dag.parents[n - 1], &vec![n - 3, n - 4]);
            Ok(())
        })
        .unwrap();
    assert!(*octopus.lock().unwrap());
}

proptest! {
    #[test]
    fn dag_to_commits_lists_children_before_parents_with_matching_ids(
        dag in arb_commit_dag(CommitDagOptions::default()),
        sha256 in any::<bool>(),
    ) {
        let f = if sha256 { ObjectFormat::Sha256 } else { ObjectFormat::Sha1 };
        let commits = dag_to_commits(&dag, f);
        prop_assert_eq!(commits.len(), dag.parents.len());
        let pos: std::collections::HashMap<&Oid, usize> =
            commits.iter().enumerate().map(|(i, c)| (&c.oid, i)).collect();
        for c in &commits {
            for p in &c.parents {
                prop_assert!(pos[p] > pos[&c.oid]);
            }
        }
        let index = CommitIndex::new(&commits);
        let tips: Vec<Oid> = commits.iter().map(|c| c.oid.clone()).collect();
        prop_assert_eq!(index.walk(&tips, &[], WalkOrder::Topo, false).len(), commits.len());
        prop_assert_eq!(dag_oid(0, f).as_str().len(), if sha256 { 64 } else { 40 });
    }
}

// --- arb diffs ----------------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn arb_unified_diff_hunk_line_counts_match_the_body_and_headers_match_the_text(
        d in arb_unified_diff(UnifiedDiffOptions::default())
    ) {
        use gitaverse_domain::DiffLineKind::{Add, Del};
        prop_assert_ne!(&d.old_text, &d.new_text);
        let (mut adds, mut dels) = (0u32, 0u32);
        for h in &d.file.hunks {
            let count = |pred: &dyn Fn(gitaverse_domain::DiffLineKind) -> bool| {
                u32::try_from(h.lines.iter().filter(|l| pred(l.kind)).count()).unwrap()
            };
            prop_assert_eq!(h.header.old_lines, count(&|k| k != Add));
            prop_assert_eq!(h.header.new_lines, count(&|k| k != Del));
            adds += count(&|k| k == Add);
            dels += count(&|k| k == Del);
        }
        prop_assert_eq!(d.file.summary.additions, Some(adds));
        prop_assert_eq!(d.file.summary.deletions, Some(dels));
        let header = format!("diff --git a/{} b/{}\n", d.path, d.path);
        prop_assert!(d.text.starts_with(&header));
        let hunk_headers = d.text.lines().filter(|l| l.starts_with("@@ ")).count();
        prop_assert_eq!(hunk_headers, d.file.hunks.len());
    }

    #[test]
    fn arb_unified_diff_applying_the_hunks_to_the_old_text_gives_the_new_text(
        d in arb_unified_diff(UnifiedDiffOptions { context: 1, ..UnifiedDiffOptions::default() })
    ) {
        let split = |t: &str| -> Vec<String> {
            if t.is_empty() {
                Vec::new()
            } else {
                t.strip_suffix('\n').unwrap_or(t).split('\n').map(str::to_owned).collect()
            }
        };
        let old = split(&d.old_text);
        let mut out: Vec<String> = Vec::new();
        let mut at = 0usize;
        for h in &d.file.hunks {
            let start = usize::try_from(if h.header.old_lines == 0 { h.header.old_start } else { h.header.old_start - 1 }).unwrap();
            while at < start {
                out.push(old[at].clone());
                at += 1;
            }
            for l in &h.lines {
                match l.kind {
                    gitaverse_domain::DiffLineKind::Context => {
                        prop_assert_eq!(&l.text, &old[at]);
                        out.push(l.text.clone());
                        at += 1;
                    }
                    gitaverse_domain::DiffLineKind::Del => {
                        prop_assert_eq!(&l.text, &old[at]);
                        at += 1;
                    }
                    gitaverse_domain::DiffLineKind::Add => out.push(l.text.clone()),
                }
            }
        }
        while at < old.len() {
            out.push(old[at].clone());
            at += 1;
        }
        prop_assert_eq!(out, split(&d.new_text));
    }
}

#[test]
fn arb_unified_diff_covers_additions_deletions_missing_final_newlines_and_crlf_lines() {
    let seen = Mutex::new(BTreeSet::new());
    runner(400)
        .run(&arb_unified_diff(UnifiedDiffOptions::default()), |d| {
            let mut s = seen.lock().unwrap();
            s.insert(d.file.summary.status.as_char().to_string());
            if d.file.no_newline_at_eof.old || d.file.no_newline_at_eof.new {
                s.insert("noeol".to_owned());
            }
            if d.file.eol != gitaverse_domain::FileEol::Lf {
                s.insert("cr".to_owned());
            }
            Ok(())
        })
        .unwrap();
    let want: BTreeSet<String> = ["A", "D", "M", "noeol", "cr"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(*seen.lock().unwrap(), want);
}

proptest! {
    #[test]
    fn arb_hunk_selection_selects_only_existing_hunks_and_changed_lines(
        (d, sel) in arb_unified_diff(UnifiedDiffOptions::default())
            .prop_flat_map(|d| { let s = arb_hunk_selection(&d.file); (Just(d), s) })
    ) {
        prop_assert_eq!(&sel.path, &d.path);
        let indices: Vec<usize> = sel.hunks.iter().map(|h| h.index).collect();
        let distinct: BTreeSet<&usize> = indices.iter().collect();
        prop_assert_eq!(distinct.len(), indices.len());
        for h in &sel.hunks {
            let hunk = &d.file.hunks[h.index];
            for i in h.lines.clone().unwrap_or_default() {
                prop_assert_ne!(hunk.lines[i].kind, gitaverse_domain::DiffLineKind::Context);
            }
        }
    }
}

// --- arb misc -----------------------------------------------------------------------------------

proptest! {
    #[test]
    fn arb_chunking_concatenates_back_to_the_bytes(
        (bytes, chunks) in prop::collection::vec(any::<u8>(), 0..=200)
            .prop_flat_map(|b| (Just(b.clone()), arb_chunking(b)))
    ) {
        prop_assert_eq!(chunks.concat(), bytes);
    }

    #[test]
    fn arb_watcher_events_paths_lie_under_their_roots_posix_and_windows(
        win in arb_watcher_events(&WatcherEventsOptions {
            git_dir: "C:\\r\\.git\\".to_owned(),
            worktree: "C:\\r".to_owned(),
            max_events: 5,
        }),
        posix in arb_watcher_events(&WatcherEventsOptions::default()),
    ) {
        prop_assert!(win.len() <= 5);
        for e in &win {
            let root = if e.target == WatcherTarget::GitDir { "C:\\r\\.git\\" } else { "C:\\r\\" };
            prop_assert!(e.paths.iter().all(|p| p.starts_with(root)));
            if e.target == WatcherTarget::GitDir {
                prop_assert!(e.paths.iter().all(|p| !p.contains('/')));
            }
            if e.overflow {
                prop_assert!(e.paths.is_empty());
            }
        }
        for e in &posix {
            let root = if e.target == WatcherTarget::GitDir { "/repo/.git/" } else { "/repo/" };
            prop_assert!(e.paths.iter().all(|p| p.starts_with(root)));
        }
    }
}

#[test]
fn arb_command_sequence_yields_well_formed_commands() {
    runner(256)
        .run(&arb_command_sequence(10), |cmds| {
            prop_assert!(cmds.len() <= 10);
            for c in &cmds {
                match c {
                    ModelCommand::Reset { steps, .. } => prop_assert!([1, 2].contains(steps)),
                    ModelCommand::Commit { files, .. } | ModelCommand::Stage { files } => {
                        prop_assert!(!files.is_empty());
                    }
                    _ => {}
                }
            }
            Ok(())
        })
        .unwrap();
    let types = Mutex::new(BTreeSet::new());
    runner(500)
        .run(&arb_model_command(), |c| {
            types.lock().unwrap().insert(c.type_name());
            Ok(())
        })
        .unwrap();
    assert_eq!(types.lock().unwrap().len(), 12);
}

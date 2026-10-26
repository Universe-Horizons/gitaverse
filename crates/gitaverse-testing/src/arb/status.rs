//! Strategies for `git status --porcelain=v2 --branch [--show-stash] [-z]` output, each with the
//! records a correct parser must produce (git-status(1), "Porcelain Format Version 2"; port of
//! `arb/status.ts`).
//!
//! Expectation conventions (what the strategies assume of a parser):
//!
//! - `StatusEntry::path` is the path decoded as UTF-8 (U+FFFD for invalid bytes, `path_lossy`);
//! - unmerged entries map `m1`/`m2`/`mW` to `modes.head`/`modes.index`/`modes.worktree`;
//! - untracked and ignored entries have `index == worktree == ?` (or `!`) and `000000` modes;
//! - `# branch.upstream <u>` becomes `upstream.ref = refs/remotes/<u>` (always with
//!   `branch.ab`).

use gitaverse_domain::{
    CONFLICT_KINDS, ConflictKind, HeadKind, HeadState, ObjectFormat, Oid, RefName,
    RepoRelativePath, StatusCode, StatusEntry, StatusModes, SubmoduleStatus, UpstreamStatus,
};
use proptest::prelude::*;

use super::paths::{arb_repo_relative_path, arb_repo_relative_path_bytes, cquote_path};
use super::primitives::{arb_oid, arb_ref_fragment};

/// Kinds of porcelain-v2 entry lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PorcelainV2Kind {
    /// `1 ...`.
    Ordinary,
    /// `2 ...`.
    Renamed,
    /// `u ...`.
    Unmerged,
    /// `? ...`.
    Untracked,
    /// `! ...`.
    Ignored,
}

/// One generated entry: the raw fields git prints and the record a parser must produce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PorcelainV2Record {
    /// The kind.
    pub kind: PorcelainV2Kind,
    /// `XY` (two status letters); `??` / `!!` for untracked / ignored.
    pub xy: String,
    /// `N...` or `S<c><m><u>`; `None` for untracked/ignored.
    pub sub: Option<String>,
    /// Octal modes in print order (`mH mI mW`, or `m1 m2 m3 mW` for unmerged).
    pub modes: Vec<String>,
    /// Object ids in print order (`hH hI`, or `h1 h2 h3`).
    pub oids: Vec<String>,
    /// `R<score>` / `C<score>` of renamed entries.
    pub score: Option<String>,
    /// Raw path bytes.
    pub path: Vec<u8>,
    /// Raw original path of a rename.
    pub orig_path: Option<Vec<u8>>,
    /// The record a parser must produce.
    pub entry: StatusEntry,
}

/// Options of the status strategies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusArbOptions {
    /// Object format (default SHA-1).
    pub object_format: ObjectFormat,
    /// Include paths with invalid UTF-8 (default true).
    pub invalid_utf8: bool,
}

impl Default for StatusArbOptions {
    fn default() -> Self {
        Self {
            object_format: ObjectFormat::Sha1,
            invalid_utf8: true,
        }
    }
}

fn conflict_code(kind: ConflictKind) -> &'static str {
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

const FILE_MODES: &[&str] = &["100644", "100755", "120000"];

struct DecodedPath {
    path: RepoRelativePath,
    lossy: bool,
}

fn as_path(bytes: &[u8]) -> DecodedPath {
    let (text, lossy) = match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_owned(), false),
        Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
    };
    // Generated paths never contain NUL, '.'/'..' segments or empty segments; lossy decoding
    // keeps that.
    DecodedPath {
        path: RepoRelativePath::parse(&text).expect("a generated path is repository-relative"),
        lossy,
    }
}

fn arb_path_bytes(unicode: bool) -> BoxedStrategy<Vec<u8>> {
    if unicode {
        prop_oneof![
            arb_repo_relative_path(4).prop_map(String::into_bytes),
            arb_repo_relative_path_bytes(4),
        ]
        .boxed()
    } else {
        arb_repo_relative_path(4)
            .prop_map(String::into_bytes)
            .boxed()
    }
}

fn arb_sub() -> BoxedStrategy<(String, Option<SubmoduleStatus>)> {
    prop_oneof![
        4 => Just(("N...".to_owned(), None)),
        1 => (any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(c, m, u)| {
            (
                format!(
                    "S{}{}{}",
                    if c { 'C' } else { '.' },
                    if m { 'M' } else { '.' },
                    if u { 'U' } else { '.' }
                ),
                Some(SubmoduleStatus {
                    commit_changed: c,
                    tracked_changes: m,
                    untracked_changes: u,
                }),
            )
        }),
    ]
    .boxed()
}

fn code(c: char) -> StatusCode {
    StatusCode::from_char(c).expect("a porcelain status letter")
}

fn modes(head: &str, index: &str, worktree: &str) -> StatusModes {
    StatusModes {
        head: head.to_owned(),
        index: index.to_owned(),
        worktree: worktree.to_owned(),
    }
}

fn entry_of(
    p: &DecodedPath,
    index: StatusCode,
    worktree: StatusCode,
    modes: StatusModes,
    submodule: Option<SubmoduleStatus>,
) -> StatusEntry {
    StatusEntry {
        path: p.path.clone(),
        orig_path: None,
        index,
        worktree,
        submodule,
        modes,
        conflict: None,
        path_lossy: p.lossy,
    }
}

/// The `XY` pairs of ordinary entries: `X` in `.MTAD`, `Y` in `.MTD`, not both unchanged, and a
/// deleted index entry has no worktree change (what the TypeScript filter keeps).
fn ordinary_pairs() -> Vec<(char, char)> {
    let mut out = Vec::new();
    for x in ['.', 'M', 'T', 'A', 'D'] {
        for y in ['.', 'M', 'T', 'D'] {
            if (x != '.' || y != '.') && (x != 'D' || y == '.') {
                out.push((x, y));
            }
        }
    }
    out
}

/// One porcelain-v2 entry of any kind.
pub fn arb_porcelain_v2_entry(o: StatusArbOptions) -> BoxedStrategy<PorcelainV2Record> {
    let zero = "0".repeat(o.object_format.hex_len());
    let oid = || arb_oid(o.object_format).prop_map(|x| x.as_str().to_owned());
    let path = || arb_path_bytes(o.invalid_utf8);

    let zero_o = zero.clone();
    let ordinary = (
        prop::sample::select(ordinary_pairs()),
        arb_sub(),
        prop::sample::select(FILE_MODES),
        oid(),
        oid(),
        path(),
    )
        .prop_map(move |((x, y), (sub, status), mode, h_h, h_i, path)| {
            let mode = if status.is_none() { mode } else { "160000" };
            let m_h = if x == 'A' { "000000" } else { mode };
            let m_i = if x == 'D' { "000000" } else { mode };
            let m_w = if x == 'D' || y == 'D' { "000000" } else { mode };
            let h_h = if x == 'A' { zero_o.clone() } else { h_h };
            // An unchanged index column means the index holds HEAD's blob.
            let h_i = match x {
                'D' => zero_o.clone(),
                '.' => h_h.clone(),
                _ => h_i,
            };
            let p = as_path(&path);
            PorcelainV2Record {
                kind: PorcelainV2Kind::Ordinary,
                xy: format!("{x}{y}"),
                sub: Some(sub),
                modes: vec![m_h.to_owned(), m_i.to_owned(), m_w.to_owned()],
                oids: vec![h_h, h_i],
                score: None,
                entry: entry_of(&p, code(x), code(y), modes(m_h, m_i, m_w), status),
                path,
                orig_path: None,
            }
        });

    let renamed = (
        prop::sample::select(vec!['R', 'C']),
        prop::sample::select(vec!['.', 'M', 'T', 'D']),
        0..=100u32,
        prop::sample::select(FILE_MODES),
        oid(),
        oid(),
        path(),
        path(),
    )
        .prop_map(|(x, y, score, mode, h_h, h_i, path, orig)| {
            // TypeScript filtered equal paths; a suffix keeps them distinct.
            let orig = if orig == path {
                [orig, b"_".to_vec()].concat()
            } else {
                orig
            };
            let m_w = if y == 'D' { "000000" } else { mode };
            let p = as_path(&path);
            let op = as_path(&orig);
            let mut entry = entry_of(&p, code(x), code(y), modes(mode, mode, m_w), None);
            entry.orig_path = Some(op.path.clone());
            entry.path_lossy = p.lossy || op.lossy;
            PorcelainV2Record {
                kind: PorcelainV2Kind::Renamed,
                xy: format!("{x}{y}"),
                sub: Some("N...".to_owned()),
                modes: vec![mode.to_owned(), mode.to_owned(), m_w.to_owned()],
                oids: vec![h_h, h_i],
                score: Some(format!("{x}{score}")),
                path,
                orig_path: Some(orig),
                entry,
            }
        });

    let zero_u = zero;
    let unmerged = (
        prop::sample::select(CONFLICT_KINDS.to_vec()),
        prop::sample::select(FILE_MODES),
        oid(),
        oid(),
        oid(),
        path(),
    )
        .prop_map(move |(kind, mode, h1, h2, h3, path)| {
            let xy = conflict_code(kind);
            // Stage 1 is missing for "added" conflicts, stage 2/3 for "deleted by us/them".
            let m1 = if matches!(xy, "AU" | "UA" | "AA") {
                "000000"
            } else {
                mode
            };
            let m2 = if matches!(xy, "DU" | "DD") {
                "000000"
            } else {
                mode
            };
            let m3 = if matches!(xy, "UD" | "DD") {
                "000000"
            } else {
                mode
            };
            let m_w = if xy == "DD" { "000000" } else { mode };
            let p = as_path(&path);
            let mut chars = xy.chars();
            let (x, y) = (chars.next().unwrap_or('U'), chars.next().unwrap_or('U'));
            let mut entry = entry_of(&p, code(x), code(y), modes(m1, m2, m_w), None);
            entry.conflict = Some(kind);
            let pick = |m: &str, h: String| if m == "000000" { zero_u.clone() } else { h };
            PorcelainV2Record {
                kind: PorcelainV2Kind::Unmerged,
                xy: xy.to_owned(),
                sub: Some("N...".to_owned()),
                modes: vec![m1.to_owned(), m2.to_owned(), m3.to_owned(), m_w.to_owned()],
                oids: vec![pick(m1, h1), pick(m2, h2), pick(m3, h3)],
                score: None,
                path,
                orig_path: None,
                entry,
            }
        });

    let other = |kind: PorcelainV2Kind, mark: char| {
        path().prop_map(move |bytes| {
            let p = as_path(&bytes);
            PorcelainV2Record {
                kind,
                xy: format!("{mark}{mark}"),
                sub: None,
                modes: Vec::new(),
                oids: Vec::new(),
                score: None,
                entry: entry_of(
                    &p,
                    code(mark),
                    code(mark),
                    modes("000000", "000000", "000000"),
                    None,
                ),
                path: bytes,
                orig_path: None,
            }
        })
    };

    prop_oneof![
        4 => ordinary,
        2 => renamed,
        2 => unmerged,
        2 => other(PorcelainV2Kind::Untracked, '?'),
        1 => other(PorcelainV2Kind::Ignored, '!'),
    ]
    .boxed()
}

/// Renders one entry. With `nul` (`-z`) paths are raw and a rename's paths are separated by
/// NUL; otherwise paths are C-quoted when needed and separated by TAB. The terminator is
/// included.
pub fn render_porcelain_v2_entry(r: &PorcelainV2Record, nul: bool) -> Vec<u8> {
    let term = if nul { 0u8 } else { b'\n' };
    let path_bytes = |b: &[u8]| -> Vec<u8> {
        if nul {
            b.to_vec()
        } else {
            cquote_path(b).into_bytes()
        }
    };
    let sub = r.sub.as_deref().unwrap_or("N...");
    let mut out: Vec<u8> = match r.kind {
        PorcelainV2Kind::Ordinary => format!(
            "1 {} {sub} {} {} ",
            r.xy,
            r.modes.join(" "),
            r.oids.join(" ")
        )
        .into_bytes(),
        PorcelainV2Kind::Renamed => format!(
            "2 {} {sub} {} {} {} ",
            r.xy,
            r.modes.join(" "),
            r.oids.join(" "),
            r.score.as_deref().unwrap_or("R100")
        )
        .into_bytes(),
        PorcelainV2Kind::Unmerged => format!(
            "u {} {sub} {} {} ",
            r.xy,
            r.modes.join(" "),
            r.oids.join(" ")
        )
        .into_bytes(),
        PorcelainV2Kind::Untracked => b"? ".to_vec(),
        PorcelainV2Kind::Ignored => b"! ".to_vec(),
    };
    out.extend(path_bytes(&r.path));
    if r.kind == PorcelainV2Kind::Renamed {
        out.push(if nul { 0 } else { b'\t' });
        out.extend(path_bytes(r.orig_path.as_deref().unwrap_or_default()));
    }
    out.push(term);
    out
}

/// The header-derived part of a status a parser must produce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusV2Expectation {
    /// HEAD.
    pub head: HeadState,
    /// Entries in output order.
    pub entries: Vec<StatusEntry>,
    /// Upstream from `# branch.upstream` and `# branch.ab`.
    pub upstream: Option<UpstreamStatus>,
    /// `# stash <n>`.
    pub stash_count: Option<u32>,
}

/// A complete generated status output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusV2Output {
    /// The bytes git would print.
    pub bytes: Vec<u8>,
    /// Rendered with `-z`.
    pub nul: bool,
    /// Header lines (without terminators).
    pub headers: Vec<String>,
    /// Entries in output order.
    pub records: Vec<PorcelainV2Record>,
    /// What a parser must produce.
    pub expected: StatusV2Expectation,
}

/// Options of [`arb_status_v2_output`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusV2OutputOptions {
    /// Entry options.
    pub entries: StatusArbOptions,
    /// Force `-z` (`Some(true)`) or line mode (`Some(false)`); random when `None`.
    pub nul: Option<bool>,
    /// At most this many entries (default 12).
    pub max_entries: usize,
}

impl Default for StatusV2OutputOptions {
    fn default() -> Self {
        Self {
            entries: StatusArbOptions::default(),
            nul: None,
            max_entries: 12,
        }
    }
}

#[derive(Debug, Clone)]
enum GenHead {
    Branch(String, Oid),
    Unborn(String),
    Detached(Oid),
}

fn rank(k: PorcelainV2Kind) -> u8 {
    match k {
        PorcelainV2Kind::Untracked => 1,
        PorcelainV2Kind::Ignored => 2,
        PorcelainV2Kind::Ordinary | PorcelainV2Kind::Renamed | PorcelainV2Kind::Unmerged => 0,
    }
}

fn ref_name(s: &str) -> RefName {
    RefName::parse(s).expect("a valid component under a namespace")
}

/// Full `--porcelain=v2 --branch --show-stash` outputs: headers (born, unborn `(initial)` and
/// detached HEADs, optional upstream with `branch.ab`, optional `# stash`), then changed
/// entries sorted by path, untracked, and ignored entries. Paths are unique.
pub fn arb_status_v2_output(o: StatusV2OutputOptions) -> BoxedStrategy<StatusV2Output> {
    let format = o.entries.object_format;
    let head = prop_oneof![
        (arb_ref_fragment(), arb_oid(format)).prop_map(|(n, oid)| GenHead::Branch(n, oid)),
        arb_ref_fragment().prop_map(GenHead::Unborn),
        arb_oid(format).prop_map(GenHead::Detached),
    ];
    let upstream = prop::option::of((arb_ref_fragment(), 0..=50u32, 0..=50u32));
    let nul: BoxedStrategy<bool> = match o.nul {
        Some(v) => Just(v).boxed(),
        None => any::<bool>().boxed(),
    };
    (
        head,
        upstream,
        prop::option::of(1..=30u32),
        prop::collection::vec(arb_porcelain_v2_entry(o.entries), 0..=o.max_entries),
        nul,
    )
        .prop_map(|(head, upstream, stash, records, nul)| {
            let mut seen = std::collections::HashSet::new();
            let mut records: Vec<PorcelainV2Record> = records
                .into_iter()
                .filter(|r| seen.insert(r.path.clone()))
                .collect();
            let mut headers = Vec::new();
            let head_state = match &head {
                GenHead::Branch(name, oid) => {
                    headers.push(format!("# branch.oid {oid}"));
                    headers.push(format!("# branch.head {name}"));
                    HeadState {
                        kind: HeadKind::Branch,
                        ref_name: Some(ref_name(&format!("refs/heads/{name}"))),
                        oid: Some(oid.clone()),
                    }
                }
                GenHead::Unborn(name) => {
                    headers.push("# branch.oid (initial)".to_owned());
                    headers.push(format!("# branch.head {name}"));
                    HeadState {
                        kind: HeadKind::Unborn,
                        ref_name: Some(ref_name(&format!("refs/heads/{name}"))),
                        oid: None,
                    }
                }
                GenHead::Detached(oid) => {
                    headers.push(format!("# branch.oid {oid}"));
                    headers.push("# branch.head (detached)".to_owned());
                    HeadState {
                        kind: HeadKind::Detached,
                        ref_name: None,
                        oid: Some(oid.clone()),
                    }
                }
            };
            let up = if matches!(head, GenHead::Detached(_)) {
                None
            } else {
                upstream
            };
            if let Some((name, ahead, behind)) = &up {
                headers.push(format!("# branch.upstream origin/{name}"));
                headers.push(format!("# branch.ab +{ahead} -{behind}"));
            }
            if let Some(n) = stash {
                headers.push(format!("# stash {n}"));
            }
            records.sort_by(|a, b| {
                rank(a.kind)
                    .cmp(&rank(b.kind))
                    .then_with(|| a.path.cmp(&b.path))
            });
            let term = if nul { '\0' } else { '\n' };
            let mut bytes: Vec<u8> = headers
                .iter()
                .flat_map(|h| format!("{h}{term}").into_bytes())
                .collect();
            for r in &records {
                bytes.extend(render_porcelain_v2_entry(r, nul));
            }
            let expected = StatusV2Expectation {
                head: head_state,
                entries: records.iter().map(|r| r.entry.clone()).collect(),
                upstream: up.map(|(name, ahead, behind)| UpstreamStatus {
                    ref_name: ref_name(&format!("refs/remotes/origin/{name}")),
                    ahead,
                    behind,
                }),
                stash_count: stash,
            };
            StatusV2Output {
                bytes,
                nul,
                headers,
                records,
                expected,
            }
        })
        .boxed()
}

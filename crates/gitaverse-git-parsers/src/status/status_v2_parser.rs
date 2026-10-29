//! `git status --porcelain=v2 -z`. Port of `status/status-v2-parser.ts`.

use gitaverse_domain::{
    ConflictKind, HeadKind, HeadState, RefName, RepoRelativePath, RepositoryOperationState,
    StatusCode, StatusEntry, StatusModes, SubmoduleStatus, UntrackedMode, UpstreamStatus,
    WorkingTreeStatus,
};
use gitaverse_kernel::{AppError, Result};
use serde::Serialize;

use crate::internal::bytes::{NUL, SP, split_bytes};
use crate::internal::errors::{Near, parse_error};
use crate::internal::utf8::{decode_owned, decode_utf8, decode_utf8_checked};
use crate::internal::values::{oid_value, ref_name_value, rel_path_value};

const PARSER: &str = "status porcelain v2";

/// Options of [`StatusV2Parser::parse_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusV2Options {
    /// The `--untracked-files` mode the command ran with (echoed in the result).
    pub untracked_mode: UntrackedMode,
    /// Keep at most this many entries and report `truncated` (default: unlimited).
    pub max_entries: Option<usize>,
    /// Remote names, used to tell a remote-tracking upstream (`origin/main`) from a local one
    /// (`feature/x`) in `# branch.upstream`. Without them a name containing `/` is taken as
    /// remote-tracking.
    pub remotes: Option<Vec<String>>,
}

impl StatusV2Options {
    /// Options with `untracked_mode` and no limit or remote list.
    pub fn new(untracked_mode: UntrackedMode) -> Self {
        Self {
            untracked_mode,
            max_entries: None,
            remotes: None,
        }
    }
}

/// The status without the operation state (which
/// [`OperationStateReader`](crate::OperationStateReader) provides): `WorkingTreeStatus` minus
/// `operation`, serialised to the same JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusV2Result {
    /// HEAD.
    pub head: HeadState,
    /// The upstream and ahead/behind counts, when git reports them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamStatus>,
    /// Entries in git's order.
    pub entries: Vec<StatusEntry>,
    /// Number of stash entries (with `--show-stash`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stash_count: Option<u32>,
    /// The untracked-files mode the command ran with.
    pub untracked_mode: UntrackedMode,
    /// Entries were dropped beyond `max_entries`.
    pub truncated: bool,
}

impl StatusV2Result {
    /// The complete working tree status with `operation`.
    pub fn into_working_tree_status(
        self,
        operation: RepositoryOperationState,
    ) -> WorkingTreeStatus {
        WorkingTreeStatus {
            head: self.head,
            upstream: self.upstream,
            entries: self.entries,
            stash_count: self.stash_count,
            operation,
            untracked_mode: self.untracked_mode,
            truncated: self.truncated,
        }
    }
}

fn no_modes() -> StatusModes {
    StatusModes {
        head: "000000".into(),
        index: "000000".into(),
        worktree: "000000".into(),
    }
}

/// Unmerged `XY` pairs (git-status(1), "Short Format").
fn conflict_of(xy: &str) -> Option<ConflictKind> {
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

fn bad(reason: &str, record: usize, near: Option<Near<'_>>) -> AppError {
    parse_error(PARSER, reason, Some(record), near)
}

/// `^[0-7]{6}$`.
fn is_mode(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| (b'0'..=b'7').contains(&b))
}

/// Splits off the first `n` space-separated fields of `token`; the rest (a path) may contain
/// spaces.
fn split_fields(token: &[u8], n: usize) -> Option<(Vec<String>, &[u8])> {
    let mut fields = Vec::with_capacity(n);
    let mut rest = token;
    for _ in 0..n {
        let sp = memchr::memchr(SP, rest)?;
        fields.push(decode_owned(rest.get(..sp)?));
        rest = rest.get(sp + 1..)?;
    }
    Some((fields, rest))
}

fn field(f: &[String], i: usize) -> &str {
    f.get(i).map_or("", String::as_str)
}

fn status_pair(xy: &str, record: usize) -> Result<(StatusCode, StatusCode)> {
    let mut chars = xy.chars();
    match (
        chars.next().and_then(StatusCode::from_char),
        chars.next().and_then(StatusCode::from_char),
        chars.next(),
    ) {
        (Some(x), Some(y), None) => Ok((x, y)),
        _ => Err(bad("unknown XY status", record, Some(Near::Text(xy)))),
    }
}

fn submodule_field(sub: &str, record: usize) -> Result<Option<SubmoduleStatus>> {
    if sub == "N..." {
        return Ok(None);
    }
    let chars: Vec<char> = sub.chars().collect();
    match chars.as_slice() {
        ['S', c @ ('C' | '.'), m @ ('M' | '.'), u @ ('U' | '.')] => Ok(Some(SubmoduleStatus {
            commit_changed: *c == 'C',
            tracked_changes: *m == 'M',
            untracked_changes: *u == 'U',
        })),
        _ => Err(bad(
            "unknown submodule field",
            record,
            Some(Near::Text(sub)),
        )),
    }
}

fn modes_of(head: &str, index: &str, worktree: &str, record: usize) -> Result<StatusModes> {
    if !is_mode(head) || !is_mode(index) || !is_mode(worktree) {
        let near = format!("{head} {index} {worktree}");
        return Err(bad("invalid file mode", record, Some(Near::Text(&near))));
    }
    Ok(StatusModes {
        head: head.to_owned(),
        index: index.to_owned(),
        worktree: worktree.to_owned(),
    })
}

fn check_oids(oids: &[&str], record: usize) -> Result<()> {
    for o in oids {
        oid_value(PARSER, o, Some(record))?;
    }
    Ok(())
}

fn path_of(bytes: &[u8], record: usize) -> Result<(RepoRelativePath, bool)> {
    let d = decode_utf8_checked(bytes);
    let p = rel_path_value(PARSER, &d.text, Some(record))?;
    Ok((p, d.lossy))
}

/// `1 XY sub mH mI mW hH hI path` and `2 XY sub mH mI mW hH hI Xscore path` (+ origPath token).
fn changed_entry(
    token: &[u8],
    renamed: bool,
    orig: Option<&[u8]>,
    record: usize,
) -> Result<StatusEntry> {
    let Some((f, rest)) = split_fields(token, if renamed { 9 } else { 8 }) else {
        return Err(bad("too few fields", record, Some(Near::Bytes(token))));
    };
    let (index, worktree) = status_pair(field(&f, 1), record)?;
    let submodule = submodule_field(field(&f, 2), record)?;
    let modes = modes_of(field(&f, 3), field(&f, 4), field(&f, 5), record)?;
    check_oids(&[field(&f, 6), field(&f, 7)], record)?;
    if renamed {
        let score = field(&f, 8);
        let valid = score.split_at_checked(1).is_some_and(|(x, n)| {
            (x == "R" || x == "C")
                && (1..=3).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_digit())
        });
        if !valid {
            return Err(bad("invalid rename score", record, Some(Near::Text(score))));
        }
    }
    let (path, lossy) = path_of(rest, record)?;
    let mut entry = StatusEntry {
        path,
        orig_path: None,
        index,
        worktree,
        submodule,
        modes,
        conflict: None,
        path_lossy: lossy,
    };
    if renamed {
        let Some(orig) = orig else {
            return Err(bad("rename without original path", record, None));
        };
        let (o, o_lossy) = path_of(orig, record)?;
        entry.orig_path = Some(o);
        entry.path_lossy = lossy || o_lossy;
    }
    Ok(entry)
}

/// `u XY sub m1 m2 m3 mW h1 h2 h3 path`.
fn unmerged_entry(token: &[u8], record: usize) -> Result<StatusEntry> {
    let Some((f, rest)) = split_fields(token, 10) else {
        return Err(bad("too few fields", record, Some(Near::Bytes(token))));
    };
    let xy = field(&f, 1);
    let (index, worktree) = status_pair(xy, record)?;
    let Some(conflict) = conflict_of(xy) else {
        return Err(bad("not an unmerged XY pair", record, Some(Near::Text(xy))));
    };
    let submodule = submodule_field(field(&f, 2), record)?;
    let m1 = field(&f, 3);
    if !is_mode(m1) {
        return Err(bad("invalid file mode", record, Some(Near::Text(m1))));
    }
    // StatusModes has three slots: HEAD = stage 2 (ours), index = stage 3 (theirs), worktree.
    let modes = modes_of(field(&f, 4), field(&f, 5), field(&f, 6), record)?;
    check_oids(&[field(&f, 7), field(&f, 8), field(&f, 9)], record)?;
    let (path, lossy) = path_of(rest, record)?;
    Ok(StatusEntry {
        path,
        orig_path: None,
        index,
        worktree,
        submodule,
        modes,
        conflict: Some(conflict),
        path_lossy: lossy,
    })
}

#[derive(Debug, Default)]
struct Headers {
    oid: Option<String>,
    head: Option<String>,
    upstream: Option<String>,
    ab: Option<(u32, u32)>,
    stash: Option<u32>,
}

/// 1 or more ASCII digits as a count.
fn count(s: &str) -> Option<u32> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

fn header(text: &str, h: &mut Headers, record: usize) -> Result<()> {
    let body = text.get(2..).unwrap_or("");
    let (key, value) = body.split_once(' ').unwrap_or((body, ""));
    match key {
        "branch.oid" => h.oid = Some(value.to_owned()),
        "branch.head" => h.head = Some(value.to_owned()),
        "branch.upstream" => h.upstream = Some(value.to_owned()),
        "branch.ab" => {
            // `^\+(\d+) -(\d+)$`
            let ab = value
                .strip_prefix('+')
                .and_then(|v| v.split_once(" -"))
                .and_then(|(a, b)| Some((count(a)?, count(b)?)));
            let Some(ab) = ab else {
                return Err(bad(
                    "invalid branch.ab header",
                    record,
                    Some(Near::Text(text)),
                ));
            };
            h.ab = Some(ab);
        }
        "stash" => {
            let Some(n) = count(value) else {
                return Err(bad("invalid stash header", record, Some(Near::Text(text))));
            };
            h.stash = Some(n);
        }
        // Headers added by newer git versions are ignored (forward compatible).
        _ => {}
    }
    Ok(())
}

fn head_of(h: &Headers) -> Result<HeadState> {
    let (Some(oid), Some(head)) = (&h.oid, &h.head) else {
        return Err(parse_error(
            PARSER,
            "missing branch headers (run with --branch)",
            None,
            None,
        ));
    };
    if head == "(detached)" {
        return Ok(HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(oid_value(PARSER, oid, None)?),
        });
    }
    let ref_name = ref_name_value(PARSER, &format!("refs/heads/{head}"), None)?;
    if oid == "(initial)" {
        return Ok(HeadState {
            kind: HeadKind::Unborn,
            ref_name: Some(ref_name),
            oid: None,
        });
    }
    Ok(HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(ref_name),
        oid: Some(oid_value(PARSER, oid, None)?),
    })
}

fn upstream_ref(short: &str, remotes: Option<&[String]>) -> Result<RefName> {
    let is_remote = match remotes {
        None => short.contains('/'),
        Some(list) => list.iter().any(|r| {
            short
                .strip_prefix(r.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        }),
    };
    let full = if is_remote {
        format!("refs/remotes/{short}")
    } else {
        format!("refs/heads/{short}")
    };
    ref_name_value(PARSER, &full, None)
}

/// Parses `git status --porcelain=v2 -z --branch [--show-stash] --untracked-files=<mode>
/// [--ignored]` (Interpreter-lite over the porcelain v2 grammar).
///
/// Entries keep git's order. Paths are raw bytes in `-z` mode (never quoted); invalid UTF-8 is
/// decoded with U+FFFD and flagged by `path_lossy`. For unmerged (`u`) entries `modes.head` is
/// stage 2 (ours) and `modes.index` stage 3 (theirs); for `?`/`!` entries both codes are `?`/`!`
/// and the modes are `000000`. `upstream` is present when git reports ahead/behind counts (it
/// is omitted for a gone upstream). Unknown `#` headers are ignored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusV2Parser;

impl StatusV2Parser {
    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// Parses a complete status output.
    ///
    /// # Errors
    ///
    /// `ParseError` for an unknown entry kind, a malformed field, a missing rename source, or
    /// missing `# branch.*` headers.
    pub fn parse_all(&self, bytes: &[u8], opts: &StatusV2Options) -> Result<StatusV2Result> {
        let tokens = split_bytes(bytes, NUL);
        let max = opts.max_entries.unwrap_or(usize::MAX);
        let mut entries = Vec::new();
        let mut truncated = false;
        let mut headers = Headers::default();
        let mut i = 0;
        while let Some(&token) = tokens.get(i) {
            let (Some(&kind), Some(&SP)) = (token.first(), token.get(1)) else {
                if token.is_empty() {
                    return Err(bad("empty entry", i, None));
                }
                return Err(bad("unknown entry", i, Some(Near::Bytes(token))));
            };
            let entry = match kind {
                b'#' => {
                    header(&decode_utf8(token), &mut headers, i)?;
                    i += 1;
                    continue;
                }
                b'1' => changed_entry(token, false, None, i)?,
                b'2' => {
                    let orig = tokens.get(i + 1).copied();
                    let e = changed_entry(token, true, orig, i)?;
                    i += 1;
                    e
                }
                b'u' => unmerged_entry(token, i)?,
                b'?' | b'!' => {
                    let (path, lossy) = path_of(token.get(2..).unwrap_or(&[]), i)?;
                    let code = if kind == b'?' {
                        StatusCode::Untracked
                    } else {
                        StatusCode::Ignored
                    };
                    StatusEntry {
                        path,
                        orig_path: None,
                        index: code,
                        worktree: code,
                        submodule: None,
                        modes: no_modes(),
                        conflict: None,
                        path_lossy: lossy,
                    }
                }
                _ => return Err(bad("unknown entry kind", i, Some(Near::Bytes(token)))),
            };
            if entries.len() >= max {
                truncated = true;
            } else {
                entries.push(entry);
            }
            i += 1;
        }
        let head = head_of(&headers)?;
        let upstream = match (&headers.upstream, headers.ab) {
            (Some(short), Some((ahead, behind))) => Some(UpstreamStatus {
                ref_name: upstream_ref(short, opts.remotes.as_deref())?,
                ahead,
                behind,
            }),
            _ => None,
        };
        Ok(StatusV2Result {
            head,
            upstream,
            entries,
            stash_count: headers.stash,
            untracked_mode: opts.untracked_mode,
            truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::{OID_A, OID_B, OID_C, bytes, expect_parse_error, nul_join, oid, unwrap};

    fn branch_headers() -> Vec<String> {
        vec![format!("# branch.oid {OID_A}"), "# branch.head main".into()]
    }

    fn parse(input: &[u8]) -> Result<StatusV2Result> {
        StatusV2Parser::new().parse_all(input, &StatusV2Options::new(UntrackedMode::All))
    }

    fn parse_with(input: &[u8], opts: &StatusV2Options) -> Result<StatusV2Result> {
        StatusV2Parser::new().parse_all(input, opts)
    }

    fn with_headers<P: crate::test_util::Part>(entries: &[P]) -> Vec<u8> {
        bytes!(nul_join(&branch_headers()), nul_join(entries))
    }

    fn ordinary(xy: &str, path: &str) -> String {
        ordinary_with(xy, path, "N...", "100644 100644 100644")
    }

    fn ordinary_with(xy: &str, path: &str, sub: &str, modes: &str) -> String {
        format!("1 {xy} {sub} {modes} {OID_A} {OID_B} {path}")
    }

    fn modes(h: &str, i: &str, w: &str) -> StatusModes {
        StatusModes {
            head: h.into(),
            index: i.into(),
            worktree: w.into(),
        }
    }

    fn rel(s: &str) -> RepoRelativePath {
        RepoRelativePath::parse(s).unwrap()
    }

    fn rn(s: &str) -> RefName {
        RefName::parse(s).unwrap()
    }

    fn plain_entry(path: &str, code: StatusCode) -> StatusEntry {
        StatusEntry {
            path: rel(path),
            orig_path: None,
            index: code,
            worktree: code,
            submodule: None,
            modes: no_modes(),
            conflict: None,
            path_lossy: false,
        }
    }

    #[test]
    fn parses_a_clean_branch() {
        assert_eq!(
            unwrap(parse(&with_headers::<&str>(&[]))),
            StatusV2Result {
                head: HeadState {
                    kind: HeadKind::Branch,
                    ref_name: Some(rn("refs/heads/main")),
                    oid: Some(oid(OID_A)),
                },
                upstream: None,
                entries: vec![],
                stash_count: None,
                untracked_mode: UntrackedMode::All,
                truncated: false,
            }
        );
    }

    #[test]
    fn parses_unborn_and_detached_heads() {
        assert_eq!(
            unwrap(parse(&nul_join(&[
                "# branch.oid (initial)",
                "# branch.head main"
            ])))
            .head,
            HeadState {
                kind: HeadKind::Unborn,
                ref_name: Some(rn("refs/heads/main")),
                oid: None
            }
        );
        assert_eq!(
            unwrap(parse(&nul_join(&[
                format!("# branch.oid {OID_B}"),
                "# branch.head (detached)".into()
            ])))
            .head,
            HeadState {
                kind: HeadKind::Detached,
                ref_name: None,
                oid: Some(oid(OID_B))
            }
        );
    }

    #[test]
    fn reads_upstream_ahead_behind_and_the_stash_count() {
        let r = unwrap(parse(&with_headers(&[
            "# branch.upstream origin/main",
            "# branch.ab +3 -1",
            "# stash 4",
        ])));
        assert_eq!(
            r.upstream,
            Some(UpstreamStatus {
                ref_name: rn("refs/remotes/origin/main"),
                ahead: 3,
                behind: 1
            })
        );
        assert_eq!(r.stash_count, Some(4));
    }

    #[test]
    fn omits_the_upstream_when_git_reports_no_ahead_behind_gone_upstream() {
        let r = unwrap(parse(&with_headers(&["# branch.upstream origin/gone"])));
        assert_eq!(r.upstream, None);
    }

    #[test]
    fn uses_the_remote_list_to_tell_remote_tracking_from_local_upstreams() {
        let opts = |remotes: &[&str]| StatusV2Options {
            remotes: Some(remotes.iter().map(|r| (*r).to_owned()).collect()),
            ..StatusV2Options::new(UntrackedMode::All)
        };
        let local = unwrap(parse_with(
            &with_headers(&["# branch.upstream feature/x", "# branch.ab +0 -0"]),
            &opts(&["origin"]),
        ));
        assert_eq!(local.upstream.unwrap().ref_name, rn("refs/heads/feature/x"));
        let remote = unwrap(parse_with(
            &with_headers(&["# branch.upstream my/remote/main", "# branch.ab +0 -0"]),
            &opts(&["origin", "my/remote"]),
        ));
        assert_eq!(
            remote.upstream.unwrap().ref_name,
            rn("refs/remotes/my/remote/main")
        );
        let guessed = unwrap(parse(&with_headers(&[
            "# branch.upstream main",
            "# branch.ab +0 -0",
        ])));
        assert_eq!(guessed.upstream.unwrap().ref_name, rn("refs/heads/main"));
    }

    #[test]
    fn ignores_unknown_headers_forward_compatible() {
        let r = unwrap(parse(&with_headers(&["# branch.future thing", "# lonely"])));
        assert_empty(&r.entries);
    }

    #[test]
    fn parses_ordinary_entries_of_every_xy_kind() {
        let r = unwrap(parse(&with_headers(&[
            ordinary("M.", "staged.txt"),
            ordinary(".M", "dir/with space.txt"),
            ordinary_with("A.", "new.txt", "N...", "000000 100644 100644"),
            ordinary_with(".D", "gone.txt", "N...", "100644 100644 000000"),
            ordinary_with(".T", "link", "N...", "100644 100644 120000"),
            ordinary("MM", "both.txt"),
        ])));
        let view: Vec<_> = r
            .entries
            .iter()
            .map(|e| (e.index.as_char(), e.worktree.as_char(), e.path.to_string()))
            .collect();
        assert_eq!(
            view,
            [
                ('M', '.', "staged.txt".into()),
                ('.', 'M', "dir/with space.txt".into()),
                ('A', '.', "new.txt".into()),
                ('.', 'D', "gone.txt".into()),
                ('.', 'T', "link".into()),
                ('M', 'M', "both.txt".into()),
            ]
        );
        assert_eq!(r.entries[2].modes, modes("000000", "100644", "100644"));
        assert_eq!(
            r.entries[0],
            StatusEntry {
                path: rel("staged.txt"),
                orig_path: None,
                index: StatusCode::Modified,
                worktree: StatusCode::Unmodified,
                submodule: None,
                modes: modes("100644", "100644", "100644"),
                conflict: None,
                path_lossy: false,
            }
        );
    }

    #[test]
    fn parses_submodule_fields() {
        let m = "160000 160000 160000";
        let r = unwrap(parse(&with_headers(&[
            ordinary_with(".M", "sub1", "SC..", m),
            ordinary_with(".M", "sub2", "S.MU", m),
            ordinary_with(".M", "sub3", "S...", m),
        ])));
        let subs: Vec<_> = r.entries.iter().map(|e| e.submodule).collect();
        let s = |c, m, u| {
            Some(SubmoduleStatus {
                commit_changed: c,
                tracked_changes: m,
                untracked_changes: u,
            })
        };
        assert_eq!(
            subs,
            [
                s(true, false, false),
                s(false, true, true),
                s(false, false, false)
            ]
        );
    }

    #[test]
    fn parses_renames_and_copies_with_their_source_path_token() {
        let r = unwrap(parse(&with_headers(&[
            format!("2 R. N... 100644 100644 100644 {OID_A} {OID_A} R087 new name.txt"),
            "old name.txt".into(),
            format!("2 C. N... 100644 100644 100644 {OID_A} {OID_A} C100 copy.txt"),
            "orig.txt".into(),
        ])));
        let view: Vec<_> = r
            .entries
            .iter()
            .map(|e| {
                (
                    e.index.as_char(),
                    e.path.to_string(),
                    e.orig_path.as_ref().map(ToString::to_string),
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ('R', "new name.txt".into(), Some("old name.txt".into())),
                ('C', "copy.txt".into(), Some("orig.txt".into())),
            ]
        );
    }

    #[test]
    fn parses_unmerged_pairs() {
        let cases = [
            ("DD", ConflictKind::BothDeleted),
            ("AU", ConflictKind::AddedByUs),
            ("UD", ConflictKind::DeletedByThem),
            ("UA", ConflictKind::AddedByThem),
            ("DU", ConflictKind::DeletedByUs),
            ("AA", ConflictKind::BothAdded),
            ("UU", ConflictKind::BothModified),
        ];
        for (xy, conflict) in cases {
            let e = unwrap(parse(&with_headers(&[format!(
                "u {xy} N... 100644 100755 100644 100644 {OID_A} {OID_B} {OID_C} conflict file.txt"
            )])))
            .entries
            .remove(0);
            let mut c = xy.chars();
            assert_eq!(
                e,
                StatusEntry {
                    path: rel("conflict file.txt"),
                    orig_path: None,
                    index: StatusCode::from_char(c.next().unwrap()).unwrap(),
                    worktree: StatusCode::from_char(c.next().unwrap()).unwrap(),
                    submodule: None,
                    modes: modes("100755", "100644", "100644"),
                    conflict: Some(conflict),
                    path_lossy: false,
                }
            );
        }
    }

    #[test]
    fn parses_untracked_and_ignored_entries() {
        let r = unwrap(parse(&with_headers(&[
            "? untracked file.txt",
            "! build/out.o",
            "? dir/",
        ])));
        assert_eq!(
            r.entries,
            [
                plain_entry("untracked file.txt", StatusCode::Untracked),
                plain_entry("build/out.o", StatusCode::Ignored),
                plain_entry("dir", StatusCode::Untracked),
            ]
        );
    }

    #[test]
    fn keeps_paths_with_lf_tab_quotes_backslashes_and_unicode_verbatim_z() {
        let names = [
            "line\nbreak.txt",
            "tab\there",
            "say \"hi\"",
            "back\\slash",
            "日本語/ファイル.md",
            "emoji 😀",
        ];
        let entries: Vec<String> = names.iter().map(|n| ordinary(".M", n)).collect();
        let r = unwrap(parse(&with_headers(&entries)));
        let paths: Vec<_> = r.entries.iter().map(|e| e.path.to_string()).collect();
        assert_eq!(paths, names);
    }

    #[test]
    fn flags_paths_that_are_not_valid_utf_8() {
        let input = bytes!(
            nul_join(&branch_headers()),
            "? bad",
            [0xff],
            ".txt",
            [0],
            format!("2 R. N... 100644 100644 100644 {OID_A} {OID_A} R100 good.txt"),
            [0],
            "old",
            [0xfe],
            [0]
        );
        let r = unwrap(parse(&input));
        let view: Vec<_> = r
            .entries
            .iter()
            .map(|e| (e.path.to_string(), e.path_lossy))
            .collect();
        assert_eq!(
            view,
            [
                ("bad\u{fffd}.txt".to_owned(), true),
                ("good.txt".to_owned(), true)
            ]
        );
    }

    #[test]
    fn truncates_at_max_entries() {
        let opts = StatusV2Options {
            max_entries: Some(2),
            ..StatusV2Options::new(UntrackedMode::All)
        };
        let r = unwrap(parse_with(&with_headers(&["? a", "? b", "? c"]), &opts));
        let paths: Vec<_> = r.entries.iter().map(|e| e.path.to_string()).collect();
        assert_eq!(paths, ["a", "b"]);
        assert!(r.truncated);
        assert!(!unwrap(parse_with(&with_headers(&["? a", "? b"]), &opts)).truncated);
    }

    #[test]
    fn echoes_the_untracked_mode() {
        let r = unwrap(parse_with(
            &with_headers::<&str>(&[]),
            &StatusV2Options::new(UntrackedMode::No),
        ));
        assert_eq!(r.untracked_mode, UntrackedMode::No);
    }

    #[test]
    fn accepts_output_without_a_trailing_nul() {
        let r = unwrap(parse(&bytes!(with_headers::<&str>(&[]), "? last")));
        assert_eq!(r.entries[0].path.as_str(), "last");
    }

    #[test]
    fn rejects_malformed_output() {
        let w = |e: &str| with_headers(&[e]);
        let unmerged = |rest: &str| w(&format!("u {rest}"));
        let cases: Vec<(&str, Vec<u8>, &str)> = vec![
            (
                "missing branch headers",
                nul_join(&["? x"]),
                "branch headers",
            ),
            (
                "a missing branch.head",
                nul_join(&[format!("# branch.oid {OID_A}")]),
                "branch headers",
            ),
            (
                "an empty token",
                bytes!(with_headers::<&str>(&[]), [0]),
                "empty entry",
            ),
            ("an unknown entry kind", w("x foo"), "unknown entry"),
            ("an entry without a space", w("1"), "unknown entry"),
            ("an unknown XY", w(&ordinary("ZZ", "a")), "XY"),
            ("a one-letter XY", w(&ordinary("M", "a")), "XY|mode"),
            (
                "a bad submodule field",
                w(&ordinary_with(".M", "a", "S?..", "100644 100644 100644")),
                "submodule",
            ),
            (
                "a short submodule field",
                w(&ordinary_with(".M", "a", "SC.", "100644 100644 100644")),
                "submodule|mode",
            ),
            (
                "a submodule field without S",
                w(&ordinary_with(".M", "a", "XC..", "100644 100644 100644")),
                "submodule",
            ),
            (
                "a bad mode",
                w(&ordinary_with(".M", "a", "N...", "100644 10064x 100644")),
                "mode",
            ),
            (
                "a bad oid",
                w(&format!("1 .M N... 100644 100644 100644 zz {OID_B} a")),
                "object id",
            ),
            ("too few fields", w("1 .M N... 100644"), "too few fields"),
            (
                "a rename without source",
                w(&format!(
                    "2 R. N... 100644 100644 100644 {OID_A} {OID_A} R100 a"
                )),
                "original path",
            ),
            (
                "a bad rename score",
                with_headers(&[
                    format!("2 R. N... 100644 100644 100644 {OID_A} {OID_A} X100 a"),
                    "b".into(),
                ]),
                "score",
            ),
            ("an invalid path", w(&ordinary(".M", "../escape")), "path"),
            (
                "an invalid rename source",
                with_headers(&[
                    format!("2 R. N... 100644 100644 100644 {OID_A} {OID_A} R100 a"),
                    "/abs".into(),
                ]),
                "path",
            ),
            ("an invalid untracked path", w("? ../x"), "path"),
            (
                "a too short unmerged entry",
                w("u UU N... 100644"),
                "too few fields",
            ),
            (
                "a non-conflict unmerged XY",
                unmerged(&format!(
                    "MM N... 100644 100644 100644 100644 {OID_A} {OID_B} {OID_C} f"
                )),
                "unmerged",
            ),
            (
                "an unknown unmerged XY",
                unmerged(&format!(
                    "Q! N... 100644 100644 100644 100644 {OID_A} {OID_B} {OID_C} f"
                )),
                "XY",
            ),
            (
                "a bad stage-1 mode",
                unmerged(&format!(
                    "UU N... 1x0644 100644 100644 100644 {OID_A} {OID_B} {OID_C} f"
                )),
                "mode",
            ),
            (
                "a bad stage mode",
                unmerged(&format!(
                    "UU N... 100644 1x0644 100644 100644 {OID_A} {OID_B} {OID_C} f"
                )),
                "mode",
            ),
            (
                "a bad unmerged submodule field",
                unmerged(&format!(
                    "UU S??? 100644 100644 100644 100644 {OID_A} {OID_B} {OID_C} f"
                )),
                "submodule",
            ),
            (
                "a bad unmerged oid",
                unmerged(&format!(
                    "UU N... 100644 100644 100644 100644 {OID_A} zz {OID_C} f"
                )),
                "object id",
            ),
            (
                "an invalid unmerged path",
                unmerged(&format!(
                    "UU N... 100644 100644 100644 100644 {OID_A} {OID_B} {OID_C} /f"
                )),
                "path",
            ),
            ("a bad branch.ab", w("# branch.ab 3 1"), "branch.ab"),
            ("a bad stash header", w("# stash many"), "stash"),
            ("a signed stash count", w("# stash +3"), "stash"),
            (
                "a bad detached oid",
                nul_join(&["# branch.oid nope", "# branch.head (detached)"]),
                "object id",
            ),
            (
                "a bad branch oid",
                nul_join(&["# branch.oid nope", "# branch.head main"]),
                "object id",
            ),
            (
                "a bad branch name",
                nul_join(&[format!("# branch.oid {OID_A}"), "# branch.head a..b".into()]),
                "ref name",
            ),
            (
                "a bad upstream name",
                with_headers(&["# branch.upstream a..b", "# branch.ab +0 -0"]),
                "ref name",
            ),
        ];
        for (what, input, reason) in cases {
            let r = parse(&input);
            assert!(r.is_err(), "{what}");
            expect_parse_error(r, reason);
        }
    }
}

//! `git diff --raw -z --numstat`. Port of `diff/diff-raw-parser.ts`.

use gitaverse_domain::{DiffStatus, FileDiffSummary, RepoRelativePath};
use gitaverse_kernel::{AppError, Result};

use crate::internal::bytes::{NUL, TAB, split_bytes};
use crate::internal::errors::{Near, parse_error};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::rel_path_value;

const PARSER: &str = "diff raw";
const SUBMODULE_MODE: &str = "160000";
const NO_MODE: &str = "000000";

#[derive(Debug)]
struct RawEntry {
    status: DiffStatus,
    score: Option<u8>,
    mode_old: String,
    mode_new: String,
    orig_path: Option<RepoRelativePath>,
    path: RepoRelativePath,
}

#[derive(Debug)]
struct NumstatEntry {
    path: RepoRelativePath,
    counts: Option<(u32, u32)>,
}

fn bad(reason: &str, record: usize, near: Option<Near<'_>>) -> AppError {
    parse_error(PARSER, reason, Some(record), near)
}

fn path(token: Option<&&[u8]>, record: usize) -> Result<RepoRelativePath> {
    let Some(token) = token else {
        return Err(bad("missing path", record, None));
    };
    rel_path_value(PARSER, &decode_utf8(token), Some(record))
}

fn is_mode(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| (b'0'..=b'7').contains(&b))
}

fn is_abbrev_oid(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `^:([0-7]{6}) ([0-7]{6}) ([0-9a-f]{4,64}) ([0-9a-f]{4,64}) ([ACDMRTUX])(\d{0,3})$`:
/// old mode, new mode, status and score.
fn raw_header(text: &str) -> Option<(String, String, DiffStatus, Option<u8>)> {
    let mut parts = text.strip_prefix(':')?.split(' ');
    let (mode_old, mode_new, oid_old, oid_new, status) = (
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    );
    if parts.next().is_some()
        || !is_mode(mode_old)
        || !is_mode(mode_new)
        || !is_abbrev_oid(oid_old)
        || !is_abbrev_oid(oid_new)
    {
        return None;
    }
    let (letter, score) = status.split_at_checked(1)?;
    let status = match letter {
        "A" | "C" | "D" | "M" | "R" | "T" | "U" | "X" => {
            DiffStatus::from_char(letter.chars().next()?)?
        }
        _ => return None,
    };
    if score.len() > 3 || !score.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let score = if score.is_empty() {
        None
    } else {
        Some(score.parse::<u8>().ok()?)
    };
    Some((mode_old.to_owned(), mode_new.to_owned(), status, score))
}

/// A numstat count: `-` (binary) or digits.
enum Count {
    Binary,
    Lines(u32),
}

fn numstat_count(s: &str) -> Option<Count> {
    if s == "-" {
        return Some(Count::Binary);
    }
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().map(Count::Lines)
}

fn to_summary(raw: RawEntry, num: Option<NumstatEntry>) -> FileDiffSummary {
    let submodule = raw.mode_old == SUBMODULE_MODE || raw.mode_new == SUBMODULE_MODE;
    let renamed = matches!(raw.status, DiffStatus::Renamed | DiffStatus::Copied);
    let counts = num.as_ref().and_then(|n| n.counts);
    FileDiffSummary {
        path: raw.path,
        orig_path: raw.orig_path,
        status: raw.status,
        similarity: if renamed { raw.score } else { None },
        additions: counts.map(|c| c.0),
        deletions: counts.map(|c| c.1),
        binary: num.is_some_and(|n| n.counts.is_none()),
        mode_old: (raw.mode_old != NO_MODE).then_some(raw.mode_old),
        mode_new: (raw.mode_new != NO_MODE).then_some(raw.mode_new),
        submodule: submodule.then_some(true),
    }
}

/// Parses the combined output of `git diff --raw -z --numstat` (any diff form: `diff A B`,
/// `diff --cached`, `diff-tree -r A B`): the raw section (`:mOld mNew oOld oNew S[score]` then
/// one path, or two for renames/copies) followed by the numstat section (`added TAB deleted TAB
/// path`, or `TAB` then old and new path for renames). git flushes the same file-pair queue once
/// per format, so numstat entries correspond to raw entries one to one and in order; they are
/// paired by position (a path may occur twice, e.g. `U` and `M` during a conflict) and the paths
/// must agree. `-` counts mean binary. Output without a numstat section is accepted.
///
/// Merge `--cc`/`-c` output (`::` headers) is not supported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffRawParser;

impl DiffRawParser {
    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// The files in git's order.
    ///
    /// # Errors
    ///
    /// `ParseError` for malformed entries, combined diff headers, a numstat count that differs
    /// from the raw count, or a numstat path that does not match its raw entry.
    pub fn parse_all(&self, bytes: &[u8]) -> Result<Vec<FileDiffSummary>> {
        let tokens = split_bytes(bytes, NUL);
        let mut raws = Vec::new();
        let mut i = 0;
        while let Some(token) = tokens.get(i) {
            if token.first() != Some(&b':') {
                break;
            }
            let text = decode_utf8(token);
            if text.starts_with("::") {
                return Err(bad(
                    "combined diff output is not supported",
                    i,
                    Some(Near::Text(&text)),
                ));
            }
            let Some((mode_old, mode_new, status, score)) = raw_header(&text) else {
                return Err(bad("malformed raw entry", i, Some(Near::Text(&text))));
            };
            i += 1;
            let first = path(tokens.get(i), i)?;
            let mut entry = RawEntry {
                status,
                score,
                mode_old,
                mode_new,
                orig_path: None,
                path: first,
            };
            if matches!(status, DiffStatus::Renamed | DiffStatus::Copied) {
                i += 1;
                let second = path(tokens.get(i), i)?;
                entry.orig_path = Some(std::mem::replace(&mut entry.path, second));
            }
            raws.push(entry);
            i += 1;
        }
        let mut nums = Vec::new();
        while let Some(token) = tokens.get(i) {
            let first_tab = memchr::memchr(TAB, token);
            let second_tab = first_tab.and_then(|f| {
                memchr::memchr(TAB, token.get(f + 1..).unwrap_or(&[])).map(|s| f + 1 + s)
            });
            let counts = match (first_tab, second_tab) {
                (Some(f), Some(_)) => {
                    let added = decode_utf8(token.get(..f).unwrap_or(&[])).into_owned();
                    let deleted_end = second_tab.unwrap_or(f);
                    let deleted = decode_utf8(token.get(f + 1..deleted_end).unwrap_or(&[]));
                    numstat_count(&added).zip(numstat_count(&deleted))
                }
                _ => None,
            };
            let (Some((added, deleted)), Some(second)) = (counts, second_tab) else {
                return Err(bad("malformed numstat entry", i, Some(Near::Bytes(token))));
            };
            let p = if second == token.len() - 1 {
                // Rename/copy: old and new paths follow as separate tokens.
                i += 2;
                path(tokens.get(i), i)?
            } else {
                let rest: &[u8] = token.get(second + 1..).unwrap_or(&[]);
                path(Some(&rest), i)?
            };
            let counts = match (added, deleted) {
                (Count::Lines(a), Count::Lines(d)) => Some((a, d)),
                _ => None,
            };
            nums.push(NumstatEntry { path: p, counts });
            i += 1;
        }
        if !nums.is_empty() && nums.len() != raws.len() {
            return Err(bad(
                &format!(
                    "numstat count {} differs from raw count {}",
                    nums.len(),
                    raws.len()
                ),
                i,
                None,
            ));
        }
        let mut nums = nums.into_iter();
        let mut out = Vec::with_capacity(raws.len());
        for (k, raw) in raws.into_iter().enumerate() {
            let num = nums.next();
            if let Some(n) = &num
                && n.path != raw.path
            {
                return Err(bad(
                    "numstat path does not match its raw entry",
                    k,
                    Some(Near::Text(n.path.as_str())),
                ));
            }
            out.push(to_summary(raw, num));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::{bytes, expect_parse_error, nul_join, nul_terminated, unwrap};

    fn parse(input: &[u8]) -> Result<Vec<FileDiffSummary>> {
        DiffRawParser::new().parse_all(input)
    }

    fn raw(m_old: &str, m_new: &str, status: &str) -> String {
        format!(":{m_old} {m_new} 1234567 89abcde {status}")
    }

    fn rel(s: &str) -> RepoRelativePath {
        RepoRelativePath::parse(s).unwrap()
    }

    fn summary(path: &str, status: DiffStatus) -> FileDiffSummary {
        FileDiffSummary {
            path: rel(path),
            orig_path: None,
            status,
            similarity: None,
            additions: None,
            deletions: None,
            binary: false,
            mode_old: None,
            mode_new: None,
            submodule: None,
        }
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&unwrap(parse(b"")));
    }

    #[test]
    fn combines_raw_entries_with_numstat_counts() {
        let input = nul_join(&[
            raw("100644", "100644", "M"),
            "src/file name.txt".into(),
            raw("000000", "100755", "A"),
            "new.sh".into(),
            raw("100644", "000000", "D"),
            "gone.txt".into(),
            "3\t1\tsrc/file name.txt".into(),
            "10\t0\tnew.sh".into(),
            "0\t42\tgone.txt".into(),
        ]);
        assert_eq!(
            unwrap(parse(&input)),
            [
                FileDiffSummary {
                    additions: Some(3),
                    deletions: Some(1),
                    mode_old: Some("100644".into()),
                    mode_new: Some("100644".into()),
                    ..summary("src/file name.txt", DiffStatus::Modified)
                },
                FileDiffSummary {
                    additions: Some(10),
                    deletions: Some(0),
                    mode_new: Some("100755".into()),
                    ..summary("new.sh", DiffStatus::Added)
                },
                FileDiffSummary {
                    additions: Some(0),
                    deletions: Some(42),
                    mode_old: Some("100644".into()),
                    ..summary("gone.txt", DiffStatus::Deleted)
                },
            ]
        );
    }

    #[test]
    fn parses_renames_and_copies_with_similarity_and_numstat_path_pairs() {
        let input = nul_join(&[
            raw("100644", "100644", "R087"),
            "old.txt".into(),
            "new.txt".into(),
            raw("100644", "100644", "C100"),
            "src.txt".into(),
            "copy.txt".into(),
            "2\t1\t".into(),
            "old.txt".into(),
            "new.txt".into(),
            "0\t0\t".into(),
            "src.txt".into(),
            "copy.txt".into(),
        ]);
        let m = |s: &str| Some(s.to_owned());
        assert_eq!(
            unwrap(parse(&input)),
            [
                FileDiffSummary {
                    orig_path: Some(rel("old.txt")),
                    similarity: Some(87),
                    additions: Some(2),
                    deletions: Some(1),
                    mode_old: m("100644"),
                    mode_new: m("100644"),
                    ..summary("new.txt", DiffStatus::Renamed)
                },
                FileDiffSummary {
                    orig_path: Some(rel("src.txt")),
                    similarity: Some(100),
                    additions: Some(0),
                    deletions: Some(0),
                    mode_old: m("100644"),
                    mode_new: m("100644"),
                    ..summary("copy.txt", DiffStatus::Copied)
                },
            ]
        );
    }

    #[test]
    fn marks_binary_files_from_dash_counts() {
        let r = unwrap(parse(&nul_join(&[
            raw("100644", "100644", "M"),
            "img.png".into(),
            "-\t-\timg.png".into(),
        ])));
        assert_eq!(
            r,
            [FileDiffSummary {
                binary: true,
                mode_old: Some("100644".into()),
                mode_new: Some("100644".into()),
                ..summary("img.png", DiffStatus::Modified)
            }]
        );
    }

    #[test]
    fn flags_submodules_type_changes_unmerged_entries_and_dissimilarity_scores() {
        let r = unwrap(parse(&nul_join(&[
            raw("160000", "160000", "M"),
            "vendor/lib".into(),
            raw("100644", "120000", "T"),
            "link".into(),
            raw("000000", "000000", "U"),
            "conflict.txt".into(),
            raw("100644", "100644", "M070"),
            "rewritten.txt".into(),
            "1\t1\tvendor/lib".into(),
            "1\t1\tlink".into(),
            "0\t0\tconflict.txt".into(),
            "9\t7\trewritten.txt".into(),
        ])));
        let view: Vec<_> = r
            .iter()
            .map(|f| {
                (
                    f.path.to_string(),
                    f.status,
                    f.submodule,
                    f.similarity,
                    f.mode_old.clone(),
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                (
                    "vendor/lib".into(),
                    DiffStatus::Modified,
                    Some(true),
                    None,
                    Some("160000".into())
                ),
                (
                    "link".into(),
                    DiffStatus::TypeChanged,
                    None,
                    None,
                    Some("100644".into())
                ),
                (
                    "conflict.txt".into(),
                    DiffStatus::Unmerged,
                    None,
                    None,
                    None
                ),
                (
                    "rewritten.txt".into(),
                    DiffStatus::Modified,
                    None,
                    None,
                    Some("100644".into())
                ),
            ]
        );
    }

    #[test]
    fn keeps_raw_paths_with_lf_tab_and_unicode_z_output_is_never_quoted() {
        let names = ["a\nb", "tab\tname", "日本語 ファイル"];
        let mut tokens = Vec::new();
        for n in names {
            tokens.push(raw("100644", "100644", "M"));
            tokens.push(n.to_owned());
        }
        for n in names {
            tokens.push(format!("1\t1\t{n}"));
        }
        let r = unwrap(parse(&nul_join(&tokens)));
        let view: Vec<_> = r
            .iter()
            .map(|f| (f.path.to_string(), f.additions))
            .collect();
        let expected: Vec<_> = names.iter().map(|n| ((*n).to_owned(), Some(1))).collect();
        assert_eq!(view, expected);
    }

    #[test]
    fn pairs_numstat_entries_with_raw_entries_by_position_so_a_path_may_occur_twice() {
        // `git diff --raw -z --numstat` in a worktree with a conflicted file (git 2.43).
        let input = nul_terminated!(
            ":000000 100644 0000000 0000000 U",
            "conflict.txt",
            ":100644 100644 28cc148 0000000 M",
            "conflict.txt",
            "0\t0\tconflict.txt",
            "4\t0\tconflict.txt",
        );
        let view: Vec<_> = unwrap(parse(&input))
            .iter()
            .map(|f| (f.status, f.additions, f.deletions))
            .collect();
        assert_eq!(
            view,
            [
                (DiffStatus::Unmerged, Some(0), Some(0)),
                (DiffStatus::Modified, Some(4), Some(0))
            ]
        );
    }

    #[test]
    fn accepts_sha256_ids_and_output_without_numstat() {
        let input = nul_join(&[
            format!(":100644 100644 {} {} M", "a".repeat(64), "b".repeat(64)),
            "x".into(),
        ]);
        assert_eq!(
            unwrap(parse(&input)),
            [FileDiffSummary {
                mode_old: Some("100644".into()),
                mode_new: Some("100644".into()),
                ..summary("x", DiffStatus::Modified)
            }]
        );
    }

    #[test]
    fn rejects_malformed_output() {
        let m = || raw("100644", "100644", "M");
        let cases: Vec<(&str, Vec<u8>, &str)> = vec![
            (
                "combined diff headers",
                nul_terminated!("::100644 100644 100644 1234567 1234567 89abcde MM", "x"),
                "combined",
            ),
            (
                "a malformed raw header",
                nul_terminated!(":100644 100644 zz 89abcde M", "x"),
                "malformed raw",
            ),
            (
                "a five-digit old mode",
                nul_terminated!(":10064 100644 1234567 89abcde M", "x"),
                "malformed raw",
            ),
            (
                "a five-digit new mode",
                nul_terminated!(":100644 10064 1234567 89abcde M", "x"),
                "malformed raw",
            ),
            (
                "an old id shorter than 4 digits",
                nul_terminated!(":100644 100644 123 89abcde M", "x"),
                "malformed raw",
            ),
            (
                "a new id shorter than 4 digits",
                nul_terminated!(":100644 100644 1234567 89a M", "x"),
                "malformed raw",
            ),
            (
                "a sixth header field",
                nul_terminated!(":100644 100644 1234567 89abcde M extra", "x"),
                "malformed raw",
            ),
            (
                "a four-digit score",
                nul_terminated!(raw("100644", "100644", "R0100"), "a", "b"),
                "malformed raw",
            ),
            (
                "a signed numstat count",
                nul_terminated!(m(), "x", "+1\t1\tx"),
                "numstat",
            ),
            (
                "an unknown status letter",
                nul_terminated!(raw("100644", "100644", "Q"), "x"),
                "malformed raw",
            ),
            (
                "a raw entry without a path",
                nul_terminated!(m()),
                "missing path",
            ),
            (
                "a rename without its target",
                nul_terminated!(raw("100644", "100644", "R100"), "old"),
                "missing path",
            ),
            ("an invalid path", nul_terminated!(m(), "../x"), "path"),
            (
                "an invalid rename target",
                nul_terminated!(raw("100644", "100644", "R100"), "a", "/b"),
                "path",
            ),
            (
                "a malformed numstat entry",
                nul_terminated!(m(), "x", "one\ttwo\tx"),
                "numstat",
            ),
            (
                "a numstat entry without tabs",
                nul_terminated!(m(), "x", "garbage"),
                "numstat",
            ),
            (
                "a numstat rename without paths",
                nul_terminated!(m(), "x", "1\t1\t"),
                "missing path",
            ),
            (
                "a numstat path that differs from its raw entry",
                nul_terminated!(m(), "x", "1\t1\ty"),
                "does not match",
            ),
            (
                "fewer numstat entries than raw entries",
                nul_terminated!(m(), "x", m(), "y", "1\t1\tx"),
                "numstat count 1 differs from raw count 2",
            ),
            (
                "more numstat entries than raw entries",
                nul_terminated!(m(), "x", "1\t1\tx", "2\t2\tx"),
                "numstat count 2 differs from raw count 1",
            ),
            (
                "an invalid numstat path",
                nul_terminated!(m(), "x", bytes!("1\t1\t/abs")),
                "path",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(parse(&input), reason);
        }
    }
}

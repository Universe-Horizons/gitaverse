//! `git ls-tree -z [--long]`. Port of `objects/ls-tree-parser.ts`.

use gitaverse_domain::{TreeEntry, TreeEntryType};
use gitaverse_kernel::Result;

use crate::internal::bytes::{DelimiterSplitter, NUL, TAB};
use crate::internal::errors::{Near, parse_error};
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::{oid_value, rel_path_value};

const PARSER: &str = "ls-tree";

/// `^([0-7]{6}) (blob|tree|commit) ([0-9a-f]{40}|[0-9a-f]{64})(?: +(-|\d+))?$`: mode, type, id
/// and the `--long` size (`None` for `-` or when absent).
fn meta(head: &str) -> Option<(&str, TreeEntryType, &str, Option<u64>)> {
    let (mode, rest) = head.split_once(' ')?;
    let (kind, rest) = rest.split_once(' ')?;
    let (oid, size_part) = match rest.split_once(' ') {
        Some((oid, size)) => (oid, Some(size)),
        None => (rest, None),
    };
    if mode.len() != 6 || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return None;
    }
    let kind = match kind {
        "blob" => TreeEntryType::Blob,
        "tree" => TreeEntryType::Tree,
        "commit" => TreeEntryType::Commit,
        _ => return None,
    };
    if !(oid.len() == 40 || oid.len() == 64)
        || !oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let size = match size_part {
        None => None,
        Some(padded) => {
            // ` +(-|\d+)`: the separating space is consumed above; more may pad the size.
            let s = padded.trim_start_matches(' ');
            if s == "-" {
                None
            } else if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
                Some(s.parse().ok()?)
            } else {
                return None;
            }
        }
    };
    Some((mode, kind, oid, size))
}

fn to_entry(token: &[u8], record: usize) -> Result<TreeEntry> {
    let Some(tab) = memchr::memchr(TAB, token) else {
        return Err(parse_error(
            PARSER,
            "entry without a TAB",
            Some(record),
            Some(Near::Bytes(token)),
        ));
    };
    let head = decode_utf8(token.get(..tab).unwrap_or(&[]));
    let Some((mode, entry_type, oid_text, size)) = meta(&head) else {
        return Err(parse_error(
            PARSER,
            "malformed entry",
            Some(record),
            Some(Near::Text(&head)),
        ));
    };
    let oid = oid_value(PARSER, oid_text, Some(record))?;
    let path = rel_path_value(
        PARSER,
        &decode_utf8(token.get(tab + 1..).unwrap_or(&[])),
        Some(record),
    )?;
    Ok(TreeEntry {
        path,
        mode: mode.to_owned(),
        entry_type,
        oid,
        size,
    })
}

/// Parses `git ls-tree -z [--long] <tree-ish> [-- <path>]` (`mode SP type SP oid [SP size] TAB
/// path NUL`; `--long` pads the size and prints `-` for trees and submodules). Paths are
/// relative to the repository root unless the engine passes `--full-name`/`--full-tree`
/// otherwise; they are raw bytes (never quoted with `-z`).
///
/// Failures (from `end`/`parse_all`): `ParseError` for a malformed entry or unterminated output.
#[derive(Debug)]
pub struct LsTreeParser {
    driver: Driver<LsTreeGrammar>,
}

impl LsTreeParser {
    /// A fresh parser.
    pub fn new() -> Self {
        Self {
            driver: Driver::new(LsTreeGrammar {
                splitter: DelimiterSplitter::new(NUL),
                records: 0,
            }),
        }
    }
}

impl Default for LsTreeParser {
    fn default() -> Self {
        Self::new()
    }
}

impl_streaming_parser!(LsTreeParser, TreeEntry);

#[derive(Debug)]
struct LsTreeGrammar {
    splitter: DelimiterSplitter,
    records: usize,
}

impl Grammar for LsTreeGrammar {
    type Record = TreeEntry;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<TreeEntry>) {
        let Self { splitter, records } = self;
        splitter.push(chunk, |token| {
            let r = to_entry(token, *records);
            *records += 1;
            match r {
                Ok(e) => {
                    sink.emit(e);
                    true
                }
                Err(e) => sink.fail(e),
            }
        });
    }

    fn finish(&mut self, sink: &mut Sink<TreeEntry>) {
        if self.splitter.pending_len() > 0 {
            let rest = self.splitter.rest();
            sink.fail(parse_error(
                PARSER,
                "output does not end with NUL",
                Some(self.records),
                Some(Near::Bytes(&rest)),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::RepoRelativePath;

    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_256, OID_A, OID_B, expect_parse_error, feed_chunks, nul_join, oid, one_byte_chunks,
        unwrap,
    };

    fn parse(input: &[u8]) -> Result<Vec<TreeEntry>> {
        LsTreeParser::new().parse_all(input)
    }

    fn te(path: &str, mode: &str, t: TreeEntryType, o: &str, size: Option<u64>) -> TreeEntry {
        TreeEntry {
            path: RepoRelativePath::parse(path).unwrap(),
            mode: mode.into(),
            entry_type: t,
            oid: oid(o),
            size,
        }
    }

    #[test]
    fn returns_nothing_for_an_empty_tree() {
        assert_empty(&unwrap(parse(b"")));
    }

    #[test]
    fn parses_blobs_trees_submodules_and_symlinks_with_and_without_long_sizes() {
        let input = nul_join(&[
            format!("100644 blob {OID_A}      12\tREADME.md"),
            format!("100755 blob {OID_A}\trun.sh"),
            format!("040000 tree {OID_B}       -\tsrc"),
            format!("160000 commit {OID_B}       -\tvendor/lib"),
            format!("120000 blob {OID_256} 7\tlink"),
        ]);
        assert_eq!(
            unwrap(parse(&input)),
            [
                te("README.md", "100644", TreeEntryType::Blob, OID_A, Some(12)),
                te("run.sh", "100755", TreeEntryType::Blob, OID_A, None),
                te("src", "040000", TreeEntryType::Tree, OID_B, None),
                te("vendor/lib", "160000", TreeEntryType::Commit, OID_B, None),
                te("link", "120000", TreeEntryType::Blob, OID_256, Some(7)),
            ]
        );
    }

    #[test]
    fn keeps_raw_paths_with_tab_lf_and_unicode() {
        let names = ["a\tb", "line\nbreak", "日本語/ファイル.md"];
        let tokens: Vec<String> = names
            .iter()
            .map(|n| format!("100644 blob {OID_A}\t{n}"))
            .collect();
        let r = unwrap(parse(&nul_join(&tokens)));
        let paths: Vec<_> = r.iter().map(|e| e.path.to_string()).collect();
        assert_eq!(paths, names);
    }

    #[test]
    fn rejects_malformed_entries() {
        let cases: [(&str, Vec<u8>, &str); 5] = [
            (
                "an entry without TAB",
                nul_join(&[format!("100644 blob {OID_A} x")]),
                "without a TAB",
            ),
            (
                "a bad mode",
                nul_join(&[format!("10064 blob {OID_A}\tx")]),
                "malformed entry",
            ),
            (
                "a bad type",
                nul_join(&[format!("100644 tag {OID_A}\tx")]),
                "malformed entry",
            ),
            (
                "a bad path",
                nul_join(&[format!("100644 blob {OID_A}\t../x")]),
                "path",
            ),
            (
                "unterminated output",
                format!("100644 blob {OID_A}\tx").into_bytes(),
                "end with NUL",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(parse(&input), reason);
        }
    }

    #[test]
    fn rejects_bad_object_ids_and_sizes_and_reports_the_failing_record() {
        let z40 = "z".repeat(40);
        for entry in [
            "100644 blob abc\tx".to_owned(),
            format!("100644 blob {z40}\tx"),
            format!("100644 blob {OID_A} +5\tx"),
        ] {
            expect_parse_error(parse(&nul_join(&[entry])), "malformed entry");
        }
        let good = format!("100644 blob {OID_A}\tx");
        let d = expect_parse_error(
            parse(&nul_join(&[
                good.clone(),
                good,
                format!("10064 blob {OID_A}\tx"),
            ])),
            "malformed entry",
        );
        assert_eq!(crate::test_util::record_of(&d), Some(2));
    }

    #[test]
    fn is_chunk_invariant() {
        let input = nul_join(&[
            format!("100644 blob {OID_A}      12\tä b"),
            format!("040000 tree {OID_B}       -\tsrc"),
        ]);
        assert_eq!(
            unwrap(feed_chunks(LsTreeParser::new(), &one_byte_chunks(&input))),
            unwrap(parse(&input))
        );
    }
}

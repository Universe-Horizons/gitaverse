//! `git ls-files -z [--stage]`. Port of `objects/ls-files-parser.ts`.

use gitaverse_domain::{Oid, RepoRelativePath};
use gitaverse_kernel::Result;
use serde::Serialize;

use crate::internal::bytes::{DelimiterSplitter, NUL, TAB};
use crate::internal::errors::{Near, parse_error};
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::{decode_utf8, decode_utf8_checked};
use crate::internal::values::{oid_value, rel_path_value};

const PARSER: &str = "ls-files";

/// One `git ls-files` entry; `mode`, `oid` and `stage` are present with `--stage`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LsFilesEntry {
    /// The path.
    pub path: RepoRelativePath,
    /// The path was not valid UTF-8 and was decoded lossily.
    pub path_lossy: bool,
    /// The file mode (`--stage`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The blob id (`--stage`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oid: Option<Oid>,
    /// 0 for a merged entry, 1-3 for the base/ours/theirs stages of a conflict (`--stage`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<u8>,
}

/// Options of [`LsFilesParser`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct LsFilesParserOptions {
    /// The output is `git ls-files -z --stage`.
    pub stage: bool,
}

/// `^([0-7]{6}) ([0-9a-f]{40}|[0-9a-f]{64}) ([0-3])$`: mode, id and stage.
fn stage_head(head: &str) -> Option<(&str, &str, u8)> {
    let mut parts = head.split(' ');
    let (mode, oid, stage) = (parts.next()?, parts.next()?, parts.next()?);
    let valid = parts.next().is_none()
        && mode.len() == 6
        && mode.bytes().all(|b| (b'0'..=b'7').contains(&b))
        && (oid.len() == 40 || oid.len() == 64)
        && oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let stage = match stage {
        "0" => 0,
        "1" => 1,
        "2" => 2,
        "3" => 3,
        _ => return None,
    };
    valid.then_some((mode, oid, stage))
}

fn to_entry(token: &[u8], staged: bool, record: usize) -> Result<LsFilesEntry> {
    let mut path_bytes = token;
    let mut mode = None;
    let mut oid = None;
    let mut stage = None;
    if staged {
        let tab = memchr::memchr(TAB, token);
        let head = tab.map_or_else(String::new, |t| {
            decode_utf8(token.get(..t).unwrap_or(&[])).into_owned()
        });
        let (Some(tab), Some((m, o, s))) = (tab, stage_head(&head)) else {
            return Err(parse_error(
                PARSER,
                "malformed --stage entry",
                Some(record),
                Some(Near::Bytes(token)),
            ));
        };
        mode = Some(m.to_owned());
        oid = Some(oid_value(PARSER, o, Some(record))?);
        stage = Some(s);
        path_bytes = token.get(tab + 1..).unwrap_or(&[]);
    }
    let d = decode_utf8_checked(path_bytes);
    let path = rel_path_value(PARSER, &d.text, Some(record))?;
    Ok(LsFilesEntry {
        path,
        path_lossy: d.lossy,
        mode,
        oid,
        stage,
    })
}

/// Parses `git ls-files -z` (one raw path per NUL-terminated entry) or, with `stage: true`,
/// `git ls-files -z --stage` (`mode SP oid SP stage TAB path`). Unmerged paths appear once per
/// stage.
///
/// Failures (from `end`/`parse_all`): `ParseError` for a malformed entry or unterminated output.
#[derive(Debug)]
pub struct LsFilesParser {
    driver: Driver<LsFilesGrammar>,
}

impl LsFilesParser {
    /// A parser with `opts`.
    pub fn new(opts: LsFilesParserOptions) -> Self {
        Self {
            driver: Driver::new(LsFilesGrammar {
                staged: opts.stage,
                splitter: DelimiterSplitter::new(NUL),
                records: 0,
            }),
        }
    }
}

impl Default for LsFilesParser {
    fn default() -> Self {
        Self::new(LsFilesParserOptions::default())
    }
}

impl_streaming_parser!(LsFilesParser, LsFilesEntry);

#[derive(Debug)]
struct LsFilesGrammar {
    staged: bool,
    splitter: DelimiterSplitter,
    records: usize,
}

impl Grammar for LsFilesGrammar {
    type Record = LsFilesEntry;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<LsFilesEntry>) {
        let Self {
            staged,
            splitter,
            records,
        } = self;
        splitter.push(chunk, |token| {
            let r = to_entry(token, *staged, *records);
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

    fn finish(&mut self, sink: &mut Sink<LsFilesEntry>) {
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
    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{OID_256, OID_A, OID_B, bytes, expect_parse_error, nul_join, unwrap};

    fn entry(path: &str, lossy: bool) -> LsFilesEntry {
        LsFilesEntry {
            path: RepoRelativePath::parse(path).unwrap(),
            path_lossy: lossy,
            mode: None,
            oid: None,
            stage: None,
        }
    }

    fn staged() -> LsFilesParser {
        LsFilesParser::new(LsFilesParserOptions { stage: true })
    }

    #[test]
    fn parses_plain_paths_and_flags_invalid_utf_8() {
        let input = bytes!(nul_join(&["a.txt", "dir/b c", "tab\tx"]), "bad", [0xff, 0]);
        assert_eq!(
            unwrap(LsFilesParser::default().parse_all(&input)),
            [
                entry("a.txt", false),
                entry("dir/b c", false),
                entry("tab\tx", false),
                entry("bad\u{fffd}", true),
            ]
        );
    }

    #[test]
    fn parses_stage_entries_including_conflict_stages() {
        let input = nul_join(&[
            format!("100644 {OID_A} 0\tclean.txt"),
            format!("100644 {OID_A} 1\tconflict.txt"),
            format!("100644 {OID_B} 2\tconflict.txt"),
            format!("100755 {OID_256} 3\tconflict.txt"),
        ]);
        let r = unwrap(staged().parse_all(&input));
        let view: Vec<_> = r
            .iter()
            .map(|e| {
                (
                    e.path.to_string(),
                    e.mode.clone().unwrap(),
                    e.oid.as_ref().unwrap().to_string(),
                    e.stage.unwrap(),
                )
            })
            .collect();
        let row = |p: &str, m: &str, o: &str, s: u8| (p.to_owned(), m.to_owned(), o.to_owned(), s);
        assert_eq!(
            view,
            [
                row("clean.txt", "100644", OID_A, 0),
                row("conflict.txt", "100644", OID_A, 1),
                row("conflict.txt", "100644", OID_B, 2),
                row("conflict.txt", "100755", OID_256, 3),
            ]
        );
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&unwrap(LsFilesParser::default().parse_all(b"")));
    }

    #[test]
    fn rejects_malformed_entries() {
        let cases: [(&str, bool, Vec<u8>, &str); 4] = [
            (
                "a malformed --stage entry",
                true,
                nul_join(&[format!("100644 {OID_A} 4\tx")]),
                "--stage",
            ),
            (
                "a --stage entry without TAB",
                true,
                nul_join(&[format!("100644 {OID_A} 0 x")]),
                "--stage",
            ),
            ("an invalid path", false, nul_join(&["/abs"]), "path"),
            ("unterminated output", false, b"x".to_vec(), "end with NUL"),
        ];
        for (_what, stage, input, reason) in cases {
            expect_parse_error(
                LsFilesParser::new(LsFilesParserOptions { stage }).parse_all(&input),
                reason,
            );
        }
    }

    #[test]
    fn rejects_stage_heads_that_do_not_match_the_pattern() {
        let z40 = "z".repeat(40);
        for head in [
            format!("100644 {OID_A} 0 1"),
            format!("10064 {OID_A} 0"),
            format!("100648 {OID_A} 0"),
            "100644 abc 0".to_owned(),
            format!("100644 {z40} 0"),
        ] {
            expect_parse_error(
                staged().parse_all(&nul_join(&[format!("{head}\tx")])),
                "--stage",
            );
        }
        let d = expect_parse_error(
            LsFilesParser::default().parse_all(&nul_join(&["a", "b", "/abs"])),
            "path",
        );
        assert_eq!(crate::test_util::record_of(&d), Some(2));
    }

    #[test]
    fn parse_all_refuses_a_used_parser() {
        let mut p = LsFilesParser::default();
        p.push(b"a\0");
        let e = p.parse_all(b"b\0").unwrap_err();
        assert_eq!(e.code(), gitaverse_kernel::ErrorCode::Internal);
        assert!(e.cause().unwrap().message.contains("fresh parser"));
    }

    #[test]
    fn ignores_empty_chunks() {
        let mut p = LsFilesParser::default();
        assert_empty(&p.push(b""));
        assert_empty(&unwrap(p.end()));
    }
}

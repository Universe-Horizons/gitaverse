//! `git stash list` records. Port of `log/stash-list-parser.ts`.

use gitaverse_domain::StashRef;
use gitaverse_kernel::Result;

use crate::internal::errors::{Near, parse_error};
use crate::internal::log_records::FixedRecordReader;
use crate::internal::signature::parse_unix_seconds;
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::decode_owned;
use crate::internal::values::{oid_list_value, oid_value};

const PARSER: &str = "stash list";
const FIELDS: usize = 5;

/// The index of a reflog selector `stash@{N}` or `refs/stash@{N}` (1 to 9 digits).
fn selector_index(gd: &str) -> Option<u32> {
    let inner = gd
        .strip_prefix("refs/")
        .unwrap_or(gd)
        .strip_prefix("stash@{")?
        .strip_suffix('}')?;
    if (1..=9).contains(&inner.len()) && inner.bytes().all(|b| b.is_ascii_digit()) {
        inner.parse().ok()
    } else {
        None
    }
}

fn field(f: &[String], i: usize) -> &str {
    f.get(i).map_or("", String::as_str)
}

fn to_stash(f: &[String], record: usize) -> Result<StashRef> {
    let rec = Some(record);
    let (gd, h, p, ct, gs) = (
        field(f, 0),
        field(f, 1),
        field(f, 2),
        field(f, 3),
        field(f, 4),
    );
    let Some(index) = selector_index(gd) else {
        return Err(parse_error(
            PARSER,
            "unexpected reflog selector",
            rec,
            Some(Near::Text(gd)),
        ));
    };
    let oid = oid_value(PARSER, h, rec)?;
    let mut parents = oid_list_value(PARSER, p, rec)?.into_iter();
    let (Some(base_oid), Some(index_oid)) = (parents.next(), parents.next()) else {
        return Err(two_or_three(rec, p));
    };
    let untracked_oid = parents.next();
    if parents.next().is_some() {
        return Err(two_or_three(rec, p));
    }
    let Some(time) = parse_unix_seconds(ct) else {
        return Err(parse_error(
            PARSER,
            "invalid commit time",
            rec,
            Some(Near::Text(ct)),
        ));
    };
    Ok(StashRef {
        index,
        oid,
        base_oid,
        index_oid,
        untracked_oid,
        message: gs.to_owned(),
        time,
    })
}

fn two_or_three(record: Option<usize>, p: &str) -> gitaverse_kernel::AppError {
    parse_error(
        PARSER,
        "a stash commit has two or three parents",
        record,
        Some(Near::Text(p)),
    )
}

/// Parses `git stash list -z --format=<FormatSpec::stash_list().format>` into stash entries,
/// `stash@{0}` first. `base_oid`/`index_oid`/`untracked_oid` are the stash commit's parents
/// (HEAD at stash time, the index commit and, with `-u`, the untracked-files commit); `message`
/// is the reflog subject (`On main: wip`, `WIP on main: ...`); `time` is the stash commit time.
///
/// Failures (from `end`/`parse_all`): `ParseError` on a framing mismatch, an unexpected
/// selector, a parent count other than 2 or 3, or an invalid OID or time.
#[derive(Debug)]
pub struct StashListParser {
    driver: Driver<StashGrammar>,
}

impl StashListParser {
    /// A fresh parser.
    pub fn new() -> Self {
        Self {
            driver: Driver::new(StashGrammar {
                reader: FixedRecordReader::new(PARSER, FIELDS),
            }),
        }
    }
}

impl Default for StashListParser {
    fn default() -> Self {
        Self::new()
    }
}

impl_streaming_parser!(StashListParser, StashRef);

#[derive(Debug)]
struct StashGrammar {
    reader: FixedRecordReader,
}

impl Grammar for StashGrammar {
    type Record = StashRef;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<StashRef>) {
        let e = self.reader.push(chunk, |fields, index| {
            let text: Vec<String> = fields.iter().map(|f| decode_owned(f)).collect();
            match to_stash(&text, index) {
                Ok(s) => {
                    sink.emit(s);
                    None
                }
                Err(e) => Some(e),
            }
        });
        sink.check(e);
    }

    fn finish(&mut self, sink: &mut Sink<StashRef>) {
        sink.check(self.reader.end());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_A, OID_B, OID_C, OID_D, bytes, expect_parse_error, feed_chunks, nul_join, oid,
        one_byte_chunks, unwrap,
    };

    fn stash_with(gd: &str, parents: &str, ct: &str, msg: &str, h: &str) -> Vec<u8> {
        bytes!("\x1e", nul_join(&[gd, h, parents, ct, msg]))
    }

    fn stash(gd: &str, parents: &str) -> Vec<u8> {
        stash_with(gd, parents, "1700000000", "On main: wip", OID_D)
    }

    fn parse(input: &[u8]) -> Result<Vec<StashRef>> {
        StashListParser::new().parse_all(input)
    }

    #[test]
    fn returns_nothing_when_there_is_no_stash() {
        assert_empty(&unwrap(parse(b"")));
    }

    #[test]
    fn parses_entries_with_and_without_the_untracked_commit() {
        let input = bytes!(
            stash_with(
                "stash@{0}",
                &format!("{OID_A} {OID_B} {OID_C}"),
                "5",
                "On main: with untracked é",
                OID_D
            ),
            stash("refs/stash@{12}", &format!("{OID_A} {OID_B}")),
        );
        assert_eq!(
            unwrap(parse(&input)),
            [
                StashRef {
                    index: 0,
                    oid: oid(OID_D),
                    base_oid: oid(OID_A),
                    index_oid: oid(OID_B),
                    untracked_oid: Some(oid(OID_C)),
                    message: "On main: with untracked é".into(),
                    time: 5,
                },
                StashRef {
                    index: 12,
                    oid: oid(OID_D),
                    base_oid: oid(OID_A),
                    index_oid: oid(OID_B),
                    untracked_oid: None,
                    message: "On main: wip".into(),
                    time: 1_700_000_000,
                },
            ]
        );
    }

    #[test]
    fn rejects_malformed_entries() {
        let ab = format!("{OID_A} {OID_B}");
        let cut = stash("stash@{0}", &ab);
        let cases: [(&str, Vec<u8>, &str); 10] = [
            ("an unexpected selector", stash("HEAD@{0}", &ab), "selector"),
            (
                "a ten-digit index",
                stash("stash@{1234567890}", &ab),
                "selector",
            ),
            (
                "a single parent",
                stash("stash@{0}", OID_A),
                "two or three parents",
            ),
            (
                "four parents",
                stash("stash@{0}", &format!("{OID_A} {OID_B} {OID_C} {OID_D}")),
                "two or three",
            ),
            ("no parents", stash("stash@{0}", ""), "two or three"),
            (
                "a bad time",
                stash_with("stash@{0}", &ab, "x", "On main: wip", OID_D),
                "time",
            ),
            (
                "a bad oid",
                stash_with("stash@{0}", &ab, "1", "m", "zz"),
                "object id",
            ),
            (
                "a bad parent",
                stash("stash@{0}", &format!("{OID_A} zz")),
                "object id",
            ),
            ("a cut record", cut[..50].to_vec(), "ends inside"),
            (
                "a cut first field",
                b"\x1estash@{0}".to_vec(),
                "ends inside",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(parse(&input), reason);
        }
    }

    #[test]
    fn is_chunk_invariant() {
        let input = bytes!(
            stash_with("stash@{0}", &format!("{OID_A} {OID_B}"), "1", "ü", OID_D),
            stash("stash@{1}", &format!("{OID_A} {OID_C}")),
        );
        assert_eq!(
            unwrap(feed_chunks(
                StashListParser::new(),
                &one_byte_chunks(&input)
            )),
            unwrap(parse(&input))
        );
    }
}

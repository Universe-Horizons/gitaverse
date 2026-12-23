//! `git log --name-status` file history. Port of `log/file-history-parser.ts`.

use gitaverse_domain::{CommitSummary, FileHistoryEntry, FileHistoryStatus, RepoRelativePath};
use gitaverse_kernel::{AppError, Result};

use crate::internal::bytes::{DelimiterSplitter, LF, NUL, RS};
use crate::internal::errors::{Near, parse_error};
use crate::internal::signature::make_signature;
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::{decode_owned, decode_utf8};
use crate::internal::values::{oid_list_value, oid_value, rel_path_value};

const PARSER: &str = "log file history";
const FIELDS: usize = 7;

fn field(f: &[String], i: usize) -> &str {
    f.get(i).map_or("", String::as_str)
}

fn to_summary(f: &[String], record: usize) -> Result<CommitSummary> {
    let rec = Some(record);
    let oid = oid_value(PARSER, field(f, 0), rec)?;
    let parents = oid_list_value(PARSER, field(f, 1), rec)?;
    let (at, iso) = (field(f, 4), field(f, 5));
    let Some(author) = make_signature(field(f, 2), field(f, 3), at, iso) else {
        let near = format!("{at} {iso}");
        return Err(parse_error(
            PARSER,
            "invalid author date",
            rec,
            Some(Near::Text(&near)),
        ));
    };
    Ok(CommitSummary {
        oid,
        parents,
        author,
        committed: None,
        subject: field(f, 6).to_owned(),
    })
}

/// A `--name-status` status token: one of `AMDTRC` and up to three score digits.
fn history_status(text: &str) -> Option<FileHistoryStatus> {
    let (letter, score) = text.split_at_checked(1)?;
    if score.len() > 3 || !score.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(match letter {
        "A" => FileHistoryStatus::Added,
        "M" => FileHistoryStatus::Modified,
        "D" => FileHistoryStatus::Deleted,
        "T" => FileHistoryStatus::TypeChanged,
        "R" => FileHistoryStatus::Renamed,
        "C" => FileHistoryStatus::Copied,
        _ => return None,
    })
}

/// Strips the LF git writes between the format record and the `--name-status` entries.
fn strip_leading_lf(token: &[u8]) -> &[u8] {
    let n = token.iter().take_while(|&&b| b == LF).count();
    token.get(n..).unwrap_or(&[])
}

/// Parses `git log -z --name-status --format=<FormatSpec::file_history(caps).format> [--follow]
/// -- <path>` into one entry per changed file of each commit (normally one, with the file's name
/// at that commit; renames and copies carry `previous_path`). Commits without a name-status
/// entry (merges without `-m`) produce no entry.
///
/// Failures (from `end`/`parse_all`): `ParseError` on a framing mismatch, an unknown status
/// letter (`U`, `X`), a missing path, or invalid OIDs, dates or paths.
#[derive(Debug)]
pub struct FileHistoryParser {
    driver: Driver<HistoryGrammar>,
}

impl FileHistoryParser {
    /// A fresh parser.
    pub fn new() -> Self {
        Self {
            driver: Driver::new(HistoryGrammar {
                splitter: DelimiterSplitter::new(NUL),
                state: HistoryState::default(),
            }),
        }
    }
}

impl Default for FileHistoryParser {
    fn default() -> Self {
        Self::new()
    }
}

impl_streaming_parser!(FileHistoryParser, FileHistoryEntry);

#[derive(Debug)]
struct HistoryGrammar {
    splitter: DelimiterSplitter,
    state: HistoryState,
}

#[derive(Debug, Default)]
struct HistoryState {
    fields: Vec<String>,
    /// The commit whose name-status entries are being read.
    commit: Option<CommitSummary>,
    /// The status being read and the number of paths it takes.
    status: Option<(FileHistoryStatus, usize)>,
    paths: Vec<RepoRelativePath>,
    records: usize,
}

impl Grammar for HistoryGrammar {
    type Record = FileHistoryEntry;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<FileHistoryEntry>) {
        let Self { splitter, state } = self;
        splitter.push(chunk, |token| {
            let e = state.on_token(token, sink);
            sink.check(e)
        });
    }

    fn finish(&mut self, sink: &mut Sink<FileHistoryEntry>) {
        let pending = self.splitter.rest();
        let s = &self.state;
        if !strip_leading_lf(&pending).is_empty() || !s.fields.is_empty() || s.status.is_some() {
            sink.fail(parse_error(
                PARSER,
                "output ends inside a record",
                Some(s.records),
                Some(Near::Bytes(&pending)),
            ));
        }
    }
}

impl HistoryState {
    fn on_token(&mut self, raw: &[u8], sink: &mut Sink<FileHistoryEntry>) -> Option<AppError> {
        if !self.fields.is_empty() {
            return self.on_field(raw);
        }
        if self.status.is_some() {
            return self.on_path(raw, sink);
        }
        let token = strip_leading_lf(raw);
        if let Some((&RS, rest)) = token.split_first() {
            self.commit = None;
            return self.on_field(rest);
        }
        if self.commit.is_none() {
            return Some(parse_error(
                PARSER,
                "record does not start with the RS sentinel",
                Some(self.records),
                Some(Near::Bytes(raw)),
            ));
        }
        if token.is_empty() {
            return None;
        }
        let text = decode_utf8(token);
        let Some(status) = history_status(&text) else {
            return Some(parse_error(
                PARSER,
                "unexpected name-status letter",
                Some(self.records),
                Some(Near::Text(&text)),
            ));
        };
        let paths = match status {
            FileHistoryStatus::Renamed | FileHistoryStatus::Copied => 2,
            _ => 1,
        };
        self.status = Some((status, paths));
        None
    }

    fn on_field(&mut self, token: &[u8]) -> Option<AppError> {
        self.fields.push(decode_owned(token));
        if self.fields.len() < FIELDS {
            return None;
        }
        let fields = std::mem::take(&mut self.fields);
        let summary = to_summary(&fields, self.records);
        self.records += 1;
        match summary {
            Ok(s) => {
                self.commit = Some(s);
                None
            }
            Err(e) => Some(e),
        }
    }

    fn on_path(&mut self, token: &[u8], sink: &mut Sink<FileHistoryEntry>) -> Option<AppError> {
        let (Some((status, wanted)), Some(commit)) = (self.status, self.commit.as_ref()) else {
            return None;
        };
        let record = self.records.checked_sub(1);
        match rel_path_value(PARSER, &decode_utf8(token), record) {
            Ok(p) => self.paths.push(p),
            Err(e) => return Some(e),
        }
        if self.paths.len() < wanted {
            return None;
        }
        let mut paths = std::mem::take(&mut self.paths).into_iter();
        self.status = None;
        let (first, second) = (paths.next(), paths.next());
        let first = first?;
        let entry = match second {
            None => FileHistoryEntry {
                commit: commit.clone(),
                path: first,
                previous_path: None,
                status,
            },
            Some(second) => FileHistoryEntry {
                commit: commit.clone(),
                path: second,
                previous_path: Some(first),
                status,
            },
        };
        sink.emit(entry);
        None
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::Signature;

    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_A, OID_B, OID_C, bytes, expect_parse_error, feed_chunks, nul_join, oid,
        one_byte_chunks, unwrap,
    };

    fn header(oid: &str, parents: &str, subject: &str) -> Vec<u8> {
        bytes!(
            "\x1e",
            nul_join(&[
                oid,
                parents,
                "Ann",
                "ann@example.com",
                "1700000000",
                "2023-11-14T22:13:20+00:00",
                subject,
            ])
        )
    }

    fn entries(tokens: &[&str]) -> Vec<u8> {
        bytes!("\n", nul_join(tokens))
    }

    fn record(fields: &[&str]) -> Vec<u8> {
        bytes!("\x1e", nul_join(fields))
    }

    fn parse(input: &[u8]) -> Result<Vec<FileHistoryEntry>> {
        FileHistoryParser::new().parse_all(input)
    }

    fn view(r: &[FileHistoryEntry]) -> Vec<(FileHistoryStatus, String, Option<String>)> {
        r.iter()
            .map(|e| {
                (
                    e.status,
                    e.path.to_string(),
                    e.previous_path.as_ref().map(ToString::to_string),
                )
            })
            .collect()
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&unwrap(parse(b"")));
    }

    #[test]
    fn parses_modifications_renames_with_scores_and_the_add_at_the_start() {
        let r = unwrap(parse(&bytes!(
            header(OID_C, OID_B, "edit"),
            entries(&["M", "new name.txt"]),
            header(OID_B, OID_A, "rename"),
            entries(&["R087", "old.txt", "new name.txt"]),
            header(OID_A, "", "add"),
            entries(&["A", "old.txt"]),
        )));
        let subjects: Vec<_> = r.iter().map(|e| e.commit.subject.as_str()).collect();
        assert_eq!(subjects, ["edit", "rename", "add"]);
        assert_eq!(
            view(&r),
            [
                (FileHistoryStatus::Modified, "new name.txt".into(), None),
                (
                    FileHistoryStatus::Renamed,
                    "new name.txt".into(),
                    Some("old.txt".into())
                ),
                (FileHistoryStatus::Added, "old.txt".into(), None),
            ]
        );
        assert_eq!(
            r[1].commit,
            CommitSummary {
                oid: oid(OID_B),
                parents: vec![oid(OID_A)],
                author: Signature {
                    name: "Ann".into(),
                    email: "ann@example.com".into(),
                    time: 1_700_000_000,
                    offset_minutes: 0
                },
                committed: None,
                subject: "rename".into(),
            }
        );
    }

    #[test]
    fn handles_copies_deletions_type_changes_and_several_files_per_commit() {
        let r = unwrap(parse(&bytes!(
            header(OID_B, OID_A, "msg"),
            entries(&[
                "C100",
                "a.txt",
                "b.txt",
                "D",
                "c.txt",
                "T",
                "link",
                "M",
                "dir/with\nnewline"
            ]),
        )));
        assert_eq!(
            view(&r),
            [
                (
                    FileHistoryStatus::Copied,
                    "b.txt".into(),
                    Some("a.txt".into())
                ),
                (FileHistoryStatus::Deleted, "c.txt".into(), None),
                (FileHistoryStatus::TypeChanged, "link".into(), None),
                (
                    FileHistoryStatus::Modified,
                    "dir/with\nnewline".into(),
                    None
                ),
            ]
        );
    }

    #[test]
    fn skips_commits_without_name_status_entries_merges() {
        let r = unwrap(parse(&bytes!(
            header(OID_C, &format!("{OID_A} {OID_B}"), "msg"),
            header(OID_B, OID_A, "msg"),
            entries(&["A", "x"]),
        )));
        let oids: Vec<_> = r.iter().map(|e| e.commit.oid.clone()).collect();
        assert_eq!(oids, [oid(OID_B)]);
    }

    #[test]
    fn accepts_output_without_the_lf_separator_and_a_trailing_lf_at_the_end() {
        let r = unwrap(parse(&bytes!(
            header(OID_A, "", "msg"),
            "A",
            [0],
            "x",
            [0],
            "\n"
        )));
        let paths: Vec<_> = r.iter().map(|e| e.path.to_string()).collect();
        assert_eq!(paths, ["x"]);
    }

    #[test]
    fn rejects_malformed_history() {
        let cut = header(OID_A, "", "msg");
        let cases: [(&str, Vec<u8>, &str); 9] = [
            (
                "text before the first record",
                bytes!("A", [0], "x", [0]),
                "RS sentinel",
            ),
            (
                "an unmerged letter",
                bytes!(header(OID_A, "", "msg"), entries(&["U", "x"])),
                "name-status letter",
            ),
            (
                "a bogus letter",
                bytes!(header(OID_A, "", "msg"), entries(&["Q", "x"])),
                "name-status letter",
            ),
            (
                "a missing rename target",
                bytes!(header(OID_A, "", "msg"), entries(&["R100", "x"])),
                "ends inside",
            ),
            ("a cut header", cut[..30].to_vec(), "ends inside"),
            (
                "an invalid path",
                bytes!(header(OID_A, "", "msg"), entries(&["M", "../x"])),
                "path",
            ),
            (
                "an invalid oid",
                record(&["zz", "", "a", "b", "1", "2023-01-01T00:00:00Z", "s"]),
                "object id",
            ),
            (
                "an invalid parent",
                record(&[OID_A, "zz", "a", "b", "1", "2023-01-01T00:00:00Z", "s"]),
                "object id",
            ),
            (
                "an invalid date",
                record(&[OID_A, "", "a", "b", "x", "2023-01-01T00:00:00Z", "s"]),
                "date",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(parse(&input), reason);
        }
    }

    #[test]
    fn rejects_a_four_digit_score_and_reports_the_failing_record() {
        expect_parse_error(
            parse(&bytes!(
                header(OID_A, "", "msg"),
                entries(&["R1000", "a", "b"])
            )),
            "name-status letter",
        );
        let bad = record(&["zz", "", "a", "b", "1", "2023-01-01T00:00:00Z", "s"]);
        let d = expect_parse_error(
            parse(&bytes!(
                header(OID_A, "", "one"),
                header(OID_B, "", "two"),
                bad
            )),
            "object id",
        );
        assert_eq!(crate::test_util::record_of(&d), Some(2));
    }

    #[test]
    fn is_chunk_invariant() {
        let input = bytes!(
            header(OID_B, OID_A, "ré"),
            entries(&["R100", "ä.txt", "b c.txt"]),
            header(OID_A, "", "x"),
            entries(&["A", "ä.txt"]),
        );
        assert_eq!(
            unwrap(feed_chunks(
                FileHistoryParser::new(),
                &one_byte_chunks(&input)
            )),
            unwrap(parse(&input))
        );
    }
}

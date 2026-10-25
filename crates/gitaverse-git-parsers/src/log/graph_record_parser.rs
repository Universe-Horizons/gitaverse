//! `git log` graph-tier records to columnar batches. Port of `log/graph-record-parser.ts`.

use gitaverse_domain::ObjectFormat;
use gitaverse_graph::ColumnarBatch;
use gitaverse_kernel::{AppError, Result};

use crate::internal::bytes::{DelimiterSplitter, NUL, RS, SP, decode_hex_into, parse_decimal};
use crate::internal::errors::{Near, parse_error};
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::decode_owned;

/// Commits per emitted batch unless [`GraphRecordParserOptions::batch_size`] says otherwise.
pub const DEFAULT_GRAPH_BATCH_SIZE: usize = 2048;

const PARSER: &str = "log graph";

/// Options of [`GraphRecordParser`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GraphRecordParserOptions {
    /// Object format of the repository: 20 (SHA-1) or 32 (SHA-256) raw bytes per id.
    pub object_format: ObjectFormat,
    /// Commits per emitted batch (default [`DEFAULT_GRAPH_BATCH_SIZE`]); must be positive.
    pub batch_size: usize,
    /// Keep only the first parent of each commit (a `--first-parent` walk); `is_merge` still
    /// reports the full parent count.
    pub first_parent: bool,
}

impl GraphRecordParserOptions {
    /// Options for `object_format` with the default batch size and all parents.
    pub fn new(object_format: ObjectFormat) -> Self {
        Self {
            object_format,
            batch_size: DEFAULT_GRAPH_BATCH_SIZE,
            first_parent: false,
        }
    }
}

/// Parses `git log -z --format=<FormatSpec::graph().format>` into columnar batches for the
/// commit graph store (graph tier: oid, parents, author time/name/email, subject).
///
/// Byte-level: OIDs are decoded from hex straight into the batch, numbers are parsed from bytes
/// and only names, e-mails and subjects become strings (invalid UTF-8 becomes U+FFFD). A batch is
/// emitted every `batch_size` commits; `end()` emits the last, shorter batch. Memory stays
/// bounded by one batch plus one partial field, whatever the input size.
///
/// Failures (`end()` / `parse_all` return `ParseError`): a record that does not start with the
/// RS sentinel or has the wrong field count, an OID of the wrong length or with non-hex
/// characters, a non-numeric time, or input that ends inside a record.
#[derive(Debug)]
pub struct GraphRecordParser {
    driver: Driver<GraphGrammar>,
}

impl GraphRecordParser {
    /// A parser with `opts`.
    ///
    /// # Errors
    ///
    /// `Internal` when `batch_size` is 0 (a programmer error).
    pub fn new(opts: GraphRecordParserOptions) -> Result<Self> {
        if opts.batch_size == 0 {
            return Err(AppError::internal(
                "GraphRecordParser: batchSize must be a positive integer",
            ));
        }
        Ok(Self {
            driver: Driver::new(GraphGrammar {
                splitter: DelimiterSplitter::new(NUL),
                state: GraphState {
                    format: opts.object_format,
                    oid_len: opts.object_format.hex_len() / 2,
                    hex_len: opts.object_format.hex_len(),
                    batch_size: opts.batch_size,
                    first_parent: opts.first_parent,
                    batch: new_batch(opts.object_format, opts.batch_size),
                    parent_total: 0,
                    field: 0,
                    records: 0,
                },
            }),
        })
    }
}

impl_streaming_parser!(GraphRecordParser, ColumnarBatch);

fn new_batch(format: ObjectFormat, cap: usize) -> ColumnarBatch {
    let oid_len = format.hex_len() / 2;
    let mut b = ColumnarBatch::empty(format);
    b.oids.reserve(cap * oid_len);
    b.parent_offsets.reserve(cap);
    b.parent_oids.reserve(cap * oid_len * 2);
    b.author_times.reserve(cap);
    b.author_names.reserve(cap);
    b.author_emails.reserve(cap);
    b.subjects.reserve(cap);
    b.is_merge.reserve(cap);
    b
}

#[derive(Debug)]
struct GraphGrammar {
    splitter: DelimiterSplitter,
    state: GraphState,
}

#[derive(Debug)]
struct GraphState {
    format: ObjectFormat,
    oid_len: usize,
    hex_len: usize,
    batch_size: usize,
    first_parent: bool,
    batch: ColumnarBatch,
    /// Parents stored in the current batch.
    parent_total: usize,
    field: usize,
    records: usize,
}

impl Grammar for GraphGrammar {
    type Record = ColumnarBatch;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<ColumnarBatch>) {
        let Self { splitter, state } = self;
        splitter.push(chunk, |token| state.on_field(token, sink));
    }

    fn finish(&mut self, sink: &mut Sink<ColumnarBatch>) {
        let s = &mut self.state;
        if s.field != 0 || self.splitter.pending_len() > 0 {
            sink.fail(parse_error(
                PARSER,
                "output ends inside a record",
                Some(s.records),
                None,
            ));
            return;
        }
        if s.batch.count > 0 {
            sink.emit(std::mem::replace(
                &mut s.batch,
                ColumnarBatch::empty(s.format),
            ));
        }
    }
}

impl GraphState {
    fn bad(&self, reason: &str, near: &[u8], sink: &mut Sink<ColumnarBatch>) -> bool {
        sink.fail(parse_error(
            PARSER,
            reason,
            Some(self.records),
            Some(Near::Bytes(near)),
        ))
    }

    /// Decodes one id of `self.oid_len` raw bytes from the hex at the start of `hex` into `out`.
    fn push_oid(&self, hex: &[u8], out: &mut Vec<u8>) -> bool {
        let mut raw = [0_u8; 32];
        let Some(slot) = raw.get_mut(..self.oid_len) else {
            return false;
        };
        if !decode_hex_into(hex, slot) {
            return false;
        }
        out.extend_from_slice(slot);
        true
    }

    fn on_field(&mut self, token: &[u8], sink: &mut Sink<ColumnarBatch>) -> bool {
        match self.field {
            0 => {
                let Some((&RS, hex)) = token.split_first() else {
                    return self.bad("record does not start with the RS sentinel", token, sink);
                };
                if hex.len() != self.hex_len {
                    return self.bad("commit id has the wrong length", token, sink);
                }
                let mut oids = std::mem::take(&mut self.batch.oids);
                let decoded = self.push_oid(hex, &mut oids);
                self.batch.oids = oids;
                if !decoded {
                    return self.bad("commit id is not hexadecimal", token, sink);
                }
            }
            1 => {
                if !self.parents(token, sink) {
                    return false;
                }
            }
            2 => {
                let Some(t) = parse_decimal(token).and_then(|t| i64::try_from(t).ok()) else {
                    return self.bad("author time is not a number", token, sink);
                };
                self.batch.author_times.push(t);
            }
            3 => self.batch.author_names.push(decode_owned(token)),
            4 => self.batch.author_emails.push(decode_owned(token)),
            _ => {
                self.batch.subjects.push(decode_owned(token));
                let Ok(offset) = u32::try_from(self.parent_total) else {
                    return sink.fail(AppError::internal("GraphRecordParser: too many parents"));
                };
                self.batch.parent_offsets.push(offset);
                self.batch.count += 1;
                self.records += 1;
                self.field = 0;
                if self.batch.count == self.batch_size {
                    let full =
                        std::mem::replace(&mut self.batch, new_batch(self.format, self.batch_size));
                    self.parent_total = 0;
                    sink.emit(full);
                }
                return true;
            }
        }
        self.field += 1;
        true
    }

    fn parents(&mut self, token: &[u8], sink: &mut Sink<ColumnarBatch>) -> bool {
        let n = token.len();
        if n == 0 {
            self.batch.is_merge.push(false);
            return true;
        }
        let step = self.hex_len + 1;
        // Exactly `count` ids of hex_len characters separated by single spaces.
        if !(n + 1).is_multiple_of(step) {
            return self.bad("parent list is malformed", token, sink);
        }
        let count = (n + 1) / step;
        if (1..count).any(|j| token.get(j * step - 1) != Some(&SP)) {
            return self.bad("parent list is malformed", token, sink);
        }
        let keep = if self.first_parent { 1 } else { count };
        let mut parents = std::mem::take(&mut self.batch.parent_oids);
        let mut ok = true;
        for j in 0..keep {
            if !self.push_oid(token.get(j * step..).unwrap_or(&[]), &mut parents) {
                ok = false;
                break;
            }
            self.parent_total += 1;
        }
        self.batch.parent_oids = parents;
        if !ok {
            return self.bad("parent id is not hexadecimal", token, sink);
        }
        self.batch.is_merge.push(count >= 2);
        true
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        GraphRow, OID_A, OID_B, OID_C, OID_D, batch_rows, bytes, expect_parse_error, feed_chunks,
        one_byte_chunks, record_of, unwrap,
    };

    fn record_with(
        oid: &str,
        parents: &[&str],
        time: &str,
        name: &[u8],
        email: &str,
        subject: &[u8],
    ) -> Vec<u8> {
        bytes!(
            "\x1e",
            oid,
            [0],
            parents.join(" "),
            [0],
            time,
            [0],
            name,
            [0],
            email,
            [0],
            subject,
            [0]
        )
    }

    fn record(oid: &str, parents: &[&str]) -> Vec<u8> {
        record_with(
            oid,
            parents,
            "1700000000",
            b"Ann",
            "ann@example.com",
            b"subject",
        )
    }

    fn opts(format: ObjectFormat) -> GraphRecordParserOptions {
        GraphRecordParserOptions::new(format)
    }

    fn parser(o: GraphRecordParserOptions) -> GraphRecordParser {
        GraphRecordParser::new(o).unwrap()
    }

    fn rows(input: &[u8], o: GraphRecordParserOptions) -> Vec<GraphRow> {
        batch_rows(&unwrap(parser(o).parse_all(input)))
    }

    fn row(oid: &str, parents: &[&str], time: i64, name: &str, email: &str, s: &str) -> GraphRow {
        GraphRow {
            oid: oid.into(),
            parents: parents.iter().map(|p| (*p).to_owned()).collect(),
            time,
            name: name.into(),
            email: email.into(),
            subject: s.into(),
            is_merge: parents.len() >= 2,
        }
    }

    #[test]
    fn returns_no_batch_for_empty_output() {
        assert_empty(&unwrap(parser(opts(ObjectFormat::Sha1)).parse_all(b"")));
    }

    #[test]
    fn parses_root_linear_merge_and_octopus_commits() {
        let input = bytes!(
            record_with(
                OID_D,
                &[OID_A, OID_B, OID_C],
                "4",
                b"Oct",
                "o@x",
                b"octopus"
            ),
            record_with(OID_C, &[OID_A, OID_B], "3", b"Mer", "m@x", b"merge"),
            record_with(OID_B, &[OID_A], "2", b"Ann", "ann@example.com", b"subject"),
            record_with(OID_A, &[], "1", b"Root", "r@x", b"root"),
        );
        assert_eq!(
            rows(&input, opts(ObjectFormat::Sha1)),
            [
                row(OID_D, &[OID_A, OID_B, OID_C], 4, "Oct", "o@x", "octopus"),
                row(OID_C, &[OID_A, OID_B], 3, "Mer", "m@x", "merge"),
                row(OID_B, &[OID_A], 2, "Ann", "ann@example.com", "subject"),
                row(OID_A, &[], 1, "Root", "r@x", "root"),
            ]
        );
    }

    #[test]
    fn builds_exact_columnar_arrays() {
        let batches = unwrap(
            parser(opts(ObjectFormat::Sha1))
                .parse_all(&bytes!(record(OID_C, &[OID_A, OID_B]), record(OID_A, &[]))),
        );
        let batch = &batches[0];
        assert_eq!(batch.count, 2);
        assert_eq!(batch.oid_len(), 20);
        assert_eq!(batch.oids.len(), 40);
        assert_eq!(batch.parent_offsets, [0, 2, 2]);
        assert_eq!(batch.parent_oids.len(), 40);
        assert_eq!(batch.is_merge, [true, false]);
        assert_eq!(batch.author_times, [1_700_000_000, 1_700_000_000]);
    }

    #[test]
    fn accepts_upper_case_hex() {
        let input = record(&OID_A.to_uppercase(), &[&OID_B.to_uppercase()]);
        assert_eq!(rows(&input, opts(ObjectFormat::Sha1))[0].oid, OID_A);
    }

    #[test]
    fn parses_sha256_ids_with_oid_len_32() {
        let a = "e".repeat(64);
        let b = "f".repeat(64);
        let r = rows(
            &bytes!(record(&a, &[&b]), record(&b, &[])),
            opts(ObjectFormat::Sha256),
        );
        let got: Vec<_> = r
            .iter()
            .map(|x| (x.oid.clone(), x.parents.clone()))
            .collect();
        assert_eq!(got, [(a, vec![b.clone()]), (b, vec![])]);
    }

    #[test]
    fn emits_a_batch_every_batch_size_commits_and_the_rest_at_end() {
        let mut p = parser(GraphRecordParserOptions {
            batch_size: 2,
            ..opts(ObjectFormat::Sha1)
        });
        let input = bytes!(record(OID_A, &[]), record(OID_B, &[]), record(OID_C, &[]));
        let first = p.push(&input);
        assert_eq!(first.iter().map(|b| b.count).collect::<Vec<_>>(), [2]);
        assert_eq!(first[0].oids.len(), 40);
        let tail = unwrap(p.end());
        assert_eq!(tail.iter().map(|b| b.count).collect::<Vec<_>>(), [1]);
        let all: Vec<_> = first.into_iter().chain(tail).collect();
        let oids: Vec<_> = batch_rows(&all).into_iter().map(|r| r.oid).collect();
        assert_eq!(oids, [OID_A, OID_B, OID_C]);
    }

    #[test]
    fn grows_the_parent_column_for_many_parent_merges() {
        let parents: Vec<String> = (0..9).map(|i| i.to_string().repeat(40)).collect();
        let refs: Vec<&str> = parents.iter().map(String::as_str).collect();
        let r = rows(
            &bytes!(record(OID_A, &refs), record(OID_B, &refs)),
            opts(ObjectFormat::Sha1),
        );
        assert_eq!(r[1].parents, parents);
    }

    #[test]
    fn keeps_only_the_first_parent_with_first_parent_but_still_reports_merges() {
        let r = rows(
            &record(OID_C, &[OID_A, OID_B]),
            GraphRecordParserOptions {
                first_parent: true,
                ..opts(ObjectFormat::Sha1)
            },
        );
        assert_eq!(r[0].parents, [OID_A]);
        assert!(r[0].is_merge);
    }

    #[test]
    fn decodes_unicode_names_and_subjects_invalid_utf_8_becomes_u_fffd() {
        let r = rows(
            &bytes!(
                record_with(
                    OID_A,
                    &[],
                    "1",
                    "Zoë".as_bytes(),
                    "z@x",
                    "Fix ✓ 😀".as_bytes()
                ),
                record_with(OID_B, &[], "1", &bytes!("Bad", [0xff]), "b@x", &[0xc3]),
            ),
            opts(ObjectFormat::Sha1),
        );
        let got: Vec<_> = r.into_iter().map(|x| (x.name, x.subject)).collect();
        assert_eq!(
            got,
            [
                ("Zoë".to_owned(), "Fix ✓ 😀".to_owned()),
                ("Bad\u{fffd}".to_owned(), "\u{fffd}".to_owned()),
            ]
        );
    }

    #[test]
    fn is_chunk_invariant_down_to_1_byte_chunks_including_inside_utf_8() {
        let input = bytes!(
            record_with(
                OID_C,
                &[OID_A, OID_B],
                "3",
                "Zoë".as_bytes(),
                "z@x",
                "merge ✓".as_bytes()
            ),
            record_with(OID_A, &[], "1", "日本".as_bytes(), "j@x", "😀".as_bytes()),
        );
        let expected = rows(&input, opts(ObjectFormat::Sha1));
        let chunked = unwrap(feed_chunks(
            parser(GraphRecordParserOptions {
                batch_size: 1,
                ..opts(ObjectFormat::Sha1)
            }),
            &one_byte_chunks(&input),
        ));
        assert_eq!(batch_rows(&chunked), expected);
    }

    fn parse(input: &[u8], format: ObjectFormat) -> Result<Vec<ColumnarBatch>> {
        parser(opts(format)).parse_all(input)
    }

    #[test]
    fn rejects_a_record_without_the_rs_sentinel() {
        let d = expect_parse_error(
            parse(format!("{OID_A}\0\0").as_bytes(), ObjectFormat::Sha1),
            "RS sentinel",
        );
        assert_eq!(record_of(&d), Some(0));
    }

    #[test]
    fn rejects_a_wrong_field_count_too_many_fields_without_misaligning() {
        let first = record(OID_A, &[]);
        let extra = bytes!(
            &first[..first.len() - 1],
            [0],
            "extra",
            [0],
            record(OID_B, &[])
        );
        let d = expect_parse_error(parse(&extra, ObjectFormat::Sha1), "RS sentinel");
        assert_eq!(record_of(&d), Some(1));
    }

    #[test]
    fn rejects_a_wrong_field_count_too_few_fields() {
        expect_parse_error(
            parse(
                &bytes!("\x1e", OID_A, [0], "", [0], "1", [0], "n", [0], "e", [0]),
                ObjectFormat::Sha1,
            ),
            "ends inside a record",
        );
    }

    #[test]
    fn rejects_truncated_output() {
        expect_parse_error(
            parse(&record(OID_A, &[])[..30], ObjectFormat::Sha1),
            "ends inside a record",
        );
    }

    #[test]
    fn rejects_ids_of_the_wrong_length_or_not_hex() {
        let g = "g".repeat(40);
        expect_parse_error(
            parse(&record(OID_A, &[]), ObjectFormat::Sha256),
            "wrong length",
        );
        expect_parse_error(
            parse(&record(&g, &[]), ObjectFormat::Sha1),
            "not hexadecimal",
        );
        expect_parse_error(
            parse(&record(OID_A, &[&g]), ObjectFormat::Sha1),
            "parent id is not hexadecimal",
        );
        expect_parse_error(
            parse(&record(OID_A, &[&OID_B[1..]]), ObjectFormat::Sha1),
            "parent list is malformed",
        );
        expect_parse_error(
            parse(
                &record(OID_A, &[&format!("{OID_B}x{OID_C}")]),
                ObjectFormat::Sha1,
            ),
            "parent list is malformed",
        );
        expect_parse_error(
            parse(
                &record(OID_A, &[&format!("{OID_B}  {}", &OID_C[1..])]),
                ObjectFormat::Sha1,
            ),
            "parent",
        );
    }

    #[test]
    fn rejects_a_non_numeric_time() {
        let soon = record_with(OID_A, &[], "soon", b"Ann", "a@x", b"s");
        expect_parse_error(parse(&soon, ObjectFormat::Sha1), "author time");
        let empty = record_with(OID_A, &[], "", b"Ann", "a@x", b"s");
        expect_parse_error(parse(&empty, ObjectFormat::Sha1), "author time");
    }

    #[test]
    fn returns_records_parsed_before_the_error_from_push_and_then_stops() {
        let mut p = parser(GraphRecordParserOptions {
            batch_size: 1,
            ..opts(ObjectFormat::Sha1)
        });
        let out = p.push(&bytes!(record(OID_A, &[]), "garbage\0"));
        assert_eq!(out.iter().map(|b| b.count).collect::<Vec<_>>(), [1]);
        assert_eq!(p.error().map(AppError::code), Some(ErrorCode::ParseError));
        assert_empty(&p.push(&record(OID_B, &[])));
        assert!(p.end().is_err());
    }

    #[test]
    fn rejects_invalid_options_programmer_errors() {
        // A zero batch size is refused; the object format enum makes other id lengths
        // unrepresentable and `usize` makes fractional sizes impossible.
        let r = GraphRecordParser::new(GraphRecordParserOptions {
            batch_size: 0,
            ..opts(ObjectFormat::Sha1)
        });
        let e = r.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(e.cause().unwrap().message.contains("batchSize"));
    }
}

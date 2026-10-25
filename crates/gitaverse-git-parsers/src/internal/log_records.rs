//! Sentinel-framed `-z` log records of a fixed field count. Port of `internal/log-records.ts`.

use gitaverse_kernel::AppError;

use super::bytes::{DelimiterSplitter, NUL, RS};
use super::errors::{Near, parse_error};

/// Reads sentinel-framed `-z` log records of a fixed field count (`FormatSpec` log formats):
/// each record is `RS field1 NUL field2 NUL ... fieldN NUL`. The first field of every record
/// must start with RS, so a wrong field count is detected at the next record (or at end of
/// input) and is never silently realigned.
#[derive(Debug)]
pub(crate) struct FixedRecordReader {
    parser: &'static str,
    count: usize,
    splitter: DelimiterSplitter,
    fields: Vec<Vec<u8>>,
    records: usize,
}

impl FixedRecordReader {
    pub(crate) fn new(parser: &'static str, field_count: usize) -> Self {
        Self {
            parser,
            count: field_count,
            splitter: DelimiterSplitter::new(NUL),
            fields: Vec::new(),
            records: 0,
        }
    }

    /// Records completed so far.
    #[cfg(test)]
    pub(crate) fn records(&self) -> usize {
        self.records
    }

    /// Feeds a chunk; `on_record` receives the fields of each complete record (the sentinel
    /// removed) and its index, and returns an error to stop. Returns the first error.
    pub(crate) fn push(
        &mut self,
        chunk: &[u8],
        mut on_record: impl FnMut(Vec<Vec<u8>>, usize) -> Option<AppError>,
    ) -> Option<AppError> {
        let Self {
            parser,
            count,
            splitter,
            fields,
            records,
        } = self;
        let mut failure = None;
        splitter.push(chunk, |token| {
            if fields.is_empty() {
                if let Some((&RS, rest)) = token.split_first() {
                    fields.push(rest.to_vec());
                } else {
                    failure = Some(parse_error(
                        parser,
                        "record does not start with the RS sentinel",
                        Some(*records),
                        Some(Near::Bytes(token)),
                    ));
                    return false;
                }
            } else {
                fields.push(token.to_vec());
            }
            if fields.len() < *count {
                return true;
            }
            let complete = std::mem::take(fields);
            failure = on_record(complete, *records);
            *records += 1;
            failure.is_none()
        });
        failure
    }

    /// Checks that the input ended on a record boundary.
    pub(crate) fn end(&mut self) -> Option<AppError> {
        if !self.fields.is_empty() || self.splitter.pending_len() > 0 {
            let rest = self.splitter.rest();
            return Some(parse_error(
                self.parser,
                "output ends inside a record (field count mismatch)",
                Some(self.records),
                Some(Near::Bytes(&rest)),
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;
    use crate::test_util::{bytes, reason_of};

    const RS_S: &str = "\x1e";

    fn run(input: &[u8], count: usize) -> (Vec<Vec<String>>, Option<String>) {
        let mut reader = FixedRecordReader::new("test", count);
        let mut records = Vec::new();
        let e1 = reader.push(input, |fields, _| {
            records.push(
                fields
                    .iter()
                    .map(|f| String::from_utf8_lossy(f).into_owned())
                    .collect(),
            );
            None
        });
        let e2 = e1.or_else(|| reader.end());
        (records, e2.map(|e| reason_of(e.details())))
    }

    #[test]
    fn reads_sentinel_framed_records() {
        let input = bytes!(RS_S, "a", [0], "b", [0], RS_S, "c", [0], "d", [0]);
        assert_eq!(
            run(&input, 2),
            (
                vec![vec!["a".into(), "b".into()], vec!["c".into(), "d".into()]],
                None
            )
        );
    }

    #[test]
    fn detects_a_missing_sentinel_field_count_too_high_at_the_next_record() {
        let input = bytes!(
            RS_S,
            "a",
            [0],
            "b",
            [0],
            "extra",
            [0],
            RS_S,
            "c",
            [0],
            "d",
            [0]
        );
        let (records, error) = run(&input, 2);
        assert_eq!(records, vec![vec!["a".to_owned(), "b".to_owned()]]);
        assert!(error.unwrap().contains("RS sentinel"));
    }

    #[test]
    fn detects_a_record_cut_short_at_end_of_input() {
        let a = bytes!(RS_S, "a", [0]);
        assert!(run(&a, 2).1.unwrap().contains("ends inside a record"));
        let b = bytes!(RS_S, "a", [0], "b");
        assert!(run(&b, 2).1.unwrap().contains("ends inside a record"));
    }

    #[test]
    fn stops_at_the_first_callback_error() {
        let mut reader = FixedRecordReader::new("test", 1);
        let mut calls = 0;
        let input = bytes!(RS_S, "a", [0], RS_S, "b", [0]);
        let e = reader.push(&input, |_, _| {
            calls += 1;
            Some(parse_error("test", "stop", None, None))
        });
        assert_eq!(calls, 1);
        assert_eq!(e.map(|e| e.code()), Some(ErrorCode::ParseError));
        assert_eq!(reader.records(), 1);
    }
}

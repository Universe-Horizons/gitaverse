//! Byte helpers for the unit and property tests (port of `src/__fixtures__/bytes.ts` and
//! `src/__fixtures__/views.ts`). Test code only.

use std::fmt::Debug;

use gitaverse_domain::Oid;
use gitaverse_graph::ColumnarBatch;
use gitaverse_kernel::{AppError, DetailValue, ErrorCode, ErrorDetails, Result};
use serde::Serialize;

use crate::StreamingParser;

/// Anything that can be appended to a test input.
pub(crate) trait Part {
    fn put(&self, out: &mut Vec<u8>);
}

impl Part for str {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.as_bytes());
    }
}

impl Part for String {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.as_bytes());
    }
}

impl Part for [u8] {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }
}

impl<const N: usize> Part for [u8; N] {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }
}

impl Part for Vec<u8> {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }
}

impl<T: Part + ?Sized> Part for &T {
    fn put(&self, out: &mut Vec<u8>) {
        (**self).put(out);
    }
}

/// Concatenates strings (UTF-8) and raw byte arrays.
macro_rules! bytes {
    ($($part:expr),* $(,)?) => {{
        #[allow(unused_mut, reason = "an empty invocation does not push")]
        let mut out: Vec<u8> = Vec::new();
        $( $crate::test_util::Part::put(&$part, &mut out); )*
        out
    }};
}
pub(crate) use bytes;

/// `fields`, each followed by NUL.
macro_rules! nul_terminated {
    ($($part:expr),* $(,)?) => {{
        #[allow(unused_mut, reason = "an empty invocation does not push")]
        let mut out: Vec<u8> = Vec::new();
        $( $crate::test_util::Part::put(&$part, &mut out); out.push(0); )*
        out
    }};
}
pub(crate) use nul_terminated;

/// `fields` (a slice of parts), each followed by NUL.
pub(crate) fn nul_join<P: Part>(fields: &[P]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        f.put(&mut out);
        out.push(0);
    }
    out
}

pub(crate) const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const OID_C: &str = "cccccccccccccccccccccccccccccccccccccccc";
pub(crate) const OID_D: &str = "dddddddddddddddddddddddddddddddddddddddd";
pub(crate) const OID_256: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
pub(crate) const ZERO_OID: &str = "0000000000000000000000000000000000000000";

/// A parsed object id (tests only).
pub(crate) fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

/// Every byte as its own chunk.
pub(crate) fn one_byte_chunks(b: &[u8]) -> Vec<&[u8]> {
    b.chunks(1).collect()
}

/// Feeds `chunks` to a fresh streaming parser and collects every record.
pub(crate) fn feed_chunks<P: StreamingParser>(
    mut parser: P,
    chunks: &[&[u8]],
) -> Result<Vec<P::Record>> {
    let mut out = Vec::new();
    for c in chunks {
        out.extend(parser.push(c));
    }
    out.extend(parser.end()?);
    Ok(out)
}

/// Asserts that `v` is empty, printing it otherwise.
pub(crate) fn assert_empty<T: Debug>(v: &[T]) {
    assert_eq!(v.len(), 0, "expected no items, got {v:?}");
}

/// Unwraps an Ok result or fails the test with the error.
pub(crate) fn unwrap<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected Ok, got {e:?}"),
    }
}

/// The `reason` detail of a parse error.
pub(crate) fn reason_of(details: &ErrorDetails) -> String {
    details
        .get("reason")
        .and_then(DetailValue::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Asserts an Err with code `ParseError` whose reason contains one of the `|`-separated
/// alternatives of `reason` (the TS tests use regular expressions of plain words), and returns
/// its details.
pub(crate) fn expect_parse_error<T: Debug>(r: Result<T>, reason: &str) -> ErrorDetails {
    let e: AppError = match r {
        Ok(v) => panic!("expected a ParseError, got Ok({v:?})"),
        Err(e) => e,
    };
    assert_eq!(e.code(), ErrorCode::ParseError, "{e:?}");
    let actual = reason_of(e.details());
    assert!(
        reason.is_empty() || reason.split('|').any(|alt| actual.contains(alt)),
        "reason {actual:?} does not match {reason:?}"
    );
    e.details().clone()
}

/// The `record` detail of a parse error.
pub(crate) fn record_of(details: &ErrorDetails) -> Option<i64> {
    details.get("record").and_then(DetailValue::as_i64)
}

/// Readable projection of one commit of a graph batch (port of `GraphRow`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphRow {
    pub(crate) oid: String,
    pub(crate) parents: Vec<String>,
    pub(crate) time: i64,
    pub(crate) name: String,
    pub(crate) email: String,
    pub(crate) subject: String,
    pub(crate) is_merge: bool,
}

/// Lower-case hex of `bytes`.
pub(crate) fn hex_of(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// One row per commit of the batches, in order (port of `batchRows`).
pub(crate) fn batch_rows(batches: &[ColumnarBatch]) -> Vec<GraphRow> {
    let mut rows = Vec::new();
    for b in batches {
        let len = b.oid_len();
        for i in 0..b.count {
            let from = b.parent_offsets[i] as usize;
            let to = b.parent_offsets[i + 1] as usize;
            rows.push(GraphRow {
                oid: hex_of(&b.oids[i * len..(i + 1) * len]),
                parents: (from..to)
                    .map(|p| hex_of(&b.parent_oids[p * len..(p + 1) * len]))
                    .collect(),
                time: b.author_times[i],
                name: b.author_names[i].clone(),
                email: b.author_emails[i].clone(),
                subject: b.subjects[i].clone(),
                is_merge: b.is_merge[i],
            });
        }
    }
    rows
}

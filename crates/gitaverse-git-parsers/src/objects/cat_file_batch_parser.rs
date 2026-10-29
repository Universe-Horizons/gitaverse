//! `git cat-file --batch` / `--batch-check` / `--batch-command` responses. Port of
//! `objects/cat-file-batch-parser.ts`.

use gitaverse_domain::Oid;
use gitaverse_kernel::AppError;
use serde::{Deserialize, Serialize};

use crate::internal::bytes::{DelimiterSplitter, LF};
use crate::internal::errors::{Near, parse_error};
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::oid_value;

const PARSER: &str = "cat-file batch";

/// Initial content buffer reservation; larger objects grow the buffer as bytes arrive, so a
/// bogus size never triggers a huge allocation up front.
const MAX_INITIAL_RESERVE: usize = 1 << 20;

/// The type of a git object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectType {
    /// A file's content.
    Blob,
    /// A directory listing.
    Tree,
    /// A commit.
    Commit,
    /// An annotated tag.
    Tag,
}

impl ObjectType {
    /// The type's name as git prints it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Commit => "commit",
            Self::Tag => "tag",
        }
    }

    fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "blob" => Self::Blob,
            "tree" => Self::Tree,
            "commit" => Self::Commit,
            "tag" => Self::Tag,
            _ => return None,
        })
    }
}

/// One response of `git cat-file --batch`, `--batch-check` or `--batch-command`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CatFileRecord {
    /// The object exists.
    Found {
        /// Its id.
        oid: Oid,
        /// Its type.
        object_type: ObjectType,
        /// The full object size, even when `content` was truncated.
        size: u64,
        /// The object's bytes (`size` long unless `truncated`); `None` in `--batch-check` /
        /// `info` mode.
        content: Option<Vec<u8>>,
        /// `content` holds only the first `max_content_bytes` bytes of the object.
        truncated: bool,
    },
    /// No object matches the request.
    Missing {
        /// The request as git echoed it.
        name: String,
    },
    /// Several objects match an abbreviated request.
    Ambiguous {
        /// The request as git echoed it.
        name: String,
    },
}

/// Options of [`CatFileBatchParser`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CatFileBatchParserOptions {
    /// Responses carry object content (`--batch`, `contents`); default true.
    pub contents: bool,
    /// Keep at most this many content bytes per object (default: unlimited). A larger object is
    /// consumed to the end but its record carries only the first `max_content_bytes` bytes and
    /// `truncated: true`, so memory stays bounded whatever git sends (`Blob::truncated`).
    pub max_content_bytes: Option<usize>,
}

impl Default for CatFileBatchParserOptions {
    fn default() -> Self {
        Self {
            contents: true,
            max_content_bytes: None,
        }
    }
}

/// Frames the stdout of a `git cat-file --batch` / `--batch-check` / `--batch-command` process
/// (default format) into one record per request, chunk-safely: a header line `<oid> <type>
/// <size>`, then (with contents) exactly `size` bytes and a LF; or `<name> missing` / `<name>
/// ambiguous`. Content is copied as it arrives (capped by `max_content_bytes`); binary content
/// with any bytes (LF, NUL) is fine.
///
/// Failures (from `end`/`parse_all`): `ParseError` for an unknown header, a missing LF after the
/// content, or input that ends inside a response.
#[derive(Debug)]
pub struct CatFileBatchParser {
    driver: Driver<CatFileGrammar>,
}

impl CatFileBatchParser {
    /// A parser with `opts`.
    pub fn new(opts: CatFileBatchParserOptions) -> Self {
        Self {
            driver: Driver::new(CatFileGrammar {
                contents: opts.contents,
                max: opts.max_content_bytes.unwrap_or(usize::MAX),
                header: DelimiterSplitter::new(LF),
                pending: None,
                need_lf: false,
                records: 0,
            }),
        }
    }
}

impl Default for CatFileBatchParser {
    fn default() -> Self {
        Self::new(CatFileBatchParserOptions::default())
    }
}

impl_streaming_parser!(CatFileBatchParser, CatFileRecord);

/// The response whose content is being read; `buf` holds the first `keep` of `size` bytes.
#[derive(Debug)]
struct Pending {
    oid: Oid,
    object_type: ObjectType,
    size: u64,
    keep: u64,
    buf: Vec<u8>,
    got: u64,
}

#[derive(Debug)]
struct CatFileGrammar {
    contents: bool,
    max: usize,
    header: DelimiterSplitter,
    pending: Option<Pending>,
    need_lf: bool,
    records: usize,
}

/// `^([0-9a-f]{40}|[0-9a-f]{64}) (blob|tree|commit|tag) (\d{1,15})$`.
fn found_header(text: &str) -> Option<(&str, ObjectType, u64)> {
    let mut parts = text.split(' ');
    let (oid, kind, size) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || !(oid.len() == 40 || oid.len() == 64)
        || !oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        || !(1..=15).contains(&size.len())
        || !size.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((oid, ObjectType::from_name(kind)?, size.parse().ok()?))
}

impl Grammar for CatFileGrammar {
    type Record = CatFileRecord;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<CatFileRecord>) {
        let mut at = 0;
        while at < chunk.len() && !sink.failed() {
            let rest = chunk.get(at..).unwrap_or(&[]);
            if let Some(p) = self.pending.as_mut() {
                let remaining = p.size - p.got;
                let take = usize::try_from(remaining).map_or(rest.len(), |r| r.min(rest.len()));
                let take_u64 = u64::try_from(take).unwrap_or(u64::MAX);
                let room = usize::try_from(p.keep.saturating_sub(p.got)).unwrap_or(usize::MAX);
                let kept = take.min(room);
                p.buf.extend_from_slice(rest.get(..kept).unwrap_or(&[]));
                p.got += take_u64;
                at += take;
                if p.got == p.size
                    && let Some(p) = self.pending.take()
                {
                    self.need_lf = true;
                    sink.emit(CatFileRecord::Found {
                        oid: p.oid,
                        object_type: p.object_type,
                        size: p.size,
                        truncated: p.keep < p.size,
                        content: Some(p.buf),
                    });
                }
                continue;
            }
            if self.need_lf {
                if rest.first() != Some(&LF) {
                    sink.fail(parse_error(
                        PARSER,
                        "object content is not followed by LF",
                        Some(self.records),
                        None,
                    ));
                    return;
                }
                self.need_lf = false;
                at += 1;
                continue;
            }
            // Header mode: hand the splitter bytes up to and including the first LF only,
            // because content bytes after it must not be split.
            let end = memchr::memchr(LF, rest).map_or(rest.len(), |i| i + 1);
            let mut line = None;
            self.header.push(rest.get(..end).unwrap_or(&[]), |l| {
                line = Some(l.to_vec());
                true
            });
            at += end;
            if let Some(line) = line {
                self.on_header(&line, sink);
            }
        }
    }

    fn finish(&mut self, sink: &mut Sink<CatFileRecord>) {
        if self.pending.is_some() || self.need_lf || self.header.pending_len() > 0 {
            sink.fail(parse_error(
                PARSER,
                "output ends inside a response",
                Some(self.records),
                None,
            ));
        }
    }
}

impl CatFileGrammar {
    fn on_header(&mut self, line: &[u8], sink: &mut Sink<CatFileRecord>) {
        let text = decode_utf8(line);
        let record = self.records;
        self.records += 1;
        if let Some((oid_text, object_type, size)) = found_header(&text) {
            let oid = oid_value(PARSER, oid_text, Some(record));
            // The header pattern only admits valid object ids.
            debug_assert!(oid.is_ok(), "invalid oid in a matched cat-file header");
            let oid = match oid {
                Ok(oid) => oid,
                Err(e) => {
                    sink.fail(AppError::internal(format!(
                        "cat-file header oid rejected: {e}"
                    )));
                    return;
                }
            };
            if !self.contents {
                sink.emit(CatFileRecord::Found {
                    oid,
                    object_type,
                    size,
                    content: None,
                    truncated: false,
                });
                return;
            }
            if size == 0 {
                self.need_lf = true;
                sink.emit(CatFileRecord::Found {
                    oid,
                    object_type,
                    size: 0,
                    content: Some(Vec::new()),
                    truncated: false,
                });
                return;
            }
            let keep = size.min(u64::try_from(self.max).unwrap_or(u64::MAX));
            let reserve = usize::try_from(keep)
                .unwrap_or(usize::MAX)
                .min(MAX_INITIAL_RESERVE);
            self.pending = Some(Pending {
                oid,
                object_type,
                size,
                keep,
                buf: Vec::with_capacity(reserve),
                got: 0,
            });
            return;
        }
        // `^(.*) (missing|ambiguous)$`.
        let other = text
            .strip_suffix(" missing")
            .map(|n| (n, false))
            .or_else(|| text.strip_suffix(" ambiguous").map(|n| (n, true)));
        match other {
            Some((name, ambiguous)) if !name.is_empty() => {
                let name = name.to_owned();
                sink.emit(if ambiguous {
                    CatFileRecord::Ambiguous { name }
                } else {
                    CatFileRecord::Missing { name }
                });
            }
            _ => {
                sink.fail(parse_error(
                    PARSER,
                    "unexpected response header",
                    Some(record),
                    Some(Near::Text(&text)),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::{ErrorCode, Result};

    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_256, OID_A, OID_B, bytes, expect_parse_error, feed_chunks, oid, one_byte_chunks, unwrap,
    };

    fn found(
        o: &str,
        t: ObjectType,
        size: u64,
        content: Option<&[u8]>,
        truncated: bool,
    ) -> CatFileRecord {
        CatFileRecord::Found {
            oid: oid(o),
            object_type: t,
            size,
            content: content.map(<[u8]>::to_vec),
            truncated,
        }
    }

    fn parse(input: &[u8]) -> Result<Vec<CatFileRecord>> {
        CatFileBatchParser::default().parse_all(input)
    }

    const BLOB: &[u8] = b"line 1\nline 2\0binary\n";

    #[test]
    fn frames_found_missing_and_ambiguous_responses_with_binary_content() {
        let input = bytes!(
            format!("{OID_A} blob {}\n", BLOB.len()),
            BLOB,
            "\n",
            "HEAD:nope missing\n",
            "deadbeef ambiguous\n",
            format!("{OID_B} blob 0\n"),
            "\n",
            format!("{OID_256} tree 3\n"),
            [1, 2, 3],
            "\n",
        );
        assert_eq!(
            unwrap(parse(&input)),
            [
                found(OID_A, ObjectType::Blob, 21, Some(BLOB), false),
                CatFileRecord::Missing {
                    name: "HEAD:nope".into()
                },
                CatFileRecord::Ambiguous {
                    name: "deadbeef".into()
                },
                found(OID_B, ObjectType::Blob, 0, Some(b""), false),
                found(OID_256, ObjectType::Tree, 3, Some(&[1, 2, 3]), false),
            ]
        );
    }

    #[test]
    fn parses_batch_check_headers_without_content() {
        let input = format!("{OID_A} commit 218\n{OID_B} tag 140\nname with space missing\n");
        let r = CatFileBatchParser::new(CatFileBatchParserOptions {
            contents: false,
            max_content_bytes: None,
        })
        .parse_all(input.as_bytes());
        assert_eq!(
            unwrap(r),
            [
                found(OID_A, ObjectType::Commit, 218, None, false),
                found(OID_B, ObjectType::Tag, 140, None, false),
                CatFileRecord::Missing {
                    name: "name with space".into()
                },
            ]
        );
    }

    #[test]
    fn caps_content_at_max_content_bytes_consumes_the_rest_and_flags_the_record() {
        let input = bytes!(
            format!("{OID_A} blob 10\n"),
            "0123456789",
            "\n",
            format!("{OID_B} blob 3\n"),
            "abc",
            "\n",
            format!("{OID_256} blob 4\n"),
            "wxyz",
            "\n",
        );
        let capped = |max| {
            CatFileBatchParser::new(CatFileBatchParserOptions {
                contents: true,
                max_content_bytes: Some(max),
            })
        };
        let r = unwrap(capped(4).parse_all(&input));
        assert_eq!(
            r,
            [
                found(OID_A, ObjectType::Blob, 10, Some(b"0123"), true),
                found(OID_B, ObjectType::Blob, 3, Some(b"abc"), false),
                found(OID_256, ObjectType::Blob, 4, Some(b"wxyz"), false),
            ]
        );
        // A cap of 0 keeps nothing but still frames every response.
        let none = unwrap(capped(0).parse_all(&input));
        let view: Vec<_> = none
            .iter()
            .map(|x| match x {
                CatFileRecord::Found {
                    size,
                    content,
                    truncated,
                    ..
                } => (*size, content.as_ref().map(Vec::len), *truncated),
                _ => panic!("unexpected {x:?}"),
            })
            .collect();
        assert_eq!(
            view,
            [(10, Some(0), true), (3, Some(0), true), (4, Some(0), true)]
        );
        // The cap does not change how the stream is framed, whatever the chunking.
        assert_eq!(unwrap(feed_chunks(capped(4), &one_byte_chunks(&input))), r);
    }

    #[test]
    fn emits_a_response_as_soon_as_its_content_is_complete() {
        let mut p = CatFileBatchParser::default();
        assert_empty(&p.push(format!("{OID_A} blob 4\nab").as_bytes()));
        assert_eq!(p.push(b"cd").len(), 1);
        assert_empty(&p.push(b"\n"));
        assert_empty(&unwrap(p.end()));
    }

    #[test]
    fn is_chunk_invariant_even_when_content_contains_lf() {
        let input = bytes!(
            format!("{OID_A} blob {}\n", BLOB.len()),
            BLOB,
            "\n",
            "x missing\n",
            format!("{OID_B} blob 1\n"),
            "\n",
            "\n",
        );
        assert_eq!(
            unwrap(feed_chunks(
                CatFileBatchParser::default(),
                &one_byte_chunks(&input)
            )),
            unwrap(parse(&input))
        );
    }

    #[test]
    fn rejects_malformed_responses() {
        let cases: [(&str, Vec<u8>, &str); 6] = [
            (
                "an unknown header",
                b"what is this\n".to_vec(),
                "unexpected response header",
            ),
            (
                "an empty header",
                b"\n".to_vec(),
                "unexpected response header",
            ),
            (
                "a missing LF after the content",
                bytes!(format!("{OID_A} blob 2\n"), "abX"),
                "not followed by LF",
            ),
            (
                "truncated content",
                bytes!(format!("{OID_A} blob 10\n"), "abc"),
                "ends inside a response",
            ),
            (
                "a missing final LF",
                bytes!(format!("{OID_A} blob 1\n"), "a"),
                "ends inside a response",
            ),
            (
                "an unterminated header",
                format!("{OID_A} blob").into_bytes(),
                "ends inside a response",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(parse(&input), reason);
        }
    }

    #[test]
    fn rejects_found_headers_that_do_not_match_the_pattern() {
        let z40 = "z".repeat(40);
        for header in [
            format!("{OID_A} blob 1 extra"),
            format!("{} blob 1", &OID_A[..39]),
            format!("{z40} blob 1"),
            format!("{OID_A} blob 1234567890123456"),
            format!("{OID_A} blob 1x"),
            " missing".to_owned(),
        ] {
            expect_parse_error(
                parse(format!("{header}\n").as_bytes()),
                "unexpected response header",
            );
        }
        let d = expect_parse_error(
            parse(&bytes!(format!("{OID_A} blob 0\n\n"), "bogus\n")),
            "unexpected response header",
        );
        assert_eq!(crate::test_util::record_of(&d), Some(1));
    }

    #[test]
    fn stops_after_an_error() {
        let mut p = CatFileBatchParser::default();
        p.push(b"bogus\n");
        assert_eq!(p.error().map(AppError::code), Some(ErrorCode::ParseError));
        assert_empty(&p.push(format!("{OID_A} blob 0\n\n").as_bytes()));
    }
}

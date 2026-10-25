//! Full commit records. Port of `log/commit-record-parser.ts`.

use gitaverse_domain::{Commit, SignatureState, SignatureStatus, parse_trailers};
use gitaverse_kernel::{AppError, Result};

use crate::internal::errors::{Near, parse_error};
use crate::internal::log_records::FixedRecordReader;
use crate::internal::signature::make_signature;
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::decode_owned;
use crate::internal::values::{oid_list_value, oid_value};

const PARSER: &str = "log commit";
const BASE_FIELDS: usize = 13;
const SIGNATURE_FIELDS: usize = 3;

/// Options of [`CommitRecordParser`]; must match the `FormatSpec::commit_full` call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommitRecordParserOptions {
    /// The format includes `%G? %GS %GK`.
    pub signatures: bool,
}

/// `%G?` letters (git-log(1) "PRETTY FORMATS").
fn signature_state(letter: &str) -> Option<SignatureState> {
    Some(match letter {
        "G" => SignatureState::Good,
        "B" => SignatureState::Bad,
        "U" => SignatureState::Untrusted,
        "X" => SignatureState::Expired,
        "Y" => SignatureState::ExpiredKey,
        "R" => SignatureState::Revoked,
        "E" => SignatureState::MissingKey,
        "N" => SignatureState::None,
        _ => return None,
    })
}

/// Drops the newline(s) git appends to `%b`.
fn trim_body(body: &str) -> &str {
    body.trim_end_matches(['\n', '\r'])
}

fn field(f: &[String], i: usize) -> &str {
    f.get(i).map_or("", String::as_str)
}

fn to_commit(f: &[String], signatures: bool, record: usize) -> Result<Commit> {
    let rec = Some(record);
    let oid = oid_value(PARSER, field(f, 0), rec)?;
    let tree = oid_value(PARSER, field(f, 1), rec)?;
    let parents = oid_list_value(PARSER, field(f, 2), rec)?;
    let (at, a_iso, ct, c_iso) = (field(f, 5), field(f, 6), field(f, 9), field(f, 10));
    let author = make_signature(field(f, 3), field(f, 4), at, a_iso);
    let committer = make_signature(field(f, 7), field(f, 8), ct, c_iso);
    let (Some(author), Some(committer)) = (author, committer) else {
        let near = format!("{at} {a_iso} {ct} {c_iso}");
        return Err(parse_error(
            PARSER,
            "invalid author or committer date",
            rec,
            Some(Near::Text(&near)),
        ));
    };
    let body = trim_body(field(f, 12)).to_owned();
    let trailers = parse_trailers(&body).trailers;
    let mut commit = Commit {
        oid,
        tree,
        parents,
        author,
        committer,
        subject: field(f, 11).to_owned(),
        body,
        signature: None,
        trailers: Some(trailers),
    };
    if !signatures {
        return Ok(commit);
    }
    let (g, signer, key) = (field(f, 13), field(f, 14), field(f, 15));
    let Some(state) = signature_state(g) else {
        return Err(parse_error(
            PARSER,
            "unknown signature status",
            rec,
            Some(Near::Text(g)),
        ));
    };
    commit.signature = Some(SignatureStatus {
        state,
        signer: (!signer.is_empty()).then(|| signer.to_owned()),
        key: (!key.is_empty()).then(|| key.to_owned()),
    });
    Ok(commit)
}

/// Parses full commit records: `git log -z --format=<FormatSpec::commit_full(caps, o).format>`
/// or `git show -s -z --format=...` (the details tier). Subjects follow `%s` (the first paragraph
/// joined into one line); `body` is `%b` without its trailing newlines; `trailers` come from the
/// final paragraph of the body. Signature fields (`%G?`, `%GS`, `%GK`) are read only when
/// `signatures` is true, which must match the format.
///
/// Failures (from `end`/`parse_all`): `ParseError` on a sentinel or field count mismatch, an
/// invalid OID, an invalid date or an unknown `%G?` letter.
#[derive(Debug)]
pub struct CommitRecordParser {
    driver: Driver<CommitGrammar>,
}

impl CommitRecordParser {
    /// A parser for records formatted with the same `signatures` flag.
    pub fn new(opts: CommitRecordParserOptions) -> Self {
        let fields = BASE_FIELDS + if opts.signatures { SIGNATURE_FIELDS } else { 0 };
        Self {
            driver: Driver::new(CommitGrammar {
                signatures: opts.signatures,
                reader: FixedRecordReader::new(PARSER, fields),
            }),
        }
    }
}

impl_streaming_parser!(CommitRecordParser, Commit);

#[derive(Debug)]
struct CommitGrammar {
    signatures: bool,
    reader: FixedRecordReader,
}

impl Grammar for CommitGrammar {
    type Record = Commit;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<Commit>) {
        let signatures = self.signatures;
        let e = self
            .reader
            .push(chunk, |fields, index| -> Option<AppError> {
                let text: Vec<String> = fields.iter().map(|f| decode_owned(f)).collect();
                match to_commit(&text, signatures, index) {
                    Ok(c) => {
                        sink.emit(c);
                        None
                    }
                    Err(e) => Some(e),
                }
            });
        sink.check(e);
    }

    fn finish(&mut self, sink: &mut Sink<Commit>) {
        sink.check(self.reader.end());
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_domain::{Signature, Trailer};

    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_A, OID_B, OID_C, OID_D, bytes, expect_parse_error, feed_chunks, nul_join, oid,
        one_byte_chunks, unwrap,
    };

    #[derive(Clone)]
    struct Fields {
        h: String,
        t: String,
        p: String,
        a_n: String,
        a_e: String,
        at: String,
        a_i: String,
        c_n: String,
        c_e: String,
        ct: String,
        c_i: String,
        s: String,
        b: String,
        sig: Option<[String; 3]>,
    }

    impl Default for Fields {
        fn default() -> Self {
            Self {
                h: OID_A.into(),
                t: OID_D.into(),
                p: String::new(),
                a_n: "Ann".into(),
                a_e: "ann@example.com".into(),
                at: "1700000000".into(),
                a_i: "2023-11-14T22:13:20+01:00".into(),
                c_n: "Cid".into(),
                c_e: "cid@example.com".into(),
                ct: "1700000100".into(),
                c_i: "2023-11-14T22:15:00-05:30".into(),
                s: "Subject".into(),
                b: String::new(),
                sig: None,
            }
        }
    }

    fn sig(g: &str, signer: &str, key: &str) -> [String; 3] {
        [g.into(), signer.into(), key.into()]
    }

    fn commit(f: &Fields) -> Vec<u8> {
        let mut all = vec![
            f.h.clone(),
            f.t.clone(),
            f.p.clone(),
            f.a_n.clone(),
            f.a_e.clone(),
            f.at.clone(),
            f.a_i.clone(),
            f.c_n.clone(),
            f.c_e.clone(),
            f.ct.clone(),
            f.c_i.clone(),
            f.s.clone(),
            f.b.clone(),
        ];
        if let Some(s) = &f.sig {
            all.extend(s.iter().cloned());
        }
        bytes!("\x1e", nul_join(&all))
    }

    fn parse(input: &[u8], signatures: bool) -> Result<Vec<Commit>> {
        CommitRecordParser::new(CommitRecordParserOptions { signatures }).parse_all(input)
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&unwrap(parse(b"", false)));
    }

    #[test]
    fn parses_a_root_commit_with_signatures_dates_and_offsets() {
        assert_eq!(
            unwrap(parse(&commit(&Fields::default()), false)),
            [Commit {
                oid: oid(OID_A),
                tree: oid(OID_D),
                parents: vec![],
                author: Signature {
                    name: "Ann".into(),
                    email: "ann@example.com".into(),
                    time: 1_700_000_000,
                    offset_minutes: 60
                },
                committer: Signature {
                    name: "Cid".into(),
                    email: "cid@example.com".into(),
                    time: 1_700_000_100,
                    offset_minutes: -330
                },
                subject: "Subject".into(),
                body: String::new(),
                signature: None,
                trailers: Some(vec![]),
            }]
        );
    }

    #[test]
    fn parses_merge_and_octopus_parents() {
        let input = bytes!(
            commit(&Fields {
                h: OID_D.into(),
                p: format!("{OID_A} {OID_B} {OID_C}"),
                ..Fields::default()
            }),
            commit(&Fields {
                p: OID_B.into(),
                ..Fields::default()
            }),
        );
        let parents: Vec<_> = unwrap(parse(&input, false))
            .into_iter()
            .map(|c| c.parents)
            .collect();
        assert_eq!(
            parents,
            [vec![oid(OID_A), oid(OID_B), oid(OID_C)], vec![oid(OID_B)]]
        );
    }

    #[test]
    fn trims_the_trailing_newlines_of_b_and_extracts_trailers() {
        let c = unwrap(parse(
            &commit(&Fields {
                b: "Body line\r\n\nSigned-off-by: A <a@x>\nReviewed-by: B <b@x>\n\n".into(),
                ..Fields::default()
            }),
            false,
        ))
        .remove(0);
        assert_eq!(
            c.body,
            "Body line\r\n\nSigned-off-by: A <a@x>\nReviewed-by: B <b@x>"
        );
        assert_eq!(
            c.trailers,
            Some(vec![
                Trailer::new("Signed-off-by", "A <a@x>"),
                Trailer::new("Reviewed-by", "B <b@x>"),
            ])
        );
    }

    #[test]
    fn keeps_unicode_tabs_and_the_rs_byte_inside_a_body() {
        let c = unwrap(parse(
            &commit(&Fields {
                s: "Zoë ✓ 😀".into(),
                b: "a\tb\x1ec".into(),
                ..Fields::default()
            }),
            false,
        ))
        .remove(0);
        assert_eq!(c.subject, "Zoë ✓ 😀");
        assert_eq!(c.body, "a\tb\x1ec");
    }

    #[test]
    fn maps_g_letters_to_signature_states() {
        let cases = [
            ("G", SignatureState::Good),
            ("B", SignatureState::Bad),
            ("U", SignatureState::Untrusted),
            ("X", SignatureState::Expired),
            ("Y", SignatureState::ExpiredKey),
            ("R", SignatureState::Revoked),
            ("E", SignatureState::MissingKey),
            ("N", SignatureState::None),
        ];
        for (letter, state) in cases {
            let c = unwrap(parse(
                &commit(&Fields {
                    sig: Some(sig(letter, "Signer <s@x>", "ABCDEF")),
                    ..Fields::default()
                }),
                true,
            ))
            .remove(0);
            assert_eq!(
                c.signature,
                Some(SignatureStatus {
                    state,
                    signer: Some("Signer <s@x>".into()),
                    key: Some("ABCDEF".into())
                })
            );
        }
    }

    #[test]
    fn omits_empty_signer_and_key() {
        let c = unwrap(parse(
            &commit(&Fields {
                sig: Some(sig("N", "", "")),
                ..Fields::default()
            }),
            true,
        ))
        .remove(0);
        assert_eq!(
            c.signature,
            Some(SignatureStatus {
                state: SignatureState::None,
                signer: None,
                key: None
            })
        );
    }

    #[test]
    fn rejects_an_unknown_g_letter() {
        expect_parse_error(
            parse(
                &commit(&Fields {
                    sig: Some(sig("?", "", "")),
                    ..Fields::default()
                }),
                true,
            ),
            "signature status",
        );
    }

    #[test]
    fn detects_a_signatures_flag_that_does_not_match_the_format() {
        // 16 fields read as 13: the 14th field does not start with RS.
        expect_parse_error(
            parse(
                &commit(&Fields {
                    sig: Some(sig("N", "", "")),
                    ..Fields::default()
                }),
                false,
            ),
            "RS sentinel",
        );
        // 13 fields read as 16: output ends inside a record.
        expect_parse_error(
            parse(&commit(&Fields::default()), true),
            "ends inside a record",
        );
    }

    #[test]
    fn rejects_an_invalid_field() {
        let d = Fields::default;
        let cases = [
            (
                "oid",
                Fields {
                    h: "nope".into(),
                    ..d()
                },
                "object id",
            ),
            (
                "tree",
                Fields {
                    t: "nope".into(),
                    ..d()
                },
                "object id",
            ),
            (
                "parents",
                Fields {
                    p: format!("{OID_A} x"),
                    ..d()
                },
                "object id",
            ),
            (
                "author time",
                Fields {
                    at: "x".into(),
                    ..d()
                },
                "date",
            ),
            (
                "author offset",
                Fields {
                    a_i: "yesterday".into(),
                    ..d()
                },
                "date",
            ),
            (
                "committer time",
                Fields {
                    ct: String::new(),
                    ..d()
                },
                "date",
            ),
            (
                "committer offset",
                Fields {
                    c_i: String::new(),
                    ..d()
                },
                "date",
            ),
        ];
        for (_what, fields, reason) in cases {
            expect_parse_error(parse(&commit(&fields), false), reason);
        }
    }

    #[test]
    fn is_chunk_invariant() {
        let input = bytes!(
            commit(&Fields {
                s: "é😀".into(),
                b: "x\n\nKey: v".into(),
                ..Fields::default()
            }),
            commit(&Fields {
                h: OID_B.into(),
                p: OID_A.into(),
                ..Fields::default()
            }),
        );
        assert_eq!(
            unwrap(feed_chunks(
                CommitRecordParser::new(CommitRecordParserOptions::default()),
                &one_byte_chunks(&input)
            )),
            unwrap(parse(&input, false))
        );
    }
}

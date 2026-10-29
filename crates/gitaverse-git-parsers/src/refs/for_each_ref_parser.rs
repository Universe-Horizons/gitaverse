//! `git for-each-ref` records. Port of `refs/for-each-ref-parser.ts`.

use gitaverse_domain::{AheadBehind, Ref, RefObjectType, RefTrack, Signature, TagAnnotation};
use gitaverse_kernel::{AppError, Result};

use crate::format::{FOR_EACH_REF_ATOMS, ForEachRefAtom};
use crate::internal::bytes::{DelimiterSplitter, LF, NUL, RS};
use crate::internal::errors::{Near, parse_error};
use crate::internal::signature::parse_raw_date;
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::decode_owned;
use crate::internal::values::{oid_value, ref_name_value};

const PARSER: &str = "for-each-ref";

/// The values of one record, by atom (absent when the atom was not requested).
struct Fields([Option<String>; FOR_EACH_REF_ATOMS.len()]);

impl Fields {
    fn get(&self, atom: ForEachRefAtom) -> Option<&str> {
        self.0.get(atom as usize).and_then(Option::as_deref)
    }

    /// The value, or `""` when the atom was not requested.
    fn text(&self, atom: ForEachRefAtom) -> &str {
        self.get(atom).unwrap_or("")
    }
}

/// A run of 1 or more ASCII digits as a count.
fn count(s: &str) -> Option<u32> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

/// `%(upstream:track,nobracket)`: `ahead 1, behind 2`, `ahead 1`, `behind 2`, `gone` or empty.
fn parse_track(text: &str) -> Option<RefTrack> {
    if text == "gone" {
        return Some(RefTrack {
            ahead: 0,
            behind: 0,
            gone: Some(true),
        });
    }
    // `^(?:ahead (\d+))?(?:, )?(?:behind (\d+))?$`, without a leading or trailing `, `.
    let mut rest = text;
    let mut ahead = 0;
    let mut behind = 0;
    if let Some(after) = rest.strip_prefix("ahead ") {
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        ahead = count(after.get(..digits)?)?;
        rest = after.get(digits..)?;
    }
    rest = rest.strip_prefix(", ").unwrap_or(rest);
    if let Some(after) = rest.strip_prefix("behind ") {
        behind = count(after)?;
        rest = "";
    }
    if !rest.is_empty() || text.starts_with(", ") || text.ends_with(", ") {
        return None;
    }
    Some(RefTrack {
        ahead,
        behind,
        gone: None,
    })
}

/// `%(taggeremail)` includes the angle brackets.
fn strip_brackets(email: &str) -> &str {
    email
        .strip_prefix('<')
        .and_then(|e| e.strip_suffix('>'))
        .unwrap_or(email)
}

fn to_annotation(f: &Fields, record: usize) -> Result<Option<TagAnnotation>> {
    let Some(subject) = f.get(ForEachRefAtom::ContentsSubject) else {
        return Ok(None);
    };
    // Drops the newline(s) git appends to `%(contents:body)`.
    let body = f.text(ForEachRefAtom::ContentsBody).trim_end_matches('\n');
    let name = f.text(ForEachRefAtom::TaggerName);
    let date = f.text(ForEachRefAtom::TaggerDateRaw);
    if date.is_empty() && name.is_empty() {
        return Ok(Some(TagAnnotation {
            tagger: None,
            subject: subject.to_owned(),
            body: body.to_owned(),
            signature: None,
        }));
    }
    let Some((time, offset_minutes)) = parse_raw_date(date) else {
        return Err(parse_error(
            PARSER,
            "invalid tagger date",
            Some(record),
            Some(Near::Text(date)),
        ));
    };
    Ok(Some(TagAnnotation {
        tagger: Some(Signature {
            name: name.to_owned(),
            email: strip_brackets(f.text(ForEachRefAtom::TaggerEmail)).to_owned(),
            time,
            offset_minutes,
        }),
        subject: subject.to_owned(),
        body: body.to_owned(),
        signature: None,
    }))
}

fn object_type(text: &str) -> Option<RefObjectType> {
    Some(match text {
        "commit" => RefObjectType::Commit,
        "tag" => RefObjectType::Tag,
        "tree" => RefObjectType::Tree,
        "blob" => RefObjectType::Blob,
        _ => return None,
    })
}

fn to_ref(f: &Fields, record: usize) -> Result<Ref> {
    let rec = Some(record);
    let name = ref_name_value(PARSER, f.text(ForEachRefAtom::RefName), rec)?;
    let oid = oid_value(PARSER, f.text(ForEachRefAtom::ObjectName), rec)?;
    let type_text = f.get(ForEachRefAtom::ObjectType).unwrap_or("commit");
    let Some(object_type) = object_type(type_text) else {
        return Err(parse_error(
            PARSER,
            "unknown object type",
            rec,
            Some(Near::Text(type_text)),
        ));
    };
    let mut r = Ref {
        name,
        oid,
        object_type,
        peeled: None,
        is_head: f.get(ForEachRefAtom::Head) == Some("*"),
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    };
    let peeled = f.text(ForEachRefAtom::PeeledObjectName);
    if !peeled.is_empty() {
        r.peeled = Some(oid_value(PARSER, peeled, rec)?);
    }
    let upstream = f.text(ForEachRefAtom::Upstream);
    if !upstream.is_empty() {
        let u = ref_name_value(PARSER, upstream, rec)?;
        let track_text = f.text(ForEachRefAtom::UpstreamTrack);
        let Some(track) = parse_track(track_text) else {
            return Err(parse_error(
                PARSER,
                "unexpected upstream tracking text",
                rec,
                Some(Near::Text(track_text)),
            ));
        };
        let remote = f.text(ForEachRefAtom::UpstreamRemoteName);
        r.upstream = Some(u);
        r.upstream_remote = (!remote.is_empty()).then(|| remote.to_owned());
        r.track = Some(track);
    }
    let worktree = f.text(ForEachRefAtom::WorktreePath);
    if !worktree.is_empty() {
        r.worktree_path = Some(worktree.to_owned());
    }
    if r.object_type == RefObjectType::Tag {
        r.annotation = to_annotation(f, record)?;
    }
    if let Some(ab) = f
        .get(ForEachRefAtom::AheadBehindHead)
        .filter(|s| !s.is_empty())
    {
        let parsed = ab
            .split_once(' ')
            .and_then(|(a, b)| Some((count(a)?, count(b)?)));
        let Some((ahead, behind)) = parsed else {
            return Err(parse_error(
                PARSER,
                "unexpected ahead-behind text",
                rec,
                Some(Near::Text(ab)),
            ));
        };
        r.ahead_behind_head = Some(AheadBehind { ahead, behind });
    }
    Ok(r)
}

/// Parses `git for-each-ref --format=<FormatSpec::for_each_ref(caps, o).format>`. Pass the
/// `atoms` of the same `FormatSpec` call: each record is the atoms' values separated by NUL and
/// ended by `NUL RS LF`, so values may contain LF (`%(worktreepath)`, tag bodies).
///
/// `annotation` is filled for tag objects when the annotation atoms were requested;
/// `ahead_behind_head` when `%(ahead-behind:HEAD)` was. `track` is set whenever an upstream is
/// configured (`gone: true` when it no longer exists).
///
/// Failures (from `end`/`parse_all`): `ParseError` on a framing mismatch (wrong field count,
/// missing record terminator), an invalid ref name or OID, or unexpected tracking text.
#[derive(Debug)]
pub struct ForEachRefParser {
    driver: Driver<RefGrammar>,
}

impl ForEachRefParser {
    /// A parser for records of `atoms` (the atoms of the format, in order:
    /// `FormatSpec::for_each_ref(...).atoms`).
    ///
    /// # Errors
    ///
    /// `Internal` (a programmer error) when `atoms` is empty or lacks `refname` or
    /// `objectname`.
    pub fn new(atoms: &[ForEachRefAtom]) -> Result<Self> {
        if atoms.is_empty() {
            return Err(AppError::internal("ForEachRefParser: at least one atom"));
        }
        if !atoms.contains(&ForEachRefAtom::RefName) || !atoms.contains(&ForEachRefAtom::ObjectName)
        {
            return Err(AppError::internal(
                "ForEachRefParser: refname and objectname are required",
            ));
        }
        Ok(Self {
            driver: Driver::new(RefGrammar {
                splitter: DelimiterSplitter::new(NUL),
                state: RefState {
                    atoms: atoms.to_vec(),
                    values: Vec::with_capacity(atoms.len()),
                    records: 0,
                },
            }),
        })
    }

    /// A parser for atoms given by name (the text inside `%(...)`).
    ///
    /// # Errors
    ///
    /// `Internal` (a programmer error) for an unknown atom name, and as [`Self::new`].
    pub fn from_names(names: &[&str]) -> Result<Self> {
        let atoms = names
            .iter()
            .map(|n| {
                ForEachRefAtom::from_name(n).ok_or_else(|| {
                    AppError::internal(format!("ForEachRefParser: unknown atom {n}"))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Self::new(&atoms)
    }
}

impl_streaming_parser!(ForEachRefParser, Ref);

#[derive(Debug)]
struct RefGrammar {
    splitter: DelimiterSplitter,
    state: RefState,
}

#[derive(Debug)]
struct RefState {
    atoms: Vec<ForEachRefAtom>,
    values: Vec<String>,
    records: usize,
}

impl Grammar for RefGrammar {
    type Record = Ref;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<Ref>) {
        let Self { splitter, state } = self;
        splitter.push(chunk, |token| {
            let e = state.on_token(token, sink);
            sink.check(e)
        });
    }

    fn finish(&mut self, sink: &mut Sink<Ref>) {
        let rest = self.splitter.rest();
        let s = &self.state;
        let terminated = rest == [RS, LF];
        let clean = s.values.is_empty() && (terminated || (rest.is_empty() && s.records == 0));
        if !clean {
            sink.fail(parse_error(
                PARSER,
                "output ends inside a record",
                Some(s.records),
                Some(Near::Bytes(&rest)),
            ));
        }
    }
}

impl RefState {
    fn on_token(&mut self, token: &[u8], sink: &mut Sink<Ref>) -> Option<AppError> {
        let starts_with_terminator = token.starts_with(&[RS, LF]);
        let mut value = token;
        if self.values.is_empty() && self.records > 0 {
            // The previous record's `RS LF` terminator precedes this record's first value.
            if !starts_with_terminator {
                return Some(parse_error(
                    PARSER,
                    "record terminator missing (field count mismatch)",
                    Some(self.records),
                    Some(Near::Bytes(token)),
                ));
            }
            value = token.get(2..).unwrap_or(&[]);
        } else if starts_with_terminator {
            // A terminator where a value belongs: git produced fewer fields than the atoms.
            return Some(parse_error(
                PARSER,
                "record terminator inside a record (field count mismatch)",
                Some(self.records),
                Some(Near::Bytes(token)),
            ));
        }
        self.values.push(decode_owned(value));
        if self.values.len() < self.atoms.len() {
            return None;
        }
        let mut fields = Fields(Default::default());
        for (atom, v) in self.atoms.iter().zip(std::mem::take(&mut self.values)) {
            if let Some(slot) = fields.0.get_mut(*atom as usize) {
                *slot = Some(v);
            }
        }
        let r = to_ref(&fields, self.records);
        self.records += 1;
        match r {
            Ok(r) => {
                sink.emit(r);
                None
            }
            Err(e) => Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gitaverse_domain::RefName;
    use gitaverse_kernel::ErrorCode;

    use super::*;
    use crate::StreamingParser;
    use crate::format::{FormatCapabilities, FormatSpec, GitVersion, RefEnrichName};
    use crate::test_util::assert_empty;
    use crate::test_util::{
        OID_A, OID_B, bytes, expect_parse_error, feed_chunks, oid, one_byte_chunks, unwrap,
    };

    use ForEachRefAtom as A;

    fn caps() -> FormatCapabilities {
        FormatCapabilities {
            version: GitVersion {
                major: 2,
                minor: 43,
                patch: 0,
                raw: "2.43.0".into(),
            },
            ahead_behind_format: true,
        }
    }

    fn base() -> Vec<ForEachRefAtom> {
        FormatSpec::for_each_ref(&caps(), &[]).atoms
    }

    fn enriched() -> Vec<ForEachRefAtom> {
        FormatSpec::for_each_ref(
            &caps(),
            &[RefEnrichName::Annotation, RefEnrichName::AheadBehindHead],
        )
        .atoms
    }

    /// One for-each-ref record for `atoms`, values defaulting to empty.
    fn rec(values: &[(ForEachRefAtom, &str)], atoms: &[ForEachRefAtom]) -> Vec<u8> {
        let map: BTreeMap<_, _> = values.iter().copied().collect();
        let mut out = Vec::new();
        for a in atoms {
            out.extend_from_slice(map.get(a).copied().unwrap_or("").as_bytes());
            out.push(0);
        }
        out.extend_from_slice(b"\x1e\n");
        out
    }

    fn branch(name: &str, extra: &[(ForEachRefAtom, &str)]) -> Vec<u8> {
        let mut values = vec![
            (A::RefName, name),
            (A::ObjectName, OID_A),
            (A::ObjectType, "commit"),
            (A::Head, " "),
        ];
        values.extend_from_slice(extra);
        rec(&values, &base())
    }

    fn parse_with(input: &[u8], atoms: &[ForEachRefAtom]) -> Result<Vec<Ref>> {
        ForEachRefParser::new(atoms).unwrap().parse_all(input)
    }

    fn parse(input: &[u8]) -> Result<Vec<Ref>> {
        parse_with(input, &base())
    }

    fn rn(s: &str) -> RefName {
        RefName::parse(s).unwrap()
    }

    fn plain(name: &str, oid_hex: &str, object_type: RefObjectType) -> Ref {
        Ref {
            name: rn(name),
            oid: oid(oid_hex),
            object_type,
            peeled: None,
            is_head: false,
            upstream: None,
            upstream_remote: None,
            track: None,
            worktree_path: None,
            annotation: None,
            ahead_behind_head: None,
        }
    }

    #[test]
    fn returns_nothing_for_a_repository_without_refs() {
        assert_empty(&unwrap(parse(b"")));
    }

    #[test]
    fn parses_branches_head_and_worktree_paths_with_lf() {
        let input = bytes!(
            branch(
                "refs/heads/main",
                &[(A::Head, "*"), (A::WorktreePath, "/repo/with\nnewline")]
            ),
            branch("refs/heads/feature", &[]),
        );
        assert_eq!(
            unwrap(parse(&input)),
            [
                Ref {
                    is_head: true,
                    worktree_path: Some("/repo/with\nnewline".into()),
                    ..plain("refs/heads/main", OID_A, RefObjectType::Commit)
                },
                plain("refs/heads/feature", OID_A, RefObjectType::Commit),
            ]
        );
    }

    #[test]
    fn parses_upstream_tracking() {
        let cases = [
            ("ahead 3, behind 2", (3, 2, None)),
            ("ahead 1", (1, 0, None)),
            ("behind 7", (0, 7, None)),
            ("", (0, 0, None)),
            ("gone", (0, 0, Some(true))),
        ];
        for (track, (ahead, behind, gone)) in cases {
            let r = unwrap(parse(&branch(
                "refs/heads/main",
                &[
                    (A::Upstream, "refs/remotes/origin/main"),
                    (A::UpstreamRemoteName, "origin"),
                    (A::UpstreamTrack, track),
                ],
            )))
            .remove(0);
            assert_eq!(r.upstream, Some(rn("refs/remotes/origin/main")));
            assert_eq!(r.upstream_remote.as_deref(), Some("origin"));
            assert_eq!(
                r.track,
                Some(RefTrack {
                    ahead,
                    behind,
                    gone
                }),
                "{track:?}"
            );
        }
    }

    #[test]
    fn omits_upstream_remote_for_a_local_upstream() {
        let r = unwrap(parse(&branch(
            "refs/heads/x",
            &[(A::Upstream, "refs/heads/main")],
        )))
        .remove(0);
        assert_eq!(r.upstream_remote, None);
        assert_eq!(
            r.track,
            Some(RefTrack {
                ahead: 0,
                behind: 0,
                gone: None
            })
        );
    }

    #[test]
    fn rejects_tracking_text() {
        for track in ["ahead x", ", behind 1", "ahead 1, ", "sideways"] {
            expect_parse_error(
                parse(&branch(
                    "refs/heads/main",
                    &[(A::Upstream, "refs/heads/x"), (A::UpstreamTrack, track)],
                )),
                "tracking text",
            );
        }
    }

    #[test]
    fn parses_annotated_tags_with_tagger_peeled_id_and_body() {
        let e = enriched();
        let input = bytes!(
            rec(
                &[
                    (A::RefName, "refs/tags/v1"),
                    (A::ObjectName, OID_B),
                    (A::ObjectType, "tag"),
                    (A::PeeledObjectName, OID_A),
                    (A::Head, " "),
                    (A::TaggerName, "Zoë"),
                    (A::TaggerEmail, "<zoe@example.com>"),
                    (A::TaggerDateRaw, "1700000000 -0130"),
                    (A::ContentsSubject, "Release 1"),
                    (A::ContentsBody, "Notes\nline 2\n\n"),
                    (A::AheadBehindHead, "0 4"),
                ],
                &e
            ),
            rec(
                &[
                    (A::RefName, "refs/tags/light"),
                    (A::ObjectName, OID_A),
                    (A::ObjectType, "commit"),
                    (A::ContentsSubject, "commit subject"),
                    (A::AheadBehindHead, "2 0"),
                ],
                &e
            ),
            rec(
                &[
                    (A::RefName, "refs/tags/old"),
                    (A::ObjectName, OID_B),
                    (A::ObjectType, "tag"),
                    (A::PeeledObjectName, OID_A),
                    (A::ContentsSubject, "no tagger"),
                ],
                &e
            ),
        );
        let refs = unwrap(parse_with(&input, &e));
        assert_eq!(
            refs[0],
            Ref {
                peeled: Some(oid(OID_A)),
                annotation: Some(TagAnnotation {
                    tagger: Some(Signature {
                        name: "Zoë".into(),
                        email: "zoe@example.com".into(),
                        time: 1_700_000_000,
                        offset_minutes: -90
                    }),
                    subject: "Release 1".into(),
                    body: "Notes\nline 2".into(),
                    signature: None,
                }),
                ahead_behind_head: Some(AheadBehind {
                    ahead: 0,
                    behind: 4
                }),
                ..plain("refs/tags/v1", OID_B, RefObjectType::Tag)
            }
        );
        // Lightweight tags point at commits: no annotation.
        assert_eq!(refs[1].annotation, None);
        assert_eq!(
            refs[1].ahead_behind_head,
            Some(AheadBehind {
                ahead: 2,
                behind: 0
            })
        );
        assert_eq!(
            refs[2].annotation,
            Some(TagAnnotation {
                tagger: None,
                subject: "no tagger".into(),
                body: String::new(),
                signature: None
            })
        );
    }

    #[test]
    fn keeps_a_tagger_email_without_brackets_as_is() {
        let e = enriched();
        let t = unwrap(parse_with(
            &rec(
                &[
                    (A::RefName, "refs/tags/t"),
                    (A::ObjectName, OID_B),
                    (A::ObjectType, "tag"),
                    (A::TaggerName, "A"),
                    (A::TaggerEmail, "plain@x"),
                    (A::TaggerDateRaw, "1 +0000"),
                    (A::ContentsSubject, "s"),
                ],
                &e,
            ),
            &e,
        ))
        .remove(0);
        assert_eq!(t.annotation.unwrap().tagger.unwrap().email, "plain@x");
    }

    #[test]
    fn works_with_a_minimal_atom_list_no_objecttype_commit_assumed() {
        let atoms = [A::RefName, A::ObjectName];
        assert_eq!(
            unwrap(parse_with(
                &bytes!("refs/heads/x", [0], OID_A, [0], "\x1e\n"),
                &atoms
            )),
            [plain("refs/heads/x", OID_A, RefObjectType::Commit)]
        );
    }

    #[test]
    fn rejects_malformed_records() {
        let x = branch("refs/heads/x", &[]);
        let cases: [(&str, Vec<u8>, &str); 10] = [
            (
                "an invalid ref name",
                branch("refs/heads/a..b", &[]),
                "ref name",
            ),
            (
                "an invalid oid",
                rec(
                    &[(A::RefName, "refs/heads/x"), (A::ObjectName, "zz")],
                    &base(),
                ),
                "object id",
            ),
            (
                "an unknown object type",
                rec(
                    &[
                        (A::RefName, "refs/heads/x"),
                        (A::ObjectName, OID_A),
                        (A::ObjectType, "blobby"),
                    ],
                    &base(),
                ),
                "object type",
            ),
            (
                "an invalid peeled id",
                rec(
                    &[
                        (A::RefName, "refs/tags/x"),
                        (A::ObjectName, OID_A),
                        (A::ObjectType, "tag"),
                        (A::PeeledObjectName, "zz"),
                    ],
                    &base(),
                ),
                "object id",
            ),
            (
                "an invalid upstream",
                branch("refs/heads/x", &[(A::Upstream, "bad..up")]),
                "ref name",
            ),
            (
                "a missing terminator",
                x[..x.len() - 2].to_vec(),
                "ends inside",
            ),
            (
                "an unterminated last record",
                x[..x.len() - 1].to_vec(),
                "ends inside",
            ),
            (
                "too few fields at the end",
                bytes!("refs/heads/x", [0], OID_A, [0], "\x1e\n"),
                "ends inside",
            ),
            (
                "too few fields",
                bytes!(
                    "refs/heads/x",
                    [0],
                    OID_A,
                    [0],
                    "\x1e\n",
                    branch("refs/heads/y", &[])
                ),
                "terminator inside",
            ),
            (
                "too many fields",
                bytes!(
                    &x[..x.len() - 2],
                    "extra",
                    [0],
                    "\x1e\n",
                    branch("refs/heads/y", &[])
                ),
                "terminator missing",
            ),
        ];
        for (_what, input, reason) in cases {
            expect_parse_error(parse(&input), reason);
        }
    }

    #[test]
    fn rejects_invalid_annotation_and_ahead_behind_values() {
        let e = enriched();
        let tag = |values: &[(ForEachRefAtom, &str)]| {
            let mut all = vec![
                (A::RefName, "refs/tags/t"),
                (A::ObjectName, OID_B),
                (A::ObjectType, "tag"),
                (A::ContentsSubject, "s"),
            ];
            all.extend_from_slice(values);
            parse_with(&rec(&all, &e), &e)
        };
        expect_parse_error(
            tag(&[(A::TaggerName, "A"), (A::TaggerDateRaw, "yesterday")]),
            "tagger date",
        );
        expect_parse_error(tag(&[(A::AheadBehindHead, "x y")]), "ahead-behind");
        expect_parse_error(tag(&[(A::AheadBehindHead, "1 +2")]), "ahead-behind");
    }

    #[test]
    fn parses_refs_to_trees_and_blobs() {
        let to = |name: &str, oid_hex: &str, kind: &str| {
            rec(
                &[
                    (A::RefName, name),
                    (A::ObjectName, oid_hex),
                    (A::ObjectType, kind),
                    (A::Head, " "),
                ],
                &base(),
            )
        };
        let input = bytes!(
            to("refs/tags/t", OID_A, "tree"),
            to("refs/tags/b", OID_B, "blob")
        );
        assert_eq!(
            unwrap(parse(&input)),
            [
                plain("refs/tags/t", OID_A, RefObjectType::Tree),
                plain("refs/tags/b", OID_B, RefObjectType::Blob),
            ]
        );
    }

    #[test]
    fn is_chunk_invariant() {
        let input = bytes!(
            branch(
                "refs/heads/main",
                &[(A::Head, "*"), (A::WorktreePath, "/w/ä\nb")]
            ),
            branch("refs/heads/ü", &[]),
        );
        assert_eq!(
            unwrap(feed_chunks(
                ForEachRefParser::new(&base()).unwrap(),
                &one_byte_chunks(&input)
            )),
            unwrap(parse(&input))
        );
    }

    #[test]
    fn rejects_invalid_atom_lists_programmer_errors() {
        let msg = |r: Result<ForEachRefParser>| {
            let e = r.unwrap_err();
            assert_eq!(e.code(), ErrorCode::Internal);
            e.cause().unwrap().message.clone()
        };
        assert!(msg(ForEachRefParser::new(&[])).contains("at least one"));
        assert!(msg(ForEachRefParser::new(&[A::RefName])).contains("required"));
        assert!(
            msg(ForEachRefParser::from_names(&[
                "refname",
                "objectname",
                "bogus"
            ]))
            .contains("unknown atom")
        );
        assert!(ForEachRefParser::from_names(&["refname", "objectname"]).is_ok());
    }
}

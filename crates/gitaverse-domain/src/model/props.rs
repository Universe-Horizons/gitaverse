//! Property tests of the model (port of `model/model.prop.test.ts`), with the strategies that
//! mirror the shared arbitraries of `@gitaverse/testing/arb` (`arbOid`, `arbRefName`,
//! `arbRepoRelativePath`).

use proptest::prelude::*;

use super::errors::has_control_char;
use super::*;

/// Lower-case hex of `n` digits.
fn arb_hex(n: usize) -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(b"0123456789abcdef".to_vec()), n)
        .prop_map(|bytes| bytes.into_iter().map(char::from).collect())
}

fn arb_oid_text() -> impl Strategy<Value = String> {
    prop_oneof![arb_hex(40), arb_hex(64)]
}

/// `arbOid('any')`: hex of 20 or 32 random bytes.
fn arb_oid_any() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 20),
        prop::collection::vec(any::<u8>(), 32)
    ]
    .prop_map(|bytes| {
        bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat()
    })
}

/// Characters a ref component may contain, plus `.`, `@`, `{`, `}` whose placement rules the
/// filter enforces (git-check-ref-format(1)).
fn ref_chars() -> Vec<char> {
    let mut chars: Vec<char> =
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_+=,!#%&'\"$;<>|`.@{}"
            .chars()
            .collect();
    chars.extend(['é', 'ü', 'ß', '日', '本', '😀']);
    chars
}

fn valid_component(c: &str) -> bool {
    !c.is_empty()
        && c != "@"
        && !c.starts_with('.')
        && !c.ends_with('.')
        && !c.ends_with(".lock")
        && !c.contains("..")
        && !c.contains("@{")
}

/// `arbRefFragment`: one valid ref path component that never starts with `-`.
fn arb_ref_fragment() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(ref_chars()), 1..=12)
        .prop_map(|cs| cs.into_iter().collect::<String>())
        .prop_filter("valid ref component", |c| {
            valid_component(c) && !c.starts_with('-')
        })
}

/// `arbRefName`: fully qualified, valid ref names.
fn arb_ref_name() -> impl Strategy<Value = String> {
    let namespaces = vec![
        "refs/heads",
        "refs/tags",
        "refs/remotes/origin",
        "refs/remotes/upstream",
        "refs/notes",
        "refs/custom",
    ];
    (
        prop::sample::select(namespaces),
        prop::collection::vec(arb_ref_fragment(), 1..=3),
    )
        .prop_map(|(ns, rest)| format!("{ns}/{}", rest.join("/")))
}

/// `arbRepoRelativePath()`: segments with spaces, control characters, quotes, backslashes,
/// glob characters and non-ASCII; never `.`/`..` or NUL.
fn arb_repo_relative_path() -> impl Strategy<Value = String> {
    let mut chars: Vec<char> =
        "abcdefghijklmnopqrstuvwxyz0123456789ABCXYZ._-+=,;!@#$%&()[]{}*?~^'\"\\`"
            .chars()
            .collect();
    chars.extend([
        ' ', '\t', '\n', '\r', '\u{1}', '\u{7f}', 'é', 'ñ', 'ü', '日', '本', 'ф', '😀',
    ]);
    let segment = prop::collection::vec(prop::sample::select(chars), 1..=10)
        .prop_map(|cs| cs.into_iter().collect::<String>())
        .prop_filter("not . or ..", |s| s != "." && s != "..");
    prop::collection::vec(segment, 1..=4).prop_map(|segs| segs.join("/"))
}

/// Any string of up to `max` code points (fast-check `fc.string({ unit: 'binary' })`).
fn arb_text(max: usize) -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..=max).prop_map(|cs| cs.into_iter().collect())
}

/// One path segment of 1-8 code points without `/` or NUL.
fn arb_segment() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 1..=8)
        .prop_map(|cs| cs.into_iter().collect::<String>())
        .prop_filter("no / or NUL", |s| !s.contains(['/', '\0']))
}

fn arb_messy_path() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            arb_segment(),
            Just(".".to_owned()),
            Just(String::new()),
            Just("..".to_owned())
        ],
        0..=8,
    )
    .prop_map(|parts| parts.join("/"))
}

fn is_hex_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `/[\s~^:?*[\\]/`, with `\s` restricted to ASCII whitespace. The TS property uses JS `\s`,
/// which also matches non-ASCII spaces such as U+00A0, U+3000 and U+FEFF; `git check-ref-format`
/// accepts those, and so does `RefName::parse`, so the TS property only passes because
/// fast-check rarely generates them. Proptest does, so the Rust property states git's rule.
fn has_forbidden_ref_char(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_ascii_whitespace() || c == '\u{0B}' || "~^:?*[\\".contains(c))
}

proptest! {
    #[test]
    fn oid_bytes_round_trip(s in arb_oid_text()) {
        let oid = Oid::parse(&s).unwrap();
        let back = Oid::from_bytes(&oid.to_bytes()).unwrap();
        prop_assert_eq!(back.as_str(), s.as_str());
    }

    #[test]
    fn parse_oid_accepts_exactly_the_40_64_hex_strings(
        s in prop_oneof![arb_text(70), arb_hex(40), arb_hex(64)]
    ) {
        prop_assert_eq!(Oid::parse(&s).is_ok(), is_hex_oid(&s));
    }

    #[test]
    fn every_arb_oid_is_accepted_by_parse_oid_and_classified_by_oid_format(o in arb_oid_any()) {
        let oid = Oid::parse(&o).unwrap();
        prop_assert_eq!(oid.as_str(), o.as_str());
        let expected = if o.len() == 64 { ObjectFormat::Sha256 } else { ObjectFormat::Sha1 };
        prop_assert_eq!(oid.format(), expected);
    }

    #[test]
    fn every_arb_ref_name_is_accepted_by_parse_ref_name(r in arb_ref_name()) {
        let parsed = RefName::parse(&r).unwrap();
        prop_assert_eq!(parsed.as_str(), r.as_str());
    }

    #[test]
    fn every_arb_repo_relative_path_is_accepted_unchanged_by_parse_repo_relative_path(
        p in arb_repo_relative_path()
    ) {
        let parsed = RepoRelativePath::parse(&p).unwrap();
        prop_assert_eq!(parsed.as_str(), p.as_str());
    }

    #[test]
    fn parse_repo_relative_path_is_idempotent(s in arb_messy_path(), windows: bool, nfc: bool) {
        let options = ParseRepoRelativePathOptions { windows, nfc };
        if let Ok(first) = RepoRelativePath::parse_with(&s, options) {
            prop_assert_eq!(RepoRelativePath::parse_with(first.as_str(), options).unwrap(), first);
        }
    }

    #[test]
    fn accepted_results_never_start_with_slash_and_have_no_dot_or_dotdot_segments_or_doubled_slashes(
        s in arb_text(30),
        windows: bool,
    ) {
        let options = ParseRepoRelativePathOptions { windows, nfc: false };
        if let Ok(r) = RepoRelativePath::parse_with(&s, options) {
            let v = r.as_str();
            prop_assert!(!v.starts_with('/'));
            prop_assert!(!v.ends_with('/'));
            prop_assert!(!v.contains("//"));
            prop_assert!(!v.split('/').any(|x| x == "." || x == ".." || x.is_empty()));
            if windows {
                prop_assert!(!v.contains('\\'));
            }
        }
    }

    #[test]
    fn join_repo_path_keeps_the_base_prefix_and_never_doubles_separators(
        base in prop::sample::select(vec!["/", "/r", "/r/", "C:\\r", "C:\\r\\", "\\\\s\\h\\r"]),
        seg in arb_segment().prop_filter("plain segment", |s| s != "." && s != ".." && !s.contains('\\')),
    ) {
        if let (Ok(bp), Ok(rp)) = (RepoPath::parse(base), RepoRelativePath::parse(&seg)) {
            let out = bp.join(&rp);
            let sep = if base.contains('\\') { "\\" } else { "/" };
            prop_assert!(out.as_str().ends_with(&rp.as_str().replace('/', sep)));
            prop_assert!(RepoPath::parse(out.as_str()).is_ok());
            let body = out.as_str().strip_prefix("\\\\").unwrap_or(out.as_str());
            for pair in ["//", "\\\\", "/\\", "\\/"] {
                prop_assert!(!body.contains(pair));
            }
        }
    }

    #[test]
    fn accepted_ref_names_satisfy_the_documented_rules(tail in arb_text(24)) {
        if let Ok(r) = RefName::parse(&format!("refs/heads/{tail}")) {
            let s = r.as_str();
            prop_assert!(
                !s.contains("..") && !s.contains("@{") && !s.contains("//"),
                "dot-dot, at-brace or doubled slash in {:?}",
                s
            );
            prop_assert!(!has_forbidden_ref_char(s));
            prop_assert!(!s.ends_with('.') && !s.ends_with('/'));
            prop_assert!(s
                .split('/')
                .all(|c| !c.is_empty() && !c.starts_with('.') && !c.ends_with(".lock")));
            prop_assert!(!has_control_char(s));
        }
    }

    #[test]
    fn short_ref_and_ref_kind_are_total_over_valid_names_and_short_ref_never_grows_the_name(
        ns in prop::sample::select(vec!["heads", "tags", "remotes", "notes", "x"]),
        seg in arb_segment(),
    ) {
        if let Ok(r) = RefName::parse(&format!("refs/{ns}/{seg}")) {
            prop_assert!(r.short().len() <= r.as_str().len());
            let _kind: RefKind = r.kind();
        }
    }

    #[test]
    fn accepted_revspecs_have_no_leading_dash_and_no_control_characters(s in arb_text(30)) {
        prop_assert_eq!(
            Revspec::parse(&s).is_ok(),
            !s.is_empty() && !s.starts_with('-') && !has_control_char(&s)
        );
    }

    #[test]
    fn parse_of_format_equals_the_cleaned_identity(name in arb_text(20), email in arb_text(20)) {
        let formatted = Identity::new(name.clone(), email.clone()).to_string();
        let parsed = Identity::parse(&formatted).unwrap();
        let clean = |x: &str| {
            let stripped: String =
                x.chars().filter(|c| !matches!(c, '<' | '>' | '\n' | '\r' | '\0')).collect();
            crate::js::trim(&stripped).to_owned()
        };
        prop_assert_eq!(&parsed, &Identity::new(clean(&name), clean(&email)));
        prop_assert_eq!(parsed.to_string(), formatted);
    }
}

// Trailer properties.

fn arb_token() -> impl Strategy<Value = String> {
    "[A-Za-z0-9][A-Za-z0-9-]{0,10}"
}

/// `^[^\s\n\r][^\n\r]{0,20}$` with JS `\s` (which includes U+FEFF), then `trimEnd`.
fn arb_line() -> impl Strategy<Value = String> {
    "[^\\s\\n\\r\\x{FEFF}][^\\n\\r]{0,20}"
        .prop_filter("first char is not JS whitespace", |s: &String| {
            s.chars()
                .next()
                .is_some_and(|c| !crate::js::is_js_whitespace(c))
        })
        .prop_map(|s| crate::js::trim_end(&s).to_owned())
}

fn arb_value() -> impl Strategy<Value = String> {
    (
        arb_line(),
        prop::collection::vec(
            (prop::sample::select(vec![" ", "  ", "\t"]), arb_line()),
            0..=2,
        ),
    )
        .prop_map(|(first, rest)| {
            std::iter::once(first)
                .chain(rest.into_iter().map(|(ws, t)| format!("{ws}{t}")))
                .collect::<Vec<_>>()
                .join("\n")
        })
}

fn arb_trailers() -> impl Strategy<Value = Vec<Trailer>> {
    prop::collection::vec(
        (arb_token(), arb_value()).prop_map(|(token, value)| Trailer::new(token, value)),
        1..=5,
    )
}

fn arb_prose() -> impl Strategy<Value = String> {
    "[A-Za-z][A-Za-z .,]{0,30}"
}

proptest! {
    #[test]
    fn parse_recovers_what_format_wrote_after_a_prose_paragraph(
        prose in arb_prose(),
        trailers in arb_trailers(),
    ) {
        let body = format!("{prose}\n\n{}\n", format_trailers(&trailers));
        let parsed = parse_trailers(&body);
        prop_assert_eq!(parsed.trailers, trailers);
        prop_assert_eq!(parsed.body_without_trailers, prose);
    }

    #[test]
    fn format_of_parse_of_block_is_the_identity_on_canonical_blocks(trailers in arb_trailers()) {
        let block = format_trailers(&trailers);
        prop_assert_eq!(format_trailers(&parse_trailers(&block).trailers), block);
    }

    #[test]
    fn parse_of_format_trailers_equals_ts_and_body_without_trailers_is_empty_when_the_body_is_only_trailers(
        ts in arb_trailers()
    ) {
        let r = parse_trailers(&format_trailers(&ts));
        prop_assert_eq!(r.trailers, ts);
        prop_assert_eq!(r.body_without_trailers, "");
    }

    #[test]
    fn never_throws_body_without_trailers_is_a_prefix_of_the_body_and_nothing_is_lost_when_nothing_parses(
        body in arb_text(80)
    ) {
        let r = parse_trailers(&body);
        prop_assert!(body.starts_with(&r.body_without_trailers));
        if r.trailers.is_empty() {
            prop_assert_eq!(r.body_without_trailers, body);
        }
    }
}

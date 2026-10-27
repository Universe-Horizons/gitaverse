//! Port of `allowed-signers.test.ts` and `allowed-signers.prop.test.ts`.

use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;

use super::*;

const K1: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOnePieceOfTestKeyMaterial1111111111111111";
const K2: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOtwoPieceOfTestKeyMaterial2222222222222222";

fn ed(k: &str, c: &str) -> String {
    if c.is_empty() {
        format!("ssh-ed25519 {k}")
    } else {
        format!("ssh-ed25519 {k} {c}")
    }
}

fn key() -> PublicKeyLine {
    PublicKeyLine {
        key_type: "ssh-ed25519".into(),
        key: K1.into(),
        comment: "me@laptop".into(),
    }
}

fn sample() -> String {
    [
        "# managed by hand".to_owned(),
        String::new(),
        format!("alice@example.com {}", ed(K1, "alice laptop")),
        "this line is not understood".to_owned(),
        format!(
            "bob@example.com,carol@example.com namespaces=\"git,file\" {}",
            ed(K2, "")
        ),
        String::new(),
    ]
    .join("\n")
}

fn signer(
    principals: &[&str],
    options: Option<&str>,
    key: &str,
    comment: Option<&str>,
    line: usize,
) -> AllowedSigner {
    AllowedSigner {
        principals: principals.iter().map(|p| (*p).to_owned()).collect(),
        options: options.map(str::to_owned),
        key_type: "ssh-ed25519".into(),
        key: key.into(),
        comment: comment.map(str::to_owned),
        line,
    }
}

// --- parseAllowedSigners ---

#[test]
fn parses_principals_options_key_and_comment_with_1_based_line_numbers() {
    assert_eq!(
        parse_allowed_signers(&sample()),
        vec![
            signer(&["alice@example.com"], None, K1, Some("alice laptop"), 3),
            signer(
                &["bob@example.com", "carol@example.com"],
                Some("namespaces=\"git,file\""),
                K2,
                None,
                5
            ),
        ]
    );
}

#[test]
fn skips_comments_blanks_and_malformed_lines_an_empty_file_has_no_entries() {
    assert_eq!(parse_allowed_signers(""), Vec::<AllowedSigner>::new());
    assert_eq!(
        parse_allowed_signers("# x\n\n   \n  # y\nnonsense\n"),
        Vec::<AllowedSigner>::new()
    );
    assert_eq!(
        parse_allowed_signers("a@b.c ssh-ed25519 not*base64"),
        Vec::<AllowedSigner>::new()
    );
    assert_eq!(
        parse_allowed_signers("a@b.c ssh-ed25519"),
        Vec::<AllowedSigner>::new()
    );
    assert_eq!(
        parse_allowed_signers(&format!("ssh-ed25519 {K1}")),
        Vec::<AllowedSigner>::new()
    );
}

#[test]
fn handles_crlf_tabs_quoted_principals_with_spaces_and_options_containing_spaces() {
    let text = format!(
        "\"a b@x.org\"\t{}\r\ncarol@x.org valid-after=\"2024 01\" {}\r\n",
        ed(K1, ""),
        ed(K2, "")
    );
    let r = parse_allowed_signers(&text);
    let principals: Vec<Vec<String>> = r.iter().map(|s| s.principals.clone()).collect();
    assert_eq!(
        principals,
        vec![vec!["a b@x.org".to_owned()], vec!["carol@x.org".to_owned()]]
    );
    assert_eq!(r[1].options.as_deref(), Some("valid-after=\"2024 01\""));
}

#[test]
fn accepts_ecdsa_rsa_and_security_key_types_and_unicode_principals_comments() {
    let lines = [
        format!("ü@例え.jp ecdsa-sha2-nistp256 {K1} ключ"),
        format!("x@y ssh-rsa {K1}"),
        format!("x@y sk-ssh-ed25519@openssh.com {K1}"),
    ]
    .join("\n");
    let r = parse_allowed_signers(&lines);
    let types: Vec<&str> = r.iter().map(|s| s.key_type.as_str()).collect();
    assert_eq!(
        types,
        [
            "ecdsa-sha2-nistp256",
            "ssh-rsa",
            "sk-ssh-ed25519@openssh.com"
        ]
    );
    assert_eq!(r[0].principals, ["ü@例え.jp"]);
    assert_eq!(r[0].comment.as_deref(), Some("ключ"));
}

#[test]
fn copes_with_a_very_large_file() {
    let big = (0..20_000)
        .map(|i| format!("u{i}@x {}", ed(K1, "")))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(parse_allowed_signers(&big).len(), 20_000);
}

// --- parsePublicKey ---

#[test]
fn parses_type_key_and_comment_with_an_optional_key_prefix() {
    assert_eq!(
        parse_public_key(&format!("{}\n", ed(K1, "a b  c"))).unwrap(),
        PublicKeyLine {
            key_type: "ssh-ed25519".into(),
            key: K1.into(),
            comment: "a b  c".into(),
        }
    );
    assert!(parse_public_key(&format!("key::{}", ed(K1, ""))).is_ok());
}

// it.each: 7 rows
#[test]
fn parse_public_key_rejects() {
    for (name, input) in [
        ("empty", String::new()),
        ("one token", "ssh-ed25519".to_owned()),
        ("unknown type", format!("ssh-bogus {K1}")),
        ("plain word type", format!("hello {K1}")),
        ("bad base64", "ssh-ed25519 ###".to_owned()),
        ("multi line", format!("{}\n{}", ed(K1, ""), ed(K2, ""))),
        ("nul", format!("{}\0", ed(K1, ""))),
    ] {
        let r = parse_public_key(&input);
        assert_eq!(
            r.map_err(|e| e.code()).err(),
            Some(ErrorCode::InvalidArgument),
            "{name}"
        );
    }
}

#[test]
fn parse_public_key_follows_the_js_pattern_on_whitespace_edges() {
    // Not in TS: the hand-written matcher against the regex's corner cases.
    assert!(parse_public_key(&format!("ssh-ed25519\u{a0}{K1}")).is_err());
    assert!(parse_public_key(&format!("ssh-ed25519 {K1}\u{a0}c")).is_err());
    assert!(parse_public_key(&format!("ssh-ed25519 {K1} a\u{2028}b")).is_err());
    assert_eq!(
        parse_public_key(&format!("ssh-ed25519 \t {K1}\t\tc d "))
            .unwrap()
            .comment,
        "c d"
    );
    assert!(is_key_type("ssh-ed25519-cert-v01@openssh.com"));
    assert!(is_key_type("sk-ecdsa-sha2-nistp256@openssh.com"));
    assert!(!is_key_type("ssh-ed25519@openssh.com-cert-v01"));
    assert!(is_base64("AA=="));
    assert!(!is_base64("AA==="));
    assert!(!is_base64("=="));
}

// --- validatePrincipal ---

// it.each: 3 rows
#[test]
fn validate_principal_accepts() {
    for p in ["a@b.c", "*@corp.example", "ü@例え.jp"] {
        assert_eq!(validate_principal(p).unwrap(), p);
    }
}

// it.each: 7 rows
#[test]
fn validate_principal_rejects() {
    let long = "x".repeat(257);
    for p in ["", "a b", "a,b", "a\"b", "a\nb", "a\u{0}b", long.as_str()] {
        assert!(validate_principal(p).is_err(), "{p:?}");
    }
}

// --- addSigner ---

#[test]
fn appends_a_git_namespaced_entry_and_keeps_everything_else_byte_for_byte() {
    let s = sample();
    let r = add_signer(&s, "dave@example.com", &key());
    assert!(r.added);
    assert!(r.text.starts_with(&s));
    assert!(r.text.ends_with(&format!(
        "dave@example.com namespaces=\"git\" {}\n",
        ed(K1, "me@laptop")
    )));
    assert_eq!(
        parse_allowed_signers(&r.text).last().unwrap().principals,
        ["dave@example.com"]
    );
}

#[test]
fn is_idempotent_for_the_same_principal_and_key_also_inside_a_multi_principal_line() {
    let s = sample();
    assert_eq!(
        add_signer(&s, "alice@example.com", &key()),
        Added {
            text: s.clone(),
            added: false
        }
    );
    let k2 = PublicKeyLine {
        key: K2.into(),
        ..key()
    };
    assert!(!add_signer(&s, "carol@example.com", &k2).added);
}

#[test]
fn adds_a_second_key_for_an_existing_principal() {
    let k2 = PublicKeyLine {
        key: K2.into(),
        ..key()
    };
    let r = add_signer(&sample(), "alice@example.com", &k2);
    assert!(r.added);
    assert_eq!(
        parse_allowed_signers(&r.text)
            .iter()
            .filter(|s| s.principals.iter().any(|p| p == "alice@example.com"))
            .count(),
        2
    );
}

#[test]
fn creates_the_file_content_from_nothing_adds_a_missing_final_newline_keeps_crlf() {
    let bare = PublicKeyLine {
        comment: String::new(),
        ..key()
    };
    assert_eq!(
        add_signer("", "a@b.c", &bare).text,
        format!("a@b.c namespaces=\"git\" {}\n", ed(K1, ""))
    );
    assert!(
        add_signer("# c", "a@b.c", &key())
            .text
            .starts_with("# c\na@b.c")
    );
    let crlf = add_signer(&format!("# c\r\nx@y ssh-rsa {K1}\r\n"), "a@b.c", &key()).text;
    assert_eq!(crlf.split("\r\n").count(), 4);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
}

// --- removeSigner ---

#[test]
fn deletes_the_entry_of_a_single_principal_and_keeps_comments_and_unknown_lines() {
    let s = sample();
    let r = remove_signer(&s, "alice@example.com");
    assert_eq!(r.removed, 1);
    assert_eq!(
        r.text,
        s.replacen(
            &format!("alice@example.com {}\n", ed(K1, "alice laptop")),
            "",
            1
        )
    );
    assert!(r.text.contains("this line is not understood"));
    assert!(r.text.contains("# managed by hand"));
}

#[test]
fn drops_only_the_principal_from_a_multi_principal_entry_and_keeps_its_options() {
    let r = remove_signer(&sample(), "bob@example.com");
    assert_eq!(r.removed, 1);
    assert!(r.text.contains(&format!(
        "carol@example.com namespaces=\"git,file\" {}",
        ed(K2, "")
    )));
    assert!(!r.text.contains("bob@example.com"));
}

#[test]
fn removes_every_entry_of_the_principal_and_reports_0_text_unchanged_when_absent() {
    let s = sample();
    let twice = format!("{s}alice@example.com {}\n", ed(K2, ""));
    assert_eq!(remove_signer(&twice, "alice@example.com").removed, 2);
    assert_eq!(
        remove_signer(&s, "nobody@example.com"),
        Removed {
            text: s.clone(),
            removed: 0
        }
    );
}

#[test]
fn preserves_crlf_and_a_missing_final_newline() {
    let text = format!("# c\r\na@b.c {}\r\nz@z.z {}", ed(K1, ""), ed(K2, ""));
    let r = remove_signer(&text, "a@b.c");
    assert_eq!(r.text, format!("# c\r\nz@z.z {}", ed(K2, "")));
}

#[test]
fn requantifies_a_quoted_principal_list_that_still_needs_quoting() {
    let text = format!("\"a b@x,c@x\" {}\n", ed(K1, ""));
    assert_eq!(
        remove_signer(&text, "c@x").text,
        format!("\"a b@x\" {}\n", ed(K1, ""))
    );
}

#[test]
fn leaves_an_empty_file_when_the_last_entry_goes() {
    assert_eq!(
        remove_signer(&format!("a@b.c {}\n", ed(K1, "")), "a@b.c").text,
        ""
    );
}

#[test]
fn split_lines_keeps_a_lone_carriage_return() {
    // Not in TS: `split(/\r\n|\n/)` keeps a `\r` that no `\n` follows.
    let l = split_lines("a\rb\r\nc\r");
    assert_eq!(l.lines, ["a\rb", "c\r"]);
    assert_eq!(l.eol, "\r\n");
    assert!(!l.trailing_eol);
}

// --- properties (allowed-signers.prop.test.ts) ---

fn principal() -> impl Strategy<Value = String> {
    "[a-z0-9._*-]{1,12}@[a-z0-9.-]{1,12}"
}

fn key_blob() -> impl Strategy<Value = String> {
    "[A-Za-z0-9+/]{16,64}"
}

fn comment() -> impl Strategy<Value = String> {
    "[a-z0-9 ]{0,12}".prop_map(|s| s.trim().to_owned())
}

fn filler() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(
        prop_oneof![
            Just(String::new()),
            "# [a-z ]{0,20}",
            "[a-z ]{1,20}".prop_filter("no key type", |s| !s.contains("ssh-")),
        ],
        0..=8,
    )
}

fn eol() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("\n"), Just("\r\n")]
}

fn ed_key(k: &str, c: &str) -> PublicKeyLine {
    PublicKeyLine {
        key_type: "ssh-ed25519".into(),
        key: k.into(),
        comment: c.into(),
    }
}

proptest! {
    #[test]
    fn add_then_parse_finds_the_entry_add_twice_changes_nothing_more(
        lines in filler(), nl in eol(), p in principal(), k in key_blob(), c in comment()
    ) {
        let base = lines.join(nl);
        let once = add_signer(&base, &p, &ed_key(&k, &c));
        let found = parse_allowed_signers(&once.text)
            .into_iter()
            .filter(|s| s.principals.contains(&p) && s.key == k)
            .count();
        prop_assert_eq!(found, 1);
        let twice = add_signer(&once.text, &p, &ed_key(&k, &c));
        prop_assert!(!twice.added);
        prop_assert_eq!(&twice.text, &once.text);
        // everything that was there is still there, in order
        prop_assert!(once.text.starts_with(&base));
    }

    #[test]
    fn remove_after_add_restores_the_original_entries_and_keeps_non_entry_lines(
        lines in filler(), p in principal(), k in key_blob()
    ) {
        let base = lines.join("\n") + if lines.is_empty() { "" } else { "\n" };
        let added = add_signer(&base, &p, &ed_key(&k, ""));
        let removed = remove_signer(&added.text, &p);
        prop_assert_eq!(removed.removed, 1);
        prop_assert_eq!(removed.text, base);
    }

    #[test]
    fn removing_an_absent_principal_is_the_identity(lines in filler(), nl in eol()) {
        let text = lines.join(nl);
        prop_assert_eq!(
            remove_signer(&text, "absent@nowhere.invalid"),
            Removed { text: text.clone(), removed: 0 }
        );
    }
}

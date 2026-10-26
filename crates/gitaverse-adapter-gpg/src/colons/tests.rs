//! Port of `colons.test.ts`.

use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{GpgKey, GpgValidity};

use super::{parse_colons, unescape_colons};

const FPR: &str = "AAAAAAAAAAAAAAAAAAAAAAAA0123456789ABCDEF";

#[derive(Default)]
struct Sec<'a> {
    validity: Option<&'a str>,
    caps: Option<&'a str>,
    expires: Option<&'a str>,
}

fn sec_with(extra: &Sec<'_>) -> String {
    format!(
        "sec:{}:255:22:0123456789ABCDEF:1700000000:{}::u:::{}:::+::ed25519:::0:",
        extra.validity.unwrap_or("u"),
        extra.expires.unwrap_or(""),
        extra.caps.unwrap_or("scESC")
    )
}

fn sec() -> String {
    sec_with(&Sec::default())
}

fn fpr_of(f: &str) -> String {
    format!("fpr:::::::::{f}:")
}

fn fpr() -> String {
    fpr_of(FPR)
}

fn uid_with(text: &str, validity: &str) -> String {
    format!("uid:{validity}::::1700000000::HASH::{text}::::::::::0:")
}

fn uid(text: &str) -> String {
    uid_with(text, "u")
}

fn ssb(validity: &str, caps: &str) -> String {
    format!("ssb:{validity}:255:18:FFFF000011112222:1700000001::::::{caps}:::+::cv25519::")
}

fn parse<S: AsRef<str>>(lines: &[S]) -> Vec<GpgKey> {
    let text: Vec<&str> = lines.iter().map(AsRef::as_ref).collect();
    match parse_colons(&text.join("\n")) {
        Ok(keys) => keys,
        Err(e) => panic!("unexpected Err {:?}", e.code()),
    }
}

fn first<S: AsRef<str>>(lines: &[S]) -> GpgKey {
    parse(lines).into_iter().next().expect("one key")
}

fn s(text: &str) -> String {
    text.to_owned()
}

#[test]
fn returns_an_empty_list_for_empty_and_blank_input() {
    assert_eq!(parse::<String>(&[]), vec![]);
    assert_eq!(parse(&["", "", ""]), vec![]);
    assert_eq!(parse_colons("   \n"), Ok(vec![]));
}

#[test]
fn parses_sec_fpr_uid_into_a_gpg_key() {
    let k = first(&[
        sec(),
        fpr(),
        s("grp:::::::::GRIP:"),
        uid("Ann <ann@example.org>"),
    ]);
    assert_eq!(
        k,
        GpgKey {
            key_id: s("0123456789ABCDEF"),
            fingerprint: s(FPR),
            user_ids: vec![s("Ann <ann@example.org>")],
            algorithm: s("ed25519"),
            created: 1_700_000_000,
            expires: None,
            can_sign: true,
            validity: GpgValidity::Valid,
        }
    );
    let json = serde_json::to_value(&k).unwrap();
    assert!(json.get("expires").is_none());
}

#[test]
fn keeps_several_uids_in_gpg_order() {
    let k = first(&[
        sec(),
        fpr(),
        uid("One <1@x.org>"),
        uid("Two <2@x.org>"),
        uid("Three <3@x.org>"),
    ]);
    assert_eq!(
        k.user_ids,
        ["One <1@x.org>", "Two <2@x.org>", "Three <3@x.org>"]
    );
}

#[test]
fn drops_revoked_uids_unless_every_uid_is_revoked() {
    let a = first(&[
        sec(),
        fpr(),
        uid_with("Old <o@x.org>", "r"),
        uid("New <n@x.org>"),
    ]);
    assert_eq!(a.user_ids, ["New <n@x.org>"]);
    let b = first(&[
        sec_with(&Sec {
            validity: Some("r"),
            ..Sec::default()
        }),
        fpr(),
        uid_with("Only <o@x.org>", "r"),
    ]);
    assert_eq!(b.user_ids, ["Only <o@x.org>"]);
    assert_eq!(b.validity, GpgValidity::Revoked);
}

#[test]
fn reports_expiry_expired_and_revoked_validity_from_gpg_flags() {
    let keys = parse(&[
        sec_with(&Sec {
            validity: Some("e"),
            expires: Some("1700001000"),
            ..Sec::default()
        }),
        fpr(),
        sec_with(&Sec {
            validity: Some("r"),
            ..Sec::default()
        }),
        fpr(),
        sec_with(&Sec {
            expires: Some("1900000000"),
            ..Sec::default()
        }),
        fpr(),
    ]);
    let [e, r, n] = keys.as_slice() else {
        panic!("three keys expected: {keys:?}")
    };
    assert_eq!(
        (e.validity, e.expires),
        (GpgValidity::Expired, Some(1_700_001_000))
    );
    assert_eq!(r.validity, GpgValidity::Revoked);
    assert_eq!(
        (n.validity, n.expires),
        (GpgValidity::Valid, Some(1_900_000_000))
    );
}

#[test]
fn maps_validity_flag_to_validity() {
    let rows = [
        ("u", GpgValidity::Valid),
        ("f", GpgValidity::Valid),
        ("m", GpgValidity::Valid),
        ("n", GpgValidity::Valid),
        ("-", GpgValidity::Unknown),
        ("q", GpgValidity::Unknown),
        ("o", GpgValidity::Unknown),
        ("", GpgValidity::Unknown),
        ("e", GpgValidity::Expired),
        ("r", GpgValidity::Revoked),
        ("i", GpgValidity::Invalid),
        ("d", GpgValidity::Invalid),
    ];
    for (flag, expected) in rows {
        let k = first(&[
            sec_with(&Sec {
                validity: Some(flag),
                ..Sec::default()
            }),
            fpr(),
        ]);
        assert_eq!(k.validity, expected, "flag {flag:?}");
    }
}

fn can_sign_with_caps(caps: &str) -> bool {
    first(&[
        sec_with(&Sec {
            caps: Some(caps),
            ..Sec::default()
        }),
        fpr(),
    ])
    .can_sign
}

#[test]
fn can_sign_primary_capability() {
    assert!(can_sign_with_caps("sc"));
    assert!(!can_sign_with_caps("c"));
}

#[test]
fn can_sign_uppercase_summary_capabilities_of_the_primary_do_not_count() {
    assert!(!can_sign_with_caps("cSC"));
}

#[test]
fn can_sign_a_usable_signing_subkey_counts_revoked_expired_and_invalid_ones_do_not() {
    let base = || {
        vec![
            sec_with(&Sec {
                caps: Some("c"),
                ..Sec::default()
            }),
            fpr(),
        ]
    };
    let with = |validity: &str, caps: &str| {
        let mut lines = base();
        lines.push(ssb(validity, caps));
        lines.push(fpr_of(&"B".repeat(40)));
        first(&lines).can_sign
    };
    assert!(with("u", "s"));
    assert!(!with("u", "e"));
    for v in ["r", "e", "i"] {
        assert!(!with(v, "s"), "validity {v}");
    }
}

#[test]
fn uses_the_primary_fingerprint_not_a_subkey_fingerprint() {
    let k = first(&[
        sec(),
        fpr_of(FPR),
        uid("A <a@x.org>"),
        ssb("u", "s"),
        fpr_of(&"C".repeat(40)),
    ]);
    assert_eq!(k.fingerprint, FPR);
}

#[test]
fn upper_cases_ids_and_fingerprints() {
    let fingerprint = format!("{}abcd", "abcdef".repeat(6));
    let k = first(&[
        s("sec:u:255:22:abcdef0123456789:1700000000:::u:::sc:::+::ed25519:::0:"),
        fpr_of(&fingerprint),
    ]);
    assert_eq!(k.key_id, "ABCDEF0123456789");
    assert_eq!(k.fingerprint, fingerprint.to_uppercase());
}

#[test]
fn handles_several_keys_and_ignores_unrelated_records() {
    let keys = parse(&[
        s("tru::1:1700000000:0:3:1:5"),
        sec(),
        fpr(),
        uid("One <1@x.org>"),
        s("pub:u:255:22:1111222233334444:1700000000:::u:::scESC:::::ed25519:::0:"),
        fpr_of(&"D".repeat(40)),
        uid("Public <p@x.org>"),
        sec(),
        fpr_of(&"E".repeat(40)),
        uid("Two <2@x.org>"),
        s("cfg:version:2.4.4"),
    ]);
    let fprs: Vec<&str> = keys.iter().map(|k| k.fingerprint.as_str()).collect();
    assert_eq!(fprs, [FPR.to_owned(), "E".repeat(40)]);
    let uids: Vec<&[String]> = keys.iter().map(|k| k.user_ids.as_slice()).collect();
    assert_eq!(uids, [[s("One <1@x.org>")], [s("Two <2@x.org>")]]);
}

#[test]
fn accepts_crlf_line_ends_and_a_missing_final_newline() {
    let text = format!("{}\r\n", [sec(), fpr(), uid("Win <w@x.org>")].join("\r\n"));
    let lf = text.replace("\r\n", "\n");
    assert_eq!(parse_colons(&text), parse_colons(&lf));
    assert_eq!(parse_colons(text.trim_end()), parse_colons(&lf));
    assert_eq!(parse_colons(&lf).unwrap().len(), 1);
}

#[test]
fn decodes_escaped_colons_and_unicode_in_uids() {
    let k = first(&[sec(), fpr(), uid("Colon\\x3a Name \\x5c Ünï <c@x.org>")]);
    assert_eq!(k.user_ids, ["Colon: Name \\ Ünï <c@x.org>"]);
}

#[test]
fn maps_algorithms() {
    // Field 17 is the curve: build lines with explicit positions.
    let line = |id: &str, len: &str, curve: &str| {
        [
            "sec",
            "u",
            len,
            id,
            "0123456789ABCDEF",
            "1700000000",
            "",
            "",
            "u",
            "",
            "",
            "sc",
            "",
            "",
            "+",
            "",
            curve,
        ]
        .join(":")
    };
    let a = |id: &str, len: &str, curve: &str| first(&[line(id, len, curve), fpr()]).algorithm;
    assert_eq!(a("1", "4096", ""), "rsa4096");
    assert_eq!(a("3", "2048", ""), "rsa2048");
    assert_eq!(a("17", "3072", ""), "dsa3072");
    assert_eq!(a("16", "2048", ""), "elgamal2048");
    assert_eq!(a("22", "255", "Ed25519"), "ed25519");
    assert_eq!(a("22", "255", ""), "eddsa");
    assert_eq!(a("19", "256", "nistp256"), "nistp256");
    assert_eq!(a("19", "256", ""), "ecdsa");
    assert_eq!(a("18", "255", "cv25519"), "cv25519");
    assert_eq!(a("18", "255", ""), "ecdh");
    assert_eq!(a("99", "0", ""), "algo99");
    assert_eq!(a("1", "0", ""), "rsa");
}

#[test]
fn accepts_the_iso_creation_time_of_old_gpg_versions() {
    let k = first(&[
        s(
            "sec:u:255:22:0123456789ABCDEF:20230102T030405:20240102T030405::u:::sc:::+::ed25519:::0:",
        ),
        fpr(),
    ]);
    // Date.UTC(2023, 0, 2, 3, 4, 5) / 1000 and Date.UTC(2024, 0, 2, 3, 4, 5) / 1000.
    assert_eq!(k.created, 1_672_628_645);
    assert_eq!(k.expires, Some(1_704_164_645));
}

#[test]
fn treats_an_unparsable_expiry_as_no_expiry() {
    let k = first(&[
        s("sec:u:255:22:0123456789ABCDEF:1700000000:garbage::u:::sc:::+::ed25519:::0:"),
        fpr(),
    ]);
    assert_eq!(k.expires, None);
}

#[test]
fn fails_with_parse_error_on_a_malformed_sec_record() {
    for bad in [
        "sec:u:255:22:ZZ:1700000000",
        "sec:u:255:22::1700000000",
        "sec:u:255:22:0123456789ABCDEF:notatime",
        "sec",
    ] {
        let r = parse_colons(&format!("{bad}\n{}\n", fpr()));
        assert_eq!(r.map_err(|e| e.code()), Err(ErrorCode::ParseError), "{bad}");
    }
}

#[test]
fn fails_with_parse_error_for_a_key_without_fingerprint() {
    for text in [
        sec(),
        format!("{}\n{}\n{}", sec(), sec(), fpr()),
        format!("{}\nfpr:::::::::XYZ:\n", sec()),
    ] {
        let r = parse_colons(&text);
        assert_eq!(
            r.map_err(|e| e.code()),
            Err(ErrorCode::ParseError),
            "{text}"
        );
    }
}

#[test]
fn ignores_records_before_the_first_sec_and_orphan_uid_ssb_fpr_records() {
    assert_eq!(parse(&[uid("x"), ssb("u", "s"), fpr()]), vec![]);
}

#[test]
fn parses_a_large_listing_completely_and_in_order() {
    let mut lines = Vec::new();
    for i in 0..5000 {
        lines.extend([
            sec(),
            fpr(),
            uid(&format!("User {i} <u{i}@x.org>")),
            ssb("u", "s"),
            fpr_of(&"F".repeat(40)),
        ]);
    }
    let keys = parse(&lines);
    assert_eq!(keys.len(), 5000);
    assert_eq!(keys[4999].user_ids, ["User 4999 <u4999@x.org>"]);
    assert!(keys.iter().all(|k| k.fingerprint == FPR && k.can_sign));
}

// Rust-only: the parse error carries the line of the offending record.
#[test]
fn a_parse_error_names_the_line_of_the_key() {
    let e = parse_colons(&format!("tru::1\n{}\n{}", sec(), uid("x"))).unwrap_err();
    assert_eq!(
        e.details()
            .get("line")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(2)
    );
    assert_eq!(e.message().key, "error.gpg.parse");
}

#[test]
fn unescape_colons_returns_plain_text_unchanged() {
    assert_eq!(unescape_colons("plain"), "plain");
    assert_eq!(unescape_colons(""), "");
}

#[test]
fn unescape_colons_decodes_hex_escapes_including_multi_byte_utf8_sequences() {
    assert_eq!(unescape_colons("a\\x3ab"), "a:b");
    assert_eq!(unescape_colons("\\xc3\\xa9"), "é");
    assert_eq!(unescape_colons("\\x5cx41"), "\\x41");
}

#[test]
fn unescape_colons_keeps_malformed_escapes_verbatim() {
    assert_eq!(unescape_colons("\\xZZ"), "\\xZZ");
    assert_eq!(unescape_colons("end\\x3"), "end\\x3");
    assert_eq!(unescape_colons("\\x"), "\\x");
}

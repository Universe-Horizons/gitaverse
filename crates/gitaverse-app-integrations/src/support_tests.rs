//! Port of `integrations/support.test.ts` (base64url, sha256, form encoding, hosts and text;
//! the `documents` cases are in `documents_tests.rs`).

use std::collections::BTreeMap;

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_testing::read_model::blob_oid;
use proptest::prelude::*;

use super::*;
use crate::sha256::sha256;

/// An independent base64url (bit by bit), the reference for the property (TS compares with
/// Node's `Buffer.toString('base64url')`).
fn reference_base64url(bytes: &[u8]) -> String {
    let alphabet: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
        .chars()
        .collect();
    let bits: Vec<u8> = bytes
        .iter()
        .flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1))
        .collect();
    bits.chunks(6)
        .map(|c| {
            let v = c
                .iter()
                .chain(std::iter::repeat(&0))
                .take(6)
                .fold(0_usize, |acc, b| acc * 2 + usize::from(*b));
            alphabet[v]
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

proptest! {
    #[test]
    fn base64url_matches_the_reference_for_every_length(bytes in prop::collection::vec(any::<u8>(), 0..100)) {
        prop_assert_eq!(base64url(&bytes), reference_base64url(&bytes));
    }

    /// TS checks against `node:crypto`; the Rust reference is the independent SHA-256 of
    /// `gitaverse-testing` (`blob_oid` hashes `blob <len>\0` followed by the content), so the
    /// property hashes that same framing.
    #[test]
    fn sha256_matches_the_reference(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        let mut framed = format!("blob {}\0", bytes.len()).into_bytes();
        framed.extend_from_slice(&bytes);
        let reference = blob_oid(ObjectFormat::Sha256, &bytes);
        prop_assert_eq!(hex(&sha256(&framed)), reference.as_str());
    }

    #[test]
    fn form_encoding_round_trips_arbitrary_fields(
        fields in prop::collection::btree_map(".{1,10}", ".{0,20}", 0..6)
    ) {
        let pairs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        prop_assert_eq!(form_decode(&form_encode(&pairs)), fields);
    }
}

#[test]
fn sha256_of_the_fips_vectors() {
    assert_eq!(
        hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn decodes_plus_as_space_keeps_the_first_duplicate_tolerates_bad_escapes_and_empty_parts() {
    let expected: BTreeMap<String, String> = [("a", "b c"), ("d", ""), ("e", "%ZZ"), ("f", "A")]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    assert_eq!(form_decode("a=b+c&a=2&&d&e=%ZZ&f=%41"), expected);
}

#[test]
fn normalize_host_lower_cases_drops_trailing_dots_and_default_ports() {
    assert_eq!(normalize_host(" GitHub.com. "), "github.com");
    assert_eq!(normalize_host("h.example.:8443"), "h.example:8443");
    assert_eq!(normalize_host("h:443"), "h");
    assert_eq!(normalize_host("h:80"), "h");
    assert_eq!(normalize_host("h:22"), "h");
    assert_eq!(normalize_host("h:7999"), "h:7999");
}

#[test]
fn host_name_strips_the_port_also_for_ipv6() {
    assert_eq!(host_name("a:1"), "a");
    assert_eq!(host_name("a"), "a");
    assert_eq!(host_name("[::1]:8"), "[::1]");
    assert_eq!(host_name("[::1"), "[::1");
}

#[test]
fn control_characters_and_case_insensitive_equality() {
    assert!(has_control_char("a\u{0}"));
    assert!(has_control_char("a\u{7f}"));
    assert!(!has_control_char("a b"));
    assert!(same_text("Ann", "aNN"));
}

#[test]
fn aborted_result_reports_cancelled_or_the_timeout_reason() {
    // TS `abortedResult(signal)`; Rust checks the token itself (`CancellationToken::check`),
    // which the services call before starting (OAuth `start`, `sleep`).
    assert!(CallOptions::default().cancel.check().is_ok());
    let t = CancellationToken::new();
    assert!(t.check().is_ok());
    t.cancel();
    assert_eq!(t.check().unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn uri_components_round_trip_and_refuse_malformed_escapes() {
    assert_eq!(encode_uri_component("a b@c/é"), "a%20b%40c%2F%C3%A9");
    assert_eq!(
        decode_uri_component("a%20b%40c%2F%C3%A9").as_deref(),
        Some("a b@c/é")
    );
    assert_eq!(decode_uri_component("%E0%A4%A"), None);
    assert_eq!(decode_uri_component("%FF"), None);
    assert_eq!(js_len("😀a"), 3);
    assert_eq!(js_trim("\u{feff} x \u{a0}"), "x");
    assert_eq!(strip_marks("Ünïcödé ﬁ"), "Unicode fi");
}

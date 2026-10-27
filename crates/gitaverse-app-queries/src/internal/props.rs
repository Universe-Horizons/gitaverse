//! Port of `queries/internal/internal.prop.test.ts`.
//!
//! TS checks `sha256` against `node:crypto`. The Rust reference is the independent SHA-256 of
//! `gitaverse-testing` (`read_model::blob_oid` for SHA-256 repositories hashes `blob <len>\0`
//! followed by the content), so each property hashes that same framing.

use gitaverse_domain::ObjectFormat;
use gitaverse_testing::read_model::blob_oid;
use proptest::prelude::*;

use super::cursor::{decode_cursor, encode_cursor, parse_count};
use super::sha256::{sha256, sha256_hex};

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// `sha256(blob <len>\0 <content>)` by this crate's implementation.
fn framed(content: &[u8]) -> String {
    let mut data = format!("blob {}\0", content.len()).into_bytes();
    data.extend_from_slice(content);
    hex(&sha256(&data))
}

fn reference(content: &[u8]) -> String {
    blob_oid(ObjectFormat::Sha256, content).as_str().to_owned()
}

proptest! {
    #[test]
    fn sha256_matches_the_reference_for_any_bytes(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(framed(&bytes), reference(&bytes));
    }

    #[test]
    fn sha256_hashes_the_utf8_encoding_of_text(text in any::<String>()) {
        prop_assert_eq!(framed(text.as_bytes()), reference(text.as_bytes()));
        let direct = sha256_hex(&text);
        prop_assert_eq!(direct, hex(&sha256(text.as_bytes())));
    }

    #[test]
    fn decode_of_encode_is_identity_for_valid_parts(
        parts in prop::collection::vec(
            prop_oneof!["[A-Za-z0-9_-]{1,40}", any::<u32>().prop_map(|n| n.to_string())],
            1..=5,
        )
    ) {
        let decoded = decode_cursor(&encode_cursor("tag1", &parts), "tag1", parts.len()).unwrap();
        prop_assert_eq!(decoded, parts);
    }

    #[test]
    fn parse_count_inverts_to_string_below_10_to_the_15(n in 0_u64..=999_999_999_999_999) {
        prop_assert_eq!(parse_count(&n.to_string()), Some(n));
    }

    #[test]
    fn decoding_arbitrary_text_never_panics(text in any::<String>(), arity in 0_usize..=4) {
        if let Ok(parts) = decode_cursor(&text, "tag1", arity) {
            prop_assert_eq!(parts.len(), arity);
        }
    }
}

#[test]
fn sha256_block_boundary_lengths_and_the_empty_string() {
    // The framing adds 7 to 9 bytes; these contents put the framed input on every length
    // around the 55/56/64-byte padding boundaries.
    for len in 40..140 {
        let bytes = vec![0x61_u8; len];
        assert_eq!(framed(&bytes), reference(&bytes), "length {len}");
    }
    assert_eq!(
        sha256_hex(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

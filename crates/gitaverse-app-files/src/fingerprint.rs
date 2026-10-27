//! A fast, non-cryptographic 64-bit fingerprint of a byte buffer (port of
//! `files/fingerprint.ts`). The undo steps use it to notice that a file changed since a save
//! (compare-and-swap); it guards against accidents, not against an adversary, and the
//! application layer has no hashing port.

/// `<length>:<fnv1a><murmur-style>` of `bytes` (deterministic, platform independent, and equal
/// to the TS fingerprint of the same bytes: journals written by either build undo in both).
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut a: u32 = 0x811c_9dc5;
    let mut b: u32 = 0x9747_b28c;
    for &v in bytes {
        a = (a ^ u32::from(v)).wrapping_mul(0x0100_0193);
        b = (b ^ u32::from(v)).wrapping_mul(0x5bd1_e995);
        b ^= b >> 13;
    }
    // TS `b ^ bytes.length` applies ToInt32 to the length: its low 32 bits.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ToInt32 of the TS length: the low 32 bits on purpose"
    )]
    let len32 = bytes.len() as u32;
    b = (b ^ len32).wrapping_mul(0x85eb_ca6b);
    b ^= b >> 16;
    format!("{:x}:{a:08x}{b:08x}", bytes.len())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use proptest::prelude::*;

    use super::fingerprint;

    // fingerprint.test.ts

    #[test]
    fn is_deterministic_and_has_the_documented_shape() {
        assert_eq!(fingerprint(b"hello"), fingerprint(b"hello"));
        let f = fingerprint(b"hello");
        let (len, hash) = f.split_once(':').unwrap();
        assert!(!len.is_empty() && len.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(hash.len(), 16);
        assert!(
            hash.chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
    }

    #[test]
    fn starts_with_the_length_in_hex() {
        assert!(fingerprint(&[0; 255]).starts_with("ff:"));
        assert!(fingerprint(&[]).starts_with("0:"));
    }

    #[test]
    fn tells_apart_empty_input_zero_bytes_of_different_lengths_and_one_flipped_bit() {
        let seen: HashSet<String> = [
            fingerprint(&[]),
            fingerprint(&[0]),
            fingerprint(&[0, 0]),
            fingerprint(b"a"),
            fingerprint(b"b"),
            fingerprint(b"ab"),
            fingerprint(b"ba"),
        ]
        .into_iter()
        .collect();
        assert_eq!(seen.len(), 7);
    }

    #[test]
    fn does_not_depend_on_the_buffer_offset() {
        let base = b"xxhelloxx";
        assert_eq!(fingerprint(&base[2..7]), fingerprint(b"hello"));
    }

    #[test]
    fn handles_a_large_buffer() {
        let mut big = vec![7_u8; 8 * 1024 * 1024];
        let a = fingerprint(&big);
        if let Some(last) = big.last_mut() {
            *last = 8;
        }
        assert_ne!(fingerprint(&big), a);
    }

    /// Values computed with the TS implementation (node), so journals stay compatible.
    #[test]
    fn equals_the_typescript_fingerprint() {
        assert_eq!(fingerprint(b""), "0:811c9dc5705e68da");
        assert_eq!(fingerprint(b"hello"), "5:4f9f2cab307c21fc");
        assert_eq!(fingerprint(b"old\n"), "4:a7a65b54330c9ff0");
        assert_eq!(fingerprint("ünï 😀".as_bytes()), "a:0cbc7d4bbe0408b7");
        let ramp: Vec<u8> = (0..1000_u32).map(|i| (i & 255) as u8).collect();
        assert_eq!(fingerprint(&ramp), "3e8:655c5ffdb72f1791");
    }

    // fingerprint.prop.test.ts

    proptest! {
        #[test]
        fn is_a_function_of_the_bytes_only(bytes in proptest::collection::vec(any::<u8>(), 0..=512)) {
            prop_assert_eq!(fingerprint(&bytes), fingerprint(&bytes.clone()));
        }

        #[test]
        fn changes_when_any_single_byte_changes(
            bytes in proptest::collection::vec(any::<u8>(), 1..=256),
            at in any::<usize>(),
            delta in 1_u8..=255,
        ) {
            let i = at % bytes.len();
            let mut changed = bytes.clone();
            changed[i] = changed[i].wrapping_add(delta);
            prop_assert_ne!(fingerprint(&changed), fingerprint(&bytes));
        }

        #[test]
        fn changes_when_a_byte_is_appended(
            b in proptest::collection::vec(any::<u8>(), 0..=256),
            x in any::<u8>(),
        ) {
            let mut longer = b.clone();
            longer.push(x);
            prop_assert_ne!(fingerprint(&longer), fingerprint(&b));
        }
    }
}

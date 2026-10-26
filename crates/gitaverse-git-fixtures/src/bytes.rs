//! Deterministic byte and number generators (port of `bytes.ts`), so large fixture files and
//! generated repositories never change between runs.

/// Seed [`deterministic_bytes`] uses for `0` (and the TypeScript default seed).
pub const DEFAULT_BYTES_SEED: u32 = 0x9e37_79b9;

/// `size` deterministic pseudo-random bytes (xorshift32). A seed of `0` is replaced by
/// [`DEFAULT_BYTES_SEED`], because xorshift would otherwise only produce zeros.
///
/// Bit for bit the TypeScript generator (`deterministicBytes(size, seed)`), so a file written
/// with the same seed has the same blob id in both implementations.
pub fn deterministic_bytes(size: usize, seed: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(size);
    let mut x = if seed == 0 { DEFAULT_BYTES_SEED } else { seed };
    while out.len() < size {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let word = x.to_le_bytes();
        let take = (size - out.len()).min(4);
        out.extend_from_slice(&word[..take]);
    }
    out
}

/// 32-bit FNV-1a hash of a string over its UTF-16 code units (as JavaScript's `charCodeAt`),
/// used to derive per-path seeds.
pub fn hash_string(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for unit in s.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Converts every LF or CRLF line ending to CRLF.
pub fn to_crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    let mut rest = s;
    while let Some(i) = rest.find('\n') {
        let line = &rest[..i];
        out.push_str(line.strip_suffix('\r').unwrap_or(line));
        out.push_str("\r\n");
        rest = &rest[i + 1..];
    }
    out.push_str(rest);
    out
}

/// Small seeded generator (mulberry32) returning floats in `[0, 1)`; the same sequence as the
/// TypeScript `seededRandom(seed)`.
#[derive(Debug, Clone)]
pub struct SeededRandom {
    state: u32,
}

impl SeededRandom {
    /// A generator starting at `seed`.
    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// The next float in `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let mut t = self.state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3d));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    /// `floor(next_f64() * n)`: a uniform index in `0..n` (`n` must be at least 1).
    pub fn below(&mut self, n: u32) -> u32 {
        let value = (self.next_f64() * f64::from(n)).floor();
        // `value` is in [0, n): the float is below 1, so the product is below n.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value is a non-negative integer below n, which fits in u32"
        )]
        let index = value as u32;
        index
    }
}

/// `seededRandom(seed)` of TypeScript: a closure yielding the generator's floats.
pub fn seeded_random(seed: u32) -> impl FnMut() -> f64 {
    let mut generator = SeededRandom::new(seed);
    move || generator.next_f64()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    // deterministicBytes

    #[test]
    fn returns_exactly_the_requested_size_including_0_and_sizes_not_divisible_by_4() {
        for n in [0, 1, 2, 3, 4, 5, 1023, 4097] {
            assert_eq!(deterministic_bytes(n, DEFAULT_BYTES_SEED).len(), n);
        }
    }

    #[test]
    fn is_deterministic_per_seed_and_differs_between_seeds() {
        assert_eq!(deterministic_bytes(64, 7), deterministic_bytes(64, 7));
        assert_ne!(deterministic_bytes(64, 7), deterministic_bytes(64, 8));
    }

    #[test]
    fn survives_the_degenerate_seed_0() {
        let distinct: std::collections::BTreeSet<u8> =
            deterministic_bytes(256, 0).into_iter().collect();
        assert!(distinct.len() > 50);
    }

    #[test]
    fn matches_the_typescript_generator_bit_for_bit() {
        // deterministicBytes(8, 1) and deterministicBytes(9, 0xdeadbeef) of the TypeScript code.
        assert_eq!(
            deterministic_bytes(8, 1),
            [0x21, 0x20, 0x04, 0x00, 0x01, 0x06, 0x08, 0x04]
        );
        assert_eq!(
            deterministic_bytes(9, 0xdead_beef),
            [183, 32, 125, 71, 66, 145, 29, 142, 88]
        );
        assert_eq!(
            deterministic_bytes(6, DEFAULT_BYTES_SEED),
            deterministic_bytes(6, 0)
        );
    }

    proptest! {
        #[test]
        fn property_a_prefix_of_a_longer_buffer_equals_the_shorter_buffer(
            a in 0usize..=600,
            b in 0usize..=600,
            seed in any::<u32>(),
        ) {
            let (short, long) = if a <= b { (a, b) } else { (b, a) };
            prop_assert_eq!(
                &deterministic_bytes(long, seed)[..short],
                &deterministic_bytes(short, seed)[..]
            );
        }
    }

    // toCrlf

    #[test]
    fn converts_lf_and_keeps_crlf_as_is() {
        assert_eq!(to_crlf("a\nb\r\nc"), "a\r\nb\r\nc");
    }

    proptest! {
        #[test]
        fn property_idempotent_and_no_bare_lf_remains(s in any::<String>()) {
            let once = to_crlf(&s);
            prop_assert_eq!(to_crlf(&once), once.clone());
            let bytes = once.as_bytes();
            for (i, b) in bytes.iter().enumerate() {
                if *b == b'\n' {
                    prop_assert!(i > 0 && bytes[i - 1] == b'\r');
                }
            }
        }
    }

    // hashString and seededRandom

    #[test]
    fn hash_string_is_stable_and_sensitive_to_input() {
        assert_eq!(hash_string("a"), hash_string("a"));
        assert_ne!(hash_string("a"), hash_string("b"));
        assert_eq!(hash_string(""), 0x811c_9dc5);
    }

    #[test]
    fn seeded_random_repeats_per_seed_and_stays_within_0_1() {
        let mut a = seeded_random(5);
        let mut b = seeded_random(5);
        for _ in 0..1000 {
            let x = a();
            assert!((x - b()).abs() < f64::EPSILON);
            assert!((0.0..1.0).contains(&x));
        }
    }

    #[test]
    fn seeded_random_matches_the_typescript_sequence() {
        // seededRandom(seed)() * 2 ** 32 computed with the TypeScript code.
        let scaled = |r: &mut SeededRandom| r.next_f64() * 4_294_967_296.0;
        let mut r = SeededRandom::new(1);
        assert!((scaled(&mut r) - 2_693_262_067.0).abs() < 0.5);
        assert!((scaled(&mut r) - 11_749_833.0).abs() < 0.5);
        let mut r = SeededRandom::new(42);
        for expected in [
            2_581_720_956.0,
            1_925_393_290.0,
            3_661_312_704.0,
            2_876_485_805.0,
            750_819_978.0,
        ] {
            assert!((scaled(&mut r) - expected).abs() < 0.5);
        }
        assert_eq!(hash_string("café.txt"), 2_968_304_810);
        assert_eq!(hash_string("emoji-😀.txt"), 497_738_035);
    }
}

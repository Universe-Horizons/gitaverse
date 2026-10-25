//! Chunked inputs for the chunk-invariance properties of streaming parsers (ADR-0003 principle 5).
//!
//! A streaming parser must produce the same records whatever the chunk boundaries are, including
//! one-byte chunks and splits inside multi-byte UTF-8 sequences.

use proptest::prelude::*;

/// Splits `bytes` at the given cut positions. Cuts are sorted, deduplicated and clamped to
/// `1..bytes.len()`, so any vector of positions is valid and no chunk is empty.
pub fn split_at_cuts<'a>(bytes: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut points: Vec<usize> = cuts
        .iter()
        .copied()
        .filter(|&c| c > 0 && c < bytes.len())
        .collect();
    points.sort_unstable();
    points.dedup();
    let mut chunks = Vec::with_capacity(points.len() + 1);
    let mut start = 0;
    for p in points {
        chunks.push(&bytes[start..p]);
        start = p;
    }
    if start < bytes.len() || bytes.is_empty() {
        chunks.push(&bytes[start..]);
    }
    chunks
}

/// One chunk per byte (an empty input gives one empty chunk).
pub fn byte_by_byte(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return vec![bytes];
    }
    bytes.chunks(1).collect()
}

/// Deterministic chunkings every chunk-invariance test should cover: the whole input, one byte at
/// a time, and fixed sizes 2, 3, 7 and 64.
pub fn standard_variants(bytes: &[u8]) -> Vec<Vec<&[u8]>> {
    let mut out = vec![vec![bytes], byte_by_byte(bytes)];
    for size in [2_usize, 3, 7, 64] {
        if bytes.is_empty() {
            out.push(vec![bytes]);
        } else {
            out.push(bytes.chunks(size).collect());
        }
    }
    out
}

/// Proptest strategy for cut positions in an input of length `len` (use with [`split_at_cuts`]).
/// Generates between zero and `min(len, 64)` cuts.
pub fn arb_cuts(len: usize) -> impl Strategy<Value = Vec<usize>> {
    let max_cuts = len.min(64);
    proptest::collection::vec(0..=len, 0..=max_cuts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_at_cuts_concatenates_back_to_the_input() {
        let input = b"hello\0world\xe2\x82\xac";
        let chunks = split_at_cuts(input, &[3, 3, 0, 99, 12, 1]);
        assert_eq!(chunks.concat(), input);
        assert!(chunks.iter().all(|c| !c.is_empty()));
        assert_eq!(chunks.len(), 4);
    }

    #[test]
    fn empty_input_gives_one_empty_chunk() {
        assert_eq!(split_at_cuts(b"", &[1, 2]), vec![b"" as &[u8]]);
        assert_eq!(byte_by_byte(b""), vec![b"" as &[u8]]);
        assert!(standard_variants(b"").iter().all(|v| v.concat().is_empty()));
    }

    #[test]
    fn standard_variants_cover_whole_and_single_bytes() {
        let input = b"abcdefghij";
        let variants = standard_variants(input);
        assert_eq!(variants[0], vec![input as &[u8]]);
        assert_eq!(variants[1].len(), input.len());
        assert!(variants.iter().all(|v| v.concat() == input));
    }

    proptest! {
        #[test]
        fn any_cuts_preserve_the_bytes(input in proptest::collection::vec(any::<u8>(), 0..200),
                                       seed in any::<u64>()) {
            let len = input.len();
            let cuts: Vec<usize> = (0..8_u64)
                .map(|i| usize::try_from(seed.rotate_left(u32::try_from(i * 8).unwrap()) % 256).unwrap())
                .filter(|&c| c <= len)
                .collect();
            prop_assert_eq!(split_at_cuts(&input, &cuts).concat(), input);
        }
    }
}

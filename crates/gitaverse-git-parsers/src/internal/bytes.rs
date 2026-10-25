//! Byte constants and chunk-safe delimiter splitting shared by every parser. Port of
//! `internal/bytes.ts`.
//!
//! Parsers never decode a whole stdout buffer: they scan byte chunks for a delimiter byte (with
//! `memchr`) and decode only the fields they need (architecture.md §9.6).

pub(crate) const NUL: u8 = 0x00;
pub(crate) const TAB: u8 = 0x09;
pub(crate) const LF: u8 = 0x0a;
pub(crate) const CR: u8 = 0x0d;
pub(crate) const SP: u8 = 0x20;
pub(crate) const RS: u8 = 0x1e;
pub(crate) const DQUOTE: u8 = 0x22;
pub(crate) const BACKSLASH: u8 = 0x5c;

/// Splits a byte stream at a delimiter byte, across chunk boundaries.
///
/// Each complete token (the bytes before a delimiter, delimiter excluded) is passed to the
/// callback; the slice is valid only during the call. Bytes after the last delimiter stay pending
/// (copied, so the caller may reuse its chunk buffer) until more input arrives; [`Self::rest`]
/// returns them. Appending to one pending buffer keeps many tiny chunks O(n).
#[derive(Debug)]
pub(crate) struct DelimiterSplitter {
    delimiter: u8,
    pending: Vec<u8>,
}

impl DelimiterSplitter {
    pub(crate) fn new(delimiter: u8) -> Self {
        Self {
            delimiter,
            pending: Vec::new(),
        }
    }

    /// Bytes buffered after the last delimiter.
    pub(crate) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Feeds `chunk`; calls `on_token` for every completed token in order. When `on_token`
    /// returns `false` splitting stops and the remaining input of this chunk is discarded (used
    /// after a parse error).
    pub(crate) fn push(&mut self, chunk: &[u8], mut on_token: impl FnMut(&[u8]) -> bool) {
        let mut start = 0;
        while let Some(rel) = memchr::memchr(self.delimiter, chunk.get(start..).unwrap_or(&[])) {
            let end = start + rel;
            let piece = chunk.get(start..end).unwrap_or(&[]);
            let keep_going = if self.pending.is_empty() {
                on_token(piece)
            } else {
                let mut token = std::mem::take(&mut self.pending);
                token.extend_from_slice(piece);
                on_token(&token)
            };
            if !keep_going {
                return;
            }
            start = end + 1;
        }
        if let Some(tail) = chunk.get(start..) {
            self.pending.extend_from_slice(tail);
        }
    }

    /// Returns and clears the bytes after the last delimiter (the unterminated final token).
    pub(crate) fn rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

/// Splits a complete buffer at `delimiter`; a trailing delimiter does not produce an empty token.
pub(crate) fn split_bytes(bytes: &[u8], delimiter: u8) -> Vec<&[u8]> {
    let mut out: Vec<&[u8]> = bytes.split(|&b| b == delimiter).collect();
    if out.last().is_some_and(|t| t.is_empty()) {
        out.pop();
    }
    out
}

/// True when `bytes[offset..]` starts with the ASCII text `prefix`.
pub(crate) fn starts_with_ascii(bytes: &[u8], prefix: &str, offset: usize) -> bool {
    bytes
        .get(offset..)
        .is_some_and(|b| b.starts_with(prefix.as_bytes()))
}

/// Parses an unsigned decimal integer of at most 15 digits; `None` when empty or not all
/// digits.
pub(crate) fn parse_decimal(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 15 {
        return None;
    }
    let mut n: u64 = 0;
    for &c in bytes {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u64::from(c - b'0');
    }
    Some(n)
}

/// Value of a lower or upper case hex digit.
pub(crate) fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Decodes `2 * out.len()` hex digits at the start of `src` into `out`.
///
/// Returns false when `src` is too short or a character is not a hex digit (nothing meaningful
/// is written then).
pub(crate) fn decode_hex_into(src: &[u8], out: &mut [u8]) -> bool {
    let Some(digits) = src.get(..out.len() * 2) else {
        return false;
    };
    for (slot, [hi, lo]) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
        let (Some(hi), Some(lo)) = (hex_value(*hi), hex_value(*lo)) else {
            return false;
        };
        *slot = (hi << 4) | lo;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::bytes;

    fn collect(chunks: &[&[u8]]) -> (Vec<String>, String) {
        let mut s = DelimiterSplitter::new(0x00);
        let mut tokens = Vec::new();
        for c in chunks {
            s.push(c, |t| {
                tokens.push(String::from_utf8_lossy(t).into_owned());
                true
            });
        }
        (tokens, String::from_utf8_lossy(&s.rest()).into_owned())
    }

    #[test]
    fn splits_one_chunk_and_keeps_the_unterminated_tail() {
        let input = bytes!("a", [0], "bc", [0], "tail");
        assert_eq!(
            collect(&[&input]),
            (vec!["a".to_owned(), "bc".to_owned()], "tail".to_owned())
        );
    }

    #[test]
    fn joins_tokens_split_across_many_chunks() {
        let (c1, c2, c3, c4) = (
            bytes!("ab"),
            bytes!("c"),
            bytes!([0], "d"),
            bytes!("e", [0]),
        );
        assert_eq!(
            collect(&[&c1, &c2, &c3, &c4]),
            (vec!["abc".to_owned(), "de".to_owned()], String::new())
        );
    }

    #[test]
    fn reports_empty_tokens_between_adjacent_delimiters() {
        let input = bytes!([0, 0], "x", [0]);
        assert_eq!(collect(&[&input]).0, ["", "", "x"]);
    }

    #[test]
    fn tracks_pending_bytes_and_clears_them_with_rest() {
        let mut s = DelimiterSplitter::new(LF);
        s.push(b"abc", |_| true);
        s.push(b"de", |_| true);
        assert_eq!(s.pending_len(), 5);
        assert_eq!(s.rest(), b"abcde");
        assert_eq!(s.pending_len(), 0);
        assert_empty(&s.rest());
    }

    #[test]
    fn copies_the_tail_so_the_caller_may_reuse_its_chunk_buffer() {
        let mut s = DelimiterSplitter::new(LF);
        let mut buf = b"xy".to_vec();
        s.push(&buf, |_| true);
        buf.fill(0x41);
        assert_eq!(s.rest(), b"xy");
    }

    #[test]
    fn stops_at_the_callback_returning_false_and_drops_the_rest_of_the_chunk() {
        let mut s = DelimiterSplitter::new(LF);
        let mut seen = Vec::new();
        s.push(b"a\nb\nc", |t| {
            seen.push(t.to_vec());
            false
        });
        assert_eq!(seen, [b"a".to_vec()]);
        assert_eq!(s.pending_len(), 0);
    }

    #[test]
    fn split_bytes_does_not_emit_an_empty_token_for_a_trailing_delimiter() {
        assert_eq!(split_bytes(b"a\nb\n", LF), [b"a" as &[u8], b"b"]);
        assert_eq!(split_bytes(b"a\nb", LF), [b"a" as &[u8], b"b"]);
        assert_empty(&split_bytes(b"", LF));
        assert_eq!(
            split_bytes(b"\n\n", LF)
                .iter()
                .map(|t| t.len())
                .collect::<Vec<_>>(),
            [0, 0]
        );
    }

    #[test]
    fn starts_with_ascii_matches_at_an_offset_and_rejects_short_input() {
        assert!(starts_with_ascii(b"diff --git", "diff", 0));
        assert!(starts_with_ascii(b"xdiff", "diff", 1));
        assert!(!starts_with_ascii(b"dif", "diff", 0));
        assert!(!starts_with_ascii(b"diFf", "diff", 0));
        assert!(!starts_with_ascii(b"d", "d", 5));
    }

    #[test]
    fn parse_decimal_parses_digit_runs_and_rejects_anything_else() {
        assert_eq!(parse_decimal(b"0"), Some(0));
        assert_eq!(parse_decimal(b"1700000000"), Some(1_700_000_000));
        assert_eq!(parse_decimal(&b"x12y"[1..3]), Some(12));
        assert_eq!(parse_decimal(b""), None);
        assert_eq!(parse_decimal(b"-1"), None);
        assert_eq!(parse_decimal(b"1a"), None);
        assert_eq!(parse_decimal(b"1/"), None);
        assert_eq!(parse_decimal(b":"), None);
        assert_eq!(parse_decimal("9".repeat(16).as_bytes()), None);
        assert_eq!(
            parse_decimal("9".repeat(15).as_bytes()),
            Some(999_999_999_999_999)
        );
    }

    #[test]
    fn hex_value_maps_hex_digits_of_both_cases() {
        let ok: Vec<_> = b"09afAF".iter().map(|&c| hex_value(c)).collect();
        assert_eq!(
            ok,
            [Some(0), Some(9), Some(10), Some(15), Some(10), Some(15)]
        );
        assert!(b"gG/:@`".iter().all(|&c| hex_value(c).is_none()));
    }

    #[test]
    fn decode_hex_into_decodes_into_the_target_offset_and_fails_on_a_non_hex_digit() {
        let mut out = [0_u8; 4];
        assert!(decode_hex_into(&b"xx0aFf"[2..], &mut out[1..3]));
        assert_eq!(out, [0, 0x0a, 0xff, 0]);
        assert!(!decode_hex_into(b"0g", &mut out[..1]));
        assert!(!decode_hex_into(b"g0", &mut out[..1]));
        assert!(!decode_hex_into(b"0", &mut out[..1]));
    }
}

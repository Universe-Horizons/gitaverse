//! Incremental UTF-8 decoder for chunked git output. Port of `text/utf8-stream-decoder.ts`.

/// Incremental UTF-8 decoder for chunked git output.
///
/// A multi-byte sequence split across chunks is held back until its remaining bytes arrive, so
/// concatenating the results of [`decode`](Self::decode) over any chunking equals decoding the
/// whole input at once. Invalid sequences become U+FFFD exactly as a one-shot lossy decode (the
/// WHATWG `TextDecoder` with `ignoreBOM: true`) would produce them; a leading BOM is kept as
/// U+FEFF.
#[derive(Debug, Clone, Default)]
pub struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

/// The number of continuation bytes a lead byte needs and the allowed range of the first one
/// (RFC 3629 table, which excludes overlong forms, surrogates and values above U+10FFFF).
fn lead_info(lead: u8) -> Option<(usize, u8, u8)> {
    match lead {
        0xc2..=0xdf => Some((1, 0x80, 0xbf)),
        0xe0 => Some((2, 0xa0, 0xbf)),
        0xed => Some((2, 0x80, 0x9f)),
        0xe1..=0xef => Some((2, 0x80, 0xbf)),
        0xf0 => Some((3, 0x90, 0xbf)),
        0xf4 => Some((3, 0x80, 0x8f)),
        0xf1..=0xf3 => Some((3, 0x80, 0xbf)),
        _ => None,
    }
}

/// Length of the suffix of `b` that is an incomplete but still possibly valid UTF-8 sequence.
fn incomplete_suffix_len(b: &[u8]) -> usize {
    let n = b.len();
    for back in 1..=n.min(3) {
        let Some(&lead) = b.get(n - back) else {
            return 0;
        };
        if (0x80..=0xbf).contains(&lead) {
            continue;
        }
        let Some((need, lo, hi)) = lead_info(lead) else {
            return 0;
        };
        if back > need {
            return 0;
        }
        let tail = b.get(n - back + 1..).unwrap_or(&[]);
        let valid = tail.iter().enumerate().all(|(k, &c)| {
            if k == 0 {
                (lo..=hi).contains(&c)
            } else {
                (0x80..=0xbf).contains(&c)
            }
        });
        return if valid { back } else { 0 };
    }
    0
}

impl Utf8StreamDecoder {
    /// A decoder with nothing pending.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes `chunk`. Pass `final_chunk: true` with the last chunk (it may be empty) to flush
    /// a pending incomplete sequence as U+FFFD; the decoder can then be reused for a new stream.
    pub fn decode(&mut self, chunk: &[u8], final_chunk: bool) -> String {
        let mut buf = std::mem::take(&mut self.pending);
        buf.extend_from_slice(chunk);
        if !final_chunk {
            let keep = incomplete_suffix_len(&buf);
            self.pending = buf.split_off(buf.len() - keep);
        }
        String::from_utf8_lossy(&buf).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_back_a_multi_byte_sequence_split_across_chunks() {
        let mut d = Utf8StreamDecoder::new();
        let euro = "€".as_bytes();
        assert_eq!(d.decode(&euro[..1], false), "");
        assert_eq!(d.decode(&euro[1..2], false), "");
        assert_eq!(d.decode(&euro[2..], false), "€");
        assert_eq!(d.decode(&[], true), "");
    }

    #[test]
    fn flushes_an_incomplete_sequence_as_u_fffd_on_final_and_can_be_reused() {
        let mut d = Utf8StreamDecoder::new();
        assert_eq!(d.decode(&[0xe2, 0x82], false), "");
        assert_eq!(d.decode(&[], true), "\u{fffd}");
        assert_eq!(d.decode(b"ok", true), "ok");
    }

    #[test]
    fn does_not_hold_back_an_overlong_or_surrogate_prefix() {
        // After E0 only A0..BF can follow, after ED only 80..9F: these prefixes stay invalid.
        let mut d = Utf8StreamDecoder::new();
        assert_eq!(d.decode(&[0xe0, 0x80], false), "\u{fffd}\u{fffd}");
        assert_eq!(d.decode(&[0xed, 0xa0], false), "\u{fffd}\u{fffd}");
        // Valid prefixes of the same lead bytes are held back.
        assert_eq!(d.decode(&[0xe0, 0xa0], false), "");
        assert_eq!(d.decode(&[0x80], false), "\u{800}");
        assert_eq!(d.decode(&[0xed, 0x9f], false), "");
        assert_eq!(d.decode(&[0xbf], true), "\u{d7ff}");
    }

    #[test]
    fn keeps_a_leading_bom() {
        let mut d = Utf8StreamDecoder::new();
        assert_eq!(d.decode(&[0xef, 0xbb], false), "");
        assert_eq!(d.decode(&[0xbf, 0x41], true), "\u{feff}A");
    }
}

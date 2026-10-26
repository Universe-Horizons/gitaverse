//! Incremental UTF-8 decoding of pty output: node-pty's `encoding: 'utf8'` (Node's
//! `StringDecoder`), so a character split across two reads is delivered whole.

/// Decodes a byte stream chunk by chunk. Invalid sequences become U+FFFD; an incomplete
/// sequence at the end of a chunk is kept for the next one.
#[derive(Debug, Default)]
pub(crate) struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    /// Decodes `bytes` after whatever was pending; returns the text that is complete.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut out = String::with_capacity(input.len());
        let mut rest: &[u8] = &input;
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.push_str(text);
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    // `valid_up_to` marks the end of a valid prefix, so this cannot fail.
                    out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    if let Some(bad) = e.error_len() {
                        out.push(char::REPLACEMENT_CHARACTER);
                        rest = after.get(bad..).unwrap_or_default();
                    } else {
                        // An incomplete sequence at the end: wait for its other bytes.
                        self.pending = after.to_vec();
                        break;
                    }
                }
            }
        }
        out
    }

    /// Ends the stream: a still incomplete sequence becomes U+FFFD.
    pub(crate) fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            String::new()
        } else {
            self.pending.clear();
            char::REPLACEMENT_CHARACTER.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn reassembles_a_character_split_across_reads() {
        let bytes = "hé👍".as_bytes();
        let mut d = Utf8Stream::default();
        let mut out = String::new();
        for b in bytes {
            out.push_str(&d.push(&[*b]));
        }
        out.push_str(&d.finish());
        assert_eq!(out, "hé👍");
    }

    #[test]
    fn replaces_invalid_bytes_and_a_truncated_tail() {
        let mut d = Utf8Stream::default();
        assert_eq!(d.push(b"a\xffb\xc3"), "a\u{fffd}b");
        assert_eq!(d.push(b"("), "\u{fffd}(");
        assert_eq!(d.push(b"\xf0\x9f"), "");
        assert_eq!(d.finish(), "\u{fffd}");
        assert_eq!(d.finish(), "");
    }

    proptest! {
        #[test]
        fn decoding_is_independent_of_how_the_bytes_are_cut(
            bytes in prop::collection::vec(any::<u8>(), 0..64),
            cuts in prop::collection::vec(0usize..64, 0..8),
        ) {
            let mut whole = Utf8Stream::default();
            let expected = whole.push(&bytes) + &whole.finish();
            prop_assert_eq!(&expected, &String::from_utf8_lossy(&bytes).into_owned());
            let mut points: Vec<usize> = cuts.into_iter().filter(|c| *c <= bytes.len()).collect();
            points.sort_unstable();
            let mut d = Utf8Stream::default();
            let mut out = String::new();
            let mut from = 0;
            for p in points {
                out.push_str(&d.push(&bytes[from..p]));
                from = p;
            }
            out.push_str(&d.push(&bytes[from..]));
            out.push_str(&d.finish());
            prop_assert_eq!(out, expected);
        }
    }
}

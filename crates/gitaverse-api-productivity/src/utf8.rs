//! A streaming UTF-8 decoder (TS `new TextDecoder('utf-8')` with `{ stream: true }`): bytes of
//! a character split across two writes are kept until the rest arrives; invalid sequences
//! become U+FFFD, one per maximal subpart (the WHATWG rule, which `std::str::Utf8Error`
//! follows).

/// One terminal's input decoder.
#[derive(Debug, Default, Clone)]
pub(crate) struct Utf8Decoder {
    /// The bytes of an incomplete character at the end of the last chunk (at most 3).
    pending: Vec<u8>,
}

impl Utf8Decoder {
    /// Decodes `bytes` after the pending ones; an incomplete character at the end is kept
    /// (TS `decode(bytes, { stream: true })`).
    pub(crate) fn decode(&mut self, bytes: &[u8]) -> String {
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut out = String::with_capacity(input.len());
        let mut rest: &[u8] = &input;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    // `valid` is valid UTF-8 by construction.
                    out.push_str(&String::from_utf8_lossy(valid));
                    let Some(n) = e.error_len() else {
                        // An incomplete character at the end: wait for its other bytes.
                        self.pending = after.to_vec();
                        break;
                    };
                    out.push('\u{FFFD}');
                    rest = after.get(n..).unwrap_or_default();
                }
            }
        }
        out
    }

    /// Ends the stream: pending bytes become one U+FFFD (TS `decode()` without arguments).
    pub(crate) fn flush(&mut self) -> String {
        if self.pending.is_empty() {
            String::new()
        } else {
            self.pending.clear();
            "\u{FFFD}".to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_a_character_split_across_chunks() {
        let euro = "€".as_bytes();
        let mut d = Utf8Decoder::default();
        assert_eq!(d.decode(&euro[..1]), "");
        assert_eq!(d.decode(&euro[1..]), "€");
        assert_eq!(d.flush(), "");
    }

    #[test]
    fn replaces_invalid_sequences_and_flushes_a_dangling_start() {
        let mut d = Utf8Decoder::default();
        assert_eq!(d.decode(&[0x61, 0xff, 0x62]), "a\u{FFFD}b");
        assert_eq!(d.decode(&[0xe2, 0x82]), "");
        assert_eq!(d.flush(), "\u{FFFD}");
        assert_eq!(d.decode(b"ok"), "ok");
    }
}

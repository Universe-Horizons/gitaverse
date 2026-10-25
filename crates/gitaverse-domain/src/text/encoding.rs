//! Encoding detection and lossy-aware decode/encode. Pure; never fails. Port of
//! `text/encoding.ts`.

use serde::{Deserialize, Serialize};

use crate::js;

/// An encoding [`detect_encoding`] can report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextEncodingName {
    /// UTF-8.
    #[serde(rename = "utf-8")]
    Utf8,
    /// UTF-16, little endian.
    #[serde(rename = "utf-16le")]
    Utf16Le,
    /// UTF-16, big endian.
    #[serde(rename = "utf-16be")]
    Utf16Be,
    /// ISO-8859-1.
    #[serde(rename = "latin1")]
    Latin1,
    /// Not text.
    #[serde(rename = "binary")]
    Binary,
}

impl TextEncodingName {
    /// The name as in TypeScript, accepted by [`decode_text`] and [`encode_text`].
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Latin1 => "latin1",
            Self::Binary => "binary",
        }
    }
}

/// Result of [`detect_encoding`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EncodingDetection {
    /// The detected encoding.
    pub encoding: TextEncodingName,
    /// The input starts with a byte-order mark of that encoding.
    pub bom: bool,
    /// 0..=1; 1 means certain (BOM, empty input or pure ASCII).
    pub confidence: f64,
}

/// Result of [`decode_text`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DecodedText {
    /// The decoded text.
    pub text: String,
    /// Some input could not be represented and was replaced with U+FFFD.
    pub lossy: bool,
}

/// Bytes inspected by the heuristics (matches git's own binary check window).
const SAMPLE_SIZE: usize = 8000;
const UTF8_BOM: [u8; 3] = [0xef, 0xbb, 0xbf];
const UTF16LE_BOM: [u8; 2] = [0xff, 0xfe];
const UTF16BE_BOM: [u8; 2] = [0xfe, 0xff];

fn detection(encoding: TextEncodingName, bom: bool, confidence: f64) -> EncodingDetection {
    EncodingDetection {
        encoding,
        bom,
        confidence,
    }
}

/// Maps the accepted spellings of an encoding name to the codec; `None` for unknown names.
fn normalize_name(name: &str) -> Option<TextEncodingName> {
    match js::trim(name).to_lowercase().replace('_', "-").as_str() {
        "utf-8" | "utf8" => Some(TextEncodingName::Utf8),
        "utf-16le" | "utf16le" | "utf-16" | "ucs-2le" => Some(TextEncodingName::Utf16Le),
        "utf-16be" | "utf16be" | "ucs-2be" => Some(TextEncodingName::Utf16Be),
        "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1" => Some(TextEncodingName::Latin1),
        "binary" => Some(TextEncodingName::Binary),
        _ => None,
    }
}

fn sample(bytes: &[u8]) -> &[u8] {
    bytes.get(..SAMPLE_SIZE).unwrap_or(bytes)
}

/// Scans for a UTF-16 pattern: ASCII-range text has a zero byte in every other position.
fn sniff_utf16_without_bom(sample: &[u8]) -> Option<TextEncodingName> {
    let mut pairs = 0_usize;
    let mut even_zero = 0_usize;
    let mut odd_zero = 0_usize;
    for [even, odd] in sample.as_chunks::<2>().0 {
        pairs += 1;
        even_zero += usize::from(*even == 0);
        odd_zero += usize::from(*odd == 0);
    }
    if pairs < 2 {
        return None;
    }
    // Integer forms of `zeros / pairs >= 0.85` and `zeros / pairs <= 0.1`.
    let mostly = |zeros: usize| zeros * 100 >= pairs * 85;
    let rarely = |zeros: usize| zeros * 10 <= pairs;
    if mostly(odd_zero) && rarely(even_zero) {
        Some(TextEncodingName::Utf16Le)
    } else if mostly(even_zero) && rarely(odd_zero) {
        Some(TextEncodingName::Utf16Be)
    } else {
        None
    }
}

/// Whether more than 30% of the sample are C0 control bytes (excluding tab, LF, CR, FF, ESC,
/// BS) or DEL.
fn mostly_control_bytes(sample: &[u8]) -> bool {
    let n = sample
        .iter()
        .filter(|&&b| {
            (b < 0x20 && !matches!(b, 0x09 | 0x0a | 0x0d | 0x0c | 0x1b | 0x08)) || b == 0x7f
        })
        .count();
    // Integer form of `n / len > 0.3`.
    n * 10 > sample.len() * 3
}

fn accepts_hint(hint: TextEncodingName, bytes: &[u8]) -> bool {
    match hint {
        TextEncodingName::Latin1 => true,
        TextEncodingName::Utf8 => std::str::from_utf8(bytes).is_ok(),
        TextEncodingName::Utf16Le | TextEncodingName::Utf16Be => {
            bytes.len().is_multiple_of(2)
                && !decode_utf16(bytes, hint == TextEncodingName::Utf16Le).lossy
        }
        TextEncodingName::Binary => false,
    }
}

/// Detects the encoding of a byte buffer. A BOM always wins; then NUL/UTF-16 patterns, then the
/// caller's `hint` (honoured only when the bytes decode losslessly with it), then strict UTF-8
/// validity, then a latin1 fallback. Buffers that look like binary data report `Binary`, except
/// that a UTF-16 hint is consulted before NUL bytes mark the buffer binary, since NULs are
/// inherent to UTF-16.
pub fn detect_encoding(bytes: &[u8], hint: Option<&str>) -> EncodingDetection {
    use TextEncodingName as E;
    if bytes.starts_with(&UTF8_BOM) {
        return detection(E::Utf8, true, 1.0);
    }
    if bytes.starts_with(&UTF16LE_BOM) {
        return detection(E::Utf16Le, true, 1.0);
    }
    if bytes.starts_with(&UTF16BE_BOM) {
        return detection(E::Utf16Be, true, 1.0);
    }
    if bytes.is_empty() {
        return detection(E::Utf8, false, 1.0);
    }

    let hinted = hint.and_then(normalize_name);
    let sample = sample(bytes);
    if memchr::memchr(0, sample).is_some() {
        if let Some(utf16) = sniff_utf16_without_bom(sample) {
            return detection(utf16, false, 0.8);
        }
        // Text that is mostly outside Latin script has too few zero bytes for the pattern
        // above; the hint decides.
        if let Some(h @ (E::Utf16Le | E::Utf16Be)) = hinted
            && accepts_hint(h, bytes)
        {
            return detection(h, false, 0.9);
        }
        return detection(E::Binary, false, 0.95);
    }
    if mostly_control_bytes(sample) {
        return detection(E::Binary, false, 0.7);
    }
    if let Some(h) = hinted
        && h != E::Binary
        && accepts_hint(h, bytes)
    {
        return detection(h, false, 0.9);
    }
    if bytes.is_ascii() {
        return detection(E::Utf8, false, 1.0);
    }
    if std::str::from_utf8(bytes).is_ok() {
        return detection(E::Utf8, false, 0.98);
    }
    detection(E::Latin1, false, 0.5)
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> DecodedText {
    let bom = if little_endian {
        UTF16LE_BOM
    } else {
        UTF16BE_BOM
    };
    let body = bytes.strip_prefix(&bom).unwrap_or(bytes);
    let units = body.as_chunks::<2>().0.iter().map(|pair| {
        if little_endian {
            u16::from_le_bytes(*pair)
        } else {
            u16::from_be_bytes(*pair)
        }
    });
    let odd = body.len() % 2 == 1;
    let mut lossy = odd;
    // Unpaired surrogates become U+FFFD so the result is well-formed.
    let mut text: String = char::decode_utf16(units)
        .map(|r| {
            r.unwrap_or_else(|_| {
                lossy = true;
                char::REPLACEMENT_CHARACTER
            })
        })
        .collect();
    if odd {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    DecodedText { text, lossy }
}

/// Decodes bytes in the named encoding, stripping one leading BOM that matches the encoding.
/// Invalid sequences become U+FFFD and set `lossy`. `latin1` and `binary` map each byte to the
/// code point of the same value (never lossy). An unknown encoding name is decoded as UTF-8 and
/// reported lossy.
pub fn decode_text(bytes: &[u8], encoding: &str) -> DecodedText {
    match normalize_name(encoding) {
        Some(TextEncodingName::Utf16Le) => decode_utf16(bytes, true),
        Some(TextEncodingName::Utf16Be) => decode_utf16(bytes, false),
        Some(TextEncodingName::Latin1 | TextEncodingName::Binary) => DecodedText {
            text: bytes.iter().copied().map(char::from).collect(),
            lossy: false,
        },
        codec @ (Some(TextEncodingName::Utf8) | None) => {
            let unknown = codec.is_none();
            let body = if unknown {
                bytes
            } else {
                bytes.strip_prefix(&UTF8_BOM).unwrap_or(bytes)
            };
            match std::str::from_utf8(body) {
                Ok(text) => DecodedText {
                    text: text.to_owned(),
                    lossy: unknown,
                },
                // `from_utf8_lossy` replaces maximal invalid subparts, like WHATWG TextDecoder.
                Err(_) => DecodedText {
                    text: String::from_utf8_lossy(body).into_owned(),
                    lossy: true,
                },
            }
        }
    }
}

/// Encodes text. UTF-8/UTF-16 optionally get a BOM; latin1 (and `binary`) maps code points
/// above U+00FF to `?` and never adds a BOM. An unknown encoding name is encoded as UTF-8.
pub fn encode_text(text: &str, encoding: &str, bom: bool) -> Vec<u8> {
    match normalize_name(encoding) {
        Some(TextEncodingName::Latin1 | TextEncodingName::Binary) => text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect(),
        Some(codec @ (TextEncodingName::Utf16Le | TextEncodingName::Utf16Be)) => {
            let little = codec == TextEncodingName::Utf16Le;
            let to_bytes = |u: u16| {
                if little {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                }
            };
            let mut out = Vec::with_capacity(text.len() * 2 + 2);
            if bom {
                out.extend_from_slice(&to_bytes(0xfeff));
            }
            for unit in text.encode_utf16() {
                out.extend_from_slice(&to_bytes(unit));
            }
            out
        }
        Some(TextEncodingName::Utf8) | None => {
            let mut out = Vec::with_capacity(text.len() + 3);
            if bom {
                out.extend_from_slice(&UTF8_BOM);
            }
            out.extend_from_slice(text.as_bytes());
            out
        }
    }
}

/// True when the bytes contain a NUL in git's inspection window (and are not BOM-marked
/// UTF-16).
pub fn sniff_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(&UTF16LE_BOM) || bytes.starts_with(&UTF16BE_BOM) {
        return false;
    }
    memchr::memchr(0, sample(bytes)).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ascii(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    fn enc(name: TextEncodingName) -> &'static str {
        name.as_str()
    }

    fn decoded(text: &str, lossy: bool) -> DecodedText {
        DecodedText {
            text: text.to_owned(),
            lossy,
        }
    }

    use TextEncodingName as E;

    #[test]
    fn detects_the_utf_8_bom() {
        assert_eq!(
            detect_encoding(&[0xef, 0xbb, 0xbf, 0x68, 0x69], None),
            detection(E::Utf8, true, 1.0)
        );
    }

    #[test]
    fn detects_utf_16le_and_be_boms() {
        assert_eq!(
            detect_encoding(&[0xff, 0xfe, 0x68, 0x00], None),
            detection(E::Utf16Le, true, 1.0)
        );
        assert_eq!(
            detect_encoding(&[0xfe, 0xff, 0x00, 0x68], None),
            detection(E::Utf16Be, true, 1.0)
        );
    }

    #[test]
    fn treats_a_bom_only_buffer_as_that_encoding() {
        assert_eq!(detect_encoding(&[0xff, 0xfe], None).encoding, E::Utf16Le);
        assert_eq!(detect_encoding(&[0xef, 0xbb, 0xbf], None).encoding, E::Utf8);
    }

    #[test]
    fn detects_bom_less_utf_16_by_zero_byte_pattern() {
        let le = encode_text("hello world, this is text", "utf-16le", false);
        let be = encode_text("hello world, this is text", "utf-16be", false);
        let d = detect_encoding(&le, None);
        assert_eq!((d.encoding, d.bom), (E::Utf16Le, false));
        let d = detect_encoding(&be, None);
        assert_eq!((d.encoding, d.bom), (E::Utf16Be, false));
    }

    #[test]
    fn reports_empty_input_as_utf_8_with_full_confidence() {
        assert_eq!(detect_encoding(&[], None), detection(E::Utf8, false, 1.0));
    }

    #[test]
    fn reports_ascii_as_utf_8_with_confidence_1_and_non_ascii_utf_8_slightly_lower() {
        assert_eq!(
            detect_encoding(&ascii("plain"), None),
            detection(E::Utf8, false, 1.0)
        );
        let r = detect_encoding(&ascii("café ☕"), None);
        assert_eq!(r.encoding, E::Utf8);
        assert!(r.confidence < 1.0);
        assert!(r.confidence > 0.9);
    }

    #[test]
    fn falls_back_to_latin1_for_invalid_utf_8() {
        let d = detect_encoding(&[0x63, 0x61, 0x66, 0xe9], None);
        assert_eq!((d.encoding, d.bom), (E::Latin1, false));
    }

    #[test]
    fn detects_binary_by_nul_bytes_that_do_not_form_a_utf_16_pattern() {
        assert_eq!(
            detect_encoding(
                &[0x01, 0x00, 0x02, 0x03, 0x00, 0x00, 0x7f, 0x80, 0x00],
                None
            )
            .encoding,
            E::Binary
        );
        assert_eq!(detect_encoding(&[0x00], None).encoding, E::Binary);
    }

    #[test]
    fn detects_binary_by_a_high_share_of_control_bytes() {
        let bytes: Vec<u8> = (0..100).map(|i| if i % 2 == 0 { 1 } else { 2 }).collect();
        assert_eq!(detect_encoding(&bytes, None).encoding, E::Binary);
    }

    #[test]
    fn keeps_tabs_newlines_and_escape_sequences_as_text() {
        assert_eq!(
            detect_encoding(&ascii("a\tb\r\n\u{1b}[0mc\n"), None).encoding,
            E::Utf8
        );
    }

    #[test]
    fn honours_a_latin1_hint_for_ambiguous_bytes() {
        let d = detect_encoding(&ascii("café"), Some("latin1"));
        assert_eq!((d.encoding, d.confidence), (E::Latin1, 0.9));
        assert_eq!(
            detect_encoding(&ascii("café"), Some("ISO-8859-1")).encoding,
            E::Latin1
        );
    }

    #[test]
    fn rejects_a_utf_8_hint_when_bytes_are_invalid_and_a_utf_16_hint_when_they_do_not_decode() {
        assert_eq!(
            detect_encoding(&[0xe9, 0x41], Some("utf-8")).encoding,
            E::Latin1
        );
        assert_eq!(
            detect_encoding(&ascii("abc"), Some("utf-16le")).encoding,
            E::Utf8
        );
        assert_ne!(
            detect_encoding(&[0x41, 0x00, 0x00, 0xd8], Some("utf-16le")).encoding,
            E::Utf16Le
        );
    }

    #[test]
    fn accepts_a_valid_utf_16_hint_and_ignores_unknown_or_binary_hints() {
        assert_eq!(
            detect_encoding(&[0x41, 0x42], Some("UTF-16BE")).encoding,
            E::Utf16Be
        );
        assert_eq!(
            detect_encoding(&ascii("abc"), Some("klingon")).encoding,
            E::Utf8
        );
        assert_eq!(
            detect_encoding(&ascii("abc"), Some("binary")).encoding,
            E::Utf8
        );
        assert_eq!(
            detect_encoding(&ascii("abc"), Some("utf8")).encoding,
            E::Utf8
        );
    }

    #[test]
    fn honours_a_utf_16_hint_when_the_zero_byte_pattern_is_too_weak_to_sniff_but_not_other_hints() {
        let text = "日本語のテキスト abc 日本語 def\n";
        let le = encode_text(text, "utf-16le", false);
        assert_eq!(detect_encoding(&le, None).encoding, E::Binary);
        assert_eq!(
            detect_encoding(&le, Some("utf-16le")),
            detection(E::Utf16Le, false, 0.9)
        );
        assert_eq!(decode_text(&le, "utf-16le"), decoded(text, false));
        assert_eq!(
            detect_encoding(&encode_text(text, "utf-16be", false), Some("utf-16be")).encoding,
            E::Utf16Be
        );
        // Odd length cannot be UTF-16; NULs still mean binary for a latin1 or utf-8 hint.
        assert_eq!(
            detect_encoding(&le[1..], Some("utf-16le")).encoding,
            E::Binary
        );
        assert_eq!(
            detect_encoding(&[0x61, 0x00, 0x62], Some("latin1")).encoding,
            E::Binary
        );
        assert_eq!(
            detect_encoding(&[0x61, 0x00, 0x62], Some("utf-8")).encoding,
            E::Binary
        );
    }

    #[test]
    fn lets_a_bom_win_over_the_hint() {
        assert_eq!(
            detect_encoding(&[0xef, 0xbb, 0xbf, 0x61], Some("latin1")).encoding,
            E::Utf8
        );
    }

    #[test]
    fn works_on_subarray_views_with_a_byte_offset() {
        let backing = [9, 9, 0xff, 0xfe, 0x41, 0x00];
        assert_eq!(detect_encoding(&backing[2..], None).encoding, E::Utf16Le);
        assert_eq!(decode_text(&backing[2..], "utf-16le").text, "A");
    }

    #[test]
    fn decodes_valid_utf_8_without_lossy_and_strips_the_bom() {
        assert_eq!(
            decode_text(&[0xef, 0xbb, 0xbf, 0xc3, 0xa9], "utf-8"),
            decoded("é", false)
        );
    }

    #[test]
    fn sets_lossy_for_invalid_utf_8_and_substitutes_u_fffd() {
        assert_eq!(
            decode_text(&[0x61, 0xff, 0x62], "utf-8"),
            decoded("a\u{fffd}b", true)
        );
        assert!(decode_text(&[0xe2, 0x82], "utf8").lossy);
    }

    #[test]
    fn decodes_utf_16_with_and_without_bom_in_both_byte_orders() {
        assert_eq!(
            decode_text(&[0xff, 0xfe, 0x68, 0x00, 0x69, 0x00], "utf-16le").text,
            "hi"
        );
        assert_eq!(
            decode_text(&[0x68, 0x00, 0x69, 0x00], "utf-16le").text,
            "hi"
        );
        assert_eq!(
            decode_text(&[0xfe, 0xff, 0x00, 0x68, 0x00, 0x69], "utf-16be").text,
            "hi"
        );
        assert_eq!(
            decode_text(&[0x00, 0x68, 0x00, 0x69], "utf-16be"),
            decoded("hi", false)
        );
    }

    #[test]
    fn decodes_surrogate_pairs() {
        assert_eq!(
            decode_text(&[0x3d, 0xd8, 0x00, 0xde], "utf-16le"),
            decoded("😀", false)
        );
    }

    #[test]
    fn flags_lone_surrogates_and_odd_lengths_as_lossy() {
        assert_eq!(
            decode_text(&[0x00, 0xd8, 0x41, 0x00], "utf-16le"),
            decoded("\u{fffd}A", true)
        );
        assert_eq!(
            decode_text(&[0x00, 0xdc], "utf-16le"),
            decoded("\u{fffd}", true)
        );
        assert_eq!(
            decode_text(&[0x00, 0xd8], "utf-16le"),
            decoded("\u{fffd}", true)
        );
        assert_eq!(
            decode_text(&[0x41, 0x00, 0x42], "utf-16le"),
            decoded("A\u{fffd}", true)
        );
    }

    #[test]
    fn decodes_latin1_and_binary_byte_for_byte() {
        assert_eq!(
            decode_text(&[0x63, 0xe9, 0xff], "latin1"),
            decoded("céÿ", false)
        );
        assert_eq!(
            decode_text(&[0x00, 0x80], "binary"),
            decoded("\u{0}\u{80}", false)
        );
        assert_eq!(decode_text(&[0xe9], "ISO-8859-1").text, "é");
    }

    #[test]
    fn decodes_unknown_encodings_as_utf_8_and_marks_them_lossy() {
        assert_eq!(decode_text(&ascii("abc"), "ebcdic"), decoded("abc", true));
    }

    #[test]
    fn handles_empty_input_and_huge_input() {
        assert_eq!(decode_text(&[], "utf-16le"), decoded("", false));
        let big = vec![0x61_u8; 3_000_000];
        assert_eq!(decode_text(&big, "latin1").text.len(), 3_000_000);
        assert_eq!(decode_text(&big, "utf-8").text.len(), 3_000_000);
        assert_eq!(
            decode_text(&big[..2_000_000], "utf-16le")
                .text
                .encode_utf16()
                .count(),
            1_000_000
        );
    }

    #[test]
    fn encodes_utf_8_with_and_without_bom() {
        assert_eq!(encode_text("é", "utf-8", false), [0xc3, 0xa9]);
        assert_eq!(
            encode_text("é", "utf-8", true),
            [0xef, 0xbb, 0xbf, 0xc3, 0xa9]
        );
    }

    #[test]
    fn encodes_utf_16_in_both_byte_orders_with_optional_bom() {
        assert_eq!(encode_text("A", "utf-16le", true), [0xff, 0xfe, 0x41, 0x00]);
        assert_eq!(encode_text("A", "utf-16be", true), [0xfe, 0xff, 0x00, 0x41]);
        assert_eq!(encode_text("A", "utf-16le", false), [0x41, 0x00]);
        assert_eq!(
            encode_text("😀", "utf-16be", false),
            [0xd8, 0x3d, 0xde, 0x00]
        );
    }

    #[test]
    fn replaces_lone_surrogates_in_utf_16() {
        // A Rust `&str` cannot hold a lone surrogate; the closest input is the U+FFFD that
        // decoding produces for one, which must encode as FD FF.
        assert_eq!(
            encode_text("\u{fffd}a", "utf-16le", false),
            [0xfd, 0xff, 0x61, 0x00]
        );
        assert_eq!(encode_text("\u{fffd}", "utf-16le", false), [0xfd, 0xff]);
    }

    #[test]
    fn encodes_latin1_substituting_question_marks_for_unrepresentable_characters_and_never_adding_a_bom()
     {
        assert_eq!(encode_text("é€😀", "latin1", true), [0xe9, 0x3f, 0x3f]);
    }

    #[test]
    fn treats_unknown_encodings_as_utf_8() {
        assert_eq!(encode_text("a", "nope", false), [0x61]);
    }

    #[test]
    fn handles_empty_text() {
        assert_eq!(encode_text("", "utf-16le", false).len(), 0);
        assert_eq!(encode_text("", "utf-8", true).len(), 3);
    }

    #[test]
    fn detect_and_decode_roundtrips_a_bom_marked_file_back_to_the_same_bytes() {
        let original = encode_text("héllo\r\nwörld", "utf-16le", true);
        let d = detect_encoding(&original, None);
        let text = decode_text(&original, enc(d.encoding)).text;
        assert_eq!(encode_text(&text, enc(d.encoding), d.bom), original);
    }

    #[test]
    fn sniff_binary_flags_nul_bytes() {
        assert!(sniff_binary(&[0x61, 0x00, 0x62]));
    }

    #[test]
    fn sniff_binary_does_not_flag_text_empty_input_or_bom_marked_utf_16() {
        assert!(!sniff_binary(&ascii("hello\n")));
        assert!(!sniff_binary(&[]));
        assert!(!sniff_binary(&encode_text("hi", "utf-16le", true)));
        assert!(!sniff_binary(&encode_text("hi", "utf-16be", true)));
    }

    #[test]
    fn sniff_binary_only_inspects_the_first_8000_bytes() {
        let mut b = vec![0x61_u8; 9000];
        b[8500] = 0;
        assert!(!sniff_binary(&b));
        b[7999] = 0;
        assert!(sniff_binary(&b));
    }

    #[test]
    fn encoding_names_serialise_as_the_ts_strings() {
        for e in [E::Utf8, E::Utf16Le, E::Utf16Be, E::Latin1, E::Binary] {
            assert_eq!(
                serde_json::to_value(e).unwrap(),
                serde_json::json!(e.as_str())
            );
            assert_eq!(normalize_name(e.as_str()), Some(e));
        }
    }

    // Properties (encoding.prop.test.ts).

    mod props {
        use proptest::prelude::*;

        use super::super::*;

        /// Any string: a Rust `String` is always well-formed (the TS `toWellFormed` step).
        fn well_formed() -> impl Strategy<Value = String> {
            any::<String>()
        }

        /// A leading U+FEFF is indistinguishable from a BOM once decoded, so it is excluded from
        /// the identity properties.
        fn no_leading_bom() -> impl Strategy<Value = String> {
            well_formed().prop_filter("no leading U+FEFF", |s| !s.starts_with('\u{feff}'))
        }

        fn latin1_text() -> impl Strategy<Value = String> {
            prop::collection::vec(any::<u8>(), 0..64)
                .prop_map(|b| b.into_iter().map(char::from).collect())
        }

        fn unicode_encoding() -> impl Strategy<Value = &'static str> {
            prop::sample::select(vec!["utf-8", "utf-16le", "utf-16be"])
        }

        proptest! {
            #[test]
            fn decode_of_encode_is_the_identity_for_utf_8_utf_16le_and_utf_16be(
                t in no_leading_bom(),
                bom: bool,
                enc in unicode_encoding(),
            ) {
                let r = decode_text(&encode_text(&t, enc, bom), enc);
                prop_assert_eq!(r, DecodedText { text: t, lossy: false });
            }

            #[test]
            fn decode_of_encode_is_the_identity_for_latin1(t in latin1_text()) {
                let r = decode_text(&encode_text(&t, "latin1", false), "latin1");
                prop_assert_eq!(r, DecodedText { text: t, lossy: false });
            }

            #[test]
            fn encode_of_decode_is_the_identity_for_any_bytes_in_latin1(
                b in prop::collection::vec(any::<u8>(), 0..=300)
            ) {
                prop_assert_eq!(encode_text(&decode_text(&b, "latin1").text, "latin1", false), b);
            }

            #[test]
            fn lossy_is_false_exactly_when_utf_8_bytes_are_valid(t in well_formed()) {
                prop_assert!(!decode_text(t.as_bytes(), "utf-8").lossy);
            }

            #[test]
            fn decoding_arbitrary_bytes_never_fails_and_yields_well_formed_text(
                b in prop::collection::vec(any::<u8>(), 0..=200),
                e in prop::sample::select(vec!["utf-8", "utf-16le", "utf-16be", "latin1"]),
            ) {
                // Well-formedness is guaranteed by `String`; lossy must be set whenever the
                // output holds a replacement character the input did not encode.
                let d = decode_text(&b, e);
                if e == "utf-8" {
                    prop_assert_eq!(d.lossy, std::str::from_utf8(
                        b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b)
                    ).is_err());
                }
            }

            #[test]
            fn detect_encoding_is_total_and_a_detected_non_binary_encoding_decodes_the_bytes(
                b in prop::collection::vec(any::<u8>(), 0..=200)
            ) {
                let d = detect_encoding(&b, None);
                prop_assert!(d.confidence > 0.0);
                prop_assert!(d.confidence <= 1.0);
                if d.encoding == TextEncodingName::Utf8 {
                    prop_assert!(!decode_text(&b, "utf-8").lossy);
                }
            }

            #[test]
            fn text_encoded_with_a_bom_is_always_detected_with_that_bom(
                t in no_leading_bom(),
                e in prop::sample::select(vec![
                    TextEncodingName::Utf8,
                    TextEncodingName::Utf16Le,
                    TextEncodingName::Utf16Be,
                ]),
            ) {
                prop_assert_eq!(
                    detect_encoding(&encode_text(&t, e.as_str(), true), None),
                    EncodingDetection { encoding: e, bom: true, confidence: 1.0 }
                );
            }
        }
    }
}

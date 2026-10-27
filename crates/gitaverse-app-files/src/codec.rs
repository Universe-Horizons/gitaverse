//! Decoding for reads and verified encoding for writes (pure; the codecs come from domain).
//! Port of `files/codec.ts`.

use gitaverse_domain::{
    EolStyle, TextEncodingName, decode_text, detect_encoding, detect_eol, encode_text,
    normalize_eol,
};
use gitaverse_kernel::{ErrorCode, Result};

use crate::support::files_error;
use crate::types::{WritableEncoding, WriteEol};

/// What a read learns from the bytes of a file (TS `DecodedFile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFile {
    /// The bytes are not text.
    pub binary: bool,
    /// The decoded text (`""` for binary data).
    pub content: String,
    /// The detected encoding.
    pub encoding: TextEncodingName,
    /// The bytes started with a byte order mark.
    pub bom: bool,
    /// The line endings of `content`.
    pub eol: EolStyle,
    /// Some bytes became U+FFFD.
    pub lossy: bool,
}

/// Decodes the bytes of a file, detecting binary data, encoding, BOM and line endings.
pub fn decode_file(bytes: &[u8], hint: Option<&str>) -> DecodedFile {
    let det = detect_encoding(bytes, hint);
    if det.encoding == TextEncodingName::Binary {
        return DecodedFile {
            binary: true,
            content: String::new(),
            encoding: TextEncodingName::Binary,
            bom: false,
            eol: EolStyle::None,
            lossy: false,
        };
    }
    let decoded = decode_text(bytes, det.encoding.as_str());
    DecodedFile {
        binary: false,
        eol: detect_eol(&decoded.text),
        content: decoded.text,
        encoding: det.encoding,
        bom: det.bom,
        lossy: decoded.lossy,
    }
}

/// How a save turns text into bytes (TS `EncodeSpec`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeSpec {
    /// The encoding.
    pub encoding: WritableEncoding,
    /// The line-ending choice.
    pub eol: WriteEol,
    /// Write a byte order mark (ignored for latin1).
    pub bom: bool,
}

/// Applies the line-ending choice and encodes `content`.
///
/// TS also refuses unpaired UTF-16 surrogates here; a Rust `&str` cannot hold them, so only the
/// latin1 check remains (PARITY.md).
///
/// # Errors
///
/// `InvalidArgument` (`files.unencodable`) when the text has characters the encoding cannot
/// represent (the codecs would silently substitute them), so a save never corrupts content.
pub fn encode_content(content: &str, spec: &EncodeSpec) -> Result<Vec<u8>> {
    if spec.encoding == WritableEncoding::Latin1 && content.chars().any(|c| u32::from(c) > 0xff) {
        return Err(files_error(
            ErrorCode::InvalidArgument,
            "files.unencodable",
            "The text has characters that cannot be saved in the chosen encoding.",
        )
        .with_detail("encoding", spec.encoding.as_str()));
    }
    let bom = spec.bom && spec.encoding != WritableEncoding::Latin1;
    Ok(match spec.eol.line_ending() {
        None => encode_text(content, spec.encoding.as_str(), bom),
        Some(eol) => encode_text(&normalize_eol(content, eol), spec.encoding.as_str(), bom),
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn enc(content: &str, encoding: WritableEncoding, eol: WriteEol, bom: bool) -> Result<Vec<u8>> {
        encode_content(content, &EncodeSpec { encoding, eol, bom })
    }

    fn utf8(content: &str) -> Result<Vec<u8>> {
        enc(content, WritableEncoding::Utf8, WriteEol::Keep, false)
    }

    // codec.test.ts: decodeFile

    #[test]
    fn reads_utf_8_with_lf_endings() {
        assert_eq!(
            decode_file(b"a\nb\n", None),
            DecodedFile {
                binary: false,
                content: "a\nb\n".to_owned(),
                encoding: TextEncodingName::Utf8,
                bom: false,
                eol: EolStyle::Lf,
                lossy: false,
            }
        );
    }

    #[test]
    fn keeps_crlf_in_the_content_and_reports_it() {
        let d = decode_file(b"a\r\nb\r\n", None);
        assert_eq!(d.content, "a\r\nb\r\n");
        assert_eq!(d.eol, EolStyle::Crlf);
    }

    #[test]
    fn reports_mixed_endings_and_no_endings() {
        assert_eq!(decode_file(b"a\r\nb\n", None).eol, EolStyle::Mixed);
        assert_eq!(decode_file(b"abc", None).eol, EolStyle::None);
    }

    #[test]
    fn treats_an_empty_file_as_empty_utf_8_text() {
        let d = decode_file(&[], None);
        assert!(!d.binary);
        assert_eq!(d.content, "");
        assert_eq!(d.encoding, TextEncodingName::Utf8);
        assert_eq!(d.eol, EolStyle::None);
    }

    #[test]
    fn strips_and_reports_a_utf_8_bom() {
        let d = decode_file(&[0xef, 0xbb, 0xbf, 0x68, 0x69], None);
        assert_eq!(
            (d.content.as_str(), d.bom, d.encoding),
            ("hi", true, TextEncodingName::Utf8)
        );
    }

    #[test]
    fn decodes_utf_16_with_a_bom_in_both_byte_orders() {
        let le = decode_file(&[0xff, 0xfe, 0x68, 0, 0x69, 0], None);
        assert_eq!(
            (le.content.as_str(), le.encoding, le.bom),
            ("hi", TextEncodingName::Utf16Le, true)
        );
        let be = decode_file(&[0xfe, 0xff, 0, 0x68, 0, 0x69], None);
        assert_eq!(
            (be.content.as_str(), be.encoding, be.bom),
            ("hi", TextEncodingName::Utf16Be, true)
        );
    }

    #[test]
    fn falls_back_to_latin1_for_bytes_that_are_not_utf_8() {
        let d = decode_file(&[0x63, 0x61, 0x66, 0xe9], None);
        assert_eq!(
            (d.content.as_str(), d.encoding, d.lossy),
            ("café", TextEncodingName::Latin1, false)
        );
    }

    #[test]
    fn honours_an_encoding_hint_that_decodes_losslessly() {
        let d = decode_file(&[0xc3, 0xa9], Some("latin1"));
        assert_eq!(d.encoding, TextEncodingName::Latin1);
        assert_eq!(d.content, "Ã©");
    }

    #[test]
    fn marks_nul_bearing_data_as_binary_with_empty_content() {
        assert_eq!(
            decode_file(&[0x50, 0x4b, 0, 3, 4, 0, 0], None),
            DecodedFile {
                binary: true,
                content: String::new(),
                encoding: TextEncodingName::Binary,
                bom: false,
                eol: EolStyle::None,
                lossy: false,
            }
        );
    }

    #[test]
    fn reads_bom_less_utf_16_whose_code_units_look_like_control_bytes_as_binary_the_safe_outcome() {
        // U+0E01 as UTF-16BE is 0E 01: no BOM, no NUL, mostly control bytes.
        assert!(decode_file(&[0x0e, 0x01, 0x0e, 0x02], Some("utf-16be")).binary);
    }

    #[test]
    fn decodes_astral_characters_and_combining_marks_intact() {
        let s = "á 😀 日本語 Ünï\n";
        assert_eq!(decode_file(s.as_bytes(), None).content, s);
    }

    #[test]
    fn reports_lossy_decoding_of_utf_16_with_a_dangling_byte() {
        assert!(decode_file(&[0xff, 0xfe, 0x68, 0, 0x69], None).lossy);
    }

    // codec.test.ts: encodeContent

    #[test]
    fn encodes_utf_8_without_a_bom_by_default_and_with_one_on_request() {
        assert_eq!(utf8("hi").unwrap(), b"hi");
        assert_eq!(
            enc("hi", WritableEncoding::Utf8, WriteEol::Keep, true).unwrap(),
            [0xef, 0xbb, 0xbf, 0x68, 0x69]
        );
    }

    #[test]
    fn rewrites_endings_to_lf_or_crlf_and_leaves_them_with_keep() {
        let e = |eol| enc("a\r\nb\nc", WritableEncoding::Utf8, eol, false).unwrap();
        assert_eq!(e(WriteEol::Lf), b"a\nb\nc");
        assert_eq!(e(WriteEol::Crlf), b"a\r\nb\r\nc");
        assert_eq!(e(WriteEol::Keep), b"a\r\nb\nc");
    }

    #[test]
    fn encodes_utf_16_in_both_byte_orders_with_and_without_a_bom() {
        assert_eq!(
            enc("hi", WritableEncoding::Utf16Le, WriteEol::Keep, true).unwrap(),
            [0xff, 0xfe, 0x68, 0, 0x69, 0]
        );
        assert_eq!(
            enc("hi", WritableEncoding::Utf16Be, WriteEol::Keep, false).unwrap(),
            [0, 0x68, 0, 0x69]
        );
    }

    #[test]
    fn encodes_latin1_and_never_writes_a_bom_for_it() {
        assert_eq!(
            enc("café", WritableEncoding::Latin1, WriteEol::Keep, true).unwrap(),
            [0x63, 0x61, 0x66, 0xe9]
        );
    }

    #[test]
    fn refuses_characters_latin1_cannot_hold_instead_of_substituting_them() {
        let e = enc("日本", WritableEncoding::Latin1, WriteEol::Keep, false).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "files.unencodable");
        assert_eq!(
            e.details().get("encoding").and_then(|v| v.as_str()),
            Some("latin1")
        );
        assert!(enc("a😀", WritableEncoding::Latin1, WriteEol::Keep, false).is_err());
    }

    /// TS also checks that unpaired surrogates are refused; a Rust `&str` cannot contain one
    /// (and `serde_json` rejects them in parameters), so only the accepted pairs remain.
    #[test]
    fn refuses_unpaired_surrogates_in_every_unicode_encoding_accepts_valid_pairs() {
        for encoding in [
            WritableEncoding::Utf8,
            WritableEncoding::Utf16Le,
            WritableEncoding::Utf16Be,
        ] {
            assert!(enc("a😀b", encoding, WriteEol::Keep, false).is_ok());
        }
        assert!(serde_json::from_str::<String>(r#""a\ud800b""#).is_err());
        assert!(serde_json::from_str::<String>(r#""a\udc00""#).is_err());
    }

    #[test]
    fn encodes_an_empty_string() {
        assert_eq!(utf8("").unwrap(), Vec::<u8>::new());
        assert_eq!(
            enc("", WritableEncoding::Utf8, WriteEol::Keep, true).unwrap(),
            [0xef, 0xbb, 0xbf]
        );
    }

    #[test]
    fn handles_a_very_large_text() {
        let big = "line\n".repeat(1_000_000);
        let r = enc(&big, WritableEncoding::Utf8, WriteEol::Crlf, false).unwrap();
        assert_eq!(r.len(), 6_000_000);
    }

    // codec.prop.test.ts

    /// Well-formed Unicode text without control characters or a BOM character.
    fn well_formed() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<char>(), 0..=200).prop_map(|chars| {
            chars
                .into_iter()
                .map(|c| match c {
                    '\u{0}'..='\u{8}'
                    | '\u{b}'
                    | '\u{c}'
                    | '\u{e}'..='\u{1f}'
                    | '\u{7f}'
                    | '\u{feff}' => ' ',
                    c => c,
                })
                .collect()
        })
    }

    fn unicode_encoding() -> impl Strategy<Value = WritableEncoding> {
        prop_oneof![
            Just(WritableEncoding::Utf8),
            Just(WritableEncoding::Utf16Le),
            Just(WritableEncoding::Utf16Be),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        #[test]
        fn utf_8_and_utf_16_text_survives_save_then_read_with_the_same_bom_choice(
            content in well_formed(),
            encoding in unicode_encoding(),
            bom in any::<bool>(),
        ) {
            let bytes = enc(&content, encoding, WriteEol::Keep, bom).unwrap();
            if !content.is_empty() {
                let back = decode_file(&bytes, Some(encoding.as_str()));
                // A BOM-less UTF-16 file whose code units look like control bytes (U+0E01 is
                // 0E 01) cannot be told from binary data; reading it as binary is the safe
                // outcome, so only text that is read as text must come back unchanged.
                if back.binary {
                    prop_assert!(!bom && encoding != WritableEncoding::Utf8);
                } else {
                    prop_assert!(!back.lossy);
                    prop_assert_eq!(&back.content, &content);
                    prop_assert_eq!(back.bom, bom);
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(500))]

        #[test]
        fn reading_then_saving_with_the_detected_settings_reproduces_the_bytes_keep_endings(
            original in proptest::collection::vec(any::<u8>(), 0..=300),
        ) {
            let d = decode_file(&original, None);
            if !d.binary && !d.lossy {
                let encoding = WritableEncoding::of(d.encoding).unwrap();
                let back = enc(&d.content, encoding, WriteEol::Keep, d.bom).unwrap();
                prop_assert_eq!(back, original);
            }
        }
    }

    proptest! {
        #[test]
        fn eol_conversion_is_idempotent_and_only_touches_line_endings(
            content in well_formed(),
            eol in prop_oneof![Just(WriteEol::Lf), Just(WriteEol::Crlf)],
        ) {
            let once = enc(&content, WritableEncoding::Utf8, eol, false).unwrap();
            let text = String::from_utf8(once.clone()).unwrap();
            let twice = enc(&text, WritableEncoding::Utf8, eol, false).unwrap();
            prop_assert_eq!(twice, once);
        }
    }
}

//! Line-ending detection and normalisation. A CR not followed by LF (classic Mac) is neither
//! counted nor rewritten; extra CRs directly before an LF are collapsed. Port of `text/eol.ts`.

use serde::{Deserialize, Serialize};

/// Line endings of a text: `None` means the text has no LF at all; `Mixed` means both bare LF
/// and CRLF occur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EolStyle {
    /// LF only.
    Lf,
    /// CRLF only.
    Crlf,
    /// Both LF and CRLF.
    Mixed,
    /// No LF at all.
    None,
}

/// A target line ending for [`normalize_eol`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineEnding {
    /// `\n`.
    Lf,
    /// `\r\n`.
    Crlf,
}

/// Classifies the line endings of `text` by its LFs (a lone CR is not a line ending). Stops at
/// the first mix.
pub fn detect_eol(text: &str) -> EolStyle {
    let bytes = text.as_bytes();
    let mut crlf = 0_usize;
    let mut lf = 0_usize;
    for i in memchr::memchr_iter(b'\n', bytes) {
        if i > 0 && bytes.get(i - 1) == Some(&b'\r') {
            crlf += 1;
        } else {
            lf += 1;
        }
        if crlf > 0 && lf > 0 {
            return EolStyle::Mixed;
        }
    }
    if crlf > 0 {
        EolStyle::Crlf
    } else if lf > 0 {
        EolStyle::Lf
    } else {
        EolStyle::None
    }
}

/// Rewrites every line ending to the requested style (any run of CRs directly before an LF is
/// part of the line ending). Idempotent.
pub fn normalize_eol(text: &str, eol: LineEnding) -> String {
    let ending = match eol {
        LineEnding::Lf => "\n",
        LineEnding::Crlf => "\r\n",
    };
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut pending_crs = 0_usize;
    for c in text.chars() {
        match c {
            '\r' => pending_crs += 1,
            '\n' => {
                pending_crs = 0;
                out.push_str(ending);
            }
            _ => {
                out.extend(std::iter::repeat_n('\r', pending_crs));
                pending_crs = 0;
                out.push(c);
            }
        }
    }
    out.extend(std::iter::repeat_n('\r', pending_crs));
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn detects_line_endings() {
        let cases = [
            ("", EolStyle::None),
            ("no newline", EolStyle::None),
            ("a\nb\n", EolStyle::Lf),
            ("a\r\nb\r\n", EolStyle::Crlf),
            ("a\r\nb\n", EolStyle::Mixed),
            ("a\nb\r\n", EolStyle::Mixed),
            ("\n", EolStyle::Lf),
            ("\r\n", EolStyle::Crlf),
            ("a\rb", EolStyle::None),
            ("\r\r\n", EolStyle::Crlf),
        ];
        for (text, expected) in cases {
            assert_eq!(detect_eol(text), expected, "{text:?}");
        }
    }

    #[test]
    fn detect_eol_handles_huge_inputs() {
        assert_eq!(detect_eol(&"line\r\n".repeat(200_000)), EolStyle::Crlf);
        assert_eq!(
            detect_eol(&format!("{}x\r\n", "line\n".repeat(200_000))),
            EolStyle::Mixed
        );
    }

    #[test]
    fn converts_to_lf_and_crlf() {
        assert_eq!(normalize_eol("a\r\nb\nc", LineEnding::Lf), "a\nb\nc");
        assert_eq!(normalize_eol("a\r\nb\nc", LineEnding::Crlf), "a\r\nb\r\nc");
    }

    #[test]
    fn collapses_repeated_crs_before_an_lf() {
        assert_eq!(normalize_eol("a\r\r\nb", LineEnding::Lf), "a\nb");
        assert_eq!(normalize_eol("a\r\r\nb", LineEnding::Crlf), "a\r\nb");
    }

    #[test]
    fn leaves_lone_cr_alone_and_handles_empty_strings() {
        assert_eq!(normalize_eol("a\rb", LineEnding::Crlf), "a\rb");
        assert_eq!(normalize_eol("", LineEnding::Lf), "");
        assert_eq!(normalize_eol("a\r", LineEnding::Lf), "a\r");
    }

    #[test]
    fn is_idempotent_on_already_normalised_text() {
        assert_eq!(normalize_eol("a\nb\n", LineEnding::Lf), "a\nb\n");
        assert_eq!(normalize_eol("a\r\nb\r\n", LineEnding::Crlf), "a\r\nb\r\n");
    }

    fn eol_soup() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec!["a", " ", "\n", "\r", "\r\n"]),
            0..40,
        )
        .prop_map(|parts| parts.concat())
    }

    fn line_ending() -> impl Strategy<Value = LineEnding> {
        prop::sample::select(vec![LineEnding::Lf, LineEnding::Crlf])
    }

    proptest! {
        #[test]
        fn is_idempotent_and_the_result_detects_as_the_requested_style_or_none(
            t in eol_soup(),
            eol in line_ending(),
        ) {
            let once = normalize_eol(&t, eol);
            prop_assert_eq!(normalize_eol(&once, eol), once.clone());
            let detected = detect_eol(&once);
            let expected = match eol {
                LineEnding::Lf => EolStyle::Lf,
                LineEnding::Crlf => EolStyle::Crlf,
            };
            prop_assert!(detected == expected || detected == EolStyle::None);
        }

        #[test]
        fn preserves_the_text_modulo_line_endings(t in any::<String>()) {
            prop_assert_eq!(
                normalize_eol(&normalize_eol(&t, LineEnding::Crlf), LineEnding::Lf),
                normalize_eol(&t, LineEnding::Lf)
            );
        }

        #[test]
        fn never_changes_the_number_of_lfs(t in eol_soup(), eol in line_ending()) {
            let count = |s: &str| s.matches('\n').count();
            prop_assert_eq!(count(&normalize_eol(&t, eol)), count(&t));
        }
    }
}

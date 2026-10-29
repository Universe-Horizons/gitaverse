//! `git check-ref-format --normalize` output. Port of `refs/check-ref-format-parser.ts`.

use gitaverse_domain::RefName;
use gitaverse_kernel::Result;

use crate::internal::errors::{Near, parse_fail};
use crate::internal::utf8::decode_utf8;
use crate::internal::values::ref_name_value;

const PARSER: &str = "check-ref-format";

/// Parses the stdout of `git check-ref-format --normalize <refname>`: the normalised name and a
/// newline. (git exits 1 with no output for an invalid name; that is the executor's concern.)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CheckRefFormatParser;

impl CheckRefFormatParser {
    /// A parser.
    pub fn new() -> Self {
        Self
    }

    /// The normalised name.
    ///
    /// # Errors
    ///
    /// `ParseError` for empty or multi-line output, or an invalid ref name.
    pub fn parse_all(&self, bytes: &[u8]) -> Result<RefName> {
        let decoded = decode_utf8(bytes);
        let text = decoded.strip_suffix('\n').unwrap_or(&decoded);
        if text.is_empty() || text.contains('\n') {
            return parse_fail(
                PARSER,
                "expected exactly one line",
                None,
                Some(Near::Text(text)),
            );
        }
        ref_name_value(PARSER, text, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::expect_parse_error;

    #[test]
    fn returns_the_normalised_name() {
        let p = CheckRefFormatParser::new();
        assert_eq!(
            p.parse_all(b"refs/heads/feature/x\n").unwrap().as_str(),
            "refs/heads/feature/x"
        );
        assert_eq!(
            p.parse_all(b"refs/heads/x").unwrap().as_str(),
            "refs/heads/x"
        );
    }

    #[test]
    fn rejects_empty_multi_line_and_invalid_output() {
        let p = CheckRefFormatParser::new();
        for text in ["", "\n", "a\nb\n", "refs/heads/a..b\n"] {
            expect_parse_error(p.parse_all(text.as_bytes()), "");
        }
        for text in ["", "\n", "refs/heads/a\nrefs/heads/b\n"] {
            expect_parse_error(p.parse_all(text.as_bytes()), "exactly one line");
        }
    }
}

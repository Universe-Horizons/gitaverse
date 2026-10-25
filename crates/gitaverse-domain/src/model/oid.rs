//! Object ids. Port of `model/oid.ts`.

use gitaverse_kernel::{Message, Result};
use serde::{Deserialize, Serialize};

use super::errors::invalid_argument;
use super::newtype::string_newtype;

const SHA1_LENGTH: usize = 40;
const SHA256_LENGTH: usize = 64;
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Hash algorithm of a repository's object database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectFormat {
    /// SHA-1, 40 hex digits.
    Sha1,
    /// SHA-256, 64 hex digits.
    Sha256,
}

impl ObjectFormat {
    /// The format's name, as in TypeScript and `git rev-parse --show-object-format`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    /// Length of an id of this format in hex digits (40 or 64).
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => SHA1_LENGTH,
            Self::Sha256 => SHA256_LENGTH,
        }
    }
}

/// A git object id: 40 (SHA-1) or 64 (SHA-256) lowercase hex characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Oid(String);

string_newtype!(Oid);

impl Oid {
    /// Parses an object id. Accepts exactly 40 or 64 hex digits; upper case input is normalised
    /// to the canonical lower case, so equal ids compare equal.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for any other length or any non-hex character.
    pub fn parse(s: &str) -> Result<Self> {
        if (s.len() != SHA1_LENGTH && s.len() != SHA256_LENGTH)
            || !s.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid_argument(
                Message::new(
                    "error.oid.invalid",
                    "Not a valid object id (expected 40 or 64 hexadecimal characters).",
                ),
                s,
            ));
        }
        // The length and alphabet checks above are the Oid invariant.
        Ok(Self(s.to_ascii_lowercase()))
    }

    /// The hash algorithm implied by the length of the id.
    pub fn format(&self) -> ObjectFormat {
        if self.0.len() == SHA256_LENGTH {
            ObjectFormat::Sha256
        } else {
            ObjectFormat::Sha1
        }
    }

    /// The all-zero id of the given format, git's "no object" marker.
    pub fn null(format: ObjectFormat) -> Self {
        // Zeros of the canonical length satisfy the Oid invariant.
        Self("0".repeat(format.hex_len()))
    }

    /// True when the id is the all-zero id of either format.
    pub fn is_null(&self) -> bool {
        self.0.bytes().all(|b| b == b'0')
    }

    /// Decodes the id to its raw 20 or 32 bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (pairs, _) = self.0.as_bytes().as_chunks::<2>();
        pairs
            .iter()
            .map(|[hi, lo]| (nibble(*hi) << 4) | nibble(*lo))
            .collect()
    }

    /// Encodes raw object-id bytes as an id.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` unless `bytes` is exactly 20 or 32 bytes long.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != SHA1_LENGTH / 2 && bytes.len() != SHA256_LENGTH / 2 {
            return Err(invalid_argument(
                Message::new(
                    "error.oid.badByteLength",
                    "An object id must be 20 or 32 bytes, got {length}.",
                )
                .with_param("length", bytes.len()),
                "",
            ));
        }
        let mut hex = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            hex.push(char::from(HEX_DIGITS[usize::from(b >> 4)]));
            hex.push(char::from(HEX_DIGITS[usize::from(b & 0xf)]));
        }
        // Hex produced here has the canonical length and alphabet.
        Ok(Self(hex))
    }
}

/// Value of one hex digit; the Oid invariant guarantees `0-9` or `a-f`.
fn nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;

    fn sha1() -> String {
        "a".repeat(40)
    }

    fn sha256() -> String {
        "0123456789abcdef".repeat(4)
    }

    #[test]
    fn accepts_40_hex_digits() {
        assert_eq!(Oid::parse(&sha1()).unwrap().as_str(), sha1());
    }

    #[test]
    fn accepts_64_hex_digits() {
        assert_eq!(Oid::parse(&sha256()).unwrap().as_str(), sha256());
    }

    #[test]
    fn normalises_upper_case_to_lower_case() {
        let upper = format!("{}ABCD", "ABCDEF".repeat(6));
        let lower = format!("{}abcd", "abcdef".repeat(6));
        assert_eq!(Oid::parse(&upper).unwrap().as_str(), lower);
    }

    #[test]
    fn rejects_invalid_ids() {
        let a = |n: usize| "a".repeat(n);
        let cases = [
            ("empty", String::new()),
            ("abbreviated (7)", "abc1234".to_owned()),
            ("39 digits", a(39)),
            ("41 digits", a(41)),
            ("63 digits", a(63)),
            ("65 digits", a(65)),
            ("non-hex letter", format!("{}g", a(39))),
            ("leading space", format!(" {}", a(39))),
            ("trailing newline", format!("{}\n", a(40))),
            ("NUL", format!("{}\0", a(39))),
            ("unicode digit", format!("{}\u{0661}", a(39))),
            ("full-width hex", format!("{}\u{ff41}", a(39))),
            ("0x prefix", format!("0x{}", a(38))),
        ];
        for (label, input) in cases {
            let err = Oid::parse(&input).expect_err(label);
            assert_eq!(err.code(), ErrorCode::InvalidArgument, "{label}");
        }
    }

    #[test]
    fn truncates_huge_inputs_in_the_error_details() {
        let err = Oid::parse(&"a".repeat(100_000)).unwrap_err();
        let input = err.details().get("input").and_then(|v| v.as_str()).unwrap();
        assert!(input.len() < 300);
    }

    #[test]
    fn oid_format_follows_the_length() {
        assert_eq!(Oid::parse(&sha1()).unwrap().format(), ObjectFormat::Sha1);
        assert_eq!(
            Oid::parse(&sha256()).unwrap().format(),
            ObjectFormat::Sha256
        );
    }

    #[test]
    fn round_trips_bytes_for_both_formats() {
        for s in [sha1(), sha256()] {
            let bytes = Oid::parse(&s).unwrap().to_bytes();
            assert_eq!(bytes.len(), s.len() / 2);
            assert_eq!(Oid::from_bytes(&bytes).unwrap().as_str(), s);
        }
    }

    #[test]
    fn decodes_known_bytes() {
        let bytes = Oid::parse(&"01ff".repeat(10)).unwrap().to_bytes();
        assert_eq!(bytes[..4], [1, 255, 1, 255]);
    }

    #[test]
    fn oid_from_bytes_rejects_other_lengths() {
        for n in [0, 1, 19, 21, 31, 33] {
            let err = Oid::from_bytes(&vec![0; n]).unwrap_err();
            assert_eq!(err.code(), ErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn null_oid_is_null_oid() {
        assert_eq!(Oid::null(ObjectFormat::Sha1).as_str(), "0".repeat(40));
        assert_eq!(Oid::null(ObjectFormat::Sha256).as_str(), "0".repeat(64));
        assert!(Oid::null(ObjectFormat::Sha256).is_null());
        assert!(!Oid::parse(&sha1()).unwrap().is_null());
    }

    #[test]
    fn serialises_as_a_plain_string_and_validates_when_deserialised() {
        let oid = Oid::parse(&sha1()).unwrap();
        assert_eq!(
            serde_json::to_value(&oid).unwrap(),
            serde_json::json!(sha1())
        );
        let back: Oid = serde_json::from_value(serde_json::json!("A".repeat(40))).unwrap();
        assert_eq!(back, "a".repeat(40).as_str());
        assert!(serde_json::from_value::<Oid>(serde_json::json!("nope")).is_err());
        assert_eq!(
            serde_json::to_value(ObjectFormat::Sha256).unwrap(),
            serde_json::json!("sha256")
        );
    }
}

//! Revision expressions. Port of `model/revspec.ts`.

use gitaverse_kernel::{Message, Result};

use super::errors::{has_control_char, invalid_argument};
use super::newtype::string_newtype;
use super::oid::Oid;
use super::ref_name::RefName;

/// A revision expression (`HEAD~3`, `main..topic`, `v1.0^{commit}`) that is safe to pass as
/// argv.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Revspec(String);

string_newtype!(Revspec);

impl Revspec {
    /// Validates a revision expression. Semantics are left to git; this only rejects what could
    /// never be a revision or could be misread as an option: empty, leading `-`, NUL and other
    /// control characters (newlines included). Spaces are legal (`HEAD@{2 days ago}`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when rejected.
    pub fn parse(s: &str) -> Result<Self> {
        if s.is_empty() {
            return Err(invalid_argument(
                Message::new("error.revspec.empty", "A revision is empty."),
                s,
            ));
        }
        if s.starts_with('-') {
            return Err(invalid_argument(
                Message::new(
                    "error.revspec.dash",
                    "A revision must not start with \"-\".",
                ),
                s,
            ));
        }
        if has_control_char(s) {
            return Err(invalid_argument(
                Message::new(
                    "error.revspec.control",
                    "A revision must not contain control characters.",
                ),
                s,
            ));
        }
        // Non-empty, no leading '-', no control chars: the Revspec invariant.
        Ok(Self(s.to_owned()))
    }
}

/// An object id is always a valid revision (hex digits only).
impl From<Oid> for Revspec {
    fn from(oid: Oid) -> Self {
        Self(oid.into_string())
    }
}

/// A ref name is always a valid revision: it is non-empty, never starts with `-` and has no
/// control characters (the `RefName` invariant).
impl From<RefName> for Revspec {
    fn from(name: RefName) -> Self {
        Self(name.into_string())
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;

    #[test]
    fn accepts_revisions() {
        let forty = "a".repeat(40);
        for s in [
            "HEAD",
            "HEAD~3",
            "HEAD^^2",
            "main..topic",
            "main...topic",
            "v1.0^{commit}",
            "HEAD@{2 days ago}",
            ":/fix typo",
            forty.as_str(),
            "refs/heads/\u{00fc}",
            "HEAD:path with space.txt",
            "@",
        ] {
            assert_eq!(Revspec::parse(s).unwrap(), s);
        }
    }

    #[test]
    fn rejects_invalid_revisions() {
        for (label, s) in [
            ("empty", ""),
            ("leading dash", "-x"),
            ("option", "--upload-pack=evil"),
            ("single dash", "-"),
            ("NUL", "a\0b"),
            ("newline", "a\nb"),
            ("carriage return", "a\rb"),
            ("tab", "a\tb"),
            ("DEL", "a\x7fb"),
            ("leading NUL", "\0"),
        ] {
            let err = Revspec::parse(s).expect_err(label);
            assert_eq!(err.code(), ErrorCode::InvalidArgument, "{label}");
        }
    }

    #[test]
    fn allows_a_dash_that_is_not_leading() {
        assert!(Revspec::parse("a-b").is_ok());
        assert!(Revspec::parse(" -x").is_ok());
    }

    #[test]
    fn converts_oids_and_ref_names_without_validation_errors() {
        let oid = Oid::parse(&"b".repeat(40)).unwrap();
        assert_eq!(Revspec::from(oid.clone()), oid.as_str());
        let name = RefName::parse("refs/heads/main").unwrap();
        assert_eq!(Revspec::from(name), "refs/heads/main");
    }
}

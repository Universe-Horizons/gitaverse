//! A person's name and e-mail. Port of `model/identity.ts`.

use std::fmt;

use gitaverse_kernel::{Message, Result};
use serde::{Deserialize, Serialize};

use super::errors::invalid_argument;
use crate::js;

/// A person: display name and e-mail address.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Identity {
    /// Display name (may be empty).
    pub name: String,
    /// E-mail address (may be empty).
    pub email: String,
}

/// Removes the characters git strips from names and e-mails because they would break the
/// header format (`<`, `>`, CR, LF, NUL), then trims.
fn clean(s: &str) -> String {
    let stripped: String = s
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | '\n' | '\r' | '\0'))
        .collect();
    js::trim(&stripped).to_owned()
}

impl Identity {
    /// An identity from its parts (no cleaning; formatting cleans).
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            email: email.into(),
        }
    }

    /// Parses `Name <email>` (or `<email>` alone, giving an empty name). Angle brackets are
    /// required.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when no single trailing `<...>` group is present, when the name
    /// contains `<`/`>`, or on line breaks and NUL.
    pub fn parse(s: &str) -> Result<Self> {
        let fail = || {
            invalid_argument(
                Message::new(
                    "error.identity.invalid",
                    "An identity must look like \"Name <email>\".",
                ),
                s,
            )
        };
        let trimmed = js::trim(s);
        let Some(inner) = trimmed.strip_suffix('>') else {
            return Err(fail());
        };
        if trimmed.contains(['\n', '\r', '\0']) {
            return Err(fail());
        }
        let Some(open) = inner.rfind('<') else {
            return Err(fail());
        };
        let email = inner.get(open + 1..).unwrap_or_default();
        let name = js::trim(inner.get(..open).unwrap_or_default());
        // `open` is the last '<', so only a '>' can still appear inside the e-mail.
        if email.contains('>') || name.contains(['<', '>']) {
            return Err(fail());
        }
        Ok(Self::new(name, js::trim(email)))
    }
}

/// Formats the identity as `Name <email>` like git's author/committer headers (without the
/// timestamp): the TS `formatIdentity`. `<`, `>`, line breaks and NUL are removed and the parts
/// trimmed, so the output always round-trips through [`Identity::parse`]. An empty name yields
/// `<email>`.
impl fmt::Display for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = clean(&self.name);
        let email = clean(&self.email);
        if name.is_empty() {
            write!(f, "<{email}>")
        } else {
            write!(f, "{name} <{email}>")
        }
    }
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;

    #[test]
    fn formats_name_and_email() {
        assert_eq!(
            Identity::new("Ada Lovelace", "ada@example.com").to_string(),
            "Ada Lovelace <ada@example.com>"
        );
    }

    #[test]
    fn omits_an_empty_name() {
        assert_eq!(Identity::new("", "a@b").to_string(), "<a@b>");
    }

    #[test]
    fn strips_characters_that_would_corrupt_the_header_and_trims() {
        assert_eq!(
            Identity::new("  A <B>\n", " x>@y\0 ").to_string(),
            "A B <x@y>"
        );
    }

    #[test]
    fn keeps_unicode() {
        assert_eq!(
            Identity::new("Jos\u{00e9} \u{65e5}\u{672c}", "j@x.io").to_string(),
            "Jos\u{00e9} \u{65e5}\u{672c} <j@x.io>"
        );
    }

    #[test]
    fn parses_name_and_email() {
        assert_eq!(
            Identity::parse("Ada Lovelace <ada@example.com>").unwrap(),
            Identity::new("Ada Lovelace", "ada@example.com")
        );
    }

    #[test]
    fn parses_an_email_only() {
        assert_eq!(Identity::parse("<a@b>").unwrap(), Identity::new("", "a@b"));
    }

    #[test]
    fn tolerates_surrounding_whitespace() {
        assert_eq!(
            Identity::parse("  A   <a@b>  ").unwrap(),
            Identity::new("A", "a@b")
        );
    }

    #[test]
    fn allows_an_empty_email() {
        assert_eq!(Identity::parse("A <>").unwrap(), Identity::new("A", ""));
    }

    #[test]
    fn rejects_malformed_identities() {
        for s in [
            "",
            "Ada",
            "Ada ada@x",
            "Ada <a@b> trailing",
            "A <a<b>",
            "A <b>c> <d>",
            "A <b>>",
            "A> <b>",
            "Ada>",
            "A\n<a@b>",
            "A <a\0@b>",
            "<",
        ] {
            let err = Identity::parse(s).expect_err(s);
            assert_eq!(err.code(), ErrorCode::InvalidArgument, "{s:?}");
        }
    }
}

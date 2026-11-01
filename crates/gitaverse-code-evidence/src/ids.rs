//! Evidence ids: `F1` (file), `H1` (hunk), `S1` (symbol), `E1` (link), `D1` (dependent).
//!
//! Ids are what a Claude claim cites, so they are short, stable and checkable: [`crate::link`]
//! numbers each kind from 1 in a fixed order (files by path, hunks in file order, ...), so the
//! same change always gets the same ids, and an id's kind is its prefix.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use serde::{Serialize, Serializer};

/// What an evidence id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EvKind {
    /// A changed file (`F`).
    File,
    /// A hunk (`H`).
    Hunk,
    /// A changed symbol (`S`).
    Symbol,
    /// A link between changed code (`E`).
    Link,
    /// Unchanged code that may depend on a changed symbol (`D`).
    Dependent,
}

impl EvKind {
    /// The id prefix.
    pub const fn prefix(self) -> char {
        match self {
            Self::File => 'F',
            Self::Hunk => 'H',
            Self::Symbol => 'S',
            Self::Link => 'E',
            Self::Dependent => 'D',
        }
    }

    /// The kind of a prefix.
    pub const fn from_prefix(c: char) -> Option<Self> {
        match c {
            'F' => Some(Self::File),
            'H' => Some(Self::Hunk),
            'S' => Some(Self::Symbol),
            'E' => Some(Self::Link),
            'D' => Some(Self::Dependent),
            _ => None,
        }
    }
}

/// An evidence id such as `S12`: a kind prefix and a number from 1.
///
/// Ids order by kind, then numerically (`S2` before `S10`).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct EvId {
    text: Arc<str>,
    kind: EvKind,
    number: u32,
}

impl EvId {
    /// The id of the `number`th item of `kind` (numbers start at 1).
    pub fn new(kind: EvKind, number: u32) -> Self {
        Self {
            text: Arc::from(format!("{}{number}", kind.prefix())),
            kind,
            number,
        }
    }

    /// Parses an id (`F1`, `S12`); `None` for any other text (no leading zeros, no zero).
    pub fn parse(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        let kind = EvKind::from_prefix(chars.next()?)?;
        let digits = chars.as_str();
        if digits.is_empty()
            || digits.starts_with('0')
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let number = digits.parse().ok()?;
        Some(Self::new(kind, number))
    }

    /// The id text.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// What the id names.
    pub fn kind(&self) -> EvKind {
        self.kind
    }

    /// The id's number (from 1).
    pub fn number(&self) -> u32 {
        self.number
    }
}

impl Ord for EvId {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.kind, self.number).cmp(&(other.kind, other.number))
    }
}

impl PartialOrd for EvId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for EvId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl fmt::Display for EvId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl Serialize for EvId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_print_parse_and_order_numerically() {
        let s2 = EvId::new(EvKind::Symbol, 2);
        let s10 = EvId::new(EvKind::Symbol, 10);
        assert_eq!(s2.as_str(), "S2");
        assert_eq!(s10.to_string(), "S10");
        assert!(s2 < s10);
        assert!(EvId::new(EvKind::File, 99) < s2);
        assert_eq!(EvId::parse("S10"), Some(s10.clone()));
        assert_eq!(EvId::parse("E7").map(|e| e.kind()), Some(EvKind::Link));
        assert_eq!(EvId::parse("D3").map(|e| e.number()), Some(3));
        for bad in [
            "",
            "S",
            "S0",
            "S01",
            "X1",
            "S1a",
            "s1",
            "S-1",
            "S99999999999",
        ] {
            assert_eq!(EvId::parse(bad), None, "{bad}");
        }
        assert_eq!(serde_json::to_string(&s2).unwrap(), "\"S2\"");
        assert_eq!(format!("{s2:?}"), "S2");
    }
}

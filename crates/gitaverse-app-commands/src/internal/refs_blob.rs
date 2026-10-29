//! The packed refs blob of a snapshot: one line per ref, so `All` costs one object however many
//! refs exist (port of `commands/internal/refs-blob.ts`).
//!
//! ```text
//! # gitaverse refs v1 all|list
//! <oid> <refname>
//! - <refname>          (list mode: the ref did not exist)
//! ```
//!
//! Ref names cannot contain spaces, control characters or newlines (check-ref-format), so the
//! format needs no quoting.

use std::collections::BTreeMap;

use gitaverse_domain::{Oid, RefName};
use gitaverse_kernel::{ErrorCode, Result};
use serde::{Deserialize, Serialize};

use super::support::command_error;

const HEADER: &str = "# gitaverse refs v1";

/// Whether a refs blob (and a snapshot) lists every ref or only the touched ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefsMode {
    /// Every ref (TS `'all'`).
    All,
    /// Only the refs the command declared (TS `'list'`).
    List,
}

impl RefsMode {
    /// The TS string (`all`, `list`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::List => "list",
        }
    }
}

/// Decoded content of a refs blob: ref name to object id, `None` when absent (TS `RefsContent`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefsContent {
    /// `All` or `List`.
    pub mode: RefsMode,
    /// Ref name to object id; `None` for a listed ref that did not exist.
    pub refs: BTreeMap<String, Option<Oid>>,
}

/// Renders a refs blob (refs sorted by name, so equal content gives an equal blob).
pub fn encode_refs(content: &RefsContent) -> String {
    let mut out = format!("{HEADER} {}\n", content.mode.as_str());
    for (name, oid) in &content.refs {
        let left = oid.as_ref().map_or("-", Oid::as_str);
        out.push_str(left);
        out.push(' ');
        out.push_str(name);
        out.push('\n');
    }
    out
}

/// Parses a refs blob.
///
/// # Errors
///
/// `ParseError` (`commands.snapshot.refsHeader` or `commands.snapshot.refsLine`) on anything
/// unexpected.
pub fn decode_refs(text: &str) -> Result<RefsContent> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut lines = lines.into_iter();
    let first = lines.next();
    let mode = match first {
        Some(l) if l == format!("{HEADER} all") => RefsMode::All,
        Some(l) if l == format!("{HEADER} list") => RefsMode::List,
        _ => {
            return Err(command_error(
                ErrorCode::ParseError,
                "commands.snapshot.refsHeader",
                "The snapshot refs blob has no valid header.",
            ));
        }
    };
    let mut refs = BTreeMap::new();
    for (i, line) in lines.enumerate() {
        let bad = || {
            command_error(
                ErrorCode::ParseError,
                "commands.snapshot.refsLine",
                "A snapshot refs line is invalid.",
            )
            .with_detail("line", i + 2)
        };
        let Some(space) = line.find(' ').filter(|s| *s > 0) else {
            return Err(bad());
        };
        let (left, name) = (&line[..space], &line[space + 1..]);
        if RefName::parse(name).is_err() {
            return Err(bad());
        }
        if left == "-" {
            refs.insert(name.to_owned(), None);
            continue;
        }
        let oid = Oid::parse(left).map_err(|_| bad())?;
        refs.insert(name.to_owned(), Some(oid));
    }
    Ok(RefsContent { mode, refs })
}

#[cfg(test)]
mod tests {
    use gitaverse_testing::arb::{OidFormat, arb_oid, arb_ref_name};
    use proptest::prelude::*;

    use super::*;

    fn oid(c: char) -> Oid {
        Oid::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn encodes_sorted_lines_and_decodes_them_back() {
        let content = RefsContent {
            mode: RefsMode::List,
            refs: BTreeMap::from([
                ("refs/tags/v1".to_owned(), Some(oid('b'))),
                ("refs/heads/a".to_owned(), Some(oid('a'))),
                ("refs/heads/gone".to_owned(), None),
            ]),
        };
        let text = encode_refs(&content);
        assert_eq!(
            text,
            format!(
                "# gitaverse refs v1 list\n{} refs/heads/a\n- refs/heads/gone\n{} refs/tags/v1\n",
                "a".repeat(40),
                "b".repeat(40)
            )
        );
        assert_eq!(decode_refs(&text).unwrap(), content);
        assert_eq!(
            decode_refs("# gitaverse refs v1 all").unwrap(),
            RefsContent {
                mode: RefsMode::All,
                refs: BTreeMap::new()
            }
        );
    }

    #[test]
    fn rejects_a_bad_header_or_bad_lines() {
        let bad_ref = format!("# gitaverse refs v1 all\n{} bad..ref\n", "a".repeat(40));
        for bad in [
            "",
            "refs\n",
            "# gitaverse refs v2 all\n",
            "# gitaverse refs v1 all\nnospace\n",
            "# gitaverse refs v1 all\nzz refs/heads/a\n",
            bad_ref.as_str(),
            "# gitaverse refs v1 all\n refs/heads/a\n",
        ] {
            let r = decode_refs(bad);
            assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError, "{bad:?}");
        }
        // `details.line` is the line number in the blob, the header being line 1.
        let second_bad = format!(
            "# gitaverse refs v1 list\n- refs/heads/a\n{} bad..ref\n",
            "a".repeat(40)
        );
        let e = decode_refs(&second_bad).unwrap_err();
        assert_eq!(
            e.details()
                .get("line")
                .and_then(gitaverse_kernel::DetailValue::as_i64),
            Some(3)
        );
    }

    proptest! {
        #[test]
        fn round_trips_any_set_of_refs(
            all in any::<bool>(),
            refs in proptest::collection::btree_map(
                arb_ref_name().prop_map(RefName::into_string),
                proptest::option::of(arb_oid(OidFormat::Sha1)),
                0..30,
            ),
        ) {
            let mode = if all { RefsMode::All } else { RefsMode::List };
            let content = RefsContent { mode, refs };
            prop_assert_eq!(decode_refs(&encode_refs(&content)).unwrap(), content);
        }
    }
}

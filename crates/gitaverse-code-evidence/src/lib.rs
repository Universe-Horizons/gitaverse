//! Gitaverse code evidence: the deterministic facts of a change that "Analyse with Claude"
//! cites (docs/management/decisions/0007-claude-change-analysis.md).
//!
//! For a diff (each changed file's hunks, and its old and new text when the caller has them)
//! the extractor finds:
//!
//! - the changed files (`F`), their hunks (`H`) and the symbols the hunks change (`S`): added,
//!   removed, renamed or modified (signature, body), with line ranges on both sides;
//! - links between changed code (`E`): calls, uses, imports, trait impls and tests, kept only
//!   when the name resolves;
//! - dependent queries: searches for unchanged code that a changed public symbol may affect
//!   (implementers of a trait, callers of a function, consumers of a type), which the caller
//!   runs over the repository with [`match_dependents`] and numbers (`D`) with
//!   [`assign_dependent_ids`].
//!
//! Rust is parsed with syn (a token scanner reads a side that does not parse); every other
//! language gets one symbol per hunk from git's hunk header. Every record says how sure it is
//! ([`Confidence`]), and every limit hit is reported in [`EvidenceStats`].
//!
//! Extraction has two phases so a caller can parse one file at a time on a blocking pool:
//! [`extract_file`] reads a file and drops its syntax trees; [`link`] numbers and links the
//! facts of every file. [`extract`] runs both. Ids depend only on the input, never on its
//! order.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). Rust-only: it
//! ports no TypeScript module.

pub mod dependents;
pub mod extract;
pub mod ids;
mod lang;
pub mod links;
pub mod model;

pub use crate::dependents::{assign_dependent_ids, match_dependents, rank_dependents};
pub use crate::extract::{FileFacts, extract_file};
pub use crate::ids::{EvId, EvKind};
pub use crate::links::link;
pub use crate::model::{
    Budget, Change, ChangedFile, Confidence, Dependent, DependentHit, DependentQuery, Evidence,
    EvidenceStats, FileEv, HunkEv, Language, LineRange, Link, LinkKind, Location, MatchStrength,
    QueryKind, Symbol, SymbolKind, Visibility,
};

use gitaverse_change_map::LayerMap;

/// The output of the extractor: bump it whenever the evidence of some input changes, since an
/// analysis cached under one version must not be reused under another.
pub const EXTRACTOR_VERSION: u32 = 1;

/// [`extract_file`] on every file, then [`link`]: the evidence of a whole change.
pub fn extract(files: &[ChangedFile<'_>], layers: &LayerMap, budget: &Budget) -> Evidence {
    link(
        files
            .iter()
            .map(|f| extract_file(f, layers, budget))
            .collect(),
        budget,
    )
}

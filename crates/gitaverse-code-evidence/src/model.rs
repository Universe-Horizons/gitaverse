//! The evidence records: what [`crate::extract`] reads ([`ChangedFile`], [`Budget`]) and what it
//! produces ([`Evidence`] and its files, hunks, symbols, links and dependent queries).
//!
//! Records serialise with camelCase field names; ids serialise as their text (`"S12"`).

use std::sync::Arc;

use gitaverse_change_map::PathKind;
use gitaverse_domain::{DiffStatus, Hunk};
use serde::{Serialize, Serializer};

use crate::ids::EvId;

/// One file of a change, as the caller read it.
#[derive(Debug, Clone, Copy)]
pub struct ChangedFile<'a> {
    /// The path (the new path of a rename).
    pub path: &'a str,
    /// The source path of a rename or copy.
    pub orig_path: Option<&'a str>,
    /// The change letter.
    pub status: DiffStatus,
    /// The whole old file; `None` when the file is added, binary, too large or not read.
    pub old_text: Option<&'a str>,
    /// The whole new file; `None` when the file is deleted, binary, too large or not read.
    pub new_text: Option<&'a str>,
    /// The file's hunks, with git's line numbers.
    pub hunks: &'a [Hunk],
}

/// Limits of one extraction. A limit that is hit is reported in [`EvidenceStats`], never
/// silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// A file whose old or new text is longer is not parsed (its hunks get fallback symbols).
    pub max_file_bytes: usize,
    /// A Rust file whose old or new text is longer (and at most `max_file_bytes`) is read by the
    /// token scanner instead of syn: syn's tree of 1 MiB of Rust takes about 87 MB.
    pub max_parse_bytes: usize,
    /// Files past this many parsed bytes in all (in path order) get fallback symbols.
    pub max_total_bytes: usize,
    /// Symbols past this many (in id order) are left out.
    pub max_symbols: usize,
    /// Links past this many (in id order) are left out.
    pub max_links: usize,
}

impl Default for Budget {
    /// 1 MiB per file (syn up to 512 KiB), 16 MiB in all, 5,000 symbols, 20,000 links.
    fn default() -> Self {
        Self {
            max_file_bytes: 1 << 20,
            max_parse_bytes: 512 << 10,
            max_total_bytes: 16 << 20,
            max_symbols: 5_000,
            max_links: 20_000,
        }
    }
}

/// A run of lines: `start` (1-based) and `lines` (0 for the empty range after line `start` of a
/// hunk side that adds or removes nothing, git's convention).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct LineRange {
    /// The first line.
    pub start: u32,
    /// How many lines.
    pub lines: u32,
}

impl LineRange {
    /// The lines `start..=end` (both 1-based; `end < start` gives an empty range).
    pub fn between(start: u32, end: u32) -> Self {
        Self {
            start,
            lines: end.saturating_add(1).saturating_sub(start),
        }
    }

    /// The last line (`start - 1` for an empty range).
    pub fn end(&self) -> u32 {
        (self.start + self.lines).saturating_sub(1)
    }

    /// Whether `line` is in the range.
    pub fn contains(&self, line: u32) -> bool {
        self.lines > 0 && line >= self.start && line <= self.end()
    }

    /// Whether the ranges share a line.
    pub fn overlaps(&self, other: &Self) -> bool {
        self.lines > 0 && other.lines > 0 && self.start <= other.end() && other.start <= self.end()
    }
}

/// The language a file was read as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    /// Rust (`.rs`): parsed with syn.
    Rust,
    /// TypeScript (`.ts`, `.tsx`, `.mts`, `.cts`): fallback in this build.
    TypeScript,
    /// JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`): fallback in this build.
    JavaScript,
    /// Python (`.py`): fallback in this build.
    Python,
    /// Go (`.go`): fallback in this build.
    Go,
    /// Anything else: fallback.
    Other,
}

impl Language {
    /// The language of `path`, by extension.
    pub fn of(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        match name.rsplit_once('.').map(|(_, e)| e) {
            Some("rs") => Self::Rust,
            Some("ts" | "tsx" | "mts" | "cts") => Self::TypeScript,
            Some("js" | "jsx" | "mjs" | "cjs") => Self::JavaScript,
            Some("py") => Self::Python,
            Some("go") => Self::Go,
            _ => Self::Other,
        }
    }
}

/// A changed file (`F` id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEv {
    /// Its id.
    pub id: EvId,
    /// The path.
    pub path: Arc<str>,
    /// The source path of a rename or copy.
    pub orig_path: Option<Arc<str>>,
    /// The change letter.
    pub status: DiffStatus,
    /// Its layer ([`gitaverse_change_map::LayerMap::layer_of`]).
    pub layer: Arc<str>,
    /// Its package ([`gitaverse_change_map::package_of`]).
    pub package: Option<Arc<str>>,
    /// Code, test or docs.
    #[serde(serialize_with = "path_kind_str")]
    pub kind: PathKind,
    /// The language it was read as.
    pub language: Language,
    /// Added lines (from its hunks).
    pub add: u32,
    /// Deleted lines (from its hunks).
    pub del: u32,
    /// For a test file, the changed code file it tests.
    pub tests_of: Option<EvId>,
}

/// Serialises a [`PathKind`] as `code`, `test` or `docs` (the change map has no serde).
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's serialize_with passes a reference"
)]
fn path_kind_str<S: Serializer>(kind: &PathKind, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(match kind {
        PathKind::Code => "code",
        PathKind::Test => "test",
        PathKind::Docs => "docs",
    })
}

/// A hunk (`H` id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkEv {
    /// Its id.
    pub id: EvId,
    /// Its file.
    pub file: EvId,
    /// Its position in the file (from 0).
    pub index: u32,
    /// Its old lines.
    pub old: LineRange,
    /// Its new lines.
    pub new: LineRange,
    /// The text after git's closing `@@` (usually the enclosing item).
    pub section: Option<Arc<str>>,
    /// The changed symbols it touches.
    pub symbols: Vec<EvId>,
    /// It only removes lines.
    pub pure_deletion: bool,
}

/// What kind of item a symbol is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SymbolKind {
    /// A free function.
    Fn,
    /// A function in an `impl` or a trait.
    Method,
    /// A struct.
    Struct,
    /// An enum.
    Enum,
    /// A trait.
    Trait,
    /// An `impl` block.
    Impl,
    /// An interface (other languages).
    Interface,
    /// A class (other languages).
    Class,
    /// A type alias (or an associated type).
    TypeAlias,
    /// A constant (or an associated constant).
    Const,
    /// A static.
    Static,
    /// A module.
    Module,
    /// A `macro_rules!` macro.
    Macro,
    /// A struct field.
    Field,
    /// An enum variant.
    Variant,
    /// Anything else, and every fallback symbol.
    Other,
}

/// How a symbol changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Change {
    /// Only in the new text.
    Added,
    /// Only in the old text.
    Removed,
    /// The same item under a new name.
    Renamed {
        /// The old name.
        from: Arc<str>,
    },
    /// In both texts, different.
    Modified {
        /// Its signature (the part before the body) changed.
        signature: bool,
        /// Its body, attributes or members changed.
        body: bool,
    },
}

/// How sure the extractor is of a symbol or link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Confidence {
    /// From a parse (syn), with resolved names.
    Exact,
    /// From the heuristic scanner, or a name resolved by uniqueness only.
    Heuristic,
    /// From a hunk header or a bare token match.
    Guess,
}

/// A symbol's visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Visibility {
    /// `pub`.
    Public,
    /// `pub(crate)`, `pub(super)`, `pub(in …)`.
    Restricted,
    /// No `pub`.
    Private,
    /// Not known (fallback symbols).
    Unknown,
}

/// A changed symbol (`S` id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Symbol {
    /// Its id.
    pub id: EvId,
    /// Its file.
    pub file: EvId,
    /// What it is.
    pub kind: SymbolKind,
    /// Its name (`impl Trait for Type` for an impl block).
    pub name: Arc<str>,
    /// The module path and type it is in (`store::AppStore`; `Trait for Type` inside a trait
    /// impl).
    pub container: Option<Arc<str>>,
    /// How it changed.
    pub change: Change,
    /// Its visibility.
    pub visibility: Visibility,
    /// The old signature, at most 200 characters.
    pub sig_old: Option<Arc<str>>,
    /// The new signature, at most 200 characters.
    pub sig_new: Option<Arc<str>>,
    /// Its old lines (with doc comments and attributes).
    pub old: Option<LineRange>,
    /// Its new lines (with doc comments and attributes).
    pub new: Option<LineRange>,
    /// The hunks that change it.
    pub hunks: Vec<EvId>,
    /// How sure the extractor is.
    pub confidence: Confidence,
}

/// How one piece of changed code relates to a changed symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkKind {
    /// Calls it (a function, method or macro).
    Calls,
    /// Names it (a type, constant, variant).
    Uses,
    /// Imports it (`use`).
    Imports,
    /// Implements it (`impl Trait for`).
    Implements,
    /// Extends it (other languages).
    Extends,
    /// Tests it (a test file using its tested code file's symbol).
    Tests,
}

/// Where a link was seen.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Location {
    /// The file.
    pub file: EvId,
    /// The line: in the new text, or in the old text for a deleted file.
    pub line: u32,
}

/// A link between changed code (`E` id): `from` (a symbol, or a file outside any changed
/// symbol) relates to symbol `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// Its id.
    pub id: EvId,
    /// The changed symbol (or file) the reference is in.
    pub from: EvId,
    /// The changed symbol referred to.
    pub to: EvId,
    /// How.
    pub kind: LinkKind,
    /// Where.
    pub at: Location,
    /// How sure the extractor is.
    pub confidence: Confidence,
}

/// What unchanged code a [`DependentQuery`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QueryKind {
    /// Implementations of a changed or removed trait.
    Implementers,
    /// Callers of a function whose signature changed or that was removed.
    Callers,
    /// Code that builds or matches a struct or enum whose fields or variants changed.
    Consumers,
}

/// A search for unchanged code whose behaviour a changed public symbol may change; the caller
/// runs it over the repository's other files with [`crate::match_dependents`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependentQuery {
    /// The changed symbol.
    pub symbol: EvId,
    /// The name to find (the old name of a renamed symbol).
    pub needle: Arc<str>,
    /// What qualifies it: the trait's crate for implementers, the type of a method or the module
    /// of a function for callers.
    pub qualifier: Option<Arc<str>>,
    /// What to find.
    pub kind: QueryKind,
    /// The language of the files to search.
    pub language: Language,
}

/// How strongly a dependent hit matched, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchStrength {
    /// `impl Trait for Type`.
    Structural,
    /// A qualified path (`Type::name(`, `Name {`, `Name::Variant`), or an unqualified call in a
    /// file that imports the name or its type.
    Qualified,
    /// The name alone.
    Bare,
}

/// One place in an unchanged file that matched a [`DependentQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependentHit {
    /// The file.
    pub path: Arc<str>,
    /// The line (1-based).
    pub line: u32,
    /// The matched line, without comments and string contents, at most 120 characters.
    pub label: Arc<str>,
    /// What the query looked for.
    pub kind: QueryKind,
    /// How strongly it matched.
    pub strength: MatchStrength,
    /// The query's needle (ranking prefers longer, more specific names).
    pub needle: Arc<str>,
}

/// A ranked dependent candidate with its id (`D` id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dependent {
    /// Its id.
    pub id: EvId,
    /// The changed symbol it may depend on.
    pub symbol: EvId,
    /// The file.
    pub path: Arc<str>,
    /// The line.
    pub line: u32,
    /// The matched line.
    pub label: Arc<str>,
    /// What the query looked for.
    pub kind: QueryKind,
    /// How strongly it matched.
    pub strength: MatchStrength,
}

/// What the extraction did and which limits it hit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceStats {
    /// Files parsed (syn).
    pub parsed: u32,
    /// Files read by the heuristic scanner (Rust that does not parse).
    pub heuristic: u32,
    /// Files with fallback symbols only (other languages, no text, over a limit).
    pub fallback: u32,
    /// Files not parsed because a text was over `max_file_bytes`.
    pub skipped_too_large: Vec<Arc<str>>,
    /// Symbols were left out at `max_symbols`.
    pub symbols_truncated: bool,
    /// Links were left out at `max_links`.
    pub links_truncated: bool,
    /// Files got fallback symbols because `max_total_bytes` was reached.
    pub total_bytes_truncated: bool,
}

/// The deterministic evidence of a change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    /// The changed files, by path (`F1`…).
    pub files: Vec<FileEv>,
    /// Their hunks, in file order then hunk order (`H1`…).
    pub hunks: Vec<HunkEv>,
    /// The changed symbols, in file order then line order (`S1`…).
    pub symbols: Vec<Symbol>,
    /// The links between changed code (`E1`…).
    pub links: Vec<Link>,
    /// Searches for unchanged dependent code, by symbol.
    pub queries: Vec<DependentQuery>,
    /// What the extraction did.
    pub stats: EvidenceStats,
}

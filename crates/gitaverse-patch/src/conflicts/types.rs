//! Conflict model types. Port of `conflicts/types.ts`.

use gitaverse_domain::EolStyle;
use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Serialize, Serializer};

/// Conflict-marker styles git writes (`merge.conflictStyle`). `Merge`: ours and theirs only.
/// `Diff3`: ours, base and theirs. `Zdiff3`: the diff3 syntax with the lines common to both
/// sides moved out of the region (textually identical to `Diff3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictStyle {
    /// `merge`.
    Merge,
    /// `diff3`.
    Diff3,
    /// `zdiff3`.
    Zdiff3,
}

/// Every [`ConflictStyle`] (TS `conflictStyles`).
pub const CONFLICT_STYLES: [ConflictStyle; 3] = [
    ConflictStyle::Merge,
    ConflictStyle::Diff3,
    ConflictStyle::Zdiff3,
];

impl ConflictStyle {
    /// The git name (`merge`, `diff3`, `zdiff3`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Diff3 => "diff3",
            Self::Zdiff3 => "zdiff3",
        }
    }
}

/// A side of a conflict region. `Ours` is "current", `Theirs` is "incoming".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictSide {
    /// The current side.
    Ours,
    /// The common ancestor (diff3/zdiff3 only).
    Base,
    /// The incoming side.
    Theirs,
}

impl ConflictSide {
    /// `ours`, `base` or `theirs`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ours => "ours",
            Self::Base => "base",
            Self::Theirs => "theirs",
        }
    }
}

/// Order of the two sides for [`ChunkResolution::Both`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BothOrder {
    /// `ours-first`.
    OursFirst,
    /// `theirs-first`.
    TheirsFirst,
}

/// The four marker lines of a region exactly as they appear in the file, each with its own line
/// ending (the close marker of the last line of a file may have none). Kept verbatim so that
/// rendering an unresolved file reproduces it byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ConflictMarkers {
    /// The open marker line.
    pub open: String,
    /// The base marker line; present only for diff3/zdiff3 regions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The separator line.
    pub separator: String,
    /// The close marker line.
    pub close: String,
}

/// Marker labels: the text after the marker and one space, without the line ending (`HEAD`,
/// `feature`, `181d28f (subject):path`, `merged common ancestors`). `None` for a bare marker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
pub struct ConflictLabels {
    /// Label of the open marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ours: Option<String>,
    /// Label of the base marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Label of the close marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theirs: Option<String>,
}

/// How a chunk was resolved; the produced text is [`ConflictChunk::result`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChunkResolution {
    /// The ours side.
    Ours,
    /// The theirs side.
    Theirs,
    /// The base side.
    Base,
    /// Both sides in `order`.
    Both {
        /// Which side comes first.
        order: BothOrder,
    },
    /// Individual lines (`Resolve::pick`).
    Pick,
    /// Free text (`Resolve::custom`).
    Custom,
}

/// One conflict region. Side texts are whole lines including their line endings (empty when the
/// side is empty, e.g. a deletion); they are exact slices of the parsed text. Line numbers are
/// 0-based.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename = "conflict", rename_all = "camelCase")]
pub struct ConflictChunk {
    /// Position among the file's chunks (0-based).
    pub index: usize,
    /// 0-based line of the open marker in the parsed text.
    pub start_line: usize,
    /// 0-based line after the close marker (exclusive end).
    pub end_line: usize,
    /// The ours side.
    pub ours: String,
    /// Common-ancestor text; present only for diff3/zdiff3 regions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The theirs side.
    pub theirs: String,
    /// Marker labels.
    pub labels: ConflictLabels,
    /// Marker lines.
    pub markers: ConflictMarkers,
    /// Present once the chunk is resolved, together with `result`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ChunkResolution>,
    /// The text that replaces the region in the merge result; present iff `resolution` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

/// Text outside any conflict region, verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename = "context", rename_all = "camelCase")]
pub struct ContextSegment {
    /// 0-based line where the segment starts in the parsed text.
    pub start_line: usize,
    /// The text.
    pub text: String,
}

/// A piece of a conflicted file, in file order (serialised with `kind: "context" | "conflict"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(untagged)]
#[expect(
    clippy::large_enum_variant,
    reason = "segments alternate context and chunks, so boxing chunks would save little memory \
              and cost an allocation per chunk"
)]
pub enum ConflictSegment {
    /// Text outside any region.
    Context(ContextSegment),
    /// A conflict region.
    Conflict(ConflictChunk),
}

/// A parsed conflicted file. `segments()` cover the whole text in order (concatenating them
/// reproduces it); `chunks()` are the conflict segments in the same order.
///
/// Built only by [`parse_conflicts`](crate::parse_conflicts) and changed only by
/// [`Resolve`](crate::Resolve), which keep the chunk index consistent. Serialises to the
/// TypeScript shape `{ style, markerSize, eol, segments, chunks }`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConflictFile {
    pub(crate) style: ConflictStyle,
    pub(crate) marker_size: usize,
    pub(crate) eol: EolStyle,
    pub(crate) segments: Vec<ConflictSegment>,
    /// The segment position of every chunk, in chunk order.
    pub(crate) chunk_at: Vec<usize>,
}

impl ConflictFile {
    /// The style given to the parser, else `Diff3` when any region has a base, else `Merge`.
    pub fn style(&self) -> ConflictStyle {
        self.style
    }

    /// Marker length the file was parsed with (git default 7, `conflict-marker-size`).
    pub fn marker_size(&self) -> usize {
        self.marker_size
    }

    /// Line endings of the parsed text.
    pub fn eol(&self) -> EolStyle {
        self.eol
    }

    /// Every segment, in file order.
    pub fn segments(&self) -> &[ConflictSegment] {
        &self.segments
    }

    /// The conflict chunks, in file order (`chunk_count()` of them).
    pub fn chunks(&self) -> impl DoubleEndedIterator<Item = &ConflictChunk> {
        self.segments.iter().filter_map(|s| match s {
            ConflictSegment::Conflict(c) => Some(c),
            ConflictSegment::Context(_) => None,
        })
    }

    /// The chunk `index`, if any.
    pub fn chunk(&self, index: usize) -> Option<&ConflictChunk> {
        match self.segments.get(*self.chunk_at.get(index)?) {
            Some(ConflictSegment::Conflict(c)) => Some(c),
            _ => None,
        }
    }

    /// The number of chunks.
    pub fn chunk_count(&self) -> usize {
        self.chunk_at.len()
    }

    pub(crate) fn chunk_mut(&mut self, index: usize) -> Option<&mut ConflictChunk> {
        match self.segments.get_mut(*self.chunk_at.get(index)?) {
            Some(ConflictSegment::Conflict(c)) => Some(c),
            _ => None,
        }
    }
}

impl Serialize for ConflictFile {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let chunks: Vec<&ConflictChunk> = self.chunks().collect();
        let mut s = serializer.serialize_struct("ConflictFile", 5)?;
        s.serialize_field("style", &self.style)?;
        s.serialize_field("markerSize", &self.marker_size)?;
        s.serialize_field("eol", &self.eol)?;
        s.serialize_field("segments", &self.segments)?;
        s.serialize_field("chunks", &chunks)?;
        s.end()
    }
}

/// Options of [`parse_conflicts`](crate::parse_conflicts).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParseConflictsOptions {
    /// Marker length (1..=64). Default 7. Lines with other lengths are content.
    pub marker_size: Option<usize>,
}

/// One line of a side, for [`Resolve::pick`](crate::Resolve::pick) (`line` is 0-based within
/// that side's text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LinePick {
    /// The side.
    pub side: ConflictSide,
    /// 0-based line within the side.
    pub line: usize,
}

/// Selects chunks: all, one index, or several (TS `number | readonly number[] | undefined`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ChunkSelector {
    /// Every chunk of the file.
    #[default]
    All,
    /// One chunk.
    One(usize),
    /// Several chunks (duplicates are harmless).
    Many(Vec<usize>),
}

impl From<usize> for ChunkSelector {
    fn from(index: usize) -> Self {
        Self::One(index)
    }
}

impl From<Vec<usize>> for ChunkSelector {
    fn from(indices: Vec<usize>) -> Self {
        Self::Many(indices)
    }
}

impl From<&[usize]> for ChunkSelector {
    fn from(indices: &[usize]) -> Self {
        Self::Many(indices.to_vec())
    }
}

impl<const N: usize> From<[usize; N]> for ChunkSelector {
    fn from(indices: [usize; N]) -> Self {
        Self::Many(indices.to_vec())
    }
}

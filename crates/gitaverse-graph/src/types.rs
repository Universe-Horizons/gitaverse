//! The columnar batch a graph source produces and the walk specification it consumes. Port of
//! `graph/types.ts`.

use gitaverse_domain::{ObjectFormat, Revspec};
use serde::{Deserialize, Serialize};

/// One batch of commits in columnar form, as produced by a graph source (the git CLI parser or a
/// native accelerator) and consumed by [`CommitGraphStore`](crate::CommitGraphStore).
///
/// Layout, for `count` commits in display order (children before parents):
/// - `oids`: `count * oid_len` raw bytes, commit `k` at `k * oid_len`;
/// - `parent_offsets`: CSR offsets in units of parents; the parents of commit `k` are entries
///   `parent_offsets[k] .. parent_offsets[k + 1]` of `parent_oids` (raw bytes, entry `j` at
///   `j * oid_len`). Normally `count + 1` long; a `count`-long vector is accepted, the last
///   commit's parents then run to the end of `parent_oids`;
/// - `author_times`: author time in Unix seconds;
/// - `author_names` / `author_emails` / `subjects`: one string per commit (`%aN`, `%aE`, `%s`);
/// - `is_merge`: the commit has two or more parents in git (kept even when a first-parent walk
///   trims the parent list).
///
/// The type lives in the graph crate (not ports) because the parsers produce it and depend only
/// on kernel, domain and graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnarBatch {
    /// Number of commits.
    pub count: usize,
    /// Object format of every id in the batch (20 or 32 raw bytes per id).
    pub object_format: ObjectFormat,
    /// Packed raw object ids, `count * oid_len` bytes.
    pub oids: Vec<u8>,
    /// CSR offsets into `parent_oids`, in parents (`count + 1`, or `count`, entries).
    pub parent_offsets: Vec<u32>,
    /// Packed raw parent object ids.
    pub parent_oids: Vec<u8>,
    /// Author time in Unix seconds.
    pub author_times: Vec<i64>,
    /// Author names (`%aN`).
    pub author_names: Vec<String>,
    /// Author e-mails (`%aE`).
    pub author_emails: Vec<String>,
    /// Subjects (`%s`).
    pub subjects: Vec<String>,
    /// The commit is a merge in git.
    pub is_merge: Vec<bool>,
}

impl ColumnarBatch {
    /// An empty batch of the given object format.
    pub fn empty(object_format: ObjectFormat) -> Self {
        Self {
            count: 0,
            object_format,
            oids: Vec::new(),
            parent_offsets: vec![0],
            parent_oids: Vec::new(),
            author_times: Vec::new(),
            author_names: Vec::new(),
            author_emails: Vec::new(),
            subjects: Vec::new(),
            is_merge: Vec::new(),
        }
    }

    /// Length of one raw object id of this batch in bytes: 20 (SHA-1) or 32 (SHA-256).
    pub fn oid_len(&self) -> usize {
        oid_len(self.object_format)
    }
}

/// Length of a raw object id of `format` in bytes: 20 (SHA-1) or 32 (SHA-256).
pub fn oid_len(format: ObjectFormat) -> usize {
    format.hex_len() / 2
}

/// Walk order of a graph query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphOrder {
    /// `--topo-order` (used with a commit-graph file).
    Topo,
    /// `--date-order`.
    Date,
}

/// What the graph source should walk: the specification
/// [`resolve_graph_query`](crate::resolve_graph_query) derives from the user's graph filters.
///
/// This is the domain subset of the ports-level query (which adds `paths`, `skip`, `since` and
/// `until`). An empty `include` means "no commits" (never "HEAD", which is what a bare
/// `git log` would do). Serialises to the TypeScript shape: `limit`, `firstParent` and
/// `authors` are omitted when unset, false or empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphQuery {
    /// Tips to walk from, as full OIDs (resolved under the snapshot read).
    pub include: Vec<Revspec>,
    /// Commits whose ancestry is excluded (`^rev`).
    pub exclude: Vec<Revspec>,
    /// Walk order.
    pub order: GraphOrder,
    /// Maximum number of commits of the first page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Follow only first parents (`--first-parent`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_parent: bool,
    /// Author patterns (`--author`), matched case-insensitively by the source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
}

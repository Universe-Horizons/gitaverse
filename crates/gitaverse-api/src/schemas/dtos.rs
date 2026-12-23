//! The result DTOs of `schemas/common.ts`: plain records in the TS JSON shape (camelCase keys,
//! optional fields omitted when absent), with `String` where TS carries plain strings (object
//! ids, ref names and paths do not cross the boundary as newtypes, as brands do not in TS).
//! Domain records without newtypes are reused as they are (`Signature`, `Hunk`, `BlobInfo`,
//! ...): they already serialise to the TS shape. Results are not validated at run time
//! (rust-coding-standards.md §14.4); [`GraphRowsDto::issues`] ports the one `superRefine`.

use std::collections::BTreeMap;

use gitaverse_application::CommitGraphPresence;
use gitaverse_application::SessionVisibility;
use gitaverse_domain::{
    AheadBehind, BlobInfo, ConflictKind, DiffStatus, EolStyle, FileEol, FileHistoryStatus,
    Generations, HeadKind, Hunk, NoNewlineAtEof, ObjectFormat, RefObjectType, RefTrack, Signature,
    SignatureStatus, StatusCode, StatusModes, SubmoduleStatus, TagAnnotation, TextEncodingName,
    Trailer, UntrackedMode, WordDiffSegmentKind,
};
use gitaverse_graph::{GraphOrder, OperationKind, RowLabelKind, WipCounts};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error_dto::MessageDto;
use crate::validate::{IssueCode, Issues};

/// A commit signature (TS `signatureSchema`): the domain record.
pub type SignatureDto = Signature;
/// A signature verification (TS `signatureStatusSchema`): the domain record.
pub type SignatureStatusDto = SignatureStatus;
/// A trailer (TS `trailerSchema`): the domain record.
pub type TrailerDto = Trailer;
/// Ahead/behind counts: the domain record.
pub type AheadBehindDto = AheadBehind;
/// Upstream tracking of a branch: the domain record.
pub type RefTrackDto = RefTrack;
/// A tag annotation (TS `tagAnnotationSchema`): the domain record.
pub type TagAnnotationDto = TagAnnotation;
/// A hunk with its lines (TS `hunkSchema`): the domain record.
pub type HunkDto = Hunk;
/// Blob metadata (TS `blobInfoSchema`): the domain record.
pub type BlobInfoDto = BlobInfo;
/// A configuration entry (TS `configEntrySchema`): the domain record.
pub type ConfigEntryDto = gitaverse_domain::ConfigEntry;

/// A person (TS `identitySchema`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IdentityDto {
    /// Display name.
    pub name: String,
    /// E-mail address.
    pub email: String,
}

/// A commit (TS `commitSchema`, `CommitDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDto {
    /// Object id.
    pub oid: String,
    /// Tree id.
    pub tree: String,
    /// Parent ids, first parent first.
    pub parents: Vec<String>,
    /// Author.
    pub author: SignatureDto,
    /// Committer.
    pub committer: SignatureDto,
    /// First line of the message.
    pub subject: String,
    /// The rest of the message.
    pub body: String,
    /// Signature verification, when asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureStatusDto>,
    /// Parsed trailers, when asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailers: Option<Vec<TrailerDto>>,
}

/// A commit in a list (TS `commitSummarySchema`, `CommitSummaryDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitSummaryDto {
    /// Object id.
    pub oid: String,
    /// Parent ids.
    pub parents: Vec<String>,
    /// Author.
    pub author: SignatureDto,
    /// When it was committed, in Unix seconds (the committer's time; Rust addition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<i64>,
    /// First line of the message.
    pub subject: String,
}

/// A ref (TS `refSchema`, `RefDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefDto {
    /// Full name (`refs/heads/main`).
    pub name: String,
    /// The object the ref points to.
    pub oid: String,
    /// Type of that object.
    pub object_type: RefObjectType,
    /// The commit an annotated tag peels to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peeled: Option<String>,
    /// The branch HEAD points to.
    pub is_head: bool,
    /// Upstream ref of a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// Remote of the upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_remote: Option<String>,
    /// Ahead/behind against the upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<RefTrackDto>,
    /// Worktree that has the branch checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Annotation of an annotated tag (enriched).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<TagAnnotationDto>,
    /// Ahead/behind against HEAD (enriched).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead_behind_head: Option<AheadBehindDto>,
}

/// A stash entry (TS `stashSchema`, `StashDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashDto {
    /// `stash@{index}`.
    pub index: u32,
    /// The stash commit.
    pub oid: String,
    /// The commit it was made on.
    pub base_oid: String,
    /// The index commit.
    pub index_oid: String,
    /// The untracked-files commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked_oid: Option<String>,
    /// The message.
    pub message: String,
    /// Unix seconds.
    pub time: i64,
}

/// Where HEAD points (TS `headStateSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadStateDto {
    /// Branch, detached or unborn.
    pub kind: HeadKind,
    /// The branch.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// The commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oid: Option<String>,
}

/// Remote branches of one remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRefsDto {
    /// The remote.
    pub remote: String,
    /// Its branches.
    pub refs: Vec<RefDto>,
}

/// Section counts of [`RefsViewDto`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsCountsDto {
    /// Local branches.
    pub local: u64,
    /// Remote branches.
    pub remote: u64,
    /// Tags.
    pub tags: u64,
    /// Stash entries.
    pub stashes: u64,
}

/// Generations a [`RefsViewDto`] was read at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsGenerationsDto {
    /// `refs`.
    pub refs: u64,
    /// `head`.
    pub head: u64,
    /// `stash`.
    pub stash: u64,
}

/// The refs of a repository grouped for the left panel (TS `refsViewSchema`, `RefsViewDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsViewDto {
    /// Where HEAD points.
    pub head: HeadStateDto,
    /// Local branches.
    pub local: Vec<RefDto>,
    /// Remote branches per remote.
    pub remotes: Vec<RemoteRefsDto>,
    /// Tags.
    pub tags: Vec<RefDto>,
    /// Stash entries.
    pub stashes: Vec<StashDto>,
    /// Section counts.
    pub counts: RefsCountsDto,
    /// Generations.
    pub generations: RefsGenerationsDto,
}

/// One status entry (TS `statusEntrySchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEntryDto {
    /// The path.
    pub path: String,
    /// The source of a rename or copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
    /// Index status.
    pub index: StatusCode,
    /// Worktree status.
    pub worktree: StatusCode,
    /// Submodule state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submodule: Option<SubmoduleStatus>,
    /// File modes.
    pub modes: StatusModes,
    /// Conflict kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<ConflictKind>,
    /// The path was not valid UTF-8.
    pub path_lossy: bool,
}

/// A merge, rebase, cherry-pick, revert or bisect in progress (TS `operationStateSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OperationStateDto {
    /// Nothing in progress.
    None,
    /// A merge.
    Merge {
        /// `MERGE_HEAD` commits.
        heads: Vec<String>,
    },
    /// A rebase.
    Rebase {
        /// Interactive.
        interactive: bool,
        /// The new base.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        onto: Option<String>,
        /// The branch being rebased.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_name: Option<String>,
        /// Current step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u32>,
        /// Number of steps.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u32>,
    },
    /// A cherry-pick.
    CherryPick {
        /// The commit being picked.
        head: String,
    },
    /// A revert.
    Revert {
        /// The commit being reverted.
        head: String,
    },
    /// A bisect.
    Bisect,
}

/// Upstream state of the current branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamDto {
    /// The upstream ref.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Commits ahead.
    pub ahead: u32,
    /// Commits behind.
    pub behind: u32,
}

/// The working tree status (TS `statusSchema`, `StatusDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusDto {
    /// Where HEAD points.
    pub head: HeadStateDto,
    /// Upstream state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamDto>,
    /// Changed paths.
    pub entries: Vec<StatusEntryDto>,
    /// Stash entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stash_count: Option<u32>,
    /// Operation in progress.
    pub operation: OperationStateDto,
    /// Untracked-files mode of the read.
    pub untracked_mode: UntrackedMode,
    /// The entry list was cut.
    pub truncated: bool,
}

/// One file of a diff (TS `fileDiffSummarySchema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffSummaryDto {
    /// The path.
    pub path: String,
    /// The source of a rename or copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
    /// The change.
    pub status: DiffStatus,
    /// Rename or copy similarity (percent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u32>,
    /// Added lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    /// Deleted lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
    /// A binary file.
    pub binary: bool,
    /// Old mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_old: Option<String>,
    /// New mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_new: Option<String>,
    /// A submodule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submodule: Option<bool>,
}

/// The files of a diff (TS `diffSchema`, `DiffDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffDto {
    /// The files.
    pub files: Vec<FileDiffSummaryDto>,
    /// The file list was cut.
    pub truncated: bool,
}

/// A word-diff segment of [`IntralinePairDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordSegmentDto {
    /// Equal, added or deleted text.
    pub kind: WordDiffSegmentKind,
    /// The text.
    pub text: String,
}

/// Word-level changes of a deleted/added line pair (TS `intralinePairSchema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntralinePairDto {
    /// Index of the deleted line (into the file's concatenated hunk lines).
    pub del_index: u64,
    /// Index of the added line.
    pub add_index: u64,
    /// The segments.
    pub segments: Vec<WordSegmentDto>,
    /// Similarity of the two lines, 0 to 1.
    #[serde(with = "crate::wire::num")]
    pub similarity: f64,
}

/// One file's diff with hunks (TS `fileDiffSchema`, `FileDiffDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffDto {
    /// The file summary.
    #[serde(flatten)]
    pub summary: FileDiffSummaryDto,
    /// The hunks.
    pub hunks: Vec<HunkDto>,
    /// Line endings.
    pub eol: FileEol,
    /// The hunks were cut.
    pub truncated: bool,
    /// Missing final newlines.
    pub no_newline_at_eof: NoNewlineAtEof,
    /// Intraline pairs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<IntralinePairDto>>,
}

/// The decoded text of a blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobTextDto {
    /// The detected encoding.
    pub encoding: TextEncodingName,
    /// Line endings.
    pub eol: EolStyle,
    /// The text.
    pub content: String,
    /// Some bytes could not be decoded.
    pub lossy: bool,
    /// A byte-order mark was present.
    pub bom: bool,
}

/// A file's content at a revision (TS `blobSchema`, `BlobDto`). `bytes` is binary
/// (`Uint8Array`): passed as it is in process, base64 in JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobDto {
    /// Object id.
    pub oid: String,
    /// Full size in bytes.
    pub size: u64,
    /// The bytes read (at most the requested cap).
    #[serde(with = "crate::wire::bin")]
    pub bytes: Vec<u8>,
    /// `bytes` is shorter than the blob.
    pub truncated: bool,
    /// Binary detection and MIME type.
    pub info: BlobInfoDto,
    /// The decoded text (text blobs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<BlobTextDto>,
}

/// One entry of a file history (TS `fileHistoryEntrySchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryEntryDto {
    /// The commit.
    pub commit: CommitSummaryDto,
    /// The path in that commit.
    pub path: String,
    /// The path before a rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_path: Option<String>,
    /// The change.
    pub status: FileHistoryStatus,
}

/// A commit with everything the details panel shows (TS `commitDetailsSchema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetailsDto {
    /// The commit.
    pub commit: CommitDto,
    /// Its parents.
    pub parents: Vec<CommitSummaryDto>,
    /// Refs pointing at it.
    pub refs: Vec<RefDto>,
    /// Signature verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureStatusDto>,
    /// Changed files.
    pub files: DiffDto,
    /// Trailers.
    pub trailers: Vec<TrailerDto>,
    /// `Co-authored-by` identities.
    pub co_authors: Vec<IdentityDto>,
}

/// A repository (TS `repositoryInfoSchema`). `worktree` is `null` for a bare repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryInfoDto {
    /// The session id.
    pub id: String,
    /// Worktree root.
    pub worktree: Option<String>,
    /// The git dir.
    pub git_dir: String,
    /// The common git dir.
    pub common_dir: String,
    /// Bare repository.
    pub is_bare: bool,
    /// Shallow clone.
    pub is_shallow: bool,
    /// SHA-1 or SHA-256.
    pub object_format: ObjectFormat,
}

/// An open session (TS `repoSummarySchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoSummaryDto {
    /// The session id.
    pub id: String,
    /// Worktree root (or the git dir of a bare repository).
    pub path: String,
    /// The git dir.
    pub git_dir: String,
    /// The common git dir.
    pub common_dir: String,
    /// Worktree group (the common dir).
    pub worktree_group: String,
    /// Bare repository.
    pub is_bare: bool,
    /// A linked worktree.
    pub is_linked_worktree: bool,
    /// The session's visibility.
    pub visibility: SessionVisibility,
    /// The file watcher runs.
    pub watching: bool,
    /// The session's change counters when listed (Rust addition: a client that lists them
    /// before reading knows which `repo.changed` events its reads already show).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generations: Option<Generations>,
}

/// An open graph (TS `graphHandleSchema`, `GraphHandleDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphHandleDto {
    /// The handle id.
    pub id: String,
    /// The repository.
    pub repo_id: String,
    /// `refs` generation the handle was built at.
    pub refs_generation: u64,
    /// View rows.
    pub total: u64,
    /// The walk is complete.
    pub complete: bool,
    /// Walk order.
    pub order: GraphOrder,
    /// Whether the repository had a commit-graph.
    pub commit_graph: CommitGraphPresence,
}

/// A value of a decoration's data (string, number or boolean).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DecorationValueDto {
    /// Text.
    Text(String),
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(#[serde(with = "crate::wire::num")] f64),
}

/// A badge on a ref label (pull request, CI state, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecorationDto {
    /// Provider-defined kind (`pr`).
    pub kind: String,
    /// Short text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Provider data, keyed by data.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::wire::opt_keyed"
    )]
    pub data: Option<BTreeMap<String, DecorationValueDto>>,
}

/// A ref label of a graph row (TS `rowLabelSchema`, `RowLabelDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowLabelDto {
    /// HEAD, branch, remote branch or tag.
    pub kind: RowLabelKind,
    /// The ref.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// Display name.
    pub name: String,
    /// The label of the checked-out branch.
    pub is_head: bool,
    /// Refs grouped into this label (a branch and its upstream at one commit).
    pub grouped: Vec<String>,
    /// Badges.
    pub decorations: Vec<DecorationDto>,
}

/// A synthetic graph row (TS `syntheticRowSchema`, `SyntheticRowDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SyntheticRowDto {
    /// The uncommitted changes of a worktree.
    Wip {
        /// Row id (`wip:<path>`).
        id: String,
        /// The worktree.
        worktree_path: String,
        /// The main worktree.
        is_main: bool,
        /// The commit it hangs off.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// The checked-out branch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// Change counts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counts: Option<WipCounts>,
        /// Operation in progress.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<WipOperationDto>,
    },
    /// A stash entry.
    Stash {
        /// Row id (`stash:<oid>`).
        id: String,
        /// `stash@{index}`.
        index: u32,
        /// The stash commit.
        oid: String,
        /// The commit it was made on.
        parent: String,
        /// The message.
        message: String,
        /// Unix seconds.
        time: i64,
    },
}

/// The operation of a WIP row (TS `'none' | 'merge' | ...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WipOperationDto {
    /// None.
    None,
    /// A merge.
    Merge,
    /// A rebase.
    Rebase,
    /// A cherry-pick.
    CherryPick,
    /// A revert.
    Revert,
    /// A bisect.
    Bisect,
}

impl From<OperationKind> for WipOperationDto {
    fn from(kind: OperationKind) -> Self {
        match kind {
            OperationKind::Merge => Self::Merge,
            OperationKind::Rebase => Self::Rebase,
            OperationKind::CherryPick => Self::CherryPick,
            OperationKind::Revert => Self::Revert,
            OperationKind::Bisect => Self::Bisect,
        }
    }
}

/// The labels of one row of a [`GraphRowsDto`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowLabelsDto {
    /// Index into the window.
    pub row: u64,
    /// The labels.
    pub labels: Vec<RowLabelDto>,
}

/// The synthetic row of one row of a [`GraphRowsDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntheticEntryDto {
    /// Index into the window.
    pub row: u64,
    /// The synthetic row.
    pub value: SyntheticRowDto,
}

/// An author of a [`GraphRowsDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphAuthorDto {
    /// The author id used in `author_ids`.
    pub id: i64,
    /// Name.
    pub name: String,
    /// E-mail.
    pub email: String,
}

/// Words per edge in [`GraphRowsDto::edges`]: `fromLane, toLane, toRow, kind`.
pub const GRAPH_EDGE_WORDS: usize = 4;

/// A window of graph rows, columnar so the bulk travels as binary columns (TS `graphRowsSchema`,
/// `GraphRowsDto`). Row `i` (view row `from + i`) is `oids[i]`, `lanes[i]`, `colors[i]`,
/// `author_ids[i]` (-1 for synthetic rows), `times[i]`, `subjects[i]`, `flags[i]` (bit 0:
/// merge), edges `edge_offsets[i] .. edge_offsets[i + 1]` of [`GRAPH_EDGE_WORDS`] words each
/// (`toRow` `0xFFFFFFFF` = not loaded; `kind` 0 parent, 1 merge). Labels and synthetic rows are
/// sparse lists keyed by `row` (index into the window).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRowsDto {
    /// First view row of the window.
    pub from: u64,
    /// Rows in the window.
    pub count: u64,
    /// Commit ids.
    pub oids: Vec<String>,
    /// Node columns (`Uint32Array`).
    #[serde(with = "crate::wire::bin")]
    pub lanes: Vec<u32>,
    /// Colour ids (`Uint32Array`).
    #[serde(with = "crate::wire::bin")]
    pub colors: Vec<u32>,
    /// Author ids, -1 for synthetic rows (`Int32Array`).
    #[serde(with = "crate::wire::bin")]
    pub author_ids: Vec<i32>,
    /// Unix seconds (`Float64Array`).
    #[serde(with = "crate::wire::bin")]
    pub times: Vec<f64>,
    /// Bit 0: merge (`Uint8Array`).
    #[serde(with = "crate::wire::bin")]
    pub flags: Vec<u8>,
    /// Subjects.
    pub subjects: Vec<String>,
    /// Edge offsets, `count + 1` entries (`Uint32Array`).
    #[serde(with = "crate::wire::bin")]
    pub edge_offsets: Vec<u32>,
    /// Edges, [`GRAPH_EDGE_WORDS`] words each (`Uint32Array`).
    #[serde(with = "crate::wire::bin")]
    pub edges: Vec<u32>,
    /// Labels by row.
    pub labels: Vec<RowLabelsDto>,
    /// Synthetic rows by row.
    pub synthetic: Vec<SyntheticEntryDto>,
    /// Authors of the window.
    pub authors: Vec<GraphAuthorDto>,
}

impl GraphRowsDto {
    /// The consistency issues of the columns (TS `graphRowsSchema.superRefine`): every column
    /// has `count` entries, `edge_offsets` has `count + 1` and `edges` four words per edge.
    pub fn issues(&self) -> Vec<crate::validate::Issue> {
        let mut issues = Issues::new();
        let n = usize::try_from(self.count).unwrap_or(usize::MAX);
        let sized = [
            ("oids", self.oids.len()),
            ("lanes", self.lanes.len()),
            ("colors", self.colors.len()),
            ("authorIds", self.author_ids.len()),
            ("times", self.times.len()),
            ("flags", self.flags.len()),
            ("subjects", self.subjects.len()),
        ];
        for (name, len) in sized {
            issues.field(name, |i| {
                i.check(len == n, IssueCode::Custom, "length != count");
            });
        }
        if self.edge_offsets.len() == n.saturating_add(1) {
            let last = self.edge_offsets.last().copied().unwrap_or(0);
            let words = usize::try_from(last)
                .unwrap_or(usize::MAX)
                .saturating_mul(GRAPH_EDGE_WORDS);
            issues.field("edges", |i| {
                i.check(
                    words == self.edges.len(),
                    IssueCode::Custom,
                    "length mismatch",
                );
            });
        } else {
            issues.field("edgeOffsets", |i| {
                i.add(IssueCode::Custom, "length != count + 1");
            });
        }
        issues.into_vec()
    }
}

/// An avatar (TS `avatarRefSchema`, `AvatarRefDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AvatarRefDto {
    /// Initials on a colour.
    Initials {
        /// The initials.
        initials: String,
        /// Palette index.
        color: u32,
    },
    /// An image, with initials as the fallback.
    Image {
        /// Image URL.
        url: String,
        /// Provider (`gravatar`).
        provider: String,
        /// The initials.
        initials: String,
        /// Palette index.
        color: u32,
    },
}

/// One host check of `app.doctor` (TS `doctorCheckSchema`, `DoctorCheck`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoctorCheck {
    /// Check id (`git:<repo>`, `watcher`).
    pub id: String,
    /// Passed.
    pub ok: bool,
    /// What to show.
    pub message: MessageDto,
    /// Diagnostics (plain JSON).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::wire::opt_json_object"
    )]
    pub details: Option<Map<String, Value>>,
}

/// The level of a log record (TS `logLevels`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLevelDto {
    /// Protocol detail.
    Trace,
    /// Per-command detail.
    Debug,
    /// Lifecycle.
    Info,
    /// Degraded behaviour.
    Warn,
    /// Failures.
    Error,
}

impl From<gitaverse_kernel::LogLevel> for LogLevelDto {
    fn from(level: gitaverse_kernel::LogLevel) -> Self {
        match level {
            gitaverse_kernel::LogLevel::Trace => Self::Trace,
            gitaverse_kernel::LogLevel::Debug => Self::Debug,
            gitaverse_kernel::LogLevel::Info => Self::Info,
            gitaverse_kernel::LogLevel::Warn => Self::Warn,
            gitaverse_kernel::LogLevel::Error => Self::Error,
        }
    }
}

/// A log record as the `log` event carries it (TS `logRecordSchema`, `LogRecordDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogRecordDto {
    /// Severity.
    pub level: LogLevelDto,
    /// The redacted message.
    pub msg: String,
    /// Milliseconds on the logger's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<u64>,
    /// Redacted, bounded fields (plain JSON).
    #[serde(with = "crate::wire::json_object")]
    pub fields: Map<String, Value>,
}

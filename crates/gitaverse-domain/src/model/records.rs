//! The plain records shared by every layer. Port of `model/records.ts`.
//!
//! Every record serialises to exactly the JSON shape of its TypeScript interface (camelCase
//! keys, optional fields omitted when absent), so golden `.expected.json` files compare
//! directly. Counts and line numbers are `u32`, sizes in bytes `u64`, times `i64` Unix seconds.

use serde::{Deserialize, Serialize};

use super::identity::Identity;
use super::oid::{ObjectFormat, Oid};
use super::paths::{RepoId, RepoPath, RepoRelativePath};
use super::ref_name::RefName;
use super::trailers::Trailer;

/// An identity with a point in time: Unix seconds and the author's UTC offset in minutes
/// (TS `Signature extends Identity`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    /// Display name.
    pub name: String,
    /// E-mail address.
    pub email: String,
    /// Unix seconds.
    pub time: i64,
    /// UTC offset in minutes (east positive).
    pub offset_minutes: i32,
}

impl Signature {
    /// The name and e-mail without the time.
    pub fn identity(&self) -> Identity {
        Identity::new(self.name.clone(), self.email.clone())
    }
}

/// Verification result of a commit or tag signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignatureState {
    /// Valid signature from a trusted key.
    Good,
    /// Invalid signature.
    Bad,
    /// Valid signature from a key of unknown or no trust.
    Untrusted,
    /// Valid but expired signature.
    Expired,
    /// Signature made by an expired key.
    ExpiredKey,
    /// Signature made by a revoked key.
    Revoked,
    /// The key is not available.
    MissingKey,
    /// Not signed.
    None,
}

/// Verification state of a commit or tag signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SignatureStatus {
    /// The verification result.
    pub state: SignatureState,
    /// Who signed, as reported by the verifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    /// The key id or fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// Static facts about an opened repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryInfo {
    /// Repository id.
    pub id: RepoId,
    /// Worktree root, `None` (serialised as `null`) for a bare repository.
    pub worktree: Option<RepoPath>,
    /// The git dir.
    pub git_dir: RepoPath,
    /// The common git dir (differs from `git_dir` in linked worktrees).
    pub common_dir: RepoPath,
    /// Bare repository.
    pub is_bare: bool,
    /// Shallow clone.
    pub is_shallow: bool,
    /// Hash algorithm.
    pub object_format: ObjectFormat,
}

/// A fully loaded commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    /// Commit id.
    pub oid: Oid,
    /// Root tree id.
    pub tree: Oid,
    /// Parent ids, first parent first.
    pub parents: Vec<Oid>,
    /// Author.
    pub author: Signature,
    /// Committer.
    pub committer: Signature,
    /// First line of the message.
    pub subject: String,
    /// The message after the subject.
    pub body: String,
    /// Signature verification, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureStatus>,
    /// Trailers of the body, when parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailers: Option<Vec<Trailer>>,
}

/// The lightweight commit projection used by lists such as file history.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSummary {
    /// Commit id.
    pub oid: Oid,
    /// Parent ids, first parent first.
    pub parents: Vec<Oid>,
    /// Author.
    pub author: Signature,
    /// When it was committed, in Unix seconds: the committer's time, which a rebase renews and
    /// the author's does not. `None` where git was not asked for it (file history).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<i64>,
    /// First line of the message.
    pub subject: String,
}

/// Message and tagger of an annotated tag.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagAnnotation {
    /// Tagger (absent in some old tags).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagger: Option<Signature>,
    /// First line of the tag message.
    pub subject: String,
    /// The tag message after the subject.
    pub body: String,
    /// Signature verification, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureStatus>,
}

/// Commits ahead of and behind a comparison base.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AheadBehind {
    /// Commits only on this side.
    pub ahead: u32,
    /// Commits only on the base.
    pub behind: u32,
}

/// Tracking state of a branch against its upstream (TS `AheadBehind & { gone?: boolean }`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RefTrack {
    /// Commits only on the branch.
    pub ahead: u32,
    /// Commits only on the upstream.
    pub behind: u32,
    /// The upstream is configured but no longer exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<bool>,
}

/// Type of the object a ref points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefObjectType {
    /// A commit.
    Commit,
    /// An annotated tag object.
    Tag,
    /// A tree.
    Tree,
    /// A blob.
    Blob,
}

/// A branch, remote branch or tag.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ref {
    /// Full ref name.
    pub name: RefName,
    /// The object the ref points at.
    pub oid: Oid,
    /// Type of that object.
    pub object_type: RefObjectType,
    /// For annotated tags: the object the tag finally points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peeled: Option<Oid>,
    /// HEAD points at this branch.
    pub is_head: bool,
    /// Configured upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<RefName>,
    /// Remote of the upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_remote: Option<String>,
    /// Ahead/behind against the upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<RefTrack>,
    /// Worktree that has this branch checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Annotated tag message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<TagAnnotation>,
    /// Ahead/behind against HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead_behind_head: Option<AheadBehind>,
}

/// What HEAD is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeadKind {
    /// HEAD is a symbolic ref to a branch with commits.
    Branch,
    /// HEAD holds a commit id.
    Detached,
    /// HEAD names a branch that has no commit yet.
    Unborn,
}

/// Where HEAD points.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadState {
    /// What HEAD is.
    pub kind: HeadKind,
    /// The branch HEAD names (TS field `ref`).
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<RefName>,
    /// The commit HEAD resolves to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oid: Option<Oid>,
}

/// One side of a porcelain-v2 `XY` status pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StatusCode {
    /// `.` unmodified.
    #[serde(rename = ".")]
    Unmodified,
    /// `M` modified.
    #[serde(rename = "M")]
    Modified,
    /// `T` type change.
    #[serde(rename = "T")]
    TypeChanged,
    /// `A` added.
    #[serde(rename = "A")]
    Added,
    /// `D` deleted.
    #[serde(rename = "D")]
    Deleted,
    /// `R` renamed.
    #[serde(rename = "R")]
    Renamed,
    /// `C` copied.
    #[serde(rename = "C")]
    Copied,
    /// `U` unmerged.
    #[serde(rename = "U")]
    Unmerged,
    /// `?` untracked.
    #[serde(rename = "?")]
    Untracked,
    /// `!` ignored.
    #[serde(rename = "!")]
    Ignored,
}

/// Every status code, in the order `. M T A D R C U ? !` (TS `statusCodes`).
pub const STATUS_CODES: [StatusCode; 10] = [
    StatusCode::Unmodified,
    StatusCode::Modified,
    StatusCode::TypeChanged,
    StatusCode::Added,
    StatusCode::Deleted,
    StatusCode::Renamed,
    StatusCode::Copied,
    StatusCode::Unmerged,
    StatusCode::Untracked,
    StatusCode::Ignored,
];

impl StatusCode {
    /// The porcelain letter.
    pub const fn as_char(self) -> char {
        match self {
            Self::Unmodified => '.',
            Self::Modified => 'M',
            Self::TypeChanged => 'T',
            Self::Added => 'A',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::Unmerged => 'U',
            Self::Untracked => '?',
            Self::Ignored => '!',
        }
    }

    /// The code for a porcelain letter, or `None` for any other character.
    pub fn from_char(c: char) -> Option<Self> {
        STATUS_CODES.into_iter().find(|s| s.as_char() == c)
    }
}

/// The seven unmerged `XY` combinations of `git status` (DD, AU, UD, UA, DU, AA, UU).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictKind {
    /// `DD`.
    BothDeleted,
    /// `AU`.
    AddedByUs,
    /// `UD`.
    DeletedByThem,
    /// `UA`.
    AddedByThem,
    /// `DU`.
    DeletedByUs,
    /// `AA`.
    BothAdded,
    /// `UU`.
    BothModified,
}

/// Every conflict kind, in the TS order (TS `conflictKinds`).
pub const CONFLICT_KINDS: [ConflictKind; 7] = [
    ConflictKind::BothDeleted,
    ConflictKind::AddedByUs,
    ConflictKind::DeletedByThem,
    ConflictKind::AddedByThem,
    ConflictKind::DeletedByUs,
    ConflictKind::BothAdded,
    ConflictKind::BothModified,
];

/// Submodule flags of a status entry (`S<c><m><u>` in porcelain v2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleStatus {
    /// The submodule's commit changed.
    pub commit_changed: bool,
    /// The submodule has tracked changes.
    pub tracked_changes: bool,
    /// The submodule has untracked files.
    pub untracked_changes: bool,
}

/// Octal file modes (`"000000"` when absent) at HEAD, in the index and in the worktree.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StatusModes {
    /// Mode at HEAD.
    pub head: String,
    /// Mode in the index.
    pub index: String,
    /// Mode in the worktree.
    pub worktree: String,
}

/// One changed path of the working tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEntry {
    /// The path.
    pub path: RepoRelativePath,
    /// The source path of a rename or copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<RepoRelativePath>,
    /// Index side of the `XY` pair.
    pub index: StatusCode,
    /// Worktree side of the `XY` pair.
    pub worktree: StatusCode,
    /// Submodule flags, for submodules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submodule: Option<SubmoduleStatus>,
    /// File modes.
    pub modes: StatusModes,
    /// Conflict kind, for unmerged paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<ConflictKind>,
    /// The path was not valid UTF-8 and was decoded lossily.
    pub path_lossy: bool,
}

/// An unfinished multi-step operation, derived from `.git` state files.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RepositoryOperationState {
    /// Nothing in progress.
    None,
    /// A merge (`MERGE_HEAD`).
    Merge {
        /// The commits being merged.
        heads: Vec<Oid>,
    },
    /// A rebase (`rebase-merge` or `rebase-apply`).
    Rebase {
        /// Interactive rebase.
        interactive: bool,
        /// The new base.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        onto: Option<Oid>,
        /// The branch being rebased.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_name: Option<RefName>,
        /// The step being applied (1-based).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u32>,
        /// The number of steps.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u32>,
    },
    /// A cherry-pick (`CHERRY_PICK_HEAD`).
    CherryPick {
        /// The commit being picked.
        head: Oid,
    },
    /// A revert (`REVERT_HEAD`).
    Revert {
        /// The commit being reverted.
        head: Oid,
    },
    /// A bisect session.
    Bisect,
}

/// Upstream of the current branch with its ahead/behind counts.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UpstreamStatus {
    /// The upstream ref (TS field `ref`).
    #[serde(rename = "ref")]
    pub ref_name: RefName,
    /// Commits only on the branch.
    pub ahead: u32,
    /// Commits only on the upstream.
    pub behind: u32,
}

/// How untracked files were listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UntrackedMode {
    /// Every untracked file (`-uall`).
    All,
    /// Untracked directories collapsed (`-unormal`).
    Normal,
    /// No untracked files (`-uno`).
    No,
}

/// HEAD, upstream, changed paths and in-progress operation of a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingTreeStatus {
    /// Where HEAD points.
    pub head: HeadState,
    /// Upstream of the current branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamStatus>,
    /// Changed paths.
    pub entries: Vec<StatusEntry>,
    /// Number of stash entries, when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stash_count: Option<u32>,
    /// In-progress operation.
    pub operation: RepositoryOperationState,
    /// How untracked files were listed.
    pub untracked_mode: UntrackedMode,
    /// The entry list was cut at a configured limit.
    pub truncated: bool,
}

/// Change letter of a diff file (`git diff --name-status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiffStatus {
    /// `A` added.
    #[serde(rename = "A")]
    Added,
    /// `M` modified.
    #[serde(rename = "M")]
    Modified,
    /// `D` deleted.
    #[serde(rename = "D")]
    Deleted,
    /// `R` renamed.
    #[serde(rename = "R")]
    Renamed,
    /// `C` copied.
    #[serde(rename = "C")]
    Copied,
    /// `T` type changed.
    #[serde(rename = "T")]
    TypeChanged,
    /// `U` unmerged.
    #[serde(rename = "U")]
    Unmerged,
    /// `X` unknown.
    #[serde(rename = "X")]
    Unknown,
}

impl DiffStatus {
    const ALL: [Self; 8] = [
        Self::Added,
        Self::Modified,
        Self::Deleted,
        Self::Renamed,
        Self::Copied,
        Self::TypeChanged,
        Self::Unmerged,
        Self::Unknown,
    ];

    /// The `--name-status` letter.
    pub const fn as_char(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::TypeChanged => 'T',
            Self::Unmerged => 'U',
            Self::Unknown => 'X',
        }
    }

    /// The status for a `--name-status` letter, or `None` for any other character.
    pub fn from_char(c: char) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_char() == c)
    }
}

/// One file in a diff listing, without hunks.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffSummary {
    /// The path (the new path of a rename or copy).
    pub path: RepoRelativePath,
    /// The source path of a rename or copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<RepoRelativePath>,
    /// Change letter.
    pub status: DiffStatus,
    /// Rename/copy similarity, 0-100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u8>,
    /// Added lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    /// Deleted lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
    /// Binary file.
    pub binary: bool,
    /// Old octal mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_old: Option<String>,
    /// New octal mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_new: Option<String>,
    /// A submodule (gitlink) change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submodule: Option<bool>,
}

/// The files of a diff.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Diff {
    /// The files.
    pub files: Vec<FileDiffSummary>,
    /// The listing was cut at a limit.
    pub truncated: bool,
}

/// `@@ -oldStart,oldLines +newStart,newLines @@ section`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkHeader {
    /// First line in the old file.
    pub old_start: u32,
    /// Line count in the old file.
    pub old_lines: u32,
    /// First line in the new file.
    pub new_start: u32,
    /// Line count in the new file.
    pub new_lines: u32,
    /// Text after the closing `@@` (usually the enclosing function).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

/// Kind of a hunk line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineKind {
    /// Unchanged line (space marker).
    Context,
    /// Added line (`+`).
    Add,
    /// Deleted line (`-`).
    Del,
}

/// One line of a hunk; `text` excludes the `+`/`-`/space marker and the line terminator.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    /// Line kind.
    pub kind: DiffLineKind,
    /// Line text.
    pub text: String,
    /// Line number in the old file (context and deleted lines).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_no: Option<u32>,
    /// Line number in the new file (context and added lines).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_no: Option<u32>,
    /// Followed by `\ No newline at end of file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_newline: Option<bool>,
}

impl DiffLine {
    /// A line without numbers or the no-newline marker.
    pub fn new(kind: DiffLineKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            old_no: None,
            new_no: None,
            no_newline: None,
        }
    }
}

/// A hunk: header and lines.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hunk {
    /// The `@@` header.
    pub header: HunkHeader,
    /// The lines.
    pub lines: Vec<DiffLine>,
}

/// Line-ending style of a file diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileEol {
    /// LF only.
    Lf,
    /// CRLF only.
    Crlf,
    /// Both.
    Mixed,
}

/// Whether the old and new file end without a newline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NoNewlineAtEof {
    /// The old file has no final newline.
    pub old: bool,
    /// The new file has no final newline.
    pub new: bool,
}

/// A file diff with its hunks (TS `FileDiff extends FileDiffSummary`; the summary fields are
/// flattened into the same JSON object).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    /// The listing fields.
    #[serde(flatten)]
    pub summary: FileDiffSummary,
    /// The hunks.
    pub hunks: Vec<Hunk>,
    /// Line-ending style.
    pub eol: FileEol,
    /// The diff was cut at `max_bytes`.
    pub truncated: bool,
    /// Missing final newlines.
    pub no_newline_at_eof: NoNewlineAtEof,
}

/// Whitespace handling of a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IgnoreWhitespace {
    /// Compare whitespace.
    None,
    /// `--ignore-space-at-eol`.
    Eol,
    /// `--ignore-space-change`.
    Change,
    /// `--ignore-all-space`.
    All,
}

/// Diff algorithm (`--diff-algorithm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffAlgorithm {
    /// Myers.
    Myers,
    /// Myers, minimal.
    Minimal,
    /// Patience.
    Patience,
    /// Histogram.
    Histogram,
}

/// Options that change what `git diff` reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffOptions {
    /// Whitespace handling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_whitespace: Option<IgnoreWhitespace>,
    /// Context lines (`-U`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u32>,
    /// Detect renames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renames: Option<bool>,
    /// Detect copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copies: Option<bool>,
    /// `diff.renameLimit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rename_limit: Option<u32>,
    /// Diff algorithm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<DiffAlgorithm>,
    /// Truncate a file diff beyond this many bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// A stash entry (`stash@{index}`) with the commits git builds for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashRef {
    /// Position in the stash list (`stash@{index}`).
    pub index: u32,
    /// The stash commit.
    pub oid: Oid,
    /// The commit the stash was made on (first parent).
    pub base_oid: Oid,
    /// The index commit (second parent).
    pub index_oid: Oid,
    /// The untracked-files commit (third parent), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked_oid: Option<Oid>,
    /// The stash message.
    pub message: String,
    /// Unix seconds.
    pub time: i64,
}

/// The optional reason attached to a locked or prunable worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorktreeFlag {
    /// The reason, if one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// An entry of `git worktree list`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    /// Worktree root.
    pub path: RepoPath,
    /// Checked-out commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Oid>,
    /// Checked-out branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<RefName>,
    /// The bare main repository entry.
    pub is_bare: bool,
    /// HEAD is detached.
    pub is_detached: bool,
    /// Locked, with an optional reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<WorktreeFlag>,
    /// Prunable, with an optional reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prunable: Option<WorktreeFlag>,
    /// The main worktree.
    pub is_main: bool,
}

/// State of a submodule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleState {
    /// Checked out at the recorded commit.
    Initialized,
    /// Not initialised.
    Uninitialized,
    /// Checked out at another commit.
    Modified,
    /// Unmerged.
    Conflict,
    /// Configured but the directory is missing.
    Missing,
}

/// A submodule.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Submodule {
    /// Name in `.gitmodules`.
    pub name: String,
    /// Path in the worktree.
    pub path: RepoRelativePath,
    /// Configured URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Checked-out commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Oid>,
    /// State.
    pub state: SubmoduleState,
}

/// Scope of a config entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfigScope {
    /// System config.
    System,
    /// Global (user) config.
    Global,
    /// Repository config.
    Local,
    /// Worktree config.
    Worktree,
    /// `-c` on the command line.
    Command,
}

/// One `git config --list --show-origin --show-scope` entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConfigEntry {
    /// The key, e.g. `user.name`.
    pub key: String,
    /// The value.
    pub value: String,
    /// The scope.
    pub scope: ConfigScope,
    /// Where it was read from, e.g. `file:/home/u/.gitconfig`.
    pub origin: String,
}

/// Cheap facts about a blob.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobInfo {
    /// Binary content.
    pub is_binary: bool,
    /// Sniffed MIME type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// Size in bytes.
    pub size: u64,
}

/// Blob content, possibly cut at a size limit (`truncated`; `size` is the full size).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Blob {
    /// Blob id.
    pub oid: Oid,
    /// Full size in bytes.
    pub size: u64,
    /// The (possibly truncated) content.
    pub bytes: Vec<u8>,
    /// `bytes` is shorter than `size`.
    pub truncated: bool,
    /// Facts about the blob.
    pub info: BlobInfo,
}

/// Type of a tree entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TreeEntryType {
    /// A file or symlink.
    Blob,
    /// A directory.
    Tree,
    /// A submodule (gitlink).
    Commit,
}

/// A tree entry as in `git ls-tree`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TreeEntry {
    /// Path.
    pub path: RepoRelativePath,
    /// Octal mode string, e.g. `100644`, `100755`, `120000`, `040000`, `160000`.
    pub mode: String,
    /// Entry type (TS field `type`).
    #[serde(rename = "type")]
    pub entry_type: TreeEntryType,
    /// Object id.
    pub oid: Oid,
    /// Blob size in bytes (`ls-tree -l`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// How a commit touched a file in its history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileHistoryStatus {
    /// `A` added.
    #[serde(rename = "A")]
    Added,
    /// `M` modified.
    #[serde(rename = "M")]
    Modified,
    /// `D` deleted.
    #[serde(rename = "D")]
    Deleted,
    /// `R` renamed.
    #[serde(rename = "R")]
    Renamed,
    /// `C` copied.
    #[serde(rename = "C")]
    Copied,
    /// `T` type changed.
    #[serde(rename = "T")]
    TypeChanged,
}

/// A commit that touched a file, with the file's name at that commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryEntry {
    /// The commit.
    pub commit: CommitSummary,
    /// The file's path at that commit.
    pub path: RepoRelativePath,
    /// The path before a rename or copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_path: Option<RepoRelativePath>,
    /// How the commit touched the file.
    pub status: FileHistoryStatus,
}

/// What a monotonically increasing change counter tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeArea {
    /// Refs.
    Refs,
    /// HEAD.
    Head,
    /// The index.
    Index,
    /// Worktree files.
    Worktree,
    /// The stash.
    Stash,
    /// Configuration.
    Config,
    /// In-progress operation state.
    OpState,
    /// The object database.
    Objects,
}

/// Every change area, in the TS order (TS `changeAreas`).
pub const CHANGE_AREAS: [ChangeArea; 8] = [
    ChangeArea::Refs,
    ChangeArea::Head,
    ChangeArea::Index,
    ChangeArea::Worktree,
    ChangeArea::Stash,
    ChangeArea::Config,
    ChangeArea::OpState,
    ChangeArea::Objects,
];

impl ChangeArea {
    /// The area's name, identical to the TypeScript string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refs => "refs",
            Self::Head => "head",
            Self::Index => "index",
            Self::Worktree => "worktree",
            Self::Stash => "stash",
            Self::Config => "config",
            Self::OpState => "opState",
            Self::Objects => "objects",
        }
    }
}

/// One counter per [`ChangeArea`]; compared to detect stale caches. `Default` is all zeros.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Generations {
    /// [`ChangeArea::Refs`].
    pub refs: u64,
    /// [`ChangeArea::Head`].
    pub head: u64,
    /// [`ChangeArea::Index`].
    pub index: u64,
    /// [`ChangeArea::Worktree`].
    pub worktree: u64,
    /// [`ChangeArea::Stash`].
    pub stash: u64,
    /// [`ChangeArea::Config`].
    pub config: u64,
    /// [`ChangeArea::OpState`].
    pub op_state: u64,
    /// [`ChangeArea::Objects`].
    pub objects: u64,
}

impl Generations {
    /// All counters at zero (TS `zeroGenerations`).
    pub const fn zero() -> Self {
        Self {
            refs: 0,
            head: 0,
            index: 0,
            worktree: 0,
            stash: 0,
            config: 0,
            op_state: 0,
            objects: 0,
        }
    }

    /// The counter of `area`.
    pub const fn get(&self, area: ChangeArea) -> u64 {
        match area {
            ChangeArea::Refs => self.refs,
            ChangeArea::Head => self.head,
            ChangeArea::Index => self.index,
            ChangeArea::Worktree => self.worktree,
            ChangeArea::Stash => self.stash,
            ChangeArea::Config => self.config,
            ChangeArea::OpState => self.op_state,
            ChangeArea::Objects => self.objects,
        }
    }

    /// The counter of `area`, mutably.
    pub fn get_mut(&mut self, area: ChangeArea) -> &mut u64 {
        match area {
            ChangeArea::Refs => &mut self.refs,
            ChangeArea::Head => &mut self.head,
            ChangeArea::Index => &mut self.index,
            ChangeArea::Worktree => &mut self.worktree,
            ChangeArea::Stash => &mut self.stash,
            ChangeArea::Config => &mut self.config,
            ChangeArea::OpState => &mut self.op_state,
            ChangeArea::Objects => &mut self.objects,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;

    fn oid(c: char) -> Oid {
        Oid::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn zero_generations_has_every_area_at_0_and_returns_fresh_objects() {
        let g = Generations::zero();
        let value = serde_json::to_value(g).unwrap();
        let keys: BTreeSet<_> = value.as_object().unwrap().keys().cloned().collect();
        let areas: BTreeSet<_> = CHANGE_AREAS.iter().map(|a| a.as_str().to_owned()).collect();
        assert_eq!(keys, areas);
        assert!(CHANGE_AREAS.iter().all(|a| g.get(*a) == 0));
        // A fresh value: changing one copy leaves the other untouched.
        let mut other = Generations::zero();
        *other.get_mut(ChangeArea::Refs) += 1;
        assert_eq!(g, Generations::default());
        assert_ne!(other, g);
    }

    #[test]
    fn change_areas_matches_the_specified_set() {
        let names: Vec<_> = CHANGE_AREAS.iter().map(|a| a.as_str()).collect();
        assert_eq!(
            names,
            [
                "refs", "head", "index", "worktree", "stash", "config", "opState", "objects"
            ]
        );
        for area in CHANGE_AREAS {
            assert_eq!(serde_json::to_value(area).unwrap(), json!(area.as_str()));
        }
    }

    #[test]
    fn status_codes_and_conflict_kinds_are_unique() {
        let codes: BTreeSet<_> = STATUS_CODES.iter().collect();
        assert_eq!(codes.len(), STATUS_CODES.len());
        assert_eq!(CONFLICT_KINDS.len(), 7);
        let kinds: BTreeSet<_> = CONFLICT_KINDS.iter().collect();
        assert_eq!(kinds.len(), 7);
        let letters: String = STATUS_CODES.iter().map(|c| c.as_char()).collect();
        assert_eq!(letters, ".MTADRCU?!");
        for code in STATUS_CODES {
            assert_eq!(StatusCode::from_char(code.as_char()), Some(code));
            assert_eq!(
                serde_json::to_value(code).unwrap(),
                json!(code.as_char().to_string())
            );
        }
        assert_eq!(StatusCode::from_char('x'), None);
        assert_eq!(
            serde_json::to_value(ConflictKind::DeletedByThem).unwrap(),
            json!("deletedByThem")
        );
    }

    #[test]
    fn diff_status_letters_round_trip() {
        for s in DiffStatus::ALL {
            assert_eq!(DiffStatus::from_char(s.as_char()), Some(s));
            assert_eq!(
                serde_json::to_value(s).unwrap(),
                json!(s.as_char().to_string())
            );
        }
        assert_eq!(DiffStatus::from_char('Z'), None);
    }

    #[test]
    fn operation_state_serialises_as_a_tagged_union() {
        assert_eq!(
            serde_json::to_value(RepositoryOperationState::None).unwrap(),
            json!({ "kind": "none" })
        );
        let rebase = RepositoryOperationState::Rebase {
            interactive: true,
            onto: Some(oid('a')),
            head_name: Some(RefName::parse("refs/heads/topic").unwrap()),
            current: Some(2),
            total: None,
        };
        let value = serde_json::to_value(&rebase).unwrap();
        assert_eq!(
            value,
            json!({
                "kind": "rebase",
                "interactive": true,
                "onto": "a".repeat(40),
                "headName": "refs/heads/topic",
                "current": 2
            })
        );
        let back: RepositoryOperationState = serde_json::from_value(value).unwrap();
        assert_eq!(back, rebase);
        assert_eq!(
            serde_json::to_value(RepositoryOperationState::CherryPick { head: oid('b') }).unwrap(),
            json!({ "kind": "cherryPick", "head": "b".repeat(40) })
        );
    }

    #[test]
    fn records_serialise_to_the_ts_shape() {
        let status = WorkingTreeStatus {
            head: HeadState {
                kind: HeadKind::Branch,
                ref_name: Some(RefName::parse("refs/heads/main").unwrap()),
                oid: None,
            },
            upstream: Some(UpstreamStatus {
                ref_name: RefName::parse("refs/remotes/origin/main").unwrap(),
                ahead: 1,
                behind: 0,
            }),
            entries: vec![StatusEntry {
                path: RepoRelativePath::parse("a.txt").unwrap(),
                orig_path: None,
                index: StatusCode::Modified,
                worktree: StatusCode::Unmodified,
                submodule: None,
                modes: StatusModes {
                    head: "100644".into(),
                    index: "100644".into(),
                    worktree: "100644".into(),
                },
                conflict: None,
                path_lossy: false,
            }],
            stash_count: None,
            operation: RepositoryOperationState::None,
            untracked_mode: UntrackedMode::All,
            truncated: false,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({
                "head": { "kind": "branch", "ref": "refs/heads/main" },
                "upstream": { "ref": "refs/remotes/origin/main", "ahead": 1, "behind": 0 },
                "entries": [{
                    "path": "a.txt",
                    "index": "M",
                    "worktree": ".",
                    "modes": { "head": "100644", "index": "100644", "worktree": "100644" },
                    "pathLossy": false
                }],
                "operation": { "kind": "none" },
                "untrackedMode": "all",
                "truncated": false
            })
        );
    }

    #[test]
    fn file_diff_flattens_the_summary_fields() {
        let fd = FileDiff {
            summary: FileDiffSummary {
                path: RepoRelativePath::parse("b.txt").unwrap(),
                orig_path: Some(RepoRelativePath::parse("a.txt").unwrap()),
                status: DiffStatus::Renamed,
                similarity: Some(90),
                additions: Some(1),
                deletions: Some(1),
                binary: false,
                mode_old: None,
                mode_new: None,
                submodule: None,
            },
            hunks: vec![Hunk {
                header: HunkHeader {
                    old_start: 1,
                    old_lines: 1,
                    new_start: 1,
                    new_lines: 1,
                    section: None,
                },
                lines: vec![
                    DiffLine {
                        old_no: Some(1),
                        ..DiffLine::new(DiffLineKind::Del, "x")
                    },
                    DiffLine {
                        new_no: Some(1),
                        no_newline: Some(true),
                        ..DiffLine::new(DiffLineKind::Add, "y")
                    },
                ],
            }],
            eol: FileEol::Lf,
            truncated: false,
            no_newline_at_eof: NoNewlineAtEof {
                old: false,
                new: true,
            },
        };
        let value = serde_json::to_value(&fd).unwrap();
        assert_eq!(
            value,
            json!({
                "path": "b.txt",
                "origPath": "a.txt",
                "status": "R",
                "similarity": 90,
                "additions": 1,
                "deletions": 1,
                "binary": false,
                "hunks": [{
                    "header": { "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1 },
                    "lines": [
                        { "kind": "del", "text": "x", "oldNo": 1 },
                        { "kind": "add", "text": "y", "newNo": 1, "noNewline": true }
                    ]
                }],
                "eol": "lf",
                "truncated": false,
                "noNewlineAtEof": { "old": false, "new": true }
            })
        );
        let back: FileDiff = serde_json::from_value(value).unwrap();
        assert_eq!(back, fd);
    }

    #[test]
    fn repository_info_keeps_a_null_worktree() {
        let info = RepositoryInfo {
            id: RepoId::parse("r1").unwrap(),
            worktree: None,
            git_dir: RepoPath::parse("/r.git").unwrap(),
            common_dir: RepoPath::parse("/r.git").unwrap(),
            is_bare: true,
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            json!({
                "id": "r1",
                "worktree": null,
                "gitDir": "/r.git",
                "commonDir": "/r.git",
                "isBare": true,
                "isShallow": false,
                "objectFormat": "sha1"
            })
        );
    }

    #[test]
    fn renamed_keyword_fields_use_the_ts_names() {
        let entry = TreeEntry {
            path: RepoRelativePath::parse("src").unwrap(),
            mode: "040000".into(),
            entry_type: TreeEntryType::Tree,
            oid: oid('c'),
            size: None,
        };
        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            json!({ "path": "src", "mode": "040000", "type": "tree", "oid": "c".repeat(40) })
        );
        let sig = Signature {
            name: "A".into(),
            email: "a@b".into(),
            time: 1,
            offset_minutes: -60,
        };
        assert_eq!(sig.identity(), Identity::new("A", "a@b"));
        assert_eq!(
            serde_json::to_value(&sig).unwrap(),
            json!({ "name": "A", "email": "a@b", "time": 1, "offsetMinutes": -60 })
        );
        let wt = Worktree {
            path: RepoPath::parse("/w").unwrap(),
            head: None,
            branch: None,
            is_bare: false,
            is_detached: true,
            locked: Some(WorktreeFlag::default()),
            prunable: None,
            is_main: false,
        };
        assert_eq!(
            serde_json::to_value(&wt).unwrap(),
            json!({ "path": "/w", "isBare": false, "isDetached": true, "locked": {}, "isMain": false })
        );
        assert_eq!(
            serde_json::to_value(SignatureState::MissingKey).unwrap(),
            json!("missingKey")
        );
        assert_eq!(
            serde_json::to_value(FileHistoryStatus::TypeChanged).unwrap(),
            json!("T")
        );
    }
}

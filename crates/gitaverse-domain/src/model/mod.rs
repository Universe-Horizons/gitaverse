//! Domain model (TS module M-02): branded value types with smart constructors and the plain
//! records shared by every layer. Port of `packages/domain/src/model`.
//!
//! Notes carried over from the TypeScript barrel:
//!
//! 1. Names the plan sketch left undefined are defined here: `RepoId`, `StatusCode`,
//!    `ConflictKind`, `SubmoduleStatus`, `StatusModes`, `HunkHeader`, `TagAnnotation`,
//!    `AheadBehind`, `DiffStatus`, `ObjectFormat`.
//! 2. `Oid::parse` normalises upper case hex to lower case. `RefName::parse_with(s,
//!    { allow_pattern })` mirrors `git check-ref-format [--refspec-pattern]` (no
//!    `--allow-onelevel`) with one extra rule: a leading `-` is rejected (argv safety), which git
//!    itself would accept.
//! 3. `RepoRelativePath::parse_with(s, { windows, nfc })`: a backslash is a separator only with
//!    `windows: true` (on POSIX it is a legal file name character). Empty or `.`-only paths are
//!    rejected; there is no relative path for the worktree root.
//! 4. `parse_trailers` treats a final paragraph as a trailer block only when every line is a
//!    trailer or a continuation (stricter than git's mixed-block heuristic).

mod errors;
mod identity;
mod newtype;
mod oid;
mod paths;
mod records;
mod ref_name;
mod revspec;
mod trailers;

pub use identity::Identity;
pub use oid::{ObjectFormat, Oid};
pub use paths::{ParseRepoRelativePathOptions, RepoId, RepoPath, RepoRelativePath};
pub use records::{
    AheadBehind, Blob, BlobInfo, CHANGE_AREAS, CONFLICT_KINDS, ChangeArea, Commit, CommitSummary,
    ConfigEntry, ConfigScope, ConflictKind, Diff, DiffAlgorithm, DiffLine, DiffLineKind,
    DiffOptions, DiffStatus, FileDiff, FileDiffSummary, FileEol, FileHistoryEntry,
    FileHistoryStatus, Generations, HeadKind, HeadState, Hunk, HunkHeader, IgnoreWhitespace,
    NoNewlineAtEof, Ref, RefObjectType, RefTrack, RepositoryInfo, RepositoryOperationState,
    STATUS_CODES, Signature, SignatureState, SignatureStatus, StashRef, StatusCode, StatusEntry,
    StatusModes, Submodule, SubmoduleState, SubmoduleStatus, TagAnnotation, TreeEntry,
    TreeEntryType, UntrackedMode, UpstreamStatus, WorkingTreeStatus, Worktree, WorktreeFlag,
};
pub use ref_name::{ParseRefNameOptions, RefKind, RefName};
pub use revspec::Revspec;
pub use trailers::{ParsedTrailers, Trailer, format_trailers, parse_trailers};

#[cfg(test)]
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "git's `.lock` rule is case-sensitive"
)]
mod props;

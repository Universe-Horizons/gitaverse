//! Gitaverse domain model (layer L1): validated value types and plain records shared by every
//! layer, plus the text codecs.
//!
//! Port of `packages/domain/src/model` and `packages/domain/src/text` (`@gitaverse/domain`), see
//! `docs/management/rust-port-plan.md`. The patch algebra and conflicts live in
//! `gitaverse-patch`, the commit graph in `gitaverse-graph`. Rules:
//! `docs/documentation/rust-coding-standards.md`. Deviations from TypeScript are listed in this
//! crate's `PARITY.md`.
//!
//! # Model (`model/`, TS module M-02)
//!
//! Branded strings are newtypes with a private field, built only by a validating `parse`
//! (also reachable through [`FromStr`](std::str::FromStr), `TryFrom<String>` and serde
//! deserialisation). They serialise as plain strings.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `parseOid`, `oidFormat`, `oidToBytes`, `oidFromBytes`, `nullOid`, `isNullOid` | [`Oid::parse`], [`Oid::format`], [`Oid::to_bytes`], [`Oid::from_bytes`], [`Oid::null`], [`Oid::is_null`] |
//! | `parseRefName(s, { allowPattern })`, `refKind`, `shortRef` | [`RefName::parse`], [`RefName::parse_with`], [`RefName::kind`], [`RefName::short`] |
//! | `parseRepoPath`, `joinRepoPath` | [`RepoPath::parse`], [`RepoPath::join`] |
//! | `parseRepoRelativePath(s, { windows, nfc })` | [`RepoRelativePath::parse`], [`RepoRelativePath::parse_with`] |
//! | `parseRepoId`, `parseRevspec` | [`RepoId::parse`], [`Revspec::parse`] |
//! | `parseIdentity`, `formatIdentity` | [`Identity::parse`], [`Identity`]'s `Display` |
//! | `parseTrailers`, `formatTrailers` | [`parse_trailers`], [`format_trailers`] |
//! | `statusCodes`, `conflictKinds`, `changeAreas`, `zeroGenerations` | [`STATUS_CODES`], [`CONFLICT_KINDS`], [`CHANGE_AREAS`], [`Generations::zero`] |
//! | `unsafeOid` and the other `unsafe*` helpers | none: tests use `parse(..).unwrap()` |
//!
//! Every smart constructor returns `Err` with [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode)
//! and echoes the (truncated, redacted) input in the `input` detail.
//!
//! # Text (`text/`, TS module M-07)
//!
//! [`detect_encoding`], [`decode_text`], [`encode_text`], [`sniff_binary`], [`detect_eol`],
//! [`normalize_eol`], [`sniff_mime`], [`word_diff`] and [`intraline_diff`]. All are pure and
//! total (they never fail).
//!
//! Lengths that change results (the word-diff line-anchoring threshold and the intraline
//! similarity) are counted in UTF-16 code units, exactly as JavaScript's `String.length`, so the
//! Rust and TypeScript outputs agree.

mod js;
mod model;
mod text;

pub use model::{
    AheadBehind, Blob, BlobInfo, CHANGE_AREAS, CONFLICT_KINDS, ChangeArea, Commit, CommitSummary,
    ConfigEntry, ConfigScope, ConflictKind, Diff, DiffAlgorithm, DiffLine, DiffLineKind,
    DiffOptions, DiffStatus, FileDiff, FileDiffSummary, FileEol, FileHistoryEntry,
    FileHistoryStatus, Generations, HeadKind, HeadState, Hunk, HunkHeader, Identity,
    IgnoreWhitespace, NoNewlineAtEof, ObjectFormat, Oid, ParseRefNameOptions,
    ParseRepoRelativePathOptions, ParsedTrailers, Ref, RefKind, RefName, RefObjectType, RefTrack,
    RepoId, RepoPath, RepoRelativePath, RepositoryInfo, RepositoryOperationState, Revspec,
    STATUS_CODES, Signature, SignatureState, SignatureStatus, StashRef, StatusCode, StatusEntry,
    StatusModes, Submodule, SubmoduleState, SubmoduleStatus, TagAnnotation, Trailer, TreeEntry,
    TreeEntryType, UntrackedMode, UpstreamStatus, WorkingTreeStatus, Worktree, WorktreeFlag,
    format_trailers, parse_trailers,
};
pub use text::{
    DecodedText, EncodingDetection, EolStyle, IntralinePair, LineEnding, TextEncodingName,
    Tokenizer, WordDiffOptions, WordDiffSegment, WordDiffSegmentKind, decode_text, detect_encoding,
    detect_eol, encode_text, intraline_diff, normalize_eol, sniff_binary, sniff_mime, word_diff,
};

//! Blame port (implementation-plan.md M-49, F-121): per-line attribution of a file at a
//! revision.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/git-cli-engine/src/blame/types.ts`. The structural copy `BlameApiPort` of
//! `packages/api-productivity/src/methods.ts` is this trait.

use gitaverse_domain::{Oid, RepoRelativePath, RepositoryInfo, Revspec, Signature};
use gitaverse_kernel::{CallOptions, ResultStream};
use serde::{Deserialize, Serialize};

/// Options of [`BlamePort::blame`]. Every flag defaults to off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameOptions {
    /// Ignore whitespace-only changes when attributing lines (`-w`).
    #[serde(default)]
    pub ignore_whitespace: bool,
    /// Detect lines moved within a file (`-M`).
    #[serde(default)]
    pub moves: bool,
    /// Detect lines moved or copied from other files (`-C`).
    #[serde(default)]
    pub copies: bool,
}

/// The parent version of the file a blamed commit changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlamePrevious {
    /// The parent commit.
    pub oid: Oid,
    /// The file's name in that commit.
    pub path: RepoRelativePath,
}

/// The commit a run of consecutive lines is attributed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameHunk {
    /// The commit that last changed these lines (the root commit for `boundary` hunks).
    pub oid: Oid,
    /// 1-based line number of the first line in the blamed revision's file.
    pub final_start: u32,
    /// Number of lines of the hunk (at least 1; always `lines.len()`).
    pub line_count: u32,
    /// 1-based line number of the first line in the file as it was at `oid`.
    pub orig_start: u32,
    /// The file's name at `oid` (differs from the requested path after a rename).
    pub path: RepoRelativePath,
    /// Author of `oid`.
    pub author: Signature,
    /// Committer of `oid`.
    pub committer: Signature,
    /// Subject line of the commit.
    pub summary: String,
    /// The parent version of the file this commit changed (absent for root/boundary commits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<BlamePrevious>,
    /// The blame stopped here because history ended (root commit or shallow boundary).
    pub boundary: bool,
    /// The content of each line, decoded as UTF-8 (lossy), without the LF that ends it. A CR
    /// of a CRLF line ending is kept.
    pub lines: Vec<String>,
}

/// Per-line attribution (`git blame`) of a file at a revision.
pub trait BlamePort: Send + Sync {
    /// Streams the hunks of `path` at `rev` in file order, covering every line exactly once.
    /// An empty file yields no hunk. A path that does not exist at `rev` fails with git's
    /// classified error (in the stream's completion); renames are followed, so `hunk.path` may
    /// differ from `path`.
    fn blame(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        blame: &BlameOptions,
        opts: &CallOptions,
    ) -> ResultStream<BlameHunk>;
}

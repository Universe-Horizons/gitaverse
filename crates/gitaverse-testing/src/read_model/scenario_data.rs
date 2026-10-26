//! Plain data describing a repository, served by `InMemoryReadModel` (port of
//! `read-model/scenario-data.ts`).

use std::collections::BTreeMap;

use gitaverse_domain::{
    Commit, ConfigEntry, Ref, RepoRelativePath, RepositoryInfo, StashRef, WorkingTreeStatus,
    Worktree,
};

/// Everything the in-memory read model knows about a repository. Fields are public so tests
/// can build or change a scenario (`InMemoryReadModel::mutate`).
///
/// File content is keyed by revision and path:
///
/// - `blobs["<commitOid>:<path>"]` is `<path>` in commit `<commitOid>` (every file of a commit
///   must be listed; a missing key means the file does not exist in that commit);
/// - `index[path]` is the staged content (HEAD's files when `None`);
/// - `worktree_files[path]` is the working tree content (the index when `None`).
///
/// `modes` (same keys as `blobs`; `:<path>` for the index and `worktree:<path>` for the
/// worktree, or the bare path for both) overrides the default file mode `100644` (e.g.
/// `100755`, `120000`, `160000`). Paths are repository-relative with forward slashes; a key
/// that is not one is a broken scenario (the model panics when it reports it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioData {
    /// The repository.
    pub repo: RepositoryInfo,
    /// Every commit, any order (ties in walks follow this order).
    pub commits: Vec<Commit>,
    /// Every ref.
    pub refs: Vec<Ref>,
    /// Stash entries.
    pub stashes: Vec<StashRef>,
    /// The status (HEAD, entries, operation).
    pub status: WorkingTreeStatus,
    /// File contents per commit, keyed by [`blob_key`].
    pub blobs: BTreeMap<String, Vec<u8>>,
    /// Config entries.
    pub config: Vec<ConfigEntry>,
    /// Worktrees, the main one first.
    pub worktrees: Vec<Worktree>,
    /// Staged content.
    pub index: Option<BTreeMap<String, Vec<u8>>>,
    /// Working tree content.
    pub worktree_files: Option<BTreeMap<String, Vec<u8>>>,
    /// Non-default file modes.
    pub modes: BTreeMap<String, String>,
}

/// Key of `path` in commit `oid` in [`ScenarioData::blobs`].
pub fn blob_key(oid: &str, path: &str) -> String {
    format!("{oid}:{path}")
}

/// A path taken from scenario keys, reported back unchanged as git reports what is in its
/// trees. Panics for a key that is not a repository-relative path (a broken scenario).
pub(crate) fn scenario_path(path: &str) -> RepoRelativePath {
    RepoRelativePath::parse(path)
        .unwrap_or_else(|e| panic!("scenario path {path:?} is not repository-relative: {e}"))
}

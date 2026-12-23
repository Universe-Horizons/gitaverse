//! Git read ports (architecture.md §5). Port of `packages/ports/src/git/read-ports.ts`.
//!
//! Every method except [`RepositoryDiscoveryPort::init`] and [`ConfigPort::set`]/
//! [`ConfigPort::unset`] leaves the repository unchanged (engines run read-only, e.g.
//! `GIT_OPTIONAL_LOCKS=0`); every method takes `opts: &CallOptions` last and returns a
//! [`BoxFuture`] of a [`Result`] or a [`ResultStream`].
//!
//! Common failures, not repeated per method: `NotARepository` when the repository vanished,
//! `GitFailed` for unclassified git errors, `ParseError` for unexpected output, `Cancelled` /
//! `Timeout` from `opts`.

use std::collections::VecDeque;
use std::path::Path;

use gitaverse_domain::{
    Blob, BlobInfo, Commit, CommitSummary, ConfigEntry, Diff, DiffOptions, FileDiff,
    FileHistoryEntry, HeadState, ObjectFormat, Oid, Ref, RefName, RepoRelativePath, RepositoryInfo,
    RepositoryOperationState, Revspec, StashRef, TreeEntry, TreeEntryType, WorkingTreeStatus,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, ResultStream,
};
use serde::{Deserialize, Serialize};

use super::queries::{CommitQuery, DiffSpec, FileHistoryOptions, StatusOptions};

/// Options of [`RepositoryDiscoveryPort::init`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitOptions {
    /// Create a bare repository.
    #[serde(default)]
    pub bare: bool,
    /// Name of the unborn branch (`--initial-branch`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_branch: Option<String>,
    /// Hash algorithm (`--object-format`); git's default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_format: Option<ObjectFormat>,
}

/// Finds and creates repositories and reads HEAD and in-progress operations.
pub trait RepositoryDiscoveryPort: Send + Sync {
    /// Finds the repository containing `path` (`git rev-parse --show-toplevel --git-dir ...`).
    ///
    /// # Errors
    ///
    /// `NotARepository` when `path` is not inside one, `NotFound` when `path` does not exist.
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>>;

    /// The current HEAD.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn head<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>>;

    /// Merge, rebase, cherry-pick, revert or bisect in progress, from `.git` state files.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn operation_state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>>;

    /// Creates a repository (`git init`), or reinitialises an existing one.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad branch name, `Io` when `path` is not writable.
    fn init<'a>(
        &'a self,
        path: &'a Path,
        init: &'a InitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>>;
}

/// Ref kinds of [`CommitLogPort::containing_refs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainingRefKind {
    /// Local branches (`git branch --contains`).
    Branch,
    /// Remote-tracking branches (`git branch -r --contains`).
    Remote,
    /// Tags (`git tag --contains`).
    Tag,
}

/// Commit details (the lazy tier next to the columnar graph), search and ancestry.
pub trait CommitLogPort: Send + Sync {
    /// One commit.
    ///
    /// # Errors
    ///
    /// `NotFound` when `oid` is not a commit in the repository.
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>>;

    /// Commits in the order of `oids`.
    ///
    /// # Errors
    ///
    /// `NotFound` naming the first missing one.
    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>>;

    /// Streams matching commits, newest first. The completion carries the common failures.
    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary>;

    /// Resolves `rev` to a commit id.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` when `rev` does not resolve to a commit.
    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;

    /// The best common ancestor, `None` when the histories are unrelated.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for a side that does not resolve.
    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>>;

    /// True when `a` is an ancestor of (or equal to) `b`.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for a side that does not resolve.
    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>>;

    /// Refs of `kind` whose history contains `oid` (`git branch --contains`, `tag --contains`).
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>>;

    /// How many commits `oid` reaches that no branch, remote-tracking branch or tag reaches:
    /// the commits that are lost with a detached HEAD. `without` names a local branch that is
    /// about to be deleted, so it does not count as holding them. Rust addition (F-066).
    ///
    /// # Errors
    ///
    /// `UnknownRevision` when `oid` is not a commit, and `Unsupported` from adapters that
    /// cannot count them (the default): a caller that is about to delete then fails closed.
    fn count_unreferenced<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        without: Option<&'a RefName>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u32>> {
        let _ = (repo, oid, without, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.log.countUnreferenced",
                "This engine cannot count unreferenced commits.",
            ),
        ))))
    }
}

/// Expensive ref fields loaded on demand by [`RefsPort::enrich`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefEnrichField {
    /// The annotated tag's message and tagger.
    Annotation,
    /// Ahead/behind counts against HEAD.
    AheadBehindHead,
}

/// Options of [`RefsPort::list`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefListOptions {
    /// `for-each-ref` patterns (e.g. `refs/heads/`); all refs when empty. Engines return
    /// `InvalidArgument` for a pattern starting with `-` or containing control characters.
    #[serde(default)]
    pub patterns: Vec<String>,
}

/// Branches, remote branches, tags and stashes. `list` is the cheap pass; `enrich` fills the
/// expensive fields for selected refs. Internal refs (`refs/gitaverse/*`) are never returned.
pub trait RefsPort: Send + Sync {
    /// Refs matching `list`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad pattern, plus the common failures.
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>>;

    /// The given refs with `fields` filled (refs that no longer exist are omitted), in input
    /// order.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>>;

    /// Stash entries, `stash@{0}` first.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>>;
}

/// Working tree status (`git status --porcelain=v2`) plus the in-progress operation.
pub trait StatusPort: Send + Sync {
    /// The status under `status`.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository.
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>>;

    /// The ignored files and directories of the worktree, relative to it, a directory with a
    /// trailing `/` and not walked into (`git status --ignored=matching
    /// --untracked-files=normal`). Rust addition (F-066): removing a worktree deletes them.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository, and from adapters that cannot list them (the
    /// default).
    fn ignored_entries<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (repo, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.status.ignoredEntries",
                "This engine cannot list ignored files.",
            ),
        ))))
    }

    /// The directories an ignore pattern matches in the worktree, relative to it with a
    /// trailing `/`, each the topmost such directory (`git status --ignored=matching
    /// --untracked-files=normal`): every file that appears below one later is ignored too, so
    /// the worktree watch skips them. Ignored files, and untracked directories that only hold
    /// ignored files, are not listed.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository, and from adapters that cannot list them (the
    /// default): the caller then treats nothing as ignored.
    fn ignored_directories<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (repo, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.status.ignoredDirectories",
                "This engine cannot list ignored directories.",
            ),
        ))))
    }

    /// The members of `paths` (worktree-relative) that the repository's ignore rules match,
    /// whether or not they are tracked (`git check-ignore --no-index`), in input order. Rust
    /// addition: "Analyse with Claude" never sends an ignored file.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository and from adapters that cannot check (the default):
    /// a caller that must not send ignored files then fails closed.
    fn ignored_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [String],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (repo, paths, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.status.ignoredPaths",
                "This engine cannot check ignore rules.",
            ),
        ))))
    }

    /// The tracked files that git was told not to look at (`git update-index --skip-worktree`,
    /// `--assume-unchanged`) and that differ from the index all the same: no status names them.
    /// One that is not on disk (a sparse checkout) is not listed. Rust addition (F-066):
    /// removing a worktree deletes them.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository and from adapters that cannot tell (the default).
    fn unwatched_changes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (repo, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.status.unwatchedChanges",
                "This engine cannot compare files that git does not look at.",
            ),
        ))))
    }

    /// The folders that the index records as repositories of their own (mode `160000`), whether
    /// `.gitmodules` names them or not, relative to the worktree. Rust addition (F-066): git
    /// removes a worktree with one of them only by force.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository and from adapters that cannot tell (the default).
    fn submodule_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (repo, opts);
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.status.submodulePaths",
                "This engine cannot list the submodules of the index.",
            ),
        ))))
    }
}

/// Two-phase diffs: a cheap summary of files, then hunks per file on demand (byte-capped by
/// `DiffOptions::max_bytes`, reported as `truncated`).
pub trait DiffPort: Send + Sync {
    /// The changed files of `spec`.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for a missing commit or stash.
    fn summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>>;

    /// The hunks of one file.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` is not part of the diff.
    fn file<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        path: &'a RepoRelativePath,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FileDiff>>;

    /// Streams the file diffs of `paths` (all files when empty) in diff order.
    fn patch(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileDiff>;

    /// Files changed by several commits together (combined diff of a merge, or a
    /// multi-select).
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for a missing commit.
    fn combined_summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>>;
}

/// Options of [`BlobPort::read`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobReadOptions {
    /// Read at most this many bytes (`Blob::truncated` reports a cut).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// Every file of a tree, from [`BlobPort::ls_tree_recursive`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeListing {
    /// Blob and submodule entries (never trees) with repository paths, sorted by path
    /// bytewise.
    pub entries: Vec<TreeEntry>,
    /// The tree held more entries than the limit; which ones were kept is not specified.
    pub truncated: bool,
}

impl TreeListing {
    /// A listing of `entries`, sorted by path bytewise (git's own order and a breadth-first
    /// walk's differ, so every implementation sorts through here before it returns).
    #[must_use]
    pub fn sorted(mut entries: Vec<TreeEntry>, truncated: bool) -> Self {
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Self { entries, truncated }
    }
}

/// File content at a revision.
pub trait BlobPort: Send + Sync {
    /// The content of `path` at `rev`.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` does not exist at `rev`, `UnknownRevision` for `rev`.
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>>;

    /// Size and binary/MIME sniff without transferring the whole blob.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` does not exist at `rev`, `UnknownRevision` for `rev`.
    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>>;

    /// Entries of the tree at `path` (the root tree when `None`), not recursive.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` is not a tree at `rev`, `UnknownRevision` for `rev`.
    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>>;

    /// Every blob and submodule entry of the tree at `rev` (no tree entries), with repository
    /// paths, sorted by path bytewise. At most `limit` entries: when the tree holds more,
    /// `truncated` is set and which entries are returned is not specified. Rust addition for
    /// the architecture of a commit (Architecture, ADR-0009): the git engine answers it with
    /// one process instead of one per directory.
    ///
    /// The default walks the tree breadth first with [`ls_tree`](Self::ls_tree), checking
    /// `opts.cancel` before each directory, so fakes and other engines answer it unchanged.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for `rev`; `Cancelled` (or `Timeout`) from `opts`.
    fn ls_tree_recursive<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        limit: Option<usize>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        Box::pin(async move {
            let mut entries = Vec::new();
            let mut dirs: VecDeque<Option<RepoRelativePath>> = VecDeque::from([None]);
            while let Some(dir) = dirs.pop_front() {
                opts.cancel.check()?;
                for entry in self.ls_tree(repo, rev, dir.as_ref(), opts).await? {
                    if entry.entry_type == TreeEntryType::Tree {
                        dirs.push_back(Some(entry.path));
                    } else if limit.is_some_and(|n| entries.len() >= n) {
                        return Ok(TreeListing::sorted(entries, true));
                    } else {
                        entries.push(entry);
                    }
                }
            }
            Ok(TreeListing::sorted(entries, false))
        })
    }
}

/// Commits that touched one file, following renames on request.
pub trait FileHistoryPort: Send + Sync {
    /// Streams the history of `path`, newest first.
    fn history(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        history: &FileHistoryOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileHistoryEntry>;
}

/// Config scopes the core writes to (a subset of the domain's
/// [`ConfigScope`](gitaverse_domain::ConfigScope), which also names the read-only scopes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConfigScope {
    /// `.git/config`.
    Local,
    /// The user's global config.
    Global,
    /// `config.worktree`.
    Worktree,
}

/// Git configuration (`git config`). Keys are `section[.subsection].name`; engines return
/// `InvalidArgument` for a key starting with `-` or containing control characters, and never
/// put a `Secret` value in argv (credential-like keys are written through stdin or refused).
pub trait ConfigPort: Send + Sync {
    /// Every entry with scope and origin; `repo == None` lists system and global config only.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>>;

    /// The effective value (last one wins), or `None` when unset.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid key.
    fn get<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>>;

    /// Sets `key` to `value` in `scope`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid key, `Io` when the file is locked.
    fn set<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Removes every value of `key` in `scope`; succeeds when it was not set.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid key, `Io` when the file is locked.
    fn unset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

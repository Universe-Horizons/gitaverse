//! Git write ports (architecture.md §5). Port of `packages/ports/src/git/write-ports.ts`.
//!
//! Callers (the command pipeline) hold the repository write lock and journal undo data before
//! calling; ports do not lock, retry or journal themselves.
//!
//! Every method takes `opts: &CallOptions` last and returns a [`BoxFuture`] of a [`Result`].
//! Common failures, not repeated per method: `IndexLocked` (another git process holds
//! `index.lock`), `OperationInProgress`, `HookRejected` (with the hook output in the details),
//! `InvalidArgument` for names git refuses, `GitFailed` for unclassified errors, `Cancelled` /
//! `Timeout`.
//!
//! Branch and tag names are full ref names (`refs/heads/x`, `refs/tags/v1`); engines return
//! `InvalidArgument` when a name is outside the expected namespace.

use std::path::PathBuf;

use gitaverse_domain::{
    HeadState, Identity, Oid, Ref, RefName, RepoPath, RepoRelativePath, RepositoryInfo, Revspec,
    SignatureStatus, StashRef, Submodule, TreeEntry, Worktree,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use serde::{Deserialize, Serialize};

use super::queries::Pathspec;

/// Paths to act on, or every path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSelection {
    /// These paths.
    Paths(Vec<Pathspec>),
    /// Every path.
    All,
}

/// Options of [`WorkingTreePort::apply_patch`] (`git apply`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent git flags, as in TypeScript"
)]
pub struct ApplyPatchOptions {
    /// Apply to the index (`--cached` when `worktree` is false, `--index` otherwise).
    pub index: bool,
    /// Apply to the worktree.
    pub worktree: bool,
    /// Apply in reverse (`-R`).
    pub reverse: bool,
    /// Only check that the patch applies (`--check`); nothing changes.
    #[serde(default)]
    pub check: bool,
}

/// Which side of a path a discard or restore touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathSides {
    /// The index.
    pub staged: bool,
    /// The worktree.
    pub worktree: bool,
}

/// Options of [`WorkingTreePort::clean`] (`git clean`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanOptions {
    /// Remove untracked directories too (`-d`).
    pub directories: bool,
    /// Remove ignored files too (`-x`).
    pub ignored: bool,
    /// List what would be removed without removing it (`-n`).
    #[serde(default)]
    pub dry_run: bool,
}

/// Staging, patches and restoring files.
pub trait WorkingTreePort: Send + Sync {
    /// Adds `paths` to the index.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn stage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Unstages `paths`. Works in a repository without commits (removes the paths from the
    /// index).
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn unstage<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a PathSelection,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Applies a unified diff (as produced by `gitaverse-patch`), atomically: nothing changes
    /// when a hunk fails.
    ///
    /// # Errors
    ///
    /// `Conflict` when the patch does not apply.
    fn apply_patch<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        patch: &'a str,
        apply: &'a ApplyPatchOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Drops staged and/or unstaged changes of tracked paths.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn discard<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Removes untracked files (`paths == None`: everywhere) and returns the removed (or, with
    /// `dry_run`, removable) paths.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn clean<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        clean: &'a CleanOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>>;

    /// Restores paths from `rev` (`git restore --source`).
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for `rev`, plus the common failures.
    fn restore<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        paths: &'a [Pathspec],
        sides: &'a PathSides,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Stops tracking paths, keeping the files (`git rm --cached`).
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn remove_from_index<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Whether a commit or tag is signed: TypeScript's `boolean | 'default'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignMode {
    /// Follow `commit.gpgSign` / `tag.gpgSign` (TS `'default'` or absent).
    #[default]
    Default,
    /// Sign (`-S`, `-s`; TS `true`).
    Sign,
    /// Do not sign (`--no-gpg-sign`, `--no-sign`; TS `false`).
    NoSign,
}

/// Options of [`CommitPort::commit`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent git flags, as in TypeScript"
)]
pub struct CommitOptions {
    /// Full message; passed on stdin, never in argv.
    pub message: String,
    /// Amend HEAD.
    #[serde(default)]
    pub amend: bool,
    /// Skip `pre-commit` and `commit-msg` hooks.
    #[serde(default)]
    pub no_verify: bool,
    /// Signing.
    #[serde(default)]
    pub sign: SignMode,
    /// Allow a commit without changes.
    #[serde(default)]
    pub allow_empty: bool,
    /// Author override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Identity>,
    /// With `amend`: take the author from the committer identity.
    #[serde(default)]
    pub reset_author: bool,
    /// Author date in a format git accepts (ISO 8601).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

/// Creating and verifying commits.
pub trait CommitPort: Send + Sync {
    /// Commits the index and returns the new commit.
    ///
    /// # Errors
    ///
    /// `NothingToCommit`, `HookRejected`, `AuthFailed` when signing fails (passphrase or agent),
    /// `Conflict` with unmerged paths.
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        commit: &'a CommitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;

    /// Signature state of a commit (`SignatureState::None` when unsigned).
    ///
    /// # Errors
    ///
    /// `NotFound` when `oid` is not a commit.
    fn verify<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SignatureStatus>>;
}

/// Options of [`BranchPort::create`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCreateOptions {
    /// Full ref name under `refs/heads/`.
    pub name: RefName,
    /// Default HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_point: Option<Revspec>,
    /// Switch to the new branch.
    #[serde(default)]
    pub checkout: bool,
    /// `Some(true)` passes `--track` (set the upstream to `start_point`), `Some(false)` passes
    /// `--no-track` (never set one, whatever `branch.autoSetupMerge` says) and `None` leaves it
    /// to git's configuration. TypeScript's optional `track?: boolean`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<bool>,
    /// Reset an existing branch (`-f`); never allowed for the checked-out branch.
    #[serde(default)]
    pub force: bool,
}

/// What [`BranchPort::checkout`] switches to: TypeScript's `Revspec | RefName`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CheckoutTarget {
    /// A revision (detached unless it names a local branch).
    Rev(Revspec),
    /// A full ref name (a local branch is checked out as a branch).
    Ref(RefName),
}

impl From<Revspec> for CheckoutTarget {
    fn from(rev: Revspec) -> Self {
        Self::Rev(rev)
    }
}

impl From<RefName> for CheckoutTarget {
    fn from(name: RefName) -> Self {
        Self::Ref(name)
    }
}

/// Options of [`BranchPort::checkout`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutOptions {
    /// What to check out.
    pub target: CheckoutTarget,
    /// Create and switch to this branch at `target` (`-b`).
    pub create_branch: Option<RefName>,
    /// Detach HEAD.
    pub detach: bool,
    /// Discard local changes (`-f`).
    pub force: bool,
    /// Three-way merge local changes (`-m`).
    pub merge: bool,
}

impl CheckoutOptions {
    /// Checks out `target` with every flag off.
    pub fn new(target: impl Into<CheckoutTarget>) -> Self {
        Self {
            target: target.into(),
            create_branch: None,
            detach: false,
            force: false,
            merge: false,
        }
    }
}

/// Options of [`BranchPort::delete`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchDeleteOptions {
    /// Full ref name under `refs/heads/`.
    pub name: RefName,
    /// Delete even when not merged (`-D`).
    #[serde(default)]
    pub force: bool,
}

/// Options of [`BranchPort::rename`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchRenameOptions {
    /// Current name.
    pub from: RefName,
    /// New name.
    pub to: RefName,
    /// Replace an existing `to` (`-M`).
    #[serde(default)]
    pub force: bool,
}

/// Options of [`BranchPort::set_upstream`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamOptions {
    /// The local branch.
    pub branch: RefName,
    /// Full remote-tracking ref (`refs/remotes/origin/main`), or `None` to unset.
    pub upstream: Option<RefName>,
}

/// Local branches.
pub trait BranchPort: Send + Sync {
    /// Creates a branch and returns the created ref.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when it exists and `force` is not set.
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a BranchCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>>;

    /// Deletes a branch.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when the branch is not merged and `force` is not set, or is
    /// checked out in a worktree; `NotFound` when it does not exist.
    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        delete: &'a BranchDeleteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Renames a branch and returns the renamed ref.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when `to` exists and `force` is not set.
    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rename: &'a BranchRenameOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>>;

    /// Switches branches and returns the new HEAD.
    ///
    /// # Errors
    ///
    /// `WouldOverwrite` when local changes block the switch.
    fn checkout<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        checkout: &'a CheckoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>>;

    /// Sets (`Some`) or removes (`None`) the upstream of a branch.
    ///
    /// # Errors
    ///
    /// `NotFound` when the branch does not exist.
    fn set_upstream<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        upstream: &'a UpstreamOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Options of [`TagPort::create`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagCreateOptions {
    /// Full ref name under `refs/tags/`.
    pub name: RefName,
    /// Default HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Revspec>,
    /// Annotated tag message; a lightweight tag when absent (unless signed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Signing (`-s`, `--no-sign` or `tag.gpgSign`).
    #[serde(default)]
    pub sign: SignMode,
    /// Replace an existing tag.
    #[serde(default)]
    pub force: bool,
}

/// Tags.
pub trait TagPort: Send + Sync {
    /// Creates a tag and returns the created ref.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when it exists and `force` is not set.
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        create: &'a TagCreateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>>;

    /// Deletes a tag.
    ///
    /// # Errors
    ///
    /// `NotFound` when the tag does not exist.
    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Options of [`StashPort::push`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashPushOptions {
    /// Entry message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Stash only these paths (empty: every change).
    #[serde(default)]
    pub paths: Vec<Pathspec>,
    /// Stash untracked files too (`-u`).
    #[serde(default)]
    pub include_untracked: bool,
    /// Leave the index intact (`--keep-index`).
    #[serde(default)]
    pub keep_index: bool,
    /// Stash only staged changes (`--staged`, git 2.35+).
    #[serde(default)]
    pub staged: bool,
}

/// Options of [`StashPort::apply`] and [`StashPort::pop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashApplyOptions {
    /// Restore the index as well (`--index`).
    #[serde(default)]
    pub reinstate_index: bool,
}

/// Options of [`StashPort::apply_paths`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashApplyPathsOptions {
    /// Restore the index as well.
    #[serde(default)]
    pub staged: bool,
}

/// Stash entries, addressed by index (`stash@{index}`). Indices refer to the list at call
/// time; `NotFound` when the index does not exist.
pub trait StashPort: Send + Sync {
    /// Stashes changes and returns the new entry, or `None` when there was nothing to stash.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn push<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        push: &'a StashPushOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<StashRef>>>;

    /// Applies an entry.
    ///
    /// # Errors
    ///
    /// `Conflict` when the stash does not apply cleanly (the stash is kept), `NotFound`.
    fn apply<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Applies and drops; on `Conflict` the entry is kept.
    ///
    /// # Errors
    ///
    /// `Conflict`, `NotFound`.
    fn pop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        apply: &'a StashApplyOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Drops an entry.
    ///
    /// # Errors
    ///
    /// `NotFound`.
    fn drop<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Restores only `paths` from the entry, to the worktree and with `staged` also the index.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Conflict`.
    fn apply_paths<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        paths: &'a [Pathspec],
        apply: &'a StashApplyPathsOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Changes an entry's message, keeping its position.
    ///
    /// # Errors
    ///
    /// `NotFound`.
    fn rename<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        index: u32,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<StashRef>>;

    /// Creates a stash commit without storing it or touching the worktree (`git stash
    /// create`); `paths` restricts it (all changes when `None`). `None` when there is nothing
    /// to stash.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>>;

    /// Stores a stash commit as `stash@{0}` (`git stash store`).
    ///
    /// # Errors
    ///
    /// `NotFound` when `oid` is not a commit.
    fn store<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// `git reset` modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResetMode {
    /// `--soft`.
    Soft,
    /// `--mixed`.
    Mixed,
    /// `--hard`.
    Hard,
    /// `--keep`.
    Keep,
}

/// Options of [`ResetPort::reset`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetOptions {
    /// Where HEAD goes.
    pub target: Revspec,
    /// Mode.
    pub mode: ResetMode,
    /// Reset only these index entries (mode must be `Mixed`; empty: everything).
    #[serde(default)]
    pub paths: Vec<Pathspec>,
}

/// Moving HEAD and resetting index and worktree.
pub trait ResetPort: Send + Sync {
    /// Resets.
    ///
    /// # Errors
    ///
    /// `WouldOverwrite` for `Keep` with conflicting local changes, `InvalidArgument` for paths
    /// with a mode other than `Mixed`.
    fn reset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        reset: &'a ResetOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Options of [`RevertPort::revert`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevertOptions {
    /// Commits to revert.
    pub oids: Vec<Oid>,
    /// Apply to index and worktree only (`-n`).
    #[serde(default)]
    pub no_commit: bool,
    /// Parent number (1-based) for reverting a merge (`-m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mainline: Option<u32>,
}

/// Reverting commits.
pub trait RevertPort: Send + Sync {
    /// Reverts.
    ///
    /// # Errors
    ///
    /// `Conflict` (the revert stays in progress), `InvalidArgument` for a merge without
    /// `mainline`.
    fn revert<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        revert: &'a RevertOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// A ref that plumbing may update: a full ref name or `HEAD` (domain's [`RefName`] cannot
/// represent `HEAD`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UpdatableRef {
    /// `HEAD`.
    Head,
    /// A full ref name.
    Ref(RefName),
}

impl UpdatableRef {
    /// The name git sees (`HEAD` or the full ref name).
    pub fn as_str(&self) -> &str {
        match self {
            Self::Head => "HEAD",
            Self::Ref(name) => name.as_str(),
        }
    }
}

impl From<RefName> for UpdatableRef {
    fn from(name: RefName) -> Self {
        Self::Ref(name)
    }
}

/// The compare-and-set condition of [`RefUpdatePort::update`]: TypeScript's
/// `Oid | null | undefined`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum ExpectedOld {
    /// No condition (TS `undefined`).
    #[default]
    Unconditional,
    /// The ref must not exist (TS `null`).
    MustNotExist,
    /// The ref must currently point at this object (TS `Oid`).
    Oid(Oid),
}

/// Options of [`RefUpdatePort::write_tree`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WriteTreeOptions {
    /// Write this index file (absolute path) instead of the repository's index.
    pub index_file: Option<PathBuf>,
}

/// Options of [`RefUpdatePort::read_tree`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadTreeOptions {
    /// Discard unmerged entries (`--reset`).
    pub reset: bool,
    /// Read into this index file (absolute path) instead of the repository's index.
    pub index_file: Option<PathBuf>,
}

/// Plumbing used by undo, the temporary-index backup strategy and compare-and-set ref moves.
pub trait RefUpdatePort: Send + Sync {
    /// Points `name` at `new_oid` with a reflog entry `reason` (`git update-ref`), under the
    /// condition `expected_old`.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when the current value differs from `expected_old`.
    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        reason: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Deletes `name`, compare-and-set when `expected_old` is given.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when the current value differs from `expected_old`.
    fn delete<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a RefName,
        expected_old: Option<&'a Oid>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Makes `name` (usually `HEAD`) a symbolic ref to `target`.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn symbolic_update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        target: &'a RefName,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Writes the index (or `index_file`) as a tree.
    ///
    /// # Errors
    ///
    /// `Conflict` with unmerged entries, plus the common failures.
    fn write_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a WriteTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;

    /// Reads a tree into the index (or `index_file`). An [`Oid`] converts into `treeish` with
    /// `Revspec::from`.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for `treeish`, plus the common failures.
    fn read_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        treeish: &'a Revspec,
        read: &'a ReadTreeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Creates a commit object without moving any ref.
    ///
    /// # Errors
    ///
    /// `NotFound` for a missing tree or parent.
    fn commit_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        tree: &'a Oid,
        parents: &'a [Oid],
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;

    /// Creates a tree object from entries (`path` is a single name component).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an entry path with a `/`.
    fn mktree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        entries: &'a [TreeEntry],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;

    /// Stores a blob (`git hash-object -w --stdin`; TypeScript's `{ write: true }` is
    /// implied).
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn hash_object<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;

    /// Refreshes index stat data (`git update-index -q --refresh`); never fails on dirty
    /// files.
    ///
    /// # Errors
    ///
    /// `IndexLocked`, plus the common failures.
    fn update_index_refresh<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Options of [`WorktreePort::add`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAddOptions {
    /// Native absolute path of the new worktree (its parent must exist).
    pub path: RepoPath,
    /// Existing branch to check out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<RefName>,
    /// Branch to create (`-b`) at `commitish`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_branch: Option<RefName>,
    /// What to check out when no branch is given, or the start of `new_branch`; default HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commitish: Option<Revspec>,
    /// Whether `new_branch` follows the remote-tracking branch it starts at (`--track`,
    /// `--no-track`); `None` leaves it to `branch.autoSetupMerge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<bool>,
    /// Detach HEAD in the new worktree.
    #[serde(default)]
    pub detach: bool,
    /// Override safeguards (`--force`).
    #[serde(default)]
    pub force: bool,
}

impl WorktreeAddOptions {
    /// A worktree at `path` with every other option unset.
    pub fn new(path: RepoPath) -> Self {
        Self {
            path,
            branch: None,
            new_branch: None,
            commitish: None,
            track: None,
            detach: false,
            force: false,
        }
    }
}

/// Options of [`WorktreePort::remove`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorktreeRemoveOptions {
    /// Remove even when dirty.
    pub force: bool,
}

/// Linked worktrees. Paths are native absolute paths, as `Worktree::path` reports them;
/// `NotFound` when `path` is not a worktree of the repository.
pub trait WorktreePort: Send + Sync {
    /// Every worktree, the main one first.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Worktree>>>;

    /// Adds a worktree.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` when the branch is checked out elsewhere.
    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a WorktreeAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Worktree>>;

    /// Removes a worktree.
    ///
    /// # Errors
    ///
    /// `UnstagedChanges` when the worktree is dirty and `force` is not set, `NotFound`.
    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        remove: &'a WorktreeRemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Locks a worktree, with an optional reason.
    ///
    /// # Errors
    ///
    /// `NotFound`.
    fn lock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        reason: Option<&'a str>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Unlocks a worktree.
    ///
    /// # Errors
    ///
    /// `NotFound`.
    fn unlock<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Forgets the worktree at `path`, whose folder isn't there: git keeps no data of it. Unlike
    /// [`remove`](Self::remove) it never deletes a file: with something at `path` it fails.
    ///
    /// # Errors
    ///
    /// `GitFailed` when the folder is there, `PreconditionFailed` when the worktree is locked.
    fn forget<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoPath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Removes administrative data of worktrees that no longer exist.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn prune<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Options of [`SubmodulePort::add`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleAddOptions {
    /// Clone URL or local path. Engines pass it after `--` and return `InvalidArgument` when
    /// it starts with `-`; transport policy (`protocol.allow`) stays git's.
    pub url: String,
    /// Where the submodule goes.
    pub path: RepoRelativePath,
    /// Logical name (`--name`); defaults to `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Branch to track (`-b`); a short name, not a ref.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Options of [`SubmodulePort::update`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleUpdateOptions {
    /// Restrict to these submodules (empty: all).
    #[serde(default)]
    pub paths: Vec<RepoRelativePath>,
    /// Initialise uninitialised submodules first (`--init`).
    #[serde(default)]
    pub init: bool,
    /// Recurse into nested submodules (`--recursive`).
    #[serde(default)]
    pub recursive: bool,
}

/// Options of [`SubmodulePort::deinit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubmoduleDeinitOptions {
    /// Deinitialise even with local modifications.
    pub force: bool,
}

/// Submodules.
pub trait SubmodulePort: Send + Sync {
    /// Every submodule.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Submodule>>>;

    /// Adds a submodule.
    ///
    /// # Errors
    ///
    /// `AuthFailed` or `Io` when the URL cannot be cloned.
    fn add<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        add: &'a SubmoduleAddOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Submodule>>;

    /// Initialises submodules (`paths == None`: all).
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn init<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: Option<&'a [RepoRelativePath]>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Updates submodules.
    ///
    /// # Errors
    ///
    /// `AuthFailed` or `Io` when a submodule cannot be fetched.
    fn update<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        update: &'a SubmoduleUpdateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Deinitialises a submodule.
    ///
    /// # Errors
    ///
    /// `UnstagedChanges` with local modifications and no `force`.
    fn deinit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        deinit: &'a SubmoduleDeinitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Deinitialises, removes the files and cleans `.gitmodules` and config.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` is not a submodule.
    fn remove<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// A client-side hook in the hooks directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookInfo {
    /// Hook name, e.g. `pre-commit`: a single file name, never a path.
    pub name: String,
    /// Absolute path of the active file, or of the `.sample` file when disabled.
    pub path: PathBuf,
    /// Present without `.sample` suffix and executable.
    pub enabled: bool,
}

/// Hooks in `core.hooksPath` (default `.git/hooks`).
pub trait HooksPort: Send + Sync {
    /// Every hook and sample.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HookInfo>>>;

    /// Absolute hooks directory.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn hooks_path<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>>;

    /// Enables or disables a hook by renaming it to or from `<name>.sample`; idempotent.
    ///
    /// `name` is joined to the hooks directory, so engines accept only a single path component
    /// (no `/`, `\`, `..`, NUL or leading `.`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for any other `name`, `NotFound` when no such hook (or sample)
    /// exists.
    fn set_enabled<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        name: &'a str,
        enabled: bool,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Options of [`MaintenancePort::write_commit_graph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CommitGraphWriteOptions {
    /// Also write changed-path Bloom filters (`--changed-paths`).
    pub changed_paths: bool,
}

/// Result of [`MaintenancePort::has_commit_graph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitGraphInfo {
    /// A commit-graph file (or chain) exists.
    pub present: bool,
    /// It has changed-path Bloom filters.
    pub changed_paths: bool,
}

/// Options of [`MaintenancePort::gc`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GcOptions {
    /// `--prune=<prune>`.
    pub prune: Option<String>,
    /// `--auto`.
    pub auto: bool,
}

/// Repository maintenance. Callers dispose long-lived readers (cat-file pools) first.
pub trait MaintenancePort: Send + Sync {
    /// `git commit-graph write --reachable [--changed-paths]`.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn write_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        write: &'a CommitGraphWriteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Whether a commit-graph file (or chain) exists and has changed-path Bloom filters.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn has_commit_graph<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>>;

    /// `git gc [--prune=<prune>] [--auto]`.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn gc<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        gc: &'a GcOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_constructors_start_with_every_flag_off_and_ref_targets_convert() {
        let rev = Revspec::parse("HEAD~1").unwrap();
        let name = RefName::parse("refs/heads/main").unwrap();
        let by_rev = CheckoutOptions::new(rev.clone());
        assert_eq!(by_rev.target, CheckoutTarget::Rev(rev));
        assert!(by_rev.create_branch.is_none());
        assert!(!by_rev.detach && !by_rev.force && !by_rev.merge);
        assert_eq!(
            CheckoutOptions::new(name.clone()).target,
            CheckoutTarget::Ref(name.clone())
        );
        assert_eq!(UpdatableRef::Head.as_str(), "HEAD");
        assert_eq!(UpdatableRef::from(name).as_str(), "refs/heads/main");
        let path = RepoPath::parse("/tmp/wt").unwrap();
        let wt = WorktreeAddOptions::new(path.clone());
        assert_eq!(wt.path, path);
        assert!(wt.branch.is_none() && wt.new_branch.is_none() && wt.commitish.is_none());
        assert!(!wt.detach && !wt.force);
    }
}

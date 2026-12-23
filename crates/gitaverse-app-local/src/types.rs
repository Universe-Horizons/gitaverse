//! Parameters and results of the 0.2 local commands (port of `local/types.ts`). They are plain
//! JSON: the journal stores both, so every type survives a JSON round trip and serialises to the
//! TS shape (camelCase keys, optional fields absent, nullable fields `null`).
//!
//! Paths are repository-relative with forward slashes; services convert native (Windows) and
//! absolute paths before building a command. Branch and tag names may be short (`feature/x`,
//! `v1`) or full (`refs/heads/feature/x`). Object ids and revisions are plain strings validated
//! by the handlers.

use std::fmt;

use gitaverse_domain::{Identity, RepositoryOperationState};
use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// A required field whose value may be `null` (zod `.nullable()` without `.optional()`): a
/// missing key is an error, unlike serde's default for `Option` fields.
fn required_nullable<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

/// Lower-cases an object id string (zod `oidSchema` transforms ids to lower case; the handler
/// validates the id itself).
fn lower_case<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    String::deserialize(d).map(|s| s.to_ascii_lowercase())
}

fn lower_case_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Vec::<String>::deserialize(d).map(|v| v.into_iter().map(|s| s.to_ascii_lowercase()).collect())
}

const fn default_context() -> u32 {
    3
}

const fn yes() -> bool {
    true
}

/// Repository-relative paths, or every path (TS `LocalPathList`: `readonly string[] | 'all'`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LocalPathList {
    /// Every path (JSON `"all"`).
    All,
    /// These paths (JSON array).
    Paths(Vec<String>),
}

impl LocalPathList {
    /// The paths, or `None` for [`All`](Self::All).
    pub fn paths(&self) -> Option<&[String]> {
        match self {
            Self::All => None,
            Self::Paths(p) => Some(p),
        }
    }
}

impl From<Vec<String>> for LocalPathList {
    fn from(paths: Vec<String>) -> Self {
        Self::Paths(paths)
    }
}

impl Serialize for LocalPathList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => serializer.serialize_str("all"),
            Self::Paths(p) => p.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for LocalPathList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ListVisitor;
        impl<'de> Visitor<'de> for ListVisitor {
            type Value = LocalPathList;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("\"all\" or an array of paths")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<LocalPathList, E> {
                if v == "all" {
                    Ok(LocalPathList::All)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(v), &self))
                }
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<LocalPathList, A::Error> {
                let mut out = Vec::new();
                while let Some(p) = seq.next_element::<String>()? {
                    out.push(p);
                }
                Ok(LocalPathList::Paths(out))
            }
        }
        deserializer.deserialize_any(ListVisitor)
    }
}

/// One selected hunk of a [`HunkSelectionParams`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SelectedHunkParams {
    /// Position of the hunk in the file diff.
    pub index: usize,
    /// Selected line positions; absent selects the whole hunk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<usize>>,
}

/// A hunk/line selection of one file diff, as plain JSON (see `HunkSelection` in the patch
/// algebra).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HunkSelectionParams {
    /// The file (repository-relative).
    pub path: String,
    /// The selected hunks.
    pub hunks: Vec<SelectedHunkParams>,
}

/// `stage` / `unstage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagePathsParams {
    /// The paths.
    pub paths: LocalPathList,
}

/// `stageHunks` / `unstageHunks`: the selection refers to the diff computed with `context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageHunksParams {
    /// The selection.
    pub selection: HunkSelectionParams,
    /// Context lines of the diff the selection was made on (default 3).
    #[serde(default = "default_context")]
    pub context: u32,
}

/// `applyPatch`: a raw unified patch (`git apply`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyPatchParams {
    /// The patch text.
    pub patch: String,
    /// Apply to the index (default true).
    #[serde(default = "yes")]
    pub index: bool,
    /// Apply to the worktree (default false).
    #[serde(default)]
    pub worktree: bool,
    /// Apply in reverse (default false).
    #[serde(default)]
    pub reverse: bool,
}

/// What `discard` drops: whole paths or a hunk/line selection of the unstaged diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiscardTarget {
    /// Whole paths.
    Paths {
        /// The paths.
        paths: LocalPathList,
    },
    /// A selection of the unstaged diff.
    Hunks {
        /// The selection.
        selection: HunkSelectionParams,
        /// Context lines of the diff (default 3).
        #[serde(default = "default_context")]
        context: u32,
    },
}

/// `discard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardParams {
    /// What to drop.
    pub target: DiscardTarget,
    /// Also drop staged changes of the paths (reset them to HEAD).
    #[serde(default)]
    pub staged: bool,
    /// Also delete untracked files under the paths.
    #[serde(default)]
    pub untracked: bool,
    /// With `untracked`: delete ignored files too.
    #[serde(default)]
    pub ignored: bool,
}

/// `clean`: delete untracked files (`git clean`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanParams {
    /// Restrict to these paths (every untracked file when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// Remove untracked directories (default true).
    #[serde(default = "yes")]
    pub directories: bool,
    /// Remove ignored files too (default false).
    #[serde(default)]
    pub ignored: bool,
}

/// `revertHunkFromCommit`: reverse-apply part of a commit's change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevertHunkFromCommitParams {
    /// The commit (lower-cased).
    #[serde(deserialize_with = "lower_case")]
    pub oid: String,
    /// The selection of the commit's diff.
    pub selection: HunkSelectionParams,
    /// Context lines (default 3).
    #[serde(default = "default_context")]
    pub context: u32,
    /// Apply to the index as well (`git apply --index`).
    #[serde(default)]
    pub to_index: bool,
}

/// `restoreFromCommit`: files as they were in a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreFromCommitParams {
    /// The commit (lower-cased).
    #[serde(deserialize_with = "lower_case")]
    pub oid: String,
    /// The paths.
    pub paths: Vec<String>,
    /// Update the index too (default true, like `git checkout <commit> -- <paths>`).
    #[serde(default = "yes")]
    pub staged: bool,
}

/// `commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitParams {
    /// The message.
    pub message: String,
    /// Amend HEAD.
    #[serde(default)]
    pub amend: bool,
    /// Skip the hooks.
    #[serde(default)]
    pub no_verify: bool,
    /// `true` signs, `false` never signs, absent follows `commit.gpgSign`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign: Option<bool>,
    /// Added as `Co-authored-by:` trailers (deduplicated by e-mail).
    #[serde(default)]
    pub co_authors: Vec<Identity>,
    /// Allow a commit without changes.
    #[serde(default)]
    pub allow_empty: bool,
}

/// `commit.amendMessage`: rewords HEAD, keeping its tree (staged changes are not included).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmendMessageParams {
    /// The new message.
    pub message: String,
    /// Skip the hooks.
    #[serde(default)]
    pub no_verify: bool,
}

/// `branch.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCreateParams {
    /// The branch name.
    pub name: String,
    /// Default HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_point: Option<String>,
    /// Move an existing branch (never the checked-out one).
    #[serde(default)]
    pub force: bool,
    /// Set the upstream when `startPoint` is a remote-tracking branch.
    #[serde(default)]
    pub track: bool,
}

/// Result of `branch.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchCreateResult {
    /// The full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Where it points.
    pub oid: String,
    /// Where the branch pointed before when `force` moved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// The upstream set by `track`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
}

/// `branch.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchDeleteParams {
    /// The branches.
    pub names: Vec<String>,
    /// Delete unmerged branches too.
    #[serde(default)]
    pub force: bool,
    /// The names are remote-tracking branches (`origin/x`); only the local refs are deleted.
    #[serde(default)]
    pub remote: bool,
}

/// One deleted branch (what undo re-creates).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedBranch {
    /// The full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Where it pointed.
    pub oid: String,
    /// Its upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
}

/// Result of `branch.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchDeleteResult {
    /// The deleted branches, in deletion order.
    pub deleted: Vec<DeletedBranch>,
}

/// `branch.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRenameParams {
    /// The old name.
    pub from: String,
    /// The new name.
    pub to: String,
    /// Replace an existing branch `to`.
    #[serde(default)]
    pub force: bool,
}

/// Result of `branch.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchRenameResult {
    /// The old full name.
    pub from: String,
    /// The new full name.
    pub to: String,
    /// Where it points.
    pub oid: String,
    /// Where `to` pointed before `force` replaced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
}

/// What checkout does with local changes (Strategy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckoutPolicy {
    /// Fail when tracked files have changes.
    #[default]
    Refuse,
    /// Stash, switch, re-apply.
    Autostash,
    /// Discard the changes (backed up for undo).
    Force,
}

/// `branch.checkout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutParams {
    /// Local branch (switch to it), or any revision (detached HEAD).
    pub target: String,
    /// What happens to local changes (default `refuse`).
    #[serde(default)]
    pub policy: CheckoutPolicy,
    /// Create this branch at `target` and switch to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_branch: Option<String>,
    /// Detach even when `target` is a local branch.
    #[serde(default)]
    pub detach: bool,
}

/// The kind of HEAD after a checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckoutHeadKind {
    /// On a branch.
    Branch,
    /// Detached.
    Detached,
}

/// HEAD after a checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutHead {
    /// Branch or detached.
    pub kind: CheckoutHeadKind,
    /// The branch.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// The commit.
    pub oid: String,
}

/// Result of `branch.checkout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutResult {
    /// HEAD afterwards.
    pub head: CheckoutHead,
    /// The branch created by `createBranch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// `autostash`: the stash that could not be re-applied (left in the stash list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stash_left: Option<String>,
}

/// `branch.setUpstream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetUpstreamParams {
    /// The branch.
    pub branch: String,
    /// Remote-tracking branch (`origin/main` or `refs/remotes/origin/main`); `null` unsets.
    #[serde(deserialize_with = "required_nullable")]
    pub upstream: Option<String>,
}

/// Result of `branch.setUpstream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetUpstreamResult {
    /// The full branch name.
    pub branch: String,
    /// The upstream before (`null`: none).
    #[serde(deserialize_with = "required_nullable")]
    pub previous: Option<String>,
    /// The upstream now (`null`: none).
    #[serde(deserialize_with = "required_nullable")]
    pub upstream: Option<String>,
}

/// `tag.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagCreateParams {
    /// The tag name.
    pub name: String,
    /// Default HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Annotated tag message; lightweight when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Sign the tag (absent follows the configuration).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign: Option<bool>,
    /// Replace an existing tag.
    #[serde(default)]
    pub force: bool,
}

/// `tag.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDeleteParams {
    /// The tags.
    pub names: Vec<String>,
}

/// `tag.rename` (create at the same target, then delete; annotations are re-created).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRenameParams {
    /// The old name.
    pub from: String,
    /// The new name.
    pub to: String,
}

/// `tag.move` (annotations are re-created at the new target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagMoveParams {
    /// The tag.
    pub name: String,
    /// The new target.
    pub target: String,
}

/// Result of the tag commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagResult {
    /// The full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Object the tag ref points at (the tag object for annotated tags).
    pub oid: String,
}

/// Result of `tag.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDeleteResult {
    /// The deleted tags.
    pub deleted: Vec<TagResult>,
}

/// Result of `tag.move` (TS `TagResult & { previous }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagMoveResult {
    /// The full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Object the tag ref points at now.
    pub oid: String,
    /// Object it pointed at before.
    pub previous: String,
}

/// `stash.push`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashPushParams {
    /// The message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Stash only these paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// Include untracked files.
    #[serde(default)]
    pub include_untracked: bool,
    /// Keep the index.
    #[serde(default)]
    pub keep_index: bool,
    /// Stash only staged changes.
    #[serde(default)]
    pub staged: bool,
}

/// Result of `stash.push` (`null` oid: nothing to stash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashPushResult {
    /// The new entry's commit.
    #[serde(deserialize_with = "required_nullable")]
    pub oid: Option<String>,
    /// Its reflog subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `stash.apply` / `stash.pop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashApplyParams {
    /// The entry.
    pub index: u32,
    /// Restore the index too.
    #[serde(default)]
    pub reinstate_index: bool,
}

/// A stash entry as the undo of pop/drop/rename re-creates it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashEntryRecord {
    /// Its position.
    pub index: u32,
    /// Its commit.
    pub oid: String,
    /// The reflog subject (`On main: message`).
    pub message: String,
}

/// Result of `stash.apply`, `stash.pop` and `stash.applyPaths`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashApplyResult {
    /// The entry.
    pub entry: StashEntryRecord,
}

/// `stash.drop` (several entries: bulk delete).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashDropParams {
    /// The entries.
    pub indices: Vec<u32>,
}

/// Result of `stash.drop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashDropResult {
    /// The dropped entries, in index order.
    pub dropped: Vec<StashEntryRecord>,
}

/// `stash.applyPaths`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashApplyPathsParams {
    /// The entry.
    pub index: u32,
    /// The paths.
    pub paths: Vec<String>,
    /// Stage them too.
    #[serde(default)]
    pub staged: bool,
}

/// `stash.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashRenameParams {
    /// The entry.
    pub index: u32,
    /// The new message.
    pub message: String,
}

/// Result of `stash.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashRenameResult {
    /// The entry before.
    pub previous: StashEntryRecord,
    /// The entry after.
    pub renamed: StashEntryRecord,
}

/// `reset` modes (Strategy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalResetMode {
    /// Move HEAD only.
    Soft,
    /// Move HEAD and reset the index (default).
    #[default]
    Mixed,
    /// Move HEAD, reset index and worktree.
    Hard,
    /// Move HEAD, keep local changes (refuse when they would be overwritten).
    Keep,
}

impl LocalResetMode {
    /// The TS string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Mixed => "mixed",
            Self::Hard => "hard",
            Self::Keep => "keep",
        }
    }
}

/// `reset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetParams {
    /// The new HEAD commit.
    pub target: String,
    /// The mode (default `mixed`).
    #[serde(default)]
    pub mode: LocalResetMode,
}

/// Result of `reset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetResult {
    /// HEAD before.
    pub from: String,
    /// HEAD after.
    pub to: String,
}

/// `revert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevertParams {
    /// The commits (lower-cased).
    #[serde(deserialize_with = "lower_case_list")]
    pub oids: Vec<String>,
    /// Leave the revert uncommitted.
    #[serde(default)]
    pub no_commit: bool,
    /// The mainline parent of merges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mainline: Option<u32>,
}

/// Result of `revert`: the new HEAD (unchanged with `noCommit`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertResult {
    /// HEAD afterwards.
    pub head: String,
}

/// `worktree.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAddParams {
    /// Native absolute path of the new worktree.
    pub path: String,
    /// Check out this existing branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Create this branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_branch: Option<String>,
    /// Start point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commitish: Option<String>,
    /// Whether the new branch follows the remote branch it starts at; by default git's
    /// `branch.autoSetupMerge` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<bool>,
    /// Detached HEAD.
    #[serde(default)]
    pub detach: bool,
    /// Force.
    #[serde(default)]
    pub force: bool,
    /// Refuse a folder inside a worktree of this repository where nothing ignores it: it would
    /// show up there as a new file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outside: bool,
}

/// Result of `worktree.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAddResult {
    /// The worktree path.
    pub path: String,
    /// Its HEAD commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Its branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The branch the command created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_branch: Option<String>,
    /// What git said when it failed after the worktree was complete (a `post-checkout` hook).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// `worktree.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveParams {
    /// The worktree.
    pub path: String,
    /// Remove even with local changes or a lock.
    #[serde(default)]
    pub force: bool,
    /// Also delete the branch that was checked out there.
    #[serde(default)]
    pub delete_branch: bool,
    /// Delete the branch even when it has commits that no other branch, tag or remote holds.
    /// Apart from `force`: giving up changed files is not giving up commits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force_delete_branch: bool,
    /// The [`fingerprint`](WorktreeLoss::fingerprint) of the loss that was agreed to. It is read
    /// again right before the folder is deleted: with another one, or a lock, nothing is
    /// removed. Without it `force` gives up whatever is there, a lock included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed: Option<String>,
}

/// A worktree lock (TS `{ reason?: string }`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorktreeLockInfo {
    /// The reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of `worktree.remove` (what undo re-creates; the files are not restored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveResult {
    /// The worktree path.
    pub path: String,
    /// Its HEAD commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Its branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Its lock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<WorktreeLockInfo>,
    /// The deleted branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_branch: Option<DeletedBranch>,
    /// The branch that was to be deleted and is still there: git refused, or it moved while
    /// the folder was removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_branch: Option<String>,
}

/// The changes of a worktree ([`WorktreeService::changes`](crate::WorktreeService::changes)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeChanges {
    /// Changed files: staged, unstaged, new and conflicted, each path once.
    pub changed: u32,
    /// A merge, rebase or other operation in progress.
    pub operation: RepositoryOperationState,
}

/// What `git worktree list` does not say about a worktree
/// ([`WorktreeService::facts`](crate::WorktreeService::facts)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeFacts {
    /// The branch that a rebase or a bisect in it goes back to when it is done. Git lists such a
    /// worktree as detached, but refuses to check that branch out or delete it elsewhere.
    pub held_branch: Option<gitaverse_domain::RefName>,
    /// For a worktree on no branch whose folder is gone: the commits that nothing else holds,
    /// which go when git forgets it.
    pub loose_commits: Option<u32>,
    /// For a worktree whose folder is gone or not connected: the changes that a rebase or a merge
    /// in it set aside, which go when git forgets it; `None` when that can't be read.
    pub set_aside: Option<Vec<SetAside>>,
    /// Another repository stands in its folder.
    pub foreign: bool,
}

/// What is lost when a worktree is removed
/// ([`WorktreeService::loss`](crate::WorktreeService::loss)). Paths are relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the folder"
)]
pub struct WorktreeLoss {
    /// The folder.
    pub path: String,
    /// Its commit.
    pub head: Option<String>,
    /// Its branch, as a full ref name; `None` when detached.
    pub branch: Option<String>,
    /// Its lock.
    pub locked: Option<WorktreeLockInfo>,
    /// The folder is not there: removing it only makes git forget it.
    pub missing: bool,
    /// Staged files. One that was changed again is in `unstaged` too.
    pub staged: Vec<String>,
    /// Changed files.
    pub unstaged: Vec<String>,
    /// New files; a new repository is one path.
    pub untracked: Vec<String>,
    /// Files with conflicts.
    pub conflicted: Vec<String>,
    /// Changed files that git was told not to look at.
    pub unwatched: Vec<String>,
    /// The operation in progress.
    pub operation: RepositoryOperationState,
    /// Commits that no branch, tag or remote holds once the folder is gone (detached HEAD).
    pub commits: u32,
    /// Commits that nothing else holds once its branch is deleted as well.
    pub branch_commits: u32,
    /// Ignored files that look like local settings, keys or data, those inside ignored folders
    /// included.
    pub settings: Vec<String>,
    /// The other ignored files and folders that no known tool makes; a folder ends with `/`.
    pub ignored: Vec<String>,
    /// Those of `ignored` that could not be looked through to their end.
    pub unread: Vec<String>,
    /// Ignored files and folders that are build output, which can be made again.
    pub build: Vec<String>,
    /// Folders inside it that are repositories of their own.
    pub nested: Vec<String>,
    /// Folders inside it that are other worktrees of the repository: it can't be removed before
    /// they are.
    pub worktrees: Vec<String>,
    /// It has submodules, so git removes it only with force.
    pub has_submodules: bool,
    /// The repositories of its submodules are stored with it: their own commits go too.
    pub submodule_data: bool,
    /// Changes that `--autostash` took out of the folder and keeps with the worktree alone.
    pub set_aside: Vec<SetAside>,
    /// It has git settings that hold for it alone (`config.worktree`), which no undo brings back.
    pub own_config: bool,
    /// The files that are named above, as they were then, by path.
    pub written: Vec<LostFile>,
    /// A short mark of all of it, build output apart: what
    /// [`agreed`](WorktreeRemoveParams::agreed) is compared with.
    pub fingerprint: String,
}

/// Changes that a rebase or a merge with `--autostash` put into a commit that only the worktree's
/// git directory names, until the operation ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    /// The commit.
    pub commit: String,
    /// The changed files in it.
    pub files: Vec<String>,
}

/// A file that goes with a worktree: its size and the time tell whether somebody went on writing
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LostFile {
    /// Where it is, relative to the worktree.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last written, in milliseconds since the Unix epoch.
    pub modified: i64,
}

/// `worktree.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeLockParams {
    /// The worktree.
    pub path: String,
    /// The reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `worktree.unlock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePathParams {
    /// The worktree.
    pub path: String,
}

/// Result of `worktree.lock` / `worktree.unlock`: the lock state before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeLockResult {
    /// The worktree path.
    pub path: String,
    /// Whether it was locked.
    pub was_locked: bool,
    /// The previous lock reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_reason: Option<String>,
}

/// `worktree.prune` (not undoable: administrative data is gone). Unknown keys are rejected (zod
/// `.strict()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreePruneParams {
    /// The worktrees to forget, those that somebody agreed to: no other one goes with them.
    pub paths: Vec<String>,
}

/// `submodule.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleAddParams {
    /// The clone URL or path.
    pub url: String,
    /// Where it goes (repository-relative).
    pub path: String,
    /// Its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The branch to track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Result of `submodule.add` / `submodule.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleResult {
    /// Its name.
    pub name: String,
    /// Its path.
    pub path: String,
    /// Its URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `submodule.init`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SubmoduleInitParams {
    /// Restrict to these paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
}

/// A submodule registered by `submodule.init`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitializedSubmodule {
    /// Its name.
    pub name: String,
    /// Its path.
    pub path: String,
}

/// Result of `submodule.init`: submodules that were not initialised before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleInitResult {
    /// The submodules.
    pub initialized: Vec<InitializedSubmodule>,
}

/// `submodule.update` (not undoable: submodule checkouts are not restored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleUpdateParams {
    /// Restrict to these paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// Initialise first (default true).
    #[serde(default = "yes")]
    pub init: bool,
    /// Recurse into nested submodules.
    #[serde(default)]
    pub recursive: bool,
}

/// `submodule.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleRemoveParams {
    /// The submodule path.
    pub path: String,
}

/// Which ignore file `ignore.add` edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IgnoreFile {
    /// The root `.gitignore` (default).
    #[default]
    Root,
    /// The `.gitignore` of the pattern's directory.
    Nested,
    /// `.git/info/exclude`.
    Exclude,
}

/// `ignore.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoreAddParams {
    /// A gitignore pattern; with `nested`, a path pattern whose directory gets the `.gitignore`.
    pub pattern: String,
    /// The file (default `root`).
    #[serde(default)]
    pub file: IgnoreFile,
}

/// Result of `ignore.add` (`previous` `null`: the file did not exist).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoreAddResult {
    /// The edited file: repository-relative, or `info/exclude` relative to the git dir.
    pub file: String,
    /// The line written (`null` when the pattern was already there).
    #[serde(deserialize_with = "required_nullable")]
    pub line: Option<String>,
    /// The content before (`null`: no file).
    #[serde(deserialize_with = "required_nullable")]
    pub previous: Option<String>,
    /// The content after.
    pub content: String,
}

/// `ignore.stopTracking` (`git rm --cached`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopTrackingParams {
    /// The paths.
    pub paths: Vec<String>,
}

/// `hooks.setHooksPath` (`core.hooksPath`; `null` restores the default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksPathParams {
    /// The hooks directory.
    #[serde(deserialize_with = "required_nullable")]
    pub path: Option<String>,
}

/// Result of `hooks.setHooksPath`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksPathResult {
    /// The local value before.
    #[serde(deserialize_with = "required_nullable")]
    pub previous: Option<String>,
    /// The local value now.
    #[serde(deserialize_with = "required_nullable")]
    pub path: Option<String>,
}

/// `hooks.setEnabled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksEnabledParams {
    /// The hook.
    pub name: String,
    /// Enable or disable it.
    pub enabled: bool,
}

/// Result of `hooks.setEnabled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HooksEnabledResult {
    /// The hook.
    pub name: String,
    /// Its state before.
    pub was_enabled: bool,
    /// Its state now.
    pub enabled: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn path_lists_are_all_or_an_array() {
        let all: LocalPathList = serde_json::from_value(json!("all")).unwrap();
        assert_eq!(all, LocalPathList::All);
        assert_eq!(serde_json::to_value(&all).unwrap(), json!("all"));
        let some: LocalPathList = serde_json::from_value(json!(["a", "b"])).unwrap();
        assert_eq!(some.paths().unwrap(), ["a", "b"]);
        assert_eq!(serde_json::to_value(&some).unwrap(), json!(["a", "b"]));
        assert!(serde_json::from_value::<LocalPathList>(json!("some")).is_err());
        assert!(serde_json::from_value::<LocalPathList>(json!(3)).is_err());
    }

    #[test]
    fn defaults_and_optional_fields_match_the_typescript_json() {
        let p: DiscardParams =
            serde_json::from_value(json!({ "target": { "kind": "hunks", "selection": { "path": "a", "hunks": [{ "index": 0 }] } } }))
                .unwrap();
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({ "target": { "kind": "hunks", "selection": { "path": "a", "hunks": [{ "index": 0 }] }, "context": 3 },
                "staged": false, "untracked": false, "ignored": false })
        );
        let c: CommitParams = serde_json::from_value(json!({ "message": "m" })).unwrap();
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!({ "message": "m", "amend": false, "noVerify": false, "coAuthors": [], "allowEmpty": false })
        );
        let r: RevertHunkFromCommitParams = serde_json::from_value(
            json!({ "oid": "ABC", "selection": { "path": "a", "hunks": [] } }),
        )
        .unwrap();
        assert_eq!(r.oid, "abc");
        assert!(!r.to_index);
        assert!(serde_json::from_value::<SetUpstreamParams>(json!({ "branch": "m" })).is_err());
        let u: SetUpstreamParams =
            serde_json::from_value(json!({ "branch": "m", "upstream": null })).unwrap();
        assert_eq!(
            serde_json::to_value(&u).unwrap(),
            json!({ "branch": "m", "upstream": null })
        );
        assert!(
            serde_json::from_value::<WorktreePruneParams>(
                json!({ "paths": ["/wt"], "extra": true })
            )
            .is_err()
        );
        let push = StashPushResult {
            oid: None,
            message: None,
        };
        assert_eq!(serde_json::to_value(&push).unwrap(), json!({ "oid": null }));
    }

    #[test]
    fn results_round_trip_through_json() {
        let checkout = CheckoutResult {
            head: CheckoutHead {
                kind: CheckoutHeadKind::Branch,
                ref_name: Some("refs/heads/x".into()),
                oid: "a".repeat(40),
            },
            created: None,
            stash_left: Some("b".repeat(40)),
        };
        let v = serde_json::to_value(&checkout).unwrap();
        assert_eq!(
            v,
            json!({ "head": { "kind": "branch", "ref": "refs/heads/x", "oid": "a".repeat(40) }, "stashLeft": "b".repeat(40) })
        );
        assert_eq!(
            serde_json::from_value::<CheckoutResult>(v).unwrap(),
            checkout
        );
        let removed = WorktreeRemoveResult {
            path: "/wt".into(),
            head: None,
            branch: None,
            locked: Some(WorktreeLockInfo { reason: None }),
            deleted_branch: Some(DeletedBranch {
                ref_name: "refs/heads/t".into(),
                oid: "c".repeat(40),
                upstream: None,
            }),
            kept_branch: None,
        };
        let v = serde_json::to_value(&removed).unwrap();
        assert_eq!(
            v,
            json!({ "path": "/wt", "locked": {}, "deletedBranch": { "ref": "refs/heads/t", "oid": "c".repeat(40) } })
        );
        assert_eq!(
            serde_json::from_value::<WorktreeRemoveResult>(v).unwrap(),
            removed
        );
        let ignore = IgnoreAddResult {
            file: ".gitignore".into(),
            line: None,
            previous: None,
            content: String::new(),
        };
        let v = serde_json::to_value(&ignore).unwrap();
        assert_eq!(
            v,
            json!({ "file": ".gitignore", "line": null, "previous": null, "content": "" })
        );
        assert_eq!(
            serde_json::from_value::<IgnoreAddResult>(v).unwrap(),
            ignore
        );
    }
}

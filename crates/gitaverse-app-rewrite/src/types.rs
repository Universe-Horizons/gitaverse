//! Command kinds, parameters and results of the 0.4 rewrite commands (port of
//! `rewrite/types.ts`). Parameters and results are plain JSON: they are stored in the undo
//! journal, so their serde shapes are byte-compatible with TypeScript (rust-coding-standards.md
//! §13.5) and every result survives a JSON round trip.

use std::collections::BTreeMap;

use gitaverse_app_commands::OperationKind;
use gitaverse_domain::{ConflictKind, RepositoryOperationState};
use gitaverse_ports::{
    AutostashOutcome, ConflictEntryType, ConflictSide, FastForwardMode, FixupMessage,
    RebaseCommitAction, RebaseMerges, StopReason,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Every rewrite command kind (TS `rewriteCommandKinds`; the registry's set of kinds is open,
/// so these register next to the Round 1 kinds).
pub const REWRITE_COMMAND_KINDS: [&str; 14] = [
    "merge",
    "merge.fastForward",
    "merge.squash",
    "rebase",
    "cherryPick",
    "rewrite.continue",
    "rewrite.skip",
    "rewrite.abort",
    "conflict.takeSide",
    "conflict.resolve",
    "conflict.markResolved",
    "gitflow.init",
    "gitflow.start",
    "gitflow.finish",
];

/// `merge` (F-085).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeParams {
    /// What to merge into HEAD: a branch name, a full ref or a commit.
    pub source: String,
    /// Fast-forward policy (default `auto`).
    #[serde(default)]
    pub ff: FastForwardMode,
    /// The merge commit message (git's default when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Allow merging histories without a common ancestor.
    #[serde(default)]
    pub allow_unrelated_histories: bool,
    /// Skip the `pre-merge-commit` and `commit-msg` hooks.
    #[serde(default)]
    pub no_verify: bool,
}

impl MergeParams {
    /// Merges `source` with every option at its default.
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            ff: FastForwardMode::Auto,
            message: None,
            allow_unrelated_histories: false,
            no_verify: false,
        }
    }
}

/// `merge.fastForward` (F-086): moves `branch` to `target` when it is an ancestor of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FastForwardParams {
    /// Local branch (short or `refs/heads/` name); default: the checked-out branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Revision to fast-forward to.
    pub target: String,
}

/// `merge.squash` (F-099): stages the changes of `source` without committing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SquashMergeParams {
    /// What to squash into HEAD.
    pub source: String,
    /// Allow merging histories without a common ancestor.
    #[serde(default)]
    pub allow_unrelated_histories: bool,
}

/// The fields of a plan entry that replays a commit (TS `PlanCommitEntry` without `action`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanCommitEntry {
    /// The commit (a full id once validated).
    pub oid: String,
    /// Shown after the id (one line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Replacement message (`reword`, or the last `squash`/`fixup` of a group).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `fixup` only: `use` keeps this commit's message (`fixup -C`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixup_message: Option<FixupMessage>,
}

impl PlanCommitEntry {
    /// The entry of `oid` with no subject, message or fixup option.
    pub fn new(oid: impl Into<String>) -> Self {
        Self {
            oid: oid.into(),
            subject: None,
            message: None,
            fixup_message: None,
        }
    }

    /// This entry with `subject`.
    #[must_use]
    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// This entry with `message`.
    #[must_use]
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// One entry of a rebase plan (JSON form, tagged by `action` with git's command names; see
/// [`RebasePlan`](crate::RebasePlan)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum PlanEntry {
    /// `pick`.
    Pick(PlanCommitEntry),
    /// `reword`.
    Reword(PlanCommitEntry),
    /// `edit`.
    Edit(PlanCommitEntry),
    /// `squash`.
    Squash(PlanCommitEntry),
    /// `fixup`.
    Fixup(PlanCommitEntry),
    /// `drop`.
    Drop(PlanCommitEntry),
    /// `exec <command>`.
    Exec {
        /// The command line.
        command: String,
    },
    /// `break`.
    Break,
    /// `label <name>`.
    Label {
        /// The label.
        label: String,
    },
    /// `reset <name>`.
    Reset {
        /// The label.
        label: String,
    },
    /// `merge [-C|-c <original>] <head>...`.
    Merge {
        /// The labelled heads.
        heads: Vec<String>,
        /// The original merge commit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<String>,
        /// A new message (needs `original`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// `update-ref <ref>`.
    UpdateRef {
        /// The full ref name.
        #[serde(rename = "ref")]
        ref_name: String,
    },
}

impl PlanEntry {
    /// The entry replaying `entry` with `action`.
    pub fn commit(action: RebaseCommitAction, entry: PlanCommitEntry) -> Self {
        match action {
            RebaseCommitAction::Pick => Self::Pick(entry),
            RebaseCommitAction::Reword => Self::Reword(entry),
            RebaseCommitAction::Edit => Self::Edit(entry),
            RebaseCommitAction::Squash => Self::Squash(entry),
            RebaseCommitAction::Fixup => Self::Fixup(entry),
            RebaseCommitAction::Drop => Self::Drop(entry),
        }
    }

    /// The action and fields of a commit entry (TS `isCommitEntry`); `None` for the others.
    pub fn as_commit(&self) -> Option<(RebaseCommitAction, &PlanCommitEntry)> {
        match self {
            Self::Pick(e) => Some((RebaseCommitAction::Pick, e)),
            Self::Reword(e) => Some((RebaseCommitAction::Reword, e)),
            Self::Edit(e) => Some((RebaseCommitAction::Edit, e)),
            Self::Squash(e) => Some((RebaseCommitAction::Squash, e)),
            Self::Fixup(e) => Some((RebaseCommitAction::Fixup, e)),
            Self::Drop(e) => Some((RebaseCommitAction::Drop, e)),
            Self::Exec { .. }
            | Self::Break
            | Self::Label { .. }
            | Self::Reset { .. }
            | Self::Merge { .. }
            | Self::UpdateRef { .. } => None,
        }
    }

    /// The git command name of the entry (`pick`, `exec`, `update-ref`, ...).
    pub fn action(&self) -> &'static str {
        match self {
            Self::Pick(_) => "pick",
            Self::Reword(_) => "reword",
            Self::Edit(_) => "edit",
            Self::Squash(_) => "squash",
            Self::Fixup(_) => "fixup",
            Self::Drop(_) => "drop",
            Self::Exec { .. } => "exec",
            Self::Break => "break",
            Self::Label { .. } => "label",
            Self::Reset { .. } => "reset",
            Self::Merge { .. } => "merge",
            Self::UpdateRef { .. } => "update-ref",
        }
    }

    /// The commit id of a commit entry.
    pub fn oid(&self) -> Option<&str> {
        self.as_commit().map(|(_, e)| e.oid.as_str())
    }

    /// The subject of a commit entry.
    pub fn subject(&self) -> Option<&str> {
        self.as_commit().and_then(|(_, e)| e.subject.as_deref())
    }

    /// The replacement message of a commit or merge entry.
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Merge { message, .. } => message.as_deref(),
            other => other.as_commit().and_then(|(_, e)| e.message.as_deref()),
        }
    }
}

/// What a rebase replays and where to (F-087, F-100).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseRange {
    /// Commits of HEAD (or `to`) not in `upstream` are replayed onto it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// Replays onto this commit instead of `upstream` (`--onto`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onto: Option<String>,
    /// Replays only `from..to` (exclusive `from`) onto `onto` or `upstream`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The branch whose commits are replayed (checked out first; default HEAD).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Every commit down to the root (`--root`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<bool>,
}

impl RebaseRange {
    /// The range of the commits not in `upstream`.
    pub fn upstream(upstream: impl Into<String>) -> Self {
        Self {
            upstream: Some(upstream.into()),
            ..Self::default()
        }
    }

    /// Every commit down to the root.
    pub fn root() -> Self {
        Self {
            root: Some(true),
            ..Self::default()
        }
    }

    pub(crate) fn is_root(&self) -> bool {
        self.root == Some(true)
    }
}

/// serde of `rebaseMerges: boolean | 'rebase-cousins'`.
pub(crate) mod rebase_merges_serde {
    use super::{Deserialize, Deserializer, RebaseMerges, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bool(bool),
        Text(String),
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "the signature serde's `with` requires"
    )]
    pub(crate) fn serialize<S: Serializer>(v: &RebaseMerges, s: S) -> Result<S::Ok, S::Error> {
        match v {
            RebaseMerges::Off => s.serialize_bool(false),
            RebaseMerges::On => s.serialize_bool(true),
            RebaseMerges::RebaseCousins => s.serialize_str("rebase-cousins"),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<RebaseMerges, D::Error> {
        match Raw::deserialize(d)? {
            Raw::Bool(false) => Ok(RebaseMerges::Off),
            Raw::Bool(true) => Ok(RebaseMerges::On),
            Raw::Text(t) if t == "rebase-cousins" => Ok(RebaseMerges::RebaseCousins),
            Raw::Text(t) => Err(serde::de::Error::custom(format!(
                "expected a boolean or \"rebase-cousins\", got {t:?}"
            ))),
        }
    }
}

/// `rebase` (F-087, F-088, F-095, F-100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseParams {
    /// See [`RebaseRange::upstream`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// See [`RebaseRange::onto`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onto: Option<String>,
    /// See [`RebaseRange::from`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// See [`RebaseRange::to`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Every commit down to the root (default `false`).
    #[serde(default)]
    pub root: bool,
    /// An interactive todo (absent: a plain rebase).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Vec<PlanEntry>>,
    /// `--rebase-merges` (TS `boolean | 'rebase-cousins'`, default `false`).
    #[serde(default, with = "rebase_merges_serde")]
    pub rebase_merges: RebaseMerges,
    /// `true`/`false`: `--[no-]autostash`; absent: `rebase.autoStash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostash: Option<bool>,
    /// `--update-refs` (default `false`).
    #[serde(default)]
    pub update_refs: bool,
}

impl RebaseParams {
    /// A plain rebase of `range` with every option at its default.
    pub fn of_range(range: &RebaseRange) -> Self {
        Self {
            upstream: range.upstream.clone(),
            onto: range.onto.clone(),
            from: range.from.clone(),
            to: range.to.clone(),
            root: range.is_root(),
            plan: None,
            rebase_merges: RebaseMerges::Off,
            autostash: None,
            update_refs: false,
        }
    }
}

/// `cherryPick` (F-089, F-096).
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per git option, as in the TypeScript parameters"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CherryPickParams {
    /// Commits to apply, in order (full ids, lower-cased by validation).
    pub oids: Vec<String>,
    /// Parent number (1-based) when picking a merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mainline: Option<u32>,
    /// Apply to index and worktree only.
    #[serde(default)]
    pub no_commit: bool,
    /// Append "(cherry picked from commit …)".
    #[serde(default)]
    pub record_origin: bool,
    /// Allow commits that were empty originally.
    #[serde(default)]
    pub allow_empty: bool,
    /// Keep commits that become empty.
    #[serde(default)]
    pub keep_redundant: bool,
}

impl CherryPickParams {
    /// Picks `oids` with every option off.
    pub fn new(oids: Vec<String>) -> Self {
        Self {
            oids,
            mainline: None,
            no_commit: false,
            record_origin: false,
            allow_empty: false,
            keep_redundant: false,
        }
    }
}

/// `rewrite.continue` / `rewrite.skip` / `rewrite.abort` (F-087, F-090).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencerParams {
    /// The operation the caller saw (the banner): the command refuses (`Stale`) when another one
    /// is in progress now. Absent: whatever is in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<OperationKind>,
}

/// `conflict.takeSide` (F-091).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeSideParams {
    /// Repository-relative paths.
    pub paths: Vec<String>,
    /// The side to take.
    pub side: ConflictSide,
}

/// The new content of a conflicted path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ResolvedContent {
    /// The merged text (UTF-8, line endings as given).
    Text {
        /// The text.
        text: String,
    },
    /// The path is deleted.
    Delete,
}

/// `conflict.resolve` (F-092, F-093): writes the merged result and marks the path resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveParams {
    /// Repository-relative path.
    pub path: String,
    /// The new content.
    pub content: ResolvedContent,
}

/// `conflict.markResolved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkResolvedParams {
    /// Repository-relative paths.
    pub paths: Vec<String>,
}

/// Gitflow branch kinds (F-069).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitflowKind {
    /// `feature/`.
    Feature,
    /// `bugfix/`.
    Bugfix,
    /// `release/`.
    Release,
    /// `hotfix/`.
    Hotfix,
    /// `support/`.
    Support,
}

impl GitflowKind {
    /// The TS string (`feature`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Bugfix => "bugfix",
            Self::Release => "release",
            Self::Hotfix => "hotfix",
            Self::Support => "support",
        }
    }
}

/// The branch name prefix of every gitflow kind (TS `Record<GitflowKind, string>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitflowPrefixes {
    /// `feature`.
    pub feature: String,
    /// `bugfix`.
    pub bugfix: String,
    /// `release`.
    pub release: String,
    /// `hotfix`.
    pub hotfix: String,
    /// `support`.
    pub support: String,
}

impl GitflowPrefixes {
    /// The prefix of `kind`.
    pub fn get(&self, kind: GitflowKind) -> &str {
        match kind {
            GitflowKind::Feature => &self.feature,
            GitflowKind::Bugfix => &self.bugfix,
            GitflowKind::Release => &self.release,
            GitflowKind::Hotfix => &self.hotfix,
            GitflowKind::Support => &self.support,
        }
    }

    /// Sets the prefix of `kind`.
    pub fn set(&mut self, kind: GitflowKind, prefix: impl Into<String>) {
        let slot = match kind {
            GitflowKind::Feature => &mut self.feature,
            GitflowKind::Bugfix => &mut self.bugfix,
            GitflowKind::Release => &mut self.release,
            GitflowKind::Hotfix => &mut self.hotfix,
            GitflowKind::Support => &mut self.support,
        };
        *slot = prefix.into();
    }
}

impl Default for GitflowPrefixes {
    /// The git-flow AVH defaults (`feature/`, `bugfix/`, ...).
    fn default() -> Self {
        Self {
            feature: "feature/".to_owned(),
            bugfix: "bugfix/".to_owned(),
            release: "release/".to_owned(),
            hotfix: "hotfix/".to_owned(),
            support: "support/".to_owned(),
        }
    }
}

/// Gitflow configuration (`gitflow.*`, compatible with git-flow AVH).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitflowConfig {
    /// The production branch (short name).
    pub main: String,
    /// The integration branch (short name).
    pub develop: String,
    /// Branch prefixes per kind.
    pub prefixes: GitflowPrefixes,
    /// Prefix of version tags (`v`).
    pub version_tag_prefix: String,
}

/// `gitflow.init`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitflowInitParams {
    /// The configuration to write.
    pub config: GitflowConfig,
}

/// `gitflow.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitflowStartParams {
    /// The kind.
    pub kind: GitflowKind,
    /// The name after the prefix.
    pub name: String,
    /// Start point (default: develop for feature/bugfix/release, main for hotfix/support).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// `gitflow.finish` (`kind` is never `support`; validation refuses it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitflowFinishParams {
    /// The kind (`feature`, `bugfix`, `release` or `hotfix`).
    pub kind: GitflowKind,
    /// The name after the prefix.
    pub name: String,
    /// Tag message for release/hotfix (a lightweight tag when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_message: Option<String>,
    /// Keep the finished branch.
    #[serde(default)]
    pub keep_branch: bool,
    /// Feature/bugfix: rebase onto develop before merging.
    #[serde(default)]
    pub rebase: bool,
}

/// HEAD as recorded in a result: the branch it is on (`None`, JSON `null`: detached) and its
/// commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RewriteHead {
    /// The branch (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    /// The commit.
    pub oid: Option<String>,
}

/// A ref that a command moved, created (`before: null`) or deleted (`after: null`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RewriteRefChange {
    /// The full ref name (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Its value before.
    pub before: Option<String>,
    /// Its value after.
    pub after: Option<String>,
}

/// A conflicted path (JSON form of the port's entry).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConflictSummary {
    /// The path.
    pub path: String,
    /// The `git status` classification.
    pub kind: ConflictKind,
    /// The object kind (TS `type`).
    #[serde(rename = "type")]
    pub entry_type: ConflictEntryType,
}

/// How a rewrite command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewriteStatus {
    /// A rebase or cherry-pick ran every step.
    Completed,
    /// HEAD's branch moved to the source.
    FastForward,
    /// A merge commit was made.
    Merged,
    /// Nothing to do.
    UpToDate,
    /// A squash merge staged the changes.
    Squashed,
    /// The command stopped part-way.
    Stopped,
}

/// An operation kind or `none` (TS `OperationKind | 'none'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewriteOperation {
    /// Nothing in progress.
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

impl RewriteOperation {
    /// The operation of `state`.
    pub fn of(state: &RepositoryOperationState) -> Self {
        match state {
            RepositoryOperationState::None => Self::None,
            RepositoryOperationState::Merge { .. } => Self::Merge,
            RepositoryOperationState::Rebase { .. } => Self::Rebase,
            RepositoryOperationState::CherryPick { .. } => Self::CherryPick,
            RepositoryOperationState::Revert { .. } => Self::Revert,
            RepositoryOperationState::Bisect => Self::Bisect,
        }
    }

    /// The TS string (`none`, `merge`, `cherryPick`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherryPick",
            Self::Revert => "revert",
            Self::Bisect => "bisect",
        }
    }
}

/// What an operation moves when it concludes (a branch, or detached HEAD when `ref` is `null`)
/// and its value before.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RewriteTarget {
    /// The branch (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    /// Its commit before the command.
    pub before: String,
}

/// The index a staging-only command left (`null` when it has unmerged paths).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StagedIndex {
    /// The index tree.
    pub index: Option<String>,
}

/// Result of the commands that move HEAD's branch (merge, rebase, cherry-pick, fast-forward,
/// squash merge): how they ended and what they changed, recorded for undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteOutcome {
    /// How the command ended.
    pub status: RewriteStatus,
    /// Why it stopped (`status: stopped`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StopReason>,
    /// The operation left in progress (`status: stopped`; `none` for a squash merge).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<RewriteOperation>,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictSummary>,
    /// With autostash: whether the stashed changes came back cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostash: Option<AutostashOutcome>,
    /// HEAD before the command.
    pub pre: RewriteHead,
    /// HEAD when the command returned.
    pub post: RewriteHead,
    /// What the operation moves when it concludes and its value before.
    pub target: RewriteTarget,
    /// Every local branch and tag that changed during the command.
    pub refs: Vec<RewriteRefChange>,
    /// The index tree before the command (`null` when it had unmerged paths), restored by undo.
    pub index_before: Option<String>,
    /// Present for commands that only stage (squash merge, cherry-pick without commit): the
    /// index tree they left, checked again by undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<StagedIndex>,
}

/// Result of `cherryPick`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CherryPickResult {
    /// The common outcome (flattened, as TS `extends RewriteOutcome`).
    #[serde(flatten)]
    pub outcome: RewriteOutcome,
    /// The number of commits asked for.
    pub picked: u32,
}

/// How `rewrite.continue` and `rewrite.skip` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SequenceStatus {
    /// The operation finished.
    Completed,
    /// Nothing was left to do.
    UpToDate,
    /// It stopped again.
    Stopped,
}

/// Result of `rewrite.continue` and `rewrite.skip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceResult {
    /// How it ended.
    pub status: SequenceStatus,
    /// Why it stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StopReason>,
    /// The operation still in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<RewriteOperation>,
    /// Conflicted paths.
    pub conflicts: Vec<ConflictSummary>,
    /// HEAD.
    pub head: Option<String>,
}

/// Result of `rewrite.abort`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbortResult {
    /// The operation that was aborted.
    pub aborted: OperationKind,
    /// HEAD afterwards.
    pub head: Option<String>,
}

/// Result of `conflict.markResolved` / `conflict.takeSide` / `conflict.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedResult {
    /// The paths resolved.
    pub paths: Vec<String>,
    /// Conflicted paths left afterwards.
    pub remaining: u32,
}

/// Result of `gitflow.init`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitflowInitResult {
    /// Local configuration values before (`null`: unset), restored by undo.
    pub previous: BTreeMap<String, Option<String>>,
    /// The branches created.
    pub created: Vec<RewriteRefChange>,
}

/// Result of `gitflow.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitflowStartResult {
    /// The created branch (full ref name).
    pub branch: String,
    /// Its commit.
    pub oid: String,
    /// HEAD before.
    pub pre: RewriteHead,
}

/// Result of `gitflow.finish`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitflowFinishResult {
    /// The finished branch (full ref name).
    pub branch: String,
    /// Branches the finished branch was merged into, in order.
    pub merged_into: Vec<String>,
    /// The version tag created (release/hotfix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// HEAD before.
    pub pre: RewriteHead,
    /// HEAD after.
    pub post: RewriteHead,
    /// Every local branch and tag that changed.
    pub refs: Vec<RewriteRefChange>,
}

//! The result and event schemas of the rewrite group (the result half of `schemas.ts`): plain
//! records with the TS field names (rust-coding-standards.md §14.3). Enumerations reuse the
//! application and domain enums, whose serde strings are the TS ones; ids, refs and paths are
//! plain strings. Results are not validated at run time (§14.4).

use std::collections::BTreeMap;

use gitaverse_api::MessageDto;
use gitaverse_application::{
    OperationKind, RewriteOperation, RewriteStatus, SequenceStatus, WarningDetail,
};
use gitaverse_domain::{ConflictKind, EolStyle};
use gitaverse_patch::ConflictStyle;
use gitaverse_ports::{AutostashOutcome, ConflictEntryType, StopReason};
use serde::{Deserialize, Serialize};

use crate::params::{PlanEntryDto, RebaseRangeDto};

/// A warning of a command (TS `WarningDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarningDto {
    /// The warning code (`published`, ...).
    pub code: String,
    /// The message (fallback redacted).
    pub message: MessageDto,
    /// Scalar details (strings, numbers, booleans).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "gitaverse_api::wire::opt_keyed"
    )]
    pub details: Option<BTreeMap<String, WarningDetail>>,
}

/// What a command answers: the operation id, its typed value, warnings and the journal entry
/// (TS `commandResultOf(value)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResultDto<V> {
    /// The operation id (the request's correlation id).
    pub op_id: String,
    /// The command's value.
    pub value: V,
    /// Warnings.
    pub warnings: Vec<WarningDto>,
    /// The undo journal entry, when one was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
}

/// The state of the operation in progress (TS `OperationStateDto`).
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
        /// The commits being merged.
        heads: Vec<String>,
    },
    /// A rebase.
    Rebase {
        /// Interactive rebase.
        interactive: bool,
        /// The new base.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        onto: Option<String>,
        /// The branch being rebased (redacted).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_name: Option<String>,
        /// The step being applied.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u32>,
        /// The number of steps.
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
    /// A bisect session.
    Bisect,
}

/// One stage of a conflicted path (mode and blob).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageInfoDto {
    /// The file mode (`100644`).
    pub mode: String,
    /// The blob id.
    pub oid: String,
}

/// A conflicted path with its stages (TS `ConflictEntryDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictEntryDto {
    /// The repository-relative path.
    pub path: String,
    /// The path was not valid UTF-8 and was decoded lossily.
    pub path_lossy: bool,
    /// The `git status` classification.
    pub kind: ConflictKind,
    /// The object kind (TS `type`).
    #[serde(rename = "type")]
    pub entry_type: ConflictEntryType,
    /// The base stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<StageInfoDto>,
    /// Our stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours: Option<StageInfoDto>,
    /// Their stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<StageInfoDto>,
}

/// A conflicted path of a stopped command (TS `conflictSummarySchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictSummaryDto {
    /// The path.
    pub path: String,
    /// The `git status` classification.
    pub kind: ConflictKind,
    /// The object kind (TS `type`).
    #[serde(rename = "type")]
    pub entry_type: ConflictEntryType,
}

/// The side names of an operation (redacted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidesDto {
    /// Current: the branch (or commit) changes are applied to.
    pub ours: String,
    /// Incoming: the branch or commit being merged, replayed or picked (`""` when unknown).
    pub theirs: String,
}

/// Rebase progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressDto {
    /// The step being applied (1-based).
    pub current: u32,
    /// The number of steps.
    pub total: u32,
}

/// Which banner actions apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BannerActionsDto {
    /// Continue (TS `continue`).
    #[serde(rename = "continue")]
    pub continue_operation: bool,
    /// Skip.
    pub skip: bool,
    /// Abort.
    pub abort: bool,
}

/// The in-progress banner (TS `BannerDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BannerDto {
    /// The operation state.
    pub operation: OperationStateDto,
    /// Its kind (`none` when nothing is in progress).
    pub kind: RewriteOperation,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictEntryDto>,
    /// Where a rebase stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<String>,
    /// Rebase progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ProgressDto>,
    /// Remaining todo lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u32>,
    /// The side names.
    pub sides: SidesDto,
    /// The actions that apply.
    pub actions: BannerActionsDto,
}

/// HEAD as recorded in a result: its branch (`null`: detached) and commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadDto {
    /// The branch (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    /// The commit.
    pub oid: Option<String>,
}

/// A ref a command moved, created (`before: null`) or deleted (`after: null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefChangeDto {
    /// The full ref name (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Its value before.
    pub before: Option<String>,
    /// Its value after.
    pub after: Option<String>,
}

/// What an operation moves when it concludes and its value before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetDto {
    /// The branch (TS `ref`; `null`: detached HEAD).
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    /// Its commit before the command.
    pub before: String,
}

/// The index a staging-only command left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedDto {
    /// The index tree (`null` with unmerged paths).
    pub index: Option<String>,
}

/// How a merge, rebase, cherry-pick, fast-forward or squash merge ended (TS
/// `RewriteOutcomeDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteOutcomeDto {
    /// How the command ended.
    pub status: RewriteStatus,
    /// Why it stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StopReason>,
    /// The operation left in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<RewriteOperation>,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictSummaryDto>,
    /// Whether autostashed changes came back cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostash: Option<AutostashOutcome>,
    /// HEAD before.
    pub pre: HeadDto,
    /// HEAD after.
    pub post: HeadDto,
    /// What the operation moves and its value before.
    pub target: TargetDto,
    /// Every local branch and tag that changed.
    pub refs: Vec<RefChangeDto>,
    /// The index tree before the command.
    pub index_before: Option<String>,
    /// The index a staging-only command left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<StagedDto>,
}

/// The outcome of `cherryPick.run` (TS `CherryPickResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CherryPickResultDto {
    /// The common outcome (flattened, as TS spreads it).
    #[serde(flatten)]
    pub outcome: RewriteOutcomeDto,
    /// The number of commits asked for.
    pub picked: u32,
}

/// How `operation.continue` and `operation.skip` ended (TS `SequenceResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceResultDto {
    /// How it ended.
    pub status: SequenceStatus,
    /// Why it stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StopReason>,
    /// The operation still in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<RewriteOperation>,
    /// Conflicted paths.
    pub conflicts: Vec<ConflictSummaryDto>,
    /// HEAD.
    pub head: Option<String>,
}

/// What `operation.abort` aborted (TS `AbortResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbortResultDto {
    /// The aborted operation.
    pub aborted: OperationKind,
    /// HEAD afterwards.
    pub head: Option<String>,
}

/// The paths a resolution resolved and how many remain (TS `ResolvedResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedResultDto {
    /// The paths resolved.
    pub paths: Vec<String>,
    /// Conflicted paths left.
    pub remaining: u32,
}

/// A rebase or cherry-pick plan (TS `PlanDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDto {
    /// The entries.
    pub entries: Vec<PlanEntryDto>,
    /// The git todo of the entries.
    pub todo: String,
    /// The range the plan applies to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<RebaseRangeDto>,
    /// The plan is the unchanged list of `pick`s of its range (running it is a plain rebase).
    pub plain: bool,
}

/// A marker label of a side (TS `labelSchema`; texts redacted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideLabelDto {
    /// What the label names (`head`, `ref`, `commit`, `parent-of`, `other`, `none`).
    pub kind: String,
    /// The label as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// `HEAD` or the ref name (TS `ref`).
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// Abbreviated commit id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Commit subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// File path suffix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Text to show for the side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// The labels of the three sides of a parsed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideLabelsDto {
    /// Current.
    pub ours: SideLabelDto,
    /// Common ancestor (`diff3`/`zdiff3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<SideLabelDto>,
    /// Incoming.
    pub theirs: SideLabelDto,
}

/// The marker labels of one conflict region, as written in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictLabelsDto {
    /// After `<<<<<<<`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours: Option<String>,
    /// After `|||||||`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// After `>>>>>>>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<String>,
}

/// A segment of a parsed conflicted file: text outside the markers, or a conflict region
/// (file contents travel verbatim).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConflictSegmentDto {
    /// Text outside the markers.
    Context {
        /// First line (0-based).
        start_line: usize,
        /// The text, line endings included.
        text: String,
    },
    /// A conflict region.
    Conflict {
        /// The region's index among the regions.
        index: usize,
        /// The line of the opening marker (0-based).
        start_line: usize,
        /// The line after the closing marker.
        end_line: usize,
        /// Our text.
        ours: String,
        /// The base text (`diff3`/`zdiff3`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        /// Their text.
        theirs: String,
        /// The marker labels.
        labels: ConflictLabelsDto,
    },
}

/// A conflicted text file parsed into regions (TS `ConflictFileViewDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictFileViewDto {
    /// The repository-relative path.
    pub path: String,
    /// The marker style.
    pub style: ConflictStyle,
    /// The marker length.
    pub marker_size: usize,
    /// The line-ending style.
    pub eol: EolStyle,
    /// The segments, in file order.
    pub segments: Vec<ConflictSegmentDto>,
    /// The side labels, named after the operation's branches.
    pub sides: SideLabelsDto,
}

/// The content of one stage (TS `StageContentDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageContentDto {
    /// The file mode.
    pub mode: String,
    /// The blob id.
    pub oid: String,
    /// The blob size.
    pub size: u64,
    /// Only a prefix was read.
    pub truncated: bool,
    /// UTF-8 text, or `null` when the content is binary, not valid UTF-8 or a submodule.
    pub text: Option<String>,
}

/// The stages of a conflicted path with their contents (TS `ConflictStagesDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictStagesDto {
    /// The path.
    pub path: String,
    /// The `git status` classification.
    pub kind: ConflictKind,
    /// The object kind (TS `type`).
    #[serde(rename = "type")]
    pub entry_type: ConflictEntryType,
    /// The base stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<StageContentDto>,
    /// Our stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours: Option<StageContentDto>,
    /// Their stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<StageContentDto>,
}

/// A message of `merge-tree` (redacted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeMessageDto {
    /// The paths it concerns.
    pub paths: Vec<String>,
    /// Its type (`CONFLICT (contents)`, ...; TS `type`).
    #[serde(rename = "type")]
    pub message_type: String,
    /// The text.
    pub message: String,
}

/// The merge computed by `merge-tree`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergePreviewDto {
    /// The merged tree.
    pub tree: String,
    /// No conflicts.
    pub clean: bool,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictEntryDto>,
    /// The messages.
    pub messages: Vec<MergeMessageDto>,
}

/// What merging `theirs` into `ours` would do (TS `MergeAnalysisDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeAnalysisDto {
    /// The receiving commit.
    pub ours: String,
    /// The merged commit.
    pub theirs: String,
    /// `null` for unrelated histories.
    pub merge_base: Option<String>,
    /// Already merged.
    pub up_to_date: bool,
    /// `ours` is an ancestor of `theirs`.
    pub fast_forward: bool,
    /// The merge computed by `merge-tree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<MergePreviewDto>,
}

/// `merge.squashMessage`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeSquashMessageResult {
    /// The suggested message.
    pub message: String,
}

/// `conflicts.list`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictsListResult {
    /// The operation in progress.
    pub operation: OperationStateDto,
    /// The conflicted paths.
    pub entries: Vec<ConflictEntryDto>,
    /// The side names (redacted).
    pub sides: SidesDto,
}

/// `conflicts.launchTool`'s result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictsLaunchToolResult {
    /// The tool's exit code (`null` when it was killed by a signal).
    pub exit_code: Option<i32>,
    /// The path is resolved afterwards.
    pub resolved: bool,
}

/// The payload of `operation.changed`: the banner of a repository changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationChangedPayload {
    /// The repository.
    pub repo_id: String,
    /// Its banner (`kind: none` when the operation ended).
    pub banner: BannerDto,
}

/// The value of the commands that move HEAD's branch.
pub type RewriteCommandResultDto = CommandResultDto<RewriteOutcomeDto>;

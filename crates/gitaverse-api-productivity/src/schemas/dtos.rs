//! Results of the productivity methods and payloads of its events (the `result` and event
//! schemas of `schemas.ts`), under their TS names. Plain records: `String` where TS carries a
//! plain string, the application enums where TS lists the same strings.

use std::collections::BTreeMap;

use gitaverse_api::{ErrorDto, JsonValue, MessageDto, wire};
use gitaverse_application::{
    BulkAction, BulkItemStatus, BulkProgressState, DeliveryRoute, ExternalChange, InboxSource,
    NotificationPosition, NotificationSeverity, ProfileAvatar, ProfileChangeKind, ProfileIdentity,
    ProfileIntegration, SearchKind, SettingOrigin, SettingsChangeScope, SuppressionReason,
    TerminalCloseReason, TerminalState, WipOperation, WorkspaceChangeReason, WorkspaceKind,
};
use gitaverse_domain::{EolStyle, HeadKind, TextEncodingName};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{HostedIssueState, HostedPrState, HostedReviewState};
use serde::{Deserialize, Serialize};

/// An error of one item of a partial result (a failed repository, a failed provider): the
/// code and the redacted message, without details (TS `ItemErrorDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemErrorDto {
    /// The error code.
    pub code: ErrorCode,
    /// The redacted message.
    pub message: MessageDto,
}

// --- blame ------------------------------------------------------------------------------------

/// An author or committer of a blame hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureDto {
    /// Display name.
    pub name: String,
    /// E-mail address.
    pub email: String,
    /// Unix seconds.
    pub time: i64,
    /// UTC offset in minutes.
    pub offset_minutes: i32,
}

/// The parent version of the file a blamed commit changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlamePreviousDto {
    /// The parent commit.
    pub oid: String,
    /// The file's name in that commit.
    pub path: String,
}

/// A run of consecutive lines attributed to one commit (TS `BlameHunkDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameHunkDto {
    /// The commit.
    pub oid: String,
    /// 1-based first line in the blamed file.
    pub final_start: u32,
    /// Lines of the hunk.
    pub line_count: u32,
    /// 1-based first line in the file at `oid`.
    pub orig_start: u32,
    /// The file's name at `oid`.
    pub path: String,
    /// Author of `oid`.
    pub author: SignatureDto,
    /// Committer of `oid`.
    pub committer: SignatureDto,
    /// Subject line of the commit.
    pub summary: String,
    /// The parent version the commit changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<BlamePreviousDto>,
    /// History ended here.
    pub boundary: bool,
    /// The line texts; absent when the request set `lines: false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
}

/// The result of `blame.file` (TS `BlameResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameResultDto {
    /// The requested path.
    pub path: String,
    /// The requested revision.
    pub rev: String,
    /// The hunks in file order.
    pub hunks: Vec<BlameHunkDto>,
    /// Lines covered by `hunks`.
    pub line_count: u64,
    /// The list was cut at `maxLines`; `line_count` counts what was kept.
    pub truncated: bool,
}

// --- search -----------------------------------------------------------------------------------

/// A search hit (TS `SearchHitDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHitDto {
    /// What the entry is.
    pub kind: SearchKind,
    /// Stable identity (a ref name, a path, a setting key).
    pub id: String,
    /// What is shown.
    pub label: String,
    /// Secondary text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The repository of a repository-scoped entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// Higher is better.
    pub score: i32,
    /// Matched UTF-16 ranges of the label.
    pub ranges: Vec<[usize; 2]>,
}

/// The result of `search.query`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQueryResult {
    /// The hits, best first.
    pub hits: Vec<SearchHitDto>,
}

/// A provider that failed during `search.rebuild`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderFailureDto {
    /// The provider's name.
    pub provider: String,
    /// Its failure.
    pub error: ItemErrorDto,
}

/// The result of `search.rebuild`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchRebuildResult {
    /// Entries of the refreshed providers.
    pub entries: u64,
    /// The providers that failed.
    pub failures: Vec<ProviderFailureDto>,
}

/// One spelling of an author.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityDto {
    /// The name.
    pub name: String,
    /// The e-mail address.
    pub email: String,
}

/// One person with every spelling merged (TS `AuthorGroupDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorGroupDto {
    /// Stable id of the group.
    pub key: String,
    /// Display name.
    pub name: String,
    /// Distinct e-mail addresses, lower-cased.
    pub emails: Vec<String>,
    /// Every spelling seen.
    pub identities: Vec<IdentityDto>,
    /// Commits of the group.
    pub commits: u64,
    /// Author time of the newest commit (Unix seconds).
    pub last_time: i64,
    /// `--author` patterns selecting the group's commits.
    pub filter: Vec<String>,
}

/// The result of `authors.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorsListResult {
    /// The groups.
    pub groups: Vec<AuthorGroupDto>,
    /// The last load stopped at the commit limit.
    pub truncated: bool,
}

// --- settings ---------------------------------------------------------------------------------

/// A setting's effective value and where it came from (TS `SettingEntryDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingEntryDto {
    /// The key.
    pub key: String,
    /// The value.
    pub value: JsonValue,
    /// Its scope.
    pub origin: SettingOrigin,
}

/// The result of `settings.getAll`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsGetAllResult {
    /// Every catalogue key once, in catalogue order.
    pub settings: Vec<SettingEntryDto>,
}

/// A catalogue entry: default and scopes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingDefinitionDto {
    /// The key.
    pub key: String,
    /// The default value.
    pub default: JsonValue,
    /// A profile may override it.
    pub profile: bool,
    /// A repository may override it.
    pub repo: bool,
}

/// The result of `settings.definitions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsDefinitionsResult {
    /// The catalogue, in catalogue order.
    pub definitions: Vec<SettingDefinitionDto>,
}

/// Default or user binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeybindingSourceDto {
    /// A default binding.
    Default,
    /// A user binding.
    User,
}

/// One active or overridden binding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeybindingDto {
    /// Normalised chord sequence.
    pub chord: String,
    /// Command id.
    pub command: String,
    /// `when` clause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Command arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<JsonValue>,
    /// Default or user.
    pub source: KeybindingSourceDto,
}

/// Duplicate or prefix conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeybindingConflictKindDto {
    /// The same chord sequence.
    Duplicate,
    /// One sequence starts another.
    Prefix,
}

/// Two active bindings that cannot both fire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingConflictDto {
    /// The (shorter) chord sequence.
    pub chord: String,
    /// The shared `when` clause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Duplicate or prefix.
    pub kind: KeybindingConflictKindDto,
    /// The commands involved.
    pub commands: Vec<String>,
    /// For a prefix: the longer sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<String>,
}

/// A user entry that could not be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingIssueDto {
    /// Index in the user list.
    pub index: u64,
    /// Why it was skipped.
    pub reason: String,
}

/// Defaults plus user entries (TS `KeybindingResolutionDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeybindingResolutionDto {
    /// The active bindings.
    pub bindings: Vec<KeybindingDto>,
    /// Default bindings replaced or removed.
    pub overridden: Vec<KeybindingDto>,
    /// Conflicts among the active bindings.
    pub conflicts: Vec<KeybindingConflictDto>,
    /// Skipped user entries.
    pub issues: Vec<KeybindingIssueDto>,
}

/// The result of `keybindings.export`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingsExportResult {
    /// The user entries as a JSONC document.
    pub text: String,
}

/// One entry of `themes.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeSummaryDto {
    /// Theme id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Built-in or custom.
    pub builtin: bool,
}

/// The result of `themes.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemesListResult {
    /// Every selectable theme, built-ins first.
    pub themes: Vec<ThemeSummaryDto>,
}

/// A resolved theme (TS `ThemeDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeDto {
    /// Theme id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The built-in palette it extends.
    pub base: String,
    /// Built-in or custom.
    pub builtin: bool,
    /// Every CSS variable and its colour.
    #[serde(with = "wire::keyed")]
    pub colors: BTreeMap<String, String>,
}

// --- profiles ---------------------------------------------------------------------------------

/// A profile without credentials or tabs (TS `ProfileDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDto {
    /// Slug id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The git identity.
    pub identity: ProfileIdentity,
    /// The avatar.
    pub avatar: ProfileAvatar,
    /// Connected account references.
    pub integrations: Vec<ProfileIntegration>,
    /// Setting overrides.
    #[serde(with = "wire::keyed")]
    pub preferences: BTreeMap<String, JsonValue>,
    /// Number of tabs saved with the profile (the tabs belong to `appstate`).
    pub tab_count: u64,
    /// Sync the identity to the global git config while active.
    pub gitconfig_sync: bool,
    /// Creation time, Unix milliseconds.
    pub created_at: u64,
    /// Last change, Unix milliseconds.
    pub updated_at: u64,
}

/// The result of `profiles.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesListResult {
    /// The active profile, if any.
    pub active_id: Option<String>,
    /// Every profile.
    pub profiles: Vec<ProfileDto>,
}

// --- workspaces -------------------------------------------------------------------------------

/// A repository of a workspace (TS `WorkspaceRepoDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRepoDto {
    /// The record id.
    pub id: String,
    /// The path.
    pub path: String,
    /// The display name set by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// The alias, else the folder name.
    pub name: String,
    /// Shown among the favourites.
    pub favourite: bool,
    /// Set when the listing checked the file system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<bool>,
}

/// A workspace (TS `WorkspaceDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDto {
    /// The id.
    pub id: String,
    /// The name.
    pub name: String,
    /// Manual, folder or `.code-workspace`.
    pub kind: WorkspaceKind,
    /// The synced folder or file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Hidden from the list.
    pub hidden: bool,
    /// Shown among the favourites.
    pub favourite: bool,
    /// Display order.
    pub order: u64,
    /// The repositories.
    pub repos: Vec<WorkspaceRepoDto>,
    /// Repositories removed by hand from a synced workspace.
    pub excluded: Vec<String>,
    /// Unix milliseconds.
    pub created_at: u64,
    /// Last sync, Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<u64>,
}

/// The result of `workspaces.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacesListResult {
    /// The workspaces, in display order.
    pub workspaces: Vec<WorkspaceDto>,
}

/// An entry a synced workspace could not take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSkippedDto {
    /// The entry or path.
    pub path: String,
    /// Why.
    pub reason: String,
}

/// What a sync or import did (TS `SyncResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncResultDto {
    /// The workspace afterwards.
    pub workspace: WorkspaceDto,
    /// The workspace did not exist before.
    pub created: bool,
    /// Repositories newly listed.
    pub added: u64,
    /// Repositories no longer listed.
    pub removed: u64,
    /// Entries left out.
    pub skipped: Vec<SyncSkippedDto>,
    /// The scan stopped at a limit.
    pub truncated: bool,
}

/// A repository whose folder is gone, with the workspaces listing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingRepoDto {
    /// The repository (`missing: true`).
    pub repo: WorkspaceRepoDto,
    /// Names of the workspaces that list it.
    pub workspaces: Vec<String>,
}

/// The result of `workspaces.missing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacesMissingResult {
    /// The missing repositories.
    pub missing: Vec<MissingRepoDto>,
}

/// The result for one repository of a bulk run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkItemDto {
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// What happened.
    pub status: BulkItemStatus,
    /// Why it was skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ItemErrorDto>,
    /// The pull status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Refs the fetch changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates: Option<u64>,
    /// The session of `open`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// How long the repository took.
    pub duration_ms: u64,
}

/// The tally of a bulk run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkSummaryDto {
    /// Done.
    pub ok: u64,
    /// Failed.
    pub failed: u64,
    /// Skipped.
    pub skipped: u64,
    /// Cancelled.
    pub cancelled: u64,
    /// Pulls that stopped on conflicts.
    pub conflicts: u64,
}

/// The result of a bulk run (TS `BulkResultDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkResultDto {
    /// The action.
    pub action: BulkAction,
    /// The workspace.
    pub workspace_id: String,
    /// One item per selected repository.
    pub items: Vec<BulkItemDto>,
    /// The tally.
    pub summary: BulkSummaryDto,
    /// The run was cancelled.
    pub cancelled: bool,
}

/// Ahead/behind counts of a branch with an upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamDto {
    /// Commits the upstream lacks.
    pub ahead: u32,
    /// Commits the branch lacks.
    pub behind: u32,
}

/// Status counts of one repository (TS `WipRepoDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipRepoDto {
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// Its display name.
    pub name: String,
    /// `branch`, `detached` or `unborn`.
    pub head: HeadKind,
    /// Short branch name (`null` when detached or unborn without a name).
    pub branch: Option<String>,
    /// Ahead/behind counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamDto>,
    /// Paths with staged changes.
    pub staged: u64,
    /// Paths with unstaged changes.
    pub unstaged: u64,
    /// Untracked paths.
    pub untracked: u64,
    /// Conflicted paths.
    pub conflicted: u64,
    /// Changed paths in total.
    pub changed: u64,
    /// The listing was cut at the engine's limit.
    pub truncated: bool,
    /// Stash entries.
    pub stash_count: u32,
    /// An operation in progress.
    pub operation: WipOperation,
    /// Uncommitted changes or an unfinished operation.
    pub dirty: bool,
}

/// The fields every inbox item has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxItemBaseDto {
    /// Stable id.
    pub id: String,
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub repo_path: String,
    /// Its display name.
    pub repo_name: String,
    /// The title.
    pub title: String,
    /// Unix seconds; `null` for work in progress.
    pub updated_at: Option<i64>,
    /// The web page (redacted); `null` for work in progress.
    pub web_url: Option<String>,
}

/// A pull request item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxPullRequestDto {
    /// The number.
    pub number: u64,
    /// Open, closed or merged.
    pub state: HostedPrState,
    /// A draft.
    pub draft: bool,
    /// The author's login.
    pub author: String,
    /// The head branch.
    pub head_branch: String,
    /// The base branch.
    pub base_branch: String,
    /// The review state.
    pub review_state: HostedReviewState,
    /// Mergeable, when known.
    pub mergeable: Option<bool>,
    /// Labels.
    pub labels: Vec<String>,
}

/// An issue item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxIssueDto {
    /// The number.
    pub number: u64,
    /// The tracker key.
    pub key: String,
    /// Open or closed.
    pub state: HostedIssueState,
    /// The author's login.
    pub author: String,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignee logins.
    pub assignees: Vec<String>,
}

/// A work-in-progress item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxWipDto {
    /// The WIP row.
    pub wip: WipRepoDto,
}

/// The kind-specific part of an inbox item, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InboxDetailDto {
    /// A pull request.
    Pr(InboxPullRequestDto),
    /// An issue.
    Issue(InboxIssueDto),
    /// Work in progress.
    Wip(InboxWipDto),
}

/// An inbox item (TS `InboxItemDto`, a discriminated union on `kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItemDto {
    /// The common fields.
    #[serde(flatten)]
    pub base: InboxItemBaseDto,
    /// The kind and its fields.
    #[serde(flatten)]
    pub detail: InboxDetailDto,
}

/// A source of a repository left out of the inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxSkippedDto {
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// The source.
    pub source: InboxSource,
    /// Why.
    pub reason: String,
}

/// A source that failed for one repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxFailureDto {
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// The source.
    pub source: InboxSource,
    /// The redacted error.
    pub error: ItemErrorDto,
}

/// Matching items per kind before the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxCountsDto {
    /// Pull requests.
    pub pr: u64,
    /// Issues.
    pub issue: u64,
    /// Work in progress.
    pub wip: u64,
}

/// The inbox (TS `InboxResultDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboxResultDto {
    /// The items.
    pub items: Vec<InboxItemDto>,
    /// Sources left out.
    pub skipped: Vec<InboxSkippedDto>,
    /// Sources that failed.
    pub failures: Vec<InboxFailureDto>,
    /// Matching items per kind.
    pub counts: InboxCountsDto,
    /// More items matched than the limit.
    pub truncated: bool,
}

/// A repository left out of the WIP report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipSkippedDto {
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// Why.
    pub reason: String,
}

/// A repository whose status could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipFailureDto {
    /// The repository record.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// The redacted error.
    pub error: ItemErrorDto,
}

/// The WIP report of a workspace (TS `WipReportDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WipReportDto {
    /// The dirty (or every) repositories.
    pub repos: Vec<WipRepoDto>,
    /// Missing and bare repositories.
    pub skipped: Vec<WipSkippedDto>,
    /// Repositories whose status could not be read.
    pub failures: Vec<WipFailureDto>,
    /// Repositories examined.
    pub examined: u64,
}

// --- repositories in a folder (F-195, Rust addition) -------------------------------------------

/// One repository found below a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRepoDto {
    /// The repository's path (a link stays a link).
    pub path: String,
    /// The path relative to the scanned folder, with `/` separators.
    pub rel: String,
    /// `repository`, `linkedWorktree`, `submodule` or `bare`.
    pub kind: String,
    /// For a linked worktree: the working tree of its main repository, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
    /// Found through a symbolic link.
    pub via_symlink: bool,
    /// Levels below the scanned folder (a child is 1).
    pub depth: u32,
}

/// The result of `folders.scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderScanDto {
    /// The scanned folder (normalised).
    pub root: String,
    /// Breadth first, in name order.
    pub repos: Vec<FolderRepoDto>,
    /// `repos` or `directories` when the scan stopped at that budget; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    /// Folders at the depth limit had sub-folders that were not searched.
    pub depth_limited: bool,
    /// Folders that could not be read.
    pub unreadable: u32,
    /// Folders read.
    pub directories: u32,
}

/// HEAD's commit of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCommitDto {
    /// The commit id.
    pub oid: String,
    /// The first line of its message.
    pub summary: String,
    /// The author's name.
    pub author: String,
    /// The committer date, in Unix seconds.
    pub time: i64,
}

/// Branch, uncommitted changes and last commit of one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRepoSummaryDto {
    /// The path as asked for.
    pub path: String,
    /// `branch`, `detached` or `unborn`.
    pub head: HeadKind,
    /// Short branch name (`null` when detached).
    pub branch: Option<String>,
    /// Ahead/behind counts when the branch has an upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamDto>,
    /// Paths with staged changes.
    pub staged: u64,
    /// Paths with unstaged changes.
    pub unstaged: u64,
    /// Untracked paths.
    pub untracked: u64,
    /// Conflicted paths.
    pub conflicted: u64,
    /// Changed paths in total.
    pub changed: u64,
    /// Uncommitted changes or an unfinished operation.
    pub dirty: bool,
    /// An operation in progress.
    pub operation: WipOperation,
    /// The listing was cut at the engine's limit.
    pub truncated: bool,
    /// HEAD's commit (`null` for an unborn HEAD).
    pub last_commit: Option<LastCommitDto>,
}

/// A repository whose summary could not be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderRepoFailureDto {
    /// The path as asked for.
    pub path: String,
    /// The redacted error.
    pub error: ErrorDto,
}

/// The result of `folders.repos`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderRepoSummariesDto {
    /// In the order asked for, without the failures.
    pub repos: Vec<FolderRepoSummaryDto>,
    /// The paths that failed.
    pub failures: Vec<FolderRepoFailureDto>,
}

// --- working files ----------------------------------------------------------------------------

/// The state of a file for stale-write detection (TS `FileVersionDto`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileVersionDto {
    /// Last modification, Unix milliseconds (non-negative, may be fractional).
    #[serde(with = "wire::num")]
    pub mtime_ms: f64,
    /// Size in bytes.
    pub size: u64,
}

/// A file read for editing (TS `WorkingFileDto`).
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of the file, as in TypeScript"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkingFileDto {
    /// Repository-relative path.
    pub path: String,
    /// Not text: `content` is empty.
    pub binary: bool,
    /// The decoded text with its original line endings.
    pub content: String,
    /// Detected encoding.
    pub encoding: TextEncodingName,
    /// The bytes started with a byte order mark.
    pub bom: bool,
    /// Line endings found.
    pub eol: EolStyle,
    /// Some bytes became U+FFFD.
    pub lossy: bool,
    /// A symbolic link inside the worktree.
    pub symlink: bool,
    /// Pass it back as `expected` when saving.
    pub version: FileVersionDto,
}

/// What a save wrote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrittenValueDto {
    /// Repository-relative path.
    pub path: String,
    /// The file did not exist before.
    pub created: bool,
    /// The bytes changed.
    pub changed: bool,
    /// Bytes written.
    pub bytes: u64,
    /// The file was staged.
    pub staged: bool,
    /// Directories the save created, outermost first.
    pub created_dirs: Vec<String>,
    /// The new version.
    pub version: FileVersionDto,
}

/// A warning of a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarningDto {
    /// Machine-readable code.
    pub code: String,
    /// The redacted message.
    pub message: MessageDto,
    /// Structured details (strings, numbers, booleans).
    #[serde(
        default,
        with = "wire::opt_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<BTreeMap<String, JsonValue>>,
}

/// The result of `files.write` without the undo internals (TS `WrittenFileDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrittenFileDto {
    /// The operation id.
    pub op_id: String,
    /// What was written.
    pub value: WrittenValueDto,
    /// Warnings of the pipeline.
    pub warnings: Vec<WarningDto>,
    /// The journal entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
}

/// The result of `files.version`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesVersionResult {
    /// The version, `null` when the file does not exist.
    pub version: Option<FileVersionDto>,
}

/// The result of `files.changedSince`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesChangedSinceResult {
    /// How the file differs from the version seen.
    pub change: ExternalChange,
}

// --- terminal ---------------------------------------------------------------------------------

/// How a shell ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalExitDto {
    /// The exit code.
    pub exit_code: i32,
    /// The signal that ended it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
}

/// A terminal (TS `TerminalInfoDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfoDto {
    /// The terminal.
    pub id: String,
    /// Its repository.
    pub repo_id: String,
    /// The worktree it was opened for.
    pub worktree: String,
    /// The shell's last reported directory.
    pub cwd: String,
    /// Running or exited.
    pub state: TerminalState,
    /// How the shell ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<TerminalExitDto>,
    /// Width.
    pub cols: u16,
    /// Height.
    pub rows: u16,
    /// Process id.
    pub pid: u32,
    /// Output held for replay, in UTF-16 code units.
    pub buffered_chars: u64,
}

/// The result of `terminal.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpenResult {
    /// The terminal.
    pub id: String,
    /// Its description.
    pub info: TerminalInfoDto,
}

/// The result of `terminal.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalListResult {
    /// The terminals, in opening order.
    pub terminals: Vec<TerminalInfoDto>,
}

/// The result of `terminal.replay`: output produced so far (bounded) as UTF-8 bytes, and the
/// offset the next `terminal.data` continues at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalReplayResult {
    /// The terminal.
    pub info: TerminalInfoDto,
    /// The buffered output (UTF-8).
    #[serde(with = "wire::bin")]
    pub data: Vec<u8>,
    /// Older output was dropped.
    pub truncated: bool,
    /// UTF-16 code units produced before the first live chunk.
    pub offset: u64,
}

// --- notifications ----------------------------------------------------------------------------

/// The result of `notifications.notify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsNotifyResult {
    /// Delivered or suppressed.
    pub delivered: bool,
    /// Set when delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// Set when suppressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SuppressionReason>,
}

/// A delivered notification (TS `DeliveredNotificationDto`; the `notification.delivered`
/// payload).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveredNotificationDto {
    /// Sequence number.
    pub id: u64,
    /// How severe.
    pub severity: NotificationSeverity,
    /// Who raised it.
    pub source: String,
    /// The title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<MessageDto>,
    /// The text.
    pub message: MessageDto,
    /// Toast, desktop or both.
    pub route: DeliveryRoute,
    /// Where toasts appear.
    pub position: NotificationPosition,
    /// Delivery time, Unix milliseconds.
    pub at: u64,
    /// Equal notifications suppressed just before.
    pub suppressed_repeats: u64,
    /// Opaque data for the host.
    #[serde(
        default,
        with = "wire::opt_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<BTreeMap<String, JsonValue>>,
}

// --- events -----------------------------------------------------------------------------------

/// `settings.changed`: the scope and keys of a change; a repository change carries `repoId`
/// when that repository is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChangedPayload {
    /// What changed.
    pub scope: SettingsChangeScope,
    /// The changed keys.
    pub keys: Vec<String>,
    /// The open repository whose overrides changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
}

/// `profile.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileChangedPayload {
    /// What happened.
    pub kind: ProfileChangeKind,
    /// The profile.
    pub id: String,
}

/// `workspaces.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacesChangedPayload {
    /// Why.
    pub reason: WorkspaceChangeReason,
    /// The workspace concerned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    /// The repository concerned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
}

/// `workspaces.bulkProgress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacesBulkProgressPayload {
    /// The action.
    pub action: BulkAction,
    /// The workspace.
    pub workspace_id: String,
    /// The repository.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// Started or finished.
    pub state: BulkProgressState,
    /// Set when finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<BulkItemStatus>,
    /// Repositories finished so far.
    pub done: u64,
    /// Repositories selected.
    pub total: u64,
}

/// `folders.scanProgress` (Rust addition, F-195): the repositories a running `folders.scan`
/// found since its previous event (possibly none) and the folders read so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldersScanProgressPayload {
    /// The `scanId` of the request.
    pub scan_id: String,
    /// The folder being scanned, as requested.
    pub root: String,
    /// Folders read so far.
    pub directories: u32,
    /// Repositories found since the previous event.
    pub found: Vec<FolderRepoDto>,
}

/// `terminal.opened`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOpenedPayload {
    /// The new terminal.
    pub info: TerminalInfoDto,
}

/// `terminal.data`: output as a binary frame; `offset` counts the UTF-16 code units produced
/// before this chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDataPayload {
    /// The repository.
    pub repo_id: String,
    /// The terminal.
    pub id: String,
    /// The chunk (UTF-8).
    #[serde(with = "wire::bin")]
    pub data: Vec<u8>,
    /// UTF-16 code units produced before it.
    pub offset: u64,
}

/// `terminal.cwd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCwdPayload {
    /// The repository.
    pub repo_id: String,
    /// The terminal.
    pub id: String,
    /// The new directory.
    pub cwd: String,
}

/// `terminal.resized`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResizedPayload {
    /// The repository.
    pub repo_id: String,
    /// The terminal.
    pub id: String,
    /// New width.
    pub cols: u16,
    /// New height.
    pub rows: u16,
}

/// `terminal.exited`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalExitedPayload {
    /// The repository.
    pub repo_id: String,
    /// The terminal.
    pub id: String,
    /// How it ended.
    pub exit: TerminalExitDto,
}

/// `terminal.closed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalClosedPayload {
    /// The repository.
    pub repo_id: String,
    /// The terminal.
    pub id: String,
    /// Why.
    pub reason: TerminalCloseReason,
}

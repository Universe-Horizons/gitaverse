//! Result and event payload types of the group (TS `warningSchema`, `commandResultSchema`,
//! `journalEntrySchema`, the record schemas and the inline result and event schemas): plain
//! records with the TS field names. Free-form JSON is [`JsonValue`]; error payloads reuse
//! [`ErrorDto`] and messages [`MessageDto`] of `gitaverse-api`.

use std::collections::BTreeMap;

use gitaverse_api::{ErrorDto, JsonValue, MessageDto, RepositoryInfoDto};
use gitaverse_application::{
    CancellationClass, CommandCategory, CommitTemplateSource, EntryStatus, OpOutcome, OutputStream,
    SigningStatusFormat,
};
use gitaverse_domain::{RepositoryOperationState, SignatureState, SubmoduleState};
use gitaverse_ports::GpgValidity;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A non-fatal note of a command (TS `WarningDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarningDto {
    /// Stable code (`undo.backupTooLarge`).
    pub code: String,
    /// The user-facing text.
    pub message: MessageDto,
    /// Structured details (strings, numbers and booleans).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "gitaverse_api::wire::opt_json_map"
    )]
    pub details: Option<BTreeMap<String, Value>>,
}

/// What a command answers (TS `CommandResultDto`): the operation id, its value (plain JSON,
/// redacted), warnings and the journal entry id when it was journaled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResultDto {
    /// The operation id (the request's correlation id for commands).
    pub op_id: String,
    /// The handler's value.
    pub value: JsonValue,
    /// Warnings.
    pub warnings: Vec<WarningDto>,
    /// The journal entry; absent when the command was not journaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
}

/// One journaled command (TS `JournalEntryDto`); parameters and result are redacted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntryDto {
    /// The operation id.
    pub id: String,
    /// When it ran (milliseconds since the epoch).
    pub at: u64,
    /// The command type.
    #[serde(rename = "type")]
    pub entry_type: String,
    /// The parameters.
    pub params: JsonValue,
    /// What it did.
    pub description: MessageDto,
    /// The areas it touched.
    pub touches: Vec<String>,
    /// The snapshot id; `null` when it took none.
    pub snapshot: Option<String>,
    /// The handler's result.
    pub result: JsonValue,
    /// `done` or `undone`.
    pub status: EntryStatus,
    /// False for entries that cannot be undone (migrated from schema 1, or without snapshot).
    pub undoable: bool,
}

/// A hook (TS `HookInfoDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookInfoDto {
    /// Hook name (`pre-commit`).
    pub name: String,
    /// The active file, or the `.sample` when disabled.
    pub path: String,
    /// Present, without `.sample`, executable.
    pub enabled: bool,
}

/// The hooks of a repository (TS `HooksViewDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksViewDto {
    /// The hooks directory in effect.
    pub path: String,
    /// The local `core.hooksPath`, `null` when unset.
    pub configured: Option<String>,
    /// The hooks and samples.
    pub hooks: Vec<HookInfoDto>,
}

/// gpg's availability (TS `SigningStatusDto.gpg`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpgAvailabilityDto {
    /// gpg answered.
    pub available: bool,
    /// Its version, `null` when unknown.
    pub version: Option<String>,
}

/// A configuration problem (TS `SigningStatusDto.problems[n]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningProblemDto {
    /// Stable code (`keyNotInKeyring`).
    pub code: String,
    /// The text.
    pub message: String,
}

/// The signing configuration of a repository (TS `SigningStatusDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningStatusDto {
    /// `openpgp`, `ssh`, `x509` or `unknown`.
    pub format: SigningStatusFormat,
    /// `user.signingkey`, `null` when unset.
    pub signing_key: Option<String>,
    /// `commit.gpgsign`.
    pub sign_commits: bool,
    /// `tag.gpgsign`.
    pub sign_tags: bool,
    /// The configured program, `null` when unset.
    pub program: Option<String>,
    /// `gpg.ssh.allowedSignersFile`, `null` when unset.
    pub allowed_signers_file: Option<String>,
    /// gpg's availability.
    pub gpg: GpgAvailabilityDto,
    /// What is wrong with the configuration.
    pub problems: Vec<SigningProblemDto>,
}

/// A secret GPG key (TS `GpgKeyDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpgKeyDto {
    /// The long key id.
    pub key_id: String,
    /// The fingerprint.
    pub fingerprint: String,
    /// The user ids.
    pub user_ids: Vec<String>,
    /// The algorithm.
    pub algorithm: String,
    /// Creation time (seconds since the epoch).
    pub created: i64,
    /// Expiry (seconds since the epoch); absent when it never expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    /// Usable for signing.
    pub can_sign: bool,
    /// Validity.
    pub validity: GpgValidity,
}

/// An SSH public key of the home directory (TS `SshKeyDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyDto {
    /// The `.pub` file.
    pub path: String,
    /// Its name without `.pub`.
    pub name: String,
    /// The key type (`ssh-ed25519`).
    #[serde(rename = "type")]
    pub key_type: String,
    /// The base64 key.
    pub key: String,
    /// The comment.
    pub comment: String,
    /// The whole public key line.
    pub public_key: String,
    /// The private key next to the `.pub` file, when it exists (Rust addition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
}

/// What one half of an SSH key pair is (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SshKeyFileKindDto {
    /// `missing`: nothing at that path.
    Missing,
    /// `notAbsolute`: a relative path.
    NotAbsolute,
    /// `notAFile`: a folder or another non-file.
    NotAFile,
    /// `privateKey`.
    PrivateKey,
    /// `publicKey`: a `.pub` file.
    PublicKey,
    /// `publicKeyLine`: a public key line given instead of a path.
    PublicKeyLine,
    /// `notAKey`: a file that is not an SSH key.
    NotAKey,
    /// `unreadable`.
    Unreadable,
}

/// One checked half of an SSH key pair (Rust addition). Never holds file content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyFileCheckDto {
    /// The resolved path, or the key line as given.
    pub path: String,
    /// What it is.
    pub kind: SshKeyFileKindDto,
    /// The key type of a public key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_type: Option<String>,
    /// The comment of a public key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// `signing.inspectSshKeyFiles` result (Rust addition).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyFilesDto {
    /// The private key, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<SshKeyFileCheckDto>,
    /// The public key, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<SshKeyFileCheckDto>,
    /// The file next to the public key without `.pub`, when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sibling_private: Option<String>,
    /// The file next to the private key with `.pub`, when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sibling_public: Option<String>,
    /// Whether the two halves are the same key, when that can be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_key: Option<bool>,
}

/// An entry of the allowed signers file (TS `AllowedSignerDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedSignerDto {
    /// The principals (e-mails).
    pub principals: Vec<String>,
    /// The options field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    /// The key type.
    pub key_type: String,
    /// The base64 key.
    pub key: String,
    /// The comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// The line number (1-based).
    pub line: u64,
}

/// The verification of a commit signature (TS `SignatureStatusDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureStatusDto {
    /// The state.
    pub state: SignatureState,
    /// The signer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    /// The key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// A stash entry (TS `StashEntryDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashEntryDto {
    /// `stash@{index}`.
    pub index: u32,
    /// The stash commit.
    pub oid: String,
    /// The commit it was made on.
    pub base_oid: String,
    /// The message.
    pub message: String,
    /// When (seconds since the epoch).
    pub time: i64,
}

/// A lock or prunable flag of a worktree (TS `{ reason? }`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeFlagDto {
    /// Why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Changes that a rebase or a merge with `--autostash` put into a commit that only the worktree
/// keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAsideDto {
    /// The commit.
    pub commit: String,
    /// The changed files in it.
    pub files: Vec<String>,
}

/// A worktree (TS `WorktreeDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the folder"
)]
pub struct WorktreeDto {
    /// Its path.
    pub path: String,
    /// Its HEAD commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Its branch (a full ref name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The branch (a full ref name) that a rebase or a bisect in it goes back to: HEAD is
    /// detached, and git still refuses that branch elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_branch: Option<String>,
    /// For a prunable worktree on no branch: the commits that nothing else holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loose_commits: Option<u32>,
    /// For a prunable worktree: the changes that a rebase or a merge in it set aside; absent
    /// when that can't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_aside: Option<Vec<SetAsideDto>>,
    /// Another repository stands in its folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreign: bool,
    /// A bare repository.
    pub is_bare: bool,
    /// HEAD detached.
    pub is_detached: bool,
    /// The main worktree.
    pub is_main: bool,
    /// Locked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<WorktreeFlagDto>,
    /// Prunable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prunable: Option<WorktreeFlagDto>,
}

/// A submodule (TS `SubmoduleDto`); the URL is redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleDto {
    /// Its name.
    pub name: String,
    /// Its path.
    pub path: String,
    /// Its URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Its checked-out commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Its state.
    pub state: SubmoduleState,
}

// --- inline results ---------------------------------------------------------------------------

/// A registered command (TS `commands.list` item).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandDescriptorDto {
    /// The command kind.
    #[serde(rename = "type")]
    pub command_type: String,
    /// `local`, `rewrite`, `network` or `maintenance`.
    pub kind: CommandCategory,
    /// Journaled for undo.
    pub undoable: bool,
    /// `queued-only`, `cooperative` or `kill`.
    pub cancellable: CancellationClass,
}

/// `commands.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandsListResult {
    /// The registered handlers.
    pub commands: Vec<CommandDescriptorDto>,
}

/// `undo.entries` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoEntriesResult {
    /// The journal, oldest first.
    pub entries: Vec<JournalEntryDto>,
}

/// `commit.template` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitTemplateResult {
    /// The template without comment lines.
    pub text: String,
    /// `repo`, `global` or `none`.
    pub source: CommitTemplateSource,
}

/// `commit.previewTrailers` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitPreviewTrailersResult {
    /// The message with the `Co-authored-by` trailers.
    pub message: String,
}

/// `stash.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashListResult {
    /// The entries, newest first.
    pub stashes: Vec<StashEntryDto>,
}

/// `worktree.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeListResult {
    /// The worktrees.
    pub worktrees: Vec<WorktreeDto>,
}

/// `worktree.changes` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeChangesResult {
    /// Staged, changed, new and conflicted files, each path once.
    pub changed: u32,
}

/// A file that goes with a worktree, as it was when it was named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LostFileDto {
    /// Where it is, relative to the worktree.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last written, in milliseconds since the Unix epoch.
    pub modified: i64,
}

/// `worktree.loss` result: what goes with the folder of a worktree. Paths are relative to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the folder"
)]
pub struct WorktreeLossDto {
    /// Its HEAD commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Its branch (a full ref name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Locked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<WorktreeFlagDto>,
    /// The folder is not there: removing the worktree only makes git forget it.
    pub missing: bool,
    /// Staged files.
    pub staged: Vec<String>,
    /// Changed files.
    pub unstaged: Vec<String>,
    /// New files.
    pub untracked: Vec<String>,
    /// Files with conflicts.
    pub conflicted: Vec<String>,
    /// Changed files that git was told not to look at.
    pub unwatched: Vec<String>,
    /// The operation in progress.
    pub operation: RepositoryOperationState,
    /// Commits that no branch, tag or remote holds once the folder is gone.
    pub commits: u32,
    /// Commits that nothing else holds once its branch is deleted as well.
    pub branch_commits: u32,
    /// Ignored files that look like local settings, keys or data.
    pub settings: Vec<String>,
    /// The other ignored files and folders that no known tool makes; a folder ends with `/`.
    pub ignored: Vec<String>,
    /// Those of `ignored` that could not be looked through to their end.
    pub unread: Vec<String>,
    /// Ignored files and folders that are build output.
    pub build: Vec<String>,
    /// Folders inside it that are repositories of their own.
    pub nested: Vec<String>,
    /// Folders inside it that are other worktrees of the repository.
    pub worktrees: Vec<String>,
    /// It has submodules, so git removes it only with force.
    pub has_submodules: bool,
    /// The repositories of its submodules are stored with it and go too.
    pub submodule_data: bool,
    /// Changes that a rebase or a merge set aside and that only the worktree keeps.
    pub set_aside: Vec<SetAsideDto>,
    /// It has git settings that hold for it alone.
    pub own_config: bool,
    /// The files that are named above, as they were then.
    pub written: Vec<LostFileDto>,
    /// A short mark of all of it, build output apart: `agreed` of `worktree.remove`.
    pub fingerprint: String,
}

/// `submodule.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmoduleListResult {
    /// The submodules.
    pub submodules: Vec<SubmoduleDto>,
}

/// `init.create` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitCreateResult {
    /// The new repository.
    pub info: RepositoryInfoDto,
    /// The template files written.
    pub created: Vec<String>,
    /// The template files that already existed.
    pub skipped: Vec<String>,
}

/// `init.templates` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitTemplatesResult {
    /// The `.gitignore` templates, sorted.
    pub gitignore: Vec<String>,
    /// The licence ids, sorted.
    pub licences: Vec<String>,
}

/// `signing.listGpgKeys` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningListGpgKeysResult {
    /// The secret keys.
    pub keys: Vec<GpgKeyDto>,
}

/// `signing.listSshKeys` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningListSshKeysResult {
    /// The public keys of `~/.ssh`.
    pub keys: Vec<SshKeyDto>,
}

/// `signing.signers.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningSignersListResult {
    /// The entries of the allowed signers file.
    pub signers: Vec<AllowedSignerDto>,
}

// --- events -----------------------------------------------------------------------------------

/// `op.started` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpStartedPayload {
    /// The operation id.
    pub op_id: String,
    /// The repository (session id).
    pub repo_id: String,
    /// The command type, or `undo` / `redo`.
    #[serde(rename = "type")]
    pub op_type: String,
    /// What it does.
    pub description: MessageDto,
}

/// `op.output` payload: a chunk of hook or git output, redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpOutputPayload {
    /// The operation id.
    pub op_id: String,
    /// `stdout` or `stderr`.
    pub stream: OutputStream,
    /// The text.
    pub text: String,
}

/// The progress of `op.progress`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressDto {
    /// The phase.
    pub phase: String,
    /// Units done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<u64>,
    /// Units in total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// A description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageDto>,
}

/// `op.progress` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpProgressPayload {
    /// The operation id.
    pub op_id: String,
    /// The progress.
    pub progress: ProgressDto,
}

/// `op.finished` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpFinishedPayload {
    /// The operation id.
    pub op_id: String,
    /// `ok`, `error` or `cancelled`.
    pub result: OpOutcome,
    /// The error when it did not succeed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorDto>,
    /// The warnings.
    pub warnings: Vec<WarningDto>,
}

/// `journal.changed` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalChangedPayload {
    /// The repository whose journal changed.
    pub repo_id: String,
}

//! Records of the command pipeline: command kinds, specs, warnings, progress, results, events,
//! snapshots and journal entries (port of the records of `commands/types.ts`; the handler and
//! context contracts are in `handler.rs`).

use std::borrow::Cow;
use std::collections::BTreeMap;

use gitaverse_domain::{ChangeArea, HeadKind, HeadState, Oid, RepoPath, RepositoryOperationState};
use gitaverse_kernel::{AppError, CallOptions, Message, MessageParam};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::internal::refs_blob::RefsMode;

/// Every Round 1 command kind (the rows of the undo guarantees table, implementation-plan §5;
/// TS `commandKinds`). Handlers are written by the service modules (`local`, `signing`); the
/// set of kinds a registry accepts is open, later waves register more.
pub const COMMAND_KINDS: [&str; 42] = [
    "stage",
    "unstage",
    "stageHunks",
    "unstageHunks",
    "applyPatch",
    "discard",
    "clean",
    "revertHunkFromCommit",
    "restoreFromCommit",
    "commit",
    "commit.amendMessage",
    "branch.create",
    "branch.delete",
    "branch.rename",
    "branch.checkout",
    "branch.setUpstream",
    "tag.create",
    "tag.delete",
    "tag.rename",
    "tag.move",
    "stash.push",
    "stash.apply",
    "stash.pop",
    "stash.drop",
    "stash.applyPaths",
    "stash.rename",
    "reset",
    "revert",
    "worktree.add",
    "worktree.remove",
    "worktree.lock",
    "worktree.unlock",
    "worktree.prune",
    "submodule.add",
    "submodule.init",
    "submodule.update",
    "submodule.remove",
    "ignore.add",
    "ignore.stopTracking",
    "hooks.setHooksPath",
    "hooks.setEnabled",
    "signing.configure",
];

/// A request to run one command (TS `CommandSpec`): the command type string and its parameters
/// as JSON, validated by the handler before anything runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandSpec {
    /// The command type (`branch.create`; TS `type`).
    #[serde(rename = "type")]
    pub command_type: String,
    /// The parameters (TS `CommandParams[K]`).
    pub params: Value,
}

impl CommandSpec {
    /// A spec of `command_type` with `params`.
    pub fn new(command_type: impl Into<String>, params: Value) -> Self {
        Self {
            command_type: command_type.into(),
            params,
        }
    }
}

/// What a command does, for scheduling and policy (TS `CommandCategory`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandCategory {
    /// Local repository change.
    Local,
    /// History rewrite.
    Rewrite,
    /// Talks to a remote.
    Network,
    /// Housekeeping.
    Maintenance,
}

/// How a command reacts to cancellation (TS `CancellationClass`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CancellationClass {
    /// Cancellable while waiting for the write lock; once running it completes (local writes
    /// are short and must not be torn). TS `'queued-only'`.
    #[serde(rename = "queued-only")]
    QueuedOnly,
    /// The handler receives a cancelling `ctx.cancel` and stops at a safe point.
    #[serde(rename = "cooperative")]
    Cooperative,
    /// Like cooperative; engines kill the git process tree on cancellation (network commands).
    #[serde(rename = "kill")]
    Kill,
}

/// The kind of an in-progress git operation (TS `OperationKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    /// A merge.
    Merge,
    /// A rebase.
    Rebase,
    /// A cherry-pick.
    CherryPick,
    /// A revert.
    Revert,
    /// A bisect session.
    Bisect,
}

impl OperationKind {
    /// The TS string (`merge`, `rebase`, `cherryPick`, `revert`, `bisect`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherryPick",
            Self::Revert => "revert",
            Self::Bisect => "bisect",
        }
    }

    /// The operation of `state`, or `None` when nothing is in progress.
    pub fn of(state: &RepositoryOperationState) -> Option<Self> {
        match state {
            RepositoryOperationState::None => None,
            RepositoryOperationState::Merge { .. } => Some(Self::Merge),
            RepositoryOperationState::Rebase { .. } => Some(Self::Rebase),
            RepositoryOperationState::CherryPick { .. } => Some(Self::CherryPick),
            RepositoryOperationState::Revert { .. } => Some(Self::Revert),
            RepositoryOperationState::Bisect => Some(Self::Bisect),
        }
    }
}

/// The in-progress operations during which a command may run (TS
/// `allowDuringOperation?: boolean | readonly OperationKind[]`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AllowDuringOperation {
    /// None: the executor returns `OperationInProgress` (TS `undefined` or `false`).
    #[default]
    Never,
    /// Any operation (TS `true`).
    Any,
    /// Only these operations.
    Only(Vec<OperationKind>),
}

impl AllowDuringOperation {
    /// Whether a command with this setting may run during `kind`.
    pub fn allows(&self, kind: OperationKind) -> bool {
        match self {
            Self::Never => false,
            Self::Any => true,
            Self::Only(kinds) => kinds.contains(&kind),
        }
    }
}

/// A [`Message`] as plain owned JSON data: what the journal and the snapshot metadata store
/// (kernel messages have static keys, so stored messages cannot be read back into them). The
/// JSON shape is the TS `Message`: `{ key, fallback, params? }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedMessage {
    /// Translation key.
    pub key: String,
    /// English text with `{name}` placeholders.
    pub fallback: String,
    /// Placeholder values (strings or numbers); absent when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Map<String, Value>>,
}

impl RecordedMessage {
    /// A message without parameters.
    pub fn new(key: impl Into<String>, fallback: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            fallback: fallback.into(),
            params: None,
        }
    }
}

impl From<&Message> for RecordedMessage {
    fn from(m: &Message) -> Self {
        let params: Map<String, Value> = m
            .params
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    MessageParam::Text(s) => Value::String(s.clone()),
                    MessageParam::Number(n) => Value::from(*n),
                };
                ((*k).to_owned(), value)
            })
            .collect();
        Self {
            key: m.key.to_owned(),
            fallback: m.fallback.to_string(),
            params: (!params.is_empty()).then_some(params),
        }
    }
}

impl From<Message> for RecordedMessage {
    fn from(m: Message) -> Self {
        Self::from(&m)
    }
}

/// A scalar detail of a [`Warning`] (TS `string | number | boolean`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WarningDetail {
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(serde_json::Number),
    /// A string.
    Text(String),
}

impl From<&str> for WarningDetail {
    fn from(s: &str) -> Self {
        Self::Text(s.to_owned())
    }
}

impl From<String> for WarningDetail {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl From<bool> for WarningDetail {
    fn from(b: bool) -> Self {
        Self::Bool(b)
    }
}

impl From<u64> for WarningDetail {
    fn from(n: u64) -> Self {
        Self::Number(n.into())
    }
}

impl From<i64> for WarningDetail {
    fn from(n: i64) -> Self {
        Self::Number(n.into())
    }
}

impl From<usize> for WarningDetail {
    fn from(n: usize) -> Self {
        Self::Number(u64::try_from(n).unwrap_or(u64::MAX).into())
    }
}

/// A non-fatal note attached to a command result (published commits rewritten, no backup, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Warning {
    /// Stable machine-readable code, `area.camelCase` (`undo.backupTooLarge`).
    pub code: String,
    /// The user-facing text.
    pub message: RecordedMessage,
    /// Structured details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<BTreeMap<String, WarningDetail>>,
}

impl Warning {
    /// A warning without details.
    pub fn new(code: impl Into<String>, message: impl Into<RecordedMessage>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    /// Adds (or replaces) the detail `key`.
    #[must_use]
    pub fn with_detail(mut self, key: impl Into<String>, value: impl Into<WarningDetail>) -> Self {
        self.details
            .get_or_insert_with(BTreeMap::new)
            .insert(key.into(), value.into());
        self
    }
}

/// Progress of a running command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// Phase name (`snapshot`, `Receiving objects`, ...).
    pub phase: Cow<'static, str>,
    /// Units done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<u64>,
    /// Units in total.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// A user-facing description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
}

impl Progress {
    /// Progress entering `phase`.
    pub fn phase(phase: impl Into<Cow<'static, str>>) -> Self {
        Self {
            phase: phase.into(),
            done: None,
            total: None,
            message: None,
        }
    }
}

/// The stream of an [`OutputChunk`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputStream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

/// A chunk of command output (hook output, git progress text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutputChunk {
    /// Which stream.
    pub stream: OutputStream,
    /// The text.
    pub text: String,
}

/// Palette/API description of a registered handler (TS `CommandDescriptor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandDescriptor {
    /// The command type.
    #[serde(rename = "type")]
    pub command_type: String,
    /// TS `kind`.
    #[serde(rename = "kind")]
    pub category: CommandCategory,
    /// Whether the command is journaled for undo.
    pub undoable: bool,
    /// Its cancellation class.
    pub cancellable: CancellationClass,
}

/// The outcome of a successful command. `value` is the handler's result as JSON (the erased
/// form the journal stores); `journal_entry_id` is `Some` exactly when the command was
/// journaled (and can be undone).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult<R = Value> {
    /// The operation id.
    pub op_id: String,
    /// The handler's value.
    pub value: R,
    /// Warnings of the preconditions and the snapshot.
    pub warnings: Vec<Warning>,
    /// The journal entry id when the command was journaled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
}

/// Options of `CommandExecutor::run` (TS `RunOptions`, which extends `CallOptions`).
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Operation id to use (e.g. the API request id), so `cancel(op_id)` works before
    /// `op.started`.
    pub op_id: Option<String>,
    /// Cancellation, timeout (while queued) and priority.
    pub call: CallOptions,
}

impl From<CallOptions> for RunOptions {
    fn from(call: CallOptions) -> Self {
        Self { op_id: None, call }
    }
}

/// How an operation ended (`op.finished.result`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpOutcome {
    /// Succeeded.
    Ok,
    /// Failed.
    Error,
    /// Cancelled.
    Cancelled,
}

/// Events of `CommandExecutor::events` (TS `OpEvents`; the TS event names are in the variant
/// docs and returned by [`OpEvent::name`]).
#[derive(Debug, Clone, PartialEq)]
pub enum OpEvent {
    /// `op.started`.
    Started {
        /// The operation id.
        op_id: String,
        /// The session id.
        repo_id: String,
        /// The command type, or `undo` / `redo`.
        op_type: String,
        /// What the operation does.
        description: Message,
    },
    /// `op.output`.
    Output {
        /// The operation id.
        op_id: String,
        /// The stream.
        stream: OutputStream,
        /// The text.
        text: String,
    },
    /// `op.progress`.
    Progress {
        /// The operation id.
        op_id: String,
        /// The progress.
        progress: Progress,
    },
    /// `op.finished`.
    Finished {
        /// The operation id.
        op_id: String,
        /// How it ended.
        result: OpOutcome,
        /// The error when it did not succeed.
        error: Option<AppError>,
        /// The warnings of a successful operation.
        warnings: Vec<Warning>,
    },
    /// `journal.changed`.
    JournalChanged {
        /// The session id.
        repo_id: String,
    },
}

impl OpEvent {
    /// The TypeScript event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Started { .. } => "op.started",
            Self::Output { .. } => "op.output",
            Self::Progress { .. } => "op.progress",
            Self::Finished { .. } => "op.finished",
            Self::JournalChanged { .. } => "journal.changed",
        }
    }
}

/// The state before a command (Memento), stored as a snapshot commit in the chain under
/// `refs/gitaverse/undo`. Its tree holds `meta.json`, `refs` (the packed refs blob) and `index`
/// (the index tree); its parents are the previous snapshot, the HEAD commit and the backup
/// commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoSnapshot {
    /// Stable id: the snapshot tree's object id (unchanged when prune rewrites the chain).
    pub id: String,
    /// The worktree (or git dir of a bare repository).
    pub worktree: RepoPath,
    /// HEAD at snapshot time.
    pub head: HeadState,
    /// Blob of `<oid> <ref>` lines (and `- <ref>` for refs that did not exist).
    pub refs: Oid,
    /// Whether the blob lists every ref or only the touched ones.
    pub refs_mode: RefsMode,
    /// `git write-tree` of the index; absent when not requested or not mergeable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_tree: Option<Oid>,
    /// Whether the index was requested and captured (false when unmerged).
    pub index_captured: bool,
    /// Backup commit of the dirty paths the command discards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<Oid>,
    /// Repository-relative paths contained in `backup`.
    pub backup_paths: Vec<String>,
    /// Milliseconds since the epoch (`ClockPort::now`).
    pub at: u64,
    /// The snapshot commit in the undo chain.
    pub commit: Oid,
    /// Notes produced while taking it (index not captured, backup skipped).
    pub warnings: Vec<Warning>,
}

/// HEAD as recorded in the journal (plain JSON; values are validated when used).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedHead {
    /// Branch, detached or unborn.
    pub kind: HeadKind,
    /// The branch (TS `ref`).
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// The commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oid: Option<String>,
}

impl RecordedHead {
    /// `head` as plain JSON (TS `recordHead`).
    pub fn of(head: &HeadState) -> Self {
        Self {
            kind: head.kind,
            ref_name: head.ref_name.as_ref().map(|r| r.as_str().to_owned()),
            oid: head.oid.as_ref().map(|o| o.as_str().to_owned()),
        }
    }
}

/// Repository state recorded in the journal after a command, for compare-and-swap undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedState {
    /// HEAD.
    pub head: RecordedHead,
    /// Ref name to object id, `None` (JSON `null`) when the ref does not exist.
    pub refs: BTreeMap<String, Option<String>>,
    /// The index tree, when captured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_tree: Option<String>,
}

/// Whether a journal entry can be undone (`Done`, newest first) or redone (`Undone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryStatus {
    /// Done: can be undone.
    Done,
    /// Undone: can be redone.
    Undone,
}

/// One journaled command of a worktree (persisted as a JSONL line).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    /// The operation id.
    pub id: String,
    /// Milliseconds since the epoch.
    pub at: u64,
    /// The command type (TS `type`).
    #[serde(rename = "type")]
    pub entry_type: String,
    /// The validated parameters.
    pub params: Value,
    /// What the command did.
    pub description: RecordedMessage,
    /// Areas the command touched.
    pub touches: Vec<ChangeArea>,
    /// Snapshot id (see [`RepoSnapshot::id`]); `None` when the command took none.
    pub snapshot: Option<String>,
    /// The snapshot commit when the entry was written (a hint: prune rewrites the chain).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_commit: Option<String>,
    /// The handler's result.
    #[serde(default)]
    pub result: Value,
    /// State after the command; `None` for entries migrated from schema 1 (not undoable).
    pub after: Option<RecordedState>,
    /// Done or undone.
    pub status: EntryStatus,
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;
    use serde_json::json;

    use super::*;

    #[test]
    fn run_options_from_call_options_keep_them_and_name_no_operation() {
        let token = gitaverse_kernel::CancellationToken::new();
        token.cancel();
        let r = RunOptions::from(CallOptions::with_cancel(token));
        assert_eq!(r.op_id, None);
        assert!(r.call.cancel.is_cancelled());
    }

    #[test]
    fn enums_serialise_as_the_typescript_strings() {
        assert_eq!(
            serde_json::to_value([
                CancellationClass::QueuedOnly,
                CancellationClass::Cooperative,
                CancellationClass::Kill
            ])
            .unwrap(),
            json!(["queued-only", "cooperative", "kill"])
        );
        assert_eq!(
            serde_json::to_value([CommandCategory::Local, CommandCategory::Maintenance]).unwrap(),
            json!(["local", "maintenance"])
        );
        assert_eq!(
            serde_json::to_value(OperationKind::CherryPick).unwrap(),
            json!("cherryPick")
        );
        assert_eq!(OperationKind::CherryPick.as_str(), "cherryPick");
        assert_eq!(
            serde_json::to_value([OpOutcome::Ok, OpOutcome::Cancelled]).unwrap(),
            json!(["ok", "cancelled"])
        );
    }

    #[test]
    fn event_names_are_the_typescript_names() {
        let names: Vec<&str> = [
            OpEvent::Started {
                op_id: String::new(),
                repo_id: String::new(),
                op_type: String::new(),
                description: Message::new("k", "f"),
            },
            OpEvent::Output {
                op_id: String::new(),
                stream: OutputStream::Stdout,
                text: String::new(),
            },
            OpEvent::Progress {
                op_id: String::new(),
                progress: Progress::phase("p"),
            },
            OpEvent::Finished {
                op_id: String::new(),
                result: OpOutcome::Error,
                error: Some(AppError::new(ErrorCode::Io, Message::new("k", "f"))),
                warnings: vec![],
            },
            OpEvent::JournalChanged {
                repo_id: String::new(),
            },
        ]
        .iter()
        .map(OpEvent::name)
        .collect();
        assert_eq!(
            names,
            [
                "op.started",
                "op.output",
                "op.progress",
                "op.finished",
                "journal.changed"
            ]
        );
    }

    #[test]
    fn records_round_trip_through_the_typescript_json() {
        let entry = json!({
            "id": "op-1", "at": 1, "type": "commit", "params": {"message": "m"},
            "description": {"key": "k", "fallback": "f", "params": {"n": 1}},
            "touches": ["refs", "opState"], "snapshot": null, "result": "x",
            "after": {"head": {"kind": "branch", "ref": "refs/heads/main"}, "refs": {"refs/heads/a": null}},
            "status": "undone"
        });
        let parsed: JournalEntry = serde_json::from_value(entry.clone()).unwrap();
        assert_eq!(parsed.status, EntryStatus::Undone);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), entry);
        let warning = json!({"code": "undo.backupTooLarge", "message": {"key": "k", "fallback": "f"},
            "details": {"bytes": 30, "maxBytes": 10, "ok": true, "why": "x"}});
        let w: Warning = serde_json::from_value(warning.clone()).unwrap();
        assert_eq!(serde_json::to_value(&w).unwrap(), warning);
    }

    #[test]
    fn recorded_messages_keep_the_kernel_params() {
        let m = Message::new("commands.undo.step", "Undo: x").with_param("entry", "op-1");
        let r = RecordedMessage::from(&m);
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({"key": "commands.undo.step", "fallback": "Undo: x", "params": {"entry": "op-1"}})
        );
        assert_eq!(
            serde_json::to_value(RecordedMessage::from(Message::new("k", "f"))).unwrap(),
            json!({"key": "k", "fallback": "f"})
        );
    }

    #[test]
    fn allow_during_operation_matches_the_typescript_rules() {
        assert!(!AllowDuringOperation::Never.allows(OperationKind::Merge));
        assert!(AllowDuringOperation::Any.allows(OperationKind::Bisect));
        let only = AllowDuringOperation::Only(vec![OperationKind::Merge]);
        assert!(only.allows(OperationKind::Merge));
        assert!(!only.allows(OperationKind::Rebase));
        assert_eq!(OperationKind::of(&RepositoryOperationState::None), None);
        assert_eq!(
            OperationKind::of(&RepositoryOperationState::Bisect),
            Some(OperationKind::Bisect)
        );
    }
}

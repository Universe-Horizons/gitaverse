//! Result, DTO and event payload types of the remote group (the result half of `schemas.ts`).
//! Field order is the order of the TS mappers (`dto.ts`), so the JSON text matches the TS
//! server's; optional fields are omitted when absent, nullable ones written as `null`
//! (rust-coding-standards.md §13.5, §14.3).

use std::collections::BTreeMap;

use gitaverse_api::{ErrorDto, JsonValue};
use gitaverse_application::{CredentialOutcome, PullStatus, PullStrategyKind, PushForce};
use gitaverse_ports::{
    AskpassKind, AutostashOutcome, CloneKind, ProgressSource, PushRefStatus, PushRejection,
    RefChangeKind,
};
use serde::de::Deserializer;
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::params::NamesOrAll;

// --- shared records --------------------------------------------------------------------------

/// The message of a warning (TS `messageSchema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarningMessageDto {
    /// Translation key.
    pub key: String,
    /// English text with `{name}` placeholders (redacted).
    pub fallback: String,
    /// Placeholder values (strings or numbers; strings redacted).
    #[serde(
        default,
        with = "gitaverse_api::wire::opt_json_map",
        skip_serializing_if = "Option::is_none"
    )]
    pub params: Option<BTreeMap<String, Value>>,
}

/// A warning of a command (TS `WarningDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarningDto {
    /// Stable machine-readable code (`fetch.notRecorded`).
    pub code: String,
    /// The user-facing text.
    pub message: WarningMessageDto,
    /// Strings, numbers or booleans (strings redacted).
    #[serde(
        default,
        with = "gitaverse_api::wire::opt_json_map",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<BTreeMap<String, Value>>,
}

/// What a command answers (TS `commandResultOf(value)`): the operation id, its typed value,
/// warnings and the journal entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResultDto<V> {
    /// The operation id (the request's correlation id).
    pub op_id: String,
    /// The command's value.
    pub value: V,
    /// Warnings.
    pub warnings: Vec<WarningDto>,
    /// The undo journal entry, when the command was journaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
}

/// A configured remote (TS `RemoteDto`); URLs are redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDto {
    /// The remote's name.
    pub name: String,
    /// `remote.<name>.url`, `null` when only push URLs are configured.
    pub fetch_url: Option<String>,
    /// `remote.<name>.pushurl` values.
    pub push_urls: Vec<String>,
    /// `remote.<name>.fetch` refspecs.
    pub fetch_refspecs: Vec<String>,
    /// A configured URL embeds credentials (redacted above).
    pub credentials_in_url: bool,
}

/// A remote-tracking ref removed with its remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedRefDto {
    /// Full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Its value.
    pub oid: String,
}

/// A branch whose upstream pointed at the removed remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedUpstreamDto {
    /// The branch.
    pub branch: String,
    /// Its upstream.
    pub upstream: String,
}

/// The value of `remote.remove` (TS `RemoteRemoveResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRemoveResultDto {
    /// The removed remote.
    pub remote: RemoteDto,
    /// The fetch URL as configured (redacted), `null` when it embedded credentials.
    pub url: Option<String>,
    /// The first push URL as configured (redacted), when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_url: Option<String>,
    /// `--no-tags` was set.
    pub no_tags: bool,
    /// Its remote-tracking refs.
    pub refs: Vec<RemovedRefDto>,
    /// The branches that tracked it.
    pub upstreams: Vec<RemovedUpstreamDto>,
}

/// The value of `remote.setUrl` (TS `RemoteSetUrlResultDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSetUrlResultDto {
    /// The remote afterwards.
    pub remote: RemoteDto,
    /// The replaced URL (redacted): `null` when none was set, absent when it was not recorded
    /// (it embedded credentials).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub previous: Option<Option<String>>,
}

/// One local ref a fetch or pull changed (TS `RefChangeDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefChangeDto {
    /// Full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// What happened.
    pub kind: RefChangeKind,
    /// Value before (`null` when created).
    pub from: Option<String>,
    /// Value after (`null` when deleted).
    pub to: Option<String>,
}

/// One ref a remote advertises (TS `RemoteRefDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRefDto {
    /// Full name or `HEAD`.
    pub name: String,
    /// The advertised object.
    pub oid: String,
    /// The commit an annotated tag points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peeled: Option<String>,
    /// Target of a symbolic ref (redacted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symref: Option<String>,
}

/// The value of `fetch.run` (TS `FetchValueDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchValueDto {
    /// The remotes fetched (`"all"` or names).
    pub remotes: NamesOrAll,
    /// The local refs that changed.
    pub updates: Vec<RefChangeDto>,
}

/// The value of `pull.run` (TS `PullValueDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullValueDto {
    /// The branch.
    pub branch: String,
    /// Its upstream.
    pub upstream: String,
    /// The strategy chosen.
    pub strategy: PullStrategyKind,
    /// What happened.
    pub status: PullStatus,
    /// HEAD before.
    pub before: String,
    /// HEAD afterwards.
    pub after: String,
    /// Remote-tracking refs the pull's fetch changed.
    pub fetched: Vec<RefChangeDto>,
    /// Conflicted paths when `status` is `conflicts`.
    pub conflicts: u64,
    /// With autostash: how the stash came back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostash: Option<AutostashOutcome>,
}

/// One ref of a push (TS `PushRefUpdateDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushRefUpdateDto {
    /// Local side, `null` for a deletion.
    pub src: Option<String>,
    /// Remote side.
    pub dst: String,
    /// The porcelain flag.
    pub status: PushRefStatus,
    /// The summary (redacted).
    pub summary: String,
    /// Why the ref was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<PushRejection>,
    /// The reason in parentheses (redacted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The value of `push.run` (TS `PushValueDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushValueDto {
    /// The remote.
    pub remote: String,
    /// The local branch.
    pub branch: String,
    /// The remote branch.
    pub remote_branch: String,
    /// One entry per ref.
    pub updates: Vec<PushRefUpdateDto>,
    /// Some ref was force-updated.
    pub forced: bool,
    /// The upstream was recorded.
    pub upstream_set: bool,
}

/// The value of `push.tags` and `push.deleteRefs` (TS `PushRefsValueDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushRefsValueDto {
    /// The remote.
    pub remote: String,
    /// One entry per ref.
    pub updates: Vec<PushRefUpdateDto>,
}

/// What `push.run` would do (TS `PushPlanDto`, the result of `push.preview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushPlanDto {
    /// The remote.
    pub remote: String,
    /// The local branch.
    pub branch: String,
    /// The remote branch.
    pub remote_branch: String,
    /// `"lease"` or `false`.
    pub force: PushForce,
    /// The lease's expected value: `null` (must not exist), an object id, or absent (the
    /// remote-tracking ref).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub expect: Option<Option<String>>,
    /// `-u`.
    pub set_upstream: bool,
    /// `--follow-tags`.
    pub follow_tags: bool,
    /// `--no-verify`.
    pub no_verify: bool,
}

/// Per-command proxy and TLS settings (TS `ProxySettingsDto`, strict): parameter of
/// `proxy.set` and result of `proxy.get`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProxySettingsDto {
    /// `http(s)://host:port` (1 to 2048 characters, no NUL; redacted in results).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub url: Option<String>,
    /// `no_proxy` host list (at most 4096 characters, no NUL).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_proxy: Option<String>,
    /// A PEM bundle path (1 to 4096 characters, no NUL).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub ca_info: Option<String>,
}

/// Whether every step of commit-and-push ran (TS `'completed' | 'partial'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitAndPushStatus {
    /// Both steps ran.
    Completed,
    /// The push failed or was skipped; the commit stays.
    Partial,
}

/// One step of commit-and-push (TS `stepOutcomeSchema`, tagged by `status`). Written in the TS
/// key order: `name`, `status`, then `value` or `error`.
#[derive(Debug, Clone, PartialEq)]
pub enum StepOutcomeDto {
    /// The step succeeded.
    Ok {
        /// `commit` or `push`.
        name: String,
        /// The command result, its value as redacted JSON.
        value: CommandResultDto<JsonValue>,
    },
    /// The step failed.
    Failed {
        /// The step's name.
        name: String,
        /// Its error.
        error: ErrorDto,
    },
    /// The step did not run.
    Skipped {
        /// The step's name.
        name: String,
    },
}

impl StepOutcomeDto {
    /// The step's name.
    pub fn name(&self) -> &str {
        match self {
            Self::Ok { name, .. } | Self::Failed { name, .. } | Self::Skipped { name } => name,
        }
    }
}

impl Serialize for StepOutcomeDto {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("name", self.name())?;
        match self {
            Self::Ok { value, .. } => {
                m.serialize_entry("status", "ok")?;
                m.serialize_entry("value", value)?;
            }
            Self::Failed { error, .. } => {
                m.serialize_entry("status", "failed")?;
                m.serialize_entry("error", error)?;
            }
            Self::Skipped { .. } => m.serialize_entry("status", "skipped")?,
        }
        m.end()
    }
}

impl<'de> Deserialize<'de> for StepOutcomeDto {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "status", rename_all = "camelCase")]
        enum Raw {
            Ok {
                name: String,
                value: CommandResultDto<JsonValue>,
            },
            Failed {
                name: String,
                error: ErrorDto,
            },
            Skipped {
                name: String,
            },
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Ok { name, value } => Self::Ok { name, value },
            Raw::Failed { name, error } => Self::Failed { name, error },
            Raw::Skipped { name } => Self::Skipped { name },
        })
    }
}

/// The result of `push.commitAndPush` (TS `CommitAndPushDto`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitAndPushDto {
    /// Completed or partial.
    pub status: CommitAndPushStatus,
    /// One outcome per step.
    pub steps: Vec<StepOutcomeDto>,
}

/// A credential prompt waiting for `credential.respond` (TS `CredentialRequestDto`; also the
/// `credential.requested` payload). Carries no secret; texts are redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRequestDto {
    /// Identifies the prompt.
    pub request_id: String,
    /// What was asked for.
    pub kind: AskpassKind,
    /// The prompt text.
    pub prompt: String,
    /// The URL of a user-name or password prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The user name of a password prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The key file of a passphrase prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// What asked: `fetch`, `pull`, `push`, `clone`, `lsRemote`, ...
    pub operation: String,
    /// The repository, when the operation runs in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// Clock time (ms) after which the prompt is declined.
    pub expires_at: u64,
}

// --- method results --------------------------------------------------------------------------

/// `remote.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteListResult {
    /// The remotes, in configuration order.
    pub remotes: Vec<RemoteDto>,
}

/// `remote.refs` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRefsResult {
    /// Every advertised ref.
    pub refs: Vec<RemoteRefDto>,
    /// Where the remote HEAD points, `null` when not advertised.
    pub head: Option<String>,
}

/// `autoFetch.status` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoFetchStatusResult {
    /// Auto-fetch is on for the repository (the other fields are present then).
    pub configured: bool,
    /// Minutes between fetches.
    #[serde(
        default,
        with = "crate::serde_util::opt_num",
        skip_serializing_if = "Option::is_none"
    )]
    pub interval_min: Option<f64>,
    /// A fetch is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<bool>,
    /// Waiting for a pause to end or a write to finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<bool>,
    /// Failures since the last success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failures: Option<u32>,
    /// Monotonic clock time (ms) of the next attempt, `null` when none is scheduled.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_at: Option<Option<u64>>,
    /// Active pause reasons.
    pub pauses: Vec<String>,
}

/// `autoFetch.pause` and `autoFetch.resume` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoFetchPausesResult {
    /// Active pause reasons, sorted.
    pub pauses: Vec<String>,
}

/// `clone.run` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneRunResult {
    /// The new repository.
    pub path: String,
    /// The strategies combined.
    pub kinds: Vec<CloneKind>,
}

/// `credential.pending` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialPendingResult {
    /// Prompts waiting for an answer, oldest first.
    pub requests: Vec<CredentialRequestDto>,
}

/// `credential.remembered` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialRememberedResult {
    /// Hosts and key files with remembered answers (`host:<name>`), sorted.
    pub keys: Vec<String>,
}

/// `proxy.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyGetResult {
    /// The per-command settings, `null` when none are set.
    pub settings: Option<ProxySettingsDto>,
}

/// `proxy.readConfig` result: the effective git configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitProxyConfigDto {
    /// `http.proxy` (redacted), or `null`.
    pub proxy: Option<String>,
    /// `http.sslCAInfo`, or `null`.
    pub ca_info: Option<String>,
}

/// `lfs.status` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LfsStatusDto {
    /// The LFS filter is configured.
    pub installed: bool,
    /// The root `.gitattributes` routes paths through LFS.
    pub tracked: bool,
    /// The LFS patterns of that file.
    pub patterns: Vec<String>,
}

/// `lfs.track` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LfsTrackResult {
    /// The patterns added.
    pub added: Vec<String>,
}

/// `lfs.untrack` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LfsUntrackResult {
    /// The patterns removed.
    pub removed: Vec<String>,
}

// --- events ----------------------------------------------------------------------------------

/// A progress meter of a network operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressMeterDto {
    /// The operation id (the request's correlation id).
    pub op_id: String,
    /// `fetch` or `clone`.
    pub operation: String,
    /// The repository, when the operation runs in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// Our git or the server.
    pub source: ProgressSource,
    /// The meter's phase (`receiving`, `resolving`, ...).
    pub phase: String,
    /// The meter title (redacted).
    pub title: String,
    /// Items done.
    pub current: u64,
    /// Item total, `null` for count-only meters.
    pub total: Option<u64>,
    /// 0 to 100, when printed.
    pub percent: Option<u64>,
    /// Transferred bytes, when printed.
    pub bytes: Option<u64>,
    /// Bytes per second, when printed.
    pub bytes_per_second: Option<u64>,
    /// The final line of the meter.
    pub done: bool,
}

/// A non-meter line of a network operation (redacted, at most 100 000 characters).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressMessageDto {
    /// The operation id.
    pub op_id: String,
    /// `fetch` or `clone`.
    pub operation: String,
    /// The repository, when the operation runs in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// Our git or the server.
    pub source: ProgressSource,
    /// The text.
    pub text: String,
}

/// The `network.progress` payload (tagged by `kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NetworkProgressPayload {
    /// A meter.
    Progress(ProgressMeterDto),
    /// A message.
    Message(ProgressMessageDto),
}

/// The `credential.resolved` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialResolvedPayload {
    /// The request.
    pub request_id: String,
    /// How it ended.
    pub outcome: CredentialOutcome,
}

/// The `autoFetch.started` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoFetchStartedPayload {
    /// The repository.
    pub repo_id: String,
}

/// The `autoFetch.finished` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoFetchFinishedPayload {
    /// The repository.
    pub repo_id: String,
    /// Refs the fetch changed.
    pub updates: u64,
}

/// The `autoFetch.failed` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoFetchFailedPayload {
    /// The repository.
    pub repo_id: String,
    /// Why (redacted).
    pub error: ErrorDto,
    /// Delay before the next attempt in ms; `-1` when auto-fetch stopped for the repository.
    pub retry_in_ms: i64,
}

//! DTO mappers (Mapper pattern) of the remote group: application records to the wire types
//! (port of `dto.ts`, TS `remoteDto`). Every string that can carry user data (URLs, prompts, git
//! output, error texts) goes through `redact`, so credentials in URLs or secret-looking values
//! never reach a client, and no `Secret` value is ever mapped (credential events carry none by
//! construction).

use std::collections::BTreeMap;

use gitaverse_api::{ErrorDto, JsonValue};
use gitaverse_application::{
    CommandResult, CompositeResult, CompositeStatus, CompositeStepOutcome, CredentialRequestEvent,
    FetchOutcome, GitProxyConfig, PreviousUrl, PullResult, PushOutcome, PushParams,
    PushRefsOutcome, RemoteRemoveResult, RemoteSetUrlResult, Warning, WarningDetail,
};
use gitaverse_kernel::{DetailValue, REDACTED, redact, redact_value};
use gitaverse_ports::{
    FetchRemotes, LeaseExpect, LfsStatus, ProgressEvent, ProgressPhase, ProxySettings,
    PushRefUpdate, RefChange, Remote, RemoteRef,
};
use serde::Deserialize;
use serde_json::Value;

use crate::params::NamesOrAll;
use crate::schemas::{
    CommandResultDto, CommitAndPushDto, CommitAndPushStatus, CredentialRequestDto, FetchValueDto,
    GitProxyConfigDto, LfsStatusDto, NetworkProgressPayload, ProgressMessageDto, ProgressMeterDto,
    ProxySettingsDto, PullValueDto, PushPlanDto, PushRefUpdateDto, PushRefsValueDto, PushValueDto,
    RefChangeDto, RemoteDto, RemoteRefDto, RemoteRemoveResultDto, RemoteSetUrlResultDto,
    RemovedRefDto, RemovedUpstreamDto, StepOutcomeDto, WarningDto, WarningMessageDto,
};

/// Deepest nesting [`to_json`] keeps; deeper containers become `"[Truncated]"`.
const MAX_DEPTH: usize = 32;
/// Deepest nesting [`redacted_json`] redacts (the kernel `redact` limit).
const MAX_REDACT_DEPTH: usize = 16;
/// Longest progress message text, in UTF-16 code units (TS `.slice(0, 100_000)`).
const MAX_MESSAGE_LENGTH: usize = 100_000;
const TRUNCATED: &str = "[Truncated]";

// --- JSON helpers ----------------------------------------------------------------------------

/// Any value as plain JSON (TS `toJson`): non-finite numbers become their names (`"NaN"`,
/// `"Infinity"`), `-0` becomes `0`, bigints their digits, binary data an object keyed by index
/// (as `Object.entries` sees a typed array), and containers deeper than 32 levels
/// `"[Truncated]"`. (TS also drops `undefined`, functions and symbols, which a [`JsonValue`]
/// cannot hold.)
pub fn to_json(value: &JsonValue) -> JsonValue {
    to_json_at(value, 0)
}

fn to_json_at(value: &JsonValue, depth: usize) -> JsonValue {
    match value {
        JsonValue::Null => JsonValue::Null,
        JsonValue::Bool(b) => JsonValue::Bool(*b),
        JsonValue::String(s) => JsonValue::String(s.clone()),
        JsonValue::BigInt(d) => JsonValue::String(d.clone()),
        JsonValue::Number(n) => number(*n),
        JsonValue::Array(_) | JsonValue::Object(_) | JsonValue::Binary(_) if depth >= MAX_DEPTH => {
            JsonValue::String(TRUNCATED.to_owned())
        }
        JsonValue::Array(items) => {
            JsonValue::Array(items.iter().map(|v| to_json_at(v, depth + 1)).collect())
        }
        JsonValue::Object(map) => JsonValue::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), to_json_at(v, depth + 1)))
                .collect(),
        ),
        JsonValue::Binary(array) => {
            let items = match value_of_binary(array) {
                Value::Array(items) => items,
                _ => Vec::new(),
            };
            JsonValue::Object(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| (i.to_string(), to_json_at(&JsonValue::from(v), depth + 1)))
                    .collect(),
            )
        }
    }
}

fn value_of_binary(array: &gitaverse_api::TypedArray) -> Value {
    JsonValue::Binary(array.clone()).to_serde()
}

fn number(n: f64) -> JsonValue {
    if n.is_nan() {
        JsonValue::String("NaN".to_owned())
    } else if n == f64::INFINITY {
        JsonValue::String("Infinity".to_owned())
    } else if n == f64::NEG_INFINITY {
        JsonValue::String("-Infinity".to_owned())
    } else if n == 0.0 {
        // `-0` is `0` in JSON (TS `Object.is(value, -0) ? 0 : value`).
        JsonValue::Number(0.0)
    } else {
        JsonValue::Number(n)
    }
}

/// Whether the kernel redaction blanks values stored under `key` (`password`, `token`, ...).
/// Asks the kernel's own rule (`redact_value` on a one-entry map) so the key list stays in one
/// place.
fn is_credential_key(key: &str) -> bool {
    let probe = DetailValue::Map(BTreeMap::from([(key.to_owned(), DetailValue::Bool(true))]));
    match redact_value(&probe) {
        DetailValue::Map(m) => m.get(key).and_then(DetailValue::as_str) == Some(REDACTED),
        _ => false,
    }
}

fn redact_json_at(value: &JsonValue, depth: usize) -> JsonValue {
    match value {
        JsonValue::String(s) => JsonValue::String(redact(s).into_owned()),
        JsonValue::Array(_) | JsonValue::Object(_) if depth >= MAX_REDACT_DEPTH => {
            JsonValue::String(TRUNCATED.to_owned())
        }
        JsonValue::Array(items) => {
            JsonValue::Array(items.iter().map(|v| redact_json_at(v, depth + 1)).collect())
        }
        JsonValue::Object(map) => JsonValue::Object(
            map.iter()
                .map(|(k, v)| {
                    let blank = !matches!(v, JsonValue::Null)
                        && !matches!(v, JsonValue::String(s) if s.is_empty());
                    let out = if blank && is_credential_key(k) {
                        JsonValue::String(REDACTED.to_owned())
                    } else {
                        redact_json_at(v, depth + 1)
                    };
                    (k.clone(), out)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Redacted JSON of an arbitrary value (TS `redactedJson`): every string redacted, values under
/// credential-like keys blanked, then [`to_json`].
pub fn redacted_json(value: &JsonValue) -> JsonValue {
    to_json(&redact_json_at(value, 0))
}

/// Redacts a string: registered secrets, URL credentials, authorization headers (TS
/// `redactedText`).
pub fn redacted_text(text: &str) -> String {
    redact(text).into_owned()
}

/// The first `max` UTF-16 code units of `s`, cut at a character boundary.
fn js_prefix(s: &str, max: usize) -> String {
    let mut units = 0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max {
            break;
        }
        end = i + c.len_utf8();
    }
    s.get(..end).unwrap_or(s).to_owned()
}

fn redacted_values(map: &serde_json::Map<String, Value>) -> BTreeMap<String, Value> {
    map.iter()
        .map(|(k, v)| {
            let v = match v {
                Value::String(s) => Value::String(redacted_text(s)),
                other => other.clone(),
            };
            (k.clone(), v)
        })
        .collect()
}

fn detail_value(d: &WarningDetail) -> Value {
    match d {
        WarningDetail::Bool(b) => Value::Bool(*b),
        WarningDetail::Number(n) => Value::Number(n.clone()),
        WarningDetail::Text(t) => Value::String(redacted_text(t)),
    }
}

// --- mappers ---------------------------------------------------------------------------------

/// A warning, with the strings of its message, parameters and details redacted.
pub fn warning(w: &Warning) -> WarningDto {
    WarningDto {
        code: w.code.clone(),
        message: WarningMessageDto {
            key: w.message.key.clone(),
            fallback: redacted_text(&w.message.fallback),
            params: w.message.params.as_ref().map(redacted_values),
        },
        details: w.details.as_ref().map(|d| {
            d.iter()
                .map(|(k, v)| (k.clone(), detail_value(v)))
                .collect()
        }),
    }
}

/// A remote (URLs redacted).
pub fn remote(r: &Remote) -> RemoteDto {
    RemoteDto {
        name: r.name.clone(),
        fetch_url: r.fetch_url.as_deref().map(redacted_text),
        push_urls: r.push_urls.iter().map(|u| redacted_text(u)).collect(),
        fetch_refspecs: r.fetch_refspecs.clone(),
        credentials_in_url: r.credentials_in_url,
    }
}

/// A local ref change.
pub fn ref_change(c: &RefChange) -> RefChangeDto {
    RefChangeDto {
        ref_name: c.ref_name.clone(),
        kind: c.kind,
        from: c.from.as_ref().map(ToString::to_string),
        to: c.to.as_ref().map(ToString::to_string),
    }
}

/// One ref of a push (summary and reason redacted).
pub fn push_update(u: &PushRefUpdate) -> PushRefUpdateDto {
    PushRefUpdateDto {
        src: u.src.clone(),
        dst: u.dst.clone(),
        status: u.status,
        summary: redacted_text(&u.summary),
        rejection: u.rejection,
        reason: u.reason.as_deref().map(redacted_text),
    }
}

/// The value of `remote.remove`.
pub fn remote_remove_result(r: &RemoteRemoveResult) -> RemoteRemoveResultDto {
    RemoteRemoveResultDto {
        remote: remote(&r.remote),
        url: r.url.as_deref().map(redacted_text),
        push_url: r.push_url.as_deref().map(redacted_text),
        no_tags: r.no_tags,
        refs: r
            .refs
            .iter()
            .map(|x| RemovedRefDto {
                ref_name: x.ref_name.clone(),
                oid: x.oid.clone(),
            })
            .collect(),
        upstreams: r
            .upstreams
            .iter()
            .map(|x| RemovedUpstreamDto {
                branch: x.branch.clone(),
                upstream: x.upstream.clone(),
            })
            .collect(),
    }
}

/// The value of `remote.setUrl`: "no previous URL" (`null`) is kept apart from "not recorded"
/// (absent).
pub fn set_url_result(r: &RemoteSetUrlResult) -> RemoteSetUrlResultDto {
    RemoteSetUrlResultDto {
        remote: remote(&r.remote),
        previous: match &r.previous {
            PreviousUrl::Unrecorded => None,
            PreviousUrl::Unset => Some(None),
            PreviousUrl::Url(u) => Some(Some(redacted_text(u))),
        },
    }
}

fn names_or_all(r: &FetchRemotes) -> NamesOrAll {
    match r {
        FetchRemotes::All => NamesOrAll::All,
        FetchRemotes::Names(names) => NamesOrAll::Names(names.clone()),
    }
}

/// The value of `fetch.run`.
pub fn fetch_value(o: &FetchOutcome) -> FetchValueDto {
    FetchValueDto {
        remotes: names_or_all(&o.remotes),
        updates: o.updates.iter().map(ref_change).collect(),
    }
}

/// The value of `pull.run`.
pub fn pull_value(r: &PullResult) -> PullValueDto {
    PullValueDto {
        branch: r.branch.clone(),
        upstream: r.upstream.clone(),
        strategy: r.strategy,
        status: r.status,
        before: r.before.to_string(),
        after: r.after.to_string(),
        fetched: r.fetched.iter().map(ref_change).collect(),
        conflicts: r.conflicts,
        autostash: r.autostash,
    }
}

/// The value of `push.run`.
pub fn push_value(o: &PushOutcome) -> PushValueDto {
    PushValueDto {
        remote: o.remote.clone(),
        branch: o.branch.clone(),
        remote_branch: o.remote_branch.clone(),
        updates: o.updates.iter().map(push_update).collect(),
        forced: o.forced,
        upstream_set: o.upstream_set,
    }
}

/// The value of `push.tags` and `push.deleteRefs`.
pub fn push_refs_value(o: &PushRefsOutcome) -> PushRefsValueDto {
    PushRefsValueDto {
        remote: o.remote.clone(),
        updates: o.updates.iter().map(push_update).collect(),
    }
}

/// What a push would do (`push.preview`); a `null` lease expectation is kept.
pub fn push_plan(p: &PushParams) -> PushPlanDto {
    PushPlanDto {
        remote: p.remote.clone(),
        branch: p.branch.clone(),
        remote_branch: p.remote_branch.clone(),
        force: p.force,
        expect: match &p.expect {
            LeaseExpect::TrackingRef => None,
            LeaseExpect::Absent => Some(None),
            LeaseExpect::Oid(o) => Some(Some(o.to_string())),
        },
        set_upstream: p.set_upstream,
        follow_tags: p.follow_tags,
        no_verify: p.no_verify,
    }
}

/// One ref a remote advertises (the symref redacted).
pub fn remote_ref(r: &RemoteRef) -> RemoteRefDto {
    RemoteRefDto {
        name: r.name.clone(),
        oid: r.oid.to_string(),
        peeled: r.peeled.as_ref().map(ToString::to_string),
        symref: r.symref.as_deref().map(redacted_text),
    }
}

/// The per-command proxy settings (the URL redacted), `None` when none are set.
pub fn proxy_settings(s: Option<&ProxySettings>) -> Option<ProxySettingsDto> {
    s.map(|s| ProxySettingsDto {
        url: s.url.as_deref().map(redacted_text),
        no_proxy: s.no_proxy.clone(),
        ca_info: s.ca_info.as_ref().map(|p| p.to_string_lossy().into_owned()),
    })
}

/// A credential prompt (only the declared fields; texts redacted).
pub fn credential_request(e: &CredentialRequestEvent) -> CredentialRequestDto {
    CredentialRequestDto {
        request_id: e.request_id.clone(),
        kind: e.kind,
        prompt: redacted_text(&e.prompt),
        url: e.url.as_deref().map(redacted_text),
        host: e.host.clone(),
        username: e.username.clone(),
        key_path: e.key_path.clone(),
        operation: e.operation.clone(),
        repo_id: e.repo_id.clone(),
        expires_at: e.expires_at,
    }
}

/// The operation a progress event belongs to (TS `progressEvent`'s `base`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressBase {
    /// The operation id.
    pub op_id: String,
    /// `fetch` or `clone`.
    pub operation: String,
    /// The repository, when the operation runs in one.
    pub repo_id: Option<String>,
}

/// The wire name of a progress phase (TS `progressPhases`).
pub fn phase_name(p: ProgressPhase) -> &'static str {
    match p {
        ProgressPhase::Enumerating => "enumerating",
        ProgressPhase::Counting => "counting",
        ProgressPhase::Compressing => "compressing",
        ProgressPhase::Receiving => "receiving",
        ProgressPhase::Resolving => "resolving",
        ProgressPhase::Unpacking => "unpacking",
        ProgressPhase::Writing => "writing",
        ProgressPhase::CheckingOut => "checkingOut",
        ProgressPhase::Connectivity => "connectivity",
        ProgressPhase::Filtering => "filtering",
        ProgressPhase::Other => "other",
    }
}

/// The `network.progress` payload of a meter or message (texts redacted, messages capped at
/// 100 000 characters).
pub fn progress_event(base: &ProgressBase, e: &ProgressEvent) -> NetworkProgressPayload {
    match e {
        ProgressEvent::Message(m) => NetworkProgressPayload::Message(ProgressMessageDto {
            op_id: base.op_id.clone(),
            operation: base.operation.clone(),
            repo_id: base.repo_id.clone(),
            source: m.source,
            text: js_prefix(&redacted_text(&m.text), MAX_MESSAGE_LENGTH),
        }),
        ProgressEvent::Progress(p) => NetworkProgressPayload::Progress(ProgressMeterDto {
            op_id: base.op_id.clone(),
            operation: base.operation.clone(),
            repo_id: base.repo_id.clone(),
            source: p.source,
            phase: phase_name(p.phase).to_owned(),
            title: redacted_text(&p.title),
            current: p.current,
            total: p.total,
            percent: p.percent.map(u64::from),
            bytes: p.bytes,
            bytes_per_second: p.bytes_per_second,
            done: p.done,
        }),
    }
}

/// A command result with its value mapped by `map`.
pub fn command_result<V, W>(
    r: &CommandResult<V>,
    map: impl FnOnce(&V) -> W,
) -> CommandResultDto<W> {
    CommandResultDto {
        op_id: r.op_id.clone(),
        value: map(&r.value),
        warnings: r.warnings.iter().map(warning).collect(),
        journal_entry_id: r.journal_entry_id.clone(),
    }
}

/// The JSON form of a step's command result (the steps of commit-and-push are command results).
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StepResult {
    op_id: String,
    value: Value,
    warnings: Vec<Warning>,
    journal_entry_id: Option<String>,
}

/// The result of `push.commitAndPush`: ok steps carry their command result with the value as
/// redacted JSON, failed steps their error DTO.
pub fn commit_and_push_value(r: &CompositeResult) -> CommitAndPushDto {
    CommitAndPushDto {
        status: match r.status {
            CompositeStatus::Completed => CommitAndPushStatus::Completed,
            CompositeStatus::Partial => CommitAndPushStatus::Partial,
        },
        steps: r
            .steps
            .iter()
            .map(|s| match s {
                CompositeStepOutcome::Ok { name, value } => {
                    // A step value that is not a command result is kept as the value itself.
                    let v: StepResult =
                        serde_json::from_value(value.clone()).unwrap_or_else(|_| StepResult {
                            value: value.clone(),
                            ..StepResult::default()
                        });
                    StepOutcomeDto::Ok {
                        name: name.clone(),
                        value: CommandResultDto {
                            op_id: v.op_id,
                            value: redacted_json(&JsonValue::from(v.value)),
                            warnings: v.warnings.iter().map(warning).collect(),
                            journal_entry_id: v.journal_entry_id,
                        },
                    }
                }
                CompositeStepOutcome::Failed { name, error } => StepOutcomeDto::Failed {
                    name: name.clone(),
                    error: ErrorDto::from_app_error(error),
                },
                CompositeStepOutcome::Skipped { name } => {
                    StepOutcomeDto::Skipped { name: name.clone() }
                }
            })
            .collect(),
    }
}

/// The git proxy configuration (the proxy URL redacted).
pub fn git_proxy_config(c: &GitProxyConfig) -> GitProxyConfigDto {
    GitProxyConfigDto {
        proxy: c.proxy.as_deref().map(redacted_text),
        ca_info: c.ca_info.clone(),
    }
}

/// The LFS status.
pub fn lfs_status(s: &LfsStatus) -> LfsStatusDto {
    LfsStatusDto {
        installed: s.installed,
        tracked: s.tracked,
        patterns: s.patterns.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_prefix_cuts_at_character_boundaries() {
        assert_eq!(js_prefix("abc", 2), "ab");
        assert_eq!(js_prefix("abc", 5), "abc");
        // An astral character is two UTF-16 code units and is never split.
        assert_eq!(js_prefix("a🚀b", 2), "a");
        assert_eq!(js_prefix("a🚀b", 3), "a🚀");
    }

    #[test]
    fn credential_keys_follow_the_kernel_rule() {
        assert!(is_credential_key("password"));
        assert!(is_credential_key("Token"));
        assert!(!is_credential_key("ok"));
    }
}

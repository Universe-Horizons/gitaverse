//! DTO mappers of the group (port of `dto.ts`, TS `localDto`): domain and application records
//! to the plain JSON of the wire types. Everything that can carry user data (journal
//! parameters and results, command values, submodule URLs, process output) goes through the
//! kernel's redaction, so credentials in URLs or secret-looking keys never reach a client.

use std::collections::BTreeMap;

use gitaverse_api::{JsonValue, MessageDto, TypedArray};
use gitaverse_application::{
    AllowedSigner, CommandResult, HooksView, JournalEntry, RecordedMessage, SetAside,
    SigningStatus, SshKeyFileCheck, SshKeyFileKind, SshKeyFiles, SshPublicKey, Warning,
    WorktreeFacts, WorktreeLoss,
};
use gitaverse_domain::{SignatureStatus, StashRef, Submodule, Worktree, WorktreeFlag};
use gitaverse_kernel::{DetailValue, Message, MessageParam, REDACTED, redact, redact_value};
use gitaverse_ports::{GpgKey, HookInfo};
use serde::Serialize;
use serde_json::Value;

use crate::schemas::{
    AllowedSignerDto, CommandResultDto, GpgAvailabilityDto, GpgKeyDto, HookInfoDto, HooksViewDto,
    JournalEntryDto, LostFileDto, SetAsideDto, SignatureStatusDto, SigningProblemDto,
    SigningStatusDto, SshKeyDto, SshKeyFileCheckDto, SshKeyFileKindDto, SshKeyFilesDto,
    StashEntryDto, SubmoduleDto, WarningDto, WorktreeDto, WorktreeFlagDto, WorktreeLossDto,
};

/// Deepest nesting [`to_json`] keeps; deeper containers become `"[Truncated]"` (TS
/// `maxDepth`).
const MAX_JSON_DEPTH: usize = 32;
/// Deepest nesting the redaction walks (the kernel's `redact` limit).
const MAX_REDACT_DEPTH: usize = 16;
const TRUNCATED: &str = "[Truncated]";

/// Any value as plain JSON (TS `toJson`): non-finite numbers and bigints become strings, `-0`
/// becomes `0`, binary data an object keyed by index (what `Object.entries` gives for a typed
/// array), and containers deeper than 32 levels `"[Truncated]"`. The result survives a JSON
/// round trip unchanged. (TS `undefined` and functions do not occur in Rust values.)
pub fn to_json(value: &JsonValue) -> JsonValue {
    to_json_at(value, 0)
}

fn to_json_at(value: &JsonValue, depth: usize) -> JsonValue {
    match value {
        JsonValue::Null => JsonValue::Null,
        JsonValue::Bool(b) => JsonValue::Bool(*b),
        JsonValue::String(s) | JsonValue::BigInt(s) => JsonValue::String(s.clone()),
        JsonValue::Number(n) => number(*n),
        JsonValue::Array(_) | JsonValue::Object(_) | JsonValue::Binary(_)
            if depth >= MAX_JSON_DEPTH =>
        {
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
            // 64-bit elements are bigints in TS: `toJson` writes their digits.
            let big = matches!(array, TypedArray::BigInt64(_) | TypedArray::BigUint64(_));
            let elements = match JsonValue::Binary(array.clone()).to_serde() {
                Value::Array(items) => items,
                _ => Vec::new(),
            };
            JsonValue::Object(
                elements
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let v = match v {
                            Value::Number(n) if big => JsonValue::String(n.to_string()),
                            Value::Number(n) => number(n.as_f64().unwrap_or(0.0)),
                            other => JsonValue::from(other),
                        };
                        (i.to_string(), v)
                    })
                    .collect(),
            )
        }
    }
}

fn number(n: f64) -> JsonValue {
    if n.is_nan() {
        JsonValue::String("NaN".to_owned())
    } else if n.is_infinite() {
        JsonValue::String(if n > 0.0 { "Infinity" } else { "-Infinity" }.to_owned())
    } else if n == 0.0 {
        // JSON has no negative zero: `JSON.stringify(-0)` is `0`.
        JsonValue::Number(0.0)
    } else {
        JsonValue::Number(n)
    }
}

/// True for the keys whose values the kernel blanks (`password`, `token`, `authorization`,
/// ...): asked of the kernel itself, so the list is never copied.
fn is_credential_key(key: &str) -> bool {
    let probe = DetailValue::Map(BTreeMap::from([(key.to_owned(), DetailValue::Bool(true))]));
    match redact_value(&probe) {
        DetailValue::Map(map) => {
            matches!(map.get(key), Some(DetailValue::Text(t)) if t == REDACTED)
        }
        _ => false,
    }
}

/// `value` redacted as the kernel's `redact` redacts any value (TS `redact(value)`): registered
/// secrets, URL credentials and authorization headers removed from strings, non-empty values
/// under credential-like keys replaced by `"[REDACTED]"`, nesting cut at 16 levels.
pub fn redact_json(value: &JsonValue) -> JsonValue {
    redact_at(value, 0)
}

fn redact_at(value: &JsonValue, depth: usize) -> JsonValue {
    match value {
        JsonValue::String(s) => JsonValue::String(redact(s).into_owned()),
        JsonValue::Array(_) | JsonValue::Object(_) if depth >= MAX_REDACT_DEPTH => {
            JsonValue::String(TRUNCATED.to_owned())
        }
        JsonValue::Array(items) => {
            JsonValue::Array(items.iter().map(|v| redact_at(v, depth + 1)).collect())
        }
        JsonValue::Object(map) => JsonValue::Object(
            map.iter()
                .map(|(k, v)| {
                    let blank = !matches!(v, JsonValue::Null)
                        && !matches!(v, JsonValue::String(s) if s.is_empty());
                    let out = if blank && is_credential_key(k) {
                        JsonValue::String(REDACTED.to_owned())
                    } else {
                        redact_at(v, depth + 1)
                    };
                    (k.clone(), out)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Redacted JSON of a value (TS `redactedJson`: `toJson(redact(value))`).
pub fn redacted_json(value: &JsonValue) -> JsonValue {
    to_json(&redact_json(value))
}

/// [`redacted_json`] of plain `serde_json` data (journal parameters and results, command
/// values).
pub fn redacted_value(value: &Value) -> JsonValue {
    redacted_json(&JsonValue::from(value.clone()))
}

/// Redacts a string (registered secrets, URL credentials, authorization headers; TS
/// `redactedText`): submodule URLs and the raw process output of `op.output`, which hooks and
/// git may echo credentials into.
pub fn redacted_text(text: &str) -> String {
    redact(text).into_owned()
}

/// A kernel message (TS `localDto.message`).
pub fn message(m: &Message) -> MessageDto {
    let params: BTreeMap<String, Value> = m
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
    MessageDto {
        key: m.key.to_owned(),
        fallback: m.fallback.to_string(),
        params: (!params.is_empty()).then_some(params),
    }
}

/// A message as the journal stores it.
pub fn recorded_message(m: &RecordedMessage) -> MessageDto {
    MessageDto {
        key: m.key.clone(),
        fallback: m.fallback.clone(),
        params: m
            .params
            .as_ref()
            .map(|p| p.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
    }
}

/// A warning (TS `localDto.warning`).
pub fn warning(w: &Warning) -> WarningDto {
    WarningDto {
        code: w.code.clone(),
        message: recorded_message(&w.message),
        details: w.details.as_ref().map(|d| {
            d.iter()
                .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap_or(Value::Null)))
                .collect()
        }),
    }
}

/// A journal entry (TS `localDto.journalEntry`): parameters and result redacted; undoable when
/// it has compare-and-swap data and a snapshot.
pub fn journal_entry(e: &JournalEntry) -> JournalEntryDto {
    JournalEntryDto {
        id: e.id.clone(),
        at: e.at,
        entry_type: e.entry_type.clone(),
        params: redacted_value(&e.params),
        description: recorded_message(&e.description),
        touches: e.touches.iter().map(|a| a.as_str().to_owned()).collect(),
        snapshot: e.snapshot.clone(),
        result: redacted_value(&e.result),
        status: e.status,
        undoable: e.after.is_some() && e.snapshot.is_some(),
    }
}

/// A command result (TS `localDto.commandResult`): the value as redacted JSON (`null` for a
/// command without one), the warnings, the journal entry id when journaled.
pub fn command_result<R: Serialize>(r: &CommandResult<R>) -> CommandResultDto {
    let value = serde_json::to_value(&r.value).unwrap_or(Value::Null);
    CommandResultDto {
        op_id: r.op_id.clone(),
        value: redacted_value(&value),
        warnings: r.warnings.iter().map(warning).collect(),
        journal_entry_id: r.journal_entry_id.clone(),
    }
}

/// A hook (TS `localDto.hookInfo`).
pub fn hook_info(h: &HookInfo) -> HookInfoDto {
    HookInfoDto {
        name: h.name.clone(),
        path: h.path.to_string_lossy().into_owned(),
        enabled: h.enabled,
    }
}

/// The hooks of a repository (TS `localDto.hooksView`).
pub fn hooks_view(v: &HooksView) -> HooksViewDto {
    HooksViewDto {
        path: v.path.clone(),
        configured: v.configured.clone(),
        hooks: v.hooks.iter().map(hook_info).collect(),
    }
}

/// The signing status (TS `localDto.signingStatus`).
pub fn signing_status(s: &SigningStatus) -> SigningStatusDto {
    SigningStatusDto {
        format: s.format,
        signing_key: s.signing_key.clone(),
        sign_commits: s.sign_commits,
        sign_tags: s.sign_tags,
        program: s.program.clone(),
        allowed_signers_file: s.allowed_signers_file.clone(),
        gpg: GpgAvailabilityDto {
            available: s.gpg.available,
            version: s.gpg.version.clone(),
        },
        problems: s
            .problems
            .iter()
            .map(|p| SigningProblemDto {
                code: serde_json::to_value(p.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                message: p.message.clone(),
            })
            .collect(),
    }
}

/// A GPG key; the expiry only when it has one (TS `localDto.gpgKey`).
pub fn gpg_key(k: &GpgKey) -> GpgKeyDto {
    GpgKeyDto {
        key_id: k.key_id.clone(),
        fingerprint: k.fingerprint.clone(),
        user_ids: k.user_ids.clone(),
        algorithm: k.algorithm.clone(),
        created: k.created,
        expires: k.expires,
        can_sign: k.can_sign,
        validity: k.validity,
    }
}

/// An SSH public key (TS `localDto.sshKey`).
pub fn ssh_key(k: &SshPublicKey) -> SshKeyDto {
    SshKeyDto {
        path: k.path.clone(),
        name: k.name.clone(),
        key_type: k.key_type.clone(),
        key: k.key.clone(),
        comment: k.comment.clone(),
        public_key: k.public_key.clone(),
        private_key: k.private_key.clone(),
    }
}

/// One checked half of an SSH key pair (Rust addition).
pub fn ssh_key_file_check(c: &SshKeyFileCheck) -> SshKeyFileCheckDto {
    SshKeyFileCheckDto {
        path: c.path.clone(),
        kind: match c.kind {
            SshKeyFileKind::Missing => SshKeyFileKindDto::Missing,
            SshKeyFileKind::NotAbsolute => SshKeyFileKindDto::NotAbsolute,
            SshKeyFileKind::NotAFile => SshKeyFileKindDto::NotAFile,
            SshKeyFileKind::PrivateKey => SshKeyFileKindDto::PrivateKey,
            SshKeyFileKind::PublicKey => SshKeyFileKindDto::PublicKey,
            SshKeyFileKind::PublicKeyLine => SshKeyFileKindDto::PublicKeyLine,
            SshKeyFileKind::NotAKey => SshKeyFileKindDto::NotAKey,
            SshKeyFileKind::Unreadable => SshKeyFileKindDto::Unreadable,
        },
        key_type: c.key_type.clone(),
        comment: c.comment.clone(),
    }
}

/// The two checked halves of an SSH key pair (Rust addition).
pub fn ssh_key_files(f: &SshKeyFiles) -> SshKeyFilesDto {
    SshKeyFilesDto {
        private_key: f.private_key.as_ref().map(ssh_key_file_check),
        public_key: f.public_key.as_ref().map(ssh_key_file_check),
        sibling_private: f.sibling_private.clone(),
        sibling_public: f.sibling_public.clone(),
        same_key: f.same_key,
    }
}

/// An allowed signer (TS `localDto.allowedSigner`).
pub fn allowed_signer(s: &AllowedSigner) -> AllowedSignerDto {
    AllowedSignerDto {
        principals: s.principals.clone(),
        options: s.options.clone(),
        key_type: s.key_type.clone(),
        key: s.key.clone(),
        comment: s.comment.clone(),
        line: u64::try_from(s.line).unwrap_or(u64::MAX),
    }
}

/// A signature verification (TS `localDto.signature`).
pub fn signature(s: &SignatureStatus) -> SignatureStatusDto {
    SignatureStatusDto {
        state: s.state,
        signer: s.signer.clone(),
        key: s.key.clone(),
    }
}

/// A stash entry (TS `localDto.stash`).
pub fn stash(s: &StashRef) -> StashEntryDto {
    StashEntryDto {
        index: s.index,
        oid: s.oid.to_string(),
        base_oid: s.base_oid.to_string(),
        message: s.message.clone(),
        time: s.time,
    }
}

fn flag(f: &WorktreeFlag) -> WorktreeFlagDto {
    WorktreeFlagDto {
        reason: f.reason.clone(),
    }
}

/// A worktree (TS `localDto.worktree`).
pub fn worktree(w: &Worktree, facts: &WorktreeFacts) -> WorktreeDto {
    WorktreeDto {
        path: w.path.to_string(),
        head: w.head.as_ref().map(ToString::to_string),
        branch: w.branch.as_ref().map(ToString::to_string),
        held_branch: facts.held_branch.as_ref().map(ToString::to_string),
        loose_commits: facts.loose_commits,
        set_aside: facts
            .set_aside
            .clone()
            .map(|all| all.into_iter().map(set_aside).collect()),
        foreign: facts.foreign,
        is_bare: w.is_bare,
        is_detached: w.is_detached,
        is_main: w.is_main,
        locked: w.locked.as_ref().map(flag),
        prunable: w.prunable.as_ref().map(flag),
    }
}

fn set_aside(s: SetAside) -> SetAsideDto {
    SetAsideDto {
        commit: s.commit,
        files: s.files,
    }
}

/// What removing a worktree would delete.
pub fn worktree_loss(l: WorktreeLoss) -> WorktreeLossDto {
    WorktreeLossDto {
        head: l.head,
        branch: l.branch,
        locked: l.locked.map(|f| WorktreeFlagDto { reason: f.reason }),
        missing: l.missing,
        staged: l.staged,
        unstaged: l.unstaged,
        untracked: l.untracked,
        conflicted: l.conflicted,
        unwatched: l.unwatched,
        operation: l.operation,
        commits: l.commits,
        branch_commits: l.branch_commits,
        settings: l.settings,
        ignored: l.ignored,
        unread: l.unread,
        build: l.build,
        nested: l.nested,
        worktrees: l.worktrees,
        has_submodules: l.has_submodules,
        submodule_data: l.submodule_data,
        set_aside: l.set_aside.into_iter().map(set_aside).collect(),
        own_config: l.own_config,
        written: l
            .written
            .into_iter()
            .map(|f| LostFileDto {
                path: f.path,
                size: f.size,
                modified: f.modified,
            })
            .collect(),
        fingerprint: l.fingerprint,
    }
}

/// A submodule, its URL redacted (TS `localDto.submodule`).
pub fn submodule(s: &Submodule) -> SubmoduleDto {
    SubmoduleDto {
        name: s.name.clone(),
        path: s.path.to_string(),
        url: s.url.as_deref().map(redacted_text),
        head: s.head.as_ref().map(ToString::to_string),
        state: s.state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_keys_are_the_kernels() {
        assert!(is_credential_key("password"));
        assert!(is_credential_key("Token"));
        assert!(!is_credential_key("name"));
    }

    #[test]
    fn redaction_keeps_null_and_empty_values_under_credential_keys() {
        let v = JsonValue::object([
            ("token", JsonValue::Null),
            ("password", JsonValue::from("")),
            ("secret", JsonValue::from(3.0)),
        ]);
        assert_eq!(
            redact_json(&v),
            JsonValue::object([
                ("token", JsonValue::Null),
                ("password", JsonValue::from("")),
                ("secret", JsonValue::from(REDACTED)),
            ])
        );
    }

    #[test]
    fn redaction_cuts_absurd_depth() {
        let mut deep = JsonValue::from("leaf");
        for _ in 0..40 {
            deep = JsonValue::Array(vec![deep]);
        }
        let text = serde_json::to_string(&redact_json(&deep)).unwrap();
        assert!(text.contains(TRUNCATED));
    }

    #[test]
    fn binary_data_becomes_an_object_keyed_by_index() {
        let bin = JsonValue::Binary(TypedArray::Uint8(vec![1, 2]));
        assert_eq!(
            to_json(&bin),
            JsonValue::object([("0", JsonValue::from(1.0)), ("1", JsonValue::from(2.0))])
        );
        let big = JsonValue::Binary(TypedArray::BigInt64(vec![-3]));
        assert_eq!(
            to_json(&big),
            JsonValue::object([("0", JsonValue::from("-3"))])
        );
    }
}

//! The `signing.configure` command (Command pattern) and its strategies (Strategy: openpgp vs
//! ssh). It writes the signing preset into one config scope, remembers the previous values and
//! undoes by restoring them, refusing when someone changed the keys in between (`UndoConflict`).
//! Port of `signing/configure.ts`.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandContext,
    CommandHandler, ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, ConfigScope as StoredScope, RepositoryInfo};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, DetailValue, ErrorCode, Message, Result};
use gitaverse_ports::{ConfigPort, ConfigScope, Pathspec};
use serde_json::Value;

use crate::allowed_signers::parse_public_key;
use crate::errors::{check_cancelled, signing_error};
use crate::text::{is_control, js_trim, utf16_len};
use crate::types::{SigningConfig, SigningConfigureOutcome, SigningFormat, SigningScope};

/// Config keys in git's canonical spelling (git compares section and name case-insensitively;
/// TS `signingKeys`).
///
/// Outside the TS barrel (TS `configure.ts`); public for this crate's integration tests and for
/// hosts that show the keys.
pub mod signing_keys {
    /// `gpg.format`.
    pub const FORMAT: &str = "gpg.format";
    /// `user.signingkey`.
    pub const SIGNING_KEY: &str = "user.signingkey";
    /// `gpg.program`.
    pub const GPG_PROGRAM: &str = "gpg.program";
    /// `gpg.ssh.program`.
    pub const SSH_PROGRAM: &str = "gpg.ssh.program";
    /// `gpg.ssh.allowedSignersFile`.
    pub const ALLOWED_SIGNERS: &str = "gpg.ssh.allowedSignersFile";
    /// `commit.gpgsign`.
    pub const COMMIT_SIGN: &str = "commit.gpgsign";
    /// `tag.gpgsign`.
    pub const TAG_SIGN: &str = "tag.gpgsign";
}

/// The command type.
const COMMAND_TYPE: &str = "signing.configure";

/// Checks one zod `text(max)` field: 1 to `max` UTF-16 units, no control characters, no
/// leading or trailing whitespace.
fn check_text(path: &str, value: &str, max: usize, issues: &mut Vec<ParamIssue>) {
    let len = utf16_len(value);
    if len < 1 {
        issues.push(ParamIssue::new(
            path,
            "String must contain at least 1 character(s)",
        ));
    }
    if len > max {
        issues.push(ParamIssue::new(
            path,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    if js_trim(value) != value || value.chars().any(is_control) {
        issues.push(ParamIssue::new(
            path,
            "no control characters or edge spaces",
        ));
    }
}

/// The checks of the TS zod schema beyond structure: `key` (at most 4096 UTF-16 units),
/// `program` and `allowedSignersFile` (at most 1024) are non-empty, without control
/// characters and without leading or trailing whitespace.
///
/// Outside the TS barrel (the TS `schema` of `configure.ts`); public for this crate's
/// integration tests.
pub fn validate_signing_config(cfg: &SigningConfig) -> Vec<ParamIssue> {
    let mut issues = Vec::new();
    check_text("key", &cfg.key, 4096, &mut issues);
    if let Some(p) = &cfg.program {
        check_text("program", p, 1024, &mut issues);
    }
    if let Some(f) = &cfg.allowed_signers_file {
        check_text("allowedSignersFile", f, 1024, &mut issues);
    }
    issues
}

/// `InvalidArgument` `signing.invalidConfig` with the issues in `details.issues`.
pub(crate) fn invalid_config(issues: &[ParamIssue]) -> AppError {
    let list = issues
        .iter()
        .map(|i| {
            DetailValue::Map(
                [
                    ("path".to_owned(), DetailValue::from(i.path.as_str())),
                    ("message".to_owned(), DetailValue::from(i.message.as_str())),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect();
    signing_error(
        ErrorCode::InvalidArgument,
        "signing.invalidConfig",
        "The signing configuration is invalid.",
    )
    .with_detail("issues", DetailValue::List(list))
}

/// Parses `signing.configure` parameters directly (TS `parseSigningConfig`, used when no
/// executor is wired): the JSON shape, then [`validate_signing_config`]; unknown fields are
/// ignored.
///
/// Outside the TS barrel (TS `configure.ts`); public for this crate's integration tests.
///
/// # Errors
///
/// `InvalidArgument` (`signing.invalidConfig`) with `details.issues`.
pub fn parse_signing_config(params: &Value) -> Result<SigningConfig> {
    let cfg: SigningConfig = serde_json::from_value(params.clone())
        .map_err(|e| invalid_config(&[ParamIssue::new("", e.to_string())]))?;
    let issues = validate_signing_config(&cfg);
    if issues.is_empty() {
        Ok(cfg)
    } else {
        Err(invalid_config(&issues))
    }
}

/// True for a literal public key line (`type base64 [comment]`) that still lacks `key::`.
fn needs_key_prefix(key: &str) -> bool {
    !key.starts_with("key::") && parse_public_key(key).is_ok()
}

/// The key/value pairs of a preset, in write order (Strategy per format; TS `presetEntries`).
///
/// Outside the TS barrel (TS `configure.ts`); public for this crate's integration tests.
pub fn preset_entries(cfg: &SigningConfig) -> Vec<(&'static str, String)> {
    let ssh = cfg.format == SigningFormat::Ssh;
    let mut entries = vec![(signing_keys::FORMAT, cfg.format.as_str().to_owned())];
    // git needs `key::` for a literal SSH key; a path (or an openpgp key id) is written as is.
    let key = if ssh && needs_key_prefix(&cfg.key) {
        format!("key::{}", cfg.key)
    } else {
        cfg.key.clone()
    };
    entries.push((signing_keys::SIGNING_KEY, key));
    if let Some(program) = &cfg.program {
        let k = if ssh {
            signing_keys::SSH_PROGRAM
        } else {
            signing_keys::GPG_PROGRAM
        };
        entries.push((k, program.clone()));
    }
    if let (true, Some(file)) = (ssh, &cfg.allowed_signers_file) {
        entries.push((signing_keys::ALLOWED_SIGNERS, file.clone()));
    }
    entries.push((signing_keys::COMMIT_SIGN, cfg.sign_commits.to_string()));
    entries.push((signing_keys::TAG_SIGN, cfg.sign_tags.to_string()));
    entries
}

fn port_scope(scope: SigningScope) -> ConfigScope {
    match scope {
        SigningScope::Local => ConfigScope::Local,
        SigningScope::Global => ConfigScope::Global,
    }
}

fn stored_scope(scope: SigningScope) -> StoredScope {
    match scope {
        SigningScope::Local => StoredScope::Local,
        SigningScope::Global => StoredScope::Global,
    }
}

/// The last value of each of `keys` in `scope` (`None`: not set there; TS `readScope`).
async fn read_scope(
    config: &dyn ConfigPort,
    info: &RepositoryInfo,
    scope: SigningScope,
    keys: &[&str],
    opts: &CallOptions,
) -> Result<Vec<(String, Option<String>)>> {
    let listed = config.list(Some(info), opts).await?;
    let mut out: Vec<(String, Option<String>)> =
        keys.iter().map(|k| ((*k).to_owned(), None)).collect();
    let wanted = stored_scope(scope);
    for e in listed.into_iter().filter(|e| e.scope == wanted) {
        let lower = e.key.to_lowercase();
        if let Some(slot) = out.iter_mut().find(|(k, _)| k.to_lowercase() == lower) {
            slot.1 = Some(e.value);
        }
    }
    Ok(out)
}

/// Sets (or, for `None`, unsets) every key in order; stops at the first failure.
async fn write_all(
    config: &dyn ConfigPort,
    info: &RepositoryInfo,
    scope: SigningScope,
    values: &[(String, Option<String>)],
    opts: &CallOptions,
) -> Result<()> {
    let scope = port_scope(scope);
    for (k, v) in values {
        match v {
            None => config.unset(info, k, scope, opts).await?,
            Some(v) => config.set(info, k, v, scope, opts).await?,
        }
    }
    Ok(())
}

/// Applies `cfg` and returns what was there before (TS `applyPreset`). A failure part-way
/// restores the keys already written (best effort, without the caller's cancellation) before
/// the error is returned.
pub(crate) async fn apply_preset(
    config: &dyn ConfigPort,
    info: &RepositoryInfo,
    cfg: &SigningConfig,
    opts: &CallOptions,
) -> Result<SigningConfigureOutcome> {
    check_cancelled(opts)?;
    let entries = preset_entries(cfg);
    let keys: Vec<&str> = entries.iter().map(|(k, _)| *k).collect();
    let previous = read_scope(config, info, cfg.scope, &keys, opts).await?;
    let mut written: Vec<(String, String)> = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        if let Err(e) = config.set(info, k, &v, port_scope(cfg.scope), opts).await {
            // Roll back without the caller's cancellation: a half-applied preset must not stay.
            let back: Vec<(String, Option<String>)> = written
                .iter()
                .map(|(done, _)| {
                    let before = previous
                        .iter()
                        .find(|(p, _)| p == done)
                        .and_then(|(_, v)| v.clone());
                    (done.clone(), before)
                })
                .collect();
            if let Err(rollback) =
                write_all(config, info, cfg.scope, &back, &CallOptions::default()).await
            {
                tracing::warn!(
                    code = rollback.code().as_str(),
                    "signing.configure: rolling back a partial preset failed"
                );
            }
            return Err(e);
        }
        written.push((k.to_owned(), v));
    }
    Ok(SigningConfigureOutcome {
        scope: cfg.scope,
        previous: previous.into_iter().collect(),
        written: written.into_iter().collect(),
    })
}

/// `previous` in the preset's write order (TS writes `result.previous`, whose JSON object keeps
/// the order `applyPreset` built it in; the Rust map is sorted). Keys the preset does not have
/// (none, unless the journal entry was edited) come last, sorted.
fn in_preset_order(
    p: &SigningConfig,
    previous: &BTreeMap<String, Option<String>>,
) -> Vec<(String, Option<String>)> {
    let order = preset_entries(p);
    let mut out: Vec<(String, Option<String>)> = previous
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.sort_by_key(|(k, _)| {
        order
            .iter()
            .position(|(o, _)| *o == k.as_str())
            .unwrap_or(usize::MAX)
    });
    out
}

/// Checks that `scope` still holds `expected`, so a blind restore cannot clobber newer edits
/// (TS `expectScope`).
async fn expect_scope(
    ctx: &CommandContext,
    scope: SigningScope,
    expected: &[(String, Option<String>)],
) -> Result<()> {
    let keys: Vec<&str> = expected.iter().map(|(k, _)| k.as_str()).collect();
    let now = read_scope(
        &*ctx.engine.config,
        ctx.info(),
        scope,
        &keys,
        &ctx.call_options(),
    )
    .await?;
    for (k, v) in expected {
        let current = now
            .iter()
            .find(|(n, _)| n == k)
            .and_then(|(_, v)| v.as_ref());
        if current != v.as_ref() {
            return Err(signing_error(
                ErrorCode::UndoConflict,
                "signing.configChanged",
                "The signing configuration changed since.",
            )
            .with_detail("what", k.as_str()));
        }
    }
    Ok(())
}

/// The `signing.configure` handler (TS `signingConfigureHandler`): local, undoable,
/// cancellable while queued, allowed during any in-progress operation (changing the signing
/// preset is harmless in the middle of a merge or rebase). Custom undo and redo restore the
/// recorded values with a compare-and-swap on the config keys.
///
/// Outside the TS barrel (TS `configure.ts`; the barrel exports it through
/// [`signing_handlers`]); public for this crate's integration tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct SigningConfigureHandler;

impl CommandHandler for SigningConfigureHandler {
    type Params = SigningConfig;
    type Output = SigningConfigureOutcome;

    fn command_type(&self) -> &'static str {
        COMMAND_TYPE
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, params: &SigningConfig) -> Vec<ParamIssue> {
        validate_signing_config(params)
    }

    fn describe(&self, p: &SigningConfig) -> Message {
        let what = if p.format == SigningFormat::Ssh {
            "SSH"
        } else {
            "GPG"
        };
        Message::new(
            "signing.configure.describe",
            format!("Configure {what} signing ({})", p.scope.as_str()),
        )
        .with_param("format", p.format.as_str())
        .with_param("scope", p.scope.as_str())
    }

    fn touches(&self, _p: &SigningConfig) -> Vec<ChangeArea> {
        vec![ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &SigningConfig) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SigningConfig) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a SigningConfig,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SigningConfig,
    ) -> BoxFuture<'a, Result<SigningConfigureOutcome>> {
        Box::pin(async move {
            apply_preset(&*ctx.engine.config, ctx.info(), p, &ctx.call_options()).await
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SigningConfig,
        _snapshot: &'a RepoSnapshot,
        result: &'a SigningConfigureOutcome,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let written: Vec<(String, Option<String>)> = result
                .written
                .iter()
                .map(|(k, v)| (k.clone(), Some(v.clone())))
                .collect();
            expect_scope(ctx, result.scope, &written).await?;
            let previous = in_preset_order(p, &result.previous);
            write_all(
                &*ctx.engine.config,
                ctx.info(),
                result.scope,
                &previous,
                &ctx.call_options(),
            )
            .await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SigningConfig,
        _snapshot: &'a RepoSnapshot,
        result: &'a SigningConfigureOutcome,
    ) -> BoxFuture<'a, Result<SigningConfigureOutcome>> {
        Box::pin(async move {
            let previous: Vec<(String, Option<String>)> = result
                .previous
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            expect_scope(ctx, result.scope, &previous).await?;
            apply_preset(&*ctx.engine.config, ctx.info(), p, &ctx.call_options()).await
        })
    }
}

/// Handlers registered by the signing module (TS `signingHandlers`): `signing.configure` only.
pub fn signing_handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![Arc::new(SigningConfigureHandler)]
}

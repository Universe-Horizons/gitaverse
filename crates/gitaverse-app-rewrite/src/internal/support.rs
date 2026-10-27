//! Helpers shared by the rewrite handlers and services: errors and messages, parameter checks
//! (the zod schemas of TS), name and path conversion, small engine reads (port of
//! `rewrite/internal/support.ts`).

use gitaverse_app_commands::{CommandContext, RecordedMessage, Warning};
use gitaverse_domain::{
    HeadKind, HeadState, Oid, RefName, RepoRelativePath, RepositoryInfo, Revspec,
};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::ConflictEntry;

use crate::types::{ConflictSummary, RewriteHead};

/// An `AppError` with a `rewrite.*` message key (`key` is the full key).
pub(crate) fn rewrite_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// `UndoConflict` (`rewrite.undo.conflict`): the repository changed since the operation;
/// nothing was changed. `what` names what differs.
pub(crate) fn undo_conflict(what: &str) -> AppError {
    rewrite_error(
        ErrorCode::UndoConflict,
        "rewrite.undo.conflict",
        "The repository changed since the operation.",
    )
    .with_detail("what", what)
}

/// A warning whose message key is `rewrite.<code>` (TS `warning`; the TS codes already start
/// with an area, so the key repeats it, e.g. `rewrite.rewrite.rewritesPublished`).
pub(crate) fn warning(code: &str, fallback: &str) -> Warning {
    Warning::new(
        code,
        RecordedMessage::new(format!("rewrite.{code}"), fallback),
    )
}

/// `Cancelled`/`Timeout` stop a flow even where other failures are tolerated.
pub(crate) fn is_abort(e: &AppError) -> bool {
    matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// A value the parameter validation accepted (or a journal record holds) but its parser
/// refuses: TS `must` / `invariant`, which the executor reports as `Internal`. Not a
/// `debug_assert!`: a hand-edited journal reaches here too.
fn defect(what: &str) -> AppError {
    AppError::internal(format!("a validated {what} was rejected by its parser"))
}

/// A revision the caller validated (`Internal` when it does not parse).
pub(crate) fn rev(s: &str) -> Result<Revspec> {
    Revspec::parse(s).map_err(|_| defect("revision"))
}

/// An object id the caller validated (`Internal` when it does not parse).
pub(crate) fn oid_of(s: &str) -> Result<Oid> {
    Oid::parse(s).map_err(|_| defect("object id"))
}

/// A repository-relative path the caller validated (`Internal` when it does not parse).
pub(crate) fn rel_path(s: &str) -> Result<RepoRelativePath> {
    RepoRelativePath::parse(s).map_err(|_| defect("path"))
}

/// String length as JavaScript counts it (UTF-16 code units), for the zod `.min`/`.max` rules.
pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// True when `s` has no NUL and no control characters other than TAB, LF and CR.
pub(crate) fn is_clean_text(s: &str) -> bool {
    !s.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'))
}

/// JavaScript's `String.prototype.trim` (ECMAScript white space and line terminators, BOM
/// included).
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

pub(crate) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// TS `revSchema`: a revision (`HEAD~1`, an object id, a branch name) of 1 to 1024 characters.
pub(crate) fn is_rev(s: &str) -> bool {
    (1..=1024).contains(&js_len(s)) && Revspec::parse(s).is_ok()
}

/// TS `oidSchema`: a full object id (any case).
pub(crate) fn is_oid(s: &str) -> bool {
    Oid::parse(s).is_ok()
}

/// TS `messageSchema`: at most 1 000 000 characters, not blank, no NUL or control characters.
pub(crate) fn is_message(s: &str) -> bool {
    js_len(s) <= 1_000_000 && !js_trim(s).is_empty() && is_clean_text(s)
}

/// True for a valid repository-relative path.
pub(crate) fn is_relative_path(s: &str) -> bool {
    !s.is_empty() && RepoRelativePath::parse(s).is_ok()
}

/// TS `relPathSchema`: a repository-relative path of 1 to 4096 characters.
pub(crate) fn is_rel_path_param(s: &str) -> bool {
    (1..=4096).contains(&js_len(s)) && is_relative_path(s)
}

/// TS `refNameSchema(toRef)`: 1 to 1024 characters that `to_ref` completes into a valid ref.
pub(crate) fn is_ref_name_param(s: &str, to_ref: fn(&str) -> Result<RefName>) -> bool {
    (1..=1024).contains(&js_len(s)) && to_ref(s).is_ok()
}

/// Short names starting with `-` would read as options.
fn dashed(full: &str, prefix: &str) -> bool {
    full.get(prefix.len()..)
        .is_some_and(|rest| rest.starts_with('-'))
}

/// Full ref name of a local branch (`x` → `refs/heads/x`).
///
/// # Errors
///
/// `InvalidArgument` (`rewrite.branchName`) for a name outside `refs/heads/` or starting with
/// `-`, the ref-name parser's error for an invalid one.
pub(crate) fn branch_ref(name: &str) -> Result<RefName> {
    let full = if name.starts_with("refs/") {
        name.to_owned()
    } else {
        format!("refs/heads/{name}")
    };
    if !full.starts_with("refs/heads/") || dashed(&full, "refs/heads/") {
        return Err(rewrite_error(
            ErrorCode::InvalidArgument,
            "rewrite.branchName",
            "Not a local branch name.",
        )
        .with_detail("name", name));
    }
    RefName::parse(&full)
}

/// Full ref name of a tag (`v1` → `refs/tags/v1`).
///
/// # Errors
///
/// `InvalidArgument` (`rewrite.tagName`) for a name outside `refs/tags/` or starting with `-`,
/// the ref-name parser's error for an invalid one.
pub(crate) fn tag_ref(name: &str) -> Result<RefName> {
    let full = if name.starts_with("refs/") {
        name.to_owned()
    } else {
        format!("refs/tags/{name}")
    };
    if !full.starts_with("refs/tags/") || dashed(&full, "refs/tags/") {
        return Err(rewrite_error(
            ErrorCode::InvalidArgument,
            "rewrite.tagName",
            "Not a tag name.",
        )
        .with_detail("name", name));
    }
    RefName::parse(&full)
}

/// The short name of a ref for messages (`refs/heads/x` → `x`).
pub(crate) fn short_ref(r: &str) -> &str {
    for p in ["refs/heads/", "refs/tags/", "refs/remotes/"] {
        if let Some(rest) = r.strip_prefix(p) {
            return rest;
        }
    }
    r
}

/// Current HEAD.
pub(crate) async fn read_head(ctx: &CommandContext) -> Result<HeadState> {
    ctx.engine
        .discovery
        .head(ctx.info(), &ctx.call_options())
        .await
}

/// HEAD that is born, with its commit.
#[derive(Debug, Clone)]
pub(crate) struct BornHead {
    pub(crate) head: HeadState,
    pub(crate) oid: Oid,
}

/// Current HEAD, which must be born.
pub(crate) async fn born_head(ctx: &CommandContext) -> Result<BornHead> {
    let head = read_head(ctx).await?;
    let Some(oid) = head.oid.clone() else {
        return Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.unbornHead",
            "The repository has no commits yet.",
        ));
    };
    Ok(BornHead { head, oid })
}

/// HEAD as a result record.
pub(crate) fn head_record(h: &HeadState) -> RewriteHead {
    RewriteHead {
        ref_name: match (&h.kind, &h.ref_name) {
            (HeadKind::Detached, _) | (_, None) => None,
            (_, Some(r)) => Some(r.as_str().to_owned()),
        },
        oid: h.oid.as_ref().map(|o| o.as_str().to_owned()),
    }
}

/// Resolves a revision to a commit id.
pub(crate) async fn resolve_commit(ctx: &CommandContext, target: &str) -> Result<Oid> {
    let r = Revspec::parse(target)?;
    ctx.engine
        .log
        .rev_parse(ctx.info(), &r, &ctx.call_options())
        .await
}

/// The JSON form of a conflicted path.
pub(crate) fn conflict_summary(e: &ConflictEntry) -> ConflictSummary {
    ConflictSummary {
        path: e.path.as_str().to_owned(),
        kind: e.kind,
        entry_type: e.entry_type,
    }
}

/// Requires a worktree (rewrite commands need one).
pub(crate) fn need_worktree(info: &RepositoryInfo) -> Result<()> {
    if info.worktree.is_none() {
        return Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.bareRepository",
            "This needs a working tree; the repository is bare.",
        ));
    }
    Ok(())
}

fn is_windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || p.starts_with("\\\\")
}

/// Converts a native or repository-relative path to the repository-relative form (on a Windows
/// worktree backslashes are separators and the root compares case-insensitively); `worktree` is
/// the repository's worktree root (`None` for a bare repository).
///
/// # Errors
///
/// `InvalidArgument` (`rewrite.path.outside`, `rewrite.path.invalid`) for a path outside the
/// worktree or an invalid one.
pub(crate) fn to_repo_relative(worktree: Option<&str>, input: &str) -> Result<String> {
    let windows = worktree.is_some_and(is_windows_path);
    let mut s = if windows {
        input.replace('\\', "/")
    } else {
        input.to_owned()
    };
    if s.starts_with('/') || is_windows_path(input) {
        let outside = || {
            rewrite_error(
                ErrorCode::InvalidArgument,
                "rewrite.path.outside",
                "The path is outside the worktree.",
            )
            .with_detail("path", input)
        };
        let Some(root) = worktree else {
            return Err(outside());
        };
        let normalised = if windows {
            root.replace('\\', "/")
        } else {
            root.to_owned()
        };
        let base = normalised.trim_end_matches('/');
        let Some(head) = s.get(..base.len()) else {
            return Err(outside());
        };
        let same = if windows {
            head.to_lowercase() == base.to_lowercase()
        } else {
            head == base
        };
        if !same || (s.len() > base.len() && s.as_bytes().get(base.len()) != Some(&b'/')) {
            return Err(outside());
        }
        s = s[base.len()..].trim_start_matches('/').to_owned();
    }
    if let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    if !is_relative_path(&s) {
        return Err(rewrite_error(
            ErrorCode::InvalidArgument,
            "rewrite.path.invalid",
            "Not a path inside the worktree.",
        )
        .with_detail("path", input));
    }
    Ok(s)
}

/// [`to_repo_relative`] over a list.
///
/// # Errors
///
/// The first path's error.
pub(crate) fn to_repo_relative_list(
    worktree: Option<&str>,
    inputs: &[String],
) -> Result<Vec<String>> {
    inputs
        .iter()
        .map(|i| to_repo_relative(worktree, i))
        .collect()
}

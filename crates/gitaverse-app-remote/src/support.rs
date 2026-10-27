//! Small helpers shared by the remote handlers and services: errors with `remote.*` message
//! keys, name and URL checks (the TS zod schemas), and engine reads (port of
//! `remote/internal/support.ts`).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gitaverse_domain::{HeadState, Oid, Ref, RefName, RepositoryInfo, Revspec};
use gitaverse_kernel::{AppError, CallOptions, DetailValue, ErrorCode, Message, Result};
use gitaverse_ports::{ConfigPort, GitEngine, RefListOptions, RefsPort, RepositoryDiscoveryPort};

/// Builds an `AppError` with a `remote.*` message key (TS `remoteError`; the key is complete
/// here because kernel message keys are static).
pub(crate) fn remote_error(code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// `UndoConflict`: the repository moved on since the command, nothing is changed.
pub(crate) fn undo_conflict(what: &str, details: &[(&str, DetailValue)]) -> AppError {
    details.iter().fold(
        remote_error(
            ErrorCode::UndoConflict,
            "remote.undo.conflict",
            "The repository changed since this operation; it cannot be undone safely.",
        )
        .with_detail("what", what),
        |e, (k, v)| e.with_detail(*k, v.clone()),
    )
}

/// Prefix of the refs this application owns; never touched by remote commands.
pub const INTERNAL_REF_PREFIX: &str = "refs/gitaverse/";

/// Longest remote name accepted (git has no limit; refs and config keys must stay sane).
const MAX_REMOTE_NAME_LENGTH: usize = 255;

/// JavaScript `\s` (the TS checks use it): ASCII white space, NBSP, the Unicode space
/// separators, line and paragraph separators and the BOM.
pub(crate) fn js_is_space(c: char) -> bool {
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

/// `[\x00-\x1f\x7f]`.
pub(crate) fn is_control(c: char) -> bool {
    c <= '\u{1f}' || c == '\u{7f}'
}

/// Whether `s` contains a control character.
pub(crate) fn has_control(s: &str) -> bool {
    s.chars().any(is_control)
}

/// The JavaScript `length` of `s` (UTF-16 code units).
pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Whether `name` is a usable remote name: a valid ref component (git uses it in
/// `refs/remotes/<name>/`), not starting with `-`, no `/` (we never create nested remote
/// namespaces), not `.` or `..`, no white space or control characters.
pub fn is_valid_remote_name(name: &str) -> bool {
    let len = js_len(name);
    if len == 0 || len > MAX_REMOTE_NAME_LENGTH {
        return false;
    }
    if name.starts_with('-') || name.contains('/') || name == "." || name == ".." {
        return false;
    }
    if name.chars().any(|c| js_is_space(c) || is_control(c)) {
        return false;
    }
    RefName::parse(&format!("refs/remotes/{name}/x")).is_ok()
}

/// Whether `s` is a full ref name (TS `refNameSchema`).
pub(crate) fn is_ref_name(s: &str) -> bool {
    !s.is_empty() && RefName::parse(s).is_ok()
}

/// Whether `s` is a branch ref (TS `branchRefSchema`).
pub(crate) fn is_branch_ref(s: &str) -> bool {
    is_ref_name(s) && s.starts_with("refs/heads/")
}

/// A URL or path given to git: 1..=8192 characters, no control characters, no leading `-` (TS
/// `urlSchema`); `None` when valid, else the reason.
pub(crate) fn url_problem(s: &str) -> Option<&'static str> {
    let len = js_len(s);
    if len == 0 {
        return Some("must not be empty");
    }
    if len > 8192 {
        return Some("too long");
    }
    if has_control(s) {
        return Some("no control characters");
    }
    if s.starts_with('-') {
        return Some("must not start with \"-\"");
    }
    None
}

/// Parses a ref name known to be valid; `Err(InvalidArgument)` otherwise.
pub(crate) fn ref_name(s: &str) -> Result<RefName> {
    RefName::parse(s).map_err(|_| {
        remote_error(
            ErrorCode::InvalidArgument,
            "remote.invalidRef",
            "This is not a valid ref name.",
        )
        .with_detail("ref", s)
    })
}

/// Parses an object id; `Err(InvalidArgument)` otherwise.
pub(crate) fn oid(s: &str) -> Result<Oid> {
    Oid::parse(s).map_err(|_| {
        remote_error(
            ErrorCode::InvalidArgument,
            "remote.invalidOid",
            "This is not a valid object id.",
        )
        .with_detail("oid", s)
    })
}

/// Parses a revision; `Err(InvalidArgument)` otherwise.
pub(crate) fn revspec(s: &str) -> Result<Revspec> {
    Revspec::parse(s).map_err(|_| {
        remote_error(
            ErrorCode::InvalidArgument,
            "remote.invalidRevision",
            "Invalid revision.",
        )
        .with_detail("rev", s)
    })
}

/// The short name of a branch ref (`refs/heads/a/b` → `a/b`).
pub(crate) fn branch_short_name(r: &str) -> &str {
    r.strip_prefix("refs/heads/").unwrap_or(r)
}

/// `name` as a branch ref (`refs/heads/<name>` unless it already is one).
pub(crate) fn full_branch(name: &str) -> String {
    if name.starts_with("refs/heads/") {
        name.to_owned()
    } else {
        format!("refs/heads/{name}")
    }
}

/// `name` as a tag ref (`refs/tags/<name>` unless it already is one).
pub(crate) fn full_tag(name: &str) -> String {
    if name.starts_with("refs/tags/") {
        name.to_owned()
    } else {
        format!("refs/tags/{name}")
    }
}

// ---------------------------------------------------------------------------------------------
// Engine reads
// ---------------------------------------------------------------------------------------------

/// The read side the helpers below use (TS `EngineScope`: `Pick<GitEngine, 'discovery' | 'refs'
/// | 'config'>` and the call's signal).
pub(crate) struct EngineScope<'a> {
    pub(crate) info: &'a RepositoryInfo,
    pub(crate) discovery: &'a Arc<dyn RepositoryDiscoveryPort>,
    pub(crate) refs: &'a Arc<dyn RefsPort>,
    pub(crate) config: &'a Arc<dyn ConfigPort>,
    pub(crate) opts: CallOptions,
}

impl<'a> EngineScope<'a> {
    /// The scope of a session engine.
    pub(crate) fn of(info: &'a RepositoryInfo, engine: &'a GitEngine, opts: CallOptions) -> Self {
        Self {
            info,
            discovery: &engine.discovery,
            refs: &engine.refs,
            config: &engine.config,
            opts,
        }
    }

    /// The scope of a handler's engine.
    pub(crate) fn of_ctx(
        ctx: &'a gitaverse_app_commands::CommandContext,
        opts: CallOptions,
    ) -> Self {
        Self {
            info: ctx.info(),
            discovery: &ctx.engine.discovery,
            refs: &ctx.engine.refs,
            config: &ctx.engine.config,
            opts,
        }
    }

    /// HEAD of the scope's repository.
    pub(crate) async fn head(&self) -> Result<HeadState> {
        self.discovery.head(self.info, &self.opts).await
    }

    /// The local branch ref `name` (`refs/heads/...`), or `None` when it does not exist.
    pub(crate) async fn branch(&self, name: &str) -> Result<Option<Ref>> {
        let listed = self
            .refs
            .list(
                self.info,
                &RefListOptions {
                    patterns: vec![name.to_owned()],
                },
                &self.opts,
            )
            .await?;
        Ok(listed.into_iter().find(|r| r.name.as_str() == name))
    }

    /// Current object ids of `names` (see [`read_refs`]).
    pub(crate) async fn refs_of(&self, names: &[String]) -> Result<BTreeMap<String, Oid>> {
        read_refs(self.refs.as_ref(), self.info, names, &self.opts).await
    }

    /// The effective value of config `key`, or `None`.
    pub(crate) async fn config_value(&self, key: &str) -> Result<Option<String>> {
        self.config.get(self.info, key, &self.opts).await
    }
}

/// Current object ids of `names` (absent refs are missing from the map), read with
/// `for-each-ref` in chunks of 200 patterns so argv stays small even for a fetch that moved
/// thousands of refs. Internal refs are never listed by the engine, so callers never pass them
/// (TS `readRefs`).
///
/// # Errors
///
/// The errors of [`RefsPort::list`].
pub async fn read_refs(
    refs: &dyn RefsPort,
    info: &RepositoryInfo,
    names: &[String],
    opts: &CallOptions,
) -> Result<BTreeMap<String, Oid>> {
    let mut out = BTreeMap::new();
    if names.is_empty() {
        return Ok(out);
    }
    let wanted: HashSet<&str> = names.iter().map(String::as_str).collect();
    for chunk in names.chunks(200) {
        let listed = refs
            .list(
                info,
                &RefListOptions {
                    patterns: chunk.to_vec(),
                },
                opts,
            )
            .await?;
        for r in listed {
            if wanted.contains(r.name.as_str()) {
                out.insert(r.name.as_str().to_owned(), r.oid);
            }
        }
    }
    Ok(out)
}

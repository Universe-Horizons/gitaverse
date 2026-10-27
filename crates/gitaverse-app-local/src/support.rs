//! Helpers shared by the local command handlers and services: errors, parameter validation
//! (the zod schemas of TS), name and path conversion, small engine reads (port of
//! `local/internal/support.ts`).

use std::borrow::Cow;

use gitaverse_app_commands::{CommandContext, ParamIssue, RecordedMessage, Warning, WarningDetail};
use gitaverse_domain::{
    HeadState, Oid, Ref, RefName, RepoPath, RepoRelativePath, Revspec, StashRef,
};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_patch::{HunkSelection, SelectedHunk};
use gitaverse_ports::{Pathspec, RefListOptions};

use crate::types::{HunkSelectionParams, LocalPathList};

/// An `AppError` with a `local.*` message key (TS `localError`; keys are written out in full
/// because kernel message keys are static).
pub(crate) fn local_error(
    code: ErrorCode,
    key: &'static str,
    fallback: impl Into<Cow<'static, str>>,
) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// `Err` shorthand of [`local_error`] (TS `localFail`).
pub(crate) fn local_fail<T>(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
) -> Result<T> {
    Err(local_error(code, key, fallback))
}

/// `UndoConflict`: the repository changed since the command; nothing was changed. `what` goes
/// to `details.what` (TS `undoConflict`).
pub(crate) fn undo_conflict(what: &str) -> AppError {
    local_error(
        ErrorCode::UndoConflict,
        "local.undo.conflict",
        "The repository changed since the operation.",
    )
    .with_detail("what", what)
}

/// A warning with a `local.<code>` message (TS `warning`).
pub(crate) fn warning(code: &str, fallback: &str) -> Warning {
    Warning::new(
        code,
        RecordedMessage::new(format!("local.{code}"), fallback),
    )
}

/// [`warning`] with one detail.
pub(crate) fn warning_with(
    code: &str,
    fallback: &str,
    key: &str,
    value: impl Into<WarningDetail>,
) -> Warning {
    warning(code, fallback).with_detail(key, value)
}

/// Unwraps a value the parameter validation already accepted with the same parser. A failure is
/// a defect: `Internal` (TS `must`, an invariant the executor converts to `Internal`).
pub(crate) fn must<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| {
        AppError::internal(format!(
            "Invariant failed: a validated value was rejected by its parser ({})",
            e.message().key
        ))
    })
}

/// Length in UTF-16 code units (zod's `.min`/`.max` on strings).
pub(crate) fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JavaScript's whitespace (`String.prototype.trim`, regex `\s`): Unicode `White_Space` without
/// U+0085, plus U+FEFF.
pub(crate) fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// JavaScript `trim()`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JavaScript `trimEnd()` (and `replace(/\s+$/, '')`).
pub(crate) fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

/// True when `s` has no NUL and no control characters other than TAB, LF and CR.
pub(crate) fn is_clean_text(s: &str) -> bool {
    !s.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'))
}

/// True for a valid repository-relative path (a trailing `/` of a directory is allowed).
pub(crate) fn is_relative_path(s: &str) -> bool {
    let trimmed = if s.ends_with('/') {
        s.trim_end_matches('/')
    } else {
        s
    };
    !trimmed.is_empty() && RepoRelativePath::parse(trimmed).is_ok()
}

/// Short names starting with `-` would read as options (git refuses them as branch names).
fn complete_ref(
    name: &str,
    prefix: &str,
    key: &'static str,
    fallback: &'static str,
) -> Result<RefName> {
    let full: Cow<'_, str> = if name.starts_with("refs/") {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(format!("{prefix}{name}"))
    };
    match full.strip_prefix(prefix) {
        Some(short) if !short.starts_with('-') => RefName::parse(&full),
        _ => Err(local_error(ErrorCode::InvalidArgument, key, fallback).with_detail("name", name)),
    }
}

/// Full ref name of a branch (`x` -> `refs/heads/x`).
///
/// # Errors
///
/// `InvalidArgument` for a name outside `refs/heads/` or an invalid ref name.
pub(crate) fn branch_ref(name: &str) -> Result<RefName> {
    complete_ref(
        name,
        "refs/heads/",
        "local.branchName",
        "Not a local branch name.",
    )
}

/// Full ref name of a remote-tracking branch (`origin/x` -> `refs/remotes/origin/x`).
pub(crate) fn remote_ref(name: &str) -> Result<RefName> {
    complete_ref(
        name,
        "refs/remotes/",
        "local.remoteBranchName",
        "Not a remote-tracking branch.",
    )
}

/// Full ref name of a tag (`v1` -> `refs/tags/v1`).
pub(crate) fn tag_ref(name: &str) -> Result<RefName> {
    complete_ref(name, "refs/tags/", "local.tagName", "Not a tag name.")
}

/// Literal pathspecs of repository-relative paths (`All` or absent -> the whole tree).
pub(crate) fn pathspecs(paths: Option<&LocalPathList>) -> Vec<Pathspec> {
    match paths.and_then(LocalPathList::paths) {
        None => vec![Pathspec::new(".")],
        Some(list) => path_list(list),
    }
}

/// Literal pathspecs of `paths`.
pub(crate) fn path_list(paths: &[String]) -> Vec<Pathspec> {
    paths.iter().map(Pathspec::new).collect()
}

/// The patch algebra's selection of validated selection params.
pub(crate) fn to_selection(p: &HunkSelectionParams) -> Result<HunkSelection> {
    let path = must(RepoRelativePath::parse(&p.path))?;
    Ok(HunkSelection {
        path,
        hunks: p
            .hunks
            .iter()
            .map(|h| match &h.lines {
                None => SelectedHunk::whole(h.index),
                Some(lines) => SelectedHunk::with_lines(h.index, lines.clone()),
            })
            .collect(),
    })
}

/// A validated revision.
pub(crate) fn rev(s: &str) -> Result<Revspec> {
    must(Revspec::parse(s))
}

/// A validated object id as a revision.
pub(crate) fn rev_of(oid: &Oid) -> Result<Revspec> {
    rev(oid.as_str())
}

/// A validated absolute path.
pub(crate) fn repo_path(path: &str) -> Result<RepoPath> {
    must(RepoPath::parse(path))
}

/// Current HEAD.
pub(crate) async fn read_head(ctx: &CommandContext) -> Result<HeadState> {
    ctx.engine
        .discovery
        .head(ctx.info(), &ctx.call_options())
        .await
}

/// Current HEAD, which must be born (has a commit): the state and its commit.
pub(crate) async fn born_head(ctx: &CommandContext) -> Result<(HeadState, Oid)> {
    let h = read_head(ctx).await?;
    match h.oid.clone() {
        Some(oid) => Ok((h, oid)),
        None => local_fail(
            ErrorCode::PreconditionFailed,
            "local.unbornHead",
            "The repository has no commits yet.",
        ),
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

/// The refs matching `patterns`.
pub(crate) async fn list_refs(ctx: &CommandContext, patterns: &[&str]) -> Result<Vec<Ref>> {
    ctx.engine
        .refs
        .list(
            ctx.info(),
            &RefListOptions {
                patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
            },
            &ctx.call_options(),
        )
        .await
}

/// The ref named `name` exactly, or `None`.
pub(crate) async fn find_ref(ctx: &CommandContext, name: &RefName) -> Result<Option<Ref>> {
    let listed = list_refs(ctx, &[name.as_str()]).await?;
    Ok(listed.into_iter().find(|r| r.name == *name))
}

/// The stash entries, ordered by index.
pub(crate) async fn stash_list(ctx: &CommandContext) -> Result<Vec<StashRef>> {
    let mut list = ctx
        .engine
        .refs
        .stashes(ctx.info(), &ctx.call_options())
        .await?;
    list.sort_by_key(|s| s.index);
    Ok(list)
}

/// The stash entry at `index`.
pub(crate) async fn stash_at(ctx: &CommandContext, index: u32) -> Result<StashRef> {
    let list = stash_list(ctx).await?;
    list.into_iter().find(|s| s.index == index).ok_or_else(|| {
        local_error(
            ErrorCode::NotFound,
            "local.stashMissing",
            "No such stash entry.",
        )
        .with_detail("index", index)
    })
}

// --- parameter validation (the zod schemas) -----------------------------------------------------

/// Collects the validation issues of one parameter object (the zod `safeParse` issues).
#[derive(Debug, Default)]
pub(crate) struct Issues(Vec<ParamIssue>);

impl Issues {
    /// No issues yet.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The issues.
    pub(crate) fn into_vec(self) -> Vec<ParamIssue> {
        self.0
    }

    /// Records an issue at `path` unless `ok`.
    pub(crate) fn check(&mut self, ok: bool, path: &str, message: &str) {
        if !ok {
            self.0.push(ParamIssue::new(path, message));
        }
    }

    /// A string whose UTF-16 length is in `min..=max`.
    pub(crate) fn length(&mut self, s: &str, min: usize, max: usize, path: &str) -> bool {
        let n = js_len(s);
        let ok = n >= min && n <= max;
        self.check(ok, path, "a string of a valid length");
        ok
    }

    /// `relPathSchema`.
    pub(crate) fn rel_path(&mut self, s: &str, path: &str) {
        if self.length(s, 1, 4096, path) {
            self.check(
                is_relative_path(s),
                path,
                "a repository-relative path without `..`, NUL or a leading `/`",
            );
        }
    }

    /// `z.array(relPathSchema).min(min).max(max)`.
    pub(crate) fn rel_paths(&mut self, list: &[String], min: usize, max: usize, path: &str) {
        self.check(
            list.len() >= min && list.len() <= max,
            path,
            "a list of a valid length",
        );
        for (i, p) in list.iter().enumerate() {
            self.rel_path(p, &format!("{path}.{i}"));
        }
    }

    /// `pathListSchema`: `'all'` or 1 to 100 000 relative paths.
    pub(crate) fn path_list(&mut self, list: &LocalPathList, path: &str) {
        if let LocalPathList::Paths(p) = list {
            self.rel_paths(p, 1, 100_000, path);
        }
    }

    /// `absPathSchema`.
    pub(crate) fn abs_path(&mut self, s: &str, path: &str) {
        if self.length(s, 1, 4096, path) {
            self.check(RepoPath::parse(s).is_ok(), path, "an absolute path");
        }
    }

    /// `revSchema`.
    pub(crate) fn rev(&mut self, s: &str, path: &str) {
        if self.length(s, 1, 1024, path) {
            self.check(Revspec::parse(s).is_ok(), path, "a revision");
        }
    }

    /// `oidSchema`.
    pub(crate) fn oid(&mut self, s: &str, path: &str) {
        self.check(Oid::parse(s).is_ok(), path, "an object id");
    }

    /// `messageSchema`: non-empty, no NUL or control characters, at most 1 000 000 units.
    pub(crate) fn message(&mut self, s: &str, path: &str) {
        if self.length(s, 0, 1_000_000, path) {
            self.check(!js_trim(s).is_empty(), path, "a non-empty message");
            self.check(is_clean_text(s), path, "no NUL or control characters");
        }
    }

    /// `shortTextSchema`.
    pub(crate) fn short_text(&mut self, s: &str, path: &str) -> bool {
        if !self.length(s, 0, 4096, path) {
            return false;
        }
        let ok = is_clean_text(s);
        self.check(ok, path, "no control characters");
        ok
    }

    /// `selectionSchema`.
    pub(crate) fn selection(&mut self, sel: &HunkSelectionParams, path: &str) {
        self.rel_path(&sel.path, &format!("{path}.path"));
        self.check(
            !sel.hunks.is_empty(),
            &format!("{path}.hunks"),
            "at least one hunk",
        );
        for (i, h) in sel.hunks.iter().enumerate() {
            if let Some(lines) = &h.lines {
                self.check(
                    !lines.is_empty(),
                    &format!("{path}.hunks.{i}.lines"),
                    "at least one line",
                );
            }
        }
    }

    /// `contextSchema`: 0 to 1000.
    pub(crate) fn context(&mut self, context: u32, path: &str) {
        self.check(context <= 1000, path, "at most 1000 context lines");
    }

    /// `refNameSchema(toRef)`: valid once completed by `to_ref`.
    pub(crate) fn ref_name(&mut self, s: &str, to_ref: fn(&str) -> Result<RefName>, path: &str) {
        if self.length(s, 1, 1024, path) {
            self.check(to_ref(s).is_ok(), path, "a valid ref name");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_names_are_completed_and_dashes_refused() {
        assert_eq!(branch_ref("x").unwrap().as_str(), "refs/heads/x");
        assert_eq!(branch_ref("refs/heads/y").unwrap().as_str(), "refs/heads/y");
        assert_eq!(
            branch_ref("refs/tags/x").unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            branch_ref("-x").unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            remote_ref("origin/x").unwrap().as_str(),
            "refs/remotes/origin/x"
        );
        assert_eq!(tag_ref("v1").unwrap().as_str(), "refs/tags/v1");
        assert!(tag_ref("v1^").is_err());
    }

    #[test]
    fn javascript_text_helpers() {
        assert_eq!(js_len("ü😀"), 3);
        assert_eq!(js_trim("\u{feff} a \n"), "a");
        assert_eq!(js_trim_end("a\u{85}"), "a\u{85}");
        assert!(is_clean_text("a\tb\r\n"));
        assert!(!is_clean_text("a\u{1}"));
        assert!(!is_clean_text("a\0"));
        assert!(is_relative_path("dir/"));
        assert!(!is_relative_path("/"));
        assert!(!is_relative_path("../x"));
        assert_eq!(
            must(Oid::parse("x")).unwrap_err().code(),
            ErrorCode::Internal
        );
    }
}

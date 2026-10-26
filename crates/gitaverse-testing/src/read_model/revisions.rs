//! Revision resolution for the in-memory read model: the subset of gitrevisions(7) unit tests
//! use (port of `read-model/revisions.ts`).
//!
//! Supported: full and abbreviated (at least 4 hex digits, unique) commit ids; `HEAD` and `@`;
//! full ref names and the short forms git tries (`refs/<x>`, `refs/tags/<x>`,
//! `refs/heads/<x>`, `refs/remotes/<x>`, `refs/remotes/<x>/HEAD`), tried before an abbreviated
//! id as git does; `stash@{n}`; and any chain of `~<n>`, `^<n>`, `^`, `~`, `^{}` and
//! `^{commit}` suffixes. Ranges and reflog dates are not revisions here (`UnknownRevision`).

use std::sync::LazyLock;

use gitaverse_domain::{Oid, Ref, StashRef};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use regex::Regex;

use super::commit_index::CommitIndex;

/// What the resolver needs to know about the repository.
pub(crate) struct RevisionContext<'a> {
    pub(crate) index: &'a CommitIndex,
    pub(crate) refs: &'a [Ref],
    pub(crate) stashes: &'a [StashRef],
    /// HEAD's commit, `None` when unborn.
    pub(crate) head: Option<&'a Oid>,
}

fn unknown(rev: &str) -> AppError {
    AppError::new(
        ErrorCode::UnknownRevision,
        Message::new("testing.revision.unknown", "Unknown revision."),
    )
    .with_detail("revision", rev)
}

/// The commit an existing ref finally points at (annotated tags are peeled).
pub(crate) fn ref_target_oid(r: &Ref) -> &Oid {
    r.peeled.as_ref().unwrap_or(&r.oid)
}

/// Looks up a ref by full name or by git's short-name rules.
pub(crate) fn find_ref<'a>(refs: &'a [Ref], name: &str) -> Option<&'a Ref> {
    let candidates = [
        name.to_owned(),
        format!("refs/{name}"),
        format!("refs/tags/{name}"),
        format!("refs/heads/{name}"),
        format!("refs/remotes/{name}"),
        format!("refs/remotes/{name}/HEAD"),
    ];
    candidates
        .iter()
        .find_map(|c| refs.iter().find(|r| r.name.as_str() == c))
}

static SPLIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(.*?)((?:\^\{[A-Za-z0-9_]*\}|[~^][0-9]*)*)$").expect("valid regex")
});
static STEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\^\{[A-Za-z0-9_]*\}|[~^][0-9]*").expect("valid regex"));
static STASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:refs/)?stash@\{([0-9]+)\}$").expect("valid regex"));

fn is_hex_prefix(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn resolve_base(ctx: &RevisionContext<'_>, base: &str, rev: &str) -> Result<Oid> {
    if base == "HEAD" || base == "@" {
        return ctx.head.cloned().ok_or_else(|| unknown(rev));
    }
    if let Some(caps) = STASH.captures(base) {
        let n: Option<u32> = caps.get(1).and_then(|m| m.as_str().parse().ok());
        return ctx
            .stashes
            .iter()
            .find(|s| Some(s.index) == n)
            .map(|s| s.oid.clone())
            .ok_or_else(|| unknown(rev));
    }
    if (base == "stash" || base == "refs/stash")
        && let Some(s) = ctx.stashes.iter().find(|s| s.index == 0)
    {
        return Ok(s.oid.clone());
    }
    let hex = is_hex_prefix(base).then(|| base.to_ascii_lowercase());
    // git's order (get_oid_basic): a full object id, then refs, then an abbreviated id; a ref
    // spelled like a hex prefix wins over the abbreviation.
    if let Some(h) = &hex
        && (h.len() == 40 || h.len() == 64)
        && let Ok(full) = Oid::parse(h)
        && exists(ctx, &full)
    {
        return Ok(full);
    }
    if let Some(r) = find_ref(ctx.refs, base) {
        return Ok(ref_target_oid(r).clone());
    }
    if let Some(h) = &hex {
        let matches = ctx.index.by_prefix(h);
        match matches.as_slice() {
            [one] => return Ok(one.clone()),
            [] => {}
            _ => {
                return Err(AppError::new(
                    ErrorCode::UnknownRevision,
                    Message::new(
                        "testing.revision.ambiguous",
                        "Ambiguous abbreviated object id.",
                    ),
                )
                .with_detail("revision", rev));
            }
        }
    }
    Err(unknown(rev))
}

/// Resolves `rev` to a commit id in `ctx`.
///
/// # Errors
///
/// `UnknownRevision` when the base or any step does not exist.
pub(crate) fn resolve_revision(ctx: &RevisionContext<'_>, rev: &str) -> Result<Oid> {
    let (base, suffix) = SPLIT.captures(rev).map_or((rev, ""), |c| {
        (
            c.get(1).map_or(rev, |m| m.as_str()),
            c.get(2).map_or("", |m| m.as_str()),
        )
    });
    if base.is_empty() || rev.contains("..") || rev.contains(':') {
        return Err(unknown(rev));
    }
    let mut current = resolve_base(ctx, base, rev)?;
    for step in STEP.find_iter(suffix).map(|m| m.as_str()) {
        if step == "^{}" || step == "^{commit}" {
            continue;
        }
        if step.starts_with("^{") {
            return Err(unknown(rev));
        }
        let op = step.chars().next().unwrap_or('^');
        let n: usize = if step.len() > 1 {
            step[1..].parse().map_err(|_| unknown(rev))?
        } else {
            1
        };
        if op == '~' {
            for _ in 0..n {
                let p = parents_of(ctx, &current).into_iter().next();
                match p {
                    Some(p) if exists(ctx, &p) => current = p,
                    _ => return Err(unknown(rev)),
                }
            }
        } else if n > 0 {
            let p = parents_of(ctx, &current).into_iter().nth(n - 1);
            match p {
                Some(p) if exists(ctx, &p) => current = p,
                _ => return Err(unknown(rev)),
            }
        }
    }
    if !exists(ctx, &current) {
        return Err(unknown(rev));
    }
    Ok(current)
}

/// Parents of a commit, or of a stash entry (whose commits are not in the commit list, as in
/// fixture snapshots): base, index and, when present, untracked commit.
fn parents_of(ctx: &RevisionContext<'_>, oid: &Oid) -> Vec<Oid> {
    if let Some(c) = ctx.index.get(oid) {
        return c.parents.clone();
    }
    if let Some(s) = ctx.stashes.iter().find(|s| &s.oid == oid) {
        let mut ps = vec![s.base_oid.clone(), s.index_oid.clone()];
        if let Some(u) = &s.untracked_oid {
            ps.push(u.clone());
        }
        return ps;
    }
    // The index (and untracked) commit of a stash has the stash base as its only parent.
    ctx.stashes
        .iter()
        .find(|s| &s.index_oid == oid || s.untracked_oid.as_ref() == Some(oid))
        .map(|s| vec![s.base_oid.clone()])
        .unwrap_or_default()
}

/// True for a known commit or a commit of a stash entry.
fn exists(ctx: &RevisionContext<'_>, oid: &Oid) -> bool {
    ctx.index.has(oid)
        || ctx
            .stashes
            .iter()
            .any(|s| &s.oid == oid || &s.index_oid == oid || s.untracked_oid.as_ref() == Some(oid))
}

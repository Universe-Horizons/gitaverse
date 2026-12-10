//! Wire parameters to domain values (port of `groups/conversions.ts`). The parameter checks
//! already validated the strings; the domain `parse` functions build the newtypes (they are
//! never built any other way).

use gitaverse_domain::{DiffOptions, Oid, RefName, RepoId, RepoRelativePath, Revspec};
use gitaverse_graph::GraphFilters;
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{CommitQuery, CommitRefs, DiffParent, DiffSpec, Pathspec, Pickaxe};

use crate::schemas::{
    CommitQueryParam, DiffOptionsParam, DiffSpecParam, GraphFiltersParam, RefsParam,
};

/// Parses every item; the first failure wins.
pub(crate) fn parse_all<T>(items: &[String], parse: fn(&str) -> Result<T>) -> Result<Vec<T>> {
    items.iter().map(|s| parse(s)).collect()
}

pub(crate) fn to_oid(s: &str) -> Result<Oid> {
    Oid::parse(s)
}

pub(crate) fn to_ref_name(s: &str) -> Result<RefName> {
    RefName::parse(s)
}

pub(crate) fn to_revspec(s: &str) -> Result<Revspec> {
    Revspec::parse(s)
}

pub(crate) fn to_repo_id(s: &str) -> Result<RepoId> {
    RepoId::parse(s)
}

pub(crate) fn to_path(s: &str) -> Result<RepoRelativePath> {
    RepoRelativePath::parse(s)
}

/// Wire filters to `GraphFilters` (missing lists are empty).
pub(crate) fn to_filters(p: Option<&GraphFiltersParam>) -> Result<GraphFilters> {
    let Some(p) = p else {
        return Ok(GraphFilters::default());
    };
    Ok(GraphFilters {
        hidden: parse_all(p.hidden.as_deref().unwrap_or_default(), to_ref_name)?,
        soloed: parse_all(p.soloed.as_deref().unwrap_or_default(), to_ref_name)?,
        hide_remotes: p.hide_remotes.unwrap_or(false),
        hide_tags: p.hide_tags.unwrap_or(false),
        hide_stashes: p.hide_stashes.unwrap_or(false),
        focus_head: p.focus_head.unwrap_or(false),
        authors: p.authors.clone().unwrap_or_default(),
        first_parent: p.first_parent.unwrap_or(false),
    })
}

/// Wire diff spec to `DiffSpec`.
pub(crate) fn to_diff_spec(p: &DiffSpecParam) -> Result<DiffSpec> {
    Ok(match p {
        DiffSpecParam::Worktree {} => DiffSpec::Worktree,
        DiffSpecParam::Index {} => DiffSpec::Index,
        DiffSpecParam::Head {} => DiffSpec::Head,
        DiffSpecParam::Commit { oid, parent } => DiffSpec::Commit {
            oid: to_oid(oid)?,
            parent: match parent.as_deref() {
                None => None,
                Some("first") => Some(DiffParent::First),
                Some("all") => Some(DiffParent::All),
                Some(other) => Some(DiffParent::Oid(to_oid(other)?)),
            },
        },
        DiffSpecParam::Range { from, to } => DiffSpec::Range {
            from: to_revspec(from)?,
            to: to_revspec(to)?,
        },
        DiffSpecParam::Stash { index } => DiffSpec::Stash { index: *index },
        DiffSpecParam::CommitVsWorktree { oid } => DiffSpec::CommitVsWorktree { oid: to_oid(oid)? },
    })
}

/// Wire diff options to `DiffOptions` (absent fields left out).
pub(crate) fn to_diff_options(p: Option<&DiffOptionsParam>) -> DiffOptions {
    p.map(DiffOptionsParam::to_domain).unwrap_or_default()
}

/// Wire commit query to `CommitQuery`.
pub(crate) fn to_commit_query(p: &CommitQueryParam) -> Result<CommitQuery> {
    Ok(CommitQuery {
        text: p.text.clone(),
        text_in: p.text_in.clone(),
        pickaxe: p.pickaxe.as_ref().map(|x| Pickaxe {
            text: x.text.clone(),
            regex: x.regex.unwrap_or(false),
        }),
        grep_regex: p.grep_regex.unwrap_or(false),
        authors: p.authors.clone().unwrap_or_default(),
        paths: p
            .paths
            .as_ref()
            .map(|paths| {
                paths
                    .iter()
                    .map(|x| Pathspec {
                        path: x.path.clone(),
                        magic: x.magic,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        since: p.since,
        until: p.until,
        refs: match &p.refs {
            None => None,
            Some(RefsParam::All) => Some(CommitRefs::All),
            Some(RefsParam::Revs(revs)) => Some(CommitRefs::Revs(parse_all(revs, to_revspec)?)),
        },
        sha_prefix: p.sha_prefix.clone(),
        ..CommitQuery::default()
    })
}

/// `NotFound` for a repository id that is not open.
pub(crate) fn repo_not_open(repo_id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("error.api.repoNotOpen", "Repository {repoId} is not open.")
            .with_param("repoId", repo_id.to_owned()),
    )
}

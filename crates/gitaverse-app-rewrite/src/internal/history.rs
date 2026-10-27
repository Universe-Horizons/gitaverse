//! History reads of the rewrite commands: the commits of a range in replay order, and the
//! "rewrites published commits" warning (F-044 applied to rebases). Port of
//! `rewrite/internal/history.ts`.

use std::collections::{BinaryHeap, HashMap, HashSet};

use futures_lite::StreamExt;
use gitaverse_app_commands::Warning;
use gitaverse_app_queries::{PublishedStateService, QuerySession};
use gitaverse_domain::{CommitSummary, Oid, RepositoryInfo, Revspec};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{CommitLogPort, CommitQuery, CommitRefs};

use super::support::{is_abort, rewrite_error, warning};

/// Most commits a range read accepts (a rebase plan of more is refused).
pub(crate) const MAX_RANGE_COMMITS: usize = 10_000;

/// A range read: the commits and whether the cap cut it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RangeCommits {
    /// Oldest first, parents before children (topological).
    pub(crate) commits: Vec<CommitSummary>,
    /// True when more than `limit` commits matched (only the newest were read).
    pub(crate) truncated: bool,
}

/// The commits of `range` (a `<base>..<tip>` or a single tip for everything reachable), oldest
/// first in topological order (ties keep git's order).
pub(crate) async fn range_commits(
    log: &dyn CommitLogPort,
    repo: &RepositoryInfo,
    range: &Revspec,
    limit: usize,
    opts: &CallOptions,
) -> Result<RangeCommits> {
    let query = CommitQuery {
        refs: Some(CommitRefs::Revs(vec![range.clone()])),
        limit: Some(u32::try_from(limit.saturating_add(1)).unwrap_or(u32::MAX)),
        ..CommitQuery::default()
    };
    let mut stream = log.search(repo, &query, opts);
    let completion = stream.completion();
    let mut newest_first: Vec<CommitSummary> = Vec::new();
    while let Some(c) = stream.next().await {
        if newest_first.len() > limit {
            stream.cancel();
            break;
        }
        newest_first.push(c);
    }
    drop(stream);
    let done = completion.await;
    let truncated = newest_first.len() > limit;
    if let Err(e) = done
        && !truncated
    {
        return Err(e);
    }
    if opts.cancel.is_cancelled() {
        return Err(AppError::cancelled());
    }
    newest_first.truncate(limit);
    Ok(RangeCommits {
        commits: topo_oldest_first(&newest_first),
        truncated,
    })
}

/// Orders commits parents-first (Kahn's algorithm over the parent edges inside the set); among
/// commits that are ready at the same time the older position in `newest_first` comes first.
/// O(n log n), also for wide histories (a max-heap on the position).
pub(crate) fn topo_oldest_first(newest_first: &[CommitSummary]) -> Vec<CommitSummary> {
    let mut index: HashMap<&Oid, usize> = HashMap::new();
    for (i, c) in newest_first.iter().enumerate() {
        index.insert(&c.oid, i);
    }
    let mut pending: HashMap<&Oid, usize> = HashMap::new();
    let mut children: HashMap<&Oid, Vec<&Oid>> = HashMap::new();
    for c in newest_first {
        let mut seen: HashSet<&Oid> = HashSet::new();
        let inside: Vec<&Oid> = c
            .parents
            .iter()
            .filter(|p| seen.insert(*p) && index.contains_key(*p))
            .collect();
        pending.insert(&c.oid, inside.len());
        for p in inside {
            children.entry(p).or_default().push(&c.oid);
        }
    }
    let mut heap: BinaryHeap<usize> = BinaryHeap::new();
    for (i, c) in newest_first.iter().enumerate() {
        if pending.get(&c.oid) == Some(&0) {
            heap.push(i);
        }
    }
    let mut out = Vec::with_capacity(newest_first.len());
    while let Some(i) = heap.pop() {
        let Some(c) = newest_first.get(i) else {
            continue;
        };
        out.push(c.clone());
        for child in children.get(&c.oid).map(Vec::as_slice).unwrap_or_default() {
            let left = pending.get(*child).copied().unwrap_or(0).saturating_sub(1);
            pending.insert(child, left);
            if left == 0 {
                heap.push(index.get(*child).copied().unwrap_or(0));
            }
        }
    }
    out
}

/// Commits of the set none of whose parents is in the set (the oldest ones).
pub(crate) fn roots_of(commits: &[CommitSummary]) -> Vec<Oid> {
    let inside: HashSet<&Oid> = commits.iter().map(|c| &c.oid).collect();
    commits
        .iter()
        .filter(|c| c.parents.iter().all(|p| !inside.contains(p)))
        .map(|c| c.oid.clone())
        .collect()
}

/// A warning when one of `oids` is published (on a remote-tracking branch). Published state is
/// closed under ancestry, so callers pass the oldest commits a command rewrites. A failing check
/// is not fatal (logged, no warning); cancellation is returned.
pub(crate) async fn published_warning(
    session: &QuerySession,
    published: &PublishedStateService,
    oids: &[Oid],
    opts: &CallOptions,
) -> Result<Vec<Warning>> {
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let answers = match published.is_published(session, oids, opts).await {
        Ok(a) => a,
        Err(e) if is_abort(&e) => return Err(e),
        Err(e) => {
            tracing::debug!(code = e.code().as_str(), "published check failed");
            return Ok(Vec::new());
        }
    };
    let hits: Vec<&str> = oids
        .iter()
        .filter(|oid| answers.iter().any(|(o, p)| o == *oid && *p))
        .map(Oid::as_str)
        .collect();
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![
        warning(
            "rewrite.rewritesPublished",
            "The rebase rewrites commits that were already pushed; others may have them.",
        )
        .with_detail("commits", hits.join(",")),
    ])
}

/// `InvalidArgument` (`rewrite.rangeTooLarge`) for a range above the limit.
pub(crate) fn range_too_large(limit: usize) -> AppError {
    rewrite_error(
        ErrorCode::InvalidArgument,
        "rewrite.rangeTooLarge",
        "The range has too many commits to rebase interactively.",
    )
    .with_detail("limit", limit)
}

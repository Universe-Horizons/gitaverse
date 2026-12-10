//! The revisions the Since control offers (design.md section 8): HEAD, 10 and 50 commits ago,
//! 7, 30 and 90 days before HEAD's date, and the five newest tags.

use futures_lite::StreamExt;
use gitaverse_domain::{Commit, Oid, RefKind, RefObjectType, RepoId, RepositoryInfo, Revspec};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{CommitQuery, CommitRefs, GitEngine, RefListOptions};

use crate::ages::DAY_SECONDS;
use crate::records::{Baselines, RevInfo};
use crate::service::ArchitectureService;

/// The commit counts the Since control offers.
pub(crate) const COMMITS_AGO: [u32; 2] = [10, 50];

/// The day counts the Since control offers.
pub(crate) const DAYS_AGO: [u32; 3] = [7, 30, 90];

/// The most tags offered.
pub(crate) const MAX_TAGS: usize = 5;

/// A commit as a baseline: its id, its author time and its subject.
pub(crate) fn rev_info(commit: &Commit) -> RevInfo {
    RevInfo {
        oid: commit.oid.as_str().to_owned(),
        time: commit.author.time,
        summary: commit.subject.clone(),
    }
}

/// `rev` resolved to a commit, `None` when it does not resolve.
async fn resolve_opt(
    engine: &GitEngine,
    info: &RepositoryInfo,
    rev: &str,
    opts: &CallOptions,
) -> Result<Option<Oid>> {
    match engine
        .log
        .rev_parse(info, &Revspec::parse(rev)?, opts)
        .await
    {
        Ok(oid) => Ok(Some(oid)),
        Err(e) if e.code() == ErrorCode::UnknownRevision || e.code() == ErrorCode::NotFound => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

impl ArchitectureService {
    /// The revisions the Since control offers in the open repository `repo`, each with its
    /// commit, author time and subject: HEAD; `HEAD~10` and `HEAD~50` when they exist; the
    /// newest commit of HEAD's history at or before HEAD's date minus 7, 30 and 90 days when
    /// there is one; the five newest tags by their commit's date (ancestors of HEAD or not),
    /// each resolved to its commit. Entries that do not exist are left out.
    ///
    /// # Errors
    ///
    /// `NotFound` (`architecture.repoNotOpen`) when the repository is not open; `Cancelled`;
    /// the engine's errors.
    pub async fn baselines(&self, repo: &RepoId, opts: &CallOptions) -> Result<Baselines> {
        let (info, engine) = self.resolve(repo)?;
        let mut out = Baselines {
            tags: tags(&engine, &info, opts).await?,
            ..Baselines::default()
        };
        let Some(head_oid) = resolve_opt(&engine, &info, "HEAD", opts).await? else {
            return Ok(out);
        };
        let head = rev_info(&engine.log.commit(&info, &head_oid, opts).await?);
        for n in COMMITS_AGO {
            opts.cancel.check()?;
            let rev = format!("{}~{n}", head_oid.as_str());
            if let Some(oid) = resolve_opt(&engine, &info, &rev, opts).await? {
                let commit = engine.log.commit(&info, &oid, opts).await?;
                out.commits_ago.push((n, rev_info(&commit)));
            }
        }
        for d in DAYS_AGO {
            opts.cancel.check()?;
            let query = CommitQuery {
                until: Some(head.time.saturating_sub(i64::from(d) * DAY_SECONDS)),
                limit: Some(1),
                refs: Some(CommitRefs::Revs(vec![Revspec::parse(head_oid.as_str())?])),
                ..CommitQuery::default()
            };
            let mut found = engine.log.search(&info, &query, opts);
            let first = found.next().await;
            found.cancel();
            if first.is_none() {
                found.completion().await?;
            }
            if let Some(summary) = first {
                out.days_ago.push((
                    d,
                    RevInfo {
                        oid: summary.oid.as_str().to_owned(),
                        time: summary.author.time,
                        summary: summary.subject,
                    },
                ));
            }
        }
        out.head = Some(head);
        Ok(out)
    }
}

/// The five newest tags by their commit's date (then by name), each with its commit. A tag of
/// something that is not a commit is left out.
async fn tags(
    engine: &GitEngine,
    info: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<Vec<(String, RevInfo)>> {
    let list = RefListOptions {
        patterns: vec!["refs/tags/".to_owned()],
    };
    let refs = engine.refs.list(info, &list, opts).await?;
    let mut tagged: Vec<(String, Oid)> = refs
        .into_iter()
        .filter(|r| r.name.kind() == RefKind::Tag)
        .filter_map(|r| {
            let target = match r.object_type {
                RefObjectType::Commit => Some(r.oid),
                RefObjectType::Tag => r.peeled,
                RefObjectType::Tree | RefObjectType::Blob => None,
            }?;
            Some((r.name.short().to_owned(), target))
        })
        .collect();
    tagged.sort();
    let oids: Vec<Oid> = tagged.iter().map(|(_, oid)| oid.clone()).collect();
    let commits: Vec<Option<Commit>> = match engine.log.commits(info, &oids, opts).await {
        Ok(commits) if commits.len() == oids.len() => commits.into_iter().map(Some).collect(),
        Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
        // One of them names no commit: one at a time, leaving that one out.
        _ => {
            let mut each = Vec::with_capacity(oids.len());
            for oid in &oids {
                opts.cancel.check()?;
                each.push(match engine.log.commit(info, oid, opts).await {
                    Ok(commit) => Some(commit),
                    Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
                    Err(_) => None,
                });
            }
            each
        }
    };
    let mut out: Vec<(String, RevInfo)> = tagged
        .into_iter()
        .zip(commits)
        .filter_map(|((name, _), commit)| commit.map(|c| (name, rev_info(&c))))
        .collect();
    out.sort_by(|a, b| b.1.time.cmp(&a.1.time).then_with(|| a.0.cmp(&b.0)));
    out.truncate(MAX_TAGS);
    Ok(out)
}

#[cfg(test)]
#[path = "baselines_tests.rs"]
mod tests;

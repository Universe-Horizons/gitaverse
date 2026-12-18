//! "Fairly new": the commit in which each young part of HEAD's model first appears
//! (design.md section 8), by a bounded bisection of HEAD's first-parent history. The same
//! history reader and bisection serve the removals (`removals.rs`): the commit in which a part
//! of a baseline disappears.

use std::collections::{BTreeMap, BTreeSet};

use futures_lite::StreamExt;
use gitaverse_app_analysis::repo_key;
use gitaverse_domain::{Oid, RepoId, RepositoryInfo, Revspec};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{GitEngine, GraphQuery};

use crate::model::{ArchModel, ElementId};
use crate::records::{Ages, FirstSeen, RevInfo};
use crate::service::ArchitectureService;

/// The window of [`ArchitectureService::ages`], in days before HEAD's date.
pub(crate) const WINDOW_DAYS: u32 = 90;

/// Seconds in a day.
pub(crate) const DAY_SECONDS: i64 = 86_400;

/// The limits of [`ArchitectureService::ages`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AgeLimits {
    /// The most commits of the window.
    pub(crate) commits: usize,
    /// The most models read beyond the first two (HEAD's and the window's oldest).
    pub(crate) models: u32,
}

impl Default for AgeLimits {
    /// 512 commits, 10 models.
    fn default() -> Self {
        Self {
            commits: 512,
            models: 10,
        }
    }
}

/// Every id of the elements of `model`: the system, actors, external systems, containers,
/// components, entities, relations, environments, pipelines and their jobs, flows and
/// configuration names.
pub(crate) fn element_ids(model: &ArchModel) -> BTreeSet<ElementId> {
    let mut ids = BTreeSet::new();
    ids.insert(model.system.id.clone());
    ids.extend(model.actors.iter().map(|a| a.id.clone()));
    ids.extend(model.externals.iter().map(|a| a.id.clone()));
    ids.extend(model.containers.iter().map(|a| a.id.clone()));
    ids.extend(model.components.iter().map(|a| a.id.clone()));
    ids.extend(model.entities.iter().map(|a| a.id.clone()));
    ids.extend(model.relations.iter().map(|a| a.id.clone()));
    ids.extend(model.environments.iter().map(|a| a.id.clone()));
    for p in &model.pipelines {
        ids.insert(p.id.clone());
        ids.extend(p.jobs.iter().map(|j| j.id.clone()));
    }
    ids.extend(model.flows.iter().map(|a| a.id.clone()));
    ids.extend(model.config.iter().map(crate::model::ConfigKey::id));
    ids
}

/// Which way the parts of a bisection change from a range's older end to its newer end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    /// The older end lacks them and the newer end holds them: where a part first appears.
    Appears,
    /// The older end holds them and the newer end lacks them: where a part is removed.
    Disappears,
}

/// HEAD's first-parent history down to the window's oldest commit, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
    /// The commits, HEAD first.
    commits: Vec<RevInfo>,
    /// More commits than the limit came before one old enough.
    cut: bool,
    /// The history ends inside the window: the last commit is the root commit.
    reaches_root: bool,
}

/// A range of a first-parent history (indices into it, HEAD at 0): the commit at `older` and the
/// one at `newer` differ on `ids` the way the bisection's [`Direction`] says (for the ages, the
/// older lacks them and the newer holds them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) older: usize,
    pub(crate) newer: usize,
    pub(crate) ids: BTreeSet<ElementId>,
}

impl Range {
    pub(crate) const fn width(&self) -> usize {
        self.older.saturating_sub(self.newer)
    }
}

/// What one answer is being made with.
pub(crate) struct Run<'a> {
    pub(crate) info: &'a RepositoryInfo,
    pub(crate) engine: &'a GitEngine,
    pub(crate) commits: &'a [RevInfo],
    /// Models read so far.
    pub(crate) probes: u32,
    /// Models beyond the first two still allowed.
    pub(crate) left: u32,
}

/// The commit at index `i` of `commits`.
pub(crate) fn at(commits: &[RevInfo], i: usize) -> Result<&RevInfo> {
    commits
        .get(i)
        .ok_or_else(|| AppError::internal("an index outside the window"))
}

impl ArchitectureService {
    /// For every element of HEAD's model that is younger than the window (HEAD's first-parent
    /// history of the 90 days before HEAD's date, at most 512 commits), the commit in which it
    /// first appears: `by` that commit, `after` the newest commit known to lack it, `exact` when
    /// the two are neighbours. The models of HEAD and of the window's oldest commit are read,
    /// then the parts the oldest lacks are bisected, widest range first, until each is pinned
    /// between neighbours or ten more models were read; a part still in a wider range is given
    /// as that range (`exact` false), never as a guess. When the history starts inside the
    /// window, the parts of the root commit are dated by it. Every time is a commit's author
    /// time.
    ///
    /// The answer is kept per HEAD commit; when HEAD has moved on along its first-parent chain,
    /// the stored answer is the start: only the parts HEAD's model has beyond that head's model
    /// are dated, and the models left narrow the stored ranges that are not exact yet.
    ///
    /// # Errors
    ///
    /// `NotFound` (`architecture.repoNotOpen`) when the repository is not open;
    /// `UnknownRevision` in a repository without a commit; `Cancelled` (checked before every
    /// model); `Internal` for a defect of the assembler; the engine's errors.
    pub async fn ages(&self, repo: &RepoId, opts: &CallOptions) -> Result<Ages> {
        let (info, engine) = self.resolve(repo)?;
        let head = engine
            .log
            .rev_parse(&info, &Revspec::parse("HEAD")?, opts)
            .await?;
        let key = repo_key(&info);
        match self.cache.ages(&key, head.as_str(), opts).await {
            Ok(Some(stored)) => return Ok(stored),
            Ok(None) => {}
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) => tracing::debug!(code = %e.code(), "architecture: stored ages cannot be read"),
        }
        let window = self.window(&info, &engine, &head, opts).await?;
        let previous = self.previous(&key, &window, opts).await?;
        let mut run = Run {
            info: &info,
            engine: &engine,
            commits: &window.commits,
            probes: 0,
            left: self.age_limits.models,
        };
        let parts = match previous {
            Some((index, stored)) => self.since(&mut run, index, stored, opts).await?,
            None => {
                self.first_answer(&mut run, window.reaches_root, opts)
                    .await?
            }
        };
        let ages = Ages {
            head: head.as_str().to_owned(),
            window_days: WINDOW_DAYS,
            parts,
            probes: run.probes,
            cut: window.cut,
        };
        match self.cache.put_ages(&key, &ages, opts).await {
            Ok(()) => {}
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) => tracing::debug!(code = %e.code(), "architecture: ages cannot be stored"),
        }
        tracing::debug!(
            parts = ages.parts.len(),
            probes = ages.probes,
            cut = ages.cut,
            commits = window.commits.len(),
            "architecture: ages"
        );
        Ok(ages)
    }

    /// HEAD's first-parent history from the graph port, down to the newest commit at or before
    /// HEAD's date minus the window (the root commit when the history is shorter), at most the
    /// commit limit.
    async fn window(
        &self,
        info: &RepositoryInfo,
        engine: &GitEngine,
        head: &Oid,
        opts: &CallOptions,
    ) -> Result<Window> {
        let limit = self.age_limits.commits;
        let mut commits = first_parent(info, engine, head, limit.saturating_add(1), opts).await?;
        let Some(first) = commits.first() else {
            return Err(AppError::internal("HEAD's history holds no commit"));
        };
        let cutoff = first
            .time
            .saturating_sub(i64::from(WINDOW_DAYS) * DAY_SECONDS);
        if let Some(pos) = commits.iter().take(limit).position(|c| c.time <= cutoff) {
            commits.truncate(pos + 1);
            return Ok(Window {
                commits,
                cut: false,
                reaches_root: false,
            });
        }
        if commits.len() > limit {
            commits.truncate(limit);
            return Ok(Window {
                commits,
                cut: true,
                reaches_root: false,
            });
        }
        Ok(Window {
            commits,
            cut: false,
            reaches_root: true,
        })
    }

    /// The newest stored answer whose head is in the window below HEAD, with its index.
    async fn previous(
        &self,
        key: &str,
        window: &Window,
        opts: &CallOptions,
    ) -> Result<Option<(usize, Ages)>> {
        let heads = match self.cache.ages_heads(key, opts).await {
            Ok(heads) => heads,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(_) => return Ok(None),
        };
        let mut found: Option<(usize, String)> = None;
        for head in heads {
            let Some(index) = window.commits.iter().position(|c| c.oid == head) else {
                continue;
            };
            if index > 0 && found.as_ref().is_none_or(|(i, _)| index < *i) {
                found = Some((index, head));
            }
        }
        let Some((index, head)) = found else {
            return Ok(None);
        };
        match self.cache.ages(key, &head, opts).await {
            Ok(stored) => Ok(stored.map(|s| (index, s))),
            Err(e) if e.code() == ErrorCode::Cancelled => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// The ids of the model at `commits[index]`, counted as a probe.
    pub(crate) async fn ids_at(
        &self,
        run: &mut Run<'_>,
        index: usize,
        opts: &CallOptions,
    ) -> Result<BTreeSet<ElementId>> {
        opts.cancel.check()?;
        let oid = Oid::parse(&at(run.commits, index)?.oid)?;
        let found = self.model_at(run.info, run.engine, &oid, opts).await?;
        run.probes = run.probes.saturating_add(1);
        Ok(element_ids(&found.model))
    }

    /// The first answer for a repository: HEAD's model against the window's oldest, then the
    /// bisection.
    async fn first_answer(
        &self,
        run: &mut Run<'_>,
        reaches_root: bool,
        opts: &CallOptions,
    ) -> Result<BTreeMap<ElementId, FirstSeen>> {
        let oldest = run.commits.len().saturating_sub(1);
        let head_ids = self.ids_at(run, 0, opts).await?;
        let old_ids = if oldest == 0 {
            head_ids.clone()
        } else {
            self.ids_at(run, oldest, opts).await?
        };
        let mut parts = BTreeMap::new();
        if reaches_root {
            let root = at(run.commits, oldest)?;
            for id in head_ids.intersection(&old_ids) {
                parts.insert(
                    id.clone(),
                    FirstSeen {
                        by: root.clone(),
                        after: None,
                        exact: true,
                    },
                );
            }
        }
        let young: BTreeSet<ElementId> = head_ids.difference(&old_ids).cloned().collect();
        let work = vec![Range {
            older: oldest,
            newer: 0,
            ids: young,
        }];
        for r in self.bisect(run, work, Direction::Appears, opts).await? {
            record(run.commits, &r, &mut parts)?;
        }
        Ok(parts)
    }

    /// An answer that starts from the stored answer of the commit at `index` (on HEAD's
    /// first-parent chain): its entries stay, the parts HEAD's model has beyond that commit's
    /// model are dated between the two, and the models left narrow the stored ranges.
    async fn since(
        &self,
        run: &mut Run<'_>,
        index: usize,
        stored: Ages,
        opts: &CallOptions,
    ) -> Result<BTreeMap<ElementId, FirstSeen>> {
        let head_ids = self.ids_at(run, 0, opts).await?;
        let then_ids = self.ids_at(run, index, opts).await?;
        let commits = run.commits;
        let position = |oid: &str| commits.iter().position(|c| c.oid == oid);
        // Entries of parts HEAD still has, dated by a commit of the window.
        let mut parts: BTreeMap<ElementId, FirstSeen> = stored
            .parts
            .into_iter()
            .filter(|(id, seen)| head_ids.contains(id) && position(&seen.by.oid).is_some())
            .collect();
        let young: BTreeSet<ElementId> = head_ids.difference(&then_ids).cloned().collect();
        let work = vec![Range {
            older: index,
            newer: 0,
            ids: young,
        }];
        for r in self.bisect(run, work, Direction::Appears, opts).await? {
            record(commits, &r, &mut parts)?;
        }
        // The ranges that are not exact yet, grouped by their two ends.
        let mut open: BTreeMap<(usize, usize), BTreeSet<ElementId>> = BTreeMap::new();
        for (id, seen) in &parts {
            if seen.exact {
                continue;
            }
            let ends = seen
                .after
                .as_ref()
                .and_then(|a| position(&a.oid))
                .zip(position(&seen.by.oid));
            if let Some((older, newer)) = ends
                && older > newer
            {
                open.entry((older, newer)).or_default().insert(id.clone());
            }
        }
        let work: Vec<Range> = open
            .into_iter()
            .map(|((older, newer), ids)| Range { older, newer, ids })
            .collect();
        for r in self.bisect(run, work, Direction::Appears, opts).await? {
            record(commits, &r, &mut parts)?;
        }
        Ok(parts)
    }

    /// Bisects `work`, widest range first, and answers the ranges it ends with: a range of
    /// neighbours is done (its ids are pinned); another reads the model at its middle commit
    /// (while models are left, each one counted in `run`) and splits its ids into the older half
    /// and the newer half by what the middle holds: a part that appears and is held there
    /// appeared in the older half, a part that disappears and is held there went in the newer
    /// half. What is left when the models run out is answered as the wider ranges it is in.
    ///
    /// # Errors
    ///
    /// `Cancelled` (checked before every model); `model_at`'s errors.
    pub(crate) async fn bisect(
        &self,
        run: &mut Run<'_>,
        mut work: Vec<Range>,
        direction: Direction,
        opts: &CallOptions,
    ) -> Result<Vec<Range>> {
        work.retain(|r| !r.ids.is_empty() && r.older > r.newer);
        let mut done = Vec::new();
        loop {
            // Neighbours cost nothing.
            let (pinned, rest): (Vec<Range>, Vec<Range>) =
                work.into_iter().partition(|r| r.width() == 1);
            work = rest;
            done.extend(pinned);
            if work.is_empty() || run.left == 0 {
                break;
            }
            // The widest first; among equals, the first in the list.
            let mut widest = 0;
            for (i, r) in work.iter().enumerate() {
                if work.get(widest).is_some_and(|w| r.width() > w.width()) {
                    widest = i;
                }
            }
            let range = work.remove(widest);
            let middle = range.newer + range.width() / 2;
            let held = self.ids_at(run, middle, opts).await?;
            run.left = run.left.saturating_sub(1);
            let held_is_older = direction == Direction::Appears;
            let (older_half, newer_half): (BTreeSet<ElementId>, BTreeSet<ElementId>) = range
                .ids
                .into_iter()
                .partition(|id| held.contains(id) == held_is_older);
            for r in [
                Range {
                    older: range.older,
                    newer: middle,
                    ids: older_half,
                },
                Range {
                    older: middle,
                    newer: range.newer,
                    ids: newer_half,
                },
            ] {
                if !r.ids.is_empty() {
                    work.push(r);
                }
            }
        }
        done.extend(work);
        Ok(done)
    }
}

/// The first-parent history from `head` through the graph port, newest first: at most `limit`
/// commits, each with its author time and the first line of its message.
///
/// # Errors
///
/// `Internal` when the history holds no commit; the graph port's errors.
pub(crate) async fn first_parent(
    info: &RepositoryInfo,
    engine: &GitEngine,
    head: &Oid,
    limit: usize,
    opts: &CallOptions,
) -> Result<Vec<RevInfo>> {
    let query = GraphQuery {
        include: vec![Revspec::parse(head.as_str())?],
        first_parent: true,
        limit: Some(u32::try_from(limit).unwrap_or(u32::MAX)),
        ..GraphQuery::default()
    };
    let mut stream = engine.graph.stream(info, &query, opts);
    let mut commits: Vec<RevInfo> = Vec::new();
    while let Some(batch) = stream.next().await {
        let len = batch.oid_len();
        if len == 0 {
            continue;
        }
        for ((raw, time), subject) in batch
            .oids
            .chunks_exact(len)
            .zip(&batch.author_times)
            .zip(&batch.subjects)
        {
            commits.push(RevInfo {
                oid: Oid::from_bytes(raw)?.as_str().to_owned(),
                time: *time,
                summary: subject.clone(),
            });
        }
    }
    stream.completion().await?;
    drop(stream);
    if commits.is_empty() {
        return Err(AppError::internal("HEAD's history holds no commit"));
    }
    Ok(commits)
}

/// Answers each id of `range`: by its newer end, after its older end, exact for neighbours.
fn record(
    commits: &[RevInfo],
    range: &Range,
    parts: &mut BTreeMap<ElementId, FirstSeen>,
) -> Result<()> {
    let by = at(commits, range.newer)?;
    let after = at(commits, range.older)?;
    for id in &range.ids {
        parts.insert(
            id.clone(),
            FirstSeen {
                by: by.clone(),
                after: Some(after.clone()),
                exact: range.width() == 1,
            },
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "ages_tests.rs"]
mod tests;

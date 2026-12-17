//! "Removed by": the commit in which each part of a baseline that HEAD's model lacks was
//! removed (decision D8 of 2026-12-17), by the bounded bisection of the ages (`ages.rs`) run the
//! other way.

use std::collections::{BTreeMap, BTreeSet};

use gitaverse_domain::{RepoId, Revspec};
use gitaverse_kernel::{CallOptions, Result};

use crate::ages::{Direction, Range, Run, at, first_parent};
use crate::model::ElementId;
use crate::records::{Removals, RemovedBy};
use crate::service::ArchitectureService;

impl ArchitectureService {
    /// For each of `ids` that the model of the commit `base` resolves to holds and HEAD's model
    /// lacks, the commit that removed it: `by` the oldest commit known to lack it, `last` the
    /// newest known to hold it, `exact` when `last` is `by`'s first parent.
    ///
    /// HEAD's first-parent history is read from the graph port down to `base`'s commit (at most
    /// 512 commits); the models of HEAD and of the base are read (from the cache of models when
    /// they were read before), then the parts are bisected as the ages are, widest range first,
    /// until each is pinned between neighbours or ten more models were read; a part still in a
    /// wider range is given as that range (`exact` false), never as a guess. A base that is not
    /// on HEAD's first-parent chain within the limit, or that is HEAD, gives no parts and no
    /// error. Nothing is stored: the models read are cached as every model at a commit is.
    ///
    /// # Errors
    ///
    /// `NotFound` (`architecture.repoNotOpen`) when the repository is not open;
    /// `InvalidArgument` for a revision that could never be one; `UnknownRevision` when `base`
    /// does not resolve to a commit, and in a repository without a commit; `Cancelled` (checked
    /// before every model); `Internal` for a defect of the assembler; the engine's errors.
    pub async fn removals(
        &self,
        repo: &RepoId,
        base: &str,
        ids: &[ElementId],
        opts: &CallOptions,
    ) -> Result<Removals> {
        let (info, engine) = self.resolve(repo)?;
        let base_oid = engine
            .log
            .rev_parse(&info, &Revspec::parse(base)?, opts)
            .await?;
        let head = engine
            .log
            .rev_parse(&info, &Revspec::parse("HEAD")?, opts)
            .await?;
        let mut out = Removals {
            head: head.as_str().to_owned(),
            base: base_oid.as_str().to_owned(),
            parts: BTreeMap::new(),
        };
        if ids.is_empty() || base_oid == head {
            return Ok(out);
        }
        let commits = first_parent(&info, &engine, &head, self.age_limits.commits, opts).await?;
        let Some(index) = commits.iter().position(|c| c.oid == out.base) else {
            tracing::debug!(
                commits = commits.len(),
                "architecture: the baseline is not on HEAD's first-parent chain"
            );
            return Ok(out);
        };
        let mut run = Run {
            info: &info,
            engine: &engine,
            commits: &commits,
            probes: 0,
            left: self.age_limits.models,
        };
        let head_ids = self.ids_at(&mut run, 0, opts).await?;
        let base_ids = self.ids_at(&mut run, index, opts).await?;
        let gone: BTreeSet<ElementId> = ids
            .iter()
            .filter(|id| base_ids.contains(*id) && !head_ids.contains(*id))
            .cloned()
            .collect();
        let work = vec![Range {
            older: index,
            newer: 0,
            ids: gone,
        }];
        for r in self
            .bisect(&mut run, work, Direction::Disappears, opts)
            .await?
        {
            let by = at(&commits, r.newer)?;
            let last = at(&commits, r.older)?;
            let exact = r.width() == 1;
            for id in r.ids {
                out.parts.insert(
                    id,
                    RemovedBy {
                        by: by.clone(),
                        last: last.clone(),
                        exact,
                    },
                );
            }
        }
        tracing::debug!(
            parts = out.parts.len(),
            probes = run.probes,
            commits = commits.len(),
            "architecture: removals"
        );
        Ok(out)
    }
}

#[cfg(test)]
#[path = "removals_tests.rs"]
mod tests;

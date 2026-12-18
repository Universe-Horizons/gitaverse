//! Quick summaries of several folders, for the folder home (ui-spec.md section 12): the saved
//! model with its overrides applied when there is one, else a quick read of the folder's
//! manifests, else nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use futures_lite::future::poll_fn;
use gitaverse_arch_detect::{Budget, product_of_image};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};

use crate::model::{
    ArchDocument, ArchModel, ArchSummary, ContainerKind, ElementId, Override, apply_overrides,
    summary,
};
use crate::records::{Drift, Progress, RootSummary, SummarySource};
use crate::service::ArchitectureService;
use crate::walk::Limits;

/// The walk of a quick read: the 2,000 files the quick budget lists, and as many directories.
/// The walk is breadth first, so what it keeps is what is nearest the root, where the manifests
/// are.
pub(crate) const QUICK_LIMITS: Limits = Limits {
    max_dirs: 2_000,
    max_files: 2_000,
};

/// The most names of one list.
pub(crate) const MAX_NAMES: usize = 6;

/// The most folders summarised at a time.
pub(crate) const CONCURRENCY: usize = 4;

/// A future and, once it finished, its output.
type JoinSlot<F> = (Pin<Box<F>>, Option<<F as Future>::Output>);

/// Polls every future concurrently and returns their outputs in input order.
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut slots: Vec<JoinSlot<F>> = futures.into_iter().map(|f| (Box::pin(f), None)).collect();
    poll_fn(|cx| {
        let mut pending = false;
        for (fut, out) in &mut slots {
            if out.is_none() {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(v) => *out = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    slots.into_iter().filter_map(|(_, out)| out).collect()
}

fn quiet(_: Progress) {}

/// Sorts `names` and keeps the first [`MAX_NAMES`].
fn cut_names(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.truncate(MAX_NAMES);
    names
}

/// The summary of `shown` (a model with the overrides applied; `overrides` tell which parts
/// the user renamed).
pub(crate) fn summarise(
    root: &str,
    source: SummarySource,
    shown: &ArchModel,
    overrides: &BTreeMap<ElementId, Override>,
) -> RootSummary {
    let services: Vec<String> = shown
        .containers
        .iter()
        .filter(|c| !c.kind.is_data_store())
        .map(|c| c.name.to_string())
        .collect();
    let stores: Vec<_> = shown
        .containers
        .iter()
        .filter(|c| c.kind.is_data_store())
        .collect();
    let mut runs: BTreeMap<&str, usize> = BTreeMap::new();
    for c in &stores {
        if let Some(product) = c.product.as_deref() {
            *runs.entry(product).or_default() += 1;
        }
    }
    let data_stores: Vec<String> = stores
        .iter()
        .map(|c| {
            let renamed = overrides.get(&c.id).is_some_and(|o| o.name.is_some());
            let alone = |p: &&str| runs.get(*p).copied() == Some(1);
            c.product
                .as_deref()
                .filter(|p| !renamed && alone(p))
                .and_then(|p| {
                    c.image
                        .as_deref()
                        .and_then(product_of_image)
                        .filter(|product| &*product.id == p)
                })
                .map_or_else(|| c.name.to_string(), |product| product.name.to_string())
        })
        .collect();
    let caches_only = !stores.is_empty() && stores.iter().all(|c| c.kind == ContainerKind::Cache);
    let externals: Vec<String> = shown.externals.iter().map(|e| e.name.to_string()).collect();
    RootSummary {
        root: root.to_owned(),
        source,
        services: cut_names(services),
        data_stores: cut_names(data_stores),
        caches_only,
        externals: cut_names(externals),
        counts: summary(shown),
        drift: None,
    }
}

/// The containers only `now` has (`added`) and only `saved` has (`removed`), by id.
pub(crate) fn drift(saved: &ArchModel, now: &ArchModel) -> Drift {
    let before: BTreeSet<&ElementId> = saved.containers.iter().map(|c| &c.id).collect();
    let after: BTreeSet<&ElementId> = now.containers.iter().map(|c| &c.id).collect();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Drift {
        added: count(after.difference(&before).count()),
        removed: count(before.difference(&after).count()),
    }
}

/// The summary of a folder that could not be read.
fn nothing(root: &str) -> RootSummary {
    RootSummary {
        root: root.to_owned(),
        source: SummarySource::Nothing,
        services: Vec::new(),
        data_stores: Vec::new(),
        caches_only: false,
        externals: Vec::new(),
        counts: ArchSummary::default(),
        drift: None,
    }
}

/// The summary of the saved `document`, with the drift against the quick read `now` when that
/// read saw the whole folder.
fn saved(root: &str, document: &ArchDocument, now: Option<&ArchModel>) -> RootSummary {
    let (shown, _) = apply_overrides(&document.model, &document.overrides);
    let mut out = summarise(root, SummarySource::Saved, &shown, &document.overrides);
    out.drift = now
        .filter(|m| m.coverage.cuts.is_empty())
        .map(|m| drift(&document.model, m));
    out
}

impl ArchitectureService {
    /// One-line summaries of the folders `roots` (absolute paths), in their order, at most four
    /// at a time. Each is the saved document's model with its overrides applied when
    /// `.gitaverse/architecture.json` exists and is readable (with the drift of its services
    /// and data stores against a quick read, when that read saw the whole folder), else a quick
    /// read of the folder (at most 2,000 directories and files walked, no ignore rules, the
    /// quick budget: no source files), else nothing. A folder that fails never fails the call.
    ///
    /// # Errors
    ///
    /// `Cancelled` only.
    pub async fn summaries(
        &self,
        roots: &[String],
        opts: &CallOptions,
    ) -> Result<Vec<RootSummary>> {
        let mut out = Vec::with_capacity(roots.len());
        for chunk in roots.chunks(CONCURRENCY) {
            opts.cancel.check()?;
            let jobs: Vec<_> = chunk.iter().map(|r| self.summary_of(r, opts)).collect();
            for result in join_all(jobs).await {
                out.push(result?);
            }
        }
        Ok(out)
    }

    /// The summary of one folder; fails only when cancelled.
    async fn summary_of(&self, root: &str, opts: &CallOptions) -> Result<RootSummary> {
        let quick = self
            .discover_with(
                root,
                None,
                self.quick_limits,
                Budget::quick(),
                true,
                &quiet,
                opts,
            )
            .await;
        match quick {
            Ok(found) => Ok(match &found.saved_document {
                Some(document) => saved(root, document, Some(&found.model)),
                None => summarise(root, SummarySource::Quick, &found.model, &BTreeMap::new()),
            }),
            Err(e) if e.code() == ErrorCode::Cancelled => Err(e),
            Err(e) => {
                tracing::debug!(code = %e.code(), "architecture: a quick read failed");
                match self.read_saved(root, opts).await {
                    Ok(Some(document)) => Ok(saved(root, &document, None)),
                    Err(e) if e.code() == ErrorCode::Cancelled => Err(e),
                    Ok(None) | Err(_) => Ok(nothing(root)),
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "summary_tests.rs"]
mod tests;

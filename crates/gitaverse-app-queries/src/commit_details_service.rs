//! `CommitDetailsService`: the commit details panel (F-027, F-054): the full commit, its parents,
//! the refs on it, its signature, changed files and trailers. Port of
//! `queries/commit-details-service.ts`.

use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_domain::{
    Commit, CommitSummary, Diff, DiffOptions, Identity, Oid, Ref, SignatureStatus, Trailer,
    parse_trailers,
};
use gitaverse_graph::ref_target;
use gitaverse_kernel::{CallOptions, Priority, Result, TimerSource};
use gitaverse_ports::DiffSpec;
use serde::Serialize;

use crate::diff_service::DiffService;
use crate::internal::call::scoped;
use crate::refs_service::RefsService;
use crate::session_view::QuerySession;
use crate::types::QueryServiceDeps;

/// Everything the details panel shows for one commit. Named `CommitDetailsView` because the
/// session module already exports `CommitDetails` (the cached `Commit` tier).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetailsView {
    /// The commit.
    pub commit: Commit,
    /// The parents' summaries, first parent first.
    pub parents: Vec<CommitSummary>,
    /// Branches, remote branches and tags pointing at the commit (annotated tags peeled).
    pub refs: Vec<Ref>,
    /// The signature verification state when the engine reported one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureStatus>,
    /// Files changed against the first parent (all files for a root commit).
    pub files: Diff,
    /// The message's trailer block (`Signed-off-by`, `Co-authored-by`, ...).
    pub trailers: Vec<Trailer>,
    /// Identities of the `Co-authored-by` trailers that parse as `Name <email>`.
    pub co_authors: Vec<Identity>,
}

/// Collaborators of [`CommitDetailsService`].
#[derive(Clone, Default)]
pub struct CommitDetailsServiceDeps {
    /// The deadline clock (see [`QueryServiceDeps`]).
    pub base: QueryServiceDeps,
    /// A shared ref service (a new one otherwise).
    pub refs: Option<Arc<RefsService>>,
    /// A shared diff service (a new one otherwise).
    pub diffs: Option<Arc<DiffService>>,
    /// Options of the files summary (default: renames on).
    pub diff_options: Option<DiffOptions>,
}

impl std::fmt::Debug for CommitDetailsServiceDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitDetailsServiceDeps")
            .field("diff_options", &self.diff_options)
            .finish_non_exhaustive()
    }
}

/// Loads commit details (the lazy tier next to the columnar graph). Commits are cached in the
/// session's `details` LRU (keyed by immutable id), the files summary in its diff cache and the
/// refs through [`RefsService`].
pub struct CommitDetailsService {
    clock: Option<Arc<dyn TimerSource>>,
    refs: Arc<RefsService>,
    diffs: Arc<DiffService>,
    diff_options: DiffOptions,
}

impl std::fmt::Debug for CommitDetailsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitDetailsService")
            .field("diff_options", &self.diff_options)
            .finish_non_exhaustive()
    }
}

impl Default for CommitDetailsService {
    fn default() -> Self {
        Self::new(CommitDetailsServiceDeps::default())
    }
}

impl CommitDetailsService {
    /// A service with `deps`.
    pub fn new(deps: CommitDetailsServiceDeps) -> Self {
        let base = deps.base;
        Self {
            refs: deps
                .refs
                .unwrap_or_else(|| Arc::new(RefsService::new(base.clone()))),
            diffs: deps
                .diffs
                .unwrap_or_else(|| Arc::new(DiffService::new(base.clone()))),
            diff_options: deps.diff_options.unwrap_or(DiffOptions {
                renames: Some(true),
                ..DiffOptions::default()
            }),
            clock: base.clock,
        }
    }

    /// The details of commit `oid`.
    ///
    /// # Errors
    ///
    /// `NotFound` when `oid` is not a commit of the repository; engine errors;
    /// `Cancelled`/`Timeout`.
    pub async fn get(
        &self,
        session: &QuerySession,
        oid: &Oid,
        o: &CallOptions,
    ) -> Result<CommitDetailsView> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let c = commit(session, oid, &scope).await?;
                let spec = DiffSpec::Commit {
                    oid: oid.clone(),
                    parent: None,
                };
                let ((parents, view), files) = zip(
                    zip(
                        parents(session, &c.parents, &scope),
                        self.refs.list(session, &scope),
                    ),
                    self.diffs
                        .summary(session, &spec, &self.diff_options, &scope),
                )
                .await;
                let parents = parents?;
                let view = view?;
                let files = files?;
                let refs: Vec<Ref> = view
                    .all_refs()
                    .filter(|r| ref_target(r) == oid)
                    .cloned()
                    .collect();
                let trailers = c
                    .trailers
                    .clone()
                    .unwrap_or_else(|| parse_trailers(&c.body).trailers);
                let co_authors = trailers
                    .iter()
                    .filter(|t| t.token.to_lowercase() == "co-authored-by")
                    .filter_map(|t| Identity::parse(&t.value).ok())
                    .collect();
                Ok(CommitDetailsView {
                    signature: c.signature.clone(),
                    commit: c,
                    parents,
                    refs,
                    files,
                    trailers,
                    co_authors,
                })
            },
        )
        .await
    }
}

async fn commit(session: &QuerySession, oid: &Oid, o: &CallOptions) -> Result<Commit> {
    if let Some(cached) = session.caches.details.get(oid) {
        return Ok(cached);
    }
    let c = session.engine.log.commit(&session.info, oid, o).await?;
    session.caches.details.set(oid.clone(), c.clone());
    Ok(c)
}

async fn parents(
    session: &QuerySession,
    parents: &[Oid],
    o: &CallOptions,
) -> Result<Vec<CommitSummary>> {
    let missing: Vec<Oid> = parents
        .iter()
        .filter(|p| !session.caches.details.has(p))
        .cloned()
        .collect();
    if !missing.is_empty() {
        let loaded = session
            .engine
            .log
            .commits(&session.info, &missing, o)
            .await?;
        for c in loaded {
            session.caches.details.set(c.oid.clone(), c);
        }
    }
    let mut out = Vec::with_capacity(parents.len());
    for p in parents {
        let c = match session.caches.details.get(p) {
            Some(c) => c,
            // Evicted between the load and here (tiny cache): read it alone.
            None => commit(session, p, o).await?,
        };
        out.push(summary_of(&c));
    }
    Ok(out)
}

fn summary_of(c: &Commit) -> CommitSummary {
    CommitSummary {
        oid: c.oid.clone(),
        parents: c.parents.clone(),
        author: c.author.clone(),
        committed: Some(c.committer.time),
        subject: c.subject.clone(),
    }
}

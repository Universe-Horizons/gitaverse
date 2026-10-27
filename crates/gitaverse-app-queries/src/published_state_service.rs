//! `PublishedStateService`: whether commits are already on a remote (F-044: rewriting them needs
//! a force push). Port of `queries/published-state-service.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gitaverse_domain::Oid;
use gitaverse_kernel::{CallOptions, Priority, Result, TimerSource};
use gitaverse_ports::ContainingRefKind;

use crate::internal::call::{PerSession, map_limit, scoped};
use crate::session_view::QuerySession;
use crate::types::QueryServiceDeps;

/// `containing_refs` calls in flight per request.
const CONCURRENCY: usize = 4;
/// Cached answers per session before the cache is emptied (bounded memory).
const MAX_ANSWERS: usize = 10_000;

#[derive(Default)]
struct Answers {
    refs: u64,
    answers: HashMap<Oid, bool>,
}

/// Answers "is this commit published?" with `CommitLogPort::containing_refs(oid, Remote)`: a
/// commit is published when at least one remote-tracking branch contains it.
///
/// Answers are cached per session by the `refs` generation (remote-tracking refs move only with
/// it); commit ids are immutable, so an answer stays valid while refs are unchanged.
pub struct PublishedStateService {
    clock: Option<Arc<dyn TimerSource>>,
    cache: PerSession<Answers>,
}

impl std::fmt::Debug for PublishedStateService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublishedStateService")
            .finish_non_exhaustive()
    }
}

impl Default for PublishedStateService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

impl PublishedStateService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self {
            clock: deps.clock,
            cache: PerSession::default(),
        }
    }

    /// Published state of each distinct commit of `oids`, in the order of first occurrence (TS
    /// returns a `Map` with that iteration order).
    ///
    /// # Errors
    ///
    /// `NotFound`/`UnknownRevision` for a commit that does not exist; engine errors;
    /// `Cancelled`/`Timeout`.
    pub async fn is_published(
        &self,
        session: &QuerySession,
        oids: &[Oid],
        o: &CallOptions,
    ) -> Result<Vec<(Oid, bool)>> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Visible,
            |scope| async move {
                let refs_gen = session.generations.current().refs;
                let mut seen: HashSet<&Oid> = HashSet::new();
                let unique: Vec<Oid> = oids
                    .iter()
                    .filter(|oid| seen.insert(*oid))
                    .cloned()
                    .collect();
                // The answers already known are taken here, in the same critical section that
                // decides what is missing: TS keeps the map it captured at this point, so a
                // concurrent call that replaces the entry later cannot lose them. Taking them
                // before the cache may be emptied below also fixes TS, which reads them after
                // `clear()` and so reported `false` for them (PARITY.md).
                let (missing, known): (Vec<Oid>, HashMap<Oid, bool>) =
                    self.cache.with(session, Answers::default, |entry| {
                        if entry.refs != refs_gen {
                            *entry = Answers {
                                refs: refs_gen,
                                answers: HashMap::new(),
                            };
                        }
                        let mut missing = Vec::new();
                        let mut known = HashMap::new();
                        for oid in &unique {
                            match entry.answers.get(oid) {
                                Some(published) => {
                                    known.insert(oid.clone(), *published);
                                }
                                None => missing.push(oid.clone()),
                            }
                        }
                        (missing, known)
                    });
                let found = map_limit(&missing, CONCURRENCY, |oid, _| {
                    let scope = &scope;
                    async move {
                        let refs = session
                            .engine
                            .log
                            .containing_refs(&session.info, &oid, ContainingRefKind::Remote, scope)
                            .await?;
                        Ok(!refs.is_empty())
                    }
                })
                .await?;
                // Store only when refs did not move while the answers were computed.
                let store = session.generations.current().refs == refs_gen;
                let fresh: HashMap<&Oid, bool> =
                    missing.iter().zip(found.iter().copied()).collect();
                self.cache.with(session, Answers::default, |entry| {
                    // An entry of another refs generation is not the map TS captured; TS would
                    // clear and fill a map that is no longer cached, which changes nothing.
                    if entry.refs != refs_gen {
                        return;
                    }
                    if entry.answers.len() + missing.len() > MAX_ANSWERS {
                        entry.answers.clear();
                    }
                    if store {
                        for (oid, published) in &fresh {
                            entry.answers.insert((*oid).clone(), *published);
                        }
                    }
                });
                Ok(unique
                    .into_iter()
                    .map(|oid| {
                        let published = fresh
                            .get(&oid)
                            .copied()
                            .or_else(|| known.get(&oid).copied())
                            .unwrap_or(false);
                        (oid, published)
                    })
                    .collect())
            },
        )
        .await
    }
}

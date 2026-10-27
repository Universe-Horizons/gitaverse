//! `RefsService`: the grouped ref list of the left panel (F-022 branches, F-023 tags, F-024
//! stashes) with lazy enrichment of the expensive fields (port of `queries/refs-service.ts`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_domain::{
    AheadBehind, ChangeArea, Generations, HeadState, Ref, RefKind, RefName, RefObjectType,
    StashRef, TagAnnotation,
};
use gitaverse_kernel::{CallOptions, Lru, Priority, Result, SingleFlight, TimerSource};
use gitaverse_ports::{RefEnrichField, RefListOptions};
use serde::Serialize;

use crate::internal::call::{PerSession, js_cmp, map_limit, scoped, session_token};
use crate::session_view::QuerySession;
use crate::types::QueryServiceDeps;

/// Remote branches of one remote (`refs/remotes/<remote>/...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRefGroup {
    /// The remote's name.
    pub remote: String,
    /// Its remote branches, in the engine's order.
    pub refs: Vec<Ref>,
}

/// Counts shown next to the left panel's sections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefsCounts {
    /// Local branches.
    pub local: usize,
    /// Remote branches of every remote.
    pub remote: usize,
    /// Tags.
    pub tags: usize,
    /// Stash entries.
    pub stashes: usize,
}

/// The generations a [`RefsView`] was read at (TS `Pick<Generations, 'refs' | 'head' |
/// 'stash'>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefsGenerations {
    /// The `refs` generation.
    pub refs: u64,
    /// The `head` generation.
    pub head: u64,
    /// The `stash` generation.
    pub stash: u64,
}

/// The refs of a repository grouped for the left panel. Branches, remote branches and tags keep
/// the engine's order (`for-each-ref`, by name); remote `HEAD` symbolic refs, notes and other
/// namespaces are left out. Fields loaded by [`RefsService::enrich_visible`] are filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefsView {
    /// Where HEAD points.
    pub head: HeadState,
    /// Local branches.
    pub local: Vec<Ref>,
    /// Remote branches grouped per remote, remotes sorted by name.
    pub remotes: Vec<RemoteRefGroup>,
    /// Tags.
    pub tags: Vec<Ref>,
    /// Stash entries, `stash@{0}` first.
    pub stashes: Vec<StashRef>,
    /// Section counts.
    pub counts: RefsCounts,
    /// Generations of the areas the view was read at (`refs`, `head`, `stash`).
    pub generations: RefsGenerations,
}

impl RefsView {
    /// Every branch, remote branch and tag of the view, in display order.
    pub fn all_refs(&self) -> impl Iterator<Item = &Ref> {
        self.local
            .iter()
            .chain(self.remotes.iter().flat_map(|g| g.refs.iter()))
            .chain(self.tags.iter())
    }
}

/// Areas a [`RefsView`] depends on (TS `refsViewAreas`).
pub const REFS_VIEW_AREAS: [ChangeArea; 3] =
    [ChangeArea::Refs, ChangeArea::Head, ChangeArea::Stash];

/// Refs per `RefsPort::enrich` call.
const ENRICH_CHUNK: usize = 100;
/// Remembered enrichments per session (by ref, object and HEAD).
const ENRICHED_MAX: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Enrichment {
    annotation: Option<TagAnnotation>,
    ahead_behind_head: Option<AheadBehind>,
}

struct CachedView {
    value: Arc<RefsView>,
    generations: Generations,
}

struct SessionState {
    view: Option<CachedView>,
    enriched: Option<Lru<String, Enrichment>>,
}

impl SessionState {
    fn new() -> Self {
        Self {
            view: None,
            enriched: Lru::new(ENRICHED_MAX).ok(),
        }
    }
}

fn enrich_key(r: &Ref, head: &HeadState) -> String {
    // Annotations depend on the tag object only; ahead/behind also on HEAD.
    let head_part = if r.object_type == RefObjectType::Tag {
        ""
    } else {
        head.oid.as_ref().map_or("", |o| o.as_str())
    };
    format!("{}\0{}\0{head_part}", r.name, r.oid)
}

fn remote_of(name: &RefName) -> String {
    let short = name.short();
    short
        .split_once('/')
        .map_or(short, |(remote, _)| remote)
        .to_owned()
}

type FlightKey = (usize, u64, u64, u64);

struct Inner {
    state: PerSession<SessionState>,
}

/// Lists refs grouped for display (Read model, Facade) and loads expensive ref fields lazily.
///
/// - `list` reads refs (through `SessionCaches::refs`), HEAD and stashes under a snapshot read,
///   caches the view per session by the `refs`/`head`/`stash` generations (compare-and-set: a
///   read that raced with a change is not stored) and shares concurrent identical reads
///   (single-flight with subscriber-counted cancellation).
/// - `enrich_visible` fills tag annotations and ahead/behind against HEAD for the refs the UI
///   shows, at `Background` priority; later `list` calls include them.
pub struct RefsService {
    clock: Option<Arc<dyn TimerSource>>,
    inner: Arc<Inner>,
    flight: SingleFlight<FlightKey, Arc<RefsView>>,
}

impl std::fmt::Debug for RefsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefsService")
            .field("in_flight", &self.flight.in_flight())
            .finish_non_exhaustive()
    }
}

impl Default for RefsService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

impl RefsService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self {
            clock: deps.clock,
            inner: Arc::new(Inner {
                state: PerSession::default(),
            }),
            flight: SingleFlight::new(),
        }
    }

    /// The grouped refs of `session` (shared: identical while nothing changed).
    ///
    /// # Errors
    ///
    /// Engine errors (`NotARepository`, `GitFailed`, ...), `Cancelled`/`Timeout` from `o`.
    pub async fn list(&self, session: &QuerySession, o: &CallOptions) -> Result<Arc<RefsView>> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let cached = self.inner.state.with(session, SessionState::new, |state| {
                    state.view.as_ref().and_then(|c| {
                        (!session
                            .generations
                            .changed_since(&c.generations, &REFS_VIEW_AREAS))
                        .then(|| Arc::clone(&c.value))
                    })
                });
                if let Some(view) = cached {
                    return Ok(view);
                }
                let g = session.generations.current();
                let key = (session_token(session), g.refs, g.head, g.stash);
                let inner = Arc::clone(&self.inner);
                let owned = session.clone();
                let rest = CallOptions {
                    cancel: gitaverse_kernel::CancellationToken::new(),
                    ..scope.clone()
                };
                let subscription = CallOptions::with_cancel(scope.cancel.clone());
                self.flight
                    .run(key, &subscription, move |token| async move {
                        let o = CallOptions {
                            cancel: token,
                            ..rest
                        };
                        inner.load(&owned, &o).await
                    })
                    .await
            },
        )
        .await
    }

    /// Loads tag annotations (annotated tags) and ahead/behind counts against HEAD (branches and
    /// remote branches) for `refs`. Unknown refs and lightweight tags are skipped; refs already
    /// enriched for their current object and HEAD are not asked again.
    ///
    /// # Errors
    ///
    /// Engine errors or `Cancelled`; enrichments loaded before the failure are kept.
    pub async fn enrich_visible(
        &self,
        session: &QuerySession,
        refs: &[RefName],
        o: &CallOptions,
    ) -> Result<()> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Background,
            |scope| async move {
                let view = self.list(session, &scope).await?;
                let by_name: HashMap<&RefName, &Ref> =
                    view.all_refs().map(|r| (&r.name, r)).collect();
                let mut annotations: Vec<RefName> = Vec::new();
                let mut counts: Vec<RefName> = Vec::new();
                let mut seen: HashSet<&RefName> = HashSet::new();
                self.inner.state.with(session, SessionState::new, |state| {
                    for name in refs {
                        if !seen.insert(name) {
                            continue;
                        }
                        let Some(r) = by_name.get(name) else {
                            continue;
                        };
                        let known = state
                            .enriched
                            .as_ref()
                            .is_some_and(|e| e.has(&enrich_key(r, &view.head)));
                        if known {
                            continue;
                        }
                        if r.name.kind() == RefKind::Tag {
                            if r.object_type == RefObjectType::Tag {
                                annotations.push(r.name.clone());
                            }
                        } else if view.head.oid.is_some() {
                            counts.push(r.name.clone());
                        }
                    }
                });
                let mut jobs: Vec<(Vec<RefName>, RefEnrichField)> = Vec::new();
                for chunk in annotations.chunks(ENRICH_CHUNK) {
                    jobs.push((chunk.to_vec(), RefEnrichField::Annotation));
                }
                for chunk in counts.chunks(ENRICH_CHUNK) {
                    jobs.push((chunk.to_vec(), RefEnrichField::AheadBehindHead));
                }
                if jobs.is_empty() {
                    return Ok(());
                }
                let done = map_limit(&jobs, 2, |(names, field), _| {
                    let scope = &scope;
                    let view = &view;
                    async move {
                        let enriched = session
                            .engine
                            .refs
                            .enrich(&session.info, &names, &[field], scope)
                            .await?;
                        self.inner.state.with(session, SessionState::new, |state| {
                            let Some(lru) = state.enriched.as_mut() else {
                                return;
                            };
                            for r in &enriched {
                                let key = enrich_key(r, &view.head);
                                let mut entry = lru.peek(&key).cloned().unwrap_or_default();
                                match field {
                                    RefEnrichField::Annotation => {
                                        if r.annotation.is_some() {
                                            entry.annotation.clone_from(&r.annotation);
                                        }
                                    }
                                    RefEnrichField::AheadBehindHead => {
                                        if r.ahead_behind_head.is_some() {
                                            entry.ahead_behind_head = r.ahead_behind_head;
                                        }
                                    }
                                }
                                lru.set(key, entry);
                            }
                        });
                        Ok(())
                    }
                })
                .await;
                // Re-derive the cached view so the next `list` returns the new fields.
                self.inner.state.with(session, SessionState::new, |state| {
                    let current = state
                        .view
                        .as_ref()
                        .filter(|c| Arc::ptr_eq(&c.value, &view))
                        .map(|c| c.generations);
                    if let (Some(generations), Some(lru)) = (current, state.enriched.as_ref()) {
                        state.view = Some(CachedView {
                            value: Arc::new(apply_enrichment(&view, lru)),
                            generations,
                        });
                    }
                });
                if let Err(e) = done {
                    tracing::debug!(
                        component = "RefsService",
                        code = e.code().as_str(),
                        "ref enrichment failed"
                    );
                    return Err(e);
                }
                Ok(())
            },
        )
        .await
    }

    /// Drops the cached view of `session` (tests and hosts; generations normally suffice).
    pub fn invalidate(&self, session: &QuerySession) {
        self.inner
            .state
            .existing(session, |state| state.view = None);
    }
}

impl Inner {
    async fn load(&self, session: &QuerySession, o: &CallOptions) -> Result<Arc<RefsView>> {
        let seen = session.generations.current();
        let list_opts = RefListOptions::default();
        let list_opts = &list_opts;
        let (refs, head, stashes) = session
            .lock
            .snapshot_read(
                |token| async move {
                    let opts = CallOptions {
                        cancel: token,
                        ..o.clone()
                    };
                    let opts = &opts;
                    let ((refs, head), stashes) = zip(
                        zip(
                            session.caches.load_refs(|| {
                                session.engine.refs.list(&session.info, list_opts, opts)
                            }),
                            session.engine.discovery.head(&session.info, opts),
                        ),
                        session.engine.refs.stashes(&session.info, opts),
                    )
                    .await;
                    Ok((refs?, head?, stashes?))
                },
                o,
            )
            .await?;
        let view = self.state.with(session, SessionState::new, |state| {
            let built = build_view(&refs, head, &stashes, &seen);
            let view = Arc::new(match state.enriched.as_ref() {
                Some(lru) => apply_enrichment(&built, lru),
                None => built,
            });
            if !session.generations.changed_since(&seen, &REFS_VIEW_AREAS) {
                // Never replace a view read at newer generations with an older one.
                let newer = state
                    .view
                    .as_ref()
                    .is_some_and(|prior| is_newer(&prior.generations, &seen));
                if !newer {
                    state.view = Some(CachedView {
                        value: Arc::clone(&view),
                        generations: seen,
                    });
                }
            }
            view
        });
        Ok(view)
    }
}

fn is_newer(a: &Generations, b: &Generations) -> bool {
    REFS_VIEW_AREAS
        .iter()
        .any(|area| a.get(*area) > b.get(*area))
}

/// Groups refs for display (TS `buildView`, exported for the graph service and tests).
pub(crate) fn build_view(
    refs: &[Ref],
    head: HeadState,
    stashes: &[StashRef],
    generations: &Generations,
) -> RefsView {
    let mut local = Vec::new();
    let mut tags = Vec::new();
    let mut remotes: BTreeMap<String, Vec<Ref>> = BTreeMap::new();
    for r in refs {
        match r.name.kind() {
            RefKind::Branch => local.push(r.clone()),
            RefKind::Tag => tags.push(r.clone()),
            RefKind::RemoteBranch => {
                if r.name.as_str().ends_with("/HEAD") {
                    continue;
                }
                remotes
                    .entry(remote_of(&r.name))
                    .or_default()
                    .push(r.clone());
            }
            RefKind::Stash | RefKind::Note | RefKind::Internal | RefKind::Other => {}
        }
    }
    let mut groups: Vec<RemoteRefGroup> = remotes
        .into_iter()
        .map(|(remote, refs)| RemoteRefGroup { remote, refs })
        .collect();
    groups.sort_by(|a, b| js_cmp(&a.remote, &b.remote));
    let mut sorted_stashes = stashes.to_vec();
    sorted_stashes.sort_by_key(|s| s.index);
    let counts = RefsCounts {
        local: local.len(),
        remote: groups.iter().map(|g| g.refs.len()).sum(),
        tags: tags.len(),
        stashes: sorted_stashes.len(),
    };
    RefsView {
        head,
        local,
        remotes: groups,
        tags,
        stashes: sorted_stashes,
        counts,
        generations: RefsGenerations {
            refs: generations.refs,
            head: generations.head,
            stash: generations.stash,
        },
    }
}

fn apply_enrichment(view: &RefsView, enriched: &Lru<String, Enrichment>) -> RefsView {
    if enriched.is_empty() {
        return view.clone();
    }
    let apply = |r: &Ref| -> Ref {
        let mut out = r.clone();
        if let Some(e) = enriched.peek(&enrich_key(r, &view.head)) {
            if e.annotation.is_some() {
                out.annotation.clone_from(&e.annotation);
            }
            if e.ahead_behind_head.is_some() {
                out.ahead_behind_head = e.ahead_behind_head;
            }
        }
        out
    };
    RefsView {
        head: view.head.clone(),
        local: view.local.iter().map(apply).collect(),
        remotes: view
            .remotes
            .iter()
            .map(|g| RemoteRefGroup {
                remote: g.remote.clone(),
                refs: g.refs.iter().map(apply).collect(),
            })
            .collect(),
        tags: view.tags.iter().map(apply).collect(),
        stashes: view.stashes.clone(),
        counts: view.counts,
        generations: view.generations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_domain::{HeadKind, Oid};

    fn r(name: &str) -> Ref {
        Ref {
            name: RefName::parse(name).unwrap(),
            oid: Oid::parse(&"a".repeat(40)).unwrap(),
            object_type: RefObjectType::Commit,
            peeled: None,
            is_head: false,
            upstream: None,
            upstream_remote: None,
            track: None,
            worktree_path: None,
            annotation: None,
            ahead_behind_head: None,
        }
    }

    #[test]
    fn build_view_leaves_out_notes_internal_and_other_refs() {
        let v = build_view(
            &[
                r("refs/notes/commits"),
                r("refs/gitaverse/undo"),
                r("refs/foo/bar"),
                r("refs/heads/x"),
            ],
            HeadState {
                kind: HeadKind::Unborn,
                ref_name: None,
                oid: None,
            },
            &[],
            &Generations {
                refs: 1,
                head: 2,
                stash: 3,
                ..Generations::zero()
            },
        );
        let names: Vec<&str> = v.local.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["refs/heads/x"]);
        assert_eq!(
            v.counts,
            RefsCounts {
                local: 1,
                remote: 0,
                tags: 0,
                stashes: 0
            }
        );
        assert_eq!(
            v.generations,
            RefsGenerations {
                refs: 1,
                head: 2,
                stash: 3
            }
        );
    }

    #[test]
    fn build_view_groups_remotes_and_skips_remote_head() {
        let v = build_view(
            &[
                r("refs/remotes/upstream/main"),
                r("refs/remotes/origin/HEAD"),
                r("refs/remotes/origin/main"),
                r("refs/tags/v1"),
            ],
            HeadState {
                kind: HeadKind::Unborn,
                ref_name: None,
                oid: None,
            },
            &[],
            &Generations::zero(),
        );
        let groups: Vec<(&str, usize)> = v
            .remotes
            .iter()
            .map(|g| (g.remote.as_str(), g.refs.len()))
            .collect();
        assert_eq!(groups, [("origin", 1), ("upstream", 1)]);
        assert_eq!(v.counts.remote, 2);
        assert_eq!(v.counts.tags, 1);
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(
            json["generations"],
            serde_json::json!({"refs":0,"head":0,"stash":0})
        );
    }
}

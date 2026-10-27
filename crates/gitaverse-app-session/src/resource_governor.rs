//! Process-wide resource governance across open repositories (architecture.md §9.7). Port of
//! `session/resource-governor.ts`.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use gitaverse_domain::RepoId;
use gitaverse_kernel::{ByteBudget, ByteBudgetSlice, EventBus, Release, TimerSource};

use crate::session_types::{RepoEvent, SessionVisibility};

/// Options of [`ResourceGovernor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceGovernorOptions {
    /// Bytes shared by all sessions' diff and blob caches.
    pub total_bytes: u64,
    /// Global cap of long-lived `cat-file` processes.
    pub max_cat_file_processes: usize,
    /// A hidden session becomes `Background` after this long (git-dir-only watching).
    pub background_after: Duration,
}

/// What the governor needs from a session (TS `Pick<RepositorySession, 'id' | 'visibility' |
/// 'events' | 'setVisibility'>`).
pub trait GovernedSession: Send + Sync {
    /// The session id.
    fn id(&self) -> &RepoId;
    /// The current visibility.
    fn visibility(&self) -> SessionVisibility;
    /// The session's events (`repo.visibilityChanged` is observed).
    fn events(&self) -> &EventBus<RepoEvent>;
    /// Changes the visibility (emitting `repo.visibilityChanged`).
    fn set_visibility(&self, visibility: SessionVisibility);
}

/// Relative byte-budget weight per visibility: the visible repository gets the lion's share
/// (TS `visibilityWeights`: visible 8, hidden 2, background 1).
pub const fn visibility_weight(visibility: SessionVisibility) -> u32 {
    match visibility {
        SessionVisibility::Visible => 8,
        SessionVisibility::Hidden => 2,
        SessionVisibility::Background => 1,
    }
}

/// One session's share, as reported by [`ResourceGovernor::stats`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernedSessionStats {
    /// The session id.
    pub id: String,
    /// The visibility the governor last saw (`None` before `register`).
    pub visibility: Option<SessionVisibility>,
    /// The slice's weight.
    pub weight: u32,
    /// The slice's limit.
    pub limit_bytes: u64,
    /// Bytes the slice holds.
    pub used_bytes: u64,
    /// `cat-file` tokens held.
    pub cat_file_in_use: usize,
}

/// `cat-file` token use, in [`ResourceGovernorStats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatFileStats {
    /// Tokens handed out.
    pub in_use: usize,
    /// The cap.
    pub max: usize,
}

/// Snapshot of [`ResourceGovernor`] for `doctor` and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceGovernorStats {
    /// The global byte budget.
    pub total_bytes: u64,
    /// Bytes held by every slice.
    pub used_bytes: u64,
    /// `cat-file` tokens.
    pub cat_file: CatFileStats,
    /// One entry per session, in creation order.
    pub sessions: Vec<GovernedSessionStats>,
}

#[derive(Default)]
struct ShareState {
    visibility: Option<SessionVisibility>,
    cat_file: usize,
    subscription: Option<Release>,
    background_timer: Option<Release>,
}

struct Share {
    slice: ByteBudgetSlice,
    state: Mutex<ShareState>,
}

#[derive(Default)]
struct GovState {
    shares: Vec<(String, Arc<Share>)>,
    cat_file_in_use: usize,
}

struct GovInner {
    budget: ByteBudget,
    max_cat_file: usize,
    background_after: Duration,
    clock: Arc<dyn TimerSource>,
    state: Mutex<GovState>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds the global byte budget (one slice per session, weighted by visibility), the global
/// `cat-file` process cap and the hidden → background demotion timer.
///
/// - [`budget_for`](Self::budget_for) returns the session's slice (created on first use with the
///   `Visible` weight); diff and blob caches of a session share it.
/// - [`register`](Self::register) keeps the slice's weight in line with the session's
///   visibility, so bytes are redistributed whenever a session is shown or hidden; a session
///   hidden for `background_after` is demoted to `Background`. Releasing it frees the slice (the
///   other sessions grow) and the session's `cat-file` tokens.
/// - [`try_acquire_cat_file`](Self::try_acquire_cat_file) hands out at most
///   `max_cat_file_processes` tokens in total, and at most one to a background session.
pub struct ResourceGovernor {
    inner: Arc<GovInner>,
}

impl fmt::Debug for ResourceGovernor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceGovernor")
            .field("stats", &self.stats())
            .finish()
    }
}

impl ResourceGovernor {
    /// A governor over `opts.total_bytes` with timers from `clock`.
    pub fn new(opts: ResourceGovernorOptions, clock: Arc<dyn TimerSource>) -> Self {
        Self {
            inner: Arc::new(GovInner {
                budget: ByteBudget::new(opts.total_bytes),
                max_cat_file: opts.max_cat_file_processes,
                background_after: opts.background_after,
                clock,
                state: Mutex::default(),
            }),
        }
    }

    /// Budget, `cat-file` tokens and every session's share now.
    pub fn stats(&self) -> ResourceGovernorStats {
        let (shares, in_use) = {
            let state = lock(&self.inner.state);
            (state.shares.clone(), state.cat_file_in_use)
        };
        let sessions = shares
            .iter()
            .map(|(id, share)| {
                let st = lock(&share.state);
                GovernedSessionStats {
                    id: id.clone(),
                    visibility: st.visibility,
                    weight: share.slice.weight(),
                    limit_bytes: share.slice.limit(),
                    used_bytes: share.slice.used(),
                    cat_file_in_use: st.cat_file,
                }
            })
            .collect();
        ResourceGovernorStats {
            total_bytes: self.inner.budget.total_bytes(),
            used_bytes: self.inner.budget.used(),
            cat_file: CatFileStats {
                in_use,
                max: self.inner.max_cat_file,
            },
            sessions,
        }
    }

    /// The byte-budget slice of `session_id`, created with the `Visible` weight on first use.
    pub fn budget_for(&self, session_id: &str) -> ByteBudgetSlice {
        self.inner.share(session_id).slice.clone()
    }

    /// Tracks `session`'s visibility for its budget weight and background demotion.
    ///
    /// Returns a [`Release`] that gives the session's bytes and `cat-file` tokens back
    /// (idempotent; dropping it releases too).
    pub fn register(&self, session: &Arc<dyn GovernedSession>) -> Release {
        let id = session.id().as_str().to_owned();
        let share = self.inner.share(&id);
        let old = lock(&share.state).subscription.take();
        drop(old);
        self.inner
            .apply(&share, Arc::downgrade(session), session.visibility());
        let weak_inner = Arc::downgrade(&self.inner);
        let weak_share = Arc::downgrade(&share);
        let weak_session = Arc::downgrade(session);
        let subscription = session.events().on(move |e| {
            if let RepoEvent::VisibilityChanged { visibility } = e
                && let (Some(inner), Some(share)) = (weak_inner.upgrade(), weak_share.upgrade())
            {
                inner.apply(&share, weak_session.clone(), *visibility);
            }
        });
        lock(&share.state).subscription = Some(subscription);
        let weak_inner: Weak<GovInner> = Arc::downgrade(&self.inner);
        Release::new(move || {
            if let Some(inner) = weak_inner.upgrade() {
                inner.unregister(&id, &share);
            }
        })
    }

    /// Takes one `cat-file` process token for `session_id`.
    ///
    /// Returns a [`Release`] returning the token (idempotent), or `None` when the global cap is
    /// reached or a background session already holds one.
    pub fn try_acquire_cat_file(&self, session_id: &str) -> Option<Release> {
        let share = self.inner.share(session_id);
        {
            let mut state = lock(&self.inner.state);
            if state.cat_file_in_use >= self.inner.max_cat_file {
                return None;
            }
            let mut st = lock(&share.state);
            if st.visibility == Some(SessionVisibility::Background) && st.cat_file >= 1 {
                return None;
            }
            state.cat_file_in_use += 1;
            st.cat_file += 1;
        }
        let weak_inner = Arc::downgrade(&self.inner);
        let id = session_id.to_owned();
        Some(Release::new(move || {
            let Some(inner) = weak_inner.upgrade() else {
                return;
            };
            let mut state = lock(&inner.state);
            let current = state
                .shares
                .iter()
                .any(|(i, s)| *i == id && Arc::ptr_eq(s, &share));
            let mut st = lock(&share.state);
            // Tokens of a released share were already given back in bulk.
            if !current || st.cat_file == 0 {
                return;
            }
            st.cat_file -= 1;
            state.cat_file_in_use = state.cat_file_in_use.saturating_sub(1);
        }))
    }
}

impl GovInner {
    fn share(&self, id: &str) -> Arc<Share> {
        let mut state = lock(&self.state);
        if let Some((_, share)) = state.shares.iter().find(|(i, _)| i == id) {
            return Arc::clone(share);
        }
        let share = Arc::new(Share {
            slice: self
                .budget
                .reserve(id, visibility_weight(SessionVisibility::Visible)),
            state: Mutex::default(),
        });
        state.shares.push((id.to_owned(), Arc::clone(&share)));
        share
    }

    fn apply(
        self: &Arc<Self>,
        share: &Arc<Share>,
        session: Weak<dyn GovernedSession>,
        visibility: SessionVisibility,
    ) {
        let old = {
            let mut st = lock(&share.state);
            st.visibility = Some(visibility);
            st.background_timer.take()
        };
        drop(old);
        share.slice.set_weight(visibility_weight(visibility));
        if visibility != SessionVisibility::Hidden {
            return;
        }
        let weak_share = Arc::downgrade(share);
        let timer = self.clock.set_timeout(
            self.background_after,
            Box::new(move || {
                if let Some(share) = weak_share.upgrade() {
                    let fired = lock(&share.state).background_timer.take();
                    drop(fired);
                }
                if let Some(session) = session.upgrade()
                    && session.visibility() == SessionVisibility::Hidden
                {
                    session.set_visibility(SessionVisibility::Background);
                }
            }),
        );
        lock(&share.state).background_timer = Some(timer);
    }

    fn unregister(&self, id: &str, share: &Arc<Share>) {
        let released = {
            let mut state = lock(&self.state);
            let Some(index) = state
                .shares
                .iter()
                .position(|(i, s)| i == id && Arc::ptr_eq(s, share))
            else {
                return;
            };
            state.shares.remove(index);
            let mut st = lock(&share.state);
            state.cat_file_in_use = state.cat_file_in_use.saturating_sub(st.cat_file);
            st.cat_file = 0;
            [st.subscription.take(), st.background_timer.take()]
        };
        drop(released);
        share.slice.release();
    }
}

#[cfg(test)]
#[path = "resource_governor_tests.rs"]
mod tests;

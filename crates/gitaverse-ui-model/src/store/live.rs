//! The safety net of live updates (Rust addition, ADR-0005): the window's focus and a slow poll
//! ask the core to look for changes its watcher missed, and the core's `repo.degraded` reasons
//! are kept for the status bar.

use std::time::Duration;

use gitaverse_kernel::Release;

use super::AppStore;
use super::worktrees::Counts;

/// The safety-net poll while the window has focus, in milliseconds.
pub const LIVE_POLL_MS: u64 = 60_000;
/// The poll while the active repository's live updates are degraded, in milliseconds.
pub const LIVE_POLL_DEGRADED_MS: u64 = 5_000;

/// The armed safety-net poll.
pub(super) struct LivePoll {
    id: u64,
    _timer: Release,
}

impl AppStore {
    /// The window gained or lost focus (GPUI window activation). Gaining it checks the active
    /// real repository for changes the watcher missed and starts the poll: every
    /// [`LIVE_POLL_MS`], or [`LIVE_POLL_DEGRADED_MS`] while its live updates are degraded.
    /// Losing it stops the poll. A check finding nothing runs no git command unless the
    /// repository's worktree is not watched (the core then reads status).
    pub fn set_window_active(&self, active: bool) {
        let old = {
            let mut inner = self.inner();
            if inner.disposed || inner.window_active == active {
                return;
            }
            inner.window_active = active;
            inner.live_poll.take()
        };
        drop(old);
        if active {
            self.check_live();
            if let Some(real) = self.real() {
                self.load_worktrees(&real.repo_id, Counts::All);
            }
            // A shown Architecture whose files changed reads them again.
            self.arch_auto_refresh();
        }
    }

    /// Checks the active real repository (one check at a time), then arms the next poll.
    fn check_live(&self) {
        let Some((real, bridge)) = self.real_bridge() else {
            self.arm_live_poll();
            return;
        };
        if self.is_removed(&real.repo_id) {
            self.look_for_removed(&real.repo_id);
            self.arm_live_poll();
            return;
        }
        {
            let mut inner = self.inner();
            if inner.checking {
                // The running check arms the poll when it ends.
                return;
            }
            inner.checking = true;
        }
        let pending = bridge.check(real.repo_id.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            store.inner().checking = false;
            match result {
                Ok(reasons) => store.set_degraded(&real.repo_id, reasons),
                Err(e) => tracing::debug!(code = %e.code, "ui.store.checkFailed"),
            }
            store.arm_live_poll();
        });
    }

    /// Arms the poll (replacing the armed one) while the window has focus.
    fn arm_live_poll(&self) {
        {
            let inner = self.inner();
            if inner.disposed || !inner.window_active {
                return;
            }
        }
        let degraded = self.real().is_some_and(|r| {
            self.state()
                .degraded
                .get(&r.repo_id)
                .is_some_and(|reasons| !reasons.is_empty())
        });
        let ms = if degraded {
            LIVE_POLL_DEGRADED_MS
        } else {
            LIVE_POLL_MS
        };
        let id = self.next_seq();
        let me = self.me.clone();
        let timer = self.deps.clock.set_timeout(
            Duration::from_millis(ms),
            Box::new(move || {
                let Some(store) = me.upgrade() else {
                    return;
                };
                let fired = {
                    let mut inner = store.inner();
                    match &inner.live_poll {
                        Some(poll) if poll.id == id => inner.live_poll.take(),
                        _ => return,
                    }
                };
                drop(fired);
                store.check_live();
            }),
        );
        let poll = LivePoll { id, _timer: timer };
        let old = {
            let mut inner = self.inner();
            if inner.disposed || !inner.window_active {
                Some(poll)
            } else {
                inner.live_poll.replace(poll)
            }
        };
        drop(old);
    }

    /// Records why the live updates of `repo_id` are degraded (none: they are not).
    fn set_degraded(&self, repo_id: &str, reasons: Vec<String>) {
        self.update(|s| {
            if reasons.is_empty() {
                return s.degraded.remove(repo_id).is_some();
            }
            if s.degraded.get(repo_id) == Some(&reasons) {
                return false;
            }
            s.degraded.insert(repo_id.to_owned(), reasons);
            true
        });
    }

    /// The core reported that the live updates of `repo_id` are degraded: the status bar says
    /// so and, while the window has focus, the poll runs every [`LIVE_POLL_DEGRADED_MS`]. A
    /// repository with no tab is ignored, unless a repository is opening (it may be that one).
    pub(super) fn repo_degraded(&self, repo_id: &str, reason: &str) {
        if self.is_removed(repo_id) {
            return;
        }
        let added = self.update(|s| {
            let known = s.tabs.iter().any(|t| t.repo_id.as_deref() == Some(repo_id));
            if !known && s.opening.is_none() {
                return false;
            }
            let reasons = s.degraded.entry(repo_id.to_owned()).or_default();
            if reasons.iter().any(|r| r == reason) {
                return false;
            }
            reasons.push(reason.to_owned());
            reasons.sort();
            true
        });
        let polling = {
            let inner = self.inner();
            inner.window_active && !inner.checking
        };
        if added && polling {
            self.arm_live_poll();
        }
    }

    /// Forgets the degraded state of a closed repository.
    pub(super) fn forget_degraded(&self, repo_id: &str) {
        self.update(|s| s.degraded.remove(repo_id).is_some());
    }
}

//! The sizes of the commits near the view (Rust addition). The background load stops after the
//! newest [`CHURN_BUDGET`](super::CHURN_BUDGET) commits; further down, after "Load older" and in
//! merged work that is shown on its own lanes, the graph asks for what it shows, once its rows
//! rest. One request runs at a time and the backend reads four commits of it side by side. What is
//! no longer near the view is not read; nothing is asked for twice, not even when it failed.

use std::collections::{HashSet, VecDeque};

use gitaverse_kernel::{CallOptions, CancellationToken};

use super::{AppStore, Inner};

/// Commits per request: few, so that the first sizes show soon and little is lost when the view
/// moves on.
const SIZES_CHUNK: usize = 8;

/// The running load of sizes near the view.
pub(super) struct NearSizes {
    repo_id: String,
    /// Of the request in flight.
    token: CancellationToken,
    in_flight: Vec<String>,
    /// What comes next, the rows in view first.
    queue: VecDeque<String>,
}

impl NearSizes {
    /// A load of `queue` before its first request.
    fn waiting(repo_id: String, queue: VecDeque<String>) -> Self {
        Self {
            repo_id,
            token: CancellationToken::new(),
            in_flight: Vec::new(),
            queue,
        }
    }
}

impl Inner {
    /// Whether the size of commit `id` was asked for, here or by the background load.
    fn size_asked(&self, repo_id: &str, id: &str) -> bool {
        let asked = self.churn_asked.get(repo_id);
        let near = self.sizes_asked.get(repo_id);
        [asked, near].into_iter().flatten().any(|a| a.contains(id))
    }

    /// Ends the load near the view. Its unanswered commits can be asked for again.
    fn take_sizes(&mut self) -> Option<NearSizes> {
        let load = self.sizes.take()?;
        if let Some(asked) = self.sizes_asked.get_mut(&load.repo_id) {
            for id in &load.in_flight {
                asked.remove(id);
            }
        }
        Some(load)
    }

    /// The token of the request in flight, when the store is disposed.
    pub(super) fn take_sizes_token(&mut self) -> Option<CancellationToken> {
        self.take_sizes().map(|l| l.token)
    }

    /// Forgets what was asked for in a closed repository; returns the token of its request.
    pub(super) fn forget_sizes(&mut self, repo_id: &str) -> Option<CancellationToken> {
        let own = self.sizes.as_ref().is_some_and(|l| l.repo_id == repo_id);
        let load = if own { self.take_sizes() } else { None };
        self.sizes_asked.remove(repo_id);
        load.map(|l| l.token)
    }
}

impl AppStore {
    /// Whether a size of `ids`, commits of the shown repository that have none, was not asked for
    /// yet. The demo knows all of its sizes.
    pub fn misses_sizes(&self, ids: &[String]) -> bool {
        let Some(real) = self.real() else {
            return false;
        };
        let inner = self.inner();
        ids.iter().any(|id| !inner.size_asked(&real.repo_id, id))
    }

    /// Loads the sizes of `near`, the commits without one near the view and the most important
    /// first, and stops loading any others.
    pub fn load_sizes(&self, near: &[String]) {
        self.keep_sizes(near);
        let Some(real) = self.real() else {
            return;
        };
        {
            let mut inner = self.inner();
            let todo: VecDeque<String> = near
                .iter()
                .filter(|id| !inner.size_asked(&real.repo_id, id))
                .cloned()
                .collect();
            if let Some(load) = &mut inner.sizes {
                load.queue = todo;
                return;
            }
            if todo.is_empty() || inner.disposed {
                return;
            }
            inner.sizes = Some(NearSizes::waiting(real.repo_id, todo));
        }
        self.next_sizes(None);
    }

    /// The view moved, or another repository is shown: sizes of commits that are not in `near`
    /// are no longer loaded.
    pub fn keep_sizes(&self, near: &[String]) {
        let shown = self.real().map(|r| r.repo_id);
        let (token, more) = {
            let mut inner = self.inner();
            let Some(load) = &mut inner.sizes else {
                return;
            };
            let near: HashSet<&str> = if shown.as_ref() == Some(&load.repo_id) {
                near.iter().map(String::as_str).collect()
            } else {
                HashSet::new()
            };
            load.queue.retain(|id| near.contains(id.as_str()));
            if load.in_flight.iter().any(|id| near.contains(id.as_str())) {
                return;
            }
            let Some(old) = inner.take_sizes() else {
                return;
            };
            let more = !old.queue.is_empty();
            if more {
                inner.sizes = Some(NearSizes::waiting(old.repo_id, old.queue));
            }
            (old.token, more)
        };
        // Outside the lock: cancellation runs the token's callbacks synchronously.
        token.cancel();
        if more {
            self.next_sizes(None);
        }
    }

    /// Asks for the next commits of the load, unless `after`, the request that ended, is no longer
    /// the one the load waits for.
    fn next_sizes(&self, after: Option<&CancellationToken>) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let (repo_id, chunk, token) = {
            let mut guard = self.inner();
            let inner = &mut *guard;
            let Some(load) = inner
                .sizes
                .as_mut()
                .filter(|l| after.is_none_or(|t| l.token.same_as(t)))
            else {
                return;
            };
            let repo_id = load.repo_id.clone();
            let queue = std::mem::take(&mut load.queue);
            // The background load may have asked for some of them meanwhile.
            let mut queue: VecDeque<String> = queue
                .into_iter()
                .filter(|id| !inner.size_asked(&repo_id, id))
                .collect();
            let rest = queue.split_off(queue.len().min(SIZES_CHUNK));
            let chunk = Vec::from(queue);
            if chunk.is_empty() {
                inner.sizes = None;
                return;
            }
            let asked = inner.sizes_asked.entry(repo_id.clone()).or_default();
            asked.extend(chunk.iter().cloned());
            let token = CancellationToken::new();
            inner.sizes = Some(NearSizes {
                repo_id: repo_id.clone(),
                token: token.clone(),
                in_flight: chunk.clone(),
                queue: rest,
            });
            (repo_id, chunk, token)
        };
        let opts = CallOptions::with_cancel(token.clone());
        let pending = bridge.churn(repo_id.clone(), chunk, opts);
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            // A failed request is not tried again: the same rows would ask for ever.
            if let Ok(sizes) = result
                && !token.is_cancelled()
                && !sizes.is_empty()
            {
                store.merge_into_extras(&repo_id, |extras| {
                    for (id, size) in &sizes {
                        extras.edit(id, |e| e.churn = Some(*size));
                    }
                });
            }
            store.next_sizes(Some(&token));
        });
    }
}

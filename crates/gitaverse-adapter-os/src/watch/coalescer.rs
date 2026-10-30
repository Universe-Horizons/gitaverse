//! Coalesces raw watcher events into `WatchBatch`es (port of `watch/batch-coalescer.ts`): a
//! fixed window opened by the first event, de-duplicated paths in arrival order, and an
//! overflow flag instead of unbounded growth.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::{WatchBatch, WatchCallback};

use crate::internal::lock;

/// Created directories kept per batch at most: a consumer only needs to know that some
/// appeared, and an `npm install` creates thousands.
const MAX_CREATED_DIRS: usize = 64;

#[derive(Default)]
struct State {
    paths: Vec<PathBuf>,
    seen: HashSet<PathBuf>,
    /// Directories that appeared, kept through an overflow (at most [`MAX_CREATED_DIRS`]).
    created_dirs: Vec<PathBuf>,
    overflow: bool,
    timer: Option<Release>,
    disposed: bool,
}

struct Inner {
    deliver: WatchCallback,
    timers: Arc<dyn TimerSource>,
    window: Duration,
    max_paths: usize,
    state: Mutex<State>,
}

/// Collects paths and delivers one batch per window. Shared by the watcher's threads (event
/// dispatch, clock) and the release handle; the callback runs with no lock held.
#[derive(Clone)]
pub(crate) struct BatchCoalescer {
    inner: Arc<Inner>,
}

impl BatchCoalescer {
    pub(crate) fn new(
        deliver: WatchCallback,
        timers: Arc<dyn TimerSource>,
        window: Duration,
        max_paths: usize,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                deliver,
                timers,
                window,
                max_paths,
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// Adds one changed path.
    pub(crate) fn add(&self, path: PathBuf) {
        let mut state = lock(&self.inner.state);
        if state.disposed {
            return;
        }
        if !state.overflow && state.seen.insert(path.clone()) {
            state.paths.push(path);
            if state.paths.len() > self.inner.max_paths {
                state.overflow = true;
                state.paths.clear();
                state.seen.clear();
            }
        }
        self.schedule(&mut state);
    }

    /// Adds a directory that appeared (and is reported as a changed path as well).
    pub(crate) fn add_created_dir(&self, dir: PathBuf) {
        {
            let mut state = lock(&self.inner.state);
            if state.disposed {
                return;
            }
            if state.created_dirs.len() < MAX_CREATED_DIRS && !state.created_dirs.contains(&dir) {
                state.created_dirs.push(dir.clone());
            }
        }
        self.add(dir);
    }

    /// Flags the current batch as overflowed (events were lost or too many to keep).
    pub(crate) fn mark_overflow(&self) {
        let mut state = lock(&self.inner.state);
        if state.disposed {
            return;
        }
        state.overflow = true;
        state.paths.clear();
        state.seen.clear();
        self.schedule(&mut state);
    }

    /// Delivers the pending batch now, if any.
    pub(crate) fn flush(&self) {
        let (timer, batch) = {
            let mut state = lock(&self.inner.state);
            let timer = state.timer.take();
            if state.disposed
                || (!state.overflow && state.paths.is_empty() && state.created_dirs.is_empty())
            {
                (timer, None)
            } else {
                state.seen.clear();
                let batch = WatchBatch {
                    paths: std::mem::take(&mut state.paths),
                    overflow: std::mem::replace(&mut state.overflow, false),
                    created_dirs: std::mem::take(&mut state.created_dirs),
                };
                (timer, Some(batch))
            }
        };
        drop(timer);
        if let Some(batch) = batch {
            (self.inner.deliver)(batch);
        }
    }

    /// Stops delivery and drops anything pending; idempotent.
    pub(crate) fn dispose(&self) {
        let timer = {
            let mut state = lock(&self.inner.state);
            state.disposed = true;
            state.paths.clear();
            state.seen.clear();
            state.created_dirs.clear();
            state.timer.take()
        };
        drop(timer);
    }

    fn schedule(&self, state: &mut State) {
        if state.timer.is_some() {
            return;
        }
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        state.timer = Some(self.inner.timers.set_timeout(
            self.inner.window,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    let this = BatchCoalescer { inner };
                    // The timer has fired: forget its handle without releasing it again.
                    if let Some(fired) = lock(&this.inner.state).timer.take() {
                        fired.detach();
                    }
                    this.flush();
                }
            }),
        ));
    }
}

#[cfg(test)]
#[path = "coalescer_tests.rs"]
mod tests;

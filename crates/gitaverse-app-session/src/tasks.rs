//! [`BackgroundTasks`]: the futures that session components start in the background (the
//! follow-up of a timer or an event), driven by whoever runs them.
//!
//! TypeScript starts such work with `void promise`; the event loop runs it. Rust libraries never
//! spawn (rust-coding-standards.md §9, §13.2), so a component puts that work here and the host
//! spawns [`BackgroundTasks::run`]. An API that waits for background work it started (the shared
//! git-dir watch, `CommitGraphMaintenance::when_idle`) drives the set itself while it waits, so
//! it never depends on a runner being present.

use std::fmt;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};

use futures_lite::future::poll_fn;
use gitaverse_kernel::{BoxFuture, CancellationToken};

#[derive(Default)]
struct State {
    /// Tasks waiting to be polled (tasks being polled by a driver are taken out).
    tasks: Vec<BoxFuture<'static, ()>>,
    /// Tasks not finished yet, including the ones a driver has taken out.
    active: usize,
    /// Wakers of the drivers currently waiting.
    drivers: Vec<(u64, Waker)>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
}

static NEXT_DRIVER: AtomicU64 = AtomicU64::new(0);

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, State> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn wake_drivers(&self) {
        let wakers: Vec<Waker> = lock(self).drivers.iter().map(|(_, w)| w.clone()).collect();
        for waker in wakers {
            waker.wake();
        }
    }
}

/// Wakes every driver: whichever polls next finds the task again.
struct TaskWaker(Weak<Shared>);

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if let Some(shared) = self.0.upgrade() {
            shared.wake_drivers();
        }
    }
}

/// A set of `'static` background futures (Rust addition; see the module docs).
///
/// Clones share the set. Several drivers may poll the set at once: each takes the tasks that are
/// waiting, polls them and puts back the unfinished ones; a woken task wakes every driver. A
/// panicking task (a defect) propagates to the driver that polled it; the other tasks of the set
/// are kept and the panicked one stops counting as active, so the set stays usable.
#[derive(Clone, Default)]
pub struct BackgroundTasks {
    shared: Arc<Shared>,
}

impl fmt::Debug for BackgroundTasks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackgroundTasks")
            .field("active", &self.len())
            .finish()
    }
}

impl BackgroundTasks {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Unfinished tasks.
    pub fn len(&self) -> usize {
        lock(&self.shared).active
    }

    /// Whether every task has finished.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds `task`; it first runs when a driver polls the set.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        {
            let mut state = lock(&self.shared);
            state.tasks.push(Box::pin(task));
            state.active += 1;
        }
        self.shared.wake_drivers();
    }

    /// Drives the set until `cancel` is cancelled (what a host spawns).
    pub async fn run(&self, cancel: CancellationToken) {
        self.drive_until(cancel.cancelled()).await;
    }

    /// Drives the set until every task has finished, including tasks spawned meanwhile. Tasks
    /// waiting for something only the caller can deliver keep this pending.
    pub async fn run_until_idle(&self) {
        let shared = Arc::clone(&self.shared);
        self.drive_until(poll_fn(move |_| {
            if lock(&shared).active == 0 {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }))
        .await;
    }

    /// Polls `fut` and drives the set while `fut` is pending; returns `fut`'s output.
    pub async fn drive_until<F: Future>(&self, fut: F) -> F::Output {
        let mut fut = pin!(fut);
        let id = NEXT_DRIVER.fetch_add(1, Ordering::Relaxed);
        let _registration = DriverRegistration {
            shared: Arc::downgrade(&self.shared),
            id,
        };
        poll_fn(move |cx| {
            {
                let mut state = lock(&self.shared);
                match state.drivers.iter_mut().find(|(i, _)| *i == id) {
                    Some((_, waker)) => waker.clone_from(cx.waker()),
                    None => state.drivers.push((id, cx.waker().clone())),
                }
            }
            loop {
                if let Poll::Ready(out) = fut.as_mut().poll(cx) {
                    return Poll::Ready(out);
                }
                if !self.drive_once() {
                    return Poll::Pending;
                }
            }
        })
        .await
    }

    /// Polls every waiting task once; returns whether a task finished (then the caller re-checks
    /// what it waits for).
    fn drive_once(&self) -> bool {
        let taken = std::mem::take(&mut lock(&self.shared).tasks);
        if taken.is_empty() {
            return false;
        }
        let waker = Waker::from(Arc::new(TaskWaker(Arc::downgrade(&self.shared))));
        let mut cx = Context::from_waker(&waker);
        let mut pass = Pass {
            shared: &self.shared,
            pending: Vec::with_capacity(taken.len()),
            unpolled: taken.into_iter(),
            finished: 0,
            polling: false,
        };
        for mut task in pass.unpolled.by_ref() {
            pass.polling = true;
            let polled = Pin::as_mut(&mut task).poll(&mut cx);
            pass.polling = false;
            match polled {
                Poll::Ready(()) => pass.finished += 1,
                Poll::Pending => pass.pending.push(task),
            }
        }
        pass.finished > 0
    }
}

/// One pass of [`BackgroundTasks::drive_once`]. Dropping it puts the unfinished tasks back and
/// settles the count, also when a task panics: the panic propagates to the driver, but the
/// tasks taken with it are not lost (they run on the next poll of any driver) and the panicked
/// task, which unwinding dropped, no longer counts as active.
struct Pass<'a> {
    shared: &'a Shared,
    /// Polled this pass and still pending.
    pending: Vec<BoxFuture<'static, ()>>,
    /// Taken this pass, not polled yet (left over only when a task panicked).
    unpolled: std::vec::IntoIter<BoxFuture<'static, ()>>,
    finished: usize,
    /// A task is being polled; still set on drop means that task panicked.
    polling: bool,
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        let panicked = self.polling;
        let mut back = std::mem::take(&mut self.pending);
        back.extend(self.unpolled.by_ref());
        let requeued = !back.is_empty();
        {
            let mut state = lock(self.shared);
            state.active = state
                .active
                .saturating_sub(self.finished + usize::from(panicked));
            // Tasks spawned while these were polled go after them.
            back.append(&mut state.tasks);
            state.tasks = back;
        }
        if panicked {
            tracing::error!("background task panicked");
            if requeued {
                // The driver unwinds; another (or the next) driver picks the rest up.
                self.shared.wake_drivers();
            }
        }
    }
}

struct DriverRegistration {
    shared: Weak<Shared>,
    id: u64,
}

impl Drop for DriverRegistration {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            lock(&shared).drivers.retain(|(i, _)| *i != self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use futures_lite::future::{block_on, yield_now};
    use gitaverse_kernel::deferred;

    use super::*;

    #[test]
    fn run_until_idle_runs_every_task_including_ones_spawned_by_tasks() {
        let tasks = BackgroundTasks::new();
        let count = Arc::new(AtomicUsize::new(0));
        let inner = tasks.clone();
        let c = Arc::clone(&count);
        tasks.spawn(async move {
            yield_now().await;
            c.fetch_add(1, Ordering::SeqCst);
            let c2 = Arc::clone(&c);
            inner.spawn(async move {
                c2.fetch_add(1, Ordering::SeqCst);
            });
        });
        assert_eq!(tasks.len(), 1);
        block_on(tasks.run_until_idle());
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(tasks.is_empty());
    }

    #[test]
    fn drive_until_returns_when_the_future_completes_and_keeps_unfinished_tasks() {
        let tasks = BackgroundTasks::new();
        let (resolve, wait) = deferred::<()>();
        tasks.spawn(async move {
            let _ = wait.await;
        });
        let out = block_on(tasks.drive_until(async { 7 }));
        assert_eq!(out, 7);
        assert_eq!(tasks.len(), 1);
        resolve.resolve(());
        block_on(tasks.run_until_idle());
        assert!(tasks.is_empty());
    }

    /// Rust addition (audit): a panicking task propagates to its driver, but the tasks taken with
    /// it still run and the count stays right, so `run_until_idle` completes afterwards.
    #[test]
    fn a_panicking_task_keeps_its_siblings_and_the_count() {
        let tasks = BackgroundTasks::new();
        let ran = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&ran);
        tasks.spawn(async move {
            r.fetch_add(1, Ordering::SeqCst);
        });
        tasks.spawn(async {
            panic!("task defect");
        });
        let (r, r2) = (Arc::clone(&ran), Arc::clone(&ran));
        tasks.spawn(async move {
            r.fetch_add(10, Ordering::SeqCst);
        });
        let (resolve, wait) = deferred::<()>();
        tasks.spawn(async move {
            let _ = wait.await;
            r2.fetch_add(100, Ordering::SeqCst);
        });
        let thrown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            block_on(tasks.run_until_idle());
        }));
        assert!(thrown.is_err());
        assert_eq!(ran.load(Ordering::SeqCst), 1);
        assert_eq!(tasks.len(), 2);
        resolve.resolve(());
        block_on(tasks.run_until_idle());
        assert_eq!(ran.load(Ordering::SeqCst), 111);
        assert!(tasks.is_empty());
    }

    #[test]
    fn run_stops_when_cancelled() {
        let tasks = BackgroundTasks::new();
        let token = CancellationToken::new();
        let t = token.clone();
        tasks.spawn(async move {
            t.cancel();
        });
        block_on(tasks.run(token));
        assert!(tasks.is_empty());
        assert!(format!("{tasks:?}").contains("active"));
    }
}

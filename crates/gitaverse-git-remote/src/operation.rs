//! The concrete [`NetworkOperation`]: an eagerly started command whose progress events are
//! buffered (bounded, coalescing) for an optional consumer (port of
//! `remote/internal/operation.ts`).
//!
//! The run future lives in a shared slot and is advanced by whoever waits: the `result` future,
//! the `progress` stream (and its completion), one poll made when the operation is created, so
//! the command starts at once as in TypeScript, and, when the host gave the engine a
//! [`TaskSpawner`], a background driver that polls it to the end. Wakers of every waiting
//! party are woken together. Without a spawner no task exists: the command advances only while
//! `result` or `progress` is polled, and dropping both drops the run (the process tree is
//! killed by the executor, but the post-kill stale lock cleanup does not run).

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use futures_lite::Stream;
use gitaverse_kernel::{
    AppError, BoxFuture, CancellationToken, PushFuture, Pusher, Release, Result, ResultStream,
    StreamSummary,
};
use gitaverse_ports::{NetworkOperation, ProgressEvent};

use crate::TaskSpawner;

/// Upper bound of buffered events per operation.
pub(crate) const MAX_BUFFERED_EVENTS: usize = 256;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// The wakers of every party waiting on one operation; its [`Waker`] wakes them all.
#[derive(Default)]
struct Wakers {
    list: Mutex<Vec<(u64, Waker)>>,
}

impl Wakers {
    fn register(&self, id: u64, waker: &Waker) {
        let mut list = lock(&self.list);
        match list.iter_mut().find(|(i, _)| *i == id) {
            Some((_, w)) => {
                if !w.will_wake(waker) {
                    w.clone_from(waker);
                }
            }
            None => list.push((id, waker.clone())),
        }
    }

    fn remove(&self, id: u64) {
        lock(&self.list).retain(|(i, _)| *i != id);
    }

    fn wake_all(&self) {
        let wakers: Vec<Waker> = lock(&self.list).iter().map(|(_, w)| w.clone()).collect();
        for w in wakers {
            w.wake();
        }
    }
}

struct WakeAll(Arc<Wakers>);

impl Wake for WakeAll {
    fn wake(self: Arc<Self>) {
        self.0.wake_all();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.wake_all();
    }
}

#[derive(Default)]
struct EventState {
    queue: VecDeque<ProgressEvent>,
    finished: bool,
    cancelled: bool,
    /// The run's error (for the progress completion), once finished with one.
    failure: Option<AppError>,
    external: Option<Release>,
}

/// The part of an operation that does not depend on its result type.
struct Core {
    /// Cancelled by `progress.cancel()`, dropping the progress stream, or the call's token.
    cancel: CancellationToken,
    events: Mutex<EventState>,
    wakers: Arc<Wakers>,
}

impl Core {
    fn waker(&self) -> Waker {
        Waker::from(Arc::new(WakeAll(Arc::clone(&self.wakers))))
    }

    fn cancel(&self, reason: &AppError) {
        {
            let mut state = lock(&self.events);
            if !state.finished && !state.cancelled {
                state.cancelled = true;
                state.queue.clear();
            }
        }
        self.cancel.cancel_with(reason.clone());
        self.wakers.wake_all();
    }

    fn emit(&self, event: ProgressEvent) {
        {
            let mut state = lock(&self.events);
            if state.cancelled || state.finished {
                return;
            }
            if state.queue.len() >= MAX_BUFFERED_EVENTS {
                let meter = state
                    .queue
                    .iter()
                    .position(|e| matches!(e, ProgressEvent::Progress(_)))
                    .unwrap_or(0);
                state.queue.remove(meter);
            }
            state.queue.push_back(event);
        }
        self.wakers.wake_all();
    }

    fn finish(&self, failure: Option<AppError>) {
        let external = {
            let mut state = lock(&self.events);
            state.finished = true;
            state.failure = failure;
            state.external.take()
        };
        drop(external);
        self.wakers.wake_all();
    }

    fn pop(&self) -> Option<ProgressEvent> {
        lock(&self.events).queue.pop_front()
    }
}

/// What the runner of an operation receives (TS `OperationControl`).
#[derive(Clone)]
pub(crate) struct OperationControl {
    core: Arc<Core>,
}

impl std::fmt::Debug for OperationControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperationControl")
            .field("cancelled", &self.core.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl OperationControl {
    /// Cancelled when the consumer cancels (`progress.cancel()`, dropping the stream, or the
    /// call's token), with that reason (TS `signal`).
    pub(crate) fn token(&self) -> &CancellationToken {
        &self.core.cancel
    }

    /// Queues an event for the consumer (never blocks). At most [`MAX_BUFFERED_EVENTS`] wait:
    /// when full, the oldest meter update is dropped, and only when the buffer holds messages
    /// alone the oldest message.
    pub(crate) fn emit(&self, event: ProgressEvent) {
        self.core.emit(event);
    }
}

enum RunSlot<R> {
    Pending(BoxFuture<'static, Result<R>>),
    Busy,
    /// `None` once the outcome was taken, or when the run panicked.
    Done(Option<Result<R>>),
}

struct Op<R> {
    core: Arc<Core>,
    run: Mutex<RunSlot<R>>,
}

/// Marks the run finished when its poll panics, so other waiters do not hang.
struct PanicGuard<'a, R> {
    op: &'a Op<R>,
    armed: bool,
}

impl<R> Drop for PanicGuard<'_, R> {
    fn drop(&mut self) {
        if self.armed {
            *lock(&self.op.run) = RunSlot::Done(None);
            self.op.core.finish(Some(panicked()));
        }
    }
}

fn panicked() -> AppError {
    AppError::internal("the network operation panicked")
}

impl<R> Op<R> {
    /// Polls the run once (unless another party is polling it or it is done).
    fn drive(&self) {
        let mut future = {
            let mut slot = lock(&self.run);
            match std::mem::replace(&mut *slot, RunSlot::Busy) {
                RunSlot::Pending(f) => f,
                other => {
                    *slot = other;
                    return;
                }
            }
        };
        let waker = self.core.waker();
        let mut cx = Context::from_waker(&waker);
        let mut guard = PanicGuard {
            op: self,
            armed: true,
        };
        let poll = future.as_mut().poll(&mut cx);
        guard.armed = false;
        drop(guard);
        match poll {
            Poll::Ready(outcome) => {
                let failure = outcome.as_ref().err().cloned();
                *lock(&self.run) = RunSlot::Done(Some(outcome));
                self.core.finish(failure);
            }
            Poll::Pending => *lock(&self.run) = RunSlot::Pending(future),
        }
    }

    /// The outcome once the run finished (taken: only the `result` future calls this).
    fn take(&self) -> Option<Result<R>> {
        let mut slot = lock(&self.run);
        match &mut *slot {
            RunSlot::Done(outcome) => Some(outcome.take().unwrap_or_else(|| Err(panicked()))),
            RunSlot::Pending(_) | RunSlot::Busy => None,
        }
    }
}

struct ResultFuture<R> {
    op: Arc<Op<R>>,
    id: u64,
}

impl<R> Future for ResultFuture<R> {
    type Output = Result<R>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<R>> {
        self.op.core.wakers.register(self.id, cx.waker());
        if let Some(outcome) = self.op.take() {
            return Poll::Ready(outcome);
        }
        self.op.drive();
        match self.op.take() {
            Some(outcome) => Poll::Ready(outcome),
            None => Poll::Pending,
        }
    }
}

impl<R> Drop for ResultFuture<R> {
    fn drop(&mut self) {
        self.op.core.wakers.remove(self.id);
    }
}

/// Moves buffered events into the stream while driving the run, then ends the stream with the
/// operation's outcome.
async fn produce<R: Send + 'static>(
    op: Arc<Op<R>>,
    pusher: Pusher<ProgressEvent>,
    token: CancellationToken,
) -> Result<StreamSummary> {
    let core = Arc::clone(&op.core);
    // Cancelling or dropping the stream cancels the operation.
    let link = {
        let core = Arc::downgrade(&core);
        token.on_cancel(move |reason| {
            if let Some(core) = core.upgrade() {
                core.cancel(reason);
            }
        })
    };
    let id = next_id();
    let mut pushed: u64 = 0;
    let mut in_flight: Option<PushFuture> = None;
    let mut first = true;
    poll_fn(|cx| {
        core.wakers.register(id, cx.waker());
        if first {
            // The creation poll: start the command, but keep every event for the consumer.
            first = false;
            op.drive();
            return Poll::Pending;
        }
        op.drive();
        loop {
            if let Some(push) = in_flight.as_mut() {
                if Pin::new(push).poll(cx).is_pending() {
                    break;
                }
                in_flight = None;
            }
            match core.pop() {
                Some(event) => {
                    in_flight = Some(pusher.push(event));
                    pushed += 1;
                }
                None => break,
            }
        }
        if lock(&core.events).finished {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    core.wakers.remove(id);
    drop(link);
    let (cancelled, failure) = {
        let state = lock(&core.events);
        (state.cancelled, state.failure.clone())
    };
    if cancelled {
        return Err(core.cancel.reason().unwrap_or_else(AppError::cancelled));
    }
    if let Some(e) = failure {
        return Err(e);
    }
    // Events still buffered stay readable after the end (no waiting for the consumer).
    while let Some(event) = core.pop() {
        drop(pusher.push(event));
        pushed += 1;
    }
    Ok(StreamSummary {
        count: pushed,
        partial: false,
    })
}

/// Polls the run until it finished, for the background driver.
async fn drive_to_end<R>(op: Arc<Op<R>>) {
    let id = next_id();
    poll_fn(|cx| {
        op.core.wakers.register(id, cx.waker());
        op.drive();
        if lock(&op.core.events).finished {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    op.core.wakers.remove(id);
}

/// Starts `run` immediately and wraps it as a [`NetworkOperation`].
///
/// `run` receives the [`OperationControl`] (cancellation token and event sink). `external`
/// (the call's token) cancels the operation with its reason. `progress` completes with the
/// number of events it carried, the run's error, or the cancellation reason when the operation
/// was cancelled (even if the run then succeeded); `result` is the run's own outcome. A panic
/// of the run reaches whoever was polling it; the other parties see `Internal`. With `spawn`,
/// a background driver also polls the run to its end, so it finishes even if nobody waits.
pub(crate) fn start_operation<R, F, Fut>(
    run: F,
    external: &CancellationToken,
    spawn: Option<&TaskSpawner>,
) -> NetworkOperation<R>
where
    R: Send + 'static,
    F: FnOnce(OperationControl) -> Fut,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let core = Arc::new(Core {
        cancel: CancellationToken::new(),
        events: Mutex::new(EventState::default()),
        wakers: Arc::default(),
    });
    let control = OperationControl {
        core: Arc::clone(&core),
    };
    let op = Arc::new(Op {
        core: Arc::clone(&core),
        run: Mutex::new(RunSlot::Pending(Box::pin(run(control)))),
    });
    // Weak: an operation dropped before it finished must not stay registered (and alive) on a
    // long-lived call token.
    let registration = {
        let core = Arc::downgrade(&core);
        external.on_cancel(move |reason| {
            if let Some(core) = core.upgrade() {
                core.cancel(reason);
            }
        })
    };
    {
        let mut state = lock(&core.events);
        if state.finished {
            drop(state);
            drop(registration);
        } else {
            state.external = Some(registration);
        }
    }
    let producer_op = Arc::clone(&op);
    let mut progress = ResultStream::with_cancel(
        move |pusher, token| produce(producer_op, pusher, token),
        &core.cancel,
    );
    // Start the producer (it links the stream's cancellation to the operation) and the command.
    let waker = Waker::noop();
    let first = Pin::new(&mut progress).poll_next(&mut Context::from_waker(waker));
    // Pending, or the end when the call's token was cancelled before the start.
    debug_assert!(
        !matches!(first, Poll::Ready(Some(_))),
        "the creation poll yields no event"
    );
    if let Some(spawn) = spawn {
        spawn(Box::pin(drive_to_end(Arc::clone(&op))));
    }
    NetworkOperation {
        progress,
        result: Box::pin(ResultFuture { op, id: next_id() }),
    }
}

#[cfg(test)]
#[path = "operation_tests.rs"]
mod tests;

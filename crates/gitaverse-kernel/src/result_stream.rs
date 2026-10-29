//! [`ResultStream`]: a cancellable, back-pressured stream whose outcome is a `Result`
//! (architecture.md §5 "Streaming iterator", coding standards §5.8). Port of
//! `packages/kernel/src/result-stream.ts`.
//!
//! No task is spawned: the producer future is driven by whoever polls the stream (or its
//! [`Completion`]), so the producer advances only while somebody is waiting for it.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use futures_lite::Stream;
use serde::Serialize;

use crate::call_options::BoxFuture;
use crate::cancel::CancellationToken;
use crate::error::AppError;
use crate::release::Release;
use crate::result::Result;
use crate::wake::{WakerSet, lock};

static NEXT_POLLER: AtomicU64 = AtomicU64::new(0);

/// Outcome of a completed stream. `partial` is true when not every record was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StreamSummary {
    /// Number of records produced.
    pub count: u64,
    /// Whether the output is incomplete.
    pub partial: bool,
}

type Producer<T> = Box<
    dyn FnOnce(Pusher<T>, CancellationToken) -> BoxFuture<'static, Result<StreamSummary>> + Send,
>;

enum ProducerSlot<T> {
    NotStarted(Producer<T>),
    Running(BoxFuture<'static, Result<StreamSummary>>),
    /// Taken out by the caller polling it right now.
    Busy,
    Done,
}

#[derive(Default)]
struct PushSlot {
    done: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl PushSlot {
    fn complete(&self) {
        self.done.store(true, Ordering::SeqCst);
        let waker = lock(&self.waker).take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "the four flags mirror the TypeScript state machine and change independently"
)]
struct ChannelState<T> {
    queue: VecDeque<(T, Arc<PushSlot>)>,
    started: bool,
    settled: bool,
    ended: bool,
    cancelled: bool,
    delivered: u64,
    completion: Option<Result<StreamSummary>>,
    external: Option<Release>,
}

struct Channel<T> {
    state: Mutex<ChannelState<T>>,
    token: CancellationToken,
    wakers: Arc<WakerSet>,
}

impl<T> Channel<T> {
    /// Ends iteration: queued records are dropped and their pushes resolve.
    fn end_locked(state: &mut ChannelState<T>) -> Vec<Arc<PushSlot>> {
        state.ended = true;
        state.queue.drain(..).map(|(_, slot)| slot).collect()
    }

    fn complete(&self, slots: Vec<Arc<PushSlot>>) {
        for slot in slots {
            slot.complete();
        }
        self.wakers.wake_all();
    }

    fn finish(&self, result: Result<StreamSummary>) {
        let (slots, external) = {
            let mut state = lock(&self.state);
            if state.settled {
                return;
            }
            state.settled = true;
            let external = state.external.take();
            let slots = if result.is_err() || state.queue.is_empty() {
                Self::end_locked(&mut state)
            } else {
                Vec::new()
            };
            state.completion = Some(result);
            (slots, external)
        };
        drop(external);
        self.complete(slots);
    }

    fn cancel_with(&self, reason: &AppError) {
        let (abort, finish_now, slots, delivered) = {
            let mut state = lock(&self.state);
            if state.ended && state.settled {
                return;
            }
            let abort = !state.settled;
            if abort {
                state.cancelled = true;
            }
            let slots = Self::end_locked(&mut state);
            let finish_now = !state.started && !state.settled;
            (abort, finish_now, slots, state.delivered)
        };
        if abort {
            self.token.cancel_with(reason.clone());
        }
        self.complete(slots);
        if finish_now {
            self.finish(Err(reason.clone().with_partial(delivered)));
        }
    }

    fn on_settled(&self, result: Result<StreamSummary>) {
        let (cancelled, delivered) = {
            let state = lock(&self.state);
            (state.cancelled, state.delivered)
        };
        if cancelled {
            let reason = self.token.reason().unwrap_or_else(AppError::cancelled);
            self.finish(Err(reason.with_partial(delivered)));
        } else {
            self.finish(result.map_err(|e| e.with_partial(delivered)));
        }
    }

    /// Takes the next queued record, resolving its push.
    fn take(&self) -> Option<T> {
        let (value, slot, ended) = {
            let mut state = lock(&self.state);
            let (value, slot) = state.queue.pop_front()?;
            state.delivered += 1;
            let ended = if state.settled && state.queue.is_empty() {
                Self::end_locked(&mut state)
            } else {
                Vec::new()
            };
            (value, slot, ended)
        };
        slot.complete();
        if !ended.is_empty() || lock(&self.state).ended {
            self.complete(ended);
        }
        Some(value)
    }
}

struct Driver<T> {
    channel: Arc<Channel<T>>,
    producer: Mutex<ProducerSlot<T>>,
}

/// Turns a producer panic into an `Internal` completion so other pollers do not wait forever.
struct DriveGuard<'a, T> {
    driver: &'a Driver<T>,
    armed: bool,
}

impl<T> Drop for DriveGuard<'_, T> {
    fn drop(&mut self) {
        if self.armed {
            *lock(&self.driver.producer) = ProducerSlot::Done;
            self.driver.channel.on_settled(Err(AppError::internal(
                "the result stream producer panicked",
            )));
        }
    }
}

impl<T> Driver<T> {
    /// Polls (and on the first call starts) the producer, registering `cx`'s waker.
    fn drive(&self, cx: &mut Context<'_>, poller: u64) {
        self.channel.wakers.register(poller, cx.waker());
        let taken = std::mem::replace(&mut *lock(&self.producer), ProducerSlot::Busy);
        let mut guard = DriveGuard {
            driver: self,
            armed: true,
        };
        let mut future = match taken {
            ProducerSlot::NotStarted(start) => start(
                Pusher {
                    channel: Arc::clone(&self.channel),
                },
                self.channel.token.clone(),
            ),
            ProducerSlot::Running(future) => future,
            ProducerSlot::Busy => {
                guard.armed = false;
                return;
            }
            ProducerSlot::Done => {
                guard.armed = false;
                *lock(&self.producer) = ProducerSlot::Done;
                return;
            }
        };
        let waker = self.channel.wakers.waker();
        let mut inner = Context::from_waker(&waker);
        let poll = future.as_mut().poll(&mut inner);
        guard.armed = false;
        drop(guard);
        match poll {
            Poll::Ready(result) => {
                *lock(&self.producer) = ProducerSlot::Done;
                drop(future);
                self.channel.on_settled(result);
            }
            Poll::Pending => *lock(&self.producer) = ProducerSlot::Running(future),
        }
    }
}

/// The handle a producer pushes records through.
pub struct Pusher<T> {
    channel: Arc<Channel<T>>,
}

impl<T> Clone for Pusher<T> {
    fn clone(&self) -> Self {
        Self {
            channel: Arc::clone(&self.channel),
        }
    }
}

impl<T> Pusher<T> {
    /// Queues `record` (immediately, even if the returned future is never awaited). The future
    /// resolves once the consumer has taken the record, so a producer that awaits each push is
    /// back-pressured to one record in flight. After cancellation or completion the record is
    /// dropped and the future resolves at once.
    pub fn push(&self, record: T) -> PushFuture {
        let slot = {
            let mut state = lock(&self.channel.state);
            if state.ended || state.settled || self.channel.token.is_cancelled() {
                return PushFuture { slot: None };
            }
            let slot = Arc::new(PushSlot::default());
            state.queue.push_back((record, Arc::clone(&slot)));
            slot
        };
        self.channel.wakers.wake_all();
        PushFuture { slot: Some(slot) }
    }
}

impl<T> fmt::Debug for Pusher<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pusher").finish_non_exhaustive()
    }
}

/// Resolves when a pushed record has been taken (or dropped by cancellation).
#[derive(Debug)]
pub struct PushFuture {
    slot: Option<Arc<PushSlot>>,
}

impl fmt::Debug for PushSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushSlot")
            .field("done", &self.done.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl Future for PushFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let Some(slot) = &self.slot else {
            return Poll::Ready(());
        };
        if slot.done.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        *lock(&slot.waker) = Some(cx.waker().clone());
        if slot.done.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        Poll::Pending
    }
}

/// A stream of records plus a [`completion`](Self::completion) that resolves with the
/// stream's outcome.
///
/// Records already yielded stay valid when the completion is an `Err`; such errors carry the
/// details `partial` and `count` (the number of records delivered). The producer starts lazily,
/// on the first poll of the stream. Dropping the stream before it ended cancels it.
///
/// - The producer's `Result` becomes the completion. On `Err`, iteration stops immediately
///   (queued records are dropped) and the error gains `partial`/`count` unless it already has
///   `partial`.
/// - On cancellation ([`cancel`](Self::cancel), drop, or the token of
///   [`with_cancel`](Self::with_cancel)), the producer's token is cancelled, every pending push
///   resolves (the producer should then return), and the completion becomes the cancellation
///   reason (`Cancelled`, or e.g. `Timeout`) once the producer has returned, whatever it
///   returned.
/// - A producer panic (a defect) propagates to the poller; the completion becomes `Internal`.
pub struct ResultStream<T> {
    driver: Arc<Driver<T>>,
    poller: u64,
}

impl<T: Send + 'static> ResultStream<T> {
    /// A stream fed by `producer(push, token)`.
    pub fn new<F, Fut>(producer: F) -> Self
    where
        F: FnOnce(Pusher<T>, CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = Result<StreamSummary>> + Send + 'static,
    {
        let producer: Producer<T> = Box::new(move |push, token| Box::pin(producer(push, token)));
        let channel = Arc::new(Channel {
            state: Mutex::new(ChannelState {
                queue: VecDeque::new(),
                started: false,
                settled: false,
                ended: false,
                cancelled: false,
                delivered: 0,
                completion: None,
                external: None,
            }),
            token: CancellationToken::new(),
            wakers: Arc::default(),
        });
        Self {
            driver: Arc::new(Driver {
                channel,
                producer: Mutex::new(ProducerSlot::NotStarted(producer)),
            }),
            poller: NEXT_POLLER.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// A stream that is also cancelled, with the token's reason, when `cancel` is (immediately
    /// if it already is). The registration is removed once the stream completes.
    pub fn with_cancel<F, Fut>(producer: F, cancel: &CancellationToken) -> Self
    where
        F: FnOnce(Pusher<T>, CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = Result<StreamSummary>> + Send + 'static,
    {
        let stream = Self::new(producer);
        let weak = Arc::downgrade(&stream.driver.channel);
        let registration = cancel.on_cancel(move |reason| {
            if let Some(channel) = weak.upgrade() {
                channel.cancel_with(reason);
            }
        });
        let unused = {
            let mut state = lock(&stream.driver.channel.state);
            if state.settled {
                Some(registration)
            } else {
                state.external = Some(registration);
                None
            }
        };
        drop(unused);
        stream
    }
}

impl<T> ResultStream<T> {
    /// Cancels the producer and ends iteration; idempotent. The completion becomes
    /// `Err(Cancelled)` unless the producer had already completed.
    pub fn cancel(&self) {
        self.driver.channel.cancel_with(&AppError::cancelled());
    }

    /// A future of the stream's outcome. It stays valid after the stream is dropped, and it
    /// drives the producer once the stream has started.
    pub fn completion(&self) -> Completion<T> {
        Completion {
            driver: Arc::clone(&self.driver),
            poller: NEXT_POLLER.fetch_add(1, Ordering::Relaxed),
        }
    }
}

impl<T> Stream for ResultStream<T> {
    type Item = T;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let channel = &self.driver.channel;
        if let Some(item) = channel.take() {
            return Poll::Ready(Some(item));
        }
        {
            let mut state = lock(&channel.state);
            if state.ended {
                return Poll::Ready(None);
            }
            state.started = true;
        }
        self.driver.drive(cx, self.poller);
        if let Some(item) = channel.take() {
            return Poll::Ready(Some(item));
        }
        if lock(&channel.state).ended {
            return Poll::Ready(None);
        }
        Poll::Pending
    }
}

impl<T> Drop for ResultStream<T> {
    fn drop(&mut self) {
        self.driver.channel.wakers.remove(self.poller);
        self.driver.channel.cancel_with(&AppError::cancelled());
    }
}

impl<T> fmt::Debug for ResultStream<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.driver.channel.state);
        f.debug_struct("ResultStream")
            .field("started", &state.started)
            .field("ended", &state.ended)
            .field("delivered", &state.delivered)
            .finish_non_exhaustive()
    }
}

/// The outcome of a [`ResultStream`] (see [`ResultStream::completion`]).
pub struct Completion<T> {
    driver: Arc<Driver<T>>,
    poller: u64,
}

impl<T> Future for Completion<T> {
    type Output = Result<StreamSummary>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<StreamSummary>> {
        let channel = &self.driver.channel;
        channel.wakers.register(self.poller, cx.waker());
        let started = {
            let state = lock(&channel.state);
            if let Some(completion) = &state.completion {
                return Poll::Ready(completion.clone());
            }
            state.started
        };
        if started {
            self.driver.drive(cx, self.poller);
        }
        match &lock(&channel.state).completion {
            Some(completion) => Poll::Ready(completion.clone()),
            None => Poll::Pending,
        }
    }
}

impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        self.driver.channel.wakers.remove(self.poller);
    }
}

impl<T> fmt::Debug for Completion<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Completion").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{DetailValue, ErrorCode, Message};
    use futures_lite::StreamExt;
    use std::collections::BTreeMap;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    #[expect(clippy::unnecessary_wraps, reason = "producers return a Result")]
    fn summary(count: u64) -> Result<StreamSummary> {
        Ok(StreamSummary {
            count,
            partial: false,
        })
    }

    fn collect<T: Send + 'static>(stream: &mut ResultStream<T>) -> Vec<T> {
        smol::block_on(async {
            let mut out = Vec::new();
            while let Some(x) = stream.next().await {
                out.push(x);
            }
            out
        })
    }

    fn from_vec<T: Clone + Send + 'static>(items: Vec<T>) -> ResultStream<T> {
        ResultStream::new(move |push, token| async move {
            let mut n = 0;
            for item in items {
                token.check()?;
                push.push(item).await;
                n += 1;
            }
            summary(n)
        })
    }

    fn partial_details(partial: bool, count: i64) -> BTreeMap<String, DetailValue> {
        [
            ("count".to_owned(), DetailValue::Int(count)),
            ("partial".to_owned(), DetailValue::Bool(partial)),
        ]
        .into()
    }

    fn err_of(r: Result<StreamSummary>) -> AppError {
        r.unwrap_err()
    }

    #[test]
    fn yields_every_record_in_order_and_completes_with_the_summary() {
        let mut s = from_vec(vec![1, 2, 3]);
        assert_eq!(collect(&mut s), [1, 2, 3]);
        assert_eq!(smol::block_on(s.completion()), summary(3));
    }

    #[test]
    fn handles_an_empty_producer() {
        let mut s = from_vec::<i32>(vec![]);
        assert_eq!(collect(&mut s), Vec::<i32>::new());
        assert_eq!(smol::block_on(s.completion()), summary(0));
    }

    #[test]
    fn streams_a_huge_input_with_bounded_buffering() {
        let pushed = Arc::new(AtomicU64::new(0));
        let taken = Arc::new(AtomicU64::new(0));
        let max_ahead = Arc::new(AtomicU64::new(0));
        let (p, t, m) = (pushed.clone(), taken.clone(), max_ahead.clone());
        let mut s = ResultStream::new(move |push, _| async move {
            for i in 0..50_000_u64 {
                let ahead = p.fetch_add(1, Ordering::SeqCst) + 1 - t.load(Ordering::SeqCst);
                m.fetch_max(ahead, Ordering::SeqCst);
                push.push(i).await;
            }
            summary(50_000)
        });
        let sum = smol::block_on(async {
            let mut sum = 0;
            while let Some(x) = s.next().await {
                taken.fetch_add(1, Ordering::SeqCst);
                sum += x;
            }
            sum
        });
        assert_eq!(sum, 50_000 * 49_999 / 2);
        assert!(max_ahead.load(Ordering::SeqCst) <= 2);
        assert_eq!(smol::block_on(s.completion()), summary(50_000));
    }

    #[test]
    fn starts_lazily_on_the_first_poll() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let mut s = ResultStream::<i32>::new(move |_, _| {
            c.fetch_add(1, Ordering::SeqCst);
            async { summary(0) }
        });
        let completion = s.completion();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        collect(&mut s);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(smol::block_on(completion), summary(0));
    }

    #[test]
    fn applies_back_pressure_push_resolves_only_when_the_consumer_takes_the_record() {
        // The producer is driven by the consumer's polls, so each step runs on the next poll.
        let events: Arc<Mutex<Vec<&str>>> = Arc::default();
        let e = events.clone();
        let mut s = ResultStream::new(move |push, _| async move {
            e.lock().unwrap().push("push a");
            push.push("a").await;
            e.lock().unwrap().push("a taken");
            push.push("b").await;
            e.lock().unwrap().push("b taken");
            summary(2)
        });
        assert_eq!(smol::block_on(s.next()), Some("a"));
        assert_eq!(*events.lock().unwrap(), ["push a"]);
        assert_eq!(smol::block_on(s.next()), Some("b"));
        assert_eq!(*events.lock().unwrap(), ["push a", "a taken"]);
        assert_eq!(smol::block_on(s.next()), None);
        assert_eq!(*events.lock().unwrap(), ["push a", "a taken", "b taken"]);
    }

    #[test]
    fn delivers_records_pushed_without_awaiting_then_ends() {
        let mut s = ResultStream::new(|push, _| async move {
            drop(push.push(1));
            drop(push.push(2));
            drop(push.push(3));
            summary(3)
        });
        assert_eq!(collect(&mut s), [1, 2, 3]);
        assert_eq!(smol::block_on(s.completion()), summary(3));
    }

    #[test]
    fn keeps_returning_none_after_the_end() {
        let mut s = from_vec(vec![1]);
        assert_eq!(smol::block_on(s.next()), Some(1));
        assert_eq!(smol::block_on(s.next()), None);
        assert_eq!(smol::block_on(s.next()), None);
    }

    #[test]
    fn passes_the_producer_summary_through_partial_true() {
        let mut s = ResultStream::new(|push, _| async move {
            push.push(1).await;
            Ok(StreamSummary {
                count: 1,
                partial: true,
            })
        });
        collect(&mut s);
        assert_eq!(
            smol::block_on(s.completion()),
            Ok(StreamSummary {
                count: 1,
                partial: true
            })
        );
    }

    #[test]
    fn stops_on_err_and_marks_partial_with_the_delivered_count() {
        let failure = AppError::new(ErrorCode::ParseError, Message::new("p", "p"));
        let mut s = ResultStream::new(move |push, _| async move {
            push.push(1).await;
            push.push(2).await;
            Err(failure)
        });
        assert_eq!(collect(&mut s), [1, 2]);
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.code(), ErrorCode::ParseError);
        assert_eq!(e.details().get("partial"), Some(&DetailValue::Bool(true)));
        assert_eq!(e.details().get("count"), Some(&DetailValue::Int(2)));
    }

    #[test]
    fn reports_partial_false_when_nothing_was_delivered() {
        let mut s = ResultStream::<i32>::new(|_, _| async {
            Err(AppError::new(
                ErrorCode::NotARepository,
                Message::new("n", "n"),
            ))
        });
        assert_eq!(collect(&mut s), Vec::<i32>::new());
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.details().extra(), &partial_details(false, 0));
    }

    #[test]
    fn keeps_partial_count_supplied_by_the_producer_and_preserves_cause_and_retryable() {
        let failure = AppError::new(ErrorCode::Io, Message::new("io", "io"))
            .retryable(true)
            .with_cause_message("io");
        let mut s = ResultStream::<i32>::new(move |_, _| async move { Err(failure) });
        collect(&mut s);
        let e = err_of(smol::block_on(s.completion()));
        assert!(e.is_retryable());
        assert_eq!(e.cause().unwrap().message, "io");

        let own = AppError::new(ErrorCode::Io, Message::new("io", "io"))
            .with_detail("partial", true)
            .with_detail("count", 7);
        let expected = own.clone();
        let mut s2 = ResultStream::<i32>::new(move |_, _| async move { Err(own) });
        collect(&mut s2);
        assert_eq!(smol::block_on(s2.completion()), Err(expected));
    }

    #[test]
    fn drops_records_queued_without_awaiting_when_the_producer_fails() {
        let mut s = ResultStream::new(|push, _| async move {
            push.push(1).await;
            drop(push.push(2));
            drop(push.push(3));
            Err(AppError::new(ErrorCode::Io, Message::new("io", "io")))
        });
        assert_eq!(smol::block_on(s.next()), Some(1));
        assert_eq!(smol::block_on(s.next()), None);
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.details().get("count"), Some(&DetailValue::Int(1)));
    }

    #[test]
    fn maps_a_cancellation_check_error_to_its_reason() {
        let mut s = ResultStream::new(|push, _| async move {
            push.push(1).await;
            let other = CancellationToken::new();
            other.cancel_with(AppError::timeout(Duration::from_millis(10)));
            other.check()?;
            summary(1)
        });
        assert_eq!(collect(&mut s), [1]);
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.code(), ErrorCode::Timeout);
        assert_eq!(e.details().get("count"), Some(&DetailValue::Int(1)));
    }

    #[test]
    fn propagates_a_producer_panic_to_the_poller_and_completes_with_internal() {
        let mut s = ResultStream::new(|push, _| async move {
            push.push(1).await;
            panic!("defect");
        });
        assert_eq!(smol::block_on(s.next()), Some(1));
        let polled =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| smol::block_on(s.next())));
        assert!(polled.is_err());
        assert_eq!(
            err_of(smol::block_on(s.completion())).code(),
            ErrorCode::Internal
        );
        assert_eq!(smol::block_on(s.next()), None);
    }

    #[test]
    fn propagates_a_synchronous_producer_panic() {
        let mut s = ResultStream::<i32>::new(|_, _| -> std::future::Ready<Result<StreamSummary>> {
            panic!("sync defect")
        });
        let completion = s.completion();
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| collect(&mut s)));
        assert!(polled.is_err());
        assert_eq!(
            err_of(smol::block_on(completion)).code(),
            ErrorCode::Internal
        );
    }

    #[test]
    fn does_not_hang_when_the_completion_is_never_awaited() {
        let mut s = ResultStream::<i32>::new(|_, _| async { panic!("quiet") });
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| collect(&mut s)));
        assert!(polled.is_err());
        drop(s);
    }

    #[test]
    fn cancel_mid_stream_aborts_the_producer_and_completes_with_cancelled() {
        let producer_token: Arc<Mutex<Option<CancellationToken>>> = Arc::default();
        let finished = Arc::new(AtomicBool::new(false));
        let (pt, f) = (producer_token.clone(), finished.clone());
        let mut s = ResultStream::new(move |push, token| async move {
            *pt.lock().unwrap() = Some(token.clone());
            let mut i = 0;
            while !token.is_cancelled() {
                push.push(i).await;
                i += 1;
            }
            f.store(true, Ordering::SeqCst);
            summary(0)
        });
        smol::block_on(s.next());
        smol::block_on(s.next());
        s.cancel();
        s.cancel();
        assert!(
            producer_token
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_cancelled()
        );
        assert_eq!(smol::block_on(s.next()), None);
        let e = err_of(smol::block_on(s.completion()));
        assert!(finished.load(Ordering::SeqCst));
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert_eq!(e.details().extra(), &partial_details(true, 2));
    }

    #[test]
    fn dropping_the_stream_mid_iteration_cancels() {
        let seen: Arc<Mutex<Option<CancellationToken>>> = Arc::default();
        let sn = seen.clone();
        let mut s = ResultStream::new(move |push, token| async move {
            *sn.lock().unwrap() = Some(token.clone());
            let mut i = 0;
            while i < 100 && !token.is_cancelled() {
                push.push(i).await;
                i += 1;
            }
            summary(100)
        });
        let completion = s.completion();
        smol::block_on(async {
            while let Some(x) = s.next().await {
                if x == 3 {
                    break;
                }
            }
        });
        drop(s);
        assert!(seen.lock().unwrap().as_ref().unwrap().is_cancelled());
        let e = err_of(smol::block_on(completion));
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert_eq!(e.details().get("count"), Some(&DetailValue::Int(4)));
    }

    #[test]
    fn cancel_before_start_never_runs_the_producer() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let mut s = ResultStream::<i32>::new(move |_, _| {
            c.fetch_add(1, Ordering::SeqCst);
            async { summary(0) }
        });
        s.cancel();
        assert_eq!(collect(&mut s), Vec::<i32>::new());
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.details().extra(), &partial_details(false, 0));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn cancel_after_a_successful_completion_keeps_the_ok_outcome() {
        let mut s = ResultStream::new(|push, _| async move {
            drop(push.push(1));
            drop(push.push(2));
            summary(2)
        });
        assert_eq!(smol::block_on(s.next()), Some(1));
        assert_eq!(smol::block_on(s.completion()), summary(2));
        s.cancel();
        assert_eq!(smol::block_on(s.next()), None);
        assert_eq!(smol::block_on(s.completion()), summary(2));
    }

    #[test]
    fn unblocks_a_producer_waiting_on_push_when_cancelled() {
        let resolved = Arc::new(AtomicBool::new(false));
        let r = resolved.clone();
        let mut s = ResultStream::new(move |push, _| async move {
            drop(push.push(0));
            push.push(1).await;
            r.store(true, Ordering::SeqCst);
            push.push(2).await; // ignored after cancel
            summary(2)
        });
        smol::block_on(s.next());
        s.cancel();
        let _ = smol::block_on(s.completion());
        assert!(resolved.load(Ordering::SeqCst));
    }

    #[test]
    fn treats_an_error_returned_after_cancellation_as_the_cancellation() {
        let mut s = ResultStream::new(|push, token| async move {
            push.push(1).await;
            token.cancelled().await;
            Err(AppError::internal("AbortError from a library"))
        });
        smol::block_on(s.next());
        s.cancel();
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.code(), ErrorCode::Cancelled);
    }

    #[test]
    fn cancels_from_an_external_token_with_its_reason() {
        let external = CancellationToken::new();
        let mut s = ResultStream::with_cancel(
            |push, token| async move {
                let mut i = 0;
                while !token.is_cancelled() {
                    push.push(i).await;
                    i += 1;
                }
                summary(0)
            },
            &external,
        );
        smol::block_on(s.next());
        external.cancel_with(AppError::timeout(Duration::from_millis(50)));
        assert_eq!(smol::block_on(s.next()), None);
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.code(), ErrorCode::Timeout);
    }

    #[test]
    fn is_cancelled_immediately_when_the_external_token_already_is() {
        let external = CancellationToken::new();
        external.cancel();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let mut s = ResultStream::<i32>::with_cancel(
            move |_, _| {
                c.fetch_add(1, Ordering::SeqCst);
                async { summary(0) }
            },
            &external,
        );
        assert_eq!(collect(&mut s), Vec::<i32>::new());
        let e = err_of(smol::block_on(s.completion()));
        assert_eq!(e.code(), ErrorCode::Cancelled);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn detaches_from_the_external_token_once_complete() {
        let external = CancellationToken::new();
        let mut s = ResultStream::<i32>::with_cancel(|_, _| async { summary(0) }, &external);
        assert_eq!(external.registration_count(), 1);
        collect(&mut s);
        assert_eq!(smol::block_on(s.completion()), summary(0));
        assert_eq!(external.registration_count(), 0);
        external.cancel();
        assert_eq!(smol::block_on(s.completion()), summary(0));
    }

    #[test]
    fn the_stream_and_its_completion_are_send() {
        fn assert_send<X: Send>(_: &X) {}
        let s = from_vec(vec![1]);
        assert_send(&s);
        assert_send(&s.completion());
    }

    #[test]
    fn a_push_after_the_producer_returned_is_dropped_even_while_records_are_queued() {
        let saved: Arc<Mutex<Option<Pusher<u32>>>> = Arc::default();
        let keep = Arc::clone(&saved);
        let mut stream = ResultStream::new(move |push: Pusher<u32>, _token| {
            drop(push.push(1));
            drop(push.push(2));
            *lock(&keep) = Some(push);
            async { summary(2) }
        });
        assert_eq!(smol::block_on(stream.next()), Some(1));
        let pusher = lock(&saved).take().unwrap();
        assert_eq!(format!("{pusher:?}"), "Pusher { .. }");
        let mut late = pusher.push(3);
        assert_eq!(format!("{late:?}"), "PushFuture { slot: None }");
        assert!(crate::test_util::poll_once(&mut late).is_ready());
        assert_eq!(collect(&mut stream), [2]);
    }

    #[test]
    fn a_pending_push_shows_whether_it_was_taken() {
        let saved: Arc<Mutex<Option<PushFuture>>> = Arc::default();
        let keep = Arc::clone(&saved);
        let mut stream = ResultStream::new(move |push: Pusher<u32>, _token| {
            *lock(&keep) = Some(push.push(1));
            std::future::pending::<Result<StreamSummary>>()
        });
        assert!(crate::test_util::poll_once(&mut stream.next()).is_ready());
        let future = lock(&saved).take().unwrap();
        assert_eq!(
            format!("{future:?}"),
            "PushFuture { slot: Some(PushSlot { done: true, .. }) }"
        );
    }

    struct CountingWaker(AtomicUsize);

    impl std::task::Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_dropped_completion_is_never_woken_again() {
        let stream = ResultStream::new(|_push: Pusher<u32>, _token| {
            std::future::pending::<Result<StreamSummary>>()
        });
        let mut completion = stream.completion();
        assert_eq!(format!("{completion:?}"), "Completion { .. }");
        let wakes = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wakes));
        assert!(
            Pin::new(&mut completion)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        drop(completion);
        stream.cancel();
        assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn taking_a_queued_record_mid_stream_does_not_wake_the_completion() {
        let mut stream = ResultStream::new(|push: Pusher<u32>, _token| {
            drop(push.push(1));
            drop(push.push(2));
            std::future::pending::<Result<StreamSummary>>()
        });
        assert_eq!(smol::block_on(stream.next()), Some(1));
        // Wakers are consumed by a wake: register the completion's after the producer ran.
        let mut completion = stream.completion();
        let wakes = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wakes));
        assert!(
            Pin::new(&mut completion)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        let before = wakes.0.load(Ordering::SeqCst);
        assert_eq!(smol::block_on(stream.next()), Some(2));
        assert_eq!(wakes.0.load(Ordering::SeqCst), before);
    }

    #[test]
    fn debug_shows_progress_only() {
        let mut stream = ResultStream::new(|push: Pusher<u32>, _token| async move {
            push.push(7).await;
            summary(1)
        });
        assert_eq!(
            format!("{stream:?}"),
            "ResultStream { started: false, ended: false, delivered: 0, .. }"
        );
        assert_eq!(collect(&mut stream), [7]);
        assert_eq!(
            format!("{stream:?}"),
            "ResultStream { started: true, ended: true, delivered: 1, .. }"
        );
    }
}

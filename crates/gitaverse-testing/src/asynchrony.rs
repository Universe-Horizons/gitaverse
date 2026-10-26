//! Polling waits and explored interleavings for gating tests (port of `async/`; ADR-0003: no
//! sleeps, no latency assertions).
//!
//! - [`eventually`] / [`eventually_async`]: resolve once a predicate holds, advancing a
//!   [`FakeClock`] between polls (or waiting in real time without one).
//! - [`interleave`]: runs tasks on a single-threaded scheduler whose every choice comes from a
//!   [`Scheduler`] (from [`arb_scheduler`] in a property), the Rust form of fast-check's
//!   `fc.scheduler()` (coding standards §4).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use futures_lite::FutureExt;
use proptest::prelude::*;

use crate::clock::FakeClock;
use crate::internal::sleep::real_sleep;

/// Options of [`eventually`].
#[derive(Debug, Clone)]
pub struct EventuallyOptions {
    /// Give up after this long (fake time with `clock`); default 5 s.
    pub timeout: Duration,
    /// Advance this clock between polls instead of waiting in real time.
    pub clock: Option<FakeClock>,
    /// Time between polls (default 10 ms, at least 1 ms).
    pub interval: Duration,
    /// Text added to the timeout failure.
    pub message: Option<String>,
}

impl Default for EventuallyOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            clock: None,
            interval: Duration::from_millis(10),
            message: None,
        }
    }
}

impl EventuallyOptions {
    /// Polls driven by `clock` (fake time), with the default timeout and interval.
    pub fn with_clock(clock: &FakeClock) -> Self {
        Self {
            clock: Some(clock.clone()),
            ..Self::default()
        }
    }
}

type Payload = Box<dyn Any + Send>;

fn is_text(payload: &Payload) -> bool {
    payload.is::<String>() || payload.is::<&str>()
}

/// Resolves as soon as `pred` returns true. A panicking predicate (an assertion) counts as "not
/// yet". After `timeout` it panics: with the last predicate panic when the predicate kept
/// panicking, otherwise with `eventually: condition not met within <n> ms[ of fake time][:
/// message]`. With a clock each poll advances fake time by `interval` (firing due timers and
/// settling, see [`FakeClock::advance_and_settle`]), so code driven by that clock makes progress
/// and no real time passes.
pub async fn eventually(mut pred: impl FnMut() -> bool, opts: EventuallyOptions) {
    eventually_async(move || std::future::ready(pred()), opts).await;
}

/// [`eventually`] with an async predicate.
pub async fn eventually_async<F, Fut>(mut pred: F, opts: EventuallyOptions)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let interval = opts.interval.max(Duration::from_millis(1));
    let mut waited = Duration::ZERO;
    let mut last: Option<Payload>;
    loop {
        let attempt = match catch_unwind(AssertUnwindSafe(&mut pred)) {
            Ok(fut) => AssertUnwindSafe(fut).catch_unwind().await,
            Err(payload) => Err(payload),
        };
        match attempt {
            Ok(true) => return,
            Ok(false) => last = None,
            Err(payload) => last = Some(payload),
        }
        if waited >= opts.timeout {
            break;
        }
        let step = interval.min(opts.timeout.saturating_sub(waited));
        match &opts.clock {
            Some(clock) => clock.advance_and_settle(step).await,
            None => real_sleep(step).await,
        }
        waited += step;
    }
    if let Some(payload) = last {
        if is_text(&payload) {
            resume_unwind(payload);
        }
        panic!("eventually: the predicate kept failing: a non-text panic payload");
    }
    let fake = if opts.clock.is_some() {
        " of fake time"
    } else {
        ""
    };
    let suffix = opts
        .message
        .as_ref()
        .map(|m| format!(": {m}"))
        .unwrap_or_default();
    panic!(
        "eventually: condition not met within {} ms{fake}{suffix}",
        opts.timeout.as_millis()
    );
}

/// The choices of one explored interleaving: each time several tasks can run, the next choice
/// (modulo their number) picks one. Choices are reused cyclically; with none, the first ready
/// task always runs.
#[derive(Clone)]
pub struct Scheduler {
    choices: Vec<u32>,
    next: Cell<usize>,
    trace: RefCell<Vec<String>>,
}

impl fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scheduler")
            .field("choices", &self.choices)
            .field("trace", &self.trace.borrow())
            .finish_non_exhaustive()
    }
}

impl Scheduler {
    /// A scheduler following `choices`.
    pub fn new(choices: Vec<u32>) -> Self {
        Self {
            choices,
            next: Cell::new(0),
            trace: RefCell::new(Vec::new()),
        }
    }

    /// A scheduling point: the task yields and the scheduler picks what runs next (TS
    /// `s.schedule(Promise.resolve(), label)`).
    pub fn schedule(&self, label: &str) -> impl Future<Output = ()> + '_ {
        self.trace.borrow_mut().push(label.to_owned());
        YieldOnce(false)
    }

    /// Labels of the scheduling points reached so far, in order (for failure messages).
    pub fn trace(&self) -> Vec<String> {
        self.trace.borrow().clone()
    }

    fn pick(&self, n: usize) -> usize {
        let i = self.next.get();
        self.next.set(i + 1);
        if self.choices.is_empty() || n == 0 {
            return 0;
        }
        let choice = self.choices[i % self.choices.len()];
        usize::try_from(choice).unwrap_or(0) % n
    }
}

/// Schedulers for properties: up to 64 choices, shrinking towards the first-ready order.
pub fn arb_scheduler() -> impl Strategy<Value = Scheduler> {
    proptest::collection::vec(any::<u32>(), 0..64).prop_map(Scheduler::new)
}

struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A task of [`interleave`].
pub type InterleavedTask<'a, E> = Pin<Box<dyn Future<Output = Result<(), E>> + 'a>>;

/// Runs `tasks` to completion on a single thread, letting `scheduler` pick the order of their
/// starts and of every resumption (each [`Scheduler::schedule`] point, and any wake-up).
///
/// Panics when no task can make progress (they wait for something nothing will deliver).
///
/// # Errors
///
/// The first task failure in task order, once all tasks have settled.
pub fn interleave<E>(scheduler: &Scheduler, tasks: Vec<InterleavedTask<'_, E>>) -> Result<(), E> {
    struct Slot<'a, E> {
        future: Option<InterleavedTask<'a, E>>,
        flag: Arc<Flag>,
        result: Option<Result<(), E>>,
    }
    let mut slots: Vec<Slot<'_, E>> = tasks
        .into_iter()
        .map(|future| Slot {
            future: Some(future),
            flag: Arc::new(Flag(AtomicBool::new(true))),
            result: None,
        })
        .collect();
    loop {
        let ready: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.future.is_some() && s.flag.0.load(Ordering::SeqCst))
            .map(|(i, _)| i)
            .collect();
        if ready.is_empty() {
            assert!(
                slots.iter().all(|s| s.future.is_none()),
                "interleave: no task can make progress (trace: {:?})",
                scheduler.trace()
            );
            break;
        }
        let slot = &mut slots[ready[scheduler.pick(ready.len())]];
        slot.flag.0.store(false, Ordering::SeqCst);
        let waker = Waker::from(Arc::clone(&slot.flag));
        let mut cx = Context::from_waker(&waker);
        if let Some(future) = slot.future.as_mut()
            && let Poll::Ready(result) = future.as_mut().poll(&mut cx)
        {
            slot.result = Some(result);
            slot.future = None;
        }
    }
    for slot in slots {
        if let Some(Err(e)) = slot.result {
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Port of `async/async.test.ts`.

    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use futures_lite::future::block_on;
    use proptest::test_runner::{Config, TestRunner};

    use super::*;

    fn failure_text(f: impl Future<Output = ()>) -> String {
        let payload = block_on(AssertUnwindSafe(f).catch_unwind()).unwrap_err();
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    }

    // --- eventually ----------------------------------------------------------------------------

    #[test]
    fn resolves_immediately_when_the_predicate_already_holds() {
        let mut calls = 0;
        block_on(eventually(
            || {
                calls += 1;
                true
            },
            EventuallyOptions::default(),
        ));
        assert_eq!(calls, 1);
    }

    #[test]
    fn with_a_fake_clock_advances_fake_time_until_timers_make_the_predicate_true() {
        let clock = FakeClock::new();
        let ready = Arc::new(AtomicBool::new(false));
        let r = Arc::clone(&ready);
        let _timer = gitaverse_kernel::TimerSource::set_timeout(
            &clock,
            Duration::from_millis(1234),
            Box::new(move || r.store(true, Ordering::SeqCst)),
        );
        block_on(eventually(
            || ready.load(Ordering::SeqCst),
            EventuallyOptions::with_clock(&clock),
        ));
        assert!(ready.load(Ordering::SeqCst));
        assert!(clock.elapsed() >= Duration::from_millis(1234));
        assert!(clock.elapsed() < Duration::from_millis(1234 + 10 + 1));
    }

    #[test]
    fn with_a_fake_clock_times_out_in_fake_time_with_a_clear_message() {
        let clock = FakeClock::new();
        let text = failure_text(eventually(
            || false,
            EventuallyOptions {
                timeout: Duration::from_millis(100),
                interval: Duration::from_millis(30),
                message: Some("cache warm".to_owned()),
                ..EventuallyOptions::with_clock(&clock)
            },
        ));
        assert!(
            text.contains("condition not met within 100 ms of fake time: cache warm"),
            "{text}"
        );
        assert_eq!(clock.elapsed(), Duration::from_millis(100));
    }

    #[test]
    fn supports_async_predicates() {
        let clock = FakeClock::new();
        let n = Cell::new(0);
        block_on(eventually_async(
            || async {
                futures_lite::future::yield_now().await;
                n.set(n.get() + 1);
                n.get() >= 3
            },
            EventuallyOptions::with_clock(&clock),
        ));
        assert_eq!(n.get(), 3);
    }

    #[test]
    fn treats_a_throwing_predicate_as_not_yet_and_rethrows_its_last_error_on_timeout() {
        let clock = FakeClock::new();
        let mut n = 0;
        block_on(eventually(
            || {
                n += 1;
                assert!(n > 2, "not yet");
                true
            },
            EventuallyOptions::with_clock(&clock),
        ));
        let text = failure_text(eventually(
            || panic!("still wrong"),
            EventuallyOptions {
                timeout: Duration::from_millis(20),
                ..EventuallyOptions::with_clock(&clock)
            },
        ));
        assert_eq!(text, "still wrong");
    }

    #[test]
    fn wraps_a_thrown_non_error_value() {
        let clock = FakeClock::new();
        let text = failure_text(eventually(
            || std::panic::panic_any(42_u8),
            EventuallyOptions {
                timeout: Duration::from_millis(5),
                ..EventuallyOptions::with_clock(&clock)
            },
        ));
        assert!(text.contains("kept failing"), "{text}");
    }

    #[test]
    fn a_predicate_that_recovers_after_throwing_clears_the_remembered_error() {
        let clock = FakeClock::new();
        let mut n = 0;
        let text = failure_text(eventually(
            move || {
                n += 1;
                assert!(n != 1, "first only");
                false
            },
            EventuallyOptions {
                timeout: Duration::from_millis(30),
                ..EventuallyOptions::with_clock(&clock)
            },
        ));
        assert!(text.contains("condition not met"), "{text}");
    }

    #[test]
    fn polls_in_real_time_without_a_clock() {
        let flag = Arc::new(AtomicBool::new(false));
        let f = Arc::clone(&flag);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            f.store(true, Ordering::SeqCst);
        });
        block_on(eventually(
            || flag.load(Ordering::SeqCst),
            EventuallyOptions {
                timeout: Duration::from_millis(2000),
                interval: Duration::from_millis(5),
                ..EventuallyOptions::default()
            },
        ));
        let text = failure_text(eventually(
            || false,
            EventuallyOptions {
                timeout: Duration::from_millis(20),
                ..EventuallyOptions::default()
            },
        ));
        assert!(text.contains("within 20 ms"), "{text}");
        assert!(!text.contains("of fake"), "{text}");
    }

    // --- interleave ----------------------------------------------------------------------------

    fn runner(cases: u32) -> TestRunner {
        TestRunner::new(Config {
            cases,
            failure_persistence: None,
            ..Config::default()
        })
    }

    #[test]
    fn runs_every_task_and_explores_orders_a_racy_counter_is_caught() {
        let outcomes = Mutex::new(BTreeSet::new());
        runner(50)
            .run(&arb_scheduler(), |s| {
                let counter = Cell::new(0);
                let racy = || {
                    Box::pin(async {
                        let seen = counter.get();
                        s.schedule("yield").await;
                        counter.set(seen + 1);
                        Ok::<(), ()>(())
                    }) as InterleavedTask<'_, ()>
                };
                interleave(&s, vec![racy(), racy()]).unwrap();
                outcomes.lock().unwrap().insert(counter.get());
                Ok(())
            })
            .unwrap();
        // Some interleavings lose an update, others do not.
        assert_eq!(*outcomes.lock().unwrap(), BTreeSet::from([1, 2]));
    }

    #[test]
    fn a_correct_implementation_holds_under_every_explored_interleaving() {
        runner(30)
            .run(&arb_scheduler(), |s| {
                let counter = Cell::new(0);
                let atomic = || {
                    Box::pin(async {
                        s.schedule("yield").await;
                        counter.set(counter.get() + 1);
                        Ok::<(), ()>(())
                    }) as InterleavedTask<'_, ()>
                };
                interleave(&s, vec![atomic(), atomic(), atomic()]).unwrap();
                prop_assert_eq!(counter.get(), 3);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn rejects_with_the_first_failing_task_after_all_settled() {
        runner(10)
            .run(&arb_scheduler(), |s| {
                let done = RefCell::new(Vec::new());
                let tasks: Vec<InterleavedTask<'_, String>> = vec![
                    Box::pin(async { Err("task 0 failed".to_owned()) }),
                    Box::pin(async {
                        s.schedule("task 1").await;
                        done.borrow_mut().push("task 1");
                        Ok(())
                    }),
                    Box::pin(async { Err("task 2 failed".to_owned()) }),
                ];
                prop_assert_eq!(interleave(&s, tasks), Err("task 0 failed".to_owned()));
                prop_assert_eq!(done.borrow().clone(), vec!["task 1"]);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn accepts_an_empty_task_list() {
        runner(3)
            .run(&arb_scheduler(), |s| {
                prop_assert_eq!(interleave::<()>(&s, Vec::new()), Ok(()));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn stuck_tasks_are_reported() {
        // Rust-only: a task waiting for something nothing delivers fails clearly.
        let s = Scheduler::new(vec![]);
        let (_tx, rx) = async_channel::bounded::<()>(1);
        let stuck: InterleavedTask<'_, ()> = Box::pin(async move {
            let _ = rx.recv().await;
            Ok(())
        });
        let payload = catch_unwind(AssertUnwindSafe(|| interleave(&s, vec![stuck]))).unwrap_err();
        let text = payload
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(text.contains("no task can make progress"), "{text}");
    }
}

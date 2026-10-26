//! Port of `clock/fake-clock.test.ts`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::CancellationToken;

use super::*;
use crate::internal::latch::Latch;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn log() -> Arc<Mutex<Vec<String>>> {
    Arc::default()
}

fn push(log: &Arc<Mutex<Vec<String>>>, s: &str) -> Box<dyn FnOnce() + Send> {
    let log = Arc::clone(log);
    let s = s.to_owned();
    Box::new(move || log.lock().unwrap().push(s))
}

fn monotonic_ms(c: &FakeClock) -> u64 {
    u64::try_from(c.monotonic().as_millis()).unwrap()
}

#[test]
fn starts_at_the_fixture_epoch_and_monotonic_0_by_default() {
    let c = FakeClock::new();
    assert_eq!(c.now(), FAKE_CLOCK_EPOCH);
    assert_eq!(c.now().as_millis(), 1_704_067_200_000);
    assert_eq!(c.monotonic(), Duration::ZERO);
    assert_eq!(c.elapsed(), Duration::ZERO);
    assert_eq!(c.pending_timers(), 0);
    assert_eq!(c.next_timer_at(), None);
}

#[test]
fn honours_explicit_start_times_and_moves_both_clocks_together() {
    let c = FakeClock::starting_at(ms(1000), ms(50));
    c.advance(ms(25));
    assert_eq!(c.now(), ms(1025));
    assert_eq!(c.monotonic(), ms(75));
    assert_eq!(c.elapsed(), ms(25));
}

#[test]
fn fires_timers_in_due_order_ties_in_creation_order() {
    let c = FakeClock::new();
    let order = log();
    let _b = c.set_timeout(ms(20), push(&order, "b@20"));
    let _a = c.set_timeout(ms(10), push(&order, "a@10"));
    let _c = c.set_timeout(ms(20), push(&order, "c@20"));
    let _z = c.set_timeout(ms(0), push(&order, "zero"));
    assert_eq!(c.pending_timers(), 4);
    c.advance(ms(20));
    assert_eq!(*order.lock().unwrap(), ["zero", "a@10", "b@20", "c@20"]);
    assert_eq!(c.pending_timers(), 0);
    assert_eq!(c.fired_timers(), 4);
}

#[test]
fn does_not_fire_a_timer_before_its_due_time() {
    let c = FakeClock::new();
    let fired = log();
    let _t = c.set_timeout(ms(100), push(&fired, "x"));
    c.advance(ms(99));
    assert!(fired.lock().unwrap().is_empty());
    assert_eq!(c.next_timer_at(), Some(ms(100)));
    c.advance(ms(1));
    assert_eq!(fired.lock().unwrap().len(), 1);
}

#[test]
fn reports_the_clock_at_the_due_time_inside_a_callback() {
    let c = FakeClock::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = |c: &FakeClock| {
        let seen = Arc::clone(&seen);
        let clock = c.clone();
        Box::new(move || seen.lock().unwrap().push(monotonic_ms(&clock)))
            as Box<dyn FnOnce() + Send>
    };
    let _a = c.set_timeout(ms(30), record(&c));
    let _b = c.set_timeout(ms(70), record(&c));
    c.advance(ms(100));
    assert_eq!(*seen.lock().unwrap(), [30, 70]);
    assert_eq!(c.monotonic(), ms(100));
}

#[test]
fn fires_timers_created_by_callbacks_within_the_advanced_window() {
    let c = FakeClock::new();
    let order = Arc::new(Mutex::new(Vec::new()));
    let keep: Arc<Mutex<Vec<Release>>> = Arc::default();
    let (o, k, clock) = (Arc::clone(&order), Arc::clone(&keep), c.clone());
    let _t = c.set_timeout(
        ms(10),
        Box::new(move || {
            o.lock().unwrap().push(monotonic_ms(&clock));
            let (o2, clock2) = (Arc::clone(&o), clock.clone());
            let inner = clock.set_timeout(
                ms(5),
                Box::new(move || o2.lock().unwrap().push(monotonic_ms(&clock2))),
            );
            k.lock().unwrap().push(inner);
        }),
    );
    c.advance(ms(15));
    assert_eq!(*order.lock().unwrap(), [10, 15]);
}

#[test]
fn lets_async_continuations_resumed_by_a_timer_finish_before_the_next_timer() {
    let c = FakeClock::new();
    let entries = log();
    let wait = |c: &FakeClock, d: u64| {
        let latch: Arc<Latch<()>> = Latch::new();
        let set = Arc::clone(&latch);
        let timer = c.set_timeout(
            ms(d),
            Box::new(move || {
                set.set(());
            }),
        );
        let waiting = latch.wait();
        async move {
            let _timer = timer;
            waiting.await;
        }
    };
    let task = {
        let entries = Arc::clone(&entries);
        let first = wait(&c, 10);
        async move {
            first.await;
            entries.lock().unwrap().push("after first wait".to_owned());
            futures_lite::future::yield_now().await;
            entries.lock().unwrap().push("after microtask".to_owned());
        }
    };
    let _t11 = c.set_timeout(ms(11), push(&entries, "timer@11"));
    smol::block_on(futures_lite::future::zip(
        task,
        c.advance_and_settle(ms(20)),
    ));
    assert_eq!(
        *entries.lock().unwrap(),
        ["after first wait", "after microtask", "timer@11"]
    );
}

#[test]
fn release_cancels_a_pending_timer_and_is_idempotent() {
    let c = FakeClock::new();
    let fired = log();
    let r = c.set_timeout(ms(10), push(&fired, "x"));
    r.release();
    // A released handle is consumed; releasing twice is impossible by construction, and a
    // dropped handle (the second release of TS) is a no-op.
    assert_eq!(c.pending_timers(), 0);
    c.advance(ms(100));
    assert!(fired.lock().unwrap().is_empty());
}

#[test]
fn treats_zero_delays_as_due_now_and_saturates_huge_ones() {
    // TS: negative, NaN and infinite delays count as 0. `Duration` has no negative or NaN
    // value; a zero delay fires on `advance(0)` and `Duration::MAX` saturates instead of
    // overflowing.
    let c = FakeClock::new();
    let fired = log();
    let _a = c.set_timeout(Duration::ZERO, push(&fired, "zero"));
    let _b = c.set_timeout(Duration::MAX, push(&fired, "max"));
    c.advance(Duration::ZERO);
    assert_eq!(*fired.lock().unwrap(), ["zero"]);
    c.advance(Duration::ZERO);
    assert_eq!(c.elapsed(), Duration::ZERO);
}

#[test]
fn repeats_intervals_until_released() {
    let c = FakeClock::new();
    let at = Arc::new(Mutex::new(Vec::new()));
    let (a, clock) = (Arc::clone(&at), c.clone());
    let r = c.set_interval(
        ms(10),
        Box::new(move || a.lock().unwrap().push(monotonic_ms(&clock))),
    );
    c.advance(ms(35));
    assert_eq!(*at.lock().unwrap(), [10, 20, 30]);
    r.release();
    c.advance(ms(100));
    assert_eq!(*at.lock().unwrap(), [10, 20, 30]);
}

#[test]
fn gives_an_interval_with_a_non_positive_period_a_1_ms_period() {
    let c = FakeClock::new();
    let n = Arc::new(Mutex::new(0));
    let m = Arc::clone(&n);
    let _r = c.set_interval(Duration::ZERO, Box::new(move || *m.lock().unwrap() += 1));
    c.advance(ms(5));
    assert_eq!(*n.lock().unwrap(), 5);
}

#[test]
fn can_release_an_interval_from_its_own_callback() {
    let c = FakeClock::new();
    let count = Arc::new(Mutex::new(0));
    let handle: Arc<Mutex<Option<Release>>> = Arc::default();
    let (m, h) = (Arc::clone(&count), Arc::clone(&handle));
    let r = c.set_interval(
        ms(10),
        Box::new(move || {
            let mut count = m.lock().unwrap();
            *count += 1;
            if *count == 2 {
                let taken = h.lock().unwrap().take();
                drop(taken);
            }
        }),
    );
    *handle.lock().unwrap() = Some(r);
    c.advance(ms(100));
    assert_eq!(*count.lock().unwrap(), 2);
    assert_eq!(c.pending_timers(), 0);
}

#[test]
fn run_next_jumps_to_the_next_timer() {
    let c = FakeClock::new();
    let fired = log();
    let _a = c.set_timeout(ms(500), push(&fired, "1"));
    let _b = c.set_timeout(ms(900), push(&fired, "2"));
    assert!(c.run_next());
    assert_eq!(*fired.lock().unwrap(), ["1"]);
    assert_eq!(c.monotonic(), ms(500));
    assert!(c.run_next());
    assert_eq!(c.monotonic(), ms(900));
    assert!(!c.run_next());
}

/// One link of a self-rescheduling timer chain.
fn step(clock: &FakeClock, depth: &Arc<Mutex<i32>>, keep: &Arc<Mutex<Vec<Release>>>) {
    let next = {
        let mut d = depth.lock().unwrap();
        *d += 1;
        *d < 5
    };
    if next {
        let (c2, d2, k2) = (clock.clone(), Arc::clone(depth), Arc::clone(keep));
        let r = clock.set_timeout(ms(100), Box::new(move || step(&c2, &d2, &k2)));
        keep.lock().unwrap().push(r);
    }
}

#[test]
fn run_all_drains_chains_of_timers_and_advances_time_to_the_last_one() {
    let c = FakeClock::new();
    let depth = Arc::new(Mutex::new(0));
    let keep: Arc<Mutex<Vec<Release>>> = Arc::default();
    let (c2, d2, k2) = (c.clone(), Arc::clone(&depth), Arc::clone(&keep));
    let _first = c.set_timeout(ms(100), Box::new(move || step(&c2, &d2, &k2)));
    c.run_all();
    assert_eq!(*depth.lock().unwrap(), 5);
    assert_eq!(c.monotonic(), ms(500));
    assert_eq!(c.pending_timers(), 0);
}

#[test]
fn run_all_rejects_for_an_interval_that_never_settles() {
    let c = FakeClock::new();
    let _r = c.set_interval(ms(1), Box::new(|| {}));
    let failure = catch_unwind(AssertUnwindSafe(|| c.run_all_limited(50))).unwrap_err();
    let text = failure
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(text.contains("more than 50 timers"), "{text}");
}

#[test]
fn advance_rejects_with_the_error_a_callback_throws_and_keeps_the_other_timers() {
    let c = FakeClock::new();
    let _boom = c.set_timeout(ms(1), Box::new(|| panic!("boom")));
    let later = log();
    let _later = c.set_timeout(ms(2), push(&later, "later"));
    let failure = catch_unwind(AssertUnwindSafe(|| c.advance(ms(10)))).unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"boom"));
    assert!(later.lock().unwrap().is_empty());
    assert_eq!(c.pending_timers(), 1);
    c.advance(ms(10));
    assert_eq!(later.lock().unwrap().len(), 1);
}

#[test]
fn reset_cancels_everything() {
    let c = FakeClock::new();
    let n = Arc::new(Mutex::new(0));
    let (a, b) = (Arc::clone(&n), Arc::clone(&n));
    let _t = c.set_timeout(ms(1), Box::new(move || *a.lock().unwrap() += 1));
    let _i = c.set_interval(ms(1), Box::new(move || *b.lock().unwrap() += 1));
    c.reset();
    c.advance(ms(10));
    assert_eq!(*n.lock().unwrap(), 0);
}

#[test]
fn drives_kernel_timeout_signal() {
    let c = FakeClock::new();
    let t = CancellationToken::with_timeout(&c, ms(1000));
    assert!(!t.token().is_cancelled());
    c.advance(ms(999));
    assert!(!t.token().is_cancelled());
    c.advance(ms(1));
    assert!(t.token().is_cancelled());
}

#[test]
fn handles_many_timers_in_order() {
    let c = FakeClock::new();
    let out = Arc::new(Mutex::new(Vec::new()));
    let mut keep = Vec::new();
    for i in (0..1000u64).rev() {
        let o = Arc::clone(&out);
        keep.push(c.set_timeout(ms(i), Box::new(move || o.lock().unwrap().push(i))));
    }
    c.advance(ms(1000));
    assert_eq!(*out.lock().unwrap(), (0..1000).collect::<Vec<_>>());
}

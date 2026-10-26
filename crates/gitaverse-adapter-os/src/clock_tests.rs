//! Port of `clock/system-clock.test.ts`. TypeScript drove Node's timers with vitest's fake
//! timers; the Rust clock owns a real timer thread, so these cases wait for real (short)
//! timers and assert order and counts, never latency.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn now_never_decreases_even_when_the_wall_clock_steps_back() {
    let readings = Mutex::new(vec![1500u64, 500, 1000]);
    let clock = SystemClock::with_wall_clock(Box::new(move || {
        Duration::from_millis(lock(&readings).pop().unwrap_or(0))
    }));
    assert_eq!(clock.now(), Duration::from_millis(1000));
    assert_eq!(clock.now(), Duration::from_millis(1000));
    assert_eq!(clock.now(), Duration::from_millis(1500));
}

#[test]
fn now_tracks_the_wall_clock() {
    let before = system_wall();
    let t = SystemClock::new().now();
    assert!(t >= before);
    assert!(t <= system_wall());
}

#[test]
fn monotonic_is_non_decreasing() {
    let clock = SystemClock::new();
    let mut last = clock.monotonic();
    for _ in 0..1000 {
        let t = clock.monotonic();
        assert!(t >= last);
        last = t;
    }
}

#[test]
fn set_timeout_fires_once_release_cancels_zero_delays_fire() {
    let clock = SystemClock::new();
    let (tx, rx) = mpsc::channel();
    let fired = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&fired);
    let tx_zero = tx.clone();
    clock
        .set_timeout(
            Duration::ZERO,
            Box::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = tx_zero.send("zero");
            }),
        )
        .detach();
    let tx_cancelled = tx.clone();
    let cancelled = clock.set_timeout(
        Duration::from_millis(10),
        Box::new(move || {
            let _ = tx_cancelled.send("cancelled");
        }),
    );
    drop(cancelled);
    let _late = clock.set_timeout(
        Duration::from_millis(30),
        Box::new(move || {
            let _ = tx.send("late");
        }),
    );
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), "zero");
    // The released timer was due before the late one: had it fired, it would come first.
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), "late");
    assert_eq!(fired.load(Ordering::SeqCst), 1);
}

#[test]
fn set_interval_repeats_until_released() {
    let clock = SystemClock::new();
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let interval = clock.set_interval(
        Duration::from_millis(2),
        Box::new(move || {
            let _ = lock(&tx).send(());
        }),
    );
    for _ in 0..3 {
        rx.recv_timeout(WAIT).unwrap();
    }
    drop(interval);
    // Drain a tick that was running while the interval was released, then expect silence
    // until a later timer fires.
    while rx.try_recv().is_ok() {}
    let (done_tx, done_rx) = mpsc::channel();
    let _sentinel = clock.set_timeout(
        Duration::from_millis(30),
        Box::new(move || {
            let _ = done_tx.send(());
        }),
    );
    done_rx.recv_timeout(WAIT).unwrap();
    // At most the tick that was already running when the interval was released.
    assert!(rx.try_iter().count() <= 1);
    // A zero period counts as 1 ms.
    let zero_ticks = Arc::new(AtomicUsize::new(0));
    let ticks = Arc::clone(&zero_ticks);
    let (ztx, zrx) = mpsc::channel();
    let ztx = Mutex::new(ztx);
    let zero = clock.set_interval(
        Duration::ZERO,
        Box::new(move || {
            if ticks.fetch_add(1, Ordering::SeqCst) == 2 {
                let _ = lock(&ztx).send(());
            }
        }),
    );
    zrx.recv_timeout(WAIT).unwrap();
    drop(zero);
    assert!(zero_ticks.load(Ordering::SeqCst) >= 3);
}

#[test]
fn a_dropped_clock_stops_its_thread_and_drops_pending_callbacks() {
    let clock = SystemClock::new();
    let flag = Arc::new(());
    let held = Arc::clone(&flag);
    clock
        .set_timeout(Duration::from_secs(3600), Box::new(move || drop(held)))
        .detach();
    assert_eq!(Arc::strong_count(&flag), 2);
    assert!(format!("{clock:?}").contains("SystemClock"));
    drop(clock);
    assert_eq!(Arc::strong_count(&flag), 1);
}

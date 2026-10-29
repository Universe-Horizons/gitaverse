//! Rust-only checks of the small trait impls of the public types (`Debug` without contents,
//! `Default`, `Clone`, waker fan-out), which the ported TS suites never print or call.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Wake, Waker};
use std::time::Duration;

use crate::test_util::ManualClock;
use crate::wake::WakerSet;
use crate::{EventBus, Lru, Release, SingleValueCache, YieldEvery};

#[test]
fn debug_output_names_the_type_and_its_settings_only() {
    let armed = Release::new(|| {});
    assert_eq!(format!("{armed:?}"), "Release { armed: true }");
    assert_eq!(format!("{:?}", Release::noop()), "Release { armed: false }");
    let lru: Lru<u8, String> = Lru::new(2).unwrap();
    assert_eq!(format!("{lru:?}"), "Lru { max: 2, .. }");
    let bus: EventBus<u8> = EventBus::default();
    let _listener = bus.on(|_| {});
    // A clone is another handle to the same bus.
    assert_eq!(format!("{:?}", bus.clone()), "EventBus { listeners: 1 }");
    let clock = ManualClock::new();
    let slicer = YieldEvery::new(Duration::from_millis(8), &clock);
    assert!(format!("{slicer:?}").starts_with("YieldEvery { budget: 8ms"));
    let cache: SingleValueCache<u8> = SingleValueCache::default();
    assert!(cache.get().is_none());
}

#[test]
fn is_empty_follows_the_contents() {
    let mut lru: Lru<u8, u8> = Lru::new(1).unwrap();
    assert!(lru.is_empty());
    lru.set(1, 1);
    assert!(!lru.is_empty());
    let bus: EventBus<u8> = EventBus::default();
    assert!(bus.is_empty());
    let listener = bus.on(|_| {});
    assert!(!bus.is_empty());
    drop(listener);
    assert!(bus.is_empty());
}

struct CountingWaker(AtomicUsize);

impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn a_waker_set_wakes_every_member_by_value_and_by_reference() {
    let set = Arc::new(WakerSet::default());
    let counter = Arc::new(CountingWaker(AtomicUsize::new(0)));
    let member = Waker::from(Arc::clone(&counter));
    set.register(1, &member);
    set.waker().wake_by_ref();
    set.register(1, &member);
    set.waker().wake();
    assert_eq!(counter.0.load(Ordering::SeqCst), 2);
}

#[test]
fn a_waker_set_keeps_one_current_waker_per_member() {
    let set = WakerSet::default();
    let counters: Vec<Arc<CountingWaker>> = (0..3)
        .map(|_| Arc::new(CountingWaker(AtomicUsize::new(0))))
        .collect();
    let wakers: Vec<Waker> = counters
        .iter()
        .map(|c| Waker::from(Arc::clone(c)))
        .collect();
    set.register(1, &wakers[0]);
    set.register(2, &wakers[1]);
    // Member 1 is polled again from another task: only its newest waker is woken.
    set.register(1, &wakers[2]);
    set.wake_all();
    let woken = |counters: &[Arc<CountingWaker>]| -> Vec<usize> {
        counters
            .iter()
            .map(|c| c.0.load(Ordering::SeqCst))
            .collect()
    };
    assert_eq!(woken(&counters), [0, 1, 1]);
    set.register(1, &wakers[0]);
    set.register(2, &wakers[1]);
    set.remove(1);
    set.wake_all();
    assert_eq!(woken(&counters), [0, 2, 1]);
}

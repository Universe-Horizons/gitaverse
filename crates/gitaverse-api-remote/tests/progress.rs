//! Port of `src/progress.test.ts`: `ProgressThrottle`: leading edge, trailing edge, phases,
//! completion, messages, cap, close.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test assertions and a deliberately panicking sink"
)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api_remote::{MAX_PROGRESS_MESSAGES, ProgressThrottle, ProgressThrottleDeps};
use gitaverse_ports::{
    ProgressEvent, ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate,
};
use gitaverse_testing::FakeClock;
use proptest::prelude::*;

fn meter_with(current: u64, phase: ProgressPhase, done: bool) -> ProgressEvent {
    ProgressEvent::Progress(ProgressUpdate {
        source: ProgressSource::Remote,
        phase,
        title: "T".into(),
        current,
        total: Some(100),
        percent: u8::try_from(current).ok(),
        bytes: None,
        bytes_per_second: None,
        done,
    })
}

fn meter(current: u64) -> ProgressEvent {
    meter_with(current, ProgressPhase::Receiving, false)
}

fn message(text: &str) -> ProgressEvent {
    ProgressEvent::Message(ProgressMessage {
        source: ProgressSource::Remote,
        text: text.into(),
    })
}

struct Setup {
    clock: FakeClock,
    out: Arc<Mutex<Vec<ProgressEvent>>>,
    t: ProgressThrottle,
}

impl Setup {
    fn currents(&self) -> Vec<u64> {
        currents(&self.out.lock().unwrap())
    }

    fn advance(&self, ms: u64) {
        self.clock.advance(Duration::from_millis(ms));
    }
}

fn currents(out: &[ProgressEvent]) -> Vec<u64> {
    out.iter()
        .filter_map(|e| match e {
            ProgressEvent::Progress(p) => Some(p.current),
            ProgressEvent::Message(_) => None,
        })
        .collect()
}

fn setup(interval_ms: u64) -> Setup {
    let clock = FakeClock::new();
    let out: Arc<Mutex<Vec<ProgressEvent>>> = Arc::default();
    let sink = Arc::clone(&out);
    let t = ProgressThrottle::new(ProgressThrottleDeps {
        clock: Arc::new(clock.clone()),
        interval: Duration::from_millis(interval_ms),
        emit: Arc::new(move |e| sink.lock().unwrap().push(e.clone())),
    });
    Setup { clock, out, t }
}

#[test]
fn sends_the_first_meter_at_once_and_holds_the_rest_of_the_interval() {
    let s = setup(100);
    s.t.push(&meter(1));
    s.t.push(&meter(2));
    s.t.push(&meter(3));
    assert_eq!(s.currents(), [1]);
}

#[test]
fn sends_the_latest_held_meter_when_the_interval_ends_trailing_edge() {
    let s = setup(100);
    s.t.push(&meter(1));
    s.t.push(&meter(2));
    s.t.push(&meter(3));
    s.advance(99);
    assert_eq!(s.currents(), [1]);
    s.advance(1);
    assert_eq!(s.currents(), [1, 3]);
    // No timer stays armed after the flush.
    s.advance(10_000);
    assert_eq!(s.currents(), [1, 3]);
    assert_eq!(s.clock.pending_timers(), 0);
}

#[test]
fn sends_a_meter_at_once_when_the_interval_has_already_passed() {
    let s = setup(100);
    s.t.push(&meter(1));
    s.advance(150);
    s.t.push(&meter(2));
    assert_eq!(s.currents(), [1, 2]);
}

#[test]
fn sends_phase_changes_and_completion_at_once_dropping_the_stale_held_meter() {
    let s = setup(100);
    s.t.push(&meter(1));
    s.t.push(&meter(2));
    s.t.push(&meter_with(10, ProgressPhase::Resolving, false));
    s.t.push(&meter_with(11, ProgressPhase::Resolving, false));
    s.t.push(&meter_with(100, ProgressPhase::Resolving, true));
    assert_eq!(s.currents(), [1, 10, 100]);
    let out = s.out.lock().unwrap();
    assert!(matches!(out.last(), Some(ProgressEvent::Progress(p)) if p.done));
}

#[test]
fn keeps_messages_in_order_flushing_the_held_meter_first_and_never_merges_them() {
    let s = setup(100);
    s.t.push(&meter(1));
    s.t.push(&meter(2));
    s.t.push(&message("a"));
    s.t.push(&message("b"));
    let seen: Vec<String> = s
        .out
        .lock()
        .unwrap()
        .iter()
        .map(|e| match e {
            ProgressEvent::Message(m) => m.text.clone(),
            ProgressEvent::Progress(p) => format!("m{}", p.current),
        })
        .collect();
    assert_eq!(seen, ["m1", "m2", "a", "b"]);
}

#[test]
fn caps_the_messages_of_one_operation() {
    let s = setup(100);
    for i in 0..MAX_PROGRESS_MESSAGES + 50 {
        s.t.push(&message(&i.to_string()));
    }
    assert_eq!(s.out.lock().unwrap().len(), MAX_PROGRESS_MESSAGES);
}

#[test]
fn flush_sends_the_held_meter_close_flushes_and_drops_later_events_and_timers() {
    let s = setup(100);
    s.t.push(&meter(1));
    s.t.push(&meter(2));
    s.t.flush();
    assert_eq!(s.currents(), [1, 2]);
    s.t.push(&meter(3));
    s.t.push(&meter(4));
    s.t.close();
    assert_eq!(s.currents(), [1, 2, 4]);
    s.t.push(&meter(5));
    s.advance(1000);
    assert_eq!(s.currents(), [1, 2, 4]);
    assert_eq!(s.clock.pending_timers(), 0);
}

#[test]
fn interval_0_disables_throttling() {
    let s = setup(0);
    for i in 1..=5 {
        s.t.push(&meter(i));
    }
    assert_eq!(s.currents(), [1, 2, 3, 4, 5]);
}

#[test]
fn survives_a_throwing_sink() {
    let clock = FakeClock::new();
    let t = ProgressThrottle::new(ProgressThrottleDeps {
        clock: Arc::new(clock),
        interval: Duration::ZERO,
        emit: Arc::new(|_| panic!("boom")),
    });
    t.push(&meter(1));
    t.push(&message("x"));
    t.close();
}

#[derive(Debug, Clone)]
enum Step {
    Meter(u64),
    Tick(u64),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0_u64..=250).prop_map(Step::Meter),
        (0_u64..=250).prop_map(Step::Tick)
    ]
}

proptest! {
    #[test]
    fn property_the_last_meter_is_always_delivered_after_close_delivered_values_are_increasing_count_is_bounded(
        steps in prop::collection::vec(step(), 1..=80),
    ) {
        let s = setup(100);
        let mut n = 0;
        let mut last = 0;
        for st in &steps {
            let advance = match st {
                Step::Meter(a) => {
                    n += 1;
                    last = n;
                    s.t.push(&meter(n));
                    *a
                }
                Step::Tick(a) => *a,
            };
            s.advance(advance);
        }
        s.t.close();
        let cur = s.currents();
        prop_assert_eq!(cur.last().copied(), (last != 0).then_some(last));
        let mut sorted = cur.clone();
        sorted.sort_unstable();
        prop_assert_eq!(&cur, &sorted);
        prop_assert!(cur.len() as u64 <= n);
    }
}

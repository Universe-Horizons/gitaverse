//! Throttle and coalesce of outgoing events (architecture.md §9.4): `repo.changed` is merged per
//! repository within a window, `graph.progress` is spaced per handle; everything else passes
//! straight through. Time comes from the injected clock; windows are `TimerSource` timers held
//! as `Release` guards, not tasks. Port of `packages/api/src/internal/event-shaper.ts`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_kernel::{Release, TimerSource};

use crate::envelope::Payload;
use crate::method_group::EventScope;

/// The key of a payload (`repoId`, `handle`).
pub(crate) type KeyFn = Arc<dyn Fn(&Payload) -> String + Send + Sync>;
/// Merges an older and a newer payload of one key.
pub(crate) type MergeFn = Arc<dyn Fn(&Payload, &Payload) -> Payload + Send + Sync>;
/// Whether a payload goes out at once (a final `complete: true`).
pub(crate) type FlushFn = Arc<dyn Fn(&Payload) -> bool + Send + Sync>;
/// Delivers a shaped event.
pub(crate) type Deliver = Arc<dyn Fn(&str, Payload, EventScope) + Send + Sync>;

/// How events of one name are shaped (TS `EventPolicy`).
#[derive(Clone)]
pub(crate) enum EventPolicy {
    /// Events with the same key arriving within `window` are merged into one, sent at its end.
    Coalesce {
        window: Duration,
        key: KeyFn,
        merge: MergeFn,
    },
    /// At most one event per key every `window`: the first goes out at once, later ones within
    /// the window are replaced by the newest, which goes out when the window ends. `flush_now`
    /// events go out at once and drop the pending one.
    Throttle {
        window: Duration,
        key: KeyFn,
        flush_now: FlushFn,
    },
}

impl EventPolicy {
    fn window(&self) -> Duration {
        match self {
            Self::Coalesce { window, .. } | Self::Throttle { window, .. } => *window,
        }
    }
}

struct Coalescing {
    generation: u64,
    payload: Payload,
    scope: EventScope,
    timer: Option<Release>,
}

struct Throttling {
    generation: u64,
    pending: Option<(Payload, EventScope)>,
    timer: Option<Release>,
}

#[derive(Default)]
struct ShaperState {
    disposed: bool,
    next_generation: u64,
    coalescing: HashMap<String, Coalescing>,
    throttling: HashMap<String, Throttling>,
}

struct ShaperInner {
    clock: Arc<dyn TimerSource>,
    deliver: Deliver,
    policies: HashMap<String, EventPolicy>,
    state: Mutex<ShaperState>,
}

/// Applies [`EventPolicy`]s per event name (TS `EventShaper`).
pub(crate) struct EventShaper {
    inner: Arc<ShaperInner>,
}

impl fmt::Debug for EventShaper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventShaper")
            .field("pending", &self.pending())
            .finish_non_exhaustive()
    }
}

fn lock(state: &Mutex<ShaperState>) -> MutexGuard<'_, ShaperState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl EventShaper {
    pub(crate) fn new(
        clock: Arc<dyn TimerSource>,
        deliver: Deliver,
        policies: HashMap<String, EventPolicy>,
    ) -> Self {
        Self {
            inner: Arc::new(ShaperInner {
                clock,
                deliver,
                policies,
                state: Mutex::new(ShaperState::default()),
            }),
        }
    }

    /// Number of keys with a pending or recent event (diagnostics and tests).
    pub(crate) fn pending(&self) -> usize {
        let st = lock(&self.inner.state);
        st.coalescing.len() + st.throttling.len()
    }

    /// Shapes and (eventually) delivers one event.
    pub(crate) fn push(&self, event: &str, payload: Payload, scope: EventScope) {
        let inner = &self.inner;
        if lock(&inner.state).disposed {
            return;
        }
        let policy = match inner.policies.get(event) {
            Some(p) if !p.window().is_zero() => p.clone(),
            _ => {
                (inner.deliver)(event, payload, scope);
                return;
            }
        };
        match policy {
            EventPolicy::Coalesce {
                window, key, merge, ..
            } => {
                let key = format!("{event}\0{}", key(&payload));
                ShaperInner::coalesce(inner, event, key, window, &merge, payload, scope);
            }
            EventPolicy::Throttle {
                window,
                key,
                flush_now,
            } => {
                let key = format!("{event}\0{}", key(&payload));
                let now = flush_now(&payload);
                ShaperInner::throttle(inner, event, &key, window, now, payload, scope);
            }
        }
    }

    /// Drops pending events and timers. Idempotent.
    pub(crate) fn dispose(&self) {
        let (coalescing, throttling) = {
            let mut st = lock(&self.inner.state);
            st.disposed = true;
            (
                std::mem::take(&mut st.coalescing),
                std::mem::take(&mut st.throttling),
            )
        };
        drop(coalescing);
        drop(throttling);
    }
}

impl ShaperInner {
    fn coalesce(
        this: &Arc<Self>,
        event: &str,
        key: String,
        window: Duration,
        merge: &MergeFn,
        payload: Payload,
        scope: EventScope,
    ) {
        let generation = {
            let mut st = lock(&this.state);
            if let Some(current) = st.coalescing.get_mut(&key) {
                current.payload = merge(&current.payload, &payload);
                current.scope = scope;
                return;
            }
            st.next_generation += 1;
            let generation = st.next_generation;
            st.coalescing.insert(
                key.clone(),
                Coalescing {
                    generation,
                    payload,
                    scope,
                    timer: None,
                },
            );
            generation
        };
        let weak = Arc::downgrade(this);
        let event_name = event.to_owned();
        let timer_key = key.clone();
        let timer = this.clock.set_timeout(
            window,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.fire_coalesced(&event_name, &timer_key, generation);
                }
            }),
        );
        Self::store_timer(
            this,
            move |st| {
                st.coalescing
                    .get_mut(&key)
                    .filter(|s| s.generation == generation)
                    .map(|s| &mut s.timer)
            },
            timer,
        );
    }

    fn fire_coalesced(&self, event: &str, key: &str, generation: u64) {
        let state = {
            let mut st = lock(&self.state);
            match st.coalescing.get(key) {
                Some(s) if s.generation == generation => st.coalescing.remove(key),
                _ => None,
            }
        };
        if let Some(state) = state {
            let Coalescing {
                payload,
                scope,
                timer,
                ..
            } = state;
            if let Some(timer) = timer {
                timer.detach();
            }
            (self.deliver)(event, payload, scope);
        }
    }

    fn throttle(
        this: &Arc<Self>,
        event: &str,
        key: &str,
        window: Duration,
        flush_now: bool,
        payload: Payload,
        scope: EventScope,
    ) {
        let removed = {
            let mut st = lock(&this.state);
            if flush_now {
                st.throttling.remove(key)
            } else if let Some(state) = st.throttling.get_mut(key) {
                state.pending = Some((payload, scope));
                return;
            } else {
                None
            }
        };
        drop(removed);
        (this.deliver)(event, payload, scope);
        if !flush_now {
            Self::arm(this, event, key, window);
        }
    }

    /// Opens a throttle window for `key`; at its end the pending event (if any) goes out and a
    /// new window opens.
    fn arm(this: &Arc<Self>, event: &str, key: &str, window: Duration) {
        let generation = {
            let mut st = lock(&this.state);
            if st.disposed {
                return;
            }
            st.next_generation += 1;
            let generation = st.next_generation;
            st.throttling.insert(
                key.to_owned(),
                Throttling {
                    generation,
                    pending: None,
                    timer: None,
                },
            );
            generation
        };
        let weak = Arc::downgrade(this);
        let (event_name, timer_key) = (event.to_owned(), key.to_owned());
        let timer = this.clock.set_timeout(
            window,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    Self::window_ended(&inner, &event_name, &timer_key, generation, window);
                }
            }),
        );
        Self::store_timer(
            this,
            |st| {
                st.throttling
                    .get_mut(key)
                    .filter(|s| s.generation == generation)
                    .map(|s| &mut s.timer)
            },
            timer,
        );
    }

    fn window_ended(this: &Arc<Self>, event: &str, key: &str, generation: u64, window: Duration) {
        let pending = {
            let mut st = lock(&this.state);
            match st.throttling.get(key) {
                Some(s) if s.generation == generation => st.throttling.remove(key),
                _ => return,
            }
        };
        let Some(Throttling { pending, timer, .. }) = pending else {
            return;
        };
        if let Some(timer) = timer {
            timer.detach();
        }
        if let Some((payload, scope)) = pending {
            (this.deliver)(event, payload, scope);
            Self::arm(this, event, key, window);
        }
    }

    /// Stores `timer` in the state `slot` selects (the state may already be gone: the timer
    /// fired, or the shaper was disposed, before it could be stored).
    fn store_timer(
        this: &Arc<Self>,
        slot: impl FnOnce(&mut ShaperState) -> Option<&mut Option<Release>>,
        timer: Release,
    ) {
        let leftover = {
            let mut st = lock(&this.state);
            match slot(&mut st) {
                Some(place) => {
                    *place = Some(timer);
                    None
                }
                None => Some(timer),
            }
        };
        drop(leftover);
    }
}

#[cfg(test)]
mod tests {
    //! Port of `internal/event-shaper.test.ts`.

    use std::sync::Mutex;

    use gitaverse_testing::FakeClock;

    use super::*;

    #[derive(Debug, Clone, PartialEq, serde::Serialize)]
    struct P {
        k: String,
        n: i64,
        done: bool,
    }

    fn p(k: &str, n: i64) -> Payload {
        Payload::value(P {
            k: k.into(),
            n,
            done: false,
        })
    }

    fn done(k: &str, n: i64) -> Payload {
        Payload::value(P {
            k: k.into(),
            n,
            done: true,
        })
    }

    fn get(payload: &Payload) -> P {
        payload.clone().downcast::<P>().unwrap()
    }

    type Out = Arc<Mutex<Vec<(String, P, Option<String>)>>>;

    fn setup(policies: Vec<(&str, EventPolicy)>) -> (FakeClock, Out, EventShaper) {
        let clock = FakeClock::new();
        let out: Out = Arc::default();
        let sink = Arc::clone(&out);
        let shaper = EventShaper::new(
            Arc::new(clock.clone()),
            Arc::new(move |e, payload, scope| {
                sink.lock()
                    .unwrap()
                    .push((e.to_owned(), get(&payload), scope.repo_id));
            }),
            policies
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        );
        (clock, out, shaper)
    }

    fn key() -> KeyFn {
        Arc::new(|payload| get(payload).k)
    }

    fn sum(window: u64) -> EventPolicy {
        EventPolicy::Coalesce {
            window: Duration::from_millis(window),
            key: key(),
            merge: Arc::new(|a, b| {
                let (a, b) = (get(a), get(b));
                Payload::value(P {
                    k: b.k,
                    n: a.n + b.n,
                    done: false,
                })
            }),
        }
    }

    fn throttle(window: u64) -> EventPolicy {
        EventPolicy::Throttle {
            window: Duration::from_millis(window),
            key: key(),
            flush_now: Arc::new(|payload| get(payload).done),
        }
    }

    fn ns(out: &Out) -> Vec<i64> {
        out.lock().unwrap().iter().map(|(_, p, _)| p.n).collect()
    }

    #[test]
    fn passes_events_without_a_policy_straight_through() {
        let (_clock, out, shaper) = setup(vec![]);
        shaper.push("x", p("a", 1), EventScope::repo("r"));
        assert_eq!(
            out.lock().unwrap().clone(),
            [("x".to_owned(), get(&p("a", 1)), Some("r".to_owned()))]
        );
    }

    #[test]
    fn passes_events_straight_through_when_the_window_is_zero() {
        let (_clock, out, shaper) = setup(vec![("c", sum(0)), ("t", throttle(0))]);
        shaper.push("c", p("a", 1), EventScope::all());
        shaper.push("c", p("a", 1), EventScope::all());
        shaper.push("t", p("a", 0), EventScope::all());
        shaper.push("t", p("a", 0), EventScope::all());
        assert_eq!(out.lock().unwrap().len(), 4);
    }

    #[test]
    fn coalesces_per_key_and_keeps_the_latest_scope() {
        let (clock, out, shaper) = setup(vec![("c", sum(10))]);
        shaper.push("c", p("a", 1), EventScope::repo("old"));
        shaper.push("c", p("a", 2), EventScope::repo("new"));
        shaper.push("c", p("b", 5), EventScope::all());
        assert_eq!(shaper.pending(), 2);
        clock.advance_ms(10);
        // Delivered in the order the keys were first pushed (TS `[a, b]`).
        let got = out.lock().unwrap().clone();
        assert_eq!(
            got,
            [
                ("c".to_owned(), get(&p("a", 3)), Some("new".to_owned())),
                ("c".to_owned(), get(&p("b", 5)), None),
            ]
        );
        assert_eq!(shaper.pending(), 0);
    }

    #[test]
    fn throttles_with_leading_and_trailing_edges() {
        let (clock, out, shaper) = setup(vec![("t", throttle(10))]);
        shaper.push("t", p("a", 1), EventScope::all());
        shaper.push("t", p("a", 2), EventScope::all());
        shaper.push("t", p("a", 3), EventScope::all());
        assert_eq!(ns(&out), [1]);
        clock.advance_ms(10);
        assert_eq!(ns(&out), [1, 3]);
        clock.advance_ms(10);
        assert_eq!(shaper.pending(), 0);
        shaper.push("t", p("a", 4), EventScope::all());
        assert_eq!(out.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_flush_now_event_goes_out_at_once_and_cancels_the_pending_one() {
        let (clock, out, shaper) = setup(vec![("t", throttle(10))]);
        shaper.push("t", p("a", 1), EventScope::all());
        shaper.push("t", p("a", 2), EventScope::all());
        shaper.push("t", done("a", 3), EventScope::all());
        shaper.push("t", done("b", 9), EventScope::all());
        clock.advance_ms(100);
        assert_eq!(ns(&out), [1, 3, 9]);
        assert_eq!(clock.pending_timers(), 0);
    }

    #[test]
    fn dispose_drops_pending_events_and_timers() {
        let (clock, out, shaper) = setup(vec![("c", sum(10)), ("t", throttle(10))]);
        shaper.push("c", p("a", 1), EventScope::all());
        shaper.push("t", p("a", 0), EventScope::all());
        shaper.push("t", p("a", 0), EventScope::all());
        shaper.dispose();
        shaper.dispose();
        clock.advance_ms(100);
        shaper.push("x", p("a", 1), EventScope::all());
        assert_eq!(out.lock().unwrap().len(), 1);
        assert_eq!(clock.pending_timers(), 0);
    }
}

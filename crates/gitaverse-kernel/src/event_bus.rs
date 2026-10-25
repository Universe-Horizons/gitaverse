//! A typed, synchronous publish/subscribe bus (Observer pattern). Port of
//! `packages/kernel/src/event-bus.ts`.
//!
//! TypeScript keys listeners by event name; in Rust a bus carries one event type, usually an
//! enum whose variants are the TypeScript event names, and listeners match on the variant.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::release::Release;
use crate::wake::lock;

type ListenerFn<E> = Box<dyn Fn(&E) + Send + Sync>;

struct Listener<E> {
    id: u64,
    active: AtomicBool,
    once: bool,
    f: ListenerFn<E>,
}

struct BusInner<E> {
    listeners: Mutex<Vec<Arc<Listener<E>>>>,
    next_id: AtomicU64,
}

/// Synchronous typed event bus.
///
/// Listeners run in subscription order. A listener released during an `emit` is not called by
/// that `emit` if it has not run yet; a listener added during an `emit` first runs on the next
/// one. Listener panics are defects and propagate (the remaining listeners of that `emit` do
/// not run).
pub struct EventBus<E> {
    inner: Arc<BusInner<E>>,
}

impl<E: 'static> EventBus<E> {
    /// An empty bus.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(BusInner {
                listeners: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(0),
            }),
        }
    }

    /// Number of active listeners.
    pub fn len(&self) -> usize {
        lock(&self.inner.listeners).len()
    }

    /// Whether no listener is active.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Subscribes `f`. Dropping the returned handle unsubscribes.
    pub fn on(&self, f: impl Fn(&E) + Send + Sync + 'static) -> Release {
        self.subscribe(Box::new(f), false)
    }

    /// Subscribes `f` to the next event only. Dropping the handle before that unsubscribes.
    pub fn once(&self, f: impl Fn(&E) + Send + Sync + 'static) -> Release {
        self.subscribe(Box::new(f), true)
    }

    fn subscribe(&self, f: ListenerFn<E>, once: bool) -> Release {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let listener = Arc::new(Listener {
            id,
            active: AtomicBool::new(true),
            once,
            f,
        });
        lock(&self.inner.listeners).push(Arc::clone(&listener));
        let bus = Arc::downgrade(&self.inner);
        let weak_listener = Arc::downgrade(&listener);
        Release::new(move || {
            if let (Some(bus), Some(listener)) = (bus.upgrade(), weak_listener.upgrade())
                && listener.active.swap(false, Ordering::SeqCst)
            {
                remove(&bus, listener.id);
            }
        })
    }

    /// Delivers `event` synchronously to the current listeners.
    pub fn emit(&self, event: &E) {
        let snapshot = lock(&self.inner.listeners).clone();
        for listener in snapshot {
            if listener.once {
                if !listener.active.swap(false, Ordering::SeqCst) {
                    continue;
                }
                remove(&self.inner, listener.id);
            } else if !listener.active.load(Ordering::SeqCst) {
                continue;
            }
            (listener.f)(event);
        }
    }

    /// Removes every listener.
    pub fn clear(&self) {
        let listeners = std::mem::take(&mut *lock(&self.inner.listeners));
        for listener in &listeners {
            listener.active.store(false, Ordering::SeqCst);
        }
    }
}

fn remove<E>(bus: &BusInner<E>, id: u64) {
    lock(&bus.listeners).retain(|l| l.id != id);
}

impl<E: 'static> Default for EventBus<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E> Clone for EventBus<E> {
    /// Another handle to the same bus.
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<E> fmt::Debug for EventBus<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventBus")
            .field("listeners", &lock(&self.inner.listeners).len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone)]
    enum Event {
        RepoChanged { areas: Vec<&'static str> },
        OpFinished { id: u32 },
    }

    type Log = Arc<Mutex<Vec<String>>>;

    fn log() -> Log {
        Arc::default()
    }

    fn push(log: &Log, s: impl Into<String>) {
        log.lock().unwrap().push(s.into());
    }

    fn entries(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    #[test]
    fn delivers_events_to_listeners_in_subscription_order() {
        let bus = EventBus::new();
        let calls = log();
        let (c1, c2, c3) = (calls.clone(), calls.clone(), calls.clone());
        let _a = bus.on(move |e: &Event| {
            if let Event::RepoChanged { areas } = e {
                push(&c1, format!("a:{}", areas.join(",")));
            }
        });
        let _b = bus.on(move |e: &Event| {
            if let Event::RepoChanged { areas } = e {
                push(&c2, format!("b:{}", areas.join(",")));
            }
        });
        let _op = bus.on(move |e: &Event| {
            if let Event::OpFinished { id } = e {
                push(&c3, format!("op:{id}"));
            }
        });
        bus.emit(&Event::RepoChanged {
            areas: vec!["refs", "head"],
        });
        bus.emit(&Event::OpFinished { id: 7 });
        assert_eq!(entries(&calls), ["a:refs,head", "b:refs,head", "op:7"]);
    }

    #[test]
    fn emit_without_listeners_is_a_no_op() {
        let bus = EventBus::new();
        bus.emit(&Event::OpFinished { id: 1 });
        assert!(bus.is_empty());
    }

    #[test]
    fn release_unsubscribes_is_idempotent_and_updates_size() {
        let bus = EventBus::new();
        let calls = log();
        let c = calls.clone();
        let h = bus.on(move |_: &Event| push(&c, "fn"));
        let other = bus.on(|_: &Event| {});
        assert_eq!(bus.len(), 2);
        h.release();
        assert_eq!(bus.len(), 1);
        bus.emit(&Event::OpFinished { id: 1 });
        assert_eq!(entries(&calls).len(), 0);
        other.release();
        assert_eq!(bus.len(), 0);
    }

    #[test]
    fn a_listener_released_during_emit_not_yet_called_is_skipped() {
        let bus = EventBus::new();
        let calls = log();
        let second: Arc<Mutex<Option<Release>>> = Arc::default();
        let (c1, c2, c3, s) = (calls.clone(), calls.clone(), calls.clone(), second.clone());
        let _first = bus.on(move |_: &Event| {
            push(&c1, "first");
            drop(s.lock().unwrap().take());
        });
        *second.lock().unwrap() = Some(bus.on(move |_: &Event| push(&c2, "second")));
        let _third = bus.on(move |_: &Event| push(&c3, "third"));
        bus.emit(&Event::OpFinished { id: 1 });
        assert_eq!(entries(&calls), ["first", "third"]);
    }

    #[test]
    fn a_listener_releasing_itself_during_emit_does_not_disturb_the_others() {
        let bus = EventBus::new();
        let calls = log();
        let own: Arc<Mutex<Option<Release>>> = Arc::default();
        let (c1, c2, o) = (calls.clone(), calls.clone(), own.clone());
        *own.lock().unwrap() = Some(bus.on(move |_: &Event| {
            push(&c1, "self");
            drop(o.lock().unwrap().take());
        }));
        let _next = bus.on(move |_: &Event| push(&c2, "next"));
        bus.emit(&Event::OpFinished { id: 1 });
        bus.emit(&Event::OpFinished { id: 2 });
        assert_eq!(entries(&calls), ["self", "next", "next"]);
    }

    #[test]
    fn a_listener_added_during_emit_first_runs_on_the_next_emit() {
        let bus: EventBus<Event> = EventBus::new();
        let calls = log();
        let handles: Arc<Mutex<Vec<Release>>> = Arc::default();
        let (b, c, h) = (bus.clone(), calls.clone(), handles.clone());
        let _once = bus.once(move |_| {
            let c = c.clone();
            h.lock().unwrap().push(b.on(move |e| {
                if let Event::OpFinished { id } = e {
                    push(&c, id.to_string());
                }
            }));
        });
        bus.emit(&Event::OpFinished { id: 1 });
        bus.emit(&Event::OpFinished { id: 2 });
        assert_eq!(entries(&calls), ["2"]);
    }

    #[test]
    fn once_fires_a_single_time_and_can_be_released_before_firing() {
        let bus = EventBus::new();
        let calls = log();
        let c = calls.clone();
        let _h = bus.once(move |e: &Event| push(&c, format!("{e:?}")));
        bus.emit(&Event::OpFinished { id: 1 });
        bus.emit(&Event::OpFinished { id: 2 });
        assert_eq!(entries(&calls), ["OpFinished { id: 1 }"]);
        assert_eq!(bus.len(), 0);
        let never = log();
        let n = never.clone();
        bus.once(move |_: &Event| push(&n, "never")).release();
        bus.emit(&Event::OpFinished { id: 3 });
        assert_eq!(entries(&never).len(), 0);
    }

    #[test]
    fn clear_removes_all_listeners_releasing_afterwards_is_harmless() {
        let bus = EventBus::new();
        let calls = log();
        let (c1, c2) = (calls.clone(), calls.clone());
        let h = bus.on(move |_: &Event| push(&c1, "fn"));
        let _other = bus.on(move |_: &Event| push(&c2, "fn"));
        bus.clear();
        assert_eq!(bus.len(), 0);
        h.release();
        assert_eq!(bus.len(), 0);
        bus.emit(&Event::RepoChanged { areas: vec![] });
        assert_eq!(entries(&calls).len(), 0);
    }

    #[test]
    fn accepts_plain_payload_types() {
        let bus = EventBus::<u32>::new();
        let seen: Arc<Mutex<Vec<u32>>> = Arc::default();
        let s = seen.clone();
        let _h = bus.on(move |n| s.lock().unwrap().push(*n));
        bus.emit(&3);
        assert_eq!(*seen.lock().unwrap(), [3]);
    }

    #[test]
    fn dropping_the_bus_makes_handles_inert() {
        let bus = EventBus::<u32>::new();
        let h = bus.on(|_| {});
        drop(bus);
        h.release();
    }
}

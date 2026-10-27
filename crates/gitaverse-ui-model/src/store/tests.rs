//! Store plumbing (scaffold tests, Rust-only): state snapshots, updates and change
//! notification. The TS `store.test.ts` cases are in `tests_demo.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_testing::FakeClock;

use super::*;
use crate::state::ThemeKind;

fn store() -> Arc<AppStore> {
    AppStore::with_state(
        AppState::start_screen(),
        StoreDeps {
            clock: Arc::new(FakeClock::new()),
            bridge: None,
            spawn: Arc::new(smol::block_on),
        },
    )
}

#[test]
fn notifies_subscribers_after_a_change_and_not_for_a_no_op() {
    let store = store();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let guard = store.subscribe(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    assert!(store.update(|s| {
        s.theme = ThemeKind::Light;
        true
    }));
    assert!(!store.update(|_| false));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(guard);
    store.update(|s| {
        s.theme = ThemeKind::Dark;
        true
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_state_snapshot_is_not_changed_by_later_updates() {
    let store = store();
    let before = store.state();
    store.update(|s| {
        s.search = "fix".to_owned();
        true
    });
    assert_eq!(before.search, "");
    assert_eq!(store.state().search, "fix");
}

#[test]
fn listeners_may_read_the_store_they_observe() {
    let store = store();
    let weak = Arc::downgrade(&store);
    let read = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&read);
    let _guard = store.subscribe(move || {
        if let Some(store) = weak.upgrade() {
            *sink.lock().unwrap() = store.state().search.clone();
        }
    });
    store.update(|s| {
        s.search = "abc".to_owned();
        true
    });
    assert_eq!(*read.lock().unwrap(), "abc");
    assert!(!store.has_bridge());
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a test thread stands for the background executor the store's work runs on"
)]
fn changes_made_on_another_thread_notify_listeners() {
    let store = store();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let _guard = store.subscribe(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    let other = Arc::clone(&store);
    std::thread::spawn(move || {
        other.update(|s| {
            s.search = "x".to_owned();
            true
        })
    })
    .join()
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(store.state().search, "x");
}

//! The sizes of the commits near the view: only what is missing, once, and no longer than it is
//! near.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, RepoSnapshot};
use crate::demo::DEMO_NOW;
use crate::store::{AppStore, CHURN_BUDGET, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, oid, snapshot};
use crate::types::Commit;

const SHOP: &str = "/home/ana/code/shop";
const BOOKS: &str = "/home/ana/code/books";
/// More than the background load reads.
const COMMITS: u64 = CHURN_BUDGET as u64 + 200;

struct Long {
    ex: ManualExecutor,
    bridge: Arc<FakeBridge>,
    store: Arc<AppStore>,
}

fn long_history(repo_id: &str, path: &str) -> RepoSnapshot {
    let commits = (1..=COMMITS).map(|k| Commit {
        id: oid(k),
        parents: if k == 1 { Vec::new() } else { vec![oid(k - 1)] },
        seq: u32::try_from(k - 1).unwrap(),
        ..Commit::default()
    });
    RepoSnapshot {
        repo_id: repo_id.to_owned(),
        path: path.to_owned(),
        commits: commits.collect(),
        ..snapshot()
    }
}

/// A store with a long history open: its newest [`CHURN_BUDGET`] commits have their size.
fn long() -> Long {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    for (id, path) in [("r1", SHOP), ("r2", BOOKS)] {
        let snap = long_history(id, path);
        bridge.lock().open_by_path.insert(path.to_owned(), Ok(snap));
    }
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.open_repository(SHOP));
    ex.settle();
    bridge.lock().churn_calls.clear();
    Long { ex, bridge, store }
}

fn ids(range: impl IntoIterator<Item = u64>) -> Vec<String> {
    range.into_iter().map(oid).collect()
}

impl Long {
    fn load(&self, near: &[String]) {
        self.store.load_sizes(near);
        self.ex.settle();
    }

    fn asked(&self) -> Vec<String> {
        let b = self.bridge.lock();
        b.churn_calls.iter().flat_map(|(_, c)| c.clone()).collect()
    }

    fn has(&self, k: u64) -> bool {
        self.store.state().loaded_churn(&oid(k)).is_some()
    }

    /// Answers the held request `i`.
    fn answer(&self, i: usize) {
        self.bridge.lock().churn_held[i].open();
        self.ex.settle();
    }
}

#[test]
fn the_sizes_near_the_view_load_beyond_the_newest_commits_once() {
    let r = long();
    assert!(r.has(COMMITS) && !r.has(100));
    let near = ids(91..=110);
    assert!(r.store.misses_sizes(&near));
    r.load(&near);
    // In the order of the view, a few at a time.
    assert_eq!(r.asked(), near);
    assert!(
        r.bridge
            .lock()
            .churn_calls
            .iter()
            .all(|(_, c)| c.len() <= 8)
    );
    assert!((91..=110).all(|k| r.has(k)));
    assert!(!r.store.misses_sizes(&near));
    r.load(&near);
    r.load(&ids(105..=112));
    assert_eq!(r.asked()[near.len()..], ids(111..=112));
}

#[test]
fn a_size_that_cannot_be_read_is_asked_for_once() {
    let r = long();
    r.bridge.lock().churn_fails = ids([50]);
    let near = ids(49..=51);
    r.load(&near);
    assert!(r.has(49) && !r.has(50) && r.has(51));
    assert!(!r.store.misses_sizes(&near));
    r.load(&near);
    assert_eq!(r.asked(), near);
}

#[test]
fn what_is_no_longer_near_is_cancelled_and_can_be_asked_for_again() {
    let r = long();
    r.bridge.lock().hold_churn = true;
    let near = ids(1..=20);
    r.load(&near);
    let tokens = || {
        r.bridge
            .lock()
            .tokens_of("churn")
            .split_off(CHURN_BUDGET / 40)
    };
    assert_eq!(r.asked(), near[..8]);
    // Still partly near: what runs goes on, what waited is dropped.
    r.store.keep_sizes(&near[4..12]);
    assert!(!tokens()[0].is_cancelled());
    r.answer(0);
    assert_eq!(r.asked(), near[..12]);
    // Gone from the view.
    r.store.keep_sizes(&ids(200..=210));
    assert!(tokens()[1].is_cancelled());
    r.answer(1);
    assert_eq!(r.asked(), near[..12]);
    assert!(r.has(8) && !r.has(9));
    assert!(r.store.misses_sizes(&near[8..12]));
    r.bridge.lock().hold_churn = false;
    r.load(&near[..12]);
    assert_eq!(r.asked()[12..], near[8..12]);
    assert!(r.has(9));
}

#[test]
fn the_rows_that_came_into_view_go_before_those_that_wait() {
    let r = long();
    r.bridge.lock().hold_churn = true;
    r.load(&ids(1..=24));
    r.load(&ids((17..=24).chain(1..=16)));
    r.answer(0);
    assert_eq!(r.asked()[8..], ids(17..=24));
}

#[test]
fn another_repository_or_a_closed_one_gets_no_sizes() {
    let r = long();
    r.bridge.lock().hold_churn = true;
    r.load(&ids(1..=16));
    let first = r.bridge.lock().tokens_of("churn").pop().unwrap();
    r.bridge.lock().hold_churn = false;
    r.ex.run(r.store.open_repository(BOOKS));
    r.ex.settle();
    r.bridge.lock().churn_calls.clear();
    // The same commits have to be asked for in the other repository.
    r.load(&ids(1..=8));
    assert!(first.is_cancelled());
    r.answer(0);
    let calls = r.bridge.lock().churn_calls.clone();
    assert_eq!(calls, [("r2".to_owned(), ids(1..=8))]);
    assert!(r.has(1));
    r.store.activate_tab(0);
    r.ex.settle();
    assert!(!r.has(1));

    r.bridge.lock().hold_churn = true;
    r.load(&ids(1..=16));
    let running = r.bridge.lock().tokens_of("churn").pop().unwrap();
    r.store.close_tab(0);
    r.ex.settle();
    assert!(running.is_cancelled());
    assert!(r.store.inner().sizes.is_none());
    assert!(!r.store.inner().sizes_asked.contains_key("r1"));
}

#[test]
fn the_background_load_does_not_ask_for_what_the_view_asked_for() {
    let r = long();
    r.bridge.lock().churn_calls.clear();
    r.store.close_tab(0);
    r.ex.settle();
    r.bridge.lock().hold_churn = true;
    r.ex.run(r.store.open_repository(SHOP));
    // Its first forty are on the way; the view shows the ones after them.
    let near = ids((COMMITS - 59)..=(COMMITS - 30));
    r.store.load_sizes(&near);
    r.bridge.lock().hold_churn = false;
    r.answer(0);
    r.answer(1);
    let mut asked = r.asked();
    let all = asked.len();
    asked.sort();
    asked.dedup();
    assert_eq!(asked.len(), all);
    assert!((COMMITS - 59..=COMMITS).all(|k| r.has(k)));
}

#[test]
fn the_demo_asks_for_nothing() {
    let r = long();
    r.store.open_demo();
    r.ex.settle();
    assert!(!r.store.misses_sizes(&ids(1..=8)));
    r.load(&ids(1..=8));
    assert!(r.asked().is_empty());
}

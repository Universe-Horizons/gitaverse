use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use super::*;
use crate::demo::{DEMO_NOW, lane};
use crate::store::StoreDeps;
use crate::test_support::ManualExecutor;

fn store() -> Arc<AppStore> {
    let now = Duration::from_millis(u64::try_from(DEMO_NOW).unwrap());
    AppStore::new(StoreDeps {
        clock: Arc::new(FakeClock::starting_at(now, Duration::ZERO)),
        bridge: None,
        spawn: ManualExecutor::new().spawner(),
    })
}

#[test]
fn a_history_is_computed_once_per_change_of_what_it_shows() {
    let store = store();
    let first = store.history(&store.state());
    // Selecting, searching and zooming change nothing in it.
    store.select("c17");
    store.set(|s| {
        s.search = "theme".to_owned();
        s.zoom = 2.0;
    });
    assert!(Arc::ptr_eq(&first, &store.history(&store.state())));
    // Hiding a branch does, and so does a commit.
    store.toggle_hidden(lane::MINIMAP);
    let hidden = store.history(&store.state());
    assert!(hidden.rows().len() < first.rows().len());
    store.set(|s| {
        let newest = s.commits[0].clone();
        s.commits.push(Commit {
            id: "new".to_owned(),
            seq: 99,
            lane: lane::MAIN,
            ..newest
        });
    });
    assert_eq!(
        store.history(&store.state()).rows().len(),
        hidden.rows().len() + 1
    );
    // A stash has a row.
    let before = store.history(&store.state()).rows().len();
    store.set(|s| s.stashes.clear());
    assert!(store.history(&store.state()).rows().len() < before);
}

#[test]
fn enter_in_the_search_walks_through_what_it_finds_and_starts_over() {
    let store = store();
    let selected = || match &store.state().sel {
        Selection::Commit(id) => id.clone(),
        Selection::Wip => String::new(),
    };
    store.select_wip();
    // Without a query nothing moves.
    store.step_match(true);
    assert_eq!(selected(), "");

    store.set(|s| s.search = " OAuth ".to_owned());
    let s = store.state();
    let found: Vec<String> = store
        .history(&s)
        .rows()
        .iter()
        .filter_map(|r| match r {
            Row::Commit(pos) => s.commits.get(*pos),
            _ => None,
        })
        .filter(|c| c.msg.to_lowercase().contains("oauth"))
        .map(|c| c.id.clone())
        .collect();
    assert!(found.len() > 2, "{found:?}");
    for id in found.iter().chain(found.first()) {
        store.step_match(true);
        assert_eq!(&selected(), id);
    }
    store.step_match(false);
    assert_eq!(Some(&selected()), found.last());

    // Nothing found: the selection stays.
    store.set(|s| s.search = "no such words".to_owned());
    store.step_match(true);
    assert_eq!(Some(&selected()), found.last());
}

#[test]
fn a_merge_stands_for_the_work_the_search_finds_in_it() {
    let store = store();
    let s = store.state();
    let fold = s.folds.first().unwrap();
    let folded = fold.commits.first().unwrap().msg.clone();
    assert!(!s.commits.iter().any(|c| c.msg.contains(&folded)));
    store.select_wip();
    store.set(|s| s.search = folded);
    store.step_match(true);
    assert_eq!(store.state().sel, Selection::Commit(fold.merge.clone()));
}

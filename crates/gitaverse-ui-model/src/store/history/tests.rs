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
            col: 99,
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

//! Merged work folded into its merge commits (Rust addition, [`crate::fold`]): selecting and
//! opening folded commits, Enter on a merge, and the "Show merged work" setting in the demo
//! and over a bridge.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, RepoSnapshot};
use crate::demo::DEMO_NOW;
use crate::fold::Fold;
use crate::keyboard::{KeyInput, handle_key};
use crate::state::{AppState, RightPanelMode, Selection};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, oid, snapshot};
use crate::types::{Commit, LaneKind};

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Option<Arc<FakeBridge>>,
}

fn world(bridge: Option<Arc<FakeBridge>>) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: bridge.as_ref().map(|b| Arc::clone(b) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    World { ex, store, bridge }
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn bridge(&self) -> &FakeBridge {
        self.bridge.as_deref().expect("a bridge")
    }
}

fn demo() -> World {
    world(None)
}

fn key(k: &str) -> KeyInput {
    KeyInput {
        key: k.to_owned(),
        ..KeyInput::default()
    }
}

#[test]
fn the_demo_starts_with_its_merged_branch_folded_into_c11() {
    let w = demo();
    let s = w.st();
    assert!(!s.show_merged);
    assert_eq!(s.commits.len(), 27);
    assert!(s.commits.iter().all(|c| !c.id.starts_with('w')));
    let fold = s.fold_at("c11").expect("the fold of c11");
    assert_eq!(fold.name, "feature/word-diff");
    assert_eq!(fold.commits.len(), 3);
    assert_eq!(s.fold_of("w2").map(|f| f.merge.as_str()), Some("c11"));
    assert_eq!(s.drawn_id("w2"), "c11");
    assert_eq!(s.drawn_id("c12"), "c12");
    assert_eq!(
        s.commit("w2").map(|c| c.msg.as_str()),
        Some("Word diff: highlight changed ranges")
    );
}

#[test]
fn a_folded_commit_selects_with_its_details_and_scrolls_to_its_merge() {
    let w = demo();
    let scrolled = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&scrolled);
    let _view = w.store.register_view(crate::store::ViewHooks {
        scroll_to: Some(Arc::new(move |col, lane| {
            sink.lock().unwrap().push((col, lane));
        })),
        ..crate::store::ViewHooks::default()
    });
    w.store.select("w2");
    let s = w.st();
    assert_eq!(s.sel, Selection::Commit("w2".to_owned()));
    // The demo's files of the folded commit, its first one selected for the diff.
    assert!(s.sel_file.is_some());
    let merge = s.commit("c11").map(|c| (c.col, c.lane));
    assert_eq!(scrolled.lock().unwrap().last().copied(), merge);
}

#[test]
fn the_chip_and_enter_open_the_merge_with_its_folded_commits() {
    let w = demo();
    w.store.update(|s| {
        s.right_open = false;
        true
    });
    w.store.open_fold("c11");
    let s = w.st();
    assert_eq!(s.sel, Selection::Commit("c11".to_owned()));
    assert!(s.right_open);
    assert_eq!(s.rp, RightPanelMode::Auto);
    // Not a merge with folded work: nothing happens.
    w.store.open_fold("c12");
    assert_eq!(w.st().sel, Selection::Commit("c11".to_owned()));

    w.store.update(|s| {
        s.right_open = false;
        true
    });
    let out = handle_key(&w.store, &key("Enter"));
    assert!(!out.prevent_default, "a focused button still gets Enter");
    assert!(w.st().right_open);
    // Enter on a folded commit (its row is focused) leaves the selection alone.
    w.store.select("w1");
    handle_key(&w.store, &key("Enter"));
    assert_eq!(w.st().sel, Selection::Commit("w1".to_owned()));
}

#[test]
fn showing_merged_work_in_the_demo_unfolds_it_onto_a_named_lane_and_back() {
    let w = demo();
    let before = w.st();
    w.store.select("w2");
    w.store.toggle_merged_work();
    let s = w.st();
    assert!(s.show_merged);
    assert!(s.folds.is_empty());
    assert_eq!(s.commits.len(), 30);
    let lane = s.lanes.last().expect("a lane");
    assert_eq!(lane.name, "feature/word-diff");
    assert_eq!(lane.kind, Some(LaneKind::Merged));
    assert_eq!(s.commit("w2").map(|c| c.lane), Some(s.lanes.len() - 1));
    assert_eq!(s.head, before.head);
    // The palette offers the way back.
    let labels: Vec<String> = w
        .store
        .palette_items()
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert!(labels.iter().any(|l| l.starts_with("Hide merged work")));

    w.store.toggle_merged_work();
    let s = w.st();
    assert!(!s.show_merged);
    assert_eq!(*s.commits, *before.commits);
    assert_eq!(*s.lanes, *before.lanes);
    assert_eq!(*s.folds, *before.folds);
    assert!(
        w.store
            .palette_items()
            .iter()
            .any(|i| i.label == "Show merged work")
    );
}

/// `shop` with commit 3 folded into a merge 5 (`Merge branch 'topic'`).
fn folded_shop() -> RepoSnapshot {
    let base = snapshot();
    let mut commits: Vec<Commit> = base
        .commits
        .iter()
        .filter(|c| c.id != oid(3))
        .cloned()
        .collect();
    let at = commits.iter().map(|c| c.col).max().unwrap_or(0) + 1;
    commits.push(Commit {
        id: oid(5),
        lane: 0,
        parents: vec![oid(4), oid(3)],
        msg: "Merge branch 'topic'".to_owned(),
        col: at,
        ..commits[0].clone()
    });
    let folded = Commit {
        lane: 0,
        col: at,
        ..base
            .commits
            .iter()
            .find(|c| c.id == oid(3))
            .cloned()
            .expect("commit 3")
    };
    RepoSnapshot {
        commits,
        folds: vec![Fold {
            merge: oid(5),
            name: "topic".to_owned(),
            named: true,
            commits: vec![folded],
        }],
        ..base
    }
}

#[test]
fn a_refresh_keeps_a_folded_commit_selected_and_its_details() {
    let bridge = FakeBridge::new();
    bridge.lock().snap = folded_shop();
    let w = world(Some(bridge));
    w.ex.run(w.store.open_repository("/home/ana/code/shop"));
    w.store.select(&oid(3));
    w.ex.settle();
    assert!(w.st().extras.get(&oid(3)).is_some());
    w.bridge().emit_changed("r1");
    w.ex.settle();
    let s = w.st();
    assert_eq!(s.sel, Selection::Commit(oid(3)));
    assert!(s.extras.get(&oid(3)).is_some());
    assert_eq!(s.fold_of(&oid(3)).map(|f| f.merge.clone()), Some(oid(5)));
}

#[test]
fn the_setting_is_read_at_start_and_a_toggle_saves_it_and_reloads_the_repositories() {
    let bridge = FakeBridge::new();
    bridge.lock().show_merged = true;
    let w = world(Some(bridge));
    w.ex.run(w.store.start());
    assert!(w.st().show_merged);
    w.ex.run(w.store.open_repository("/home/ana/code/shop"));
    let refreshes = w.bridge().lock().refreshes.len();
    w.store.toggle_merged_work();
    w.ex.settle();
    assert!(!w.st().show_merged);
    assert_eq!(w.bridge().lock().show_merged_sets, [false]);
    // The open repository is laid out again with the new setting.
    assert_eq!(w.bridge().lock().refreshes.len(), refreshes + 1);
}

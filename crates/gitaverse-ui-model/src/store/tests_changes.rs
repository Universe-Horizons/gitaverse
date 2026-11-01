//! The changed-files trees and the composition bar (Rust addition, board A of the change map):
//! the working copy's line counts, the commit's, the layers, "Tests under code", and the trees'
//! expansion, filter, split and scope, in the demo and over a fake bridge.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_change_map::LayerMap;
use gitaverse_testing::FakeClock;

use crate::bridge::{ChangedAreas, GitBridge};
use crate::composition::Split;
use crate::demo::{DEMO_NOW, diff_for, files_for};
use crate::file_tree::TreeSide;
use crate::state::{AppState, FileArea, Selection, WipScope};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, oid};
use crate::types::LineKind;

const SHOP: &str = "/home/ana/code/shop";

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

fn demo() -> World {
    world(None)
}

/// A store with `shop` open over a fake bridge.
fn shop() -> World {
    let w = world(Some(FakeBridge::new()));
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn bridge(&self) -> &FakeBridge {
        self.bridge.as_deref().expect("a bridge")
    }
}

#[test]
fn opening_a_repository_loads_its_layers_and_the_working_copy_counts() {
    let w = shop();
    let b = w.bridge().lock().clone();
    assert_eq!(b.diff_layers_calls, ["r1"]);
    assert_eq!(
        b.wip_stats_calls,
        [
            ("r1".to_owned(), FileArea::Staged),
            ("r1".to_owned(), FileArea::Unstaged)
        ]
    );
    let st = w.st();
    assert_eq!(st.sel, Selection::Wip);
    let staged = st.wip_stats.staged.clone().unwrap();
    assert_eq!(&*staged[0].path, "README.md");
    let unstaged = st.wip_stats.unstaged.clone().unwrap();
    assert_eq!((unstaged[0].add, unstaged[0].del), (5, 2));
    assert_eq!(st.wip_stats.generation, 1);
    assert_eq!(*st.layer_map, LayerMap::default_rules());
}

#[test]
fn the_counts_reload_on_changes_of_the_files_or_the_index_only_while_shown() {
    let w = shop();
    let calls = || w.bridge().lock().wip_stats_calls.len();
    assert_eq!(calls(), 2);
    w.bridge()
        .emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    assert_eq!(calls(), 4);
    w.bridge().emit_changed_in("r1", ChangedAreas::INDEX, None);
    w.ex.settle();
    assert_eq!(calls(), 6);
    // The stash alone does not touch them.
    w.bridge().emit_changed_in("r1", ChangedAreas::STASH, None);
    w.ex.settle();
    assert_eq!(calls(), 6);
    // Hidden behind a selected commit: nothing loads.
    w.store.select(&oid(4));
    w.ex.settle();
    w.bridge()
        .emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    assert_eq!(calls(), 6);
    // Shown again: they load.
    w.store.select_wip();
    w.ex.settle();
    assert_eq!(calls(), 8);
}

#[test]
fn a_newer_load_supersedes_a_running_one() {
    let w = shop();
    let tokens = w.bridge().lock().tokens_of("wipStats");
    assert_eq!(tokens.len(), 2);
    w.bridge()
        .emit_changed_in("r1", ChangedAreas::WORKTREE, None);
    w.ex.settle();
    let tokens = w.bridge().lock().tokens_of("wipStats");
    assert!(tokens[0].is_cancelled() && tokens[1].is_cancelled());
    assert!(!tokens[2].is_cancelled());
}

#[test]
fn a_selected_commit_keeps_the_counts_of_its_details() {
    let w = shop();
    w.store.select(&oid(4));
    w.ex.settle();
    let stats = w.st().commit_stats(&oid(4)).expect("loaded");
    assert_eq!(&*stats[0].path, "src/cart.ts");
    assert_eq!((stats[0].add, stats[0].del), (12, 3));
    // Not loaded yet: no counts (the panel says it is loading).
    assert_eq!(w.st().commit_stats(&oid(2)), None);
}

#[test]
fn the_repository_layers_apply_and_an_invalid_setting_falls_back_with_a_toast() {
    let bridge = FakeBridge::new();
    bridge.lock().diff_layers = vec![("Web".to_owned(), vec!["src/**".to_owned()])];
    let w = world(Some(bridge));
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    assert_eq!(w.st().layer_map.layer_of("src/cart.ts"), "Web");

    let bridge = FakeBridge::new();
    bridge.lock().diff_layers = vec![("Web".to_owned(), vec!["src/{a".to_owned()])];
    let w = world(Some(bridge));
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    assert_eq!(*w.st().layer_map, LayerMap::default_rules());
    assert!(
        w.st()
            .toasts
            .iter()
            .any(|t| t.msg.contains("ui.diffLayers")),
        "{:?}",
        w.st().toasts
    );
}

#[test]
fn tests_under_code_is_read_at_startup_and_saved_when_changed() {
    let bridge = FakeBridge::new();
    bridge.lock().tests_nested = false;
    let w = world(Some(bridge));
    w.ex.run(w.store.start());
    assert!(!w.st().tree_ui.commit.nest_tests);
    assert!(!w.st().tree_ui.wip.nest_tests);
    w.store.toggle_nest_tests();
    w.ex.settle();
    assert!(w.st().tree_ui.commit.nest_tests && w.st().tree_ui.wip.nest_tests);
    assert_eq!(w.bridge().lock().tests_nested_sets, [true]);
    // Setting the same value again saves nothing.
    w.store.set_nest_tests(true);
    w.ex.settle();
    assert_eq!(w.bridge().lock().tests_nested_sets, [true]);
}

#[test]
fn tree_actions_change_the_expansion_the_filter_the_split_and_the_scope() {
    let w = demo();
    let key = "d:c:src/graph";
    w.store.toggle_tree_node(TreeSide::Commit, key, true);
    assert_eq!(w.st().tree_ui.commit.overrides.get(key), Some(&false));
    let before = Arc::clone(&w.st().tree_ui.commit.overrides);
    // Closing it again changes nothing (same map).
    w.store
        .set_tree_nodes(TreeSide::Commit, &[Arc::from(key)], false);
    assert!(Arc::ptr_eq(&before, &w.st().tree_ui.commit.overrides));
    w.store
        .toggle_tree_node(TreeSide::Unstaged, "d:u:src", false);
    assert_eq!(w.st().tree_ui.wip.overrides.get("d:u:src"), Some(&true));
    assert_eq!(w.st().tree_ui.commit.overrides.len(), 1);

    w.store.set_tree_filter(TreeSide::Staged, "palette");
    assert_eq!(&*w.st().tree_ui.wip.filter, "palette");
    w.store.filter_layer(TreeSide::Commit, "layer:UI");
    assert_eq!(&*w.st().tree_ui.commit.filter, "layer:UI");
    // The same segment again shows every file.
    w.store.filter_layer(TreeSide::Commit, "layer:UI");
    assert_eq!(&*w.st().tree_ui.commit.filter, "");

    w.store.set_composition_split(Split::Crate);
    assert_eq!(w.st().tree_ui.split, Split::Crate);
    w.store.set_wip_scope(WipScope::Staged);
    assert_eq!(w.st().tree_ui.wip_scope, WipScope::Staged);
    // The demo saves nothing (no bridge).
    w.store.set_nest_tests(false);
    assert!(!w.st().tree_ui.commit.nest_tests);
}

#[test]
fn each_tab_keeps_its_tree_state_and_tests_under_code_follows_the_window() {
    let w = demo();
    w.store.set_tree_filter(TreeSide::Commit, "graph");
    w.store.set_composition_split(Split::CodeVsTests);
    w.store.activate_tab(1);
    w.store.set_tree_filter(TreeSide::Commit, "other");
    w.store.set_composition_split(Split::Crate);
    w.store.set_nest_tests(false);
    w.store.activate_tab(0);
    let st = w.st();
    assert_eq!(&*st.tree_ui.commit.filter, "graph");
    assert_eq!(st.tree_ui.split, Split::CodeVsTests);
    assert!(!st.tree_ui.commit.nest_tests && !st.tree_ui.wip.nest_tests);
    w.store.set_nest_tests(true);
    w.store.activate_tab(1);
    assert_eq!(&*w.st().tree_ui.commit.filter, "other");
    assert_eq!(w.st().tree_ui.split, Split::Crate);
    assert!(w.st().tree_ui.commit.nest_tests);
    w.store.activate_tab(0);
    let st = w.st();
    // The demo has its own layers (an Electron app).
    assert_eq!(st.layer_map.layer_of("src/graph/heat.ts"), "UI");
    assert_eq!(st.layer_map.layer_of("src/auth/oauth.ts"), "Adapters");
}

#[test]
fn demo_commits_have_counts_that_match_their_demo_diffs() {
    let w = demo();
    let st = w.st();
    for c in &st.commits {
        let files = files_for(c);
        if files.is_empty() {
            continue;
        }
        let stats = st.commit_stats(&c.id).expect("demo counts");
        assert_eq!(stats.len(), files.len(), "{}", c.id);
        for (f, stat) in files.iter().zip(stats.iter()) {
            let lines: Vec<LineKind> = diff_for(&f.p, f.s)
                .iter()
                .flat_map(|h| h.lines.iter().map(|l| l.kind))
                .collect();
            let add = lines.iter().filter(|k| **k == LineKind::Add).count();
            let del = lines.iter().filter(|k| **k == LineKind::Del).count();
            assert_eq!(&*stat.path, f.p.as_str());
            assert_eq!(
                (stat.add, stat.del),
                (u32::try_from(add).unwrap(), u32::try_from(del).unwrap())
            );
            assert!(stat.add + stat.del > 0, "{}", f.p);
        }
    }
    // The demo working copy splits into staged and unstaged counts; the partly staged file is
    // on both sides.
    let staged = crate::demo::wip_stats(&st.wip, true);
    let unstaged = crate::demo::wip_stats(&st.wip, false);
    assert!(staged.iter().any(|f| &*f.path == "src/palette/rank.ts"));
    assert!(unstaged.iter().any(|f| &*f.path == "src/palette/rank.ts"));
    assert!(staged.iter().any(|f| &*f.path == "package.json"));
    assert!(!unstaged.iter().any(|f| &*f.path == "package.json"));
}

//! The panels around the graph: hiding and showing them, their sizes, and when a hidden bottom
//! pane comes back by itself.

use std::sync::Arc;
use std::time::Duration;

use crate::analysis::AnalysisTarget;
use gitaverse_testing::FakeClock;

use crate::bridge::GitBridge;
use crate::demo::{DEMO_NOW, analysis_for};
use crate::keyboard::{KeyInput, handle_key};
use crate::panels::Panel;
use crate::state::{AnalysisStatus, AppState, Board, BottomPane, FileSource, Selection};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, oid};
use crate::types::{FileChange, FileStatus};

const SHOP: &str = "/home/ana/code/shop";

struct World {
    clock: FakeClock,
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
        clock: Arc::new(clock.clone()),
        bridge: bridge.as_ref().map(|b| Arc::clone(b) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

fn demo() -> World {
    world(None)
}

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

    fn hide_bottom(&self) {
        if self.st().bottom_open {
            assert!(self.store.toggle_panel(Panel::Bottom));
        }
        assert!(!self.st().bottom_open);
    }

    fn palette(&self, label: &str) {
        let item = self
            .store
            .palette_items()
            .into_iter()
            .find(|i| i.label == label)
            .unwrap_or_else(|| panic!("no palette entry {label:?}"));
        self.store.run_palette_item(&item);
        self.ex.settle();
    }

    fn toggles(&self) -> Vec<(String, String)> {
        self.store
            .palette_items()
            .into_iter()
            .filter(|i| i.label.starts_with("Toggle "))
            .map(|i| (i.label, i.keys))
            .collect()
    }

    /// The bottom pane is hidden, `ask` runs, and the pane is back.
    fn opens(&self, what: &str, ask: impl FnOnce(&AppStore)) {
        self.hide_bottom();
        ask(&self.store);
        self.ex.settle();
        assert!(self.st().bottom_open, "{what} opens the bottom pane");
    }

    /// The bottom pane is hidden, `act` runs, and the pane is still hidden.
    fn stays_hidden(&self, what: &str, act: impl FnOnce(&AppStore)) {
        self.hide_bottom();
        act(&self.store);
        self.ex.settle();
        assert!(!self.st().bottom_open, "{what} leaves the pane hidden");
    }
}

fn change(p: &str) -> FileChange {
    FileChange {
        p: p.to_owned(),
        s: FileStatus::Modified,
    }
}

#[test]
fn the_names_say_what_happens_and_the_key() {
    assert_eq!(
        Panel::Left.toggle_title(true),
        "Hide the left panel (Ctrl+J)"
    );
    assert_eq!(
        Panel::Left.toggle_title(false),
        "Show the left panel (Ctrl+J)"
    );
    assert_eq!(
        Panel::Bottom.toggle_title(true),
        "Hide the bottom pane (Ctrl+L)"
    );
    assert_eq!(
        Panel::Right.toggle_title(false),
        "Show the right panel (Ctrl+K)"
    );
}

#[test]
fn the_palette_toggles_each_panel_and_names_its_key() {
    let w = demo();
    assert_eq!(
        w.toggles(),
        [
            ("Toggle left panel".to_owned(), "Ctrl J".to_owned()),
            ("Toggle bottom pane".to_owned(), "Ctrl L".to_owned()),
            ("Toggle right panel".to_owned(), "Ctrl K".to_owned()),
        ]
    );
    w.palette("Toggle bottom pane");
    assert_eq!(w.st().panel_open(Panel::Bottom), Some(false));
    assert_eq!(w.st().panel_open(Panel::Left), Some(true));
    w.palette("Toggle right panel");
    assert_eq!(w.st().panel_open(Panel::Right), Some(false));
}

#[test]
fn tabs_without_the_panels_have_neither_the_keys_nor_the_commands() {
    let w = demo();
    w.store.new_tab();
    let before = w.st();
    for panel in [Panel::Left, Panel::Bottom, Panel::Right] {
        assert_eq!(w.st().panel_open(panel), None, "the start screen");
        assert!(!w.store.toggle_panel(panel));
    }
    for key in ["j", "k", "l"] {
        assert!(!handle_key(&w.store, &KeyInput::new(key).ctrl()).prevent_default);
    }
    let after = w.st();
    assert_eq!(
        (after.left_open, after.bottom_open, after.right_open),
        (before.left_open, before.bottom_open, before.right_open)
    );
    assert_eq!(w.toggles(), []);
}

#[test]
fn architecture_has_an_outline_and_details_but_no_bottom_pane() {
    let w = demo();
    w.store.toggle_architecture();
    w.ex.settle();
    assert!(w.st().architecture_shown());
    assert_eq!(w.st().panel_open(Panel::Left), Some(false), "its outline");
    assert_eq!(w.st().panel_open(Panel::Bottom), None);
    assert!(w.store.toggle_panel(Panel::Left));
    assert_eq!(w.st().panel_open(Panel::Left), Some(true));
    assert!(w.st().left_open, "the refs panel keeps its own state");
    assert!(!handle_key(&w.store, &KeyInput::new("l").ctrl()).prevent_default);
    assert!(w.st().bottom_open);
    assert_eq!(
        w.toggles()
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>(),
        ["Toggle left panel", "Toggle right panel"]
    );
}

#[test]
fn a_size_is_kept_until_the_automatic_one_is_chosen() {
    let w = demo();
    w.store.set_panel_size(Panel::Left, Some(300.0));
    w.store.set_panel_size(Panel::Bottom, Some(200.0));
    let s = w.st();
    assert_eq!(s.panel_size(Panel::Left), Some(300.0));
    assert_eq!(s.panel_size(Panel::Bottom), Some(200.0));
    assert_eq!(s.panel_size(Panel::Right), None);
    // Hiding forgets nothing.
    w.store.toggle_panel(Panel::Left);
    w.store.toggle_panel(Panel::Left);
    assert_eq!(w.st().panel_size(Panel::Left), Some(300.0));
    w.store.set_panel_size(Panel::Left, None);
    assert_eq!(w.st().panel_size(Panel::Left), None);
}

#[test]
fn asking_for_something_the_bottom_pane_shows_brings_it_back() {
    let w = demo();
    w.opens("picking a file", |store| {
        store.select_file(&change("src/graph/lanes.ts"), FileSource::Wip, None);
    });
    w.opens("a file of the palette", |_| w.palette("src/graph/lanes.ts"));
    w.opens("a board", |store| store.set_board(Board::Impact));
    w.opens("the board it already had", |store| {
        store.set_board(Board::Impact);
    });
    w.opens("the merge tool", AppStore::open_merge_tool);
    w.store.select_wip();
    w.opens("Analyse with Claude", AppStore::analyse);
    w.opens("the evidence of a claim", |store| store.reveal_claim("D1"));
}

#[test]
fn a_conflict_brings_the_bottom_pane_back() {
    let w = demo();
    w.hide_bottom();
    w.store.start_conflict_rebase();
    w.clock.advance_ms(2_000);
    w.ex.settle();
    assert!(w.st().rebase.is_some());
    assert_eq!(w.st().bottom, BottomPane::Merge);
    assert!(w.st().bottom_open);
}

#[test]
fn moving_around_the_graph_leaves_a_hidden_bottom_pane_hidden() {
    let w = demo();
    w.stays_hidden("a commit", |store| store.select("c12"));
    assert!(w.st().sel_file.is_some(), "the app chose its first file");
    w.stays_hidden("the working changes", AppStore::select_wip);
    w.stays_hidden("a branch", |store| store.go_to_lane(1));
    w.stays_hidden("the next row", |store| store.step_row(true));
    w.stays_hidden("the lane beside it", |store| store.step_lane(false));
    w.stays_hidden("a branch's newest commit", |store| {
        store.step_branch_end(true);
    });
    w.stays_hidden("Escape", |store| {
        handle_key(store, &KeyInput::new("Escape"));
    });
}

#[test]
fn a_refresh_leaves_a_hidden_bottom_pane_hidden() {
    let w = shop();
    w.store.select_wip();
    w.ex.settle();
    w.stays_hidden("a change on disk", |_| {
        w.bridge.as_ref().unwrap().emit_changed("r1");
    });
}

/// With the tour chosen, a commit whose analysis was already made selects the file of the
/// tour's step: the app's choice, not the user's.
#[test]
fn a_file_the_app_chose_leaves_a_hidden_bottom_pane_hidden() {
    let w = shop();
    let cached = analysis_for(
        &[change("src/palette/rank.ts")],
        AnalysisTarget::Commit(oid(4)),
    )
    .unwrap();
    w.bridge.as_ref().unwrap().lock().analysis.cached_commit = Some(cached);
    w.store.set_board(Board::Tour);
    // Its details are loaded once, so that the tour's file is the last one chosen.
    w.store.select(&oid(4));
    w.ex.settle();
    w.store.select(&oid(3));
    w.ex.settle();
    w.stays_hidden("a finished analysis", |store| store.select(&oid(4)));
    let s = w.st();
    assert!(matches!(s.analysis.status, AnalysisStatus::Ready(_)));
    assert_eq!(s.sel, Selection::Commit(oid(4)));
    assert_eq!(s.sel_file.as_ref().unwrap().p, "src/palette/rank.ts");
}

#[test]
fn shown_again_the_bottom_pane_has_the_same_board_and_file() {
    let w = demo();
    w.store
        .select_file(&change("src/graph/lanes.ts"), FileSource::Wip, None);
    w.store.set_board(Board::Ledger);
    let before = w.st();
    w.store.toggle_panel(Panel::Bottom);
    w.store.toggle_panel(Panel::Bottom);
    let after = w.st();
    assert!(after.bottom_open);
    assert_eq!(after.analysis.board, before.analysis.board);
    assert_eq!(after.sel_file, before.sel_file);
    assert_eq!(after.bottom, before.bottom);
}

#[test]
fn escape_does_not_close_a_merge_tool_nobody_sees() {
    let w = demo();
    w.store.open_merge_tool();
    w.hide_bottom();
    handle_key(&w.store, &KeyInput::new("Escape"));
    assert_eq!(w.st().bottom, BottomPane::Merge);
    w.store.toggle_panel(Panel::Bottom);
    handle_key(&w.store, &KeyInput::new("Escape"));
    assert_eq!(w.st().bottom, BottomPane::Diff);
}

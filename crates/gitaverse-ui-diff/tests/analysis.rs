//! "Analyse with Claude" boards on GPUI's headless test platform (Rust addition, ADR-0007):
//! the tabs, each board from the demo analysis, revealing claims, the candidate popover, the
//! tour's buttons and keys, the impact map's keys and bounds, and frames that hover never
//! rebuilds.
//!
//! The test platform has no text system and never activates accessibility, so the tests find
//! elements by their debug selectors and check the store's state; the texts come from the pure
//! functions of `gitaverse_ui_model::analysis`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_diff::analysis::{ImpactBoard, live_text, tour_key};
use gitaverse_ui_diff::{AnalysisPane, DiffView};
use gitaverse_ui_model::analysis::{
    Analysis, Catalogue, Confidence, Entry, ImpactMap, LineRange, Phase, tour_flat,
};
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{
    AnalysisStatus, AppStore, Board, FileStatus, GitBridge, StoreDeps, ThemeKind,
};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size,
};

struct Win<'a> {
    store: Arc<AppStore>,
    pane: Entity<AnalysisPane>,
    window: &'a mut VisualTestContext,
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn open(cx: &mut TestAppContext, bridge: Option<Arc<FakeBridge>>) -> Win<'_> {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: bridge.map(|b| b as Arc<dyn GitBridge>),
        spawn: Arc::new(move |f| ex.spawn(f).detach()),
    });
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (pane, window) = cx.add_window_view(move |_, cx| {
        let diff = cx.new(|cx| DiffView::new(handle.clone(), cx));
        AnalysisPane::new(handle, diff, cx)
    });
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    Win {
        store,
        pane,
        window,
    }
}

impl Win<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.window.run_until_parked();
        }
    }

    fn has(&mut self, selector: &str) -> bool {
        self.window
            .debug_bounds(leak(selector.to_owned()))
            .is_some()
    }

    fn click(&mut self, selector: &str) {
        let bounds = self
            .window
            .debug_bounds(leak(selector.to_owned()))
            .unwrap_or_else(|| panic!("no element {selector}"));
        self.window
            .simulate_click(bounds.center(), Modifiers::none());
        self.settle();
    }

    fn hover(&mut self, selector: &str) {
        let bounds = self
            .window
            .debug_bounds(leak(selector.to_owned()))
            .unwrap_or_else(|| panic!("no element {selector}"));
        self.window
            .simulate_mouse_move(bounds.center(), None, Modifiers::none());
        self.window.run_until_parked();
    }

    fn keys(&mut self, keystrokes: &str) {
        self.window.simulate_keystrokes(keystrokes);
        self.settle();
    }

    fn analysed(&mut self) -> Arc<Analysis> {
        self.store.select_wip();
        self.store.analyse();
        self.settle();
        self.store
            .state()
            .analysis
            .shown()
            .cloned()
            .expect("a result")
    }

    fn impact(&mut self) -> Entity<ImpactBoard> {
        let pane = self.pane.clone();
        self.window.update(|_, cx| pane.read(cx).impact().clone())
    }
}

#[gpui::test]
fn the_tabs_show_each_board_of_the_demo_analysis(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    assert!(w.has("tab-bottom-tab-diff"));
    let a = w.analysed();
    assert_eq!(w.store.state().analysis.board, Board::Impact);
    assert!(w.has("impact-map"));
    assert!(w.has("analysis-footer"));
    w.click("tab-bottom-tab-ledger");
    assert!(w.has("ledger-list"));
    assert!(w.has("button-copy-pr-notes"));
    w.click("tab-bottom-tab-tour");
    assert!(w.has("tour-hunk"), "the tour shows the step's hunk");
    assert!(w.has("tour-note"));
    w.click("tab-bottom-tab-diff");
    assert!(!w.has("tour"));
    assert_eq!(
        live_text(&w.store.state()),
        format!("Analysis ready: {} claims, 1 dropped", a.claim_count())
    );
    assert!(a.claim_count() > 0);
}

#[gpui::test]
fn a_claim_click_selects_its_file_and_lines_and_a_candidate_opens_its_popover(
    cx: &mut TestAppContext,
) {
    let mut w = open(cx, None);
    let a = w.analysed();
    // A changed file's node reveals it in the diff.
    let file = a
        .catalogue
        .entries()
        .iter()
        .find_map(|e| match e {
            Entry::File { id, path, .. } => Some((id.clone(), path.clone())),
            _ => None,
        })
        .unwrap();
    w.click(&format!("impact-node-{}", file.0));
    let s = w.store.state();
    assert_eq!(s.analysis.board, Board::Diff);
    assert_eq!(s.sel_file.as_ref().map(|f| f.p.as_str()), Some(&*file.1));
    assert!(s.analysis.reveal.is_some());
    // The candidate opens its popover and leaves the selection alone.
    w.store.set_board(Board::Impact);
    w.settle();
    let before = w.store.state().sel_file.clone();
    w.click("impact-node-D1");
    let s = w.store.state();
    assert_eq!(s.analysis.candidate.as_deref(), Some("D1"));
    assert_eq!(s.sel_file, before);
    assert!(w.has("candidate-popover"));
    w.click("button-candidate-close");
    assert!(!w.has("candidate-popover"));
    // An evidence button of the ledger reveals its hunk.
    w.store.set_board(Board::Ledger);
    w.settle();
    let review = &a.ledger.needs_review[0];
    let id = &review.evidence[0];
    w.click(&format!("ev-Needs a human look-{}-{id}", review.claim_id));
    assert_eq!(w.store.state().analysis.board, Board::Diff);
}

#[gpui::test]
fn marks_toggle_on_the_ledger_and_start_unpressed(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    let a = w.analysed();
    w.store.set_board(Board::Ledger);
    w.settle();
    let claim = a.ledger.needs_review[0].claim_id.to_string();
    assert_eq!(w.store.state().analysis.marks.len(), 0);
    w.click(&format!("chip-mark-looksRight-{claim}"));
    assert_eq!(
        w.store.state().analysis.marks.get(&claim).copied(),
        Some(gitaverse_ui_model::analysis::Mark::LooksRight)
    );
}

#[gpui::test]
fn the_tour_moves_with_its_buttons_and_its_keys(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    let a = w.analysed();
    let flat = tour_flat(&a.tour);
    w.click("tab-bottom-tab-tour");
    w.click("button-tour-next");
    assert_eq!(w.store.state().analysis.tour_pos, flat[1]);
    w.click("button-tour-prev");
    assert_eq!(w.store.state().analysis.tour_pos, flat[0]);
    // Keys while the tour has focus.
    w.click("tour");
    w.keys("]");
    assert_eq!(w.store.state().analysis.tour_pos, flat[1]);
    w.keys("n");
    assert_eq!(w.store.state().analysis.tour_pos, flat[2]);
    w.keys("[");
    assert_eq!(w.store.state().analysis.tour_pos, flat[1]);
    assert_eq!(tour_key("p"), Some(false));
    assert_eq!(tour_key("alt-left"), None);
    // The step's file is selected so its hunk shows.
    assert!(w.has("tour-hunk"));
}

#[gpui::test]
fn the_impact_map_moves_with_the_arrow_keys(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.analysed();
    let board = w.impact();
    w.window
        .update(|window, cx| board.update(cx, |b, cx| b.focus_map(window, cx)));
    w.keys("down");
    let first = w.window.update(|_, cx| board.read(cx).active());
    assert!(first.is_some());
    w.keys("right");
    let second = w.window.update(|_, cx| board.read(cx).active());
    let layout = w.window.update(|_, cx| board.read(cx).layout()).unwrap();
    if layout.columns.len() > 1 {
        assert_ne!(first, second);
        assert_eq!(layout.nodes[second.unwrap()].col, 1);
    }
}

#[gpui::test]
fn hover_rebuilds_neither_the_layout_nor_the_edge_paths(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    let a = w.analysed();
    let board = w.impact();
    let before = w.window.update(|_, cx| {
        (
            board.read(cx).layouts_built(),
            board.read(cx).edge_paths_built(),
        )
    });
    let ids: Vec<String> = a
        .catalogue
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::File { id, .. } => Some(id.to_string()),
            _ => None,
        })
        .collect();
    for _ in 0..20 {
        for id in &ids {
            w.hover(&format!("impact-node-{id}"));
        }
    }
    let after = w.window.update(|_, cx| {
        (
            board.read(cx).layouts_built(),
            board.read(cx).edge_paths_built(),
        )
    });
    assert_eq!(before, after);
    // Highlighting a chain rebuilds the paths once, not the layout.
    w.store.highlight_chain(Some(0));
    w.settle();
    let chain = w.window.update(|_, cx| {
        (
            board.read(cx).layouts_built(),
            board.read(cx).edge_paths_built(),
        )
    });
    assert_eq!(chain, (after.0, after.1 + 1));
}

#[gpui::test]
fn a_large_map_draws_at_most_eighty_nodes_and_says_so(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    let base = w.analysed();
    let mut entries = Vec::new();
    for i in 0..500 {
        let id: Arc<str> = Arc::from(format!("F{i}").as_str());
        entries.push(Entry::File {
            id: id.clone(),
            path: Arc::from(format!("src/ui/f{i:04}.ts").as_str()),
            status: FileStatus::Modified,
            layer: Arc::from("UI"),
            add: 1,
            del: 0,
        });
        entries.push(Entry::Symbol {
            id: Arc::from(format!("S{i}").as_str()),
            file: id,
            path: Arc::from("x"),
            name: Arc::from("f"),
            kind: Arc::from("fn"),
            change: Arc::from("modified"),
            public: true,
            old: None,
            new: Some(LineRange::new(1, 1)),
            confidence: Confidence::Exact,
        });
    }
    let mut big = (*base).clone();
    big.catalogue = Catalogue::new(entries);
    big.impact = ImpactMap::default();
    w.store.update(|s| {
        s.analysis.status = AnalysisStatus::Ready(Arc::new(big));
        s.analysis.board = Board::Impact;
        true
    });
    w.settle();
    let board = w.impact();
    let layout = w.window.update(|_, cx| board.read(cx).layout()).unwrap();
    assert_eq!(layout.nodes.len(), 80);
    assert!(w.has("impact-overflow"));
    assert!(!w.has("impact-node-F499") || layout.node_index("F499").is_some());
}

#[gpui::test]
fn analyse_is_disabled_while_running_and_the_running_card_names_its_phase(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().analysis.consented = true;
    bridge.lock().analysis.hold_run = true;
    let mut w = open(cx, Some(Arc::clone(&bridge)));
    w.store
        .spawn(w.store.open_repository("/home/ana/code/shop"));
    w.settle();
    w.store.select_wip();
    w.store.set_board(Board::Impact);
    w.click("button-analyse");
    assert!(matches!(
        w.store.state().analysis.status,
        AnalysisStatus::Running { .. }
    ));
    assert!(w.has("analysis-running"));
    w.click("button-analyse");
    assert_eq!(
        bridge.lock().analysis.runs.len(),
        1,
        "a second Analyse sends nothing"
    );
    bridge.emit_analysis_progress("r1", "0a1b2c", Phase::Waiting);
    w.settle();
    assert_eq!(live_text(&w.store.state()), "Waiting for Claude");
    w.click("button-card-cancel");
    let s = w.store.state();
    assert!(s.analysis.cancelled_after_send);
    assert!(live_text(&s).contains("may still be charged"));
    let _ = point(px(0.0), px(0.0));
}

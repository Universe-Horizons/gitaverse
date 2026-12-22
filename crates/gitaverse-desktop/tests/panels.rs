//! The panels around the graph in the window (Rust addition, F-202): hiding and showing the
//! left panel, the bottom pane and the right panel with their buttons, the toolbar and the
//! keys, their dividers, what brings the bottom pane back, and the same panels in Architecture.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error};
use gitaverse_ui_model::{BottomPane, RightPanelMode, Selection, TabKind};
use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, point, px, size};

use support::{Win, demo, open_sized, real};

/// Each panel with the button in its corner, its toolbar button, its key and its divider.
const PANELS: [(Panel, &str, &str, &str, &str); 3] = [
    (
        Panel::Left,
        "icon-button-hide-left-panel",
        "tool-left-panel",
        "ctrl-j",
        "divider-left",
    ),
    (
        Panel::Bottom,
        "icon-button-hide-bottom-pane",
        "tool-bottom-pane",
        "ctrl-l",
        "divider-bottom",
    ),
    (
        Panel::Right,
        "icon-button-hide-right-panel",
        "tool-right-panel",
        "ctrl-k",
        "divider-right",
    ),
];

fn is_open(w: &Win<'_>, panel: Panel) -> bool {
    w.st().panel_open(panel).expect("a panel of this tab")
}

fn drag(w: &mut Win<'_>, grip: &str, dx: f32, dy: f32) {
    let from = w.must(grip).center();
    let to = from + point(px(dx), px(dy));
    w.window
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for part in [0.25_f32, 0.5, 1.0] {
        let at = from + point(px(dx * part), px(dy * part));
        w.window
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    }
    w.window
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    w.settle();
}

fn filter_focused(w: &mut Win<'_>) -> bool {
    let left = w.view.read_with(w.window, |v, _| v.left_panel().clone());
    let input = left.read_with(w.window, |l, _| l.filter_input().clone());
    w.is_focused(&input)
}

#[gpui::test]
fn each_panel_hides_by_its_button_and_comes_back_by_the_toolbar_and_the_key(
    cx: &mut TestAppContext,
) {
    let mut w = demo(cx);
    for (panel, hide, tool, key, divider) in PANELS {
        assert!(is_open(&w, panel));
        assert!(w.has(&format!("{tool}-on")) && w.has(divider));
        w.click(hide);
        assert!(!is_open(&w, panel), "{hide}");
        assert!(!w.has(hide) && !w.has(divider), "{divider} is gone");
        assert!(w.has(tool) && !w.has(&format!("{tool}-on")));
        w.click(tool);
        assert!(is_open(&w, panel) && w.has(hide), "{tool}");
        w.keys(key);
        assert!(!is_open(&w, panel), "{key}");
        w.keys(key);
        assert!(is_open(&w, panel));
    }
}

#[gpui::test]
fn the_toolbars_buttons_lie_at_its_two_ends(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let left = w.must("tool-left-panel");
    assert!(left.right() < w.must("tool-undo").left());
    let (bottom, right) = (w.must("tool-bottom-pane"), w.must("tool-right-panel"));
    assert!(w.must("palette-trigger").right() < bottom.left());
    assert!(bottom.right() < right.left());
}

#[gpui::test]
fn a_hidden_bottom_pane_gives_the_graph_the_whole_column(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let column = w.must("main");
    w.keys("ctrl-l");
    assert!(!w.has("bottom") && !w.has("stack-below") && !w.has("diff-code"));
    assert_eq!(w.must("stack-main"), column);
    // With every panel hidden the graph has the window between the bars.
    w.keys("ctrl-j");
    w.keys("ctrl-k");
    assert_eq!(w.must("graph-canvas").right(), px(1440.0));
    assert_eq!(w.must("stack-main").left(), px(0.0));
}

/// Ctrl+L works while a text is typed; L alone is a letter there and a step in time elsewhere.
#[gpui::test]
fn ctrl_l_hides_the_pane_also_while_typing_and_l_does_not(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("secondary-alt-f");
    assert!(filter_focused(&mut w));
    w.type_text("l");
    assert_eq!(w.st().filter, "l");
    assert!(w.st().bottom_open);
    w.keys("ctrl-l");
    assert!(!w.st().bottom_open);
    assert_eq!(w.st().filter, "l", "nothing is typed");
    assert!(filter_focused(&mut w), "and the field keeps the focus");
    w.keys("ctrl-l");
    w.keys("escape");
    let sel = w.st().sel.clone();
    w.keys("h");
    assert_ne!(w.st().sel, sel);
    w.keys("l");
    assert_eq!(w.st().sel, sel, "L went forward again");
    assert!(w.st().bottom_open);
}

#[gpui::test]
fn hiding_a_panel_with_the_focus_gives_it_back_to_the_window(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let window_focused = |w: &mut Win<'_>| {
        let view = w.view.clone();
        w.window.update(|window, cx| {
            gpui::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
        })
    };
    // The filter has it, and the panel is hidden with the key.
    w.keys("secondary-alt-f");
    assert!(filter_focused(&mut w) && !window_focused(&mut w));
    w.keys("ctrl-j");
    assert!(!filter_focused(&mut w) && window_focused(&mut w));
    w.keys("ctrl-j");
    assert!(w.st().left_open, "the keys keep working");
    // The hide button itself has it, and Enter hides the panel.
    let hide = w.must("icon-button-hide-bottom-pane").center();
    w.window
        .simulate_mouse_down(hide, MouseButton::Left, Modifiers::none());
    w.window
        .simulate_mouse_up(hide, MouseButton::Left, Modifiers::none());
    w.settle();
    assert!(!w.st().bottom_open && window_focused(&mut w));
    w.press("ctrl-l");
    assert!(w.st().bottom_open);
}

#[gpui::test]
fn the_right_panel_has_its_hide_button_in_every_mode(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let hide = "icon-button-hide-right-panel";
    let corner = |w: &mut Win<'_>| {
        let (panel, button) = (w.must("split-end"), w.must(hide));
        assert!(panel.right() - button.right() < px(16.0));
        assert!(button.top() - panel.top() < px(20.0));
    };
    assert!(w.has("working-changes"));
    corner(&mut w);
    w.keys("j");
    assert!(
        matches!(w.st().sel, Selection::Commit(_)),
        "a commit's details"
    );
    corner(&mut w);
    w.store.update(|s| {
        s.rp = RightPanelMode::PullRequest;
        true
    });
    w.settle();
    corner(&mut w);
    w.store.update(|s| {
        s.rp = RightPanelMode::Auto;
        true
    });
    w.store.start_conflict_rebase();
    w.settle();
    w.advance(1000);
    assert!(w.has("conflicted-files"));
    corner(&mut w);
    // And the merge tool has the bottom pane's.
    assert_eq!(w.st().bottom, BottomPane::Merge);
    w.click("icon-button-hide-bottom-pane");
    assert!(!w.st().bottom_open);
}

#[gpui::test]
fn picking_a_file_brings_the_pane_back_and_picking_a_commit_does_not(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-l");
    // The row of a changed file, left of its stage button.
    let file = w.must("icon-button-stage-src/graph/lanes.ts").center() - point(px(180.0), px(0.0));
    w.window.simulate_click(file, Modifiers::none());
    w.settle();
    assert!(w.has("diff-code"));
    assert_eq!(
        w.st().sel_file.as_ref().map(|f| f.p.clone()).as_deref(),
        Some("src/graph/lanes.ts")
    );
    w.keys("ctrl-l");
    w.keys("j");
    assert!(matches!(w.st().sel, Selection::Commit(_)));
    assert!(!w.st().bottom_open && !w.has("diff-code"));
    // The rebase stops at a conflict: the merge tool opens by itself.
    w.store.start_conflict_rebase();
    w.settle();
    w.advance(1000);
    assert!(w.has("merge-pane-cur"));
}

#[gpui::test]
fn the_dividers_resize_the_panels(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let widths = |w: &mut Win<'_>| {
        [
            w.must("split-start").size.width,
            w.must("split-end").size.width,
            w.must("stack-below").size.height,
        ]
    };
    let before = widths(&mut w);
    drag(&mut w, "divider-grip-left", 40.0, 0.0);
    drag(&mut w, "divider-grip-right", -60.0, 0.0);
    drag(&mut w, "divider-grip-bottom", 0.0, -50.0);
    let after = widths(&mut w);
    for (i, by) in [40.0, 60.0, 50.0].into_iter().enumerate() {
        let got = after[i] - before[i];
        assert!((got - px(by)).abs() < px(1.0), "{i}: {got}");
    }
    // Hidden and shown again, the panel has the same width.
    w.keys("ctrl-j");
    w.keys("ctrl-j");
    assert_eq!(widths(&mut w), after);
    let st = w.st();
    assert!(st.left_width.is_some() && st.right_width.is_some() && st.bottom_height.is_some());
}

/// The graph keeps its header, its months and two rows under the tallest pane.
#[gpui::test]
fn the_tallest_pane_leaves_the_graph_two_rows(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    drag(&mut w, "divider-grip-bottom", 0.0, -880.0);
    let area = w.must("graph-area");
    let least = gitaverse_ui_graph::least_height(w.st().zoom);
    assert_eq!(w.must("stack-main").size.height, least);
    for row in ["lane-row-0", "lane-row-1"] {
        assert!(w.must(row).bottom() <= area.bottom(), "{row}");
    }
}

/// Every control of the graph's header is inside it at the graph's least width.
#[gpui::test]
fn the_graphs_header_fits_its_least_width(cx: &mut TestAppContext) {
    let mut w = open_sized(cx, None, 1100.0);
    for panel in [Panel::Left, Panel::Right] {
        w.store.set_panel_size(panel, Some(480.0));
    }
    w.settle();
    let head = w.must("stack-main");
    assert_eq!(head.size.width, px(360.0));
    let inside = |b: Bounds<Pixels>| b.left() >= head.left() && b.right() <= head.right();
    for control in [
        "search-box",
        "chip-focus-head",
        "seg-size-lines",
        "seg-size-uniform",
        "zoom-out",
        "zoom-in",
        "button-load-older-head",
    ] {
        assert!(inside(w.must(control)), "{control}");
    }
    // While the search is typed in, the star sizes make room for it.
    let narrow = w.must("search-box").size.width;
    w.click("search-box");
    w.keys("ctrl-f");
    assert!(!w.has("seg-size-lines"));
    assert!(w.must("search-box").size.width > narrow + px(50.0));
    w.type_text("rank");
    assert_eq!(w.st().search, "rank");
    w.keys("escape");
    assert!(w.has("seg-size-lines"));
}

#[gpui::test]
fn the_toolbar_shows_every_button_in_narrow_and_wide_windows(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    for width in [960.0, 1100.0, 1240.0, 1241.0, 1512.0] {
        w.window.simulate_resize(size(px(width), px(800.0)));
        w.settle();
        let last = w.must("tool-right-panel");
        assert!(last.right() <= px(width), "{width}: {last:?}");
        assert!(w.must("palette-trigger").right() <= w.must("tool-bottom-pane").left());
    }
}

// ------------------------------------------------------------------ Architecture

#[gpui::test]
fn architecture_shares_the_widths_and_keeps_its_own_outline(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    drag(&mut w, "divider-grip-left", 44.0, 0.0);
    let left = w.must("split-start").size.width;
    w.click("tool-architecture");
    // The outline is closed as Architecture opens, whatever the graph's left panel does.
    assert!(!w.has("arch-outline") && !w.has("tool-left-panel-on"));
    w.click("tool-left-panel");
    assert!(w.has("arch-outline") && w.has("tool-left-panel-on"));
    assert_eq!(w.must("split-start").size.width, left);
    // A width chosen here is the graph's too.
    drag(&mut w, "divider-grip-right", -70.0, 0.0);
    let right = w.must("split-end").size.width;
    w.click("icon-button-hide-left-panel");
    assert!(!w.has("arch-outline"));
    w.click("tool-architecture");
    assert!(w.st().left_open && w.has("left-tree"), "its own state");
    assert_eq!(w.must("split-end").size.width, right);
    assert_eq!(w.must("split-start").size.width, left);
}

#[gpui::test]
fn architecture_has_no_bottom_pane_to_show(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-l");
    w.click("tool-architecture");
    w.click("tool-bottom-pane");
    w.keys("ctrl-l");
    assert!(!w.st().bottom_open, "neither the button nor the key acts");
    assert!(!w.has("tool-bottom-pane-on") && !w.has("divider-bottom"));
    // The details hide and show as the right panel.
    w.click("icon-button-hide-right-panel");
    assert!(!w.has("arch-details"));
    w.keys("ctrl-k");
    assert!(w.has("arch-details"));
}

// ------------------------------------------------------------------ the other tabs

#[gpui::test]
fn tabs_without_the_panels_have_no_buttons_for_them(cx: &mut TestAppContext) {
    const NOTES: &str = "/home/ana/notes";
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.launch = vec![NOTES.to_owned()];
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    }
    let mut w = real(cx, bridge);
    let none = |w: &mut Win<'_>, tab: &str| {
        for (_, _, tool, _, divider) in PANELS {
            assert!(!w.has(tool) && !w.has(divider), "{tab}: {tool}");
        }
    };
    assert_eq!(w.st().active_tab().map(|t| t.kind), Some(TabKind::Folder));
    none(&mut w, "a folder");
    w.store.open_demo();
    w.settle();
    assert!(w.has("tool-left-panel"));
    w.click("tool-imagination");
    none(&mut w, "Imagination");
    let before = (w.st().left_open, w.st().bottom_open, w.st().right_open);
    for key in ["ctrl-j", "ctrl-k", "ctrl-l"] {
        w.keys(key);
    }
    let after = (w.st().left_open, w.st().bottom_open, w.st().right_open);
    assert_eq!(before, after);
}

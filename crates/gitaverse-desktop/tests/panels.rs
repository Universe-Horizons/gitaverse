//! The panels around the graph in the window (Rust addition, F-031): hiding and showing the
//! left panel, the bottom pane and the right panel with their buttons, the toolbar and the
//! keys, their dividers, what brings the bottom pane back, and the same panels in Architecture.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_model::demo::short_sha;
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

/// Ctrl+L works while a text is typed; L alone is a letter there and goes to the lane on the right
/// elsewhere.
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
    let commit = |id: &str| Selection::Commit(id.to_owned());
    w.keys("h");
    assert_eq!(w.st().sel, commit("c24"), "main, on the left");
    w.keys("l");
    assert_eq!(w.st().sel, commit("c22"), "L went back to develop");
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
    // A click on the hide button gives it to the button that disappears.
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
    // In the corner, and level with what stands first in the panel.
    let corner = |w: &mut Win<'_>, first: &str| {
        let (panel, button) = (w.must("split-end"), w.must(hide));
        assert!(panel.right() - button.right() < px(16.0));
        assert!(button.top() - panel.top() < px(20.0));
        let off = button.center().y - w.must(first).center().y;
        assert!(off.abs() <= px(1.0), "{first}: {off}");
    };
    corner(&mut w, "working-changes");
    let filter = w.must("left-filter").center().y;
    let left = w.must("icon-button-hide-left-panel").center().y;
    assert!((left - filter).abs() <= px(1.0));
    w.keys("j");
    let Selection::Commit(id) = w.st().sel.clone() else {
        panic!("a commit's details");
    };
    corner(&mut w, &format!("copy-sha:{}", short_sha(&id)));
    w.store.update(|s| {
        s.rp = RightPanelMode::PullRequest;
        true
    });
    w.settle();
    corner(&mut w, "icon-button-close-pr");
    w.store.update(|s| {
        s.rp = RightPanelMode::Auto;
        true
    });
    w.store.start_conflict_rebase();
    w.settle();
    w.advance(1000);
    corner(&mut w, "conflicted-files");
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

/// Two versions side by side need more than what the graph leaves in a low window, until someone
/// chooses a height.
#[gpui::test]
fn the_merge_tool_gets_room_in_a_low_window(cx: &mut TestAppContext) {
    let mut w = open_sized(cx, None, 960.0);
    w.window.simulate_resize(size(px(960.0), px(700.0)));
    w.settle();
    let below = |w: &mut Win<'_>| w.must("stack-below").size.height;
    let diff = below(&mut w);
    assert!(diff < px(260.0));
    w.store.start_conflict_rebase();
    w.settle();
    w.advance(1000);
    assert!(w.has("merge-pane-cur"));
    let merge = below(&mut w);
    let least = gitaverse_ui_graph::least_height(w.st().zoom);
    let graph = w.must("stack-main").size.height;
    assert!(graph >= least);
    assert!(
        merge >= px(260.0) || graph == least,
        "{merge} below {graph}"
    );
    assert!(merge > diff);
    w.store.set_panel_size(Panel::Bottom, Some(150.0));
    w.settle();
    assert_eq!(below(&mut w), px(150.0));
}

/// Hide the pane to see more of the history, pick a commit far down, open its file: the pane that
/// comes back does not cover the commit.
#[gpui::test]
fn the_selected_row_stays_in_view_when_the_pane_comes_back(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.store.set_panel_size(Panel::Bottom, Some(640.0));
    w.keys("ctrl-l");
    let row = "row-c5";
    w.scroll_rows_to(row);
    w.click(row);
    assert!(matches!(w.st().sel, Selection::Commit(_)));
    let seen = |w: &mut Win<'_>| {
        let (row, area) = (w.must(row), w.must("graph-canvas"));
        row.top() >= area.top() && row.bottom() <= area.bottom()
    };
    assert!(seen(&mut w));
    let file = w.st().sel_file.clone().expect("the commit's first file");
    w.click(&format!("tree-c:{}", file.p));
    assert!(w.has("diff-code"));
    let area = w.must("graph-area").size.height;
    assert!(area < px(200.0), "too low for every row: {area}");
    assert!(seen(&mut w), "the pane came back");
    w.keys("ctrl-l");
    w.keys("ctrl-l");
    assert!(seen(&mut w), "and with its key");
    w.keys("ctrl-l");
    w.store.set_panel_size(Panel::Bottom, Some(200.0));
    w.keys("ctrl-l");
    assert!(seen(&mut w));
    drag(&mut w, "divider-grip-bottom", 0.0, -440.0);
    assert!(seen(&mut w), "and under a divider dragged up");
}

/// The graph's scrollbar is at the right divider: pressing the bar's outer edge scrolls.
#[gpui::test]
fn the_right_divider_leaves_the_scrollbar_free(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.store.set_panel_size(Panel::Bottom, Some(640.0));
    w.settle();
    let bar = w.must("rows-scrollbar");
    let edge = point(bar.right() - px(3.5), bar.top() + px(4.0));
    let to = edge + point(px(-20.0), px(40.0));
    let top = w.must("row-wip").top();
    w.window
        .simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
    w.settle();
    w.window
        .simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    w.window
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    w.settle();
    assert!(
        !w.has("row-wip") || w.must("row-wip").top() < top,
        "the rows scrolled"
    );
    assert_eq!(w.st().right_width, None);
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

/// The graph keeps its header, the line of titles and four rows under the tallest pane.
#[gpui::test]
fn the_tallest_pane_leaves_the_graph_four_rows(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    drag(&mut w, "divider-grip-bottom", 0.0, -880.0);
    let area = w.must("graph-area");
    let least = gitaverse_ui_graph::least_height(w.st().zoom);
    assert_eq!(w.must("stack-main").size.height, least);
    let rows = area.size.height / w.must("row-wip").size.height;
    assert!((4.0..5.0).contains(&rows), "{rows}");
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

/// The header shows how much is loaded from a width on, and then all of it: the search box is
/// what gets narrower.
#[gpui::test]
fn the_loaded_count_is_whole_or_not_there(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let mut shown = Vec::new();
    for width in (1400..=2100).step_by(10) {
        w.window.simulate_resize(size(
            px(f32::from(i16::try_from(width).unwrap())),
            px(800.0),
        ));
        w.settle();
        if w.has("loaded-count") {
            let count = w.must("loaded-count");
            assert!(
                count.right() <= w.must("button-load-older-head").left(),
                "{width}"
            );
            assert!(count.left() >= w.must("zoom-in").right(), "{width}");
            shown.push(count.size.width);
        }
    }
    assert!(shown.len() > 20, "{}", shown.len());
    assert!(shown.iter().all(|width| *width == shown[0]), "{shown:?}");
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

/// In a window a bit wider than a narrow one only Undo, Redo and Terminal are icons.
#[gpui::test]
fn the_toolbar_keeps_its_words_in_a_window_of_1280(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let mut widths = |width: f32| {
        w.window.simulate_resize(size(px(width), px(800.0)));
        w.settle();
        [
            "tool-undo",
            "tool-terminal",
            "tool-fetch",
            "tool-architecture",
        ]
        .map(|b| w.must(b).size.width)
    };
    let (narrow, middle, wide) = (widths(1240.0), widths(1280.0), widths(1512.0));
    assert_eq!(middle[..2], narrow[..2], "icons");
    assert!(middle[2] > narrow[2] && middle[3] > narrow[3], "words");
    assert!(wide[0] > middle[0] && wide[1] > middle[1]);
    assert_eq!(wide[2..], middle[2..]);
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

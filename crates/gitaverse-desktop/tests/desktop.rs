//! What the window itself does (TS `App.tsx` and `electron/main.ts`), beyond the cases of
//! `App.test.tsx`: narrow windows, start-up with a bridge (recent list, command-line folders),
//! folders dropped on the window, Ctrl+O, closing menus on a click, keys typed into fields,
//! Ctrl+Alt+F, the theme and the bottom pane.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::path::PathBuf;

use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{BottomPane, Selection, TabKind, ThemeKind};
use gitaverse_ui_theme::theme;
use gpui::{ExternalPaths, FileDropEvent, Modifiers, MouseButton, TestAppContext, point, px};

use support::{WIDTH, Win, demo, open_sized, real};

/// Whether the left panel's branch filter has focus.
fn filter_focused(w: &mut Win<'_>) -> bool {
    let left = w.view.read_with(w.window, |v, _| v.left_panel().clone());
    let input = left.read_with(w.window, |l, _| l.filter_input().clone());
    w.is_focused(&input)
}

/// Drags `paths` from the file manager onto the middle of the window and drops them.
fn drop_paths(w: &mut Win<'_>, paths: &[&str]) {
    let position = point(px(WIDTH / 2.0), px(400.0));
    let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    w.window.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(paths.into()),
    });
    w.settle();
    w.window.simulate_event(FileDropEvent::Pending { position });
    w.settle();
    w.window.simulate_event(FileDropEvent::Submit { position });
    w.settle();
}

#[gpui::test]
fn the_left_panel_starts_collapsed_on_narrow_windows(cx: &mut TestAppContext) {
    let mut w = open_sized(cx, None, 1000.0);
    assert!(!w.st().left_open);
    assert!(!w.has("left-tree"));
    assert!(w.st().right_open);
}

#[gpui::test]
fn the_left_panel_stays_open_on_wide_windows(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert!(w.st().left_open);
    assert!(w.has("left-tree"));
}

#[gpui::test]
fn the_desktop_app_starts_with_the_recent_list_then_the_command_line_folders(
    cx: &mut TestAppContext,
) {
    let bridge = FakeBridge::new();
    bridge.lock().launch = vec!["/home/ana/code/shop".to_owned()];
    let mut w = real(cx, bridge);
    let fake = w.bridge().lock();
    assert_eq!(fake.recents_calls, 2, "at start-up and after opening");
    assert_eq!(fake.launch_paths_calls, 1);
    assert_eq!(fake.opened, ["/home/ana/code/shop"]);
    drop(fake);
    let st = w.st();
    assert_eq!(st.tabs.len(), 1, "the repository replaced the start tab");
    assert_eq!(st.active_tab().map(|t| t.kind), Some(TabKind::Repo));
    assert!(st.recents.is_some());
    assert!(!w.has("start-screen"));
    assert!(w.has("graph-canvas"));
}

#[gpui::test]
fn without_folders_the_desktop_app_shows_the_start_screen_and_the_demo(cx: &mut TestAppContext) {
    let mut w = real(cx, FakeBridge::new());
    assert_eq!(w.st().active_tab().map(|t| t.kind), Some(TabKind::Start));
    assert!(w.has("start-screen"));
    // The demo is one click away (TS "the demo is still one click away").
    w.click("repo-row-demo");
    assert_eq!(
        w.st().active_tab().map(|t| t.name.clone()).as_deref(),
        Some("gitaverse-demo")
    );
    assert!(!w.has("start-screen"));
    assert!(w.has("graph-canvas"));
}

#[gpui::test]
fn the_window_keeps_the_keyboard_when_the_focused_screen_closes(cx: &mut TestAppContext) {
    // The start screen's search has focus; opening the demo removes it.
    let mut w = real(cx, FakeBridge::new());
    w.click("repo-row-demo");
    assert!(!w.has("start-screen"));
    w.keys("ctrl-p");
    assert!(w.st().palette, "Ctrl+P reached the window");
    w.keys("escape");
    assert!(!w.st().palette);
    w.keys("ctrl-/");
    assert!(w.has("dialog-keys"));
}

/// Keyboard order on the start screen: after the title bar's stops, Tab reaches the screen's
/// cards and search, not invisible stops behind the opaque screen (the toolbar, panels and
/// graph it covers are not drawn while a start or loading tab is shown).
#[gpui::test]
fn tab_on_the_start_screen_skips_what_the_screen_covers(cx: &mut TestAppContext) {
    let mut w = real(cx, FakeBridge::new());
    assert!(w.has("start-screen"));
    for covered in [
        "palette-trigger",
        "graph-canvas",
        "left-tree",
        "right-panel",
    ] {
        assert!(
            !w.has(covered),
            "{covered} is not drawn under the start screen"
        );
    }
    let overlays = w.view.read_with(w.window, |v, _| v.overlays().clone());
    let start = overlays.read_with(w.window, |o, _| o.start_screen().clone());
    let search = start.read_with(w.window, |s, _| s.search_input().clone());
    // From the window itself (nothing focused inside it), Tab by Tab.
    let root = w.view.read_with(w.window, gpui::Focusable::focus_handle);
    w.window.update(|window, cx| window.focus(&root, cx));
    w.settle();
    let mut presses = 0;
    while !w.is_focused(&search) {
        presses += 1;
        assert!(presses <= 12, "the start search is never reached by Tab");
        w.keys("tab");
    }
    // Title bar (start tab, its close button, New tab, profile), the four cards, the search.
    assert!(presses <= 9, "{presses} presses");
    // Opening the demo brings the covered views back.
    w.click("repo-row-demo");
    assert!(w.has("palette-trigger") && w.has("graph-canvas"));
}

/// TS `.graph-area { max-height: 62% }` of `.main`, a little more here: the graph's line of
/// titles and its rows (not its header) take 65 % of the main column when the history is taller
/// than that, and only the height of the rows when they are fewer: the bottom pane has the rest.
#[gpui::test]
fn the_graph_area_takes_65_percent_of_the_main_column(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let main = w.must("main");
    // The lane of HEAD alone is a few rows.
    let head = w.st().head;
    w.store.toggle_solo(head);
    w.settle();
    let rows = w.must("graph-area").size.height;
    assert!(rows < main.size.height * 0.6, "they all fit: {rows}");
    w.store.toggle_solo(head);
    w.settle();
    let area = w.must("graph-area");
    let titles = w.must("graph-titles").size.height;
    let expected = f32::from(main.size.height) * 0.65;
    assert!(
        (f32::from(area.size.height + titles) - expected).abs() <= 1.0,
        "graph area {:?}, main {:?}",
        area.size,
        main.size
    );
    // The header sits above it, inside the column.
    assert!(area.top() > main.top());
}

#[gpui::test]
fn the_demo_opened_from_the_start_screen_selects_stars(cx: &mut TestAppContext) {
    let mut w = real(cx, FakeBridge::new());
    w.click("repo-row-demo");
    // As a user does: the pointer rests on the star (its tooltip shows), then clicks.
    let star = w.must("star-c24").center();
    w.window.simulate_mouse_move(star, None, Modifiers::none());
    w.window
        .executor()
        .advance_clock(std::time::Duration::from_millis(600));
    w.settle();
    // A frame is drawn between the press and the release, as on a real display.
    w.window
        .simulate_mouse_down(star, MouseButton::Left, Modifiers::none());
    w.settle();
    w.window
        .simulate_mouse_up(star, MouseButton::Left, Modifiers::none());
    w.settle();
    assert_eq!(w.st().sel, Selection::Commit("c24".to_owned()));
    assert!(w.has("commit-title:Update Electron to 38"));
}

#[gpui::test]
fn folders_dropped_on_the_window_open_as_tabs(cx: &mut TestAppContext) {
    let mut w = real(cx, FakeBridge::new());
    drop_paths(&mut w, &["/home/ana/code/shop", "/home/ana/code/shop"]);
    assert_eq!(
        w.bridge().lock().opened,
        ["/home/ana/code/shop"],
        "a folder already open switches to its tab"
    );
    let st = w.st();
    assert_eq!(st.tabs.len(), 1);
    assert_eq!(
        st.active_tab().and_then(|t| t.path.clone()).as_deref(),
        Some("/home/ana/code/shop")
    );
}

#[gpui::test]
fn branches_dragged_onto_branches_still_reach_them_while_folders_can_be_dropped(
    cx: &mut TestAppContext,
) {
    let mut w = real(cx, FakeBridge::new());
    let opening = w.store.open_repository("/home/ana/code/shop");
    w.store.spawn(opening);
    w.settle();
    let names: Vec<String> = w.st().lanes.iter().map(|l| l.name.clone()).collect();
    let from = w.must(&format!("branch-{}", names[1])).center();
    let to = w.must(&format!("branch-{}", names[0])).center();
    w.window
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for k in 1..=8_u8 {
        let at = from + (to - from) * (f32::from(k) / 8.0);
        w.window
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        w.settle();
    }
    assert_eq!(w.st().drag_over, Some(0));
    w.window
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    w.settle();
    let drop = w.st().drop.clone().expect("the drop menu opens");
    assert_eq!((drop.src, drop.dst), (1, 0));
    assert!(w.has("drop-menu"));
    assert!(w.bridge().lock().opened.len() == 1, "no folder was opened");
}

#[gpui::test]
fn the_demo_ignores_dropped_folders(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let before = w.st().tabs.clone();
    drop_paths(&mut w, &["/home/ana/code/shop"]);
    assert_eq!(w.st().tabs, before);
    assert_eq!(w.toasts(), Vec::<String>::new());
}

#[gpui::test]
fn ctrl_o_asks_for_a_folder_and_opens_it(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().folder = Some("/home/ana/code/shop".to_owned());
    let mut w = real(cx, bridge);
    w.keys("ctrl-o");
    assert_eq!(w.bridge().lock().pick_folder_calls, 1);
    assert_eq!(w.bridge().lock().opened, ["/home/ana/code/shop"]);
    assert_eq!(w.st().active_tab().map(|t| t.kind), Some(TabKind::Repo));
}

#[gpui::test]
fn a_click_anywhere_closes_the_menus(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.click("pull-options");
    assert!(w.st().pull_menu);
    assert!(w.has("pull-menu"));
    // A click on the status bar, away from the menu.
    w.window
        .simulate_click(point(px(700.0), px(890.0)), Modifiers::none());
    w.settle();
    assert!(!w.st().pull_menu);
    assert!(!w.has("pull-menu"));
}

#[gpui::test]
fn keys_typed_into_a_field_are_text_until_escape(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("secondary-alt-f");
    assert!(filter_focused(&mut w));
    let lane = w.st().head;
    let sel = w.st().sel.clone();
    w.type_text("j");
    assert_eq!(w.st().filter, "j");
    assert_eq!((w.st().head, w.st().sel.clone()), (lane, sel.clone()));
    // Ctrl shortcuts still work while typing.
    w.keys("ctrl-k");
    assert!(!w.st().right_open);
    w.keys("ctrl-k");
    // Escape leaves the field (TS `blur`); then J moves through the lanes.
    w.keys("escape");
    assert!(!filter_focused(&mut w));
    w.keys("ctrl-a");
    w.keys("j");
    assert_eq!(w.st().filter, "j", "the key no longer reaches the field");
    assert_ne!(w.st().sel, sel, "J selected the next lane's head");
}

/// Rust addition: Go to branch works from anywhere, even with the focus in a text field.
#[gpui::test]
fn ctrl_g_from_a_field_goes_to_a_branch(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("secondary-alt-f");
    assert!(filter_focused(&mut w));
    let before = w.st().sel.clone();
    w.keys("ctrl-g");
    assert!(w.st().palette);
    assert!(w.has("palette"));
    w.type_text("oauth");
    w.keys("enter");
    let st = w.st();
    assert!(!st.palette);
    assert_ne!(st.sel, before);
    let lane = st
        .sel
        .commit_id()
        .and_then(|id| st.commit(id))
        .map(|c| c.lane);
    assert_eq!(lane, Some(gitaverse_ui_model::demo::lane::OAUTH));
}

/// Rust addition: the focused row "Load older commits" takes Enter itself; the window's Enter does
/// not commit the working changes too.
#[gpui::test]
fn enter_on_the_row_that_loads_older_commits_does_not_commit(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.store.select_wip();
    w.scroll_rows_to("load-older");
    // The graph, then the row in it.
    let graph = w
        .view
        .read_with(w.window, |v, _| v.universe().clone())
        .read_with(w.window, gpui::Focusable::focus_handle);
    w.window.update(|window, cx| window.focus(&graph, cx));
    w.keys("tab");
    let (loaded, toasts) = (w.st().loaded, w.toasts());
    w.press("enter");
    w.advance(2000);
    let st = w.st();
    assert!(st.hook.is_none(), "no commit started");
    assert!(st.loaded > loaded, "older commits came");
    assert!(
        !w.toasts()
            .iter()
            .any(|t| !toasts.contains(t) && t.to_lowercase().contains("commit message")),
        "{:?}",
        w.toasts()
    );
}

#[gpui::test]
fn ctrl_alt_f_shows_and_focuses_the_branch_filter(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-j");
    assert!(!w.st().left_open);
    w.keys("secondary-alt-f");
    assert!(w.st().left_open);
    assert!(w.has("left-filter"));
    assert!(filter_focused(&mut w));
}

#[gpui::test]
fn the_window_takes_the_theme_of_the_state(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-p");
    assert!(w.st().palette);
    w.type_text("high contrast");
    w.keys("enter");
    assert!(!w.st().palette);
    assert_eq!(w.st().theme, ThemeKind::HighContrast);
    assert_eq!(
        w.window.update(|_, cx| theme(cx).kind),
        ThemeKind::HighContrast
    );
    w.click("link-theme");
    assert_eq!(w.window.update(|_, cx| theme(cx).kind), w.st().theme);
}

#[gpui::test]
fn the_bottom_pane_shows_the_merge_tool_only_during_a_rebase(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert!(w.has("diff-code"));
    // `bottom` set to the merge tool without a stopped rebase shows neither view (TS `null`).
    w.store.update(|s| {
        s.bottom = BottomPane::Merge;
        true
    });
    w.settle();
    assert!(!w.has("diff-code") && !w.has("merge-pane-cur"));
    // Escape goes back to the diff.
    w.keys("escape");
    assert_eq!(w.st().bottom, BottomPane::Diff);
    assert!(w.has("diff-code"));
}

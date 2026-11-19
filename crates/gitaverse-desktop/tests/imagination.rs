//! Imagination in the whole window (Rust addition): its tab opens from the toolbar, the
//! palette and Ctrl+Shift+D, opening it again focuses it, the demo's sketchbook lives in
//! memory, and the canvas keys act only while the Imagination tab has focus.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_imagination::editor::Tool;
use gitaverse_ui_imagination::model::BrushKind;
use gitaverse_ui_model::TabKind;
use gpui::{Focusable as _, TestAppContext};

use support::{Win, demo};

const DEMO_TAB: &str = "imagination:demo";

fn active_kind(w: &Win<'_>) -> Option<TabKind> {
    w.st().active_tab().map(|t| t.kind)
}

fn tool(w: &mut Win<'_>) -> Option<Tool> {
    let view = w
        .view
        .read_with(w.window, |v, _| v.imagination_view(DEMO_TAB).cloned())?;
    view.read_with(w.window, |v, _| {
        v.editor().map(gitaverse_ui_imagination::Editor::tool)
    })
}

#[gpui::test]
fn the_toolbar_opens_the_demo_sketchbook_in_its_own_tab(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert!(w.has("tool-imagination"));
    w.click("tool-imagination");
    let st = w.st();
    let tab = st.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Imagination);
    assert_eq!(tab.name, "gitaverse-demo · Imagination");
    // The sketchbook replaces the repository's toolbar, panels and status bar.
    assert!(w.has("imagination"));
    assert!(!w.has("tool-imagination"));
    assert!(!w.has("left-tree"));
    // The demo's drawings, seeded in memory.
    assert!(w.has("open-Moon base"));
    assert!(w.has("open-Universe/Lanes and stars"));
    // The view has focus, so its keys reach it first.
    let view = w
        .view
        .read_with(w.window, |v, _| v.imagination_view(DEMO_TAB).cloned())
        .unwrap();
    let focused = w
        .window
        .update(|window, cx| view.focus_handle(cx).contains_focused(window, cx));
    assert!(focused);
}

#[gpui::test]
fn opening_imagination_again_focuses_the_existing_tab(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let tabs = w.st().tabs.len();
    w.keys("ctrl-shift-d");
    assert_eq!(active_kind(&w), Some(TabKind::Imagination));
    assert_eq!(w.st().tabs.len(), tabs + 1);
    w.keys("ctrl-1");
    assert_eq!(active_kind(&w), Some(TabKind::Repo));
    w.keys("ctrl-shift-d");
    assert_eq!(active_kind(&w), Some(TabKind::Imagination));
    assert_eq!(w.st().tabs.len(), tabs + 1);
    // From the command palette too.
    w.keys("ctrl-1");
    let open = w
        .store
        .palette_items()
        .into_iter()
        .find(|i| i.label == "Open Imagination")
        .unwrap();
    w.store.run_palette_item(&open);
    w.settle();
    assert_eq!(active_kind(&w), Some(TabKind::Imagination));
    assert_eq!(w.st().tabs.len(), tabs + 1);
    assert_eq!(w.view.read_with(w.window, |v, _| v.imagination_views()), 1);
}

#[gpui::test]
fn canvas_keys_act_only_while_the_imagination_tab_has_focus(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-shift-d");
    w.click("open-Moon base");
    assert_eq!(tool(&mut w), Some(Tool::Brush(BrushKind::Ink)));
    w.keys("e");
    assert_eq!(tool(&mut w), Some(Tool::Brush(BrushKind::Eraser)));
    // Repository shortcuts do nothing on the sketchbook.
    let left = w.st().left_open;
    w.keys("ctrl-j");
    assert_eq!(w.st().left_open, left);
    // On the repository tab the canvas keys are the repository's again.
    w.keys("ctrl-1");
    assert_eq!(active_kind(&w), Some(TabKind::Repo));
    let lane = w.st().sel.clone();
    w.keys("p");
    w.keys("j");
    assert_eq!(tool(&mut w), Some(Tool::Brush(BrushKind::Eraser)));
    assert_ne!(w.st().sel, lane, "J moved to the lane below");
    // Back on the sketchbook (Ctrl+<its number>), its keys work at once.
    let i = w
        .st()
        .tabs
        .iter()
        .position(|t| t.kind == TabKind::Imagination)
        .unwrap();
    w.keys(&format!("ctrl-{}", i + 1));
    assert_eq!(active_kind(&w), Some(TabKind::Imagination));
    w.keys("m");
    assert_eq!(tool(&mut w), Some(Tool::Brush(BrushKind::Marker)));
}

#[gpui::test]
fn closing_the_imagination_tab_drops_its_view(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert_eq!(w.view.read_with(w.window, |v, _| v.imagination_views()), 0);
    w.keys("ctrl-shift-d");
    assert_eq!(w.view.read_with(w.window, |v, _| v.imagination_views()), 1);
    let i = w.st().active;
    w.store.close_tab(i);
    w.settle();
    assert_ne!(active_kind(&w), Some(TabKind::Imagination));
    assert_eq!(w.view.read_with(w.window, |v, _| v.imagination_views()), 0);
}

/// "Open in Imagination" in the diff pane opens the sketchbook's tab with the drawing in its
/// editor, and the demo's sketchbook has its made-up history.
#[gpui::test]
fn open_in_imagination_opens_the_drawing_in_its_tab(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.store
        .open_imagination_drawing(gitaverse_ui_imagination::demo::LANES_PATH);
    w.settle();
    assert_eq!(active_kind(&w), Some(TabKind::Imagination));
    let view = w
        .view
        .read_with(w.window, |v, _| v.imagination_view(DEMO_TAB).cloned())
        .unwrap();
    let opened = view.read_with(w.window, |v, _| v.open_drawing().cloned());
    assert_eq!(
        opened,
        Some(gitaverse_ui_imagination::storage::DrawingRef::in_idea(
            "Universe",
            "Lanes and stars"
        ))
    );
    assert!(w.st().imagination_open.is_none(), "the request was taken");
    w.keys("h");
    let versions = view.read_with(w.window, |v, _| v.history_versions().len());
    assert_eq!(versions, 4);
    assert!(w.has("history-entry-0"));
}

/// Ctrl+Enter adds a page and Page Up / Page Down move between pages while the Imagination
/// tab has focus (Ctrl+Enter commits only on a repository tab).
#[gpui::test]
fn page_keys_switch_pages_while_the_tab_has_focus(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-shift-d");
    w.click("open-Moon base");
    let view = w
        .view
        .read_with(w.window, |v, _| v.imagination_view(DEMO_TAB).cloned())
        .unwrap();
    let page = |w: &mut Win<'_>| {
        view.read_with(w.window, |v, _| {
            v.editor().map(|e| (e.page(), e.page_count()))
        })
    };
    assert_eq!(page(&mut w), Some((0, 1)));
    w.keys("ctrl-enter");
    assert_eq!(page(&mut w), Some((1, 2)));
    w.keys("pageup");
    assert_eq!(page(&mut w), Some((0, 2)));
    w.keys("pagedown");
    assert_eq!(page(&mut w), Some((1, 2)));
}

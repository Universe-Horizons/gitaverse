//! Imagination in the whole window (Rust addition): its tab opens from the toolbar, the
//! palette and Ctrl+Shift+D, opening it again focuses it, the demo's sketchbook lives in
//! memory, and the canvas keys act only while the Imagination tab has focus.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_imagination::editor::Tool;
use gitaverse_ui_imagination::model::BrushKind;
use gitaverse_ui_model::TabKind;
use gpui::{Focusable as _, TestAppContext, px, size};

use support::{Win, demo, open_with};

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

/// Rust addition (F-020): a reopened Imagination tab shows its drawing at its page with its
/// zoom, rotation and pan.
#[gpui::test]
fn a_restored_imagination_tab_reopens_its_drawing_at_its_page(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use gitaverse_ui_imagination::model::Notebook;
    use gitaverse_ui_imagination::storage::{DrawingRef, Library};
    use gitaverse_ui_model::imagination::MemoryImaginationFs;
    use gitaverse_ui_model::test_support::FakeBridge;
    use gitaverse_ui_model::{
        ImaginationTabState, SessionLayout, SessionState, SessionTab, SessionTabKind,
    };

    const ART: &str = "/home/ana/art";
    let files = MemoryImaginationFs::new();
    let library = Library::new(ART, Arc::new(files.clone()));
    let mut notebook = Notebook::new(320, 240);
    let page = notebook.blank_page();
    notebook.pages.push(page);
    // The files are in memory: the future is ready at once.
    let create = std::pin::pin!(library.create_drawing(None, "Moon", &notebook));
    let std::task::Poll::Ready(moon) = Future::poll(
        create,
        &mut std::task::Context::from_waker(std::task::Waker::noop()),
    ) else {
        panic!("the in-memory files answer at once");
    };
    let moon = moon.unwrap();
    let saved = ImaginationTabState {
        drawing: Some(moon.repo_path()),
        page: 1,
        zoom: Some(2.0),
        rotation: 0.25,
        pan: (15.0, -5.0),
    };
    let mut sketch = SessionTab::new(SessionTabKind::Imagination, Some(ART));
    sketch.imagination = Some(saved.clone());
    let bridge = FakeBridge::new();
    bridge.lock().session = Some(SessionState {
        tabs: vec![sketch],
        active: Some(0),
        layout: SessionLayout::default(),
        window: None,
    });
    let mut w = open_with(cx, Some(bridge), support::WIDTH, files);
    w.settle();
    assert_eq!(active_kind(&w), Some(TabKind::Imagination));
    let id = format!("imagination:{ART}");
    let view = w
        .view
        .read_with(w.window, |v, _| v.imagination_view(&id).cloned())
        .expect("the restored tab's view");
    let (open, page, zoom, rotation, pan) = view.read_with(w.window, |v, _| {
        let e = v.editor().expect("the drawing is open");
        (
            v.open_drawing().cloned(),
            e.page(),
            e.view.zoom,
            e.view.rotation,
            e.view.pan,
        )
    });
    assert_eq!(open, Some(DrawingRef::loose("Moon")));
    assert_eq!((page, zoom, rotation, pan), (1, 2.0, 0.25, (15.0, -5.0)));
    assert_eq!(w.store.tab_view(&id), Some(saved));
}

/// Rust addition (F-020): what an Imagination tab shows reaches the store for the saved
/// session.
#[gpui::test]
fn imagination_view_changes_reach_the_store(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-shift-d");
    assert_eq!(w.store.tab_view(DEMO_TAB).and_then(|v| v.drawing), None);
    w.click("open-Moon base");
    w.settle();
    let state = w.store.tab_view(DEMO_TAB).expect("the view was reported");
    assert!(
        state
            .drawing
            .as_deref()
            .is_some_and(|d| d.contains("Moon base")),
        "{state:?}"
    );
    assert_eq!(state.page, 0);
    assert!(state.zoom.is_some());
    // Closing the tab forgets it: reopening starts in the gallery.
    let i = w.st().active;
    w.store.close_tab(i);
    w.settle();
    assert_eq!(w.store.tab_view(DEMO_TAB), None);
}

/// Rust addition: in the app's smallest window the canvas is lower than the Pen popover wants
/// to be (474 px under the tab strip, the top bar and above the page bar). The popover then
/// ends inside the canvas, with its foot ("Fit to my hand", Reset) in sight.
#[gpui::test]
fn the_pen_popover_keeps_its_actions_in_sight_in_the_smallest_window(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-shift-d");
    w.click("open-Moon base");
    let (width, height) = gitaverse_desktop::WINDOW_MIN_SIZE;
    w.window.simulate_resize(size(px(width), px(height)));
    w.settle();
    w.click("chip-pen-settings");
    let canvas = w.bounds("imagination-canvas").expect("the canvas");
    let popover = w.bounds("pen-popover").expect("the Pen popover");
    assert!(canvas.size.height < px(500.0), "{canvas:?}");
    // Capped at the canvas less its 8 px margin.
    assert_eq!(popover.top(), canvas.top() + px(8.0));
    assert_eq!(popover.bottom(), canvas.bottom() - px(8.0));
    for id in ["pen-fit-status", "button-pen-fit", "button-pen-reset"] {
        let b = w.bounds(id).unwrap_or_else(|| panic!("no element {id}"));
        assert!(
            b.top() > popover.top() && b.bottom() < popover.bottom(),
            "{id}: {b:?} in {popover:?}"
        );
        assert!(
            b.left() > popover.left() && b.right() < popover.right(),
            "{id}: {b:?} in {popover:?}"
        );
    }
    // What does not fit scrolls above the foot: the last stroke's line is below the fold.
    let foot = w.bounds("pen-popover-foot").expect("the popover's foot");
    let last = w.bounds("pen-last-stroke").expect("the last stroke's line");
    assert!(last.top() > foot.top(), "{last:?} {foot:?}");
}

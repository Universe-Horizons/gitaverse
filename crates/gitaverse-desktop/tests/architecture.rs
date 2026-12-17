//! Architecture in the window (Rust addition, F-197; ui-spec.md section 2): the toolbar button
//! and Ctrl+Shift+A put the Architecture view in place of the banner, the panels and the graph
//! (or a folder's home), keeping the toolbar and the status bar; the repository's keys do
//! nothing meanwhile; each tab keeps its own choice. And the window's reduced-motion switch,
//! which sets GPUI's and the store's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_ui_model::test_support::{FakeBridge, bridge_error};
use gitaverse_ui_model::{FolderSummary, TabKind};
use gpui::TestAppContext;

use support::{Win, demo, real};

const SHOP: &str = "/home/ana/code/shop";
const ART: &str = "/home/ana/art";

/// Whether the area that holds Architecture has the focus.
fn arch_focused(w: &mut Win<'_>) -> bool {
    let view = w.view.clone();
    w.window
        .update(|window, cx| view.read(cx).architecture_focused(window, cx))
}

/// Whether the left panel's branch filter has focus.
fn filter_focused(w: &mut Win<'_>) -> bool {
    let left = w.view.read_with(w.window, |v, _| v.left_panel().clone());
    let input = left.read_with(w.window, |l, _| l.filter_input().clone());
    w.is_focused(&input)
}

#[gpui::test]
fn the_toolbar_button_shows_architecture_in_place_of_the_graph_and_back(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert!(w.has("graph-canvas"));
    assert!(!w.has("architecture-tab"));
    w.click("tool-architecture");
    assert!(w.st().architecture_shown());
    assert!(w.has("architecture-tab") && w.has("architecture"));
    assert!(w.has("arch-head"), "the demo's model is shown at once");
    // The panels, the graph and the bottom pane give way; the toolbar and the status bar stay.
    for gone in ["graph-canvas", "main", "working-changes"] {
        assert!(!w.has(gone), "{gone}");
    }
    assert!(w.has("tool-architecture-on") && w.has("tool-fetch"));
    assert!(w.has("link-theme"), "the status bar");
    // The focus moved into Architecture.
    assert!(arch_focused(&mut w));
    w.click("tool-architecture");
    assert!(!w.st().architecture_shown());
    assert!(w.has("graph-canvas") && !w.has("architecture-tab"));
    assert!(!arch_focused(&mut w), "the focus went back to the window");
}

#[gpui::test]
fn the_repository_keys_do_nothing_while_architecture_is_shown(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("secondary-shift-a");
    assert!(w.st().architecture_shown());
    assert!(w.has("architecture-tab"));

    // Ctrl+B opens no branch dialog.
    w.keys("ctrl-b");
    assert!(!w.has("dialog-branch"));
    assert_eq!(w.st().modal, None);

    // With a message in the commit box, Ctrl+Enter adds no commit.
    w.store.update(|s| {
        s.summary = "Rank palette results".to_owned();
        true
    });
    w.settle();
    let commits = w.st().commits.len();
    let toasts = w.toasts();
    w.keys("ctrl-enter");
    assert_eq!(w.st().commits.len(), commits);
    assert_eq!(w.st().summary, "Rank palette results");
    assert_eq!(w.toasts(), toasts);

    // Ctrl+J flips Architecture's own outline (closed as it opens) and leaves the repository's
    // left panel as it was (the owner's decision D3 of 2026-12-17).
    let left = w.st().left_open;
    let outline = |w: &Win<'_>| w.st().active_architecture().is_some_and(|v| v.outline_open);
    assert!(!outline(&w));
    w.keys("ctrl-j");
    assert!(outline(&w), "Ctrl+J opens the outline");
    assert_eq!(w.st().left_open, left);
    assert!(arch_focused(&mut w));
    // Ctrl+Alt+F neither opens a hidden left panel nor moves the focus.
    w.store.update(|s| {
        s.left_open = false;
        true
    });
    w.settle();
    w.keys("secondary-alt-f");
    assert!(!w.st().left_open);
    assert!(arch_focused(&mut w));
    assert!(!filter_focused(&mut w));

    // Ctrl+Shift+A goes back to the history.
    w.keys("secondary-shift-a");
    assert!(!w.st().architecture_shown());
    assert!(w.has("graph-canvas"));
    // There the keys work again (the left panel was hidden in Architecture: it is the same).
    w.keys("secondary-alt-f");
    assert!(w.st().left_open);
    assert!(filter_focused(&mut w));
}

#[gpui::test]
fn each_tab_keeps_its_own_choice(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().launch = vec![SHOP.to_owned()];
    let mut w = real(cx, bridge);
    w.store.open_demo();
    w.settle();
    let st = w.st();
    assert_eq!(st.tabs.len(), 2);
    assert_eq!(
        st.active_tab().map(|t| t.name.as_str()),
        Some("gitaverse-demo")
    );
    drop(st);
    w.click("tool-architecture");
    assert!(w.st().architecture_shown());
    assert!(w.has("architecture-tab"));
    // The other repository shows its history.
    w.store.activate_tab(0);
    w.settle();
    assert_eq!(
        w.st().active_tab().and_then(|t| t.path.clone()).as_deref(),
        Some(SHOP)
    );
    assert!(!w.st().architecture_shown());
    assert!(w.has("graph-canvas") && !w.has("architecture-tab"));
    // Back: Architecture again, with the focus in it.
    w.store.activate_tab(1);
    w.settle();
    assert!(w.st().architecture_shown());
    assert!(w.has("architecture-tab") && !w.has("graph-canvas"));
    assert!(arch_focused(&mut w));
}

#[gpui::test]
fn a_folder_tab_shows_architecture_in_place_of_its_home(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    bridge.lock().init.summaries.insert(
        ART.to_owned(),
        Ok(FolderSummary {
            files: 12,
            folders: 2,
            drawings: 3,
            last_edited_ms: None,
            recent: Vec::new(),
            has_git: false,
            home: false,
        }),
    );
    bridge.lock().launch = vec![ART.to_owned()];
    let mut w = real(cx, bridge);
    assert_eq!(w.st().active_tab().map(|t| t.kind), Some(TabKind::Folder));
    assert!(w.has("folder-card-init"));
    w.click("tool-architecture");
    assert!(w.st().architecture_shown());
    assert!(w.has("architecture-tab"));
    assert!(!w.has("folder-card-init"), "the folder home gives way");
    assert!(w.has("tool-init"), "the folder's toolbar stays");
    assert!(w.has("status-no-git"), "and its status bar");
    w.click("tool-architecture");
    assert!(w.has("folder-card-init") && !w.has("architecture-tab"));
}

#[gpui::test]
fn reduced_motion_sets_gpuis_switch_and_the_stores(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let gpui_switch = |w: &mut Win<'_>| w.window.update(|_, cx| cx.reduce_motion());
    let changes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&changes);
    let _subscription = w.store.subscribe(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let view = w.view.clone();
    let apply = |w: &mut Win<'_>, answer: Option<bool>| {
        view.update(w.window, |v, cx| v.apply_reduce_motion(answer, cx));
        w.settle();
    };

    apply(&mut w, Some(true));
    assert!(gpui_switch(&mut w));
    assert!(w.st().reduce_motion);
    assert_eq!(changes.load(Ordering::SeqCst), 1);

    // The same answer again, or none: nothing is published.
    apply(&mut w, Some(true));
    apply(&mut w, None);
    assert_eq!(changes.load(Ordering::SeqCst), 1);
    assert!(gpui_switch(&mut w) && w.st().reduce_motion);

    apply(&mut w, Some(false));
    assert!(!gpui_switch(&mut w));
    assert!(!w.st().reduce_motion);
    assert_eq!(changes.load(Ordering::SeqCst), 2);
}

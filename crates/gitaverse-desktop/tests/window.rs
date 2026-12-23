//! The whole window on the demo repository, driven like a user: the `App.test.tsx` cases this
//! crate owns (named after their `it(...)` text, `PARITY.md`), on GPUI's headless test platform.
//!
//! Every step goes through the window's own views: clicks on the elements the other crates
//! draw (found by their debug selectors), key presses through the window's key handler, typing
//! into the focused field. The test platform has no text system for reading labels and no
//! accessibility tree, so the texts the TS tests read are checked through the debug selectors
//! that carry them, the store's state, and the functions of the view crates that produce them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_diff::rows::{compare_label, region_label};
use gitaverse_ui_model::demo::{lane, short_sha};
use gitaverse_ui_model::{BottomPane, Modal, Selection, ThemeKind};
use gitaverse_ui_overlays::dialog_title;
use gitaverse_ui_theme::theme;
use gitaverse_ui_theme::widgets::TOOLTIP_DELAY;
use gpui::{Modifiers, TestAppContext};

use support::{Win, demo};

/// The id of the demo commit with summary `msg`.
fn commit_id(w: &Win<'_>, msg: &str) -> String {
    w.st()
        .commits
        .iter()
        .find(|c| c.msg == msg)
        .unwrap_or_else(|| panic!("no commit {msg}"))
        .id
        .clone()
}

fn title(w: &Win<'_>) -> String {
    dialog_title(&w.st()).unwrap_or_default()
}

// ------------------------------------------------------------------ window

/// A quick click opens the menu before the hint of its button was due: the hint stays away.
#[gpui::test]
fn no_hint_comes_up_over_the_menu_that_a_click_opened(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let caret = w.must("pull-options").center();
    w.window.simulate_mouse_move(caret, None, Modifiers::none());
    w.window.executor().advance_clock(TOOLTIP_DELAY / 2);
    w.click("pull-options");
    assert!(w.has("pull-menu"));
    w.window.executor().advance_clock(TOOLTIP_DELAY);
    w.settle();
    assert!(w.has("pull-menu") && !w.has("tooltip"));
}

#[gpui::test]
fn shows_tabs_toolbar_graph_working_changes_and_the_selected_diff(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let st = w.st();
    let tab = st.active_tab().expect("a tab").clone();
    assert_eq!(tab.name, "gitaverse-demo");
    assert!(w.has(&format!("tab-repo-tab-{}", tab.id)));
    // TS `aria-selected="true"`: the tab is the selected one.
    assert!(w.has(&format!("tab-selected-repo-tab-{}", tab.id)));
    // The toolbar ("Repository actions"), the graph and the working changes.
    assert!(w.has("tool-push") && w.has("tool-fetch"));
    assert!(w.has("graph-canvas"));
    assert!(w.has("working-changes"));
    // The selected file's diff: the region "Changes in src/palette/rank.ts".
    let file = st.sel_file.clone().expect("a selected file");
    assert_eq!(region_label(&file.p), "Changes in src/palette/rank.ts");
    assert!(w.has("diff-code"));
    assert!(w.has("commit:Commit 2 files"));
    assert_eq!(w.window.update(|_, cx| theme(cx).kind), ThemeKind::Dark);
}

/// Rust addition (F-020): the window tells the store where it is, for the saved session.
#[gpui::test]
fn the_store_learns_the_window_geometry(cx: &mut TestAppContext) {
    let w = demo(cx);
    let g = w.store.window_geometry().expect("the window's bounds");
    assert_eq!((g.width, g.height), (1440.0, 900.0));
    assert_eq!(g.mode, gitaverse_ui_model::WindowMode::Windowed);
}

// ------------------------------------------------------------------ commit graph

#[gpui::test]
fn selecting_a_star_shows_its_details_and_diff(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let id = commit_id(&w, "Update Electron to 38");
    w.click(&format!("star-{id}"));
    assert_eq!(w.st().sel, Selection::Commit(id.clone()));
    assert!(w.has("right-panel"));
    assert!(w.has("commit-title:Update Electron to 38"));
    assert!(w.has("commit-author:Lena Fischer"));
    assert_eq!(id, "c24");
    assert!(w.has(&format!("copy-sha:{}", short_sha(&id))));
    // The diff of the commit's first file, "in <sha>".
    let st = w.st();
    let file = st.sel_file.clone().expect("the commit's first file");
    assert_eq!(compare_label(&st, &file), format!("in {}", short_sha(&id)));
    assert!(w.has("diff-code"));
    // The List button switches the files to a tree.
    let before = w.st().list_tree;
    w.click("button-files-layout");
    assert_ne!(w.st().list_tree, before);
}

// ------------------------------------------------------------------ staging and committing

#[gpui::test]
fn stages_a_file_and_undoes_it_from_the_toast(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.click("icon-button-stage-src/graph/lanes.ts");
    assert!(w.has("commit:Commit 3 files"));
    // The toolbar's Undo (TS `getByRole('button', { name: 'Undo' })`; staging shows no toast).
    w.click("tool-undo");
    assert!(w.has("commit:Commit 2 files"));
    assert!(w.has("icon-button-stage-src/graph/lanes.ts"));
}

#[gpui::test]
fn discarding_a_file_asks_for_confirmation(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.click("icon-button-discard-src/graph/lanes.ts");
    assert!(w.has("dialog-confirm"));
    assert_eq!(title(&w), "Discard changes to lanes.ts?");
    w.click("button-confirm-run");
    assert!(!w.has("dialog-confirm"));
    assert!(!w.has("icon-button-stage-src/graph/lanes.ts"));
}

// ------------------------------------------------------------------ remotes

#[gpui::test]
fn push_is_rejected_and_offers_force_push_with_lease(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.click("tool-push");
    let rejected = w
        .st()
        .toasts
        .iter()
        .find(|t| t.msg.contains("Push rejected"))
        .cloned()
        .unwrap_or_else(|| panic!("no rejection in {:?}", w.toasts()));
    // An error toast is an alert.
    assert!(w.has(&format!("toast-{}", rejected.id)));
    w.click(&format!(
        "button-toast-action-{}-Force push with lease…",
        rejected.id
    ));
    assert!(w.has("dialog-force"));
    assert!(title(&w).starts_with("Force push develop with lease"));
    w.click("button-force-push");
    let progress = w.st().op.clone().expect("the push runs").label;
    assert!(progress.contains("Force pushing develop"), "{progress}");
    assert!(w.has(&format!("status-progress:{progress}")));
    w.advance(1600);
    assert!(
        w.toasts()
            .iter()
            .any(|t| t.contains("Force-pushed develop with lease")),
        "{:?}",
        w.toasts()
    );
}

// ------------------------------------------------------------------ conflicted rebase

#[gpui::test]
fn resolves_in_the_merge_tool_and_continues(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    let pill = format!("conflict-{}", lane::CRLF);
    w.scroll_rows_to(&pill);
    w.click(&pill);
    w.advance(1000);
    // The banner says "Rebasing …"; the merge tool fills the bottom pane.
    assert!(w.st().rebase.is_some());
    assert_eq!(w.st().bottom, BottomPane::Merge);
    assert!(w.has("banner"));
    assert!(w.has("merge-pane-cur") && w.has("merge-pane-inc"));
    assert!(!w.has("diff-code"));
    assert!(w.has("conflicted-files"));
    // Continue is blocked until every conflict is resolved (TS `aria-disabled`).
    assert!(w.has("button-banner-continue-disabled"));
    assert!(w.has("merge-status:2 of 2 conflicts unresolved"));
    assert!(!w.has("merge-pane-base"));
    w.click("chip-merge-show-base");
    assert!(w.has("merge-pane-base"));
    // "Take fix/crlf-diff": the incoming side for every conflict.
    w.click("chip-merge-take-theirs");
    assert!(w.has("merge-status:All conflicts resolved"));
    w.click("button-merge-mark-resolved");
    assert!(w.has("banner-detail:All conflicts resolved — continue to finish"));
    w.click("button-banner-continue-enabled");
    assert!(w.st().rebase.is_none());
    assert!(!w.has("banner"));
    assert!(
        w.toasts()
            .contains(&"Rebased fix/crlf-diff onto main — 3 commits replayed".to_owned()),
        "{:?}",
        w.toasts()
    );
}

// ------------------------------------------------------------------ palette, dialogs and panels

#[gpui::test]
fn branch_dialog_creates_a_ref_pill_on_the_graph(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-b");
    assert!(w.has("dialog-branch"));
    assert!(title(&w).starts_with("Create branch at"));
    let field = w
        .view
        .read_with(w.window, |v, cx| v.overlays().read(cx).modals().clone())
        .read_with(w.window, |m, _| m.text_field("branch"))
        .expect("the branch name field");
    assert!(w.is_focused(&field));
    w.type_text("spike/stars");
    w.keys("enter");
    assert!(!w.has("dialog-branch"));
    let st = w.st();
    let pill = st
        .refs
        .iter()
        .find(|r| r.name == "spike/stars")
        .expect("the new branch");
    // The commit's row has a pill with that name.
    let commit = st.commits.iter().position(|c| c.id == pill.at).unwrap();
    let place = w.store.history(&st).place(commit).expect("a row");
    let row = w.must(&format!("row-{}", pill.at));
    let pill = w.must(&format!("name-{}-spike/stars", place.row));
    assert!(row.contains(&pill.center()));
}

/// Showing the merged work of a picked merge brings the merged branch's pill into view, where the
/// accessibility check reads it too.
#[gpui::test]
fn merged_work_that_is_shown_has_its_pill_beside_the_merge(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.store.open_fold("c11");
    w.settle();
    assert!(w.has("fold-chip-c11") && !w.has("branch-feature/word-diff"));
    w.store.toggle_merged_work();
    w.settle();
    assert!(w.has("row-c11") && w.has("branch-feature/word-diff"));
    assert!(!w.has("fold-chip-c11"));
}

#[gpui::test]
fn shortcut_sheet_opens_with_ctrl_slash_and_closes_with_escape(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-/");
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert!(w.has("dialog-keys"));
    assert_eq!(title(&w), "Keyboard shortcuts");
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert!(!w.has("dialog-keys"));
}

#[gpui::test]
fn ctrl_j_and_ctrl_k_hide_the_side_panels(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    assert!(w.has("left-tree") && w.has("right-panel"));
    w.keys("ctrl-j");
    w.keys("ctrl-k");
    assert!(!w.has("left-tree"));
    assert!(!w.has("right-panel"));
    let st = w.st();
    assert!(!st.left_open && !st.right_open);
}

/// "What's new" (F-148) over an Imagination tab: the dialog takes the focus from the canvas and
/// keeps it (its keys scroll the list instead of reaching the canvas); closing it gives the
/// focus back to the canvas.
#[gpui::test]
fn whats_new_over_an_imagination_tab_keeps_the_focus(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let mut w = demo(cx);
    w.click("tool-imagination");
    let sketch = w
        .view
        .read_with(w.window, |v, _| {
            v.imagination_view("imagination:demo").cloned()
        })
        .unwrap();
    let modals = w
        .view
        .read_with(w.window, |v, cx| v.overlays().read(cx).modals().clone());
    let focus = |w: &mut Win<'_>| {
        let (sketch, modals) = (sketch.clone(), modals.clone());
        w.window.update(|window, cx| {
            (
                sketch.focus_handle(cx).contains_focused(window, cx),
                modals.focus_handle(cx).contains_focused(window, cx),
            )
        })
    };
    assert_eq!(focus(&mut w), (true, false));
    let text = "## November 2026\n### Improved: Pages turn with the arrow keys\n\
                <!-- id: page-keys -->\nIn Imagination, the arrow keys turn the pages.\n";
    w.store.set_release_notes(
        std::sync::Arc::new(gitaverse_ui_model::parse_release_notes(text)),
        gitaverse_ui_model::BuildInfo::new("0.0.0", None, text),
    );
    w.store.open_whats_new();
    w.settle();
    assert!(w.has("dialog-whats-new"));
    assert_eq!(focus(&mut w), (false, true));
    // Its keys stay in the dialog, and the focus stays there after them.
    w.keys("down");
    w.keys("pagedown");
    assert_eq!(w.st().modal, Some(Modal::WhatsNew));
    assert_eq!(focus(&mut w), (false, true));
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert_eq!(focus(&mut w), (true, false));
}

/// A dialog opened from the command palette (the palette's input had the focus and is gone
/// when the dialog closes) gives the focus back to the window, so the keys keep working after
/// Escape without a click.
#[gpui::test]
fn keys_work_after_closing_a_dialog_opened_from_the_palette(cx: &mut TestAppContext) {
    let mut w = demo(cx);
    w.keys("ctrl-p");
    assert!(w.st().palette);
    w.type_text("Keyboard shortcuts");
    w.keys("enter");
    assert!(!w.st().palette);
    assert_eq!(w.st().modal, Some(Modal::Keys));
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    w.keys("ctrl-p");
    assert!(
        w.st().palette,
        "Ctrl+P after closing the dialog opens the palette"
    );
    w.keys("escape");
    assert!(!w.st().palette);
    w.keys("ctrl-/");
    assert_eq!(w.st().modal, Some(Modal::Keys));
}

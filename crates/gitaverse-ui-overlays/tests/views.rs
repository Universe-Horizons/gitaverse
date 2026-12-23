//! The overlays over the demo repository, driven like a user: the `App.test.tsx` cases this
//! crate owns (`PARITY.md`), plus the rest of the overlays' behaviour (focus, keyboard,
//! toasts, the backdrop).
//!
//! Steps that the TS tests did in another crate's view (a tab click in the title bar, a right
//! click on a star of the graph, Ctrl+P on the window) change the state the same way that view
//! does (the store action, or `handle_key` for the window's keyboard handler).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_model::demo::{lane, short_sha};
use gitaverse_ui_model::rebase::plan_rebase;
use gitaverse_ui_model::{
    Callback, Confirm, ContextMenu, KeyInput, Modal, RebaseAction, ResetMode, TabKind, ThemeKind,
    ToastOptions,
};
use gitaverse_ui_overlays::menus::context_entries;
use gitaverse_ui_overlays::screens::{LOADING_TITLE, START_HEADING};
use gitaverse_ui_overlays::{Dialog, dialog_title};
use gpui::TestAppContext;

use support::{Win, open};

fn commit_id(w: &Win<'_>, msg: &str) -> String {
    w.st()
        .commits
        .iter()
        .find(|c| c.msg == msg)
        .unwrap_or_else(|| panic!("no commit {msg}"))
        .id
        .clone()
}

/// The graph's right click on a star (TS `fireEvent.contextMenu(star(msg))`).
fn right_click_commit(w: &mut Win<'_>, msg: &str) {
    let id = commit_id(w, msg);
    w.set(|s| {
        s.ctx = Some(ContextMenu {
            x: 420.0,
            y: 260.0,
            id: Some(id),
            lane: None,
        });
    });
}

/// The graph's right click on a branch's pill.
fn right_click_lane(w: &mut Win<'_>, li: usize) {
    w.set(|s| {
        s.ctx = Some(ContextMenu {
            x: 120.0,
            y: 300.0,
            id: None,
            lane: Some(li),
        });
    });
}

fn title(w: &Win<'_>) -> String {
    dialog_title(&w.st()).unwrap_or_default()
}

#[gpui::test]
fn switches_to_the_loading_and_start_screens(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    assert!(!w.has("loading-screen") && !w.has("start-screen"));
    // The title bar's `linux` tab.
    w.store.activate_tab(1);
    w.settle();
    assert_eq!(w.st().active_tab().map(|t| t.kind), Some(TabKind::Loading));
    assert!(w.has("loading-screen"));
    assert_eq!(LOADING_TITLE, "Reading a big history, progressively");
    // The title bar's New tab button.
    w.store.new_tab();
    w.settle();
    assert!(!w.has("loading-screen"));
    assert!(w.has("start-screen"));
    assert_eq!(START_HEADING, "Open a repository");
    let search = w.root.read_with(w.window, |r, cx| {
        r.overlays
            .read(cx)
            .start_screen()
            .read(cx)
            .search_input()
            .clone()
    });
    w.type_into(&search, "dot");
    assert_eq!(w.st().start_q, "dot");
    assert!(w.has("repo-row-~/dotfiles"));
    assert!(!w.has("repo-row-~/src/linux"));
    w.click("start-card-clone");
    assert_eq!(w.st().modal, Some(Modal::Clone));
    assert!(w.has("dialog-clone"));
    assert_eq!(title(&w), "Clone a repository");
}

#[gpui::test]
fn right_click_on_a_star_opens_the_commit_menu_reset_asks_for_a_mode(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    right_click_commit(&mut w, "Staging: hunk and line selection");
    assert!(w.has("context-menu"));
    assert!(
        context_entries(&w.st())
            .iter()
            .any(|e| e.label() == Some("Reset develop to here…"))
    );
    w.click("menu-item-ctx-Reset develop to here…");
    assert!(w.st().ctx.is_none());
    assert!(!w.has("context-menu"));
    assert!(w.has("dialog-reset"));
    assert!(title(&w).starts_with("Reset develop to"));
    w.click("choice-reset-mode-hard");
    assert_eq!(w.st().reset_mode, ResetMode::Hard);
    // "Commits leaving the branch".
    assert!(w.has("reset-lost"));
    w.click("button-reset-run");
    assert!(
        w.toasts()
            .iter()
            .any(|m| m.starts_with("Hard reset develop to"))
    );
    // "Working copy is clean."
    assert_eq!(w.st().wip, []);
    assert!(!w.has("dialog-reset"));
}

/// A branch's pill is no Tab stop: from the picked commit, its menu leads to the branch's.
#[gpui::test]
fn the_commit_menu_leads_to_the_menu_of_its_branch_with_the_keyboard(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    right_click_commit(&mut w, "Staging: hunk and line selection");
    let at = w.st().ctx.clone().map(|c| (c.x, c.y));
    // Up goes from the menu to its last entry.
    w.keys("up");
    w.press("enter");
    let ctx = w.st().ctx.clone().expect("the branch's menu");
    assert_eq!((ctx.id, ctx.lane), (None, Some(2)));
    assert_eq!(Some((ctx.x, ctx.y)), at, "in the same place");
    assert!(w.has("menu-item-ctx-Merge into develop"));
    // It has the focus: its entries take the keys.
    w.keys("down");
    w.press("enter");
    assert!(w.st().ctx.is_none());
}

#[gpui::test]
fn ctrl_p_opens_the_palette_and_runs_the_chosen_command(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("p").ctrl());
    assert!(w.has("palette"));
    // The query has focus: typing goes into it.
    w.type_text("high contrast");
    assert_eq!(w.st().pq, "high contrast");
    w.keys("enter");
    assert!(!w.st().palette);
    assert!(!w.has("palette"));
    assert_eq!(w.st().theme, ThemeKind::HighContrast);
}

#[gpui::test]
fn palette_shows_no_matches(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("p").ctrl());
    assert!(!w.has("palette-empty"));
    w.type_text("qqqqqq");
    assert!(w.has("palette-empty"));
}

#[gpui::test]
fn interactive_rebase_dialog_previews_the_result(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("p").ctrl());
    w.type_text("interactive rebase");
    w.keys("enter");
    assert_eq!(w.st().modal, Some(Modal::InteractiveRebase));
    assert!(w.has("dialog-ir"));
    assert_eq!(
        title(&w),
        "Interactive rebase feature/graph-minimap onto develop"
    );
    let ir = w.st().ir.clone();
    // The second row's action select: reword.
    w.click(&format!("select-ir-action-{}", ir[1].id));
    w.click(&format!("select-ir-action-{}-reword", ir[1].id));
    assert_eq!(w.st().ir[1].action, RebaseAction::Reword);
    let reword = w.field(&format!("reword:{}", ir[1].id));
    w.type_into(&reword, "Minimap: jump on click");
    assert_eq!(w.st().ir[1].msg, "Minimap: jump on click");
    // The third row: fixup.
    w.click(&format!("select-ir-action-{}", ir[2].id));
    w.click(&format!("select-ir-action-{}-fixup", ir[2].id));
    assert_eq!(w.st().ir[2].action, RebaseAction::Fixup);
    // "×2" on the reworded commit of the preview.
    assert_eq!(plan_rebase(&w.st().ir)[1].n, Some(2));
    assert!(w.has(&format!("ir-plan-n-{}", ir[1].id)));
    w.click("button-ir-start");
    assert!(
        w.toasts()
            .iter()
            .any(|m| m.starts_with("Rebased feature/graph-minimap onto develop — 3 commits"))
    );
    assert!(!w.has("dialog-ir"));
}

#[gpui::test]
fn create_pr_dialog(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    right_click_lane(&mut w, lane::CRLF);
    w.click("menu-item-ctx-Create pull request…");
    assert!(w.has("dialog-pr"));
    assert_eq!(title(&w), "Create pull request");
    // "Conflicts with main in src/diff/eol.ts".
    assert!(w.has("pr-conflict"));
    let title_field = w.field("pr-title");
    assert_eq!(w.value(&title_field), "Crlf diff");
    w.click("pr-target-main");
    assert_eq!(w.st().pr_form.dst, lane::MAIN);
    w.click("button-pr-create");
    assert!(
        w.toasts()
            .contains(&"Opened draft PR #45: fix/crlf-diff".to_owned())
    );
}

// ------------------------------------------------------------------ beyond the TS cases

#[gpui::test]
fn the_palette_moves_with_the_arrow_keys_and_closes_on_escape(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("p").ctrl());
    assert_eq!(w.st().p_idx, 0);
    w.keys("down");
    w.keys("down");
    assert_eq!(w.st().p_idx, 2);
    w.keys("up");
    assert_eq!(w.st().p_idx, 1);
    w.keys("escape");
    assert!(!w.st().palette);
    assert!(!w.has("palette"));
}

#[gpui::test]
fn a_click_on_the_palette_backdrop_closes_it(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("p").ctrl());
    let palette = w.bounds("palette");
    // Below the palette, on the backdrop.
    w.window.simulate_click(
        gpui::point(palette.center().x, palette.bottom() + gpui::px(40.0)),
        gpui::Modifiers::none(),
    );
    w.settle();
    assert!(!w.st().palette);
}

#[gpui::test]
fn ctrl_g_shows_go_to_branch_and_enter_goes_there(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("g").ctrl());
    assert!(w.has("palette"));
    assert_eq!(
        w.st().palette_mode,
        gitaverse_ui_model::PaletteMode::Branches
    );
    // Branches, tags and merged work are listed; typing filters them.
    assert!(w.has("palette-row-feature/graph-minimap"));
    assert!(w.has("palette-row-feature/word-diff"));
    w.type_text("minimap");
    let first = gitaverse_ui_model::palette_results(&w.store)
        .first()
        .map(|i| i.label.clone());
    assert_eq!(first.as_deref(), Some("feature/graph-minimap"));
    w.keys("enter");
    assert!(!w.st().palette);
    let st = w.st();
    let tip = gitaverse_ui_model::graph::head_of(&st.commits, lane::MINIMAP)
        .map(|c| c.id.clone())
        .unwrap();
    assert_eq!(st.sel, gitaverse_ui_model::Selection::Commit(tip));
    // Opening the palette again shows the commands.
    w.press_window(&KeyInput::new("p").ctrl());
    assert!(w.has("palette-row-Go to branch…"));
}

#[gpui::test]
fn a_palette_entry_runs_on_click(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.press_window(&KeyInput::new("p").ctrl());
    w.type_text("keyboard shortcuts");
    let label = gitaverse_ui_model::palette_results(&w.store)
        .first()
        .map(|i| i.label.clone())
        .unwrap();
    w.click(&format!("palette-row-{label}"));
    assert!(!w.st().palette);
    assert_eq!(w.st().modal, Some(Modal::Keys));
}

#[gpui::test]
fn dialogs_take_focus_trap_tab_and_close_on_escape(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    let id = commit_id(&w, "Staging: hunk and line selection");
    w.store.open_branch_at(&id);
    w.settle();
    assert!(w.has("dialog-branch"));
    assert_eq!(title(&w), format!("Create branch at {}", short_sha(&id)));
    // The name field has focus (TS `autoFocus`) and Enter creates the branch.
    let name = w.field("branch");
    assert!(w.is_focused(&name));
    // Tab goes round the dialog's tab stops: field, Cancel, Create, field.
    for _ in 0..3 {
        w.keys("tab");
    }
    assert!(w.is_focused(&name));
    w.keys("shift-tab");
    assert!(!w.is_focused(&name));
    w.keys("shift-tab");
    w.keys("shift-tab");
    assert!(w.is_focused(&name));
    w.type_text("spike/stars");
    assert_eq!(w.st().new_branch, "spike/stars");
    w.keys("enter");
    assert!(w.st().refs.iter().any(|r| r.name == "spike/stars"));
    assert!(!w.has("dialog-branch"));

    // Escape closes a dialog (the shortcut sheet, opened with Ctrl+/).
    w.press_window(&KeyInput::new("/").ctrl());
    assert!(w.has("dialog-keys"));
    assert_eq!(title(&w), "Keyboard shortcuts");
    w.keys("escape");
    assert!(w.st().modal.is_none());
    assert!(!w.has("dialog-keys"));
}

/// Where focus is: (on the window's other tab stop, inside `overlay` but not on it).
fn focus_place(w: &mut Win<'_>, overlay: &gpui::FocusHandle) -> (bool, bool) {
    let background = w.root.read_with(w.window, |r, _| r.background.clone());
    let overlay = overlay.clone();
    w.window.update(|window, cx| {
        (
            background.is_focused(window),
            overlay.contains_focused(window, cx) && !overlay.is_focused(window),
        )
    })
}

/// Presses Tab, then Shift+Tab, `times` times each and checks after every press that focus is
/// on a tab stop inside `overlay`, never on the window's other tab stop.
fn assert_tab_stays_inside(w: &mut Win<'_>, overlay: &gpui::FocusHandle, what: &str, times: usize) {
    for key in ["tab", "shift-tab"] {
        for i in 0..times {
            w.keys(key);
            assert_eq!(
                focus_place(w, overlay),
                (false, true),
                "{what}: {key} #{} left the overlay",
                i + 1
            );
        }
    }
}

/// The window is GPUI Kit's `Root`, as in the app, whose own Tab binding moves focus to the next
/// tab stop in the whole window (here the stop standing for the title bar's tabs). Without the
/// overlays' key context Tab left every dialog after its last button (seen in the app: the What's
/// new dialog's Close button, then the `shop` tab).
#[gpui::test]
fn tab_and_shift_tab_never_leave_dialogs_menus_or_the_palette(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    let modals = w.modals();
    let dialog = modals.read_with(w.window, gpui::Focusable::focus_handle);

    // The shortcut sheet: one Kit button (the close X) and the dialog.
    w.store.open_shortcuts();
    w.settle();
    assert!(w.has("dialog-keys"));
    assert_tab_stays_inside(&mut w, &dialog, "shortcuts", 4);
    w.keys("escape");

    // What's new: the close X and the Close button.
    w.store.open_whats_new();
    w.settle();
    assert!(w.has("dialog-whats-new"));
    assert_tab_stays_inside(&mut w, &dialog, "what's new", 5);
    w.keys("escape");

    // A form: the branch name field, Cancel and Create.
    let id = commit_id(&w, "Staging: hunk and line selection");
    w.store.open_branch_at(&id);
    w.settle();
    assert!(w.has("dialog-branch"));
    assert_tab_stays_inside(&mut w, &dialog, "create branch", 7);
    w.keys("escape");
    assert!(w.st().modal.is_none());

    // A right-click menu.
    right_click_commit(&mut w, "Staging: hunk and line selection");
    let menu = w.root.read_with(w.window, |r, cx| {
        gpui::Focusable::focus_handle(r.overlays.read(cx).context_menu().read(cx), cx)
    });
    w.keys("down");
    assert_tab_stays_inside(&mut w, &menu, "context menu", 3);
    w.keys("escape");
    assert!(w.st().ctx.is_none());

    // The palette: the query keeps focus.
    w.press_window(&KeyInput::new("p").ctrl());
    assert!(w.st().palette);
    let palette = w.root.read_with(w.window, |r, cx| {
        r.overlays.read(cx).palette().read(cx).trap_handle()
    });
    assert_tab_stays_inside(&mut w, &palette, "palette", 2);
}

#[gpui::test]
fn the_backdrop_and_the_close_buttons_close_dialogs(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.store.open_shortcuts();
    w.settle();
    w.click("icon-button-dialog-close");
    assert!(w.st().modal.is_none());
    w.store.open_modal(Modal::Clone);
    w.settle();
    let dialog = w.bounds("dialog-clone");
    w.window.simulate_click(
        gpui::point(dialog.center().x, gpui::px(5.0)),
        gpui::Modifiers::none(),
    );
    w.settle();
    assert!(w.st().modal.is_none());
    w.store.open_modal(Modal::Clone);
    w.settle();
    // A click inside the dialog keeps it open.
    w.click("dialog-clone");
    assert_eq!(w.st().modal, Some(Modal::Clone));
    w.click("button-dialog-cancel");
    assert!(w.st().modal.is_none());
}

#[gpui::test]
fn a_question_promises_undo_only_when_it_is_true(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    for undoable in [true, false] {
        w.set(|s| {
            s.confirm = Some(Confirm {
                title: "Clean up missing worktrees?".to_owned(),
                body: "Git forgets these worktrees.\n/code/shop-login".to_owned(),
                lost: Vec::new(),
                label: "Clean up".to_owned(),
                danger: false,
                undoable,
                run: Callback::new(|| {}),
                alternative: None,
            });
        });
        assert_eq!(w.has("undo-hint"), undoable);
    }
}

#[gpui::test]
fn the_confirmation_dialog_runs_its_action(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    right_click_lane(&mut w, lane::CRLF);
    w.click("menu-item-ctx-Delete branch…");
    assert_eq!(Dialog::of(&w.st()), Some(Dialog::Confirm));
    assert!(w.has("dialog-confirm"));
    assert_eq!(title(&w), "Delete fix/crlf-diff?");
    w.click("button-confirm-run");
    assert!(w.st().confirm.is_none());
    assert!(
        w.toasts()
            .contains(&"Deleted fix/crlf-diff (local + origin)".to_owned())
    );
}

#[gpui::test]
fn the_clone_dialog_edits_its_form_and_clones(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.store.open_modal(Modal::Clone);
    w.settle();
    let url = w.field("clone-url");
    // Nothing to clear first: the field starts empty and shows an example as its hint.
    assert_eq!(w.value(&url), "");
    assert_eq!(w.st().clone.url, "");
    w.type_into(&url, "ftp://nope");
    assert_eq!(w.st().clone.url, "ftp://nope");
    w.click("check-clone-Shallow clone");
    assert!(w.st().clone.depth);
    w.click("clone-provider-GitLab");
    assert!(
        w.toasts()
            .contains(&"Pick a repository from GitLab".to_owned())
    );
    w.click("button-clone-start");
    assert!(
        w.toasts()
            .contains(&"That doesn't look like a Git URL".to_owned())
    );
    w.type_into(&url, "https://example.com/a.git");
    w.click("button-clone-start");
    w.clock.advance_ms(1100);
    w.settle();
    assert!(w.st().clone.pct.is_some());
    assert!(w.has("button-dialog-cancel"));
    assert!(!w.has("button-clone-start"));
    w.clock.advance_ms(1200);
    w.settle();
    assert!(w.st().modal.is_none());
    assert!(
        w.toasts()
            .contains(&"Cloned into ~/code/gitaverse-demo".to_owned())
    );
}

#[gpui::test]
fn toasts_offer_undo_actions_and_dismiss(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.store.merge(lane::MINIMAP, lane::DEVELOP);
    w.settle();
    let staged = w.st().hist.len();
    let toast = w.st().toasts.last().cloned().unwrap();
    assert!(toast.undo);
    w.click(&format!("toast-undo-{}", toast.id));
    assert_eq!(w.st().hist.len(), staged - 1);
    assert!(w.st().toasts.iter().all(|t| t.id != toast.id));

    w.store.toast(
        "Push rejected",
        ToastOptions::error().and_fix("Pull first."),
    );
    w.settle();
    let error = w.st().toasts.last().cloned().unwrap();
    assert!(w.has(&format!("toast-{}", error.id)));
    // Errors stay until closed.
    w.clock.advance_ms(60_000);
    w.settle();
    assert!(w.has(&format!("toast-{}", error.id)));
    w.click(&format!("icon-button-toast-dismiss-{}", error.id));
    assert!(w.st().toasts.iter().all(|t| t.id != error.id));

    // An action button dismisses the toast and runs the action (the clone's Open).
    w.store.push();
    w.settle();
    let rejected = w
        .st()
        .toasts
        .iter()
        .find(|t| !t.actions.is_empty())
        .cloned()
        .unwrap();
    let label = rejected
        .actions
        .iter()
        .find(|a| a.label == "Force push with lease…")
        .map(|a| a.label.clone())
        .unwrap();
    w.click(&format!("button-toast-action-{}-{label}", rejected.id));
    assert!(w.st().toasts.iter().all(|t| t.id != rejected.id));
    assert_eq!(w.st().modal, Some(Modal::ForcePush));
    assert!(w.has("dialog-force"));
    assert_eq!(title(&w), "Force push develop with lease?");
}

#[gpui::test]
fn menus_move_with_the_arrow_keys_and_close_on_escape_or_outside(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    right_click_lane(&mut w, lane::MAIN);
    assert!(w.has("context-menu"));
    // Down goes to the first item; Enter runs it (Checkout main, which asks what to do with
    // the working changes).
    w.keys("down");
    w.press("enter");
    assert!(w.st().ctx.is_none());
    assert_eq!(w.st().modal, Some(Modal::Checkout));
    assert_eq!(w.st().co_target, Some(lane::MAIN));
    w.store.close_modal();
    w.settle();

    // Up from the first item wraps to the last (Delete branch…, a confirmation).
    right_click_lane(&mut w, lane::MAIN);
    w.keys("down");
    w.keys("up");
    w.press("enter");
    assert!(w.st().ctx.is_none());
    assert_eq!(
        w.st().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Delete main?")
    );
    w.store.close_modal();
    w.settle();

    right_click_lane(&mut w, lane::MAIN);
    w.keys("escape");
    assert!(w.st().ctx.is_none());

    right_click_lane(&mut w, lane::MAIN);
    w.window.simulate_click(
        gpui::point(gpui::px(1300.0), gpui::px(850.0)),
        gpui::Modifiers::none(),
    );
    w.settle();
    assert!(w.st().ctx.is_none());
}

#[gpui::test]
fn the_drop_menu_merges_and_its_disabled_row_does_nothing(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.set(|s| {
        s.drop = Some(gitaverse_ui_model::DropMenu {
            src: lane::MINIMAP,
            dst: lane::DEVELOP,
            x: 10.0,
            y: 10.0,
        });
    });
    assert!(w.has("drop-menu"));
    w.click("menu-rich-drop-Fast-forward develop to feature/graph-minimap");
    assert!(w.st().drop.is_some());
    w.click("menu-rich-drop-Merge feature/graph-minimap into develop");
    assert!(w.st().drop.is_none());
    assert!(
        w.toasts()
            .contains(&"Merged feature/graph-minimap into develop".to_owned())
    );
}

#[gpui::test]
fn the_loading_screen_browses_or_cancels(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.store.activate_tab(1);
    w.settle();
    w.click("button-loading-browse");
    assert!(
        w.toasts()
            .contains(&"Browsing the newest 2,000 commits of linux".to_owned())
    );
    w.click("button-loading-cancel");
    assert_eq!(w.st().active, 0);
    assert!(!w.has("loading-screen"));
}

#[gpui::test]
fn the_reset_checkout_and_push_upstream_dialogs(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    // Checkout with local changes.
    w.set(|s| {
        s.co_target = Some(lane::MAIN);
        s.modal = Some(Modal::Checkout);
    });
    assert_eq!(title(&w), "Checkout main");
    w.click("button-checkout-stash");
    assert!(w.st().modal.is_none());

    // Push to a new upstream: the remote select and the branch name.
    w.set(|s| {
        s.new_branch = "feature/x".to_owned();
        s.modal = Some(Modal::PushUpstream);
    });
    let branch = w.field("push-branch");
    assert_eq!(w.value(&branch), "feature/x");
    w.click("select-push-remote");
    assert!(w.has("select-push-remote-upstream"));
    w.click("select-push-remote-upstream");
    assert!(!w.has("select-push-remote-upstream"));
    // The demo always pushes to origin (TS: the select shows `origin` without a repository).
    w.click("button-push-upstream");
    assert!(w.st().modal.is_none());

    // Soft reset keeps the choice in the state.
    let id = commit_id(&w, "Staging: hunk and line selection");
    w.store.open_reset(&id);
    w.settle();
    assert_eq!(w.st().reset_mode, ResetMode::Mixed);
    w.click("choice-reset-mode-soft");
    assert_eq!(w.st().reset_mode, ResetMode::Soft);
    w.click("button-dialog-cancel");
    assert!(w.st().modal.is_none());
}

#[gpui::test]
fn interactive_rebase_rows_reorder_by_keyboard_and_drop_on_a_row(cx: &mut TestAppContext) {
    let mut w = open(cx, None);
    w.store
        .open_interactive_rebase(lane::MINIMAP, lane::DEVELOP);
    w.settle();
    let ir = w.st().ir.clone();
    // Keys go to the dialog (it has focus): S squashes the focused row, Alt+Down moves it.
    w.keys("s");
    assert_eq!(w.st().ir[0].action, RebaseAction::Squash);
    w.keys("alt-down");
    assert_eq!(w.st().ir[1].id, ir[0].id);
    assert_eq!(w.st().ir_focus, 1);
    // A click focuses a row.
    w.click(&format!("ir-row-{}", ir[2].id));
    assert_eq!(w.st().ir_focus, 2);
    // A select keeps its keys: Down steps its value instead of moving the focus.
    w.click(&format!("select-ir-action-{}", ir[2].id));
    w.keys("escape");
    assert!(!w.has(&format!("select-ir-action-{}-drop", ir[2].id)));
    assert_eq!(w.st().modal, Some(Modal::InteractiveRebase));
    w.keys("down");
    assert_eq!(w.st().ir[2].action, RebaseAction::Reword);
    assert_eq!(w.st().ir_focus, 2);
    // Drag the last row onto the first.
    let last = w.st().ir.len() - 1;
    let from = w.bounds(&format!("ir-row-{}", w.st().ir[last].id)).center();
    let to = w.bounds(&format!("ir-row-{}", w.st().ir[0].id)).center();
    let moved = w.st().ir[last].id.clone();
    w.window
        .simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::none());
    w.window.simulate_mouse_move(
        gpui::point(from.x, from.y - gpui::px(10.0)),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    w.window
        .simulate_mouse_move(to, Some(gpui::MouseButton::Left), gpui::Modifiers::none());
    w.window
        .simulate_mouse_up(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    w.settle();
    assert_eq!(w.st().ir[0].id, moved);
    assert_eq!(w.st().ir_focus, 0);
}

/// Release notes with `n` New notes ("Change 0" ... ) and one Fixed note whose "Show me" opens
/// the shortcut sheet (fictional text).
fn notes(n: usize) -> String {
    use std::fmt::Write as _;
    let mut text = String::from("# What's new in Gitaverse\n\n## November 2026\n\n");
    for i in 0..n {
        let _ = write!(
            text,
            "### New: Change {i}\n<!-- id: change-{i} -->\nChange {i} works.\n\n"
        );
    }
    text.push_str(
        "### Fixed: The diff keeps its place\n<!-- id: diff-scroll; show: shortcuts -->\n\
         The diff pane keeps its scroll position. Press **Ctrl+/** for the keys.\n",
    );
    text
}

/// A window over a fake bridge whose record knows the first `known` notes of `text` (the first
/// of them at another revision), started with those release notes.
fn whats_new_window<'a>(cx: &'a mut TestAppContext, text: &str, known: usize) -> Win<'a> {
    use gitaverse_ui_model::whats_new::record;
    use gitaverse_ui_model::{BuildInfo, parse_release_notes};
    let notes = std::sync::Arc::new(parse_release_notes(text));
    let build = BuildInfo::new("0.0.0", Some("0123456789ab"), text);
    let mut seen = record(&notes, &build, &[], 0);
    "0.0.0+111111111111".clone_into(&mut seen.build);
    let keep: Vec<_> = notes.notes().take(known).map(|n| n.id).collect();
    seen.entries.retain(|id, _| keep.contains(id));
    if let Some(first) = keep.first() {
        seen.entries.insert(*first, 1);
    }
    let bridge = gitaverse_ui_model::test_support::FakeBridge::new();
    bridge.lock().whats_new_seen = Ok(Some(seen));
    support::open_with(cx, Some(bridge), move |store| {
        store.set_release_notes(notes, build);
    })
}

fn dialog_focused(w: &mut Win<'_>) -> (bool, bool) {
    let modals = w.modals();
    w.window.update(|window, cx| {
        let focus = gpui::Focusable::focus_handle(modals.read(cx), cx);
        (focus.is_focused(window), focus.contains_focused(window, cx))
    })
}

fn records(w: &Win<'_>) -> usize {
    w.bridge.as_ref().unwrap().lock().whats_new_records.len()
}

#[gpui::test]
fn the_whats_new_dialog_lists_groups_and_closes(cx: &mut TestAppContext) {
    use gitaverse_ui_overlays::modals::{whats_new_item_name, whats_new_subtitle};
    let mut w = whats_new_window(cx, &notes(2), 1);
    assert!(w.has("dialog-whats-new"));
    assert_eq!(title(&w), "What's new in Gitaverse");
    assert_eq!(w.st().modal, Some(Modal::WhatsNew));
    let view = w.st().whats_new.view.clone().unwrap();
    assert_eq!(
        whats_new_subtitle(view.mode),
        "Since you last opened Gitaverse"
    );
    let headings: Vec<&str> = view.groups.iter().map(|g| g.heading).collect();
    assert_eq!(headings, ["New", "Fixed"]);
    // The first note was seen at another revision: an updated item, named so.
    let first = &view.groups[0].entries[0];
    assert!(first.updated);
    assert_eq!(
        whats_new_item_name(first),
        "Updated: Change 0. Change 0 works."
    );
    // The Fixed note's "Show me" shows (the shortcut sheet can always open).
    assert!(w.has("button-whats-new-show-1-0"));
    assert!(!w.has("button-whats-new-show-0-0"));
    assert!(w.has("button-whats-new-close"));
    assert!(w.has("icon-button-dialog-close"));
    // The dialog takes the focus, and Tab stays inside it.
    assert_eq!(dialog_focused(&mut w), (true, true));
    for _ in 0..3 {
        w.keys("tab");
        assert!(dialog_focused(&mut w).1);
    }
    // The corner X closes it and records what it showed.
    w.click("icon-button-dialog-close");
    assert_eq!(w.st().modal, None);
    assert!(!w.has("dialog-whats-new"));
    assert_eq!(records(&w), 1);
    let shown = w.bridge.as_ref().unwrap().lock().whats_new_records[0]
        .last_shown
        .clone();
    assert_eq!(shown, view.ids());

    // From the palette: the Close button closes it (and records nothing more).
    w.store.open_whats_new();
    w.settle();
    assert!(w.has("dialog-whats-new"));
    w.click("button-whats-new-close");
    assert_eq!(w.st().modal, None);
    // Escape closes it.
    w.store.open_whats_new();
    w.settle();
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    // A click on the backdrop closes it.
    w.store.open_whats_new();
    w.settle();
    let dialog = w.bounds("dialog-whats-new");
    w.window.simulate_click(
        gpui::point(dialog.center().x, gpui::px(5.0)),
        gpui::Modifiers::none(),
    );
    w.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(records(&w), 1);
}

#[gpui::test]
fn enter_on_the_dialog_closes_whats_new_and_records(cx: &mut TestAppContext) {
    let mut w = whats_new_window(cx, &notes(1), 0);
    assert_eq!(w.st().modal, Some(Modal::WhatsNew));
    assert!(dialog_focused(&mut w).0);
    w.keys("enter");
    assert_eq!(w.st().modal, None);
    assert_eq!(records(&w), 1);
}

#[gpui::test]
fn the_whats_new_list_scrolls_with_the_keys(cx: &mut TestAppContext) {
    let mut w = whats_new_window(cx, &notes(120), 0);
    assert!(w.has("whats-new-list"));
    let scroll = w.modals().read_with(w.window, |m, _| m.whats_new_scroll());
    let max = scroll.max_offset().y;
    assert!(max > gpui::px(0.0), "the list overflows");
    assert_eq!(scroll.offset().y, gpui::px(0.0));
    w.keys("down");
    assert_eq!(
        scroll.offset().y,
        -gitaverse_ui_overlays::metrics::dialog::WHATS_NEW_LINE_STEP
    );
    w.keys("up");
    assert_eq!(scroll.offset().y, gpui::px(0.0));
    w.keys("up");
    assert_eq!(scroll.offset().y, gpui::px(0.0), "not past the top");
    w.keys("pagedown");
    let page = scroll.bounds().size.height;
    assert_eq!(scroll.offset().y, -page.min(max));
    w.keys("end");
    assert_eq!(scroll.offset().y, -max);
    w.keys("down");
    assert_eq!(scroll.offset().y, -max, "not past the bottom");
    w.keys("home");
    assert_eq!(scroll.offset().y, gpui::px(0.0));
    // The keys did not close it.
    assert_eq!(w.st().modal, Some(Modal::WhatsNew));
}

#[gpui::test]
fn show_me_opens_the_feature_and_records(cx: &mut TestAppContext) {
    let mut w = whats_new_window(cx, &notes(2), 0);
    assert_eq!(w.st().modal, Some(Modal::WhatsNew));
    w.click("button-whats-new-show-1-0");
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert!(w.has("dialog-keys"));
    assert!(!w.has("dialog-whats-new"));
    assert_eq!(records(&w), 1);
    // Closing the sheet does not bring What's new back.
    w.keys("escape");
    assert_eq!(w.st().modal, None);
    assert!(!w.has("dialog-whats-new"));
    assert_eq!(records(&w), 1);
}

#[gpui::test]
fn show_me_is_hidden_where_it_cannot_act(cx: &mut TestAppContext) {
    use gitaverse_ui_model::{Tab, TabKind};
    let text = "## November 2026
### New: Start a repository
<!-- id: initialize-git; show: init-git -->
In a folder tab, click **Initialize git**.
";
    let mut w = whats_new_window(cx, text, 0);
    assert_eq!(w.st().modal, Some(Modal::WhatsNew));
    let tab = |kind: TabKind, path: &str| Tab {
        id: format!("{kind:?}:{path}"),
        name: "shop".to_owned(),
        kind,
        path: Some(path.to_owned()),
        repo_id: None,
    };
    w.set(|s| {
        s.tabs = vec![tab(TabKind::Repo, "/home/ana/code/shop")];
        s.active = 0;
    });
    assert!(w.has("dialog-whats-new"));
    assert!(
        !w.has("button-whats-new-show-0-0"),
        "not on a repository tab"
    );
    w.set(|s| {
        s.tabs = vec![tab(TabKind::Folder, "/home/ana/art")];
        s.active = 0;
    });
    assert!(w.has("button-whats-new-show-0-0"), "on a folder tab");
    w.click("button-whats-new-show-0-0");
    assert_eq!(w.st().modal, Some(Modal::Init));
    assert_eq!(w.st().init.folder, "/home/ana/art");
    assert_eq!(records(&w), 1);
}

#[gpui::test]
fn tab_reaches_show_me_and_reveals_it(cx: &mut TestAppContext) {
    let mut w = whats_new_window(cx, &notes(120), 0);
    let scroll = w.modals().read_with(w.window, |m, _| m.whats_new_scroll());
    assert!(scroll.max_offset().y > gpui::px(0.0), "the list overflows");
    assert_eq!(scroll.offset().y, gpui::px(0.0));
    // From the dialog: the corner X, then the only "Show me", at the very bottom of the list.
    w.keys("tab");
    w.keys("tab");
    w.settle();
    let list = w.bounds("whats-new-list");
    let item = w.bounds("whats-new-item-1-0");
    assert!(scroll.offset().y < gpui::px(0.0), "the list scrolled");
    assert!(
        item.top() >= list.top() && item.bottom() <= list.bottom() + gpui::px(1.0),
        "the note shows whole: {item:?} in {list:?}"
    );
    let button = w.bounds("button-whats-new-show-1-0");
    assert!(button.bottom() <= list.bottom() + gpui::px(1.0));
    // Enter runs it (GPUI clicks the focused button when the key is released).
    w.press("enter");
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert_eq!(records(&w), 1);
}

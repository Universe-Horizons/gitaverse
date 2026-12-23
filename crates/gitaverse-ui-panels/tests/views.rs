//! The window chrome and side panels on the demo repository: the cases of
//! `apps/desktop/src/App.test.tsx` this crate owns (named after their `it(...)` text), then
//! view checks of each component, on GPUI's headless test platform.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{advance, bounds, click, demo, press, scroll, settle, shop, shown, tab, type_text};
use gitaverse_ui_model::demo::lane;
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::worktrees::WORKTREES_SECTION;
use gitaverse_ui_model::{AppState, Modal, PullMode, RightPanelMode, Selection, ThemeKind};
use gitaverse_ui_panels::left_panel::tree_row_id;
use gitaverse_ui_panels::tree::TreeItem;
use gitaverse_ui_theme::theme;
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, point, px};

/// The lanes the graph shows (what `.lane-row` counted in TS).
fn lane_rows(s: &AppState) -> usize {
    s.visible_lanes().len()
}

// ------------------------------------------------------------------ App.test.tsx

#[gpui::test]
fn cycles_the_theme_from_the_status_bar(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert_eq!(f.state().theme, ThemeKind::Dark);
    click(window, "link-theme");
    assert_eq!(f.state().theme, ThemeKind::Light);
    assert_eq!(window.update(|_, cx| theme(cx).kind), ThemeKind::Light);
}

#[gpui::test]
fn commit_runs_the_hook_shows_the_failure_then_commits_with_no_verify(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let right = view.read_with(window, |v, _| v.right.clone());
    window.update(|w, cx| right.update(cx, |r, cx| r.focus_summary(w, cx)));
    type_text(window, "Rank palette results");
    assert_eq!(f.state().summary, "Rank palette results");
    assert!(shown(window, "summary-counter:20 / 72"));
    click(window, "commit:Commit 2 files");
    assert!(shown(window, "hook-running"));
    advance(window, &f, 1100);
    assert!(!shown(window, "hook-running"));
    assert!(shown(window, "hook-failed"));
    click(window, "button-hook-no-verify");
    assert!(
        f.toasts()
            .contains(&"Committed \"Rank palette results\"".to_owned())
    );
}

#[gpui::test]
fn fetch_shows_progress_in_the_status_bar_and_can_be_cancelled(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "tool-fetch");
    advance(window, &f, 800);
    assert!(shown(window, "status-progress:Fetching origin, upstream"));
    click(window, "button-status-cancel");
    assert!(
        f.toasts()
            .contains(&"Operation cancelled — nothing changed".to_owned())
    );
    assert!(!shown(window, "status-progress:Fetching origin, upstream"));
}

#[gpui::test]
fn abort_puts_the_branch_back(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    // The graph's "1 conflict" badge (gitaverse-ui-graph) starts the rebase.
    f.store.start_conflict_rebase();
    advance(window, &f, 1000);
    assert!(shown(window, "banner"));
    assert!(shown(window, "status-operation:Rebase in progress"));
    click(window, "button-banner-abort");
    assert!(
        f.toasts()
            .contains(&"Rebase aborted — fix/crlf-diff is back where it was".to_owned())
    );
    assert!(!shown(window, "banner"));
    // The badge is back: the lane conflicts again and no rebase runs.
    assert_eq!(
        f.state().lanes[lane::CRLF].conflict.as_deref(),
        Some("main")
    );
    assert!(f.state().rebase.is_none());
}

#[gpui::test]
fn pull_request_panel_opens_from_the_left_panel(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    click(window, "tree-row-pr42");
    assert_eq!(f.state().rp, RightPanelMode::PullRequest);
    assert!(shown(window, "pr-check:test · unit"));
    let right = view.read_with(window, |v, _| v.right.clone());
    // The conversation is below the fold of the panel.
    scroll(window, "right-panel", -2000.0);
    window.update(|w, cx| right.update(cx, |r, cx| r.focus_reply(w, cx)));
    type_text(window, "LGTM");
    assert_eq!(
        window.update(|_, cx| right.read(cx).reply_input().read(cx).value().to_string()),
        "LGTM"
    );
    click(window, "button-pr-comment");
    assert!(f.toasts().contains(&"Comment posted to #42".to_owned()));
    assert_eq!(
        window.update(|_, cx| right.read(cx).reply_input().read(cx).value().to_string()),
        ""
    );
    click(window, "button-pr-merge");
    assert_eq!(
        f.state().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Merge PR #42 with a failing check?")
    );
}

/// The narrowest left panel gives the room of a row's buttons to its name: they show for the row
/// in use, and where one of them is on.
#[gpui::test]
fn a_narrow_left_panel_shows_the_buttons_of_the_row_in_use(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let eye = "icon-button-tree-row-b3-visibility";
    let target = "icon-button-tree-row-b3-my_location";
    assert!(shown(window, eye) && shown(window, target));
    f.store.set_panel_size(Panel::Left, Some(160.0));
    window.run_until_parked();
    assert!(!shown(window, eye) && !shown(window, target));

    let row = bounds(window, "tree-row-b3").unwrap().center();
    window.simulate_mouse_move(row, None, Modifiers::none());
    window.run_until_parked();
    assert!(shown(window, eye) && shown(window, target), "pointed at");
    click(window, eye);
    assert_eq!(f.state().hidden.get(&3), Some(&true));
    window.simulate_mouse_move(point(px(700.0), px(500.0)), None, Modifiers::none());
    window.update(gpui::Window::blur);
    window.run_until_parked();
    let off = "icon-button-tree-row-b3-visibility_off";
    assert!(shown(window, off), "a hidden branch says so");
    assert!(!shown(window, target));

    // The keyboard: the row's buttons are the next stops after the row.
    let left = view.read_with(window, |v, _| v.left.clone());
    window.update(|w, cx| left.update(cx, |l, cx| l.focus_filter(w, cx)));
    let mut steps = 0;
    while !shown(window, target) {
        window.update(gpui::Window::focus_next);
        window.run_until_parked();
        steps += 1;
        assert!(steps < 20, "Tab reaches the row");
    }
    window.update(gpui::Window::focus_next);
    window.run_until_parked();
    assert!(shown(window, target), "its button has the focus");
    press(window, "enter");
    assert_eq!(f.state().hidden.get(&3), Some(&false));
}

#[gpui::test]
fn left_panel_filters_collapses_and_hides_lanes(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    // High enough for the rows down to the tags.
    window.simulate_resize(gpui::size(px(1440.0), px(1100.0)));
    window.run_until_parked();
    let left = view.read_with(window, |v, _| v.left.clone());
    window.update(|w, cx| left.update(cx, |l, cx| l.focus_filter(w, cx)));
    type_text(window, "oauth");
    assert_eq!(f.state().filter, "oauth");
    assert!(
        !shown(window, "tree-row-b3"),
        "graph-minimap is filtered out"
    );
    assert!(shown(window, "tree-row-b4"), "oauth-login stays");
    assert!(shown(window, "tree-row-pr42"));
    window.simulate_keystrokes("secondary-a backspace");
    window.run_until_parked();
    assert_eq!(f.state().filter, "");
    assert!(shown(window, "tree-row-b3"));
    assert!(shown(window, "tree-row-t-v0.2.0"));
    click(window, "sec-Tags");
    assert!(!shown(window, "tree-row-t-v0.2.0"));
    assert_eq!(f.state().collapsed.get("Tags"), Some(&true));
    let before = lane_rows(&f.state());
    click(window, "icon-button-tree-row-b1-visibility");
    assert_eq!(lane_rows(&f.state()), before - 1);
    assert_eq!(f.state().hidden.get(&lane::MAIN), Some(&true));
}

// ------------------------------------------------------------------ title bar

#[gpui::test]
fn tabs_activate_close_and_open(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "tab-repo-tab-demo"));
    assert!(shown(window, "tab-repo-tab-linux"));
    click(window, "tab-repo-tab-linux");
    assert_eq!(f.state().active, 1);
    // Closing a tab does not activate it first.
    click(window, "icon-button-close-tab-demo");
    assert_eq!(f.state().tabs.len(), 1);
    assert_eq!(f.state().tabs[0].id, "linux");
    click(window, "icon-button-new-tab");
    assert_eq!(f.state().tabs.len(), 2);
    assert_eq!(f.state().active, 1);
}

#[gpui::test]
fn the_profile_button_says_profiles_are_not_in_the_demo(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "profile-name-Profile"));
    click(window, "profile");
    assert_eq!(f.state().modal, None);
    assert_eq!(f.toasts(), ["Your profile isn't available in the demo."]);
}

/// A fictional profile (never a real identity).
fn alex() -> gitaverse_ui_model::ProfileView {
    let identity = gitaverse_ui_model::GitIdentity {
        name: Some("Alex Example".to_owned()),
        email: Some("alex@example.com".to_owned()),
        signing_key: None,
    };
    gitaverse_ui_model::ProfileView {
        id: "default".to_owned(),
        display_name: "Alex Example".to_owned(),
        initials: "AE".to_owned(),
        color: "#3fb950".to_owned(),
        identity: identity.clone(),
        gitconfig_sync: true,
        global: identity,
        ..gitaverse_ui_model::ProfileView::default()
    }
}

#[gpui::test]
fn the_profile_button_shows_the_profile_and_opens_the_editor(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, None);
    f.store.update(|s| {
        s.profile.view = Some(alex());
        true
    });
    settle(window, &f);
    assert!(shown(window, "profile-name-Alex Example"));
    assert!(!shown(window, "profile-warning"));
    click(window, "profile");
    assert_eq!(f.state().modal, Some(Modal::Profile));
}

#[gpui::test]
fn the_profile_button_warns_while_the_git_identity_is_incomplete(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, None);
    f.store.update(|s| {
        let mut view = alex();
        view.identity.email = None;
        s.profile.view = Some(view);
        true
    });
    settle(window, &f);
    assert!(shown(window, "profile-warning"));
}

#[gpui::test]
fn enter_and_space_open_the_profile_editor(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        let (f, _view, window) = shop(cx, None);
        // The title bar's tab stops: the repository tab, its close button, New tab, profile.
        for _ in 0..4 {
            tab(window);
        }
        press(window, key);
        assert_eq!(f.state().modal, Some(Modal::Profile), "{key}");
    }
}

#[gpui::test]
fn tabs_are_reachable_with_the_keyboard(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    // The first tab stop is the first tab; Tab moves to its close button, then the next tab.
    tab(window);
    tab(window);
    tab(window);
    press(window, "enter");
    assert_eq!(f.state().active, 1);
    // Space works too, and on the close button it closes that tab.
    tab(window);
    press(window, "space");
    assert_eq!(f.state().tabs.len(), 1);
}

// ------------------------------------------------------------------ toolbar

#[gpui::test]
fn toolbar_buttons_run_their_actions(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "tool-branch");
    assert_eq!(f.state().modal, Some(Modal::Branch));
    f.store.close_modal();
    let stashes = f.state().stashes.len();
    click(window, "tool-stash");
    assert_eq!(f.state().wip, []);
    assert_eq!(f.state().stashes.len(), stashes + 1);
    click(window, "tool-undo");
    assert_ne!(f.state().wip, []);
    click(window, "tool-redo");
    assert_eq!(f.state().wip, []);
    click(window, "tool-pop");
    assert_ne!(f.state().wip, []);
    click(window, "palette-trigger");
    assert!(f.state().palette);
}

/// App.test.tsx `pull options menu sets the default mode` (the menu the toolbar draws under its
/// Pull split button).
#[gpui::test]
fn pull_options_menu_sets_the_default_mode(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(!shown(window, "pull-menu"));
    click(window, "pull-options");
    assert!(f.state().pull_menu);
    assert!(shown(window, "pull-menu"));
    click(window, "pull-mode-ffonly");
    assert_eq!(f.state().pull_mode, PullMode::FfOnly);
    assert!(!f.state().pull_menu);
    assert!(
        f.toasts()
            .contains(&"Default pull: Fast-forward only".to_owned())
    );
    // The caret toggles the menu.
    click(window, "pull-options");
    click(window, "pull-options");
    assert!(!f.state().pull_menu);
}

#[gpui::test]
fn pull_and_push_run_in_the_demo(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    // `develop` is behind its upstream, so the push is rejected.
    click(window, "tool-push");
    let toasts = f.toasts();
    assert!(
        toasts.iter().any(|t| t.contains("Push rejected")),
        "{toasts:?}"
    );
    click(window, "tool-pull");
    assert!(f.state().op.is_some());
    advance(window, &f, 5000);
    assert!(f.toasts().iter().any(|t| t.starts_with("Pulled")));
}

#[gpui::test]
fn toolbar_labels_hide_in_narrow_windows(cx: &mut TestAppContext) {
    let (_f, _view, window) = demo(cx);
    let wide = bounds(window, "tool-fetch").unwrap().size.width;
    window.simulate_resize(gpui::size(px(1200.0), px(900.0)));
    window.run_until_parked();
    let narrow = bounds(window, "tool-fetch").unwrap().size.width;
    // At or below 1240 px the labels go (`.nh`).
    assert!(narrow < wide, "{narrow:?} < {wide:?}");
}

// ------------------------------------------------------------------ status bar and banner

#[gpui::test]
fn the_shortcuts_link_opens_the_sheet(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "status-operation:No operation in progress"));
    click(window, "link-shortcuts");
    assert_eq!(f.state().modal, Some(Modal::Keys));
}

#[gpui::test]
fn the_demo_banner_opens_the_merge_tool_and_continues_once_resolved(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.start_conflict_rebase();
    advance(window, &f, 1000);
    assert!(shown(window, "button-banner-continue-disabled"));
    click(window, "button-banner-continue-disabled");
    assert!(
        f.state().rebase.is_some(),
        "Continue waits for the resolution"
    );
    click(window, "button-banner-merge-tool");
    assert_eq!(f.state().bottom, gitaverse_ui_model::BottomPane::Merge);
    assert_eq!(f.state().sel, Selection::Wip);
    // The conflict panel takes the incoming side, then the merge tool marks it resolved.
    assert!(shown(window, "conflicted-files"));
    assert!(shown(window, "conflict-open"));
    click(window, "take-incoming");
    f.store.mark_resolved();
    settle(window, &f);
    assert!(shown(window, "conflict-resolved"));
    assert!(shown(
        window,
        "banner-detail:All conflicts resolved — continue to finish"
    ));
    click(window, "button-banner-continue-enabled");
    assert!(f.state().rebase.is_none());
    assert!(!shown(window, "banner"));
}

#[gpui::test]
fn skip_commit_skips_the_conflicting_commit(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.start_conflict_rebase();
    advance(window, &f, 1000);
    click(window, "button-banner-skip");
    assert!(f.state().rebase.is_none());
}

// ------------------------------------------------------------------ left panel

#[gpui::test]
fn clicking_a_branch_selects_its_head_and_double_click_checks_it_out(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "tree-row-b1");
    let head = gitaverse_ui_model::graph::head_of(&f.state().commits, lane::MAIN)
        .unwrap()
        .id
        .clone();
    assert_eq!(f.state().sel, Selection::Commit(head));
    let center = bounds(window, "tree-row-b1").unwrap().center();
    for count in [1, 2] {
        window.simulate_event(MouseDownEvent {
            position: center,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
        window.simulate_event(MouseUpEvent {
            position: center,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
        });
    }
    window.run_until_parked();
    // `develop` has local changes, so checking `main` out asks what to do with them.
    let s = f.state();
    assert!(
        s.head == lane::MAIN || s.modal == Some(Modal::Checkout),
        "head {} modal {:?}",
        s.head,
        s.modal
    );
}

#[gpui::test]
fn hovering_a_branch_highlights_its_lane(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    let center = bounds(window, "tree-row-b4").unwrap().center();
    window.simulate_mouse_move(center, None, Modifiers::none());
    window.run_until_parked();
    assert_eq!(f.state().hover_lane, Some(lane::OAUTH));
    let away = bounds(window, "left-filter").unwrap().center();
    window.simulate_mouse_move(away, None, Modifiers::none());
    window.run_until_parked();
    assert_eq!(f.state().hover_lane, None);
}

#[gpui::test]
fn row_tools_solo_pop_and_drop(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "icon-button-tree-row-b4-my_location");
    assert_eq!(f.state().solo, Some(lane::OAUTH));
    assert_eq!(lane_rows(&f.state()), 1);
    // The tool does not select the branch as well.
    assert_eq!(f.state().sel, Selection::Wip);
    // Collapse the long sections so the stashes are in view (the tree is a virtual list).
    click(window, "sec-Local");
    click(window, "sec-Remote");
    let stashes = f.state().stashes.len();
    let first = format!("tree-row-s0-{}", f.state().stashes[0].msg);
    click(window, &format!("icon-button-{first}-delete"));
    assert_eq!(
        f.state().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Drop stash?")
    );
    f.store.run_confirm();
    settle(window, &f);
    assert_eq!(f.state().stashes.len(), stashes - 1);
    let popped = format!("tree-row-s0-{}", f.state().stashes[0].msg);
    click(window, &format!("icon-button-{popped}-unarchive"));
    assert_eq!(f.state().stashes.len(), stashes - 2);
}

#[gpui::test]
fn section_actions_run_without_collapsing(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "icon-button-sec-action-Remote");
    assert!(
        f.toasts()
            .contains(&"Add remote: paste a URL or pick a fork".to_owned())
    );
    assert_eq!(f.state().collapsed.get("Remote"), None);
    click(window, "sec-Local");
    click(window, "sec-Remote");
    click(window, "sec-Submodules");
    assert!(shown(window, "tree-row-sm"));
}

#[gpui::test]
fn the_filter_follows_the_state(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    f.store.update(|s| {
        s.filter = "release".to_owned();
        true
    });
    window.run_until_parked();
    let left = view.read_with(window, |v, _| v.left.clone());
    assert_eq!(
        window.update(|_, cx| left.read(cx).filter_input().read(cx).value().to_string()),
        "release"
    );
    assert!(!shown(window, "tree-row-b2"));
}

#[gpui::test]
fn arrow_keys_move_through_the_tree(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let left = view.read_with(window, |v, _| v.left.clone());
    window.update(|w, cx| left.update(cx, |l, cx| l.focus_filter(w, cx)));
    // Tab leaves the filter for the first header, of the worktrees, which Space closes. Down
    // moves through headers and rows (the row tools stay on Tab), skipping folders.
    tab(window);
    press(window, "space");
    assert_eq!(f.state().collapsed.get(WORKTREES_SECTION), Some(&true));
    press(window, "down");
    press(window, "down");
    press(window, "enter");
    let develop = gitaverse_ui_model::graph::head_of(&f.state().commits, lane::DEVELOP)
        .unwrap()
        .id
        .clone();
    assert_eq!(f.state().sel, Selection::Commit(develop));
    press(window, "up");
    press(window, "space");
    assert_eq!(f.state().collapsed.get("Local"), Some(&true));
    // Focus stays on the header through the re-layout; Down goes on to Remote.
    press(window, "down");
    press(window, "enter");
    assert_eq!(f.state().collapsed.get("Remote"), Some(&true));
}

#[gpui::test]
fn arrow_keys_reach_rows_below_the_fold(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let stash = f.state().stashes.last().unwrap().clone();
    let last = format!("tree-row-s{}-{}", f.state().stashes.len() - 1, stash.msg);
    // The tree is a virtual list: the last stash is not built at first.
    assert!(!shown(window, &last));
    let items = gitaverse_ui_panels::tree::tree_items(&f.state());
    let steps = items
        .iter()
        .take_while(|i| !matches!(i, TreeItem::Row(r) if tree_row_id(&r.key) == last))
        .filter(|i| !matches!(i, TreeItem::Row(r) if r.folder))
        .count();
    let left = view.read_with(window, |v, _| v.left.clone());
    window.update(|w, cx| left.update(cx, |l, cx| l.focus_filter(w, cx)));
    tab(window);
    for _ in 1..steps {
        press(window, "down");
    }
    press(window, "down");
    assert!(shown(window, &last));
    press(window, "enter");
    assert_eq!(f.state().sel, Selection::Commit(stash.base));
}

// ------------------------------------------------------------------ right panel

#[gpui::test]
fn the_working_changes_stage_unstage_and_discard(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "working-changes"));
    click(window, "icon-button-stage-src/graph/lanes.ts");
    assert!(shown(window, "commit:Commit 3 files"));
    click(window, "icon-button-unstage-src/graph/lanes.ts");
    assert!(shown(window, "commit:Commit 2 files"));
    click(window, "icon-button-discard-src/graph/lanes.ts");
    assert_eq!(
        f.state().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Discard changes to lanes.ts?")
    );
    click(window, "button-unstage-all");
    assert!(shown(window, "commit:Commit 0 files"));
    click(window, "button-stage-all");
    assert!(shown(
        window,
        &format!("commit:Commit {} files", f.state().wip.len())
    ));
}

#[gpui::test]
fn clicking_a_working_file_selects_its_side(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "tree-u:src/graph/lanes.ts");
    let sel = f.state().sel_file.clone().unwrap();
    assert_eq!(sel.p, "src/graph/lanes.ts");
    assert_eq!(sel.area, Some(gitaverse_ui_model::FileArea::Unstaged));
}

#[gpui::test]
fn amend_and_skip_hooks_toggle(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "amend");
    assert!(f.state().amend);
    assert!(shown(window, "commit:Amend commit"));
    let notice = gitaverse_ui_panels::details::amend_notice(
        gitaverse_ui_panels::details::is_published(&f.state()),
    );
    assert!(shown(window, &format!("amend-notice:{notice}")));
    click(window, "skip-hooks");
    assert!(f.state().skip_hooks);
}

#[gpui::test]
fn the_hook_failure_can_be_dismissed(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.update(|s| {
        s.summary = "Rank palette results".to_owned();
        true
    });
    window.run_until_parked();
    click(window, "commit:Commit 2 files");
    advance(window, &f, 1100);
    assert!(shown(window, "hook-failed"));
    click(window, "icon-button-hook-dismiss");
    assert!(!shown(window, "hook-failed"));
    assert_eq!(f.state().hook, None);
}

#[gpui::test]
fn the_hook_can_be_retried(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.update(|s| {
        s.summary = "Rank palette results".to_owned();
        true
    });
    window.run_until_parked();
    click(window, "commit:Commit 2 files");
    advance(window, &f, 1100);
    click(window, "button-hook-retry");
    assert!(shown(window, "hook-running"));
    advance(window, &f, 1100);
    // The demo hook passes the second time.
    assert!(!shown(window, "hook-failed"));
    assert!(f.toasts().iter().any(|t| t.starts_with("Committed")));
}

#[gpui::test]
fn the_description_goes_to_the_state(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let right = view.read_with(window, |v, _| v.right.clone());
    window.update(|w, cx| right.update(cx, |r, cx| r.focus_description(w, cx)));
    type_text(window, "Ranks by recency");
    assert_eq!(f.state().desc, "Ranks by recency");
    // And back: a cleared state clears the input.
    f.store.update(|s| {
        s.desc.clear();
        s.summary = "Set elsewhere".to_owned();
        true
    });
    window.run_until_parked();
    let (desc, summary) = window.update(|_, cx| {
        let r = right.read(cx);
        (
            r.description_input().read(cx).value().to_string(),
            r.summary_input().read(cx).value().to_string(),
        )
    });
    assert_eq!(desc, "");
    assert_eq!(summary, "Set elsewhere");
}

/// TS `<textarea placeholder>` wraps its placeholder; Kit draws one line, so the commit form draws
/// it. It shows only while the description is empty and lets a click through to the field.
#[gpui::test]
fn the_description_placeholder_wraps_and_lets_clicks_through(cx: &mut TestAppContext) {
    let (f, view, window) = demo(cx);
    let placeholder = bounds(window, "desc-placeholder").expect("the placeholder");
    click(window, "desc-placeholder");
    let right = view.read_with(window, |v, _| v.right.clone());
    let focused = window.update(|w, cx| {
        let input = right.read(cx).description_input().clone();
        gpui::Focusable::focus_handle(input.read(cx), cx).contains_focused(w, cx)
    });
    assert!(focused, "the click reached the text area");
    type_text(window, "x");
    assert_eq!(f.state().desc, "x");
    assert!(!shown(window, "desc-placeholder"));
    assert!(placeholder.size.width > px(0.0));
}

#[gpui::test]
fn commit_details_show_the_commit_and_its_files(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.select("c24");
    settle(window, &f);
    assert!(shown(window, "commit-title:Update Electron to 38"));
    assert!(shown(window, "commit-author:Lena Fischer"));
    let sha = gitaverse_ui_model::demo::short_sha("c24");
    assert!(shown(window, &format!("copy-sha:{sha}")));
    let files = gitaverse_ui_panels::details::commit_files(f.state().commit("c24").unwrap());
    let label = gitaverse_ui_panels::details::changed_files_label(files.len());
    assert!(shown(window, &format!("files-count:{label}")));
    // Tree (the default), then List.
    assert!(f.state().list_tree);
    click(window, "button-files-layout");
    assert!(!f.state().list_tree);
    let first = &files[0];
    click(window, &format!("tree-c:{}", first.p));
    assert_eq!(
        f.state().sel_file.as_ref().map(|s| s.p.as_str()),
        Some(first.p.as_str())
    );
    click(window, &format!("icon-button-restore-{}", first.p));
    assert!(
        f.toasts()
            .iter()
            .any(|t| t == &format!("Restored {} from {sha}", first.p))
    );
}

/// A commit made without a message has a title all the same.
#[gpui::test]
fn a_commit_without_a_message_says_so(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.update(|s| {
        let mut commits = s.commits.clone().into_vec();
        for c in commits.iter_mut().filter(|c| c.id == "c24") {
            c.msg.clear();
        }
        s.commits = commits.into();
        true
    });
    f.store.select("c24");
    settle(window, &f);
    assert!(shown(window, "commit-title:(no message)"));
}

#[gpui::test]
fn commit_actions_cherry_pick_branch_and_open_the_menu(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.select("c24");
    settle(window, &f);
    click(window, "button-branch-here");
    assert_eq!(f.state().modal, Some(Modal::Branch));
    assert_eq!(f.state().branch_at.as_deref(), Some("c24"));
    f.store.close_modal();
    click(window, "button-commit-more");
    let ctx = f.state().ctx.clone().unwrap();
    assert_eq!(ctx.id.as_deref(), Some("c24"));
    let more = bounds(window, "button-commit-more").unwrap();
    assert!((ctx.x - (f64::from(f32::from(more.left())) - 160.0)).abs() < 1.0);
    assert!((ctx.y - (f64::from(f32::from(more.bottom())) + 4.0)).abs() < 1.0);
    let parent = f.state().commit("c24").unwrap().parents[0].clone();
    click(
        window,
        &format!("parent-{}", gitaverse_ui_model::demo::short_sha(&parent)),
    );
    assert_eq!(f.state().sel, Selection::Commit(parent));
    let before = f.state().commits.len();
    f.store.select("c24");
    settle(window, &f);
    click(window, "button-cherry-pick");
    assert!(f.state().commits.len() > before || !f.toasts().is_empty());
}

#[gpui::test]
fn the_pull_request_panel_closes_and_checks_the_branch_out(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "tree-row-pr42");
    click(window, "button-pr-worktree");
    assert!(
        f.toasts().contains(
            &"Worktrees need a real repository — this is the demo repository.".to_owned()
        )
    );
    click(window, "icon-button-close-pr");
    assert_eq!(f.state().rp, RightPanelMode::Auto);
    assert!(shown(window, "working-changes"));
}

#[gpui::test]
fn the_conflict_panel_takes_a_side_into_the_merge_tool(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    f.store.start_conflict_rebase();
    advance(window, &f, 1000);
    f.store.select_wip();
    settle(window, &f);
    click(window, "take-main");
    let s = f.state();
    assert_eq!(s.bottom, gitaverse_ui_model::BottomPane::Merge);
    assert!(s.mc.values().all(|c| c.c && !c.i));
    click(window, "button-open-in-meld");
    assert!(f.toasts().contains(&"Opened in Meld".to_owned()));
}

#[gpui::test]
fn arrow_keys_move_through_the_working_changes(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    // Two folders closed (a click), so the palette files are in view.
    click(window, "tree-d:u:src/graph");
    click(window, "tree-d:u:src/legacy");
    // A click focuses the tree; Down moves to the next row and Enter shows its file.
    click(window, "tree-u:src/palette/fuzzy.test.ts");
    assert_eq!(
        f.state().sel_file.as_ref().map(|s| s.p.as_str()),
        Some("src/palette/fuzzy.test.ts")
    );
    press(window, "down");
    press(window, "enter");
    assert_eq!(
        f.state().sel_file.as_ref().map(|s| s.p.as_str()),
        Some("src/palette/Palette.tsx")
    );
    press(window, "up");
    press(window, "space");
    assert_eq!(
        f.state().sel_file.as_ref().map(|s| s.p.as_str()),
        Some("src/palette/fuzzy.test.ts")
    );
    // Left goes to the folder, then closes it; Right opens it again.
    press(window, "left");
    press(window, "left");
    assert!(!shown(window, "tree-u:src/palette/Palette.tsx"));
    press(window, "right");
    assert!(shown(window, "tree-u:src/palette/Palette.tsx"));
    // The keys stayed in the tree: the selection is still the working copy.
    assert_eq!(f.state().sel, Selection::Wip);
}

// ------------------------------------------------------------------ Imagination (Rust addition)

#[gpui::test]
fn the_toolbar_opens_the_repository_imagination_tab_once(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    click(window, "tool-imagination");
    let s = f.state();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, gitaverse_ui_model::TabKind::Imagination);
    assert_eq!(tab.name, "gitaverse-demo · Imagination");
    let tabs = s.tabs.len();
    // Back on the repository, the button focuses the tab it opened.
    f.store.activate_tab(0);
    settle(window, &f);
    click(window, "tool-imagination");
    assert_eq!(f.state().tabs.len(), tabs);
    assert_eq!(
        f.state().active_tab().map(|t| t.kind),
        Some(gitaverse_ui_model::TabKind::Imagination)
    );
}

// ------------------------------------------------------------------ Architecture (Rust addition, F-197)

#[gpui::test]
fn the_architecture_button_toggles_the_view_and_shows_as_selected(cx: &mut TestAppContext) {
    let (f, _view, window) = demo(cx);
    assert!(shown(window, "tool-architecture"));
    assert!(!shown(window, "tool-architecture-on"));
    assert!(!f.state().architecture_shown());
    click(window, "tool-architecture");
    settle(window, &f);
    assert!(f.state().architecture_shown());
    assert!(
        shown(window, "tool-architecture-on"),
        "selected while shown"
    );
    // The demo's model is read at once (no core).
    assert!(f.state().active_architecture().unwrap().model.is_some());
    click(window, "tool-architecture");
    settle(window, &f);
    assert!(!f.state().architecture_shown());
    assert!(!shown(window, "tool-architecture-on"));
    assert!(shown(window, "tool-architecture"));
}

#[gpui::test]
fn the_architecture_button_is_absent_on_a_start_tab(cx: &mut TestAppContext) {
    let f = common::Fixture::new(Some(gitaverse_ui_model::test_support::FakeBridge::new()));
    let (_view, window) = common::open(cx, &f);
    settle(window, &f);
    assert_eq!(
        f.state().active_tab().map(|t| t.kind),
        Some(gitaverse_ui_model::TabKind::Start)
    );
    assert!(shown(window, "tool-imagination"), "the toolbar is drawn");
    assert!(!shown(window, "tool-architecture"));
}

// ------------------------------------------------------------------ folders without git (F-028)

const ART: &str = "/home/ana/art";

/// A window with [`ART`], a folder without git, open in a folder tab: three drawings, twelve
/// files and two folders.
fn art(cx: &mut TestAppContext) -> (common::Fixture, &mut gpui::VisualTestContext) {
    let bridge = gitaverse_ui_model::test_support::FakeBridge::new();
    bridge.lock().open_result = Some(Err(gitaverse_ui_model::test_support::bridge_error(
        "NotARepository",
        "Not a git repository",
    )));
    bridge.lock().init.summaries.insert(
        ART.to_owned(),
        Ok(gitaverse_ui_model::FolderSummary {
            files: 12,
            folders: 2,
            drawings: 3,
            last_edited_ms: Some(gitaverse_ui_model::demo::DEMO_NOW - 60_000),
            recent: vec![".imagination/Moon/drawing.json".to_owned()],
            has_git: false,
            home: false,
        }),
    );
    let f = common::Fixture::new(Some(bridge));
    f.ex.run(f.store.open_repository(ART));
    let (_view, window) = common::open(cx, &f);
    settle(window, &f);
    (f, window)
}

#[gpui::test]
fn a_folder_without_git_shows_its_home_and_hides_the_git_controls(cx: &mut TestAppContext) {
    let (f, window) = art(cx);
    assert_eq!(
        f.state().active_tab().unwrap().kind,
        gitaverse_ui_model::TabKind::Folder
    );
    // The home: its header and three cards.
    assert!(shown(
        window,
        "folder-home-header:/home/ana/art · not a git repository"
    ));
    for card in [
        "folder-card-imagination",
        "folder-card-init",
        "folder-card-files",
    ] {
        assert!(shown(window, card), "{card}");
    }
    assert!(!shown(window, "folder-home-loading"));
    // The toolbar: Initialize git, Imagination, Terminal and the palette; no git action.
    for kept in [
        "tool-init",
        "tool-imagination",
        "tool-architecture",
        "tool-terminal",
        "palette-trigger",
    ] {
        assert!(shown(window, kept), "{kept}");
    }
    for hidden in [
        "tool-undo",
        "tool-redo",
        "tool-fetch",
        "tool-pull",
        "tool-push",
        "tool-branch",
        "tool-stash",
        "tool-pop",
    ] {
        assert!(!shown(window, hidden), "{hidden}");
    }
    // The status bar: the path, "Not a git repository" and Initialize…; no branch.
    assert!(shown(window, "status-path:/home/ana/art"));
    assert!(shown(window, "status-no-git"));
    assert!(shown(window, "link-init"));
    assert!(!shown(window, "status-branch"));
}

/// Rust addition (F-197): a folder tab's toolbar shows the folder's Architecture too.
#[gpui::test]
fn a_folder_tab_toggles_its_architecture_from_the_toolbar(cx: &mut TestAppContext) {
    let (f, window) = art(cx);
    click(window, "tool-architecture");
    settle(window, &f);
    assert!(f.state().architecture_shown());
    assert_eq!(f.state().architecture_key().as_deref(), Some(ART));
    assert!(shown(window, "tool-architecture-on"));
    click(window, "tool-architecture");
    assert!(!f.state().architecture_shown());
}

#[gpui::test]
fn the_folder_home_opens_the_sketchbook_and_the_init_dialog(cx: &mut TestAppContext) {
    let (f, window) = art(cx);
    click(window, "folder-card-init");
    assert_eq!(f.state().modal, Some(Modal::Init));
    assert_eq!(f.state().init.folder, ART);
    f.store.cancel_init();
    settle(window, &f);
    click(window, "tool-init");
    assert_eq!(f.state().modal, Some(Modal::Init));
    f.store.cancel_init();
    settle(window, &f);
    click(window, "link-init");
    assert_eq!(f.state().modal, Some(Modal::Init));
    f.store.cancel_init();
    settle(window, &f);
    click(window, "folder-card-imagination");
    let s = f.state();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, gitaverse_ui_model::TabKind::Imagination);
    assert_eq!(tab.path.as_deref(), Some(ART));
    assert!(!s.imagination_git(tab).has_git());
}

#[gpui::test]
fn the_folder_home_says_while_it_reads_the_folder_and_when_it_cannot(cx: &mut TestAppContext) {
    let (f, window) = art(cx);
    f.store.update(|s| s.folder_homes.remove(ART).is_some());
    settle(window, &f);
    assert!(shown(window, "folder-home-loading"));
    f.store.update(|s| {
        s.folder_homes.insert(
            ART.to_owned(),
            gitaverse_ui_model::FolderHome {
                summary: None,
                error: Some("Permission denied".to_owned()),
            },
        );
        true
    });
    settle(window, &f);
    assert!(!shown(window, "folder-home-loading"));
    assert!(shown(window, "folder-home-error"));
    // The cards stay.
    assert!(shown(window, "folder-card-init"));
}

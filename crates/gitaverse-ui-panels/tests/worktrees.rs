//! The left panel's Worktrees section and the tab of a linked worktree, on a real repository
//! behind the fake bridge and in the demo.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{Fixture, bounds, click, press, settle, shown, tab};
use gitaverse_ui_model::demo::lane;
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error, snapshot};
use gitaverse_ui_model::worktrees::MAIN_FOLDER_SECTION;
use gitaverse_ui_model::{Modal, RepoSnapshot, ThemeKind, Worktree};
use gitaverse_ui_panels::LeftPanel;
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, ParentElement as _,
    Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};

const SHOP: &str = "/home/ana/code/shop";
const LOGIN: &str = "/home/ana/code/shop-login";
const LONG: &str = "/home/ana/code/shop-a-very-long-folder-name-for-a-worktree-of-a-long-branch";

fn row(path: &str, branch: &str) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch: Some(branch.to_owned()),
        is_main: path == SHOP,
        ..Worktree::default()
    }
}

/// A bridge whose repository has `list`, seen from the main folder and from `shop-login`.
fn bridge(list: &[Worktree]) -> Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        for (id, current) in [("r1", SHOP), ("r2", LOGIN)] {
            let rows = list.iter().cloned().map(|w| Worktree {
                is_current: w.path == current,
                ..w
            });
            b.worktrees.lists.insert(id.to_owned(), Ok(rows.collect()));
        }
        b.worktrees.changes = [(LOGIN.to_owned(), 3), (LONG.to_owned(), 12)].into();
        let login = RepoSnapshot {
            repo_id: "r2".to_owned(),
            path: LOGIN.to_owned(),
            name: "shop-login".to_owned(),
            ..snapshot()
        };
        b.open_by_path.insert(LOGIN.to_owned(), Ok(login));
    }
    bridge
}

fn shop<'a>(cx: &'a mut TestAppContext, list: &[Worktree]) -> (Fixture, &'a mut VisualTestContext) {
    let f = Fixture::new(Some(bridge(list)));
    f.ex.run(f.store.open_repository(SHOP));
    let (_, window) = common::open(cx, &f);
    settle(window, &f);
    (f, window)
}

fn two() -> Vec<Worktree> {
    vec![row(SHOP, "main"), row(LOGIN, "feature/login")]
}

fn login_row() -> String {
    format!("tree-row-wt:{LOGIN}")
}

#[gpui::test]
fn a_click_opens_a_worktree_and_its_tab_says_what_it_is(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &two());
    assert!(shown(window, &format!("tree-row-wt:{SHOP}-mark-shown")));
    assert!(shown(window, &format!("{}-mark-changes", login_row())));
    assert!(!shown(window, "left-note"));
    click(window, &login_row());
    settle(window, &f);
    let s = f.state();
    assert_eq!(s.active_tab().unwrap().name, "shop-login");
    assert!(shown(window, "tab-glyph-worktree-repo:r2"));
    assert!(!shown(window, "tab-glyph-worktree-repo:r1"));
    // There the other row is the tab's own.
    assert!(shown(window, &format!("{}-mark-shown", login_row())));
}

#[gpui::test]
fn enter_opens_a_worktree(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &two());
    click(window, "sec-Worktrees");
    click(window, "sec-Worktrees");
    // From the section's header: the main folder, then the other one.
    press(window, "down");
    press(window, "down");
    press(window, "enter");
    settle(window, &f);
    assert_eq!(f.state().active_tab().unwrap().name, "shop-login");
}

#[gpui::test]
fn the_menu_opens_with_a_right_click_its_button_and_shift_f10(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &two());
    let menu = |f: &Fixture| f.state().worktree_menu.clone();
    let at = bounds(window, &login_row()).unwrap().center();
    window.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    window.run_until_parked();
    let open = menu(&f).expect("the menu of the right click");
    assert_eq!(open.path, LOGIN);
    assert!((open.x - f64::from(f32::from(at.x))).abs() < 0.5);
    f.store.close_menus();
    window.run_until_parked();
    click(window, &format!("icon-button-{}-menu", login_row()));
    assert_eq!(menu(&f).map(|m| m.path).as_deref(), Some(LOGIN));
    assert_eq!(f.state().tabs.len(), 1, "the button does not open it");
    f.store.close_menus();
    window.run_until_parked();
    click(window, "sec-Worktrees");
    click(window, "sec-Worktrees");
    press(window, "down");
    press(window, "down");
    press(window, "shift-f10");
    let open = menu(&f).expect("the menu of Shift+F10");
    assert_eq!(open.path, LOGIN);
    let row = bounds(window, &login_row()).unwrap();
    assert!((open.y - f64::from(f32::from(row.bottom()))).abs() < 1.0);
}

#[gpui::test]
fn with_one_folder_a_line_says_what_it_is_for(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &[row(SHOP, "main")]);
    // Closed at first: one line above the branches, with its button.
    assert!(!shown(window, "left-note"));
    assert!(shown(window, "icon-button-sec-action-Worktrees"));
    let top = |window: &mut VisualTestContext, id| bounds(window, id).unwrap().top();
    assert!(top(window, "sec-Worktrees") < top(window, "sec-Local"));
    click(window, "sec-Worktrees");
    assert_eq!(f.state().collapsed.get(MAIN_FOLDER_SECTION), Some(&false));
    assert!(shown(window, "left-note"));
    assert!(shown(window, &format!("tree-row-wt:{SHOP}")));
    for way in ["icon-button-sec-action-Worktrees", "left-link"] {
        click(window, way);
        assert_eq!(f.state().modal, Some(Modal::NewWorktree), "{way}");
        f.store.close_modal();
        window.run_until_parked();
    }
    // From the keyboard: the main folder, then the link.
    click(window, "sec-Worktrees");
    click(window, "sec-Worktrees");
    press(window, "down");
    press(window, "down");
    press(window, "enter");
    assert_eq!(f.state().modal, Some(Modal::NewWorktree));
    f.store.close_modal();
    window.run_until_parked();
    click(window, "sec-Worktrees");
    assert_eq!(f.state().collapsed.get(MAIN_FOLDER_SECTION), Some(&true));
    assert!(!shown(window, "left-note"));
}

#[gpui::test]
fn a_branch_of_another_worktree_is_marked(cx: &mut TestAppContext) {
    let (_f, _view, window) = common::demo(cx);
    assert!(shown(
        window,
        &format!("tree-row-b{}-elsewhere", lane::OAUTH)
    ));
    assert!(!shown(
        window,
        &format!("tree-row-b{}-elsewhere", lane::MAIN)
    ));
}

/// The left panel alone, 180 px wide.
struct Narrow(Entity<LeftPanel>);

impl Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        div().w(px(180.0)).h_full().child(self.0.clone())
    }
}

/// "…velop" is harder to read than nothing.
#[gpui::test]
fn a_short_branch_is_whole_or_not_shown(cx: &mut TestAppContext) {
    let branch = "develop";
    let names: Vec<String> = (3..=16).map(|n| "x".repeat(n)).collect();
    let list: Vec<Worktree> = std::iter::once(row(SHOP, "main"))
        .chain(names.iter().map(|n| row(&format!("/code/{n}"), branch)))
        .collect();
    let f = Fixture::new(Some(bridge(&list)));
    f.ex.run(f.store.open_repository(SHOP));
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&f.store), cx));
    let (_, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| LeftPanel::new(handle, window, cx))));
    window.simulate_resize(size(px(600.0), px(900.0)));
    settle(window, &f);
    let mut shown = 0;
    for name in &names {
        let id = format!("tree-row-wt:/code/{name}");
        let row = bounds(window, &id).unwrap();
        let words = bounds(window, &format!("{id}-branch")).unwrap();
        if words.top() < row.center().y {
            shown += 1;
            // Seven letters, each 0.6 of the font's size.
            let whole = gitaverse_ui_theme::metrics::font::CAPTION * (7.0 * 0.6);
            assert!(words.size.width >= whole, "{name}: {words:?}");
        }
    }
    assert!(shown > 0 && shown < names.len(), "{shown}");
}

#[gpui::test]
fn the_marks_stay_visible_in_a_narrow_panel_and_the_button_comes_with_the_pointer(
    cx: &mut TestAppContext,
) {
    let long = Worktree {
        locked: true,
        ..row(LONG, "feature/a-very-long-branch-name-that-does-not-fit")
    };
    let f = Fixture::new(Some(bridge(&[row(SHOP, "dev"), long])));
    f.ex.run(f.store.open_repository(SHOP));
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&f.store), cx));
    let (_, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| LeftPanel::new(handle, window, cx))));
    window.simulate_resize(size(px(600.0), px(900.0)));
    settle(window, &f);
    let id = format!("tree-row-wt:{LONG}");
    let row = bounds(window, &id).unwrap();
    assert!(row.right() <= px(180.0));
    let marks = [format!("{id}-mark-changes"), format!("{id}-mark-locked")];
    let button = format!("icon-button-{id}-menu");
    let whole = |window: &mut VisualTestContext, part: &str| {
        let b = bounds(window, part).unwrap_or_else(|| panic!("no {part}"));
        assert!(b.right() <= row.right(), "{part} is cut off: {b:?}");
        assert!(b.size.width > px(5.0));
    };
    for mark in &marks {
        whole(window, mark);
    }
    assert!(!shown(window, &button), "the name has its room");
    // No room for a few letters of the branch: it is on a second line, which is cut off.
    let mut on_the_row = |id: &str| {
        let branch = bounds(window, &format!("{id}-branch")).unwrap();
        branch.top() < bounds(window, id).unwrap().center().y
    };
    assert!(!on_the_row(&id));
    assert!(on_the_row(&format!("tree-row-wt:{SHOP}")));
    window.simulate_mouse_move(row.center(), None, Modifiers::none());
    window.run_until_parked();
    for part in marks.iter().chain([&button]) {
        whole(window, part);
    }
    click(window, &button);
    let menu = f.state().worktree_menu.as_ref().map(|m| m.path.clone());
    assert_eq!(menu.as_deref(), Some(LONG));
}

#[gpui::test]
fn a_branch_s_menu_opens_with_a_right_click_and_shift_f10(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &two());
    let menu = |f: &Fixture| f.state().branch_menu.clone();
    let right_click = |window: &mut VisualTestContext, id: &str| {
        let at = bounds(window, id).unwrap().center();
        window.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        window.run_until_parked();
    };
    right_click(window, "tree-row-b:main");
    let open = menu(&f).expect("the menu of the right click");
    assert_eq!((open.name.as_str(), open.remote.as_deref()), ("main", None));
    right_click(window, "tree-row-r:origin/main");
    assert_eq!(menu(&f).unwrap().full_name(), "origin/main");
    f.store.close_menus();
    window.run_until_parked();
    click(window, "tree-row-b:main");
    press(window, "shift-f10");
    assert_eq!(menu(&f).unwrap().name, "main");
}

#[gpui::test]
fn the_row_of_a_new_worktree_is_scrolled_into_view(cx: &mut TestAppContext) {
    let many: Vec<Worktree> = std::iter::once(row(SHOP, "main"))
        .chain((0..60).map(|n| row(&format!("/home/ana/code/shop-{n:02}"), &format!("b{n}"))))
        .collect();
    let (f, window) = shop(cx, &many);
    window.simulate_resize(size(px(1200.0), px(600.0)));
    window.run_until_parked();
    let last = "/home/ana/code/shop-59";
    assert!(!shown(window, &format!("tree-row-wt:{last}")));
    f.store.update(|s| {
        s.reveal_worktree = Some(last.to_owned());
        true
    });
    window.run_until_parked();
    let row = bounds(window, &format!("tree-row-wt:{last}")).expect("the row is there");
    let tree = bounds(window, "left-tree").unwrap();
    assert!(row.top() >= tree.top() && row.bottom() <= tree.bottom());
    assert!(f.state().reveal_worktree.is_none());
    // One that the top of the list shows leaves the section's title in view.
    f.store.update(|s| {
        s.reveal_worktree = Some("/home/ana/code/shop-05".to_owned());
        true
    });
    window.run_until_parked();
    assert!(shown(window, "tree-row-wt:/home/ana/code/shop-05"));
    let head = bounds(window, "sec-Worktrees").expect("the title is there");
    assert!(head.top() >= tree.top());
}

/// The folder was typed as `/tmp/x`; git lists `/private/tmp/x`.
#[gpui::test]
fn the_row_of_a_new_worktree_is_found_by_its_tab(cx: &mut TestAppContext) {
    let many: Vec<Worktree> = std::iter::once(row(SHOP, "main"))
        .chain((0..60).map(|n| row(&format!("/home/ana/code/shop-{n:02}"), &format!("b{n}"))))
        .chain([row(LOGIN, "feature/login")])
        .collect();
    let (f, window) = shop(cx, &many);
    window.simulate_resize(size(px(1200.0), px(600.0)));
    f.ex.run(f.store.open_repository(LOGIN));
    settle(window, &f);
    f.store.update(|s| {
        let typed = "/link/shop-login";
        let own = s.active;
        s.tabs[own].path = Some(typed.to_owned());
        s.reveal_worktree = Some(typed.to_owned());
        true
    });
    window.run_until_parked();
    let row = bounds(window, &login_row()).expect("the row is there");
    let tree = bounds(window, "left-tree").unwrap();
    assert!(row.top() >= tree.top() && row.bottom() <= tree.bottom());
    assert!(f.state().reveal_worktree.is_none());
}

#[gpui::test]
fn a_removed_worktree_says_so_and_opens_the_main_folder(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &two());
    click(window, &login_row());
    settle(window, &f);
    assert!(!shown(window, "banner"));
    {
        let bridge = f.bridge();
        let mut b = bridge.lock();
        b.worktrees.gone.push(LOGIN.to_owned());
        let gone = || bridge_error("Io", "Working directory not found");
        b.worktrees.lists.insert("r2".to_owned(), Err(gone()));
        b.next_refreshes = [Err(gone()), Err(gone())].into();
    }
    f.bridge().emit_changed("r2");
    settle(window, &f);
    assert!(shown(window, "banner"));
    assert_eq!(f.state().toasts.len(), 0);
    assert!(shown(
        window,
        "banner-detail:What you see is how it was before. This tab closes when you go to another one."
    ));
    assert!(!shown(window, &login_row()));
    f.store.update(|s| {
        s.summary = "Half a message".to_owned();
        true
    });
    window.run_until_parked();
    assert!(shown(
        window,
        "banner-detail:What you see is how it was before. Your commit message is still here: copy it \
         before you close this tab."
    ));
    f.store.update(|s| {
        s.summary = String::new();
        true
    });
    click(window, "button-banner-open");
    settle(window, &f);
    let s = f.state();
    assert_eq!(s.active_tab().unwrap().name, "shop");
    assert_eq!(s.tabs.len(), 1);
    assert!(!shown(window, "banner"));
}

#[gpui::test]
fn a_moved_worktree_says_where_it_is_and_opens_there(cx: &mut TestAppContext) {
    const MOVED: &str = "/code/work/login";
    let (f, window) = shop(cx, &two());
    click(window, &login_row());
    settle(window, &f);
    {
        let bridge = f.bridge();
        let mut b = bridge.lock();
        b.worktrees.gone.push(LOGIN.to_owned());
        let moved = (LOGIN.to_owned(), MOVED.to_owned());
        b.worktrees.moved.extend([moved]);
        let gone = || bridge_error("Io", "Working directory not found");
        b.worktrees.lists.insert("r2".to_owned(), Err(gone()));
        b.next_refreshes = [Err(gone()), Err(gone())].into();
    }
    f.bridge().emit_changed("r2");
    settle(window, &f);
    assert!(shown(window, "banner"));
    let snap = RepoSnapshot {
        repo_id: "r9".to_owned(),
        path: MOVED.to_owned(),
        name: "login".to_owned(),
        ..snapshot()
    };
    let opened = Ok(snap);
    let bridge = f.bridge();
    bridge.lock().open_by_path.insert(MOVED.to_owned(), opened);
    click(window, "button-banner-open");
    settle(window, &f);
    assert_eq!(f.state().active_tab().unwrap().path.as_deref(), Some(MOVED));
}

#[gpui::test]
fn the_row_s_tools_are_reached_with_tab(cx: &mut TestAppContext) {
    let (f, window) = shop(cx, &two());
    click(window, "sec-Worktrees");
    click(window, "sec-Worktrees");
    // The header's action, the main folder's row, then its menu button.
    tab(window);
    tab(window);
    tab(window);
    press(window, "enter");
    assert_eq!(
        f.state().worktree_menu.as_ref().map(|m| m.path.as_str()),
        Some(SHOP)
    );
}

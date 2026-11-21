//! The page overview and the page bar with a pen on GPUI's headless test platform
//! (rust-coding-standards.md §15.6): the card buttons are pen targets, a typed page name or
//! number is kept when the pen taps elsewhere, and the overview shows the current page's last
//! edit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::storage::MemoryImaginationFs;
use gitaverse_ui_imagination::view::TurnKind;
use gitaverse_ui_model::ThemeKind;
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px,
    size,
};

fn sel(selector: &str) -> &'static str {
    Box::leak(selector.to_owned().into_boxed_str())
}

fn bounds(window: &mut VisualTestContext, selector: &str) -> Option<Bounds<Pixels>> {
    window.debug_bounds(sel(selector))
}

fn click(window: &mut VisualTestContext, selector: &str) {
    let b = bounds(window, selector).unwrap_or_else(|| panic!("no element {selector}"));
    window.simulate_click(b.center(), Modifiers::none());
    window.run_until_parked();
}

/// A new drawing open in the editor.
fn editor(cx: &mut TestAppContext) -> (Entity<ImaginationView>, &mut VisualTestContext) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let fs = Arc::new(MemoryImaginationFs::new());
    let root = PathBuf::from("/repo");
    let (view, window) =
        cx.add_window_view(|window, cx| ImaginationView::new(&root, fs, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    // An active window, so a field hears that it lost the focus.
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    (view, window)
}

fn settle(window: &mut VisualTestContext) {
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
}

fn drag(window: &mut VisualTestContext, a: (f32, f32), b: (f32, f32)) {
    let c = bounds(window, "imagination-canvas").expect("the canvas");
    let at = |f: (f32, f32)| {
        point(
            c.origin.x + c.size.width * f.0,
            c.origin.y + c.size.height * f.1,
        )
    };
    window.simulate_mouse_down(at(a), MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(at(b), MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(at(b), MouseButton::Left, Modifiers::none());
    window.run_until_parked();
}

/// A pen tap on an empty spot of the page bar (its page name), which takes the focus off the
/// field being typed in.
fn tap_elsewhere(window: &mut VisualTestContext) {
    let bar = bounds(window, "page-bar").expect("the page bar");
    window.simulate_click(
        point(bar.origin.x + px(12.0), bar.center().y),
        Modifiers::none(),
    );
    window.run_until_parked();
}

fn page_names(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> Vec<String> {
    view.read_with(window, |v, _| {
        let pages = &v.editor().unwrap().notebook().pages;
        pages.iter().map(|p| p.name.clone()).collect()
    })
}

fn current_page(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> usize {
    view.read_with(window, |v, _| v.editor().unwrap().page())
}

#[gpui::test]
fn the_page_card_buttons_are_pen_targets(cx: &mut TestAppContext) {
    let (_view, window) = editor(cx);
    click(window, "icon-button-page-add");
    click(window, "icon-button-pages-overview");
    let card = bounds(window, "page-card-0").expect("the card");
    let keys = ["rename", "duplicate", "earlier", "later", "delete"];
    let mut previous: Option<Bounds<Pixels>> = None;
    for key in keys {
        let b = bounds(window, &format!("icon-button-page-{key}-0"))
            .unwrap_or_else(|| panic!("the {key} button"));
        assert!(
            b.size.width >= px(32.0) && b.size.height >= px(32.0),
            "{key}: {b:?}"
        );
        assert!(
            b.left() >= card.left() && b.right() <= card.right(),
            "{key}"
        );
        if let Some(p) = previous {
            assert!(
                p.right() <= b.left(),
                "{key} does not overlap its neighbour"
            );
        }
        previous = Some(b);
    }
}

#[gpui::test]
fn opening_a_page_drops_a_pending_delete(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    click(window, "icon-button-page-add");
    click(window, "icon-button-pages-overview");
    click(window, "icon-button-page-delete-1");
    assert!(bounds(window, "button-confirm-delete-page").is_some());
    click(window, "page-0");
    assert!(!view.read_with(window, |v, _| v.page_overview_open()));
    assert_eq!(page_names(&view, window).len(), 2, "the delete never ran");
    // Esc is not swallowed by a question that went away: it leaves the editor.
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(view.read_with(window, |v, _| v.editor().is_none()));
}

#[gpui::test]
fn a_typed_page_name_or_number_is_kept_when_the_pen_taps_elsewhere(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    click(window, "icon-button-page-add");
    click(window, "icon-button-pages-overview");
    click(window, "icon-button-page-rename-0");
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("Sketches");
    tap_elsewhere(window);
    assert_eq!(page_names(&view, window)[0], "Sketches");
    assert!(view.read_with(window, |v, _| v.page_overview_open()));

    // Esc still cancels.
    click(window, "icon-button-page-rename-0");
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("Nope");
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(page_names(&view, window)[0], "Sketches");

    // The page number: typed, then a tap elsewhere goes there.
    click(window, "icon-button-pages-overview");
    assert!(!view.read_with(window, |v, _| v.page_overview_open()));
    // (Renaming page 1 showed it.)
    assert_eq!(current_page(&view, window), 0);
    click(window, "page-number");
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("2");
    tap_elsewhere(window);
    assert_eq!(current_page(&view, window), 1);
    // Not a page: nothing happens and no error is shown for a tap away.
    click(window, "page-number");
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("9");
    tap_elsewhere(window);
    assert_eq!(current_page(&view, window), 1);
    assert!(view.read_with(window, |v, _| v.status().is_none_or(|s| !s.1)));
}

#[gpui::test]
fn the_overview_shows_the_current_pages_last_stroke(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    settle(window);
    assert!(view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
    drag(window, (0.3, 0.4), (0.7, 0.6));
    assert!(!view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
    // Opened at once after the stroke, before the thumbnail's delay passed.
    window.simulate_keystrokes("ctrl-shift-p");
    window.run_until_parked();
    assert!(view.read_with(window, |v, _| v.page_overview_open()));
    assert!(view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
}

#[gpui::test]
fn home_and_end_fade_even_to_the_next_page(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    click(window, "icon-button-page-add");
    click(window, "icon-button-page-add");
    settle(window);
    click(window, "icon-button-page-previous");
    settle(window);
    assert_eq!(current_page(&view, window), 1);
    window.simulate_keystrokes("home");
    assert_eq!(current_page(&view, window), 0);
    assert_eq!(
        view.read_with(window, |v, _| v.page_turn()),
        Some(TurnKind::Fade)
    );
    settle(window);
    click(window, "icon-button-page-next");
    settle(window);
    window.simulate_keystrokes("end");
    assert_eq!(current_page(&view, window), 2);
    assert_eq!(
        view.read_with(window, |v, _| v.page_turn()),
        Some(TurnKind::Fade)
    );
}

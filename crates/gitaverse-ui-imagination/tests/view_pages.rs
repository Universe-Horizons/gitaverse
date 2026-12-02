//! The page overview and the page bar with a pen on GPUI's headless test platform
//! (rust-coding-standards.md §15.6): the card buttons are pen targets, a typed page name or
//! number is kept when the pen taps elsewhere, the overview shows the current page's last
//! edit, and the page spread shows the pages beside the current one, turns to them and adds a
//! page without ever taking the pen from the page.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::storage::MemoryImaginationFs;
use gitaverse_ui_imagination::view::TurnKind;
use gitaverse_ui_model::ThemeKind;
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollWheelEvent, TestAppContext,
    TouchPhase, VisualTestContext, point, px, size,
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
    // Select all, to replace the field's text: `secondary` is Cmd on macOS (where the field
    // reads Ctrl+A as "to the start of the line") and Ctrl elsewhere.
    window.simulate_keystrokes("secondary-a");
    window.simulate_input("Sketches");
    tap_elsewhere(window);
    assert_eq!(page_names(&view, window)[0], "Sketches");
    assert!(view.read_with(window, |v, _| v.page_overview_open()));

    // Esc still cancels.
    click(window, "icon-button-page-rename-0");
    window.simulate_keystrokes("secondary-a");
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
    window.simulate_keystrokes("secondary-a");
    window.simulate_input("2");
    tap_elsewhere(window);
    assert_eq!(current_page(&view, window), 1);
    // Not a page: nothing happens and no error is shown for a tap away.
    click(window, "page-number");
    window.simulate_keystrokes("secondary-a");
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

/// The current page's card costs a full-canvas average on the foreground: with the overview
/// closed nothing shows it, so an edit does not draw it again; the overview opening does, and
/// while it is open an edit draws it after the delay.
#[gpui::test]
fn the_current_pages_card_is_drawn_only_for_the_overview(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    settle(window);
    assert!(view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
    drag(window, (0.3, 0.4), (0.7, 0.6));
    settle(window);
    assert!(!view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
    window.simulate_keystrokes("ctrl-shift-p");
    window.run_until_parked();
    assert!(view.read_with(window, |v, _| v.page_overview_open()));
    assert!(view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
    // Undo, the overview still open: drawn again once the edits settle.
    window.simulate_keystrokes("ctrl-z");
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 0);
    assert!(!view.read_with(window, |v, _| v.page_thumbnail_is_current(0)));
    settle(window);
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

/// The page's box in the window: the canvas origin plus the view transform's corners.
fn page_box(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> Bounds<Pixels> {
    let c = bounds(window, "imagination-canvas").expect("the canvas");
    let t = view.read_with(window, |v, _| v.editor().unwrap().view);
    let a = t.to_screen((0.0, 0.0));
    let b = t.to_screen(t.canvas);
    Bounds::from_corners(
        point(c.origin.x + px(a.0), c.origin.y + px(a.1)),
        point(c.origin.x + px(b.0), c.origin.y + px(b.1)),
    )
}

fn page_count(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> usize {
    view.read_with(window, |v, _| v.editor().unwrap().page_count())
}

fn strokes(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> usize {
    view.read_with(window, |v, _| v.editor().unwrap().drawing().stroke_count())
}

/// Whether any card of the page spread is on screen.
fn any_spread(window: &mut VisualTestContext) -> bool {
    bounds(window, "page-spread-add").is_some()
        || (0..8).any(|i| bounds(window, &format!("page-spread-{i}")).is_some())
}

/// A new drawing with `pages` pages, showing page `at` after settling.
fn notebook(
    cx: &mut TestAppContext,
    pages: usize,
    at: usize,
) -> (Entity<ImaginationView>, &mut VisualTestContext) {
    let (view, window) = editor(cx);
    for _ in 1..pages {
        click(window, "icon-button-page-add");
        settle(window);
    }
    window.simulate_keystrokes("home");
    settle(window);
    for _ in 0..at {
        window.simulate_keystrokes("pagedown");
        settle(window);
    }
    assert_eq!(current_page(&view, window), at);
    (view, window)
}

#[gpui::test]
fn the_spread_shows_the_neighbours_beside_the_page(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 3, 1);
    let page = page_box(&view, window);
    let left = bounds(window, "page-spread-0").expect("the page before");
    let right = bounds(window, "page-spread-2").expect("the page after");
    assert!(left.right() <= page.left(), "{left:?} {page:?}");
    assert!(right.left() >= page.right(), "{right:?} {page:?}");
    for b in [left, right] {
        assert!(
            b.size.width >= px(40.0) && b.size.height >= px(40.0),
            "{b:?}"
        );
    }
    // The current page has no card.
    assert!(bounds(window, "page-spread-1").is_none());
}

#[gpui::test]
fn a_tap_on_a_neighbour_turns_to_it(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 3, 1);
    click(window, "page-spread-2");
    assert_eq!(current_page(&view, window), 2);
    assert_eq!(
        view.read_with(window, |v, _| v.page_turn()),
        Some(TurnKind::Forward)
    );
    settle(window);
    click(window, "page-spread-1");
    assert_eq!(current_page(&view, window), 1);
    assert_eq!(
        view.read_with(window, |v, _| v.page_turn()),
        Some(TurnKind::Backward)
    );
}

#[gpui::test]
fn two_pages_away_is_behind_the_neighbour(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 5, 2);
    let near = bounds(window, "page-spread-3").expect("the next page");
    let far = bounds(window, "page-spread-4").expect("two pages on");
    assert!(far.left() >= near.right(), "{far:?} {near:?}");
    let near = bounds(window, "page-spread-1").expect("the previous page");
    let far = bounds(window, "page-spread-0").expect("two pages back");
    assert!(far.right() <= near.left(), "{far:?} {near:?}");
    click(window, "page-spread-4");
    assert_eq!(current_page(&view, window), 4);
    assert_eq!(
        view.read_with(window, |v, _| v.page_turn()),
        Some(TurnKind::Fade)
    );
}

#[gpui::test]
fn the_last_page_has_an_add_card(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    settle(window);
    let page = page_box(&view, window);
    let add = bounds(window, "page-spread-add").expect("the + card");
    assert!(add.left() >= page.right(), "{add:?} {page:?}");
    assert!(
        bounds(window, "page-spread-0").is_none(),
        "the current page"
    );
    click(window, "page-spread-add");
    assert_eq!(page_count(&view, window), 2);
    assert_eq!(current_page(&view, window), 1);
    assert_eq!(
        view.read_with(window, |v, _| v.page_turn()),
        Some(TurnKind::Forward)
    );
    settle(window);
    assert!(bounds(window, "page-spread-add").is_some());
    let before = bounds(window, "page-spread-0").expect("the first page, on the left");
    assert!(before.right() <= page_box(&view, window).left());
}

#[gpui::test]
fn the_pen_draws_on_the_page_not_the_spread(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 2, 0);
    let page = page_box(&view, window);
    assert!(bounds(window, "page-spread-1").is_some());
    let y = page.center().y;
    let inside = point(page.right() - px(4.0), y);
    window.simulate_mouse_down(page.center(), MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(inside, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(inside, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 1);
    assert_eq!(current_page(&view, window), 0);
    // Just off the paper, in the gutter: the canvas takes it (a stroke started there reaches
    // the page), not the next page's card.
    let gutter = point(page.right() + px(4.0), y);
    let back = point(page.right() - px(40.0), y);
    window.simulate_mouse_down(gutter, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(back, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(back, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 2);
    assert_eq!(current_page(&view, window), 0);
}

#[gpui::test]
fn turning_the_spread_on_leaves_it_room(cx: &mut TestAppContext) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let fs = Arc::new(MemoryImaginationFs::new());
    let root = PathBuf::from("/repo");
    let (view, window) =
        cx.add_window_view(|window, cx| ImaginationView::new(&root, fs, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    // The editor opens with the spread off: the page is fitted with no room beside it.
    view.update(window, ImaginationView::toggle_page_spread);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    click(window, "icon-button-page-add");
    settle(window);
    window.simulate_keystrokes("home");
    settle(window);
    assert!(!view.read_with(window, |v, _| v.prefs().page_spread));
    assert!(!any_spread(window));
    click(window, "chip-view-menu");
    click(window, "chip-view-page-spread");
    assert!(view.read_with(window, |v, _| v.prefs().page_spread));
    let page = page_box(&view, window);
    let next = bounds(window, "page-spread-1").expect("the next page, with room");
    assert!(next.left() >= page.right(), "{next:?} {page:?}");
}

#[gpui::test]
fn turning_the_spread_on_keeps_a_zoomed_view(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 2, 0);
    click(window, "chip-view-menu");
    click(window, "chip-view-page-spread");
    assert!(view.read_with(window, |v, _| !v.prefs().page_spread));
    // The artist zooms in a little, then turns the spread back on.
    let at = page_box(&view, window).center();
    window.simulate_mouse_move(at, None, Modifiers::none());
    window.simulate_event(ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0.0, 1.0)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    window.run_until_parked();
    let before = view.read_with(window, |v, _| v.editor().unwrap().view);
    assert!(before.zoom > 0.41, "{before:?}");
    if view.read_with(window, |v, _| v.popover().is_none()) {
        click(window, "chip-view-menu");
    }
    click(window, "chip-view-page-spread");
    assert!(view.read_with(window, |v, _| v.prefs().page_spread));
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().view),
        before
    );
}

#[gpui::test]
fn a_tap_on_a_neighbour_closes_the_popover(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 3, 1);
    click(window, "chip-view-menu");
    assert!(view.read_with(window, |v, _| v.popover().is_some()));
    click(window, "page-spread-2");
    assert_eq!(current_page(&view, window), 2);
    assert!(view.read_with(window, |v, _| v.popover().is_none()));
}

#[gpui::test]
fn the_spread_hides_under_the_overview_and_when_off(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 3, 1);
    assert!(any_spread(window));
    click(window, "icon-button-pages-overview");
    assert!(!any_spread(window));
    click(window, "icon-button-pages-overview-close");
    assert!(any_spread(window));
    click(window, "chip-view-menu");
    click(window, "chip-view-page-spread");
    assert!(!view.read_with(window, |v, _| v.prefs().page_spread));
    assert!(!any_spread(window));
    click(window, "chip-view-page-spread");
    assert!(view.read_with(window, |v, _| v.prefs().page_spread));
    assert!(any_spread(window));
}

#[gpui::test]
fn the_neighbours_pictures_are_blurred_and_follow_edits(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 3, 1);
    settle(window);
    assert!(view.read_with(window, |v, _| v.page_spread_picture_is_current(0)));
    assert!(view.read_with(window, |v, _| v.page_spread_picture_is_current(2)));
    let page = page_box(&view, window);
    let (a, b) = (
        point(page.left() + page.size.width * 0.3, page.center().y),
        point(page.left() + page.size.width * 0.7, page.center().y),
    );
    window.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 1);
    window.simulate_keystrokes("pagedown");
    settle(window);
    assert_eq!(current_page(&view, window), 2);
    assert!(view.read_with(window, |v, _| v.page_spread_picture_is_current(1)));
}

#[gpui::test]
fn the_wheel_over_a_neighbour_still_zooms(cx: &mut TestAppContext) {
    let (view, window) = notebook(cx, 2, 1);
    let card = bounds(window, "page-spread-0").expect("the page before");
    let before = view.read_with(window, |v, _| v.editor().unwrap().view.zoom);
    window.simulate_mouse_move(card.center(), None, Modifiers::none());
    window.simulate_event(ScrollWheelEvent {
        position: card.center(),
        delta: ScrollDelta::Lines(point(0.0, 1.0)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    window.run_until_parked();
    let after = view.read_with(window, |v, _| v.editor().unwrap().view.zoom);
    assert!(after > before * 1.1, "{before} -> {after}");
    // A press there does not draw.
    window.simulate_mouse_down(card.center(), MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(card.center(), MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 0);
}

#[gpui::test]
fn the_spread_shows_when_the_pane_opens_at_the_default_view_size(cx: &mut TestAppContext) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let fs = Arc::new(MemoryImaginationFs::new());
    let root = PathBuf::from("/repo");
    let (view, window) =
        cx.add_window_view(|window, cx| ImaginationView::new(&root, fs, window, cx));
    // The window that makes the canvas pane exactly the editor's default view (1200 x 800):
    // the first sizing then changes no size, and the spread must still show.
    window.simulate_resize(size(px(1520.0), px(888.0)));
    window.run_until_parked();
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    let c = bounds(window, "imagination-canvas").expect("the canvas");
    let default_view = view.read_with(window, |v, _| v.editor().unwrap().view.view);
    assert_eq!(
        (f32::from(c.size.width), f32::from(c.size.height)),
        default_view
    );
    assert!(bounds(window, "page-spread-add").is_some());
}

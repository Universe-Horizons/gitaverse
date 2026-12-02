//! Pen-only use of the editor on GPUI's headless test platform (rust-coding-standards.md
//! §15.6): the hand, zoom and rotate tools, the navigation puck, the pen's barrel buttons, a
//! trackpad pinch, taps that leave dots, the pressure curve, smoothing and its "Classic
//! smoothing" chip, brush presets kept in the settings, the hover outline, "Fit to my hand" (the curve set from how a scripted pen
//! pressed in the session; which strokes measure the hand), and the Pen popover in the
//! smallest window (its foot in sight, its body scrolling).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    clippy::assert_is_empty,
    clippy::many_single_char_names
)]

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::editor::Tool;
use gitaverse_ui_imagination::feel::{FIT_MIN_SAMPLES, HandPressures, PressureCurve};
use gitaverse_ui_imagination::model::{BrushKind, PressureDrives};
use gitaverse_ui_imagination::navigation::{PUCK_MARGIN, PUCK_RADIUS, PuckPlace, TAP_ZOOM};
use gitaverse_ui_imagination::prefs::Prefs;
use gitaverse_ui_imagination::pressure::diag::{PressureSteps, SampleKind, StrokeStats};
use gitaverse_ui_imagination::pressure::{PenInput, PenSample, PressureSource};
use gitaverse_ui_imagination::storage::MemoryImaginationFs;
use gitaverse_ui_imagination::transform::ViewTransform;
use gitaverse_ui_imagination::view::{
    Popover, Slider, fit_text, last_stroke_text, pressure_hint, steps_text, top_text,
};
use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_model::imagination::{ImaginationPrefs, MemoryImaginationPrefs};
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, NavigationDirection, PinchEvent,
    Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext,
    point, px, size,
};

fn sel(selector: &str) -> &'static str {
    Box::leak(selector.to_owned().into_boxed_str())
}

fn bounds(window: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    window
        .debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("no element {selector}"))
}

fn click(window: &mut VisualTestContext, selector: &str) {
    let b = bounds(window, selector);
    window.simulate_click(b.center(), Modifiers::none());
    window.run_until_parked();
}

/// A new drawing open in the editor, with the settings kept in `prefs`.
fn editor<'a>(
    cx: &'a mut TestAppContext,
    prefs: &MemoryImaginationPrefs,
) -> (Entity<ImaginationView>, &'a mut VisualTestContext) {
    editor_with(cx, prefs, None)
}

/// A new drawing open in the editor, with the settings kept in `prefs` and, when given, the
/// pen read through `pen` instead of the window's own source (the test platform has none).
fn editor_with<'a>(
    cx: &'a mut TestAppContext,
    prefs: &MemoryImaginationPrefs,
    pen: Option<PenInput>,
) -> (Entity<ImaginationView>, &'a mut VisualTestContext) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let fs = Arc::new(MemoryImaginationFs::new());
    let prefs: Arc<dyn ImaginationPrefs> = Arc::new(prefs.clone());
    let (view, window) = cx.add_window_view(|window, cx| {
        let view =
            ImaginationView::new(PathBuf::from("/repo"), fs, window, cx).with_prefs(prefs, cx);
        match pen {
            Some(pen) => view.with_pen_input(pen),
            None => view,
        }
    });
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    assert!(view.read_with(window, |v, _| v.editor().is_some()));
    (view, window)
}

/// A point of the canvas at fractions of its size.
fn at(window: &mut VisualTestContext, f: (f32, f32)) -> Point<Pixels> {
    let c = bounds(window, "imagination-canvas");
    point(
        c.origin.x + c.size.width * f.0,
        c.origin.y + c.size.height * f.1,
    )
}

/// Presses `button` at `from`, moves to `to` in steps and lets go.
fn drag_with(
    window: &mut VisualTestContext,
    button: MouseButton,
    from: Point<Pixels>,
    to: Point<Pixels>,
    mods: Modifiers,
) {
    window.simulate_mouse_down(from, button, mods);
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        window.simulate_mouse_move(p, button, mods);
    }
    window.simulate_mouse_up(to, button, mods);
    window.run_until_parked();
}

fn view_of(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> ViewTransform {
    view.read_with(window, |v, _| v.editor().unwrap().view)
}

fn tool(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> Tool {
    view.read_with(window, |v, _| v.editor().unwrap().tool())
}

fn strokes(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> usize {
    view.read_with(window, |v, _| v.editor().unwrap().drawing().stroke_count())
}

fn close(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

#[gpui::test]
fn the_hand_tool_pans_and_never_draws(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    click(window, "tool-hand");
    assert_eq!(tool(&view, window), Tool::Hand);
    let before = view_of(&view, window);
    let (a, b) = (at(window, (0.4, 0.4)), at(window, (0.6, 0.5)));
    drag_with(window, MouseButton::Left, a, b, Modifiers::none());
    let after = view_of(&view, window);
    assert_eq!(strokes(&view, window), 0);
    assert!(close(after.pan.0 - before.pan.0, f32::from(b.x - a.x), 0.5));
    assert!(close(after.pan.1 - before.pan.1, f32::from(b.y - a.y), 0.5));
    // A tap with the hand leaves no dot either.
    let p = at(window, (0.5, 0.5));
    window.simulate_click(p, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 0);
    // One more tap on the tool brings back the ink pen; the keys do the same.
    click(window, "tool-hand");
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Ink));
    window.simulate_keystrokes("v");
    assert_eq!(tool(&view, window), Tool::Hand);
    window.simulate_keystrokes("v");
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Ink));
}

#[gpui::test]
fn the_zoom_tool_taps_in_and_out_scrubs_and_fits_on_a_double_tap(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    window.simulate_keystrokes("z");
    assert_eq!(tool(&view, window), Tool::Zoom);
    let fitted = view_of(&view, window);
    let c = bounds(window, "imagination-canvas");
    // A tap zooms in around the tapped point: that point stays under the pen.
    let p = at(window, (0.3, 0.3));
    let local = (f32::from(p.x - c.origin.x), f32::from(p.y - c.origin.y));
    let q = fitted.to_canvas(local);
    window.simulate_click(p, Modifiers::none());
    window.run_until_parked();
    let zoomed = view_of(&view, window);
    assert!(
        close(zoomed.zoom, fitted.zoom * TAP_ZOOM, 1e-3),
        "{}",
        zoomed.zoom
    );
    let s = zoomed.to_screen(q);
    assert!(close(s.0, local.0, 0.5) && close(s.1, local.1, 0.5));
    assert_eq!(strokes(&view, window), 0);
    // With Alt it zooms out.
    window.simulate_click(p, Modifiers::alt());
    window.run_until_parked();
    assert!(close(view_of(&view, window).zoom, fitted.zoom, 1e-3));
    // The panel's toggle makes taps zoom out.
    click(window, "chip-zoom-tap-out");
    window.simulate_click(p, Modifiers::none());
    window.run_until_parked();
    assert!(close(
        view_of(&view, window).zoom,
        fitted.zoom / TAP_ZOOM,
        1e-3
    ));
    click(window, "chip-zoom-tap-in");
    // Dragging up zooms in continuously; down zooms out.
    let before = view_of(&view, window).zoom;
    let (a, b) = (at(window, (0.5, 0.6)), at(window, (0.5, 0.3)));
    drag_with(window, MouseButton::Left, a, b, Modifiers::none());
    let up = view_of(&view, window).zoom;
    assert!(up > before * 2.0, "{before} -> {up}");
    drag_with(window, MouseButton::Left, b, a, Modifiers::none());
    assert!(close(view_of(&view, window).zoom, before, before * 0.01));
    // A double tap on the tool fits the drawing.
    let tool_at = bounds(window, "tool-zoom").center();
    window.simulate_event(MouseDownEvent {
        position: tool_at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    window.simulate_mouse_up(tool_at, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(view_of(&view, window).zoom, fitted.zoom);
    assert_eq!(tool(&view, window), Tool::Zoom);
}

#[gpui::test]
fn the_rotate_tool_turns_snaps_and_resets_on_a_tap(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    window.simulate_keystrokes("r");
    assert_eq!(tool(&view, window), Tool::Rotate);
    // A quarter turn around the centre, from the right to the bottom.
    let (a, b) = (at(window, (0.8, 0.5)), at(window, (0.5, 0.9)));
    window.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    for i in 1..=12 {
        let t = i as f32 / 12.0 * std::f32::consts::FRAC_PI_2;
        let c = at(window, (0.5, 0.5));
        let r = f32::from(a.x - c.x);
        let p = point(c.x + px(r * t.cos()), c.y + px(r * t.sin()));
        window.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    window.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    let deg = view_of(&view, window).rotation_degrees();
    assert_eq!(deg, 90.0, "near a right angle it rests on it");
    assert_eq!(strokes(&view, window), 0);
    // Shift: 15° steps.
    let c = at(window, (0.5, 0.5));
    let a = at(window, (0.8, 0.5));
    let r = f32::from(a.x - c.x);
    let t = 20f32.to_radians();
    let b = point(c.x + px(r * t.cos()), c.y + px(r * t.sin()));
    drag_with(window, MouseButton::Left, a, b, Modifiers::shift());
    let deg = view_of(&view, window).rotation_degrees();
    assert!(deg == 105.0 || deg == 120.0, "{deg}");
    // A tap resets the rotation.
    let tap = at(window, (0.3, 0.3));
    window.simulate_click(tap, Modifiers::none());
    window.run_until_parked();
    assert_eq!(view_of(&view, window).rotation, 0.0);
    // The top bar's 0° button too.
    drag_with(window, MouseButton::Left, a, b, Modifiers::none());
    assert_ne!(view_of(&view, window).rotation, 0.0);
    click(window, "reset-rotation");
    assert_eq!(view_of(&view, window).rotation, 0.0);
}

#[gpui::test]
fn the_puck_pans_zooms_twists_fits_and_shows_100_percent(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    let fitted = view_of(&view, window);
    let puck = bounds(window, "nav-puck");
    let c = puck.center();
    // The centre pans (with the ink pen in the hand: the puck never draws).
    drag_with(
        window,
        MouseButton::Left,
        c,
        point(c.x - px(80.0), c.y - px(40.0)),
        Modifiers::none(),
    );
    let panned = view_of(&view, window);
    assert!(close(panned.pan.0 - fitted.pan.0, -80.0, 0.5));
    assert!(close(panned.pan.1 - fitted.pan.1, -40.0, 0.5));
    assert_eq!(strokes(&view, window), 0);
    // The top of the ring, dragged up, zooms in.
    let top = point(c.x, c.y - px(36.0));
    drag_with(
        window,
        MouseButton::Left,
        top,
        point(top.x, top.y - px(120.0)),
        Modifiers::none(),
    );
    assert!(close(view_of(&view, window).zoom, fitted.zoom * 2.0, 1e-3));
    // The side of the ring, twisted a quarter turn, rotates.
    let side = point(c.x + px(36.0), c.y);
    window.simulate_mouse_down(side, MouseButton::Left, Modifiers::none());
    for i in 1..=10 {
        let t = i as f32 / 10.0 * std::f32::consts::FRAC_PI_2;
        let p = point(c.x + px(36.0 * t.cos()), c.y + px(36.0 * t.sin()));
        window.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    window.simulate_mouse_up(side, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(view_of(&view, window).rotation_degrees(), 90.0);
    assert_eq!(strokes(&view, window), 0);
    // 100% and Fit.
    click(window, "puck-actual");
    assert!(close(view_of(&view, window).zoom, 1.0, 1e-4));
    click(window, "puck-fit");
    assert_eq!(view_of(&view, window), fitted);
    // The View menu hides the puck, and the choice is saved.
    click(window, "chip-view-menu");
    assert_eq!(
        view.read_with(window, |v, _| v.popover()),
        Some(Popover::View)
    );
    click(window, "chip-view-puck");
    assert!(!view.read_with(window, |v, _| v.puck_visible()));
    assert!(window.debug_bounds("nav-puck").is_none());
}

#[gpui::test]
fn the_puck_undoes_and_redoes_the_last_change(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    // Under Fit and 100%: Undo, then Redo.
    let (fit, undo, redo) = (
        bounds(window, "puck-fit"),
        bounds(window, "puck-undo"),
        bounds(window, "puck-redo"),
    );
    assert!(undo.top() > fit.top() && redo.top() > fit.top());
    assert!(undo.left() < redo.left());
    // With nothing to undo, a click does nothing.
    click(window, "puck-undo");
    assert_eq!(strokes(&view, window), 0);
    let (a, b) = (at(window, (0.3, 0.3)), at(window, (0.5, 0.4)));
    drag_with(window, MouseButton::Left, a, b, Modifiers::none());
    assert_eq!(strokes(&view, window), 1);
    click(window, "puck-undo");
    assert_eq!(strokes(&view, window), 0);
    click(window, "puck-redo");
    assert_eq!(strokes(&view, window), 1);
}

/// Whether `inner` lies within `outer`, `margin` pixels in from every edge.
fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>, margin: f32) -> bool {
    let m = px(margin - 0.5);
    inner.origin.x >= outer.origin.x + m
        && inner.origin.y >= outer.origin.y + m
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width - m
        && inner.origin.y + inner.size.height <= outer.origin.y + outer.size.height - m
}

#[gpui::test]
fn the_puck_moves_by_its_grip_stays_inside_and_goes_back_to_the_corner(cx: &mut TestAppContext) {
    let prefs = MemoryImaginationPrefs::new();
    {
        let (view, window) = editor(cx, &prefs);
        let fitted = view_of(&view, window);
        let ring = bounds(window, "nav-puck");
        let grip = bounds(window, "nav-puck-grip");
        // The grip sits above the right of the ring, apart from it.
        assert!(grip.origin.y + grip.size.height <= ring.origin.y + px(0.5));
        assert!(grip.center().x > ring.center().x + px(PUCK_RADIUS * 0.2));
        // Dragging the grip up and left moves the whole puck by as much, and never the view.
        let g = grip.center();
        drag_with(
            window,
            MouseButton::Left,
            g,
            point(g.x - px(300.0), g.y - px(200.0)),
            Modifiers::none(),
        );
        let moved = bounds(window, "nav-puck");
        assert!(close(
            f32::from(moved.origin.x - ring.origin.x),
            -300.0,
            0.5
        ));
        assert!(close(
            f32::from(moved.origin.y - ring.origin.y),
            -200.0,
            0.5
        ));
        assert_eq!(view_of(&view, window), fitted);
        assert_eq!(strokes(&view, window), 0);
        let place = view.read_with(window, |v, _| v.puck_place());
        assert!(place.x < 1.0 && place.y < 1.0);
        // The ring still works where it went: its centre pans.
        let c = moved.center();
        drag_with(
            window,
            MouseButton::Left,
            c,
            point(c.x + px(40.0), c.y),
            Modifiers::none(),
        );
        assert!(close(
            view_of(&view, window).pan.0 - fitted.pan.0,
            40.0,
            0.5
        ));
        // A drag far past the canvas's top-left stops at its margin.
        let canvas = bounds(window, "imagination-canvas");
        let g = bounds(window, "nav-puck-grip").center();
        drag_with(
            window,
            MouseButton::Left,
            g,
            point(px(-2000.0), px(-2000.0)),
            Modifiers::none(),
        );
        assert_eq!(
            view.read_with(window, |v, _| v.puck_place()),
            PuckPlace { x: 0.0, y: 0.0 }
        );
        let grip = bounds(window, "nav-puck-grip");
        assert!(close(
            f32::from(grip.origin.y - canvas.origin.y),
            PUCK_MARGIN,
            0.5
        ));
        // Somewhere in the middle, then a smaller window: the puck stays inside the canvas.
        let g = grip.center();
        drag_with(
            window,
            MouseButton::Left,
            g,
            point(g.x + px(500.0), g.y + px(300.0)),
            Modifiers::none(),
        );
        let place = view.read_with(window, |v, _| v.puck_place());
        assert!(place.x > 0.0 && place.x < 1.0 && place.y > 0.0 && place.y < 1.0);
        window.simulate_resize(size(px(900.0), px(620.0)));
        window.run_until_parked();
        let canvas = bounds(window, "imagination-canvas");
        assert!(inside(bounds(window, "nav-puck"), canvas, PUCK_MARGIN));
        assert!(inside(bounds(window, "nav-puck-grip"), canvas, PUCK_MARGIN));
        // The page bar is under the canvas, not over it: the puck stays clear of it.
        let bar = bounds(window, "page-bar");
        let puck = bounds(window, "nav-puck");
        assert!(canvas.origin.y + canvas.size.height <= bar.origin.y + px(0.5));
        assert!(puck.origin.y + puck.size.height <= bar.origin.y);
        window.simulate_resize(size(px(1440.0), px(900.0)));
        window.run_until_parked();
        // The place is saved.
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        let saved = Prefs::from_json(&prefs.value().expect("saved"));
        assert!(close(saved.puck_at.x, place.x, 1e-3) && close(saved.puck_at.y, place.y, 1e-3));
    }
    // A new view finds the puck where it was left; a double tap on its grip puts it back.
    let (view, window) = editor(cx, &prefs);
    let place = view.read_with(window, |v, _| v.puck_place());
    assert_ne!(place, PuckPlace::CORNER);
    let g = bounds(window, "nav-puck-grip").center();
    window.simulate_event(MouseDownEvent {
        position: g,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    window.simulate_mouse_up(g, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(
        view.read_with(window, |v, _| v.puck_place()),
        PuckPlace::CORNER
    );
    let canvas = bounds(window, "imagination-canvas");
    let ring = bounds(window, "nav-puck");
    assert!(close(
        f32::from(canvas.origin.x + canvas.size.width - (ring.origin.x + ring.size.width)),
        PUCK_MARGIN,
        0.5
    ));
    // Moved again, the View menu puts it back too.
    let g = bounds(window, "nav-puck-grip").center();
    drag_with(
        window,
        MouseButton::Left,
        g,
        point(g.x - px(200.0), g.y - px(100.0)),
        Modifiers::none(),
    );
    assert_ne!(
        view.read_with(window, |v, _| v.puck_place()),
        PuckPlace::CORNER
    );
    click(window, "chip-view-menu");
    click(window, "button-view-puck-corner");
    assert_eq!(
        view.read_with(window, |v, _| v.puck_place()),
        PuckPlace::CORNER
    );
}

#[gpui::test]
fn barrel_buttons_pan_and_zoom_while_hovering_or_drawing(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    let fitted = view_of(&view, window);
    // The lower button (middle) pans.
    let (a, b) = (at(window, (0.5, 0.5)), at(window, (0.55, 0.6)));
    drag_with(window, MouseButton::Middle, a, b, Modifiers::none());
    let panned = view_of(&view, window);
    assert!(close(
        panned.pan.0 - fitted.pan.0,
        f32::from(b.x - a.x),
        0.5
    ));
    assert_eq!(strokes(&view, window), 0);
    // The upper button (right) zooms like the zoom tool: up zooms in, around the press.
    let (a, b) = (at(window, (0.4, 0.6)), at(window, (0.4, 0.4)));
    let c = bounds(window, "imagination-canvas");
    let local = (f32::from(a.x - c.origin.x), f32::from(a.y - c.origin.y));
    let q = panned.to_canvas(local);
    drag_with(window, MouseButton::Right, a, b, Modifiers::none());
    let zoomed = view_of(&view, window);
    assert!(zoomed.zoom > panned.zoom * 1.5);
    let s = zoomed.to_screen(q);
    assert!(close(s.0, local.0, 0.5) && close(s.1, local.1, 0.5));
    assert_eq!(strokes(&view, window), 0);
    // Pressed while the tip draws: the stroke so far is kept, then the button pans; releasing
    // the barrel button ends the pan, the tip's release does nothing more.
    let p0 = at(window, (0.3, 0.3));
    window.simulate_mouse_down(p0, MouseButton::Left, Modifiers::none());
    for i in 1..=6 {
        let p = point(p0.x + px(10.0 * i as f32), p0.y);
        window.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    let here = point(p0.x + px(60.0), p0.y);
    window.simulate_mouse_down(here, MouseButton::Middle, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 1, "the stroke so far is kept");
    let before = view_of(&view, window).pan;
    window.simulate_mouse_move(
        point(here.x + px(30.0), here.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.simulate_mouse_up(
        point(here.x + px(30.0), here.y),
        MouseButton::Middle,
        Modifiers::none(),
    );
    window.simulate_mouse_move(
        point(here.x + px(60.0), here.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.simulate_mouse_up(
        point(here.x + px(60.0), here.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.run_until_parked();
    assert!(close(view_of(&view, window).pan.0 - before.0, 30.0, 0.5));
    assert_eq!(strokes(&view, window), 1);
    // Back and forward buttons undo and redo.
    let navigate = |window: &mut VisualTestContext, d| {
        let p = at(window, (0.5, 0.5));
        window.simulate_mouse_down(p, MouseButton::Navigate(d), Modifiers::none());
        window.simulate_mouse_up(p, MouseButton::Navigate(d), Modifiers::none());
        window.run_until_parked();
    };
    navigate(window, NavigationDirection::Back);
    assert_eq!(strokes(&view, window), 0);
    navigate(window, NavigationDirection::Forward);
    assert_eq!(strokes(&view, window), 1);
}

#[gpui::test]
fn a_pinch_zooms_around_its_centre(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    let before = view_of(&view, window);
    let p = at(window, (0.25, 0.35));
    window.simulate_mouse_move(p, None, Modifiers::none());
    window.simulate_event(PinchEvent {
        position: p,
        delta: 0.5,
        modifiers: Modifiers::none(),
        phase: TouchPhase::Moved,
    });
    window.run_until_parked();
    let after = view_of(&view, window);
    assert!(close(after.zoom, before.zoom * 1.5, 1e-3), "{}", after.zoom);
    let c = bounds(window, "imagination-canvas");
    let local = (f32::from(p.x - c.origin.x), f32::from(p.y - c.origin.y));
    let s = after.to_screen(before.to_canvas(local));
    assert!(close(s.0, local.0, 0.5) && close(s.1, local.1, 0.5));
}

#[gpui::test]
fn a_tap_leaves_a_round_dot_and_a_held_rail_tool_comes_back(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    let p = at(window, (0.5, 0.5));
    window.simulate_mouse_down(p, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(
        point(p.x + px(1.0), p.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.simulate_mouse_up(
        point(p.x + px(1.0), p.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.run_until_parked();
    let points = view.read_with(window, |v, _| {
        v.editor().unwrap().drawing().layers[0].strokes[0]
            .points
            .clone()
    });
    assert_eq!(points.len(), 1, "a dot: {points:?}");
    // Holding the hand tool's button and dragging onto the canvas pans, then the ink pen
    // comes back.
    let before = view_of(&view, window).pan;
    let rail = bounds(window, "tool-hand").center();
    window.simulate_mouse_down(rail, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(tool(&view, window), Tool::Hand);
    let (a, b) = (at(window, (0.3, 0.5)), at(window, (0.4, 0.5)));
    window.simulate_mouse_move(a, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert!(close(
        view_of(&view, window).pan.0 - before.0,
        f32::from(b.x - a.x),
        0.5
    ));
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Ink));
    assert_eq!(strokes(&view, window), 1);
}

#[gpui::test]
fn the_pressure_curve_and_smoothing_shape_the_stored_points(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    window.simulate_keystrokes("p");
    click(window, "chip-pen-settings");
    assert_eq!(
        view.read_with(window, |v, _| v.popover()),
        Some(Popover::Pen)
    );
    assert!(window.debug_bounds("pen-preview").is_some());
    // The largest minimum: every stored pressure is at least 0.9 (the pencil has no taper).
    view.update(window, |v, _| {
        v.set_slider_fraction(Slider::MinPressure, 1.0);
    });
    let curve = view.read_with(window, |v, _| v.editor().unwrap().pressure_curve());
    assert_eq!(curve.min, 0.9);
    window.simulate_keystrokes("escape");
    assert_eq!(view.read_with(window, |v, _| v.popover()), None);
    let (a, b) = (at(window, (0.2, 0.3)), at(window, (0.7, 0.3)));
    drag_with(window, MouseButton::Left, a, b, Modifiers::none());
    let pressures: Vec<f32> = view.read_with(window, |v, _| {
        v.editor().unwrap().drawing().layers[0].strokes[0]
            .points
            .iter()
            .map(|p| p.pressure)
            .collect()
    });
    assert!(pressures.iter().all(|p| *p >= 0.9), "{pressures:?}");
    // Smoothing 0 stores the pen's path as it came (a zigzag keeps its corners).
    let zigzag = |window: &mut VisualTestContext| {
        let c = bounds(window, "imagination-canvas");
        let o = point(c.origin.x + px(300.0), c.origin.y + px(500.0));
        window.simulate_mouse_down(o, MouseButton::Left, Modifiers::none());
        let mut last = o;
        for i in 1..=24 {
            let y = if i % 2 == 0 { 0.0 } else { 12.0 };
            last = point(o.x + px(i as f32 * 12.0), o.y + px(y));
            window.simulate_mouse_move(last, MouseButton::Left, Modifiers::none());
        }
        window.simulate_mouse_up(last, MouseButton::Left, Modifiers::none());
        window.run_until_parked();
        last
    };
    let spread = |view: &Entity<ImaginationView>, window: &mut VisualTestContext| {
        view.read_with(window, |v, _| {
            let e = v.editor().unwrap();
            let s = e.drawing().layers[0].strokes.last().unwrap();
            let ys: Vec<f32> = s.points.iter().map(|p| p.y).collect();
            let (lo, hi) = ys
                .iter()
                .fold((f32::MAX, f32::MIN), |(lo, hi), y| (lo.min(*y), hi.max(*y)));
            (hi - lo, *s.points.last().unwrap())
        })
    };
    let ends_at_the_pen =
        |view: &Entity<ImaginationView>,
         window: &mut VisualTestContext,
         last: Point<Pixels>,
         end: gitaverse_ui_imagination::model::StrokePoint| {
            let c = bounds(window, "imagination-canvas");
            let local = (
                f32::from(last.x - c.origin.x),
                f32::from(last.y - c.origin.y),
            );
            let pen = view_of(view, window).to_canvas(local);
            assert!(
                close(end.x, pen.0, 0.02) && close(end.y, pen.1, 0.02),
                "{end:?} {pen:?}"
            );
        };
    view.update(window, |v, _| {
        v.set_slider_fraction(Slider::Smoothing, 0.0);
    });
    zigzag(window);
    let (raw, _) = spread(&view, window);
    let zoom = view_of(&view, window).zoom;
    assert!(close(raw, 12.0 / zoom, 0.05), "{raw} vs {}", 12.0 / zoom);
    // At the default of 20 the averaging stabilizer keeps a zigzag the hand meant: its
    // corners are cusps, which stay in place (the jitter filter before it holds each within
    // its leash of the pen), and the stroke ends at the pen's last point.
    view.update(window, |v, _| {
        v.set_slider_fraction(Slider::Smoothing, 0.2);
    });
    let last = zigzag(window);
    let (steadied, end) = spread(&view, window);
    assert!(
        steadied > raw - 2.0 * 0.75 / zoom - 0.05,
        "{steadied} vs {raw}"
    );
    ends_at_the_pen(&view, window, last, end);
    // At 100 the stroke trails the pen on a string and is smoother (the averaging steadies
    // what the string gives), and still ends at the pen's last point.
    view.update(window, |v, _| {
        v.set_slider_fraction(Slider::Smoothing, 1.0);
    });
    let last = zigzag(window);
    let (smooth, end) = spread(&view, window);
    assert!(smooth < raw * 0.8, "{smooth} vs {raw}");
    ends_at_the_pen(&view, window, last, end);
    // With "Classic smoothing" on the stroke is what it was before the averaging stabilizer:
    // at 100 it trails the pen on the same string, as smooth, and ends at the pen.
    assert!(!view.read_with(window, |v, _| {
        v.editor()
            .unwrap()
            .brush_settings(BrushKind::Pencil)
            .classic_smoothing
    }));
    click(window, "chip-brush-classic");
    let pencil = view.read_with(window, |v, _| {
        v.editor().unwrap().brush_settings(BrushKind::Pencil)
    });
    assert!(pencil.classic_smoothing);
    assert_eq!(pencil.smoothing, 1.0);
    let last = zigzag(window);
    let (classic, end) = spread(&view, window);
    assert!(classic < raw * 0.8, "{classic} vs {raw}");
    ends_at_the_pen(&view, window, last, end);
}

#[gpui::test]
fn the_classic_smoothing_chip_is_each_brushs_own_and_is_kept_in_the_settings(
    cx: &mut TestAppContext,
) {
    let prefs = MemoryImaginationPrefs::new();
    let classic = |view: &Entity<ImaginationView>, window: &mut VisualTestContext, brush| {
        view.read_with(window, |v, _| {
            v.editor().unwrap().brush_settings(brush).classic_smoothing
        })
    };
    {
        let (view, window) = editor(cx, &prefs);
        // The chip sits under the Smoothing slider, above what pressure drives.
        let (slider, chip, drives) = (
            bounds(window, "slider-smoothing"),
            bounds(window, "chip-brush-classic"),
            bounds(window, "chip-pressure-drives-size"),
        );
        assert!(slider.bottom() <= chip.top() && chip.bottom() <= drives.top());
        assert!(chip.left() >= slider.left() && chip.right() <= slider.right());
        // Off for every brush: the averaging stabilizer is the default.
        for brush in BrushKind::ALL {
            assert!(!classic(&view, window, brush), "{brush:?}");
        }
        // Turned on for the ink pen (the brush in hand), it is the ink pen's alone.
        assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Ink));
        click(window, "chip-brush-classic");
        assert!(classic(&view, window, BrushKind::Ink));
        window.simulate_keystrokes("p");
        assert!(!classic(&view, window, BrushKind::Pencil));
        // A second click turns it off again.
        click(window, "chip-brush-classic");
        assert!(classic(&view, window, BrushKind::Pencil));
        click(window, "chip-brush-classic");
        assert!(!classic(&view, window, BrushKind::Pencil));
        // The paint bucket and the navigation tools have no stabilizer to choose.
        for other in [Tool::Fill, Tool::Hand] {
            view.update(window, |v, cx| v.choose_tool(other, cx));
            window.run_until_parked();
            assert!(
                window.debug_bounds("chip-brush-classic").is_none(),
                "{other:?}"
            );
        }
        view.update(window, |v, cx| {
            v.choose_tool(Tool::Brush(BrushKind::Ink), cx);
        });
        window.run_until_parked();
        assert!(window.debug_bounds("chip-brush-classic").is_some());
        // It is saved with the brush's other settings.
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        let saved = prefs.value().expect("saved");
        assert!(saved.contains(r#""classic_smoothing":true"#), "{saved}");
        let saved = Prefs::from_json(&saved);
        assert!(saved.brushes[BrushKind::Ink.index()].classic_smoothing);
        assert!(!saved.brushes[BrushKind::Pencil.index()].classic_smoothing);
    }
    // A new view (another tab, the next start) restores it.
    let (view, window) = editor(cx, &prefs);
    assert!(classic(&view, window, BrushKind::Ink));
    assert!(!classic(&view, window, BrushKind::Marker));
    // Settings saved before the chip existed: every brush draws with the averaging stabilizer.
    let old = MemoryImaginationPrefs::new();
    let saved = r#"{"brush_rev": 3, "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.6, "pressure": "size", "tilt": false, "taper": true}}}"#;
    drop(old.save(saved.to_owned()));
    let (view, window) = editor(cx, &old);
    let ink = view.read_with(window, |v, _| {
        v.editor().unwrap().brush_settings(BrushKind::Ink)
    });
    assert!(!ink.classic_smoothing);
    assert_eq!(ink.smoothing, 0.6);
}

#[gpui::test]
fn the_taper_length_slider_is_each_brushs_own_and_strokes_keep_the_length_they_had(
    cx: &mut TestAppContext,
) {
    let prefs = MemoryImaginationPrefs::new();
    let length = |view: &Entity<ImaginationView>, window: &mut VisualTestContext, brush| {
        view.read_with(window, |v, _| {
            v.editor()
                .unwrap()
                .brush_settings(brush)
                .dynamics
                .taper_length
                .sizes()
        })
    };
    {
        let (view, window) = editor(cx, &prefs);
        assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Ink));
        // The ink pen's ends are tapered: the slider sits under the chip, in the panel's
        // column, at the default length.
        let (chip, slider) = (
            bounds(window, "chip-brush-taper"),
            bounds(window, "slider-taper-length"),
        );
        assert!(chip.bottom() <= slider.top());
        let size = bounds(window, "slider-size");
        assert!(slider.left() <= chip.left() && chip.right() <= slider.right());
        assert_eq!((slider.left(), slider.right()), (size.left(), size.right()));
        assert_eq!(length(&view, window, BrushKind::Ink), 2.5);
        // The far left of the slider is the shortest taper, the far right the longest, the
        // middle in between, in steps of half a brush size.
        window.simulate_click(
            point(slider.origin.x + px(1.0), slider.center().y),
            Modifiers::none(),
        );
        window.run_until_parked();
        assert_eq!(length(&view, window, BrushKind::Ink), 1.0);
        window.simulate_click(
            point(slider.right() - px(1.0), slider.center().y),
            Modifiers::none(),
        );
        window.run_until_parked();
        assert_eq!(length(&view, window, BrushKind::Ink), 8.0);
        window.simulate_click(slider.center(), Modifiers::none());
        window.run_until_parked();
        assert_eq!(length(&view, window, BrushKind::Ink), 4.5);
        // A drag over it passes through every step in between and ends on one.
        let (a, b) = (
            slider.center(),
            point(slider.origin.x + px(40.0), slider.center().y),
        );
        drag_with(window, MouseButton::Left, a, b, Modifiers::none());
        let dragged = length(&view, window, BrushKind::Ink);
        assert!(dragged < 4.5 && (dragged * 2.0).fract() == 0.0, "{dragged}");
        // The arrow keys move it one step.
        view.update(window, |v, _| {
            v.set_slider_fraction(Slider::TaperLength, 0.5);
        });
        assert_eq!(length(&view, window, BrushKind::Ink), 4.5);
        window.simulate_click(slider.center(), Modifiers::none());
        window.simulate_keystrokes("right");
        assert_eq!(length(&view, window, BrushKind::Ink), 5.0);
        window.simulate_keystrokes("left left");
        assert_eq!(length(&view, window, BrushKind::Ink), 4.0);

        // A stroke records the length it is drawn with; moving the slider afterwards does not
        // change it.
        let (a, b) = (at(window, (0.2, 0.3)), at(window, (0.7, 0.3)));
        drag_with(window, MouseButton::Left, a, b, Modifiers::none());
        view.update(window, |v, _| {
            v.set_slider_fraction(Slider::TaperLength, 1.0);
        });
        let (a, b) = (at(window, (0.2, 0.5)), at(window, (0.7, 0.5)));
        drag_with(window, MouseButton::Left, a, b, Modifiers::none());
        let drawn: Vec<f32> = view.read_with(window, |v, _| {
            v.editor().unwrap().drawing().layers[0]
                .strokes
                .iter()
                .map(|s| s.dynamics().taper_length.sizes())
                .collect()
        });
        assert_eq!(drawn, [4.0, 8.0]);

        // Without the tapered ends there is no length to set: the slider is gone and comes
        // back with the chip, at the length it had.
        click(window, "chip-brush-taper");
        assert!(window.debug_bounds("slider-taper-length").is_none());
        click(window, "chip-brush-taper");
        assert!(window.debug_bounds("slider-taper-length").is_some());
        assert_eq!(length(&view, window, BrushKind::Ink), 8.0);

        // The pencil has no tapered ends until its chip is on, and then its own length.
        window.simulate_keystrokes("p");
        assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Pencil));
        assert!(window.debug_bounds("slider-taper-length").is_none());
        click(window, "chip-brush-taper");
        assert_eq!(length(&view, window, BrushKind::Pencil), 2.5);
        view.update(window, |v, _| {
            v.set_slider_fraction(Slider::TaperLength, 0.0);
        });
        assert_eq!(length(&view, window, BrushKind::Pencil), 1.0);
        assert_eq!(length(&view, window, BrushKind::Ink), 8.0);
        // The paint bucket and the navigation tools have no tapers.
        for other in [Tool::Fill, Tool::Hand] {
            view.update(window, |v, cx| v.choose_tool(other, cx));
            window.run_until_parked();
            assert!(
                window.debug_bounds("slider-taper-length").is_none(),
                "{other:?}"
            );
        }
        view.update(window, |v, cx| {
            v.choose_tool(Tool::Brush(BrushKind::Ink), cx);
        });
        window.run_until_parked();
        assert!(window.debug_bounds("slider-taper-length").is_some());

        // Both are saved with the brush's other settings.
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        let saved = Prefs::from_json(&prefs.value().expect("saved"));
        let kept = |kind: BrushKind| saved.brushes[kind.index()].dynamics.taper_length.sizes();
        assert_eq!(
            [
                kept(BrushKind::Ink),
                kept(BrushKind::Pencil),
                kept(BrushKind::Marker)
            ],
            [8.0, 1.0, 2.5]
        );
    }
    // A new view (another tab, the next start) restores them.
    let (view, window) = editor(cx, &prefs);
    assert_eq!(length(&view, window, BrushKind::Ink), 8.0);
    assert_eq!(length(&view, window, BrushKind::Pencil), 1.0);
    assert_eq!(length(&view, window, BrushKind::Marker), 2.5);
    // Settings saved before the slider existed stay valid: every brush has the length every
    // taper had.
    let old = MemoryImaginationPrefs::new();
    let saved = r#"{"brush_rev": 3, "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.6, "pressure": "size", "tilt": false, "taper": true}}}"#;
    drop(old.save(saved.to_owned()));
    let (view, window) = editor(cx, &old);
    for brush in BrushKind::ALL {
        assert_eq!(length(&view, window, brush), 2.5, "{brush:?}");
    }
    assert!(window.debug_bounds("slider-taper-length").is_some());
}

#[gpui::test]
fn brush_presets_come_back_in_a_new_view_from_the_settings(cx: &mut TestAppContext) {
    let prefs = MemoryImaginationPrefs::new();
    {
        let (view, window) = editor(cx, &prefs);
        window.simulate_keystrokes("p");
        view.update(window, |v, cx| {
            v.set_slider_fraction(Slider::Size, 0.5);
            v.set_slider_fraction(Slider::Smoothing, 0.7);
            v.choose_tool(Tool::Brush(BrushKind::Pencil), cx);
        });
        click(window, "chip-pressure-drives-opacity");
        let pencil = view.read_with(window, |v, _| {
            v.editor().unwrap().brush_settings(BrushKind::Pencil)
        });
        assert_eq!(pencil.dynamics.pressure, PressureDrives::Opacity);
        // Another brush, then back: the pencil's settings return.
        window.simulate_keystrokes("m");
        window.simulate_keystrokes("p");
        let again = view.read_with(window, |v, _| {
            v.editor().unwrap().brush_settings(BrushKind::Pencil)
        });
        assert_eq!(again, pencil);
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        let saved = Prefs::from_json(&prefs.value().expect("saved"));
        assert_eq!(saved.brushes[BrushKind::Pencil.index()], pencil);
    }
    // A new view (another tab, the next start) restores them.
    let (view, window) = editor(cx, &prefs);
    let restored = view.read_with(window, |v, _| {
        v.editor().unwrap().brush_settings(BrushKind::Pencil)
    });
    assert_eq!(restored.dynamics.pressure, PressureDrives::Opacity);
    assert!(close(restored.smoothing, 0.7, 1e-3));
}

#[gpui::test]
fn the_hover_outline_has_the_brush_size_at_the_zoom(cx: &mut TestAppContext) {
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    let p = at(window, (0.5, 0.5));
    window.simulate_mouse_move(p, None, Modifiers::none());
    window.run_until_parked();
    let outline = |view: &Entity<ImaginationView>, window: &mut VisualTestContext| {
        view.read_with(window, |v, _| v.hover_outline().map(|(_, d)| d))
    };
    let (expected, zoom) = view.read_with(window, |v, _| {
        let e = v.editor().unwrap();
        (e.brush_diameter(1.0), e.view.zoom)
    });
    let d = outline(&view, window).expect("an outline over the canvas");
    assert!(
        close(d, expected * zoom, 1e-3),
        "{d} vs {}",
        expected * zoom
    );
    // Zoomed in, the same brush covers more of the screen.
    window.simulate_keystrokes("1");
    let d100 = outline(&view, window).unwrap();
    assert!(close(d100, expected, 1e-3), "{d100}");
    // No outline with a navigation tool or off the canvas.
    window.simulate_keystrokes("v");
    assert_eq!(outline(&view, window), None);
    window.simulate_keystrokes("v");
    window.simulate_mouse_move(point(px(2.0), px(2.0)), None, Modifiers::none());
    window.run_until_parked();
    assert_eq!(outline(&view, window), None);
}

/// A stroke's stats with a pen near when it began.
fn stats(samples: &[(f32, SampleKind)]) -> StrokeStats {
    let mut s = StrokeStats {
        pen_near: true,
        ..StrokeStats::default()
    };
    for (p, kind) in samples {
        s.record(*p, *kind);
    }
    s
}

#[test]
fn the_last_stroke_line_counts_what_the_events_got() {
    assert_eq!(
        last_stroke_text(&StrokeStats::default()),
        "Last stroke: none yet"
    );
    let s = stats(&[
        (0.08, SampleKind::Hardware),
        (0.5, SampleKind::Hardware),
        (0.5, SampleKind::Filled),
        (0.86, SampleKind::Hardware),
    ]);
    assert_eq!(
        last_stroke_text(&s),
        "Last stroke: 4 events: 3 pen, 1 filled, 0 simulated; pressure 0.08\u{2013}0.86 before the curve"
    );
}

/// 40 pen pressures of a press from 0.1 to 0.9, each cut to a multiple of `1 / levels` as a
/// tablet with that many steps reports it.
fn press(levels: f32) -> Vec<(f32, SampleKind)> {
    (0..40)
        .map(|i| {
            let p = 0.1 + 0.8 * i as f32 / 39.0;
            ((p * levels).floor() / levels, SampleKind::Hardware)
        })
        .collect()
}

#[test]
fn the_last_stroke_line_says_whether_the_pressure_came_in_fine_steps_or_256() {
    // A pen whose full pressure arrives (16 bits on macOS and X11): values between the 256
    // steps of an 8-bit reading.
    let fine = stats(&press(65_535.0));
    assert_eq!(fine.pressure_steps(), Some(PressureSteps::Fine));
    assert_eq!(
        last_stroke_text(&fine),
        "Last stroke: 40 events: 40 pen, 0 filled, 0 simulated; pressure 0.10\u{2013}0.90 before the curve, in fine steps"
    );
    // The same press in 8 bits: every value a multiple of 1 / 255.
    let coarse = stats(&press(255.0));
    assert_eq!(coarse.pressure_steps(), Some(PressureSteps::Coarse));
    assert_eq!(
        last_stroke_text(&coarse),
        "Last stroke: 40 events: 40 pen, 0 filled, 0 simulated; pressure 0.10\u{2013}0.90 before the curve, in 256 steps only"
    );
    // Filled and simulated events are not the pen's own pressures: a stroke of them, a tap
    // and a stroke not yet drawn say nothing about steps.
    let filled: Vec<_> = press(255.0)
        .into_iter()
        .map(|(p, _)| (p, SampleKind::Filled))
        .collect();
    assert!(last_stroke_text(&stats(&filled)).ends_with("before the curve"));
    let simulated: Vec<_> = press(65_535.0)
        .into_iter()
        .map(|(p, _)| (p, SampleKind::Simulated))
        .collect();
    assert!(last_stroke_text(&stats(&simulated)).ends_with("before the curve"));
    assert!(last_stroke_text(&stats(&press(255.0)[..7])).ends_with("before the curve"));
    assert_eq!(
        [
            steps_text(Some(PressureSteps::Fine)),
            steps_text(Some(PressureSteps::Coarse)),
            steps_text(None)
        ],
        [", in fine steps", ", in 256 steps only", ""]
    );
}

#[test]
fn the_pressure_hint_shows_only_for_a_tablet_whose_pressure_did_not_move() {
    let linear = PressureCurve::default();
    let flat = stats(&[(0.99, SampleKind::Hardware), (0.97, SampleKind::Hardware)]);
    let wide = stats(&[(0.1, SampleKind::Hardware), (0.9, SampleKind::Hardware)]);
    let simulated = stats(&[(0.1, SampleKind::Simulated), (0.9, SampleKind::Hardware)]);
    assert!(pressure_hint(&flat, true, linear).is_some_and(|h| h.contains("Wacom driver")));
    assert!(pressure_hint(&simulated, true, linear).is_some());
    assert_eq!(pressure_hint(&wide, true, linear), None);
    // No tablet seen in this session: no pen hint, however flat its pressure.
    assert_eq!(pressure_hint(&flat, false, linear), None);
    // Nor for a stroke begun with no pen near (a mouse or a trackpad).
    let mouse = StrokeStats {
        pen_near: false,
        ..simulated.clone()
    };
    assert_eq!(pressure_hint(&mouse, true, linear), None);
    assert_eq!(pressure_hint(&StrokeStats::default(), true, linear), None);
    // A high minimum width is named whatever the pointer.
    assert!(
        pressure_hint(&wide, false, PressureCurve::new(0.5, 0.3))
            .is_some_and(|h| h.starts_with("Minimum width is 30%"))
    );
}

#[gpui::test]
fn the_pen_popover_shows_the_live_reading_the_test_strip_and_the_last_stroke(
    cx: &mut TestAppContext,
) {
    let prefs = MemoryImaginationPrefs::default();
    let (view, window) = editor(cx, &prefs);
    click(window, "chip-pen-settings");
    assert_eq!(
        view.read_with(window, |v, _| v.popover()),
        Some(Popover::Pen)
    );
    for id in [
        "pen-live-pressure",
        "pen-test-strip",
        "pen-last-stroke-sparkline",
        "pen-last-stroke",
    ] {
        assert!(window.debug_bounds(id).is_some(), "no element {id}");
    }
    assert_eq!(
        view.read_with(window, |v, _| v.pen_last_stroke()),
        "Last stroke: none yet"
    );
    // A mouse has no tablet: no hint.
    assert!(window.debug_bounds("pen-pressure-hint").is_none());
    // Pressing on the strip does not draw.
    let strip = bounds(window, "pen-test-strip");
    window.simulate_click(strip.center(), Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 0);
    // A stroke drawn with the mouse (simulated pressure) is counted.
    window.simulate_keystrokes("escape");
    let (a, b) = (at(window, (0.2, 0.5)), at(window, (0.7, 0.5)));
    drag_with(window, MouseButton::Left, a, b, Modifiers::none());
    assert_eq!(strokes(&view, window), 1);
    let line = view.read_with(window, |v, _| v.pen_last_stroke());
    // The stroke's events were handled within a few milliseconds, or, on a slow machine, over
    // a time long enough to give a rate; either way none got pen pressure.
    assert!(
        line.starts_with("Last stroke: ") && line.contains(" 0 pen, 0 filled, "),
        "{line}"
    );
    assert!(!line.contains(" 0 simulated"), "{line}");
    // Simulated pressure says nothing about a pen's steps: the line ends where it did.
    assert!(line.ends_with(" before the curve"), "{line}");
    click(window, "chip-pen-settings");
    assert!(window.debug_bounds("pen-last-stroke").is_some());
    assert!(window.debug_bounds("pen-pressure-hint").is_none());
    // A high minimum width is named, with any pointer.
    view.update(window, |v, cx| {
        v.set_slider_fraction(Slider::MinPressure, 1.0);
        cx.notify();
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pen-pressure-hint").is_some());
}

/// The pointer events of one stroke of the light hand's pen: the press and 60 moves.
const STROKE_EVENTS: usize = 61;

/// The pressure the light hand's pen reports for event `i` of a stroke: it lands at next to
/// nothing, draws between 0.3 and 0.5 and lifts again. Its body (events 10 to 50) never
/// passes 0.5.
fn light_pressure(i: usize) -> f32 {
    let t = i as f32 / (STROKE_EVENTS - 1) as f32;
    let landed = (t.min(1.0 - t) / 0.15).min(1.0);
    let drawing = 0.4 + 0.1 * (i as f32).sin();
    0.05 + (drawing - 0.05) * landed
}

/// A tablet that never misses a sample, under a light hand ([`light_pressure`]).
#[derive(Default)]
struct LightPen {
    /// The pointer events of the stroke so far.
    events: usize,
    /// Whether the pen's eraser end is the one near the tablet (the test turns the pen
    /// round through its own handle).
    eraser_end: Rc<Cell<bool>>,
}

impl PressureSource for LightPen {
    fn label(&self) -> String {
        "test tablet".to_owned()
    }

    fn is_hardware(&self) -> bool {
        true
    }

    fn eraser_end(&self) -> bool {
        self.eraser_end.get()
    }

    fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {
        self.events = 0;
    }

    fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
        let pressure = light_pressure(self.events);
        self.events += 1;
        Some(PenSample {
            pressure,
            tilt: None,
        })
    }
}

/// Draws one stroke of [`STROKE_EVENTS`] pointer events across the canvas, on line `line`:
/// the press, the moves, and the pen lifting where its last move was.
fn pen_stroke(window: &mut VisualTestContext, line: usize) {
    let from = at(window, (0.2, 0.2 + 0.05 * line as f32));
    window.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let mut last = from;
    for i in 1..STROKE_EVENTS {
        last = point(from.x + px(4.0 * i as f32), from.y);
        window.simulate_mouse_move(last, MouseButton::Left, Modifiers::none());
    }
    window.simulate_mouse_up(last, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
}

fn curve(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> PressureCurve {
    view.read_with(window, |v, _| v.editor().unwrap().pressure_curve())
}

fn fit_status(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> String {
    view.read_with(window, |v, _| v.pen_fit_status())
}

#[test]
fn the_fit_line_says_how_much_of_the_hand_was_measured() {
    assert_eq!(fit_text(0, false), "Draw a few words with the pen first.");
    assert_eq!(
        fit_text(120, false),
        "Draw a few words more: 120 of 300 pen samples so far."
    );
    assert_eq!(
        fit_text(FIT_MIN_SAMPLES - 1, false),
        "Draw a few words more: 299 of 300 pen samples so far."
    );
    assert_eq!(
        fit_text(FIT_MIN_SAMPLES, false),
        "Ready: 300 pen samples of this session."
    );
    assert_eq!(
        fit_text(1240, true),
        "Fitted to 1240 pen samples of this session."
    );
    // The top is named only while it is below the pen's whole range.
    assert_eq!(top_text(PressureCurve::default()), None);
    assert_eq!(top_text(PressureCurve::new(0.9, 0.2)), None);
    assert_eq!(
        top_text(PressureCurve::default().with_top(0.628)).as_deref(),
        Some("Full pressure at 63% of the pen's range")
    );
    assert_eq!(
        top_text(PressureCurve::new(1.0, 0.0).with_top(0.1)).as_deref(),
        Some("Full pressure at 30% of the pen's range")
    );
}

#[gpui::test]
fn fit_to_my_hand_sets_the_curve_from_the_sessions_pen_strokes(cx: &mut TestAppContext) {
    // What the fit gives for eight strokes of the light hand: the body of each is its events
    // 10 to 50, between 0.3 and 0.5.
    let stroke: Vec<f32> = (0..STROKE_EVENTS).map(light_pressure).collect();
    let mut hand = HandPressures::new();
    for _ in 0..8 {
        assert_eq!(hand.add_stroke(&stroke), 41);
    }
    let fit = PressureCurve::fitted(&hand, 0.0).expect("328 body samples are enough");
    // The top sits just above the hand's firmest usual press, and its usual press (the
    // median of those bodies, about 0.4, which the linear curve draws at two fifths) lands at
    // half.
    let usual = hand.quantile(0.5).expect("a hand with pressures");
    assert!((0.35..0.45).contains(&usual), "{usual}");
    assert!(fit.top > 0.5 && fit.top < 0.56, "{fit:?}");
    assert!(fit.firmness > 0.8, "{fit:?}");
    assert!(
        (fit.apply(usual) - 0.5).abs() < 0.005,
        "{}",
        fit.apply(usual)
    );

    let prefs = MemoryImaginationPrefs::new();
    {
        let pen = PenInput::with_hardware(Box::new(LightPen::default()));
        let (view, window) = editor_with(cx, &prefs, Some(pen));
        // Nothing drawn yet: the action is there, greyed, and its line says what it needs.
        click(window, "chip-pen-settings");
        assert!(window.debug_bounds("button-pen-fit").is_some());
        assert!(window.debug_bounds("pen-fit-status").is_some());
        assert!(window.debug_bounds("pen-curve-top").is_none());
        assert_eq!(
            fit_status(&view, window),
            "Draw a few words with the pen first."
        );
        click(window, "button-pen-fit");
        assert_eq!(curve(&view, window), PressureCurve::default());
        assert!(!view.update(window, ImaginationView::fit_curve_to_hand));
        // Seven strokes are 287 of the 300 body samples: still greyed.
        window.simulate_keystrokes("escape");
        for line in 0..7 {
            pen_stroke(window, line);
        }
        assert_eq!(strokes(&view, window), 7);
        let last = view.read_with(window, |v, _| v.pen_last_stroke());
        assert!(
            last.starts_with("Last stroke: 61 events") && last.contains(" 61 pen, 0 filled, 0 "),
            "{last}"
        );
        click(window, "chip-pen-settings");
        assert_eq!(
            fit_status(&view, window),
            "Draw a few words more: 287 of 300 pen samples so far."
        );
        click(window, "button-pen-fit");
        assert_eq!(curve(&view, window), PressureCurve::default());
        // The eighth makes it enough.
        window.simulate_keystrokes("escape");
        pen_stroke(window, 7);
        click(window, "chip-pen-settings");
        assert_eq!(
            fit_status(&view, window),
            "Ready: 328 pen samples of this session."
        );
        let drawn = |view: &Entity<ImaginationView>, window: &mut VisualTestContext| {
            view.read_with(window, |v, _| {
                v.editor().unwrap().drawing().layers[0].strokes.clone()
            })
        };
        let before = drawn(&view, window);
        click(window, "button-pen-fit");
        assert_eq!(curve(&view, window), fit);
        // The top is named under the sliders, and the line says the curve is the fit.
        assert!(window.debug_bounds("pen-curve-top").is_some());
        assert_eq!(
            fit_status(&view, window),
            "Fitted to 328 pen samples of this session."
        );
        // The popover stays open, and the curve acts on what is drawn from now on: the eight
        // strokes drawn with the linear curve keep the pressures they stored.
        assert_eq!(
            view.read_with(window, |v, _| v.popover()),
            Some(Popover::Pen)
        );
        assert_eq!(before.len(), 8);
        assert_eq!(drawn(&view, window), before);
        // The sliders move their own part of the curve and leave the top where the fit put
        // it; fitting again keeps the minimum width.
        view.update(window, |v, cx| {
            v.set_slider_fraction(Slider::Firmness, 0.25);
            v.set_slider_fraction(Slider::MinPressure, 0.5);
            cx.notify();
        });
        window.run_until_parked();
        assert_eq!(
            curve(&view, window),
            PressureCurve::new(0.25, 0.45).with_top(fit.top)
        );
        assert_eq!(
            fit_status(&view, window),
            "Ready: 328 pen samples of this session."
        );
        click(window, "button-pen-fit");
        let kept_min = PressureCurve::new(fit.firmness, 0.45).with_top(fit.top);
        assert_eq!(curve(&view, window), kept_min);
        // A stroke drawn now is stored through the fitted curve: no stored pressure is under
        // the minimum, and the hand's firmest press is nearly full.
        window.simulate_keystrokes("escape");
        pen_stroke(window, 8);
        let stored: Vec<f32> = view.read_with(window, |v, _| {
            let layer = &v.editor().unwrap().drawing().layers[0];
            layer.strokes[8].points.iter().map(|p| p.pressure).collect()
        });
        let firmest = stored.iter().copied().fold(0.0, f32::max);
        assert!(stored.iter().all(|p| *p >= 0.45), "{stored:?}");
        assert!(firmest > 0.9, "{firmest}");
        // The curve is saved with the settings, top included.
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        let saved = Prefs::from_json(&prefs.value().expect("saved"));
        assert_eq!(saved.curve, kept_min);
    }
    // A new view (another tab, the next start) restores the curve with its top, and starts
    // measuring the hand again: the measure is the session's, never saved.
    let (view, window) = editor(cx, &prefs);
    let restored = curve(&view, window);
    assert_eq!(
        restored,
        PressureCurve::new(fit.firmness, 0.45).with_top(fit.top)
    );
    click(window, "chip-pen-settings");
    assert!(window.debug_bounds("pen-curve-top").is_some());
    assert_eq!(
        fit_status(&view, window),
        "Draw a few words with the pen first."
    );
    // Reset is the linear curve over the pen's whole range, and the top's line goes.
    click(window, "button-pen-reset");
    assert_eq!(curve(&view, window), PressureCurve::default());
    assert!(window.debug_bounds("pen-curve-top").is_none());
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let saved = Prefs::from_json(&prefs.value().expect("saved"));
    assert_eq!(saved.curve, PressureCurve::default());
}

#[gpui::test]
fn a_mouse_never_measures_the_hand(cx: &mut TestAppContext) {
    // Without a tablet the pressure is simulated from the pointer's speed: that is not how a
    // hand presses, so however much is drawn, "Fit to my hand" stays greyed.
    let (view, window) = editor(cx, &MemoryImaginationPrefs::new());
    for line in 0..8 {
        pen_stroke(window, line);
    }
    assert_eq!(strokes(&view, window), 8);
    let last = view.read_with(window, |v, _| v.pen_last_stroke());
    assert!(last.contains(" 0 pen, 0 filled, 61 simulated"), "{last}");
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Draw a few words with the pen first."
    );
    click(window, "button-pen-fit");
    assert_eq!(curve(&view, window), PressureCurve::default());
    assert!(!view.update(window, ImaginationView::fit_curve_to_hand));
    assert!(window.debug_bounds("pen-curve-top").is_none());
}

#[gpui::test]
fn an_erasers_strokes_never_measure_the_hand(cx: &mut TestAppContext) {
    // A hand presses differently to rub something out than to draw, so strokes of the eraser
    // tool are left out of "Fit to my hand", however many there are.
    let pen = PenInput::with_hardware(Box::new(LightPen::default()));
    let (view, window) = editor_with(cx, &MemoryImaginationPrefs::new(), Some(pen));
    window.simulate_keystrokes("e");
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Eraser));
    for line in 0..8 {
        pen_stroke(window, line);
    }
    // They were drawn with the pen (the eraser stores strokes like any brush)...
    assert_eq!(strokes(&view, window), 8);
    let last = view.read_with(window, |v, _| v.pen_last_stroke());
    assert!(last.contains(" 61 pen, 0 filled, 0 simulated"), "{last}");
    // ...and none of them counts.
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Draw a few words with the pen first."
    );
    click(window, "button-pen-fit");
    assert_eq!(curve(&view, window), PressureCurve::default());
    // The pencil's strokes count as before, and erasing between them takes nothing away
    // and adds nothing.
    window.simulate_keystrokes("escape");
    window.simulate_keystrokes("p");
    for line in 0..7 {
        pen_stroke(window, line);
    }
    window.simulate_keystrokes("e");
    pen_stroke(window, 7);
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Draw a few words more: 287 of 300 pen samples so far."
    );
    window.simulate_keystrokes("escape");
    window.simulate_keystrokes("p");
    pen_stroke(window, 8);
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Ready: 328 pen samples of this session."
    );
}

#[gpui::test]
fn the_pens_eraser_end_never_measures_the_hand(cx: &mut TestAppContext) {
    // The eraser end is another sensor than the tip: while it is the end near the tablet, no
    // stroke measures the hand, whichever tool draws.
    let eraser_end = Rc::new(Cell::new(true));
    let pen = PenInput::with_hardware(Box::new(LightPen {
        events: 0,
        eraser_end: eraser_end.clone(),
    }));
    let (view, window) = editor_with(cx, &MemoryImaginationPrefs::new(), Some(pen));
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Ink));
    // Hovering with the eraser end takes the eraser.
    let hover = at(window, (0.5, 0.8));
    window.simulate_mouse_move(hover, None, Modifiers::none());
    window.run_until_parked();
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Eraser));
    for line in 0..8 {
        pen_stroke(window, line);
    }
    assert_eq!(strokes(&view, window), 8);
    // A brush chosen while the eraser end stays near is kept, and still draws with that end.
    window.simulate_keystrokes("p");
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Pencil));
    for line in 0..8 {
        pen_stroke(window, line);
    }
    assert_eq!(strokes(&view, window), 16);
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Pencil));
    let last = view.read_with(window, |v, _| v.pen_last_stroke());
    assert!(last.contains(" 61 pen, 0 filled, 0 simulated"), "{last}");
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Draw a few words with the pen first."
    );
    // The pen is turned round: its tip measures the hand.
    window.simulate_keystrokes("escape");
    eraser_end.set(false);
    window.simulate_mouse_move(hover, None, Modifiers::none());
    window.run_until_parked();
    assert_eq!(tool(&view, window), Tool::Brush(BrushKind::Pencil));
    for line in 0..8 {
        pen_stroke(window, line);
    }
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Ready: 328 pen samples of this session."
    );
}

#[gpui::test]
fn a_stroke_cancelled_with_escape_does_not_measure_the_hand(cx: &mut TestAppContext) {
    let pen = PenInput::with_hardware(Box::new(LightPen::default()));
    let (view, window) = editor_with(cx, &MemoryImaginationPrefs::new(), Some(pen));
    window.simulate_keystrokes("p");
    for line in 0..7 {
        pen_stroke(window, line);
    }
    // The eighth stroke is thrown away before the pen lifts: it is not in the drawing, and it
    // does not count.
    let from = at(window, (0.2, 0.6));
    window.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let mut last = from;
    for i in 1..STROKE_EVENTS {
        last = point(from.x + px(4.0 * i as f32), from.y);
        window.simulate_mouse_move(last, MouseButton::Left, Modifiers::none());
    }
    window.simulate_keystrokes("escape");
    window.simulate_mouse_up(last, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 7);
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Draw a few words more: 287 of 300 pen samples so far."
    );
    // The next one that is kept does.
    window.simulate_keystrokes("escape");
    pen_stroke(window, 8);
    assert_eq!(strokes(&view, window), 8);
    click(window, "chip-pen-settings");
    assert_eq!(
        fit_status(&view, window),
        "Ready: 328 pen samples of this session."
    );
}

#[gpui::test]
fn the_pen_popover_keeps_its_foot_in_a_small_window_and_its_body_scrolls(cx: &mut TestAppContext) {
    // The popover at its tallest: a curve as a fit leaves it (the line that names where full
    // pressure lies) with a minimum width (the hint about it).
    let prefs = MemoryImaginationPrefs::new();
    let tall = Prefs {
        curve: PressureCurve::new(0.8, 0.45).with_top(0.6),
        ..Prefs::default()
    };
    futures_lite::future::block_on(prefs.save(tall.to_json())).expect("saved");
    let (view, window) = editor(cx, &prefs);
    assert_eq!(curve(&view, window), tall.curve);
    click(window, "chip-pen-settings");
    for id in ["pen-curve-top", "pen-pressure-hint"] {
        assert!(window.debug_bounds(id).is_some(), "no element {id}");
    }
    // In a roomy window the popover is as high as what it holds: its body ends where the foot
    // begins, and nothing is cut.
    let canvas = bounds(window, "imagination-canvas");
    let roomy = bounds(window, "pen-popover");
    assert!(inside(roomy, canvas, 8.0), "{roomy:?} in {canvas:?}");
    let (hint, foot) = (
        bounds(window, "pen-pressure-hint"),
        bounds(window, "pen-popover-foot"),
    );
    assert!(
        close(f32::from(foot.top() - hint.bottom()), 10.0, 0.5),
        "{hint:?} {foot:?}"
    );
    assert!(close(f32::from(roomy.bottom() - foot.bottom()), 13.0, 0.5));
    // Under the popover the canvas is still the canvas: the room the popover may grow into
    // takes no press. A tap there closes the popover and leaves its dot.
    let below = point(roomy.left() + px(20.0), roomy.bottom() + px(40.0));
    assert!(canvas.contains(&below) && !bounds(window, "nav-puck").contains(&below));
    window.simulate_click(below, Modifiers::none());
    window.run_until_parked();
    assert_eq!(view.read_with(window, |v, _| v.popover()), None);
    assert_eq!(strokes(&view, window), 1);
    click(window, "chip-pen-settings");

    // The app's smallest window: the canvas is lower than the popover wants to be.
    window.simulate_resize(size(px(960.0), px(600.0)));
    window.run_until_parked();
    let canvas = bounds(window, "imagination-canvas");
    assert!(canvas.size.height < roomy.size.height + px(16.0));
    // The popover takes the canvas's height less its margin, and no more.
    let popover = bounds(window, "pen-popover");
    assert!(inside(popover, canvas, 8.0), "{popover:?} in {canvas:?}");
    assert!(close(
        f32::from(popover.size.height),
        f32::from(canvas.size.height) - 16.0,
        0.5
    ));
    assert!(close(f32::from(popover.top() - canvas.top()), 8.0, 0.5));
    // Its foot is in sight: the line about the hand and both actions lie inside the canvas
    // and inside the popover.
    let foot = bounds(window, "pen-popover-foot");
    for id in ["pen-fit-status", "button-pen-fit", "button-pen-reset"] {
        let b = bounds(window, id);
        assert!(inside(b, canvas, 8.0), "{id}: {b:?} in {canvas:?}");
        assert!(inside(b, popover, 1.0), "{id}: {b:?} in {popover:?}");
        assert!(inside(b, foot, 0.0), "{id}: {b:?} in {foot:?}");
    }
    assert!(close(
        f32::from(popover.bottom() - foot.bottom()),
        13.0,
        0.5
    ));
    // The body is cut where the foot begins: its last line is below the fold.
    let hint = bounds(window, "pen-pressure-hint");
    assert!(hint.bottom() > foot.top(), "{hint:?} {foot:?}");
    let preview = bounds(window, "pen-preview");
    assert!(inside(preview, popover, 1.0));

    // A pen has no wheel: it scrolls by the scrollbar's thumb, which runs down the body's
    // right edge, in the popover's margin (it shows on hover here, as wherever the system
    // does not hide its scroll bars). Dragged down from the top of the body, it brings
    // the body's end into sight, just above the foot; dragged back up, the top again. The
    // foot stays where it is, the popover stays open and nothing is drawn.
    let fit = bounds(window, "button-pen-fit");
    let drag_thumb = |window: &mut VisualTestContext, from: Point<Pixels>, by: f32| {
        window.simulate_mouse_move(from, None, Modifiers::none());
        window.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        for i in 1..=10 {
            let p = point(from.x, from.y + px(by * i as f32 / 10.0));
            window.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
        }
        window.simulate_mouse_up(
            point(from.x, from.y + px(by)),
            MouseButton::Left,
            Modifiers::none(),
        );
        window.run_until_parked();
    };
    let at_end = |window: &mut VisualTestContext| {
        let scrolled = bounds(window, "pen-pressure-hint");
        assert!(scrolled.top() < hint.top(), "{scrolled:?} {hint:?}");
        assert!(
            close(f32::from(foot.top() - scrolled.bottom()), 10.0, 0.5),
            "{scrolled:?} {foot:?}"
        );
        assert!(bounds(window, "pen-preview").top() < preview.top());
        assert_eq!(bounds(window, "button-pen-fit"), fit);
        assert_eq!(bounds(window, "pen-popover"), popover);
    };
    let bar = popover.right() - px(6.0);
    drag_thumb(window, point(bar, preview.top() + px(40.0)), 400.0);
    at_end(window);
    drag_thumb(window, point(bar, foot.top() - px(50.0)), -400.0);
    assert_eq!(bounds(window, "pen-preview"), preview);
    assert_eq!(bounds(window, "pen-pressure-hint"), hint);
    assert_eq!(strokes(&view, window), 1);
    assert_eq!(
        view.read_with(window, |v, _| v.popover()),
        Some(Popover::Pen)
    );
    // The wheel over the body scrolls it too, and the canvas under the popover does not zoom.
    let zoom = view_of(&view, window).zoom;
    window.simulate_mouse_move(preview.center(), None, Modifiers::none());
    window.simulate_event(ScrollWheelEvent {
        position: preview.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-2000.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    window.run_until_parked();
    at_end(window);
    assert_eq!(view_of(&view, window).zoom, zoom);
    assert_eq!(
        view.read_with(window, |v, _| v.popover()),
        Some(Popover::Pen)
    );
    // The actions work from there: Reset is the linear curve, and with the two lines gone
    // the popover is lower again.
    click(window, "button-pen-reset");
    assert_eq!(curve(&view, window), PressureCurve::default());
    assert!(window.debug_bounds("pen-curve-top").is_none());
    assert!(window.debug_bounds("pen-pressure-hint").is_none());
    let popover = bounds(window, "pen-popover");
    assert!(inside(popover, canvas, 8.0), "{popover:?} in {canvas:?}");
    for id in ["pen-fit-status", "button-pen-fit", "button-pen-reset"] {
        assert!(inside(bounds(window, id), canvas, 8.0), "{id}");
    }
}

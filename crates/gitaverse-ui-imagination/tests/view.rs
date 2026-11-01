//! The Imagination view on GPUI's headless test platform (rust-coding-standards.md §15.6):
//! gallery, editor, pointer drawing, shortcuts, layers and saving, over an in-memory
//! repository folder (the injected file access; GPUI's test scheduler allows no wake-ups from
//! other threads, so the OS port's thread pool stays out of these tests).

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

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::editor::Tool;
use gitaverse_ui_imagination::format;
use gitaverse_ui_imagination::model::{BrushKind, Drawing};
use gitaverse_ui_imagination::storage::{
    DRAWING_FILE, DrawingRef, Library, MemoryImaginationFs, PREVIEW_FILE,
};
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

/// The repository root of the tests (in memory).
const REPO: &str = "/repo";

fn repo() -> (MemoryImaginationFs, PathBuf) {
    (MemoryImaginationFs::new(), PathBuf::from(REPO))
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    fs: &MemoryImaginationFs,
    root: &Path,
) -> (Entity<ImaginationView>, &'a mut VisualTestContext) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let root = root.to_owned();
    let fs = Arc::new(fs.clone());
    let (view, window) =
        cx.add_window_view(|window, cx| ImaginationView::new(&root, fs, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    (view, window)
}

/// Drags across the canvas from `a` to `b` (fractions of its size).
fn drag(window: &mut VisualTestContext, a: (f32, f32), b: (f32, f32)) {
    let c = bounds(window, "imagination-canvas").expect("the canvas");
    let at = |f: (f32, f32)| {
        point(
            c.origin.x + c.size.width * f.0,
            c.origin.y + c.size.height * f.1,
        )
    };
    window.simulate_mouse_down(at(a), MouseButton::Left, Modifiers::none());
    for i in 1..=12 {
        let t = i as f32 / 12.0;
        let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        window.simulate_mouse_move(at(p), MouseButton::Left, Modifiers::none());
    }
    window.simulate_mouse_up(at(b), MouseButton::Left, Modifiers::none());
    window.run_until_parked();
}

fn strokes(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> usize {
    view.read_with(window, |v, _| {
        v.editor().map_or(0, |e| e.drawing().stroke_count())
    })
}

#[gpui::test]
fn new_drawing_opens_the_editor_and_draws_with_the_pointer(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    assert!(
        bounds(window, "gallery-empty").is_none() || bounds(window, "button-new-drawing").is_some()
    );
    click(window, "button-new-drawing");
    let r = view
        .read_with(window, |v, _| v.open_drawing().cloned())
        .expect("an open drawing");
    assert_eq!(r, DrawingRef::loose("Untitled sketch"));
    assert!(
        fs.file(&dir.join(".imagination/Untitled sketch").join(DRAWING_FILE))
            .is_some()
    );
    assert!(bounds(window, "imagination-canvas").is_some());

    drag(window, (0.3, 0.4), (0.7, 0.6));
    assert_eq!(strokes(&view, window), 1);
    window.simulate_keystrokes("ctrl-z");
    assert_eq!(strokes(&view, window), 0);
    window.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(strokes(&view, window), 1);
    // The pen falls back to simulated pressure on the test platform (no X11 window).
    let pressures: Vec<f32> = view.read_with(window, |v, _| {
        v.editor().unwrap().drawing().layers[0].strokes[0]
            .points
            .iter()
            .map(|p| p.pressure)
            .collect()
    });
    assert!(pressures.iter().all(|p| (0.0..=1.0).contains(p)));
}

#[gpui::test]
fn sketchbook_shortcuts_switch_tools_and_symmetry(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    let tool =
        |window: &mut VisualTestContext| view.read_with(window, |v, _| v.editor().unwrap().tool());
    window.simulate_keystrokes("e");
    assert_eq!(tool(window), Tool::Brush(BrushKind::Eraser));
    window.simulate_keystrokes("i");
    assert_eq!(tool(window), Tool::Eyedropper);
    window.simulate_keystrokes("b");
    assert_eq!(tool(window), Tool::Brush(BrushKind::Ink));
    window.simulate_keystrokes("b");
    assert_eq!(tool(window), Tool::Brush(BrushKind::Marker));
    click(window, "tool-pencil");
    assert_eq!(tool(window), Tool::Brush(BrushKind::Pencil));
    window.simulate_keystrokes("y");
    assert!(view.read_with(window, |v, _| v.editor().unwrap().symmetry()));
    drag(window, (0.2, 0.3), (0.3, 0.5));
    assert_eq!(strokes(&view, window), 2, "a stroke and its mirror image");
    // Space + drag pans instead of drawing.
    let before = view.read_with(window, |v, _| v.editor().unwrap().view.pan);
    window.simulate_keystrokes("space");
    let c = bounds(window, "imagination-canvas").unwrap();
    window.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    window.simulate_mouse_down(c.center(), MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(
        c.center() + point(px(40.0), px(10.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.simulate_mouse_up(
        c.center() + point(px(40.0), px(10.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    window.run_until_parked();
    let after = view.read_with(window, |v, _| v.editor().unwrap().view.pan);
    assert_eq!((after.0 - before.0, after.1 - before.1), (40.0, 10.0));
    assert_eq!(strokes(&view, window), 2);
    // F fits again.
    window.simulate_keystrokes("f");
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().view.pan),
        (0.0, 0.0)
    );
}

#[gpui::test]
fn layers_panel_adds_and_sliders_set_the_brush(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    click(window, "icon-button-layer-add");
    let (layers, active) = view.read_with(window, |v, _| {
        let e = v.editor().unwrap();
        (e.drawing().layers.len(), e.active())
    });
    assert_eq!((layers, active), (2, 1));
    // Clicking a layer's name makes it active.
    click(window, "layer-0");
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().active()),
        0
    );
    // The far left of the size slider is the smallest brush.
    let s = bounds(window, "slider-size").unwrap();
    window.simulate_click(point(s.origin.x + px(1.0), s.center().y), Modifiers::none());
    window.run_until_parked();
    let size = view.read_with(window, |v, _| {
        let e = v.editor().unwrap();
        e.brush_settings(e.current_brush()).size
    });
    assert!(size < 1.0, "{size}");
    // Half-way along the opacity slider.
    let o = bounds(window, "slider-opacity").unwrap();
    window.simulate_click(o.center(), Modifiers::none());
    window.run_until_parked();
    let opacity = view.read_with(window, |v, _| {
        let e = v.editor().unwrap();
        e.brush_settings(e.current_brush()).opacity
    });
    assert!((opacity - 0.5).abs() < 0.05, "{opacity}");
    // A click on the colour wheel's square changes the colour.
    let before = view.read_with(window, |v, _| v.editor().unwrap().color());
    let w = bounds(window, "wheel").unwrap();
    window.simulate_click(w.center() + point(px(30.0), px(-30.0)), Modifiers::none());
    window.run_until_parked();
    let after = view.read_with(window, |v, _| v.editor().unwrap().color());
    assert_ne!(before, after);
    // Ctrl+Z removes the added layer.
    window.simulate_keystrokes("ctrl-z");
    window.simulate_keystrokes("ctrl-z");
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().drawing().layers.len()),
        1
    );
}

#[gpui::test]
fn leaving_the_editor_saves_and_the_gallery_lists_the_drawing(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    drag(window, (0.3, 0.3), (0.6, 0.6));
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(view.read_with(window, |v, _| v.open_drawing().is_none()));
    let folder = dir.join(".imagination/Untitled sketch");
    let json = fs.file(&folder.join(DRAWING_FILE)).unwrap();
    let saved = format::from_json(&json).unwrap();
    assert_eq!(saved.stroke_count(), 1);
    assert!(fs.file(&folder.join(PREVIEW_FILE)).is_some());
    assert!(bounds(window, "open-Untitled sketch").is_some());
    // Reopening shows the same drawing.
    click(window, "open-Untitled sketch");
    assert_eq!(strokes(&view, window), 1);
}

#[gpui::test]
fn ideas_group_drawings_and_newer_files_do_not_open(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let lib = Library::new(&dir, Arc::new(fs.clone()));
    let idea = futures_lite::future::block_on(lib.create_idea("Rockets")).unwrap();
    futures_lite::future::block_on(lib.create_drawing(
        Some(&idea),
        "Engine",
        &Drawing::new(64, 64),
    ))
    .unwrap();
    let future =
        futures_lite::future::block_on(lib.create_drawing(None, "Future", &Drawing::new(64, 64)))
            .unwrap();
    let path = lib.drawing_dir(&future).join(DRAWING_FILE);
    let newer = String::from_utf8(fs.file(&path).unwrap())
        .unwrap()
        .replace("\"version\": 1", "\"version\": 9");
    fs.put(&path, newer.as_bytes());

    let (view, window) = open(cx, &fs, &dir);
    assert!(bounds(window, "open-Rockets/Engine").is_some());
    click(window, "open-Future");
    assert!(view.read_with(window, |v, _| v.open_drawing().is_none()));
    let status = view.read_with(window, |v, _| v.status().cloned()).unwrap();
    assert!(status.1 && status.0.contains("newer"), "{status:?}");
    assert_eq!(fs.file(&path).unwrap(), newer.as_bytes());

    // Move the idea's drawing out of the idea through the card's chips.
    click(window, "icon-button-move-Rockets/Engine");
    click(window, "chip-move-to-loose-Rockets/Engine");
    let catalog = view.read_with(window, |v, _| v.catalog().clone());
    assert!(catalog.drawings.contains(&DrawingRef::loose("Engine")));
    assert!(catalog.ideas[0].drawings.is_empty());
}

/// Closing the view (its tab) saves edits that the autosave has not written yet.
#[gpui::test]
fn releasing_the_view_saves_unsaved_edits(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    drag(window, (0.3, 0.3), (0.6, 0.6));
    assert!(view.read_with(window, |v, _| v.has_unsaved_changes()));
    let file = dir.join(".imagination/Untitled sketch").join(DRAWING_FILE);
    let before = format::from_json(&fs.file(&file).unwrap()).unwrap();
    assert_eq!(before.stroke_count(), 0);
    window.update(|window, _| window.remove_window());
    drop(view);
    // The next update releases the window's entities; the view's release hook starts the save.
    window.run_until_parked();
    cx.update(|_| {});
    cx.run_until_parked();
    let after = format::from_json(&fs.file(&file).unwrap()).unwrap();
    assert_eq!(after.stroke_count(), 1);
}

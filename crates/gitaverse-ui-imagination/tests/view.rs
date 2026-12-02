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
use std::time::Duration;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::editor::Tool;
use gitaverse_ui_imagination::format;
use gitaverse_ui_imagination::keys::Command;
use gitaverse_ui_imagination::model::{BrushKind, Notebook};
use gitaverse_ui_imagination::storage::{
    DRAWING_FILE, DrawingRef, Library, MemoryImaginationFs, PREVIEW_FILE,
};
use gitaverse_ui_imagination::view::AUTOSAVE_DELAY;
use gitaverse_ui_model::ThemeKind;
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, NavigationDirection, Pixels, Point, TestAppContext,
    VisualTestContext, point, px, size,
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
    click(window, "button-new-create");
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
    click(window, "button-new-create");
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
    click(window, "button-new-create");
    click(window, "button-layer-add");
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
    click(window, "button-new-create");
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
fn the_thumbnail_shows_the_first_page_and_is_drawn_again_when_it_changes(cx: &mut TestAppContext) {
    use gitaverse_ui_imagination::preview;
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    let folder = dir.join(".imagination/Untitled sketch");
    let thumb = |window: &mut VisualTestContext| {
        let first = view.read_with(window, |v, _| {
            v.editor().unwrap().notebook().pages[0].drawing.clone()
        });
        preview::encode_png(&preview::render_page(&first).unwrap()).unwrap()
    };
    let save = |window: &mut VisualTestContext| {
        view.update(window, ImaginationView::save);
        window.run_until_parked();
    };
    drag(window, (0.3, 0.3), (0.6, 0.6));
    click(window, "icon-button-page-add");
    window.executor().advance_clock(Duration::from_millis(400));
    window.run_until_parked();
    drag(window, (0.2, 0.7), (0.8, 0.7));
    save(window);
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 1);
    // Saved from page 2, it shows page 1: the same bytes as from page 1's own cache.
    let png = fs.file(&folder.join(PREVIEW_FILE)).unwrap();
    assert_eq!(png, thumb(window));
    // Page 1 has not changed since: another stroke on page 2 leaves the file alone.
    fs.put(&folder.join(PREVIEW_FILE), b"kept");
    drag(window, (0.2, 0.8), (0.8, 0.8));
    save(window);
    let json = fs.file(&folder.join(DRAWING_FILE)).unwrap();
    assert_eq!(format::from_json(&json).unwrap().stroke_count(), 3, "saved");
    assert_eq!(fs.file(&folder.join(PREVIEW_FILE)).unwrap(), b"kept");
    // A stroke on page 1 draws it again, from the open page's cache.
    window.simulate_keystrokes("home");
    window.executor().advance_clock(Duration::from_millis(400));
    window.run_until_parked();
    drag(window, (0.6, 0.3), (0.3, 0.6));
    save(window);
    let png = fs.file(&folder.join(PREVIEW_FILE)).unwrap();
    assert_ne!(png, b"kept");
    assert_eq!(png, thumb(window));
}

#[gpui::test]
fn ideas_group_drawings_and_newer_files_do_not_open(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let lib = Library::new(&dir, Arc::new(fs.clone()));
    let idea = futures_lite::future::block_on(lib.create_idea("Rockets")).unwrap();
    futures_lite::future::block_on(lib.create_drawing(
        Some(&idea),
        "Engine",
        &Notebook::new(64, 64),
    ))
    .unwrap();
    let future =
        futures_lite::future::block_on(lib.create_drawing(None, "Future", &Notebook::new(64, 64)))
            .unwrap();
    let path = lib.drawing_dir(&future).join(DRAWING_FILE);
    let newer = String::from_utf8(fs.file(&path).unwrap())
        .unwrap()
        .replace("\"version\": 2", "\"version\": 9");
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
    click(window, "button-new-create");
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

/// A drawing with a stroke on page 1 and another on page 2, page 2 open, both unsaved (the
/// autosave's delay has not passed), and its `preview.png` replaced by a marker; the drawing's
/// folder.
fn unsaved_on_page_two(
    view: &Entity<ImaginationView>,
    window: &mut VisualTestContext,
    fs: &MemoryImaginationFs,
    dir: &Path,
) -> PathBuf {
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    drag(window, (0.3, 0.3), (0.6, 0.6));
    click(window, "icon-button-page-add");
    drag(window, (0.2, 0.7), (0.8, 0.7));
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 1);
    assert!(view.read_with(window, |v, _| v.has_unsaved_changes()));
    let folder = dir.join(".imagination/Untitled sketch");
    fs.put(&folder.join(PREVIEW_FILE), b"kept");
    folder
}

/// Closing the tab with another page than the first open: the drawing is written, then the
/// thumbnail of its first page, drawn at full size.
#[gpui::test]
fn closing_on_another_page_saves_the_drawing_then_its_thumbnail(cx: &mut TestAppContext) {
    use gitaverse_ui_imagination::preview;
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    let folder = unsaved_on_page_two(&view, window, &fs, &dir);
    let first = view.read_with(window, |v, _| {
        v.editor().unwrap().notebook().pages[0].drawing.clone()
    });
    window.update(|window, _| window.remove_window());
    drop(view);
    window.run_until_parked();
    cx.update(|_| {});
    cx.run_until_parked();
    let saved = format::from_json(&fs.file(&folder.join(DRAWING_FILE)).unwrap()).unwrap();
    assert_eq!(saved.stroke_count(), 2);
    assert_eq!(
        fs.file(&folder.join(PREVIEW_FILE)).unwrap(),
        preview::encode_png(&preview::render_page(&first).unwrap()).unwrap()
    );
}

/// Quitting with another page than the first open: GPUI drops the quit hooks after 200 ms, so
/// the hook writes the drawing and does not draw the first page at full size for its thumbnail
/// (up to a second on a heavy page): `preview.png` stays as it was.
#[gpui::test]
fn quitting_on_another_page_saves_the_drawing_without_drawing_the_first_page(
    cx: &mut TestAppContext,
) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    let folder = unsaved_on_page_two(&view, window, &fs, &dir);
    cx.quit();
    let saved = format::from_json(&fs.file(&folder.join(DRAWING_FILE)).unwrap()).unwrap();
    assert_eq!(saved.stroke_count(), 2);
    assert_eq!(fs.file(&folder.join(PREVIEW_FILE)).unwrap(), b"kept");
}

#[gpui::test]
fn the_new_drawing_dialog_creates_the_chosen_size_and_remembers_it(cx: &mut TestAppContext) {
    use gitaverse_ui_imagination::model::{CanvasPreset, CanvasSize};
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    assert!(view.read_with(window, |v, _| v.new_dialog_open()));
    assert!(bounds(window, "new-dialog").is_some());
    assert_eq!(
        view.read_with(window, |v, _| v.new_dialog_size()),
        Some(CanvasSize::DEFAULT)
    );
    // An invalid custom size: Create does nothing.
    view.update(window, |v, cx| v.set_new_dialog_text("8", "900", cx));
    window.run_until_parked();
    assert_eq!(view.read_with(window, |v, _| v.new_dialog_size()), None);
    click(window, "button-new-create");
    assert!(view.read_with(window, |v, _| v.new_dialog_open()));
    assert!(view.read_with(window, |v, _| v.open_drawing().is_none()));
    // A preset: Full HD.
    view.update(window, |v, cx| {
        v.set_new_dialog_size(CanvasPreset::FullHd.size(), cx);
    });
    window.run_until_parked();
    click(window, "button-new-create");
    assert!(!view.read_with(window, |v, _| v.new_dialog_open()));
    let json = fs
        .file(&dir.join(".imagination/Untitled sketch").join(DRAWING_FILE))
        .expect("the new drawing");
    let nb = format::from_json(&json).unwrap();
    assert_eq!((nb.width(), nb.height()), (1920, 1080));
    assert_eq!(
        view.read_with(window, |v, _| v.prefs().canvas),
        CanvasSize::new(1920, 1080).unwrap()
    );
    // Escape closes the dialog without creating anything.
    view.update(window, ImaginationView::leave_editor);
    window.run_until_parked();
    click(window, "button-new-drawing");
    assert_eq!(
        view.read_with(window, |v, _| v.new_dialog_size()),
        Some(CanvasSize::new(1920, 1080).unwrap()),
        "the last size again"
    );
    window.simulate_keystrokes("escape");
    assert!(!view.read_with(window, |v, _| v.new_dialog_open()));
}

#[gpui::test]
fn pages_are_added_saved_and_exported_one_file_each(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    // The page bar is always there; the overview opens on demand.
    assert!(bounds(window, "page-bar").is_some());
    assert!(bounds(window, "page-list").is_none());
    click(window, "icon-button-page-add");
    let (pages, page) = view.read_with(window, |v, _| {
        let e = v.editor().unwrap();
        (e.page_count(), e.page())
    });
    assert_eq!((pages, page), (2, 1));
    drag(window, (0.3, 0.4), (0.7, 0.6));
    // PageUp / PageDown move between the pages.
    window.simulate_keystrokes("pageup");
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 0);
    window.simulate_keystrokes("pagedown");
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 1);
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    let json = fs
        .file(&dir.join(".imagination/Untitled sketch").join(DRAWING_FILE))
        .unwrap();
    let nb = format::from_json(&json).unwrap();
    assert_eq!(nb.pages.len(), 2);
    assert_eq!(nb.pages[1].drawing.stroke_count(), 1);

    // Export all pages: one numbered file per page.
    click(window, "chip-export");
    click(window, "chip-export-all-pages");
    view.update(window, |v, cx| {
        v.export_to(Path::new("/repo/sketch.png"), cx);
    });
    window.run_until_parked();
    for n in ["01", "02"] {
        let png = fs
            .file(Path::new(&format!("/repo/sketch-{n}.png")))
            .unwrap_or_else(|| panic!("page {n}"));
        assert!(image::load_from_memory(&png).is_ok());
    }
    let status = view.read_with(window, |v, _| v.status().cloned()).unwrap();
    assert_eq!(
        status.0,
        "Exported 2 pages to /repo (sketch-01.png … sketch-02.png)"
    );

    // Exporting again does not overwrite the earlier export's numbered files, which the save
    // dialog never asked about: the next free names are taken and named in the status.
    let first = fs.file(Path::new("/repo/sketch-01.png")).unwrap();
    fs.put(Path::new("/repo/sketch-01.png"), b"keep me");
    click(window, "chip-export");
    click(window, "chip-export-all-pages");
    view.update(window, |v, cx| {
        v.export_to(Path::new("/repo/sketch.png"), cx);
    });
    window.run_until_parked();
    assert_eq!(
        fs.file(Path::new("/repo/sketch-01.png")).unwrap(),
        b"keep me"
    );
    for n in ["01", "02"] {
        let png = fs
            .file(Path::new(&format!("/repo/sketch-2-{n}.png")))
            .unwrap_or_else(|| panic!("page {n} under a new name"));
        assert!(image::load_from_memory(&png).is_ok());
    }
    assert_eq!(fs.file(Path::new("/repo/sketch-2-01.png")).unwrap(), first);
    let status = view.read_with(window, |v, _| v.status().cloned()).unwrap();
    assert_eq!(
        status.0,
        "Exported 2 pages to /repo (sketch-2-01.png … sketch-2-02.png)"
    );
}

/// A double click (a click with a click count of 2) on `selector`.
fn double_click(window: &mut VisualTestContext, selector: &str) {
    let c = bounds(window, selector)
        .unwrap_or_else(|| panic!("no element {selector}"))
        .center();
    window.simulate_event(gpui::MouseDownEvent {
        position: c,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    window.simulate_event(gpui::MouseUpEvent {
        position: c,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
    });
    window.run_until_parked();
}

/// Types `name` into the rename field a double click opened (replacing its text) and
/// presses Enter.
fn type_name(window: &mut VisualTestContext, name: &str) {
    // Select all is the platform's own key: Cmd+A on macOS, where the field reads Ctrl+A as
    // "to the start of the line" (and the name would land in front of the old one), Ctrl+A
    // elsewhere. GPUI reads `secondary` as exactly that.
    window.simulate_keystrokes("secondary-a");
    window.simulate_input(name);
    window.simulate_keystrokes("enter");
    window.run_until_parked();
}

fn page_names(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> Vec<String> {
    view.read_with(window, |v, _| {
        v.editor()
            .unwrap()
            .notebook()
            .pages
            .iter()
            .map(|p| p.name.clone())
            .collect()
    })
}

fn current_page(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> usize {
    view.read_with(window, |v, _| v.editor().unwrap().page())
}

#[gpui::test]
fn the_page_overview_duplicates_moves_renames_and_deletes_by_clicks(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    drag(window, (0.3, 0.4), (0.7, 0.6));
    click(window, "icon-button-pages-overview");
    assert!(view.read_with(window, |v, _| v.page_overview_open()));
    assert!(bounds(window, "page-list").is_some());
    // The only page cannot be deleted: no confirmation.
    click(window, "icon-button-page-delete-0");
    assert!(bounds(window, "button-confirm-delete-page").is_none());
    assert_eq!(page_names(&view, window).len(), 1);

    // Duplicate: a copy with the stroke, shown after the original.
    click(window, "icon-button-page-duplicate-0");
    let names = page_names(&view, window);
    assert_eq!(names.len(), 2);
    assert_eq!(current_page(&view, window), 1);
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().drawing().stroke_count()),
        1
    );

    // Rename the copy by double-tapping its card.
    double_click(window, "page-1");
    type_name(window, "Copy");
    assert_eq!(page_names(&view, window)[1], "Copy");
    // Or with its pencil button.
    click(window, "icon-button-page-rename-0");
    type_name(window, "First");
    assert_eq!(page_names(&view, window), ["First", "Copy"]);

    // Move it earlier, then later again; it stays the current page.
    click(window, "icon-button-page-earlier-1");
    assert_eq!(page_names(&view, window), ["Copy", "First"]);
    assert_eq!(current_page(&view, window), 0);
    click(window, "icon-button-page-later-0");
    assert_eq!(page_names(&view, window), ["First", "Copy"]);
    assert_eq!(current_page(&view, window), 1);

    // Delete asks first; Cancel keeps the page.
    click(window, "icon-button-page-delete-1");
    assert!(bounds(window, "button-confirm-delete-page").is_some());
    click(window, "button-cancel-delete-page");
    assert!(bounds(window, "button-confirm-delete-page").is_none());
    assert_eq!(page_names(&view, window).len(), 2);
    // Delete, confirmed.
    click(window, "icon-button-page-delete-1");
    click(window, "button-confirm-delete-page");
    assert_eq!(page_names(&view, window), ["First"]);
    // Now the last page: the delete button does nothing.
    click(window, "icon-button-page-delete-0");
    assert!(bounds(window, "button-confirm-delete-page").is_none());
    // Ctrl+Z brings the deleted page back.
    window.simulate_keystrokes("ctrl-z");
    window.run_until_parked();
    assert_eq!(page_names(&view, window), ["First", "Copy"]);

    // Add a page from the overview; it stays open.
    click(window, "button-overview-add");
    assert_eq!(page_names(&view, window).len(), 3);
    assert!(view.read_with(window, |v, _| v.page_overview_open()));

    // A tap on a card opens that page and closes the overview.
    click(window, "page-0");
    assert_eq!(current_page(&view, window), 0);
    assert!(!view.read_with(window, |v, _| v.page_overview_open()));
    assert!(bounds(window, "page-list").is_none());
    // Ctrl+Shift+P opens it again; Esc closes it and stays in the editor.
    window.simulate_keystrokes("ctrl-shift-p");
    assert!(view.read_with(window, |v, _| v.page_overview_open()));
    window.simulate_keystrokes("escape");
    assert!(!view.read_with(window, |v, _| v.page_overview_open()));
    assert!(view.read_with(window, |v, _| v.editor().is_some()));
}

#[gpui::test]
fn a_page_card_drags_onto_another_to_move_the_page(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    click(window, "icon-button-page-add");
    click(window, "icon-button-page-add");
    let names = page_names(&view, window);
    click(window, "icon-button-pages-overview");
    let from = bounds(window, "page-card-0").unwrap().center();
    let to = bounds(window, "page-card-2").unwrap().center();
    window.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        window.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    window.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    assert_eq!(
        page_names(&view, window),
        [names[1].clone(), names[2].clone(), names[0].clone()]
    );
    // The overview stays open after a move.
    assert!(view.read_with(window, |v, _| v.page_overview_open()));
}

#[gpui::test]
fn the_page_bar_turns_pages_and_goes_to_a_typed_number(cx: &mut TestAppContext) {
    use gitaverse_ui_imagination::view::TurnKind;
    use std::time::Duration;

    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    click(window, "icon-button-page-add");
    click(window, "icon-button-page-add");
    let turn = |view: &Entity<ImaginationView>, window: &mut VisualTestContext| {
        view.read_with(window, |v, _| v.page_turn())
    };
    let settle = |window: &mut VisualTestContext| {
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
    };
    // Adding a page turns forward to it.
    assert_eq!(turn(&view, window), Some(TurnKind::Forward));
    settle(window);
    assert_eq!(turn(&view, window), None);
    assert!(bounds(window, "page-turn").is_none());
    assert_eq!(current_page(&view, window), 2);
    // The canvas ends where the bar begins.
    let canvas = bounds(window, "imagination-canvas").unwrap();
    let bar = bounds(window, "page-bar").unwrap();
    assert!(canvas.origin.y + canvas.size.height <= bar.origin.y + px(0.5));

    // Previous: the page turns backward, and the pen draws on the new page at once.
    click(window, "icon-button-page-previous");
    assert_eq!(current_page(&view, window), 1);
    assert_eq!(turn(&view, window), Some(TurnKind::Backward));
    assert!(bounds(window, "page-turn").is_some());
    drag(window, (0.3, 0.4), (0.7, 0.6));
    assert_eq!(strokes(&view, window), 1);
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().notebook().pages[1]
            .drawing
            .stroke_count()),
        1
    );
    settle(window);
    assert!(bounds(window, "page-turn").is_none());
    click(window, "icon-button-page-next");
    assert_eq!(turn(&view, window), Some(TurnKind::Forward));
    settle(window);

    // Home and End: the first and last page, a fade.
    window.simulate_keystrokes("home");
    assert_eq!(current_page(&view, window), 0);
    assert_eq!(turn(&view, window), Some(TurnKind::Fade));
    window.simulate_keystrokes("end");
    assert_eq!(current_page(&view, window), 2);
    settle(window);

    // A tap on the page number types a page to go to: a fade.
    click(window, "page-number");
    type_name(window, "2");
    assert_eq!(current_page(&view, window), 1);
    assert_eq!(turn(&view, window), Some(TurnKind::Fade));
    settle(window);
    // Not a page: the status says so and the page stays.
    click(window, "page-number");
    type_name(window, "9");
    assert_eq!(current_page(&view, window), 1);
    let status = view.read_with(window, |v, _| v.status().cloned()).unwrap();
    assert_eq!(status, ("Type a page number from 1 to 3".to_owned(), true));

    // The View menu turns the animation off (a setting that follows the user).
    click(window, "chip-view-menu");
    click(window, "chip-view-page-turn");
    assert!(!view.read_with(window, |v, _| v.prefs().page_turn));
    window.simulate_keystrokes("pageup");
    assert_eq!(current_page(&view, window), 0);
    assert_eq!(turn(&view, window), None);
}

#[gpui::test]
fn the_layer_toolbar_groups_locks_renames_and_deletes(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    // Tall enough that the side panel shows the layer toolbar without scrolling.
    window.simulate_resize(size(px(1440.0), px(1400.0)));
    window.run_until_parked();
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    click(window, "button-layer-add");
    click(window, "button-layer-add");
    let layers = |window: &mut VisualTestContext| {
        view.read_with(window, |v, _| v.editor().unwrap().drawing().layers.clone())
    };
    let groups = |window: &mut VisualTestContext| {
        view.read_with(window, |v, _| v.editor().unwrap().drawing().groups.clone())
    };
    assert_eq!(layers(window).len(), 3);
    // Nothing grouped yet: Ungroup and Move out cannot act.
    click(window, "button-layer-ungroup");
    click(window, "button-layer-move-out");
    assert!(groups(window).is_empty());

    // Select layers 1 and 2 and press Ctrl+G: a group row appears.
    click(window, "layer-1");
    let b = bounds(window, "layer-2").unwrap();
    window.simulate_click(b.center(), Modifiers::secondary_key());
    window.run_until_parked();
    window.simulate_keystrokes("ctrl-g");
    window.run_until_parked();
    let g = groups(window);
    assert_eq!(g.len(), 1, "Ctrl+G grouped the selection");
    let id = g[0].id;
    let row = format!("group-{}", id.0);
    assert!(bounds(window, &row).is_some());
    let l = layers(window);
    assert_eq!(
        (l[0].group, l[1].group, l[2].group),
        (None, Some(id), Some(id))
    );

    // Collapse hides the group's layer rows; expanding shows them again.
    let toggle = format!("icon-button-group-toggle-{}", id.0);
    click(window, &toggle);
    assert!(bounds(window, "layer-1").is_none() && bounds(window, "layer-2").is_none());
    assert!(bounds(window, "layer-0").is_some());
    click(window, &toggle);
    assert!(bounds(window, "layer-1").is_some());

    // The group's eye hides it, and shows it again.
    let eye = format!("icon-button-group-visible-{}", id.0);
    click(window, &eye);
    assert!(!groups(window)[0].visible);
    click(window, &eye);
    assert!(groups(window)[0].visible);

    // Rename the group by double-clicking its row.
    double_click(window, &row);
    type_name(window, "Sky");
    assert_eq!(groups(window)[0].name, "Sky");

    // Lock layer 2: a stroke on it is refused; unlocked, it draws.
    click(window, "layer-2");
    click(window, "icon-button-layer-lock-2");
    assert!(layers(window)[2].locked);
    drag(window, (0.3, 0.4), (0.7, 0.6));
    assert_eq!(strokes(&view, window), 0, "a locked layer takes no strokes");
    click(window, "icon-button-layer-lock-2");
    assert!(!layers(window)[2].locked);
    drag(window, (0.3, 0.4), (0.7, 0.6));
    assert_eq!(strokes(&view, window), 1);

    // Move layer 2 out of the group with the toolbar.
    click(window, "button-layer-move-out");
    let l = layers(window);
    assert_eq!(l.iter().filter(|l| l.group == Some(id)).count(), 1);

    // Select the group and ungroup it with Ctrl+Shift+G.
    click(window, &row);
    window.simulate_keystrokes("ctrl-shift-g");
    window.run_until_parked();
    assert!(groups(window).is_empty());
    assert!(layers(window).iter().all(|l| l.group.is_none()));

    // Group layers 0 and 1 with the toolbar button, then delete the group: it asks first.
    click(window, "layer-0");
    let b = bounds(window, "layer-1").unwrap();
    window.simulate_click(b.center(), Modifiers::secondary_key());
    window.run_until_parked();
    click(window, "button-layer-group");
    let g = groups(window);
    assert_eq!(g.len(), 1);
    click(window, &format!("group-{}", g[0].id.0));
    click(window, "button-layer-delete-selected");
    assert!(bounds(window, "button-confirm-layers-yes").is_some());
    click(window, "button-confirm-layers-no");
    assert_eq!(groups(window).len(), 1);
    click(window, "button-layer-delete-selected");
    click(window, "button-confirm-layers-yes");
    assert!(groups(window).is_empty());
    assert_eq!(layers(window).len(), 1);
    // Ctrl+Z brings the group and its layers back.
    window.simulate_keystrokes("ctrl-z");
    window.run_until_parked();
    assert_eq!(groups(window).len(), 1);
    assert_eq!(layers(window).len(), 3);
}

#[gpui::test]
fn a_new_drawing_in_an_idea_gets_the_chosen_size(cx: &mut TestAppContext) {
    use gitaverse_ui_imagination::model::CanvasPreset;
    let (fs, dir) = repo();
    let lib = Library::new(&dir, Arc::new(fs.clone()));
    futures_lite::future::block_on(lib.create_idea("Rockets")).unwrap();
    let (view, window) = open(cx, &fs, &dir);
    click(window, "icon-button-idea-new-Rockets");
    assert!(view.read_with(window, |v, _| v.new_dialog_open()));
    view.update(window, |v, cx| {
        v.set_new_dialog_size(CanvasPreset::FullHd.size(), cx);
    });
    window.run_until_parked();
    click(window, "button-new-create");
    let r = view
        .read_with(window, |v, _| v.open_drawing().cloned())
        .expect("an open drawing");
    assert_eq!(r.idea.as_deref(), Some("Rockets"));
    let json = fs
        .file(
            &dir.join(".imagination/Rockets")
                .join(&r.name)
                .join(DRAWING_FILE),
        )
        .expect("the drawing in the idea's folder");
    let nb = format::from_json(&json).unwrap();
    assert_eq!((nb.width(), nb.height()), (1920, 1080));
    // A custom size too.
    view.update(window, ImaginationView::leave_editor);
    window.run_until_parked();
    click(window, "icon-button-idea-new-Rockets");
    view.update(window, |v, cx| v.set_new_dialog_text("640", "480", cx));
    window.run_until_parked();
    click(window, "button-new-create");
    let r = view
        .read_with(window, |v, _| v.open_drawing().cloned())
        .expect("a second open drawing");
    assert_eq!(r.idea.as_deref(), Some("Rockets"));
    let json = fs
        .file(
            &dir.join(".imagination/Rockets")
                .join(&r.name)
                .join(DRAWING_FILE),
        )
        .unwrap();
    let nb = format::from_json(&json).unwrap();
    assert_eq!((nb.width(), nb.height()), (640, 480));
}

// --- reopening where you left off (Rust addition, F-020) --------------------------------------

/// A drawing `Moon` with three pages in the repository.
fn moon(fs: &MemoryImaginationFs, dir: &Path) -> DrawingRef {
    let lib = Library::new(dir, Arc::new(fs.clone()));
    let mut nb = Notebook::new(400, 300);
    for _ in 0..2 {
        let page = nb.blank_page();
        nb.pages.push(page);
    }
    futures_lite::future::block_on(lib.create_drawing(None, "Moon", &nb)).unwrap()
}

#[gpui::test]
fn session_state_follows_the_open_drawing_and_page(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let r = moon(&fs, &dir);
    let (view, window) = open(cx, &fs, &dir);
    let gallery = view.read_with(window, |v, _| v.session_state());
    assert_eq!(gallery.drawing, None);
    click(window, "open-Moon");
    window.simulate_keystrokes("pagedown");
    window.run_until_parked();
    let st = view.read_with(window, |v, _| v.session_state());
    assert_eq!(st.drawing.as_deref(), Some(r.repo_path().as_str()));
    assert_eq!(st.page, 1);
    // The canvas was sized: its fitted view is known.
    let zoom = view.read_with(window, |v, _| v.editor().unwrap().view.zoom);
    assert_eq!(st.zoom, Some(zoom));
}

#[gpui::test]
fn restore_session_opens_the_drawing_at_its_page_with_its_view(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let r = moon(&fs, &dir);
    let (view, window) = open(cx, &fs, &dir);
    let saved = gitaverse_ui_model::ImaginationTabState {
        drawing: Some(r.repo_path()),
        page: 2,
        zoom: Some(2.5),
        rotation: 0.5,
        pan: (30.0, -20.0),
    };
    view.update_in(window, |v, window, cx| {
        v.restore_session(saved.clone(), window, cx);
    });
    window.run_until_parked();
    let (open, page, t) = view.read_with(window, |v, _| {
        let e = v.editor().unwrap();
        (v.open_drawing().cloned(), e.page(), e.view)
    });
    assert_eq!(open, Some(r));
    assert_eq!(page, 2);
    // The saved view, not the fitted one.
    assert_eq!((t.zoom, t.rotation, t.pan), (2.5, 0.5, (30.0, -20.0)));
    assert_eq!(view.read_with(window, |v, _| v.session_state()), saved);
    // A page past the end goes to the last page.
    view.update_in(window, |v, window, cx| {
        v.leave_editor(cx);
        v.restore_session(
            gitaverse_ui_model::ImaginationTabState {
                page: 40,
                zoom: None,
                ..saved.clone()
            },
            window,
            cx,
        );
    });
    window.run_until_parked();
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 2);
}

#[gpui::test]
fn restoring_a_drawing_that_is_gone_stays_in_the_gallery(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = open(cx, &fs, &dir);
    let saved = gitaverse_ui_model::ImaginationTabState {
        drawing: Some(".imagination/Gone/drawing.json".to_owned()),
        page: 1,
        ..Default::default()
    };
    view.update_in(window, |v, window, cx| {
        v.restore_session(saved, window, cx);
    });
    window.run_until_parked();
    assert!(view.read_with(window, |v, _| v.open_drawing().is_none()));
    let status = view.read_with(window, |v, _| v.status().cloned());
    assert!(status.is_some_and(|s| s.1), "an open error is reported");
    assert_eq!(
        view.read_with(window, |v, _| v.session_state().drawing),
        None
    );
}

// ------------------------------------------------------------ the stroke being drawn is kept

/// A new drawing open in the editor.
fn new_drawing<'a>(
    cx: &'a mut TestAppContext,
    fs: &MemoryImaginationFs,
    dir: &Path,
) -> (Entity<ImaginationView>, &'a mut VisualTestContext) {
    let (view, window) = open(cx, fs, dir);
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    assert!(view.read_with(window, |v, _| v.editor().is_some()));
    (view, window)
}

/// The window point at fractions `f` of the canvas.
fn canvas_at(window: &mut VisualTestContext, f: (f32, f32)) -> Point<Pixels> {
    let c = bounds(window, "imagination-canvas").expect("the canvas");
    point(
        c.origin.x + c.size.width * f.0,
        c.origin.y + c.size.height * f.1,
    )
}

/// Moves the pressed pen in `n` steps from `from` to `to`, `step` apart in time.
fn pen_moves(
    window: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    n: usize,
    step: Duration,
) {
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        window.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
        if !step.is_zero() {
            window.executor().advance_clock(step);
            window.run_until_parked();
        }
    }
}

/// Presses the pen at `a` and moves it to `b`, leaving it down; returns `b`.
fn pen_down_to(window: &mut VisualTestContext, a: (f32, f32), b: (f32, f32)) -> Point<Pixels> {
    let (a, b) = (canvas_at(window, a), canvas_at(window, b));
    window.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    pen_moves(window, a, b, 6, Duration::ZERO);
    window.run_until_parked();
    b
}

fn pen_up(window: &mut VisualTestContext, at: Point<Pixels>) {
    window.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
}

fn is_drawing(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> bool {
    view.read_with(window, |v, _| v.editor().unwrap().is_drawing())
}

fn page_strokes(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> Vec<usize> {
    view.read_with(window, |v, _| {
        v.editor()
            .unwrap()
            .notebook()
            .pages
            .iter()
            .map(|p| p.drawing.stroke_count())
            .collect()
    })
}

/// Handwriting: a word, a pause of one second, then a stroke that lasts across the autosave
/// deadline of the word's last stroke (1.5 s after it ended). The save used to drop it.
#[gpui::test]
fn an_autosave_never_drops_the_stroke_being_drawn(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    assert_eq!(strokes(&view, window), 1);
    window.executor().advance_clock(Duration::from_millis(1000));
    window.run_until_parked();
    let (a, b) = (
        canvas_at(window, (0.35, 0.3)),
        canvas_at(window, (0.6, 0.4)),
    );
    window.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    window.run_until_parked();
    // 40 samples 20 ms apart: the autosave deadline passes 500 ms into the stroke.
    pen_moves(window, a, b, 40, Duration::from_millis(20));
    assert!(
        is_drawing(&view, window),
        "the autosave dropped the stroke being drawn"
    );
    pen_up(window, b);
    assert_eq!(strokes(&view, window), 2);
}

/// Control: the same stroke after a short pause ends before the deadline.
#[gpui::test]
fn a_stroke_that_ends_before_the_autosave_is_kept(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    window.executor().advance_clock(Duration::from_millis(200));
    window.run_until_parked();
    let (a, b) = (
        canvas_at(window, (0.35, 0.3)),
        canvas_at(window, (0.6, 0.4)),
    );
    window.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    pen_moves(window, a, b, 40, Duration::from_millis(20));
    assert!(is_drawing(&view, window));
    pen_up(window, b);
    assert_eq!(strokes(&view, window), 2);
}

#[gpui::test]
fn saving_with_the_keyboard_waits_for_the_pen(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    let b = pen_down_to(window, (0.35, 0.3), (0.6, 0.4));
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert!(is_drawing(&view, window), "the save dropped the stroke");
    pen_up(window, b);
    assert_eq!(strokes(&view, window), 2);
    window.executor().advance_clock(AUTOSAVE_DELAY * 2);
    window.run_until_parked();
    assert!(!view.read_with(window, |v, _| v.has_unsaved_changes()));
    let file = dir.join(".imagination/Untitled sketch").join(DRAWING_FILE);
    let saved = format::from_json(&fs.file(&file).unwrap()).unwrap();
    assert_eq!(saved.stroke_count(), 2);
}

/// The autosave put off by a stroke still runs once the pen lifts.
#[gpui::test]
fn the_put_off_autosave_runs_after_the_stroke(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    let (a, b) = (
        canvas_at(window, (0.35, 0.3)),
        canvas_at(window, (0.6, 0.4)),
    );
    window.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    // The pen rests 3 s mid-stroke: two autosave deadlines pass.
    pen_moves(window, a, b, 30, Duration::from_millis(100));
    assert!(is_drawing(&view, window));
    assert!(view.read_with(window, |v, _| v.has_unsaved_changes()));
    pen_up(window, b);
    window.executor().advance_clock(AUTOSAVE_DELAY * 2);
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 2);
    assert!(!view.read_with(window, |v, _| v.has_unsaved_changes()));
}

/// A second tip press with no release in between (a lost mouse-up) keeps the first stroke.
#[gpui::test]
fn a_second_press_keeps_the_first_stroke(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    pen_down_to(window, (0.2, 0.3), (0.4, 0.35));
    let d = pen_down_to(window, (0.5, 0.3), (0.7, 0.35));
    assert!(is_drawing(&view, window));
    pen_up(window, d);
    assert_eq!(
        strokes(&view, window),
        2,
        "the second press dropped the first"
    );
}

/// Back and Forward (side buttons, or a swipe the Mac reports as one) mid-stroke.
#[gpui::test]
fn back_and_forward_do_nothing_while_drawing(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    let b = pen_down_to(window, (0.35, 0.3), (0.6, 0.4));
    for nav in [NavigationDirection::Back, NavigationDirection::Forward] {
        window.simulate_mouse_down(b, MouseButton::Navigate(nav), Modifiers::none());
        window.simulate_mouse_up(b, MouseButton::Navigate(nav), Modifiers::none());
        window.run_until_parked();
        assert!(is_drawing(&view, window), "{nav:?} dropped the stroke");
        assert_eq!(strokes(&view, window), 1, "{nav:?} undid or redid");
    }
    pen_up(window, b);
    assert_eq!(strokes(&view, window), 2);
}

#[gpui::test]
fn undo_waits_for_the_pen(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    let b = pen_down_to(window, (0.35, 0.3), (0.6, 0.4));
    window.simulate_keystrokes("ctrl-z");
    window.run_until_parked();
    assert!(is_drawing(&view, window), "Undo dropped the stroke");
    assert_eq!(strokes(&view, window), 1);
    window.simulate_keystrokes("ctrl-shift-z");
    window.run_until_parked();
    assert!(is_drawing(&view, window), "Redo dropped the stroke");
    pen_up(window, b);
    assert_eq!(strokes(&view, window), 2);
    window.simulate_keystrokes("ctrl-z");
    window.run_until_parked();
    assert_eq!(strokes(&view, window), 1);
}

/// A page key mid-stroke (a tablet key mapped to it) finishes the stroke on its page first.
#[gpui::test]
fn a_page_key_while_drawing_keeps_the_stroke(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    click(window, "icon-button-page-add");
    window.simulate_keystrokes("pageup");
    window.run_until_parked();
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 0);
    let b = pen_down_to(window, (0.35, 0.3), (0.6, 0.4));
    window.simulate_keystrokes("pagedown");
    window.run_until_parked();
    assert_eq!(view.read_with(window, |v, _| v.editor().unwrap().page()), 1);
    assert!(!is_drawing(&view, window));
    assert_eq!(page_strokes(&view, window), vec![1, 0]);
    // The button is still held: the rest of the motion draws nothing on the new page.
    let c = canvas_at(window, (0.7, 0.6));
    pen_moves(window, b, c, 6, Duration::ZERO);
    window.run_until_parked();
    assert!(!is_drawing(&view, window));
    pen_up(window, c);
    assert_eq!(page_strokes(&view, window), vec![1, 0]);
}

/// The tab closed (the view released) mid-stroke: the stroke so far is saved.
#[gpui::test]
fn closing_while_drawing_saves_the_stroke(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    pen_down_to(window, (0.3, 0.3), (0.6, 0.6));
    assert!(is_drawing(&view, window));
    let file = dir.join(".imagination/Untitled sketch").join(DRAWING_FILE);
    window.update(|window, _| window.remove_window());
    drop(view);
    window.run_until_parked();
    cx.update(|_| {});
    cx.run_until_parked();
    let after = format::from_json(&fs.file(&file).unwrap()).unwrap();
    assert_eq!(after.stroke_count(), 1);
}

/// Escape is the one way to drop the stroke being drawn.
#[gpui::test]
fn escape_still_cancels_the_stroke(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    let b = pen_down_to(window, (0.35, 0.3), (0.6, 0.4));
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert!(!is_drawing(&view, window));
    assert!(
        view.read_with(window, |v, _| v.editor().is_some()),
        "still open"
    );
    let c = canvas_at(window, (0.7, 0.6));
    pen_moves(window, b, c, 6, Duration::ZERO);
    window.run_until_parked();
    assert!(!is_drawing(&view, window), "the drag ended");
    pen_up(window, c);
    assert_eq!(strokes(&view, window), 1);
}

/// Going back to the gallery while a save is still running: the edits made after that save's
/// snapshot are written after it, not lost with the editor.
#[gpui::test]
fn leaving_while_a_save_runs_keeps_the_later_edits(cx: &mut TestAppContext) {
    let (fs, dir) = repo();
    let (view, window) = new_drawing(cx, &fs, &dir);
    drag(window, (0.2, 0.3), (0.3, 0.35));
    view.update_in(window, |v, window, cx| {
        // The save takes its snapshot (one layer) and runs in the background; a layer is added
        // before it ends, then the editor is left.
        v.save(cx);
        v.run(Command::NewLayer, window, cx);
        v.leave_editor(cx);
    });
    window.run_until_parked();
    let file = dir.join(".imagination/Untitled sketch").join(DRAWING_FILE);
    let saved = format::from_json(&fs.file(&file).unwrap()).unwrap();
    assert_eq!(
        saved.pages[0].drawing.layers.len(),
        2,
        "the new layer was saved"
    );
    assert_eq!(saved.stroke_count(), 1);
}

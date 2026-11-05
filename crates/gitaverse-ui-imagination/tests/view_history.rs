//! The Imagination view's git history, paint bucket and PNG export on GPUI's headless test
//! platform, over the demo's sketchbook in memory and its made-up history
//! (`MemoryImaginationGit`; the real-git side is `gitaverse-ui-repo`'s `tests/history_int.rs`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::assert_is_empty
)]

use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::demo;
use gitaverse_ui_imagination::editor::Tool;
use gitaverse_ui_imagination::export::ExportOptions;
use gitaverse_ui_imagination::format;
use gitaverse_ui_imagination::storage::{DRAWING_FILE, DrawingRef, Library, MemoryImaginationFs};
use gitaverse_ui_imagination::view::WORKING_COPY;
use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_model::imagination::MemoryImaginationGit;
use gpui::{Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size};

const REPO: &str = "/repo";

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

/// The demo's sketchbook and history at `/repo`, in a view with the history.
fn sketchbook(
    cx: &mut TestAppContext,
) -> (
    MemoryImaginationFs,
    Entity<ImaginationView>,
    &mut VisualTestContext,
) {
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let fs = MemoryImaginationFs::new();
    let lib = Library::new(REPO, Arc::new(fs.clone()));
    futures_lite::future::block_on(demo::seed(&lib)).unwrap();
    let git = MemoryImaginationGit::new();
    demo::seed_history(&git);
    let files = Arc::new(fs.clone());
    let (view, window) = cx.add_window_view(move |window, cx| {
        ImaginationView::new(REPO, files, window, cx).with_git(Arc::new(git), cx)
    });
    window.simulate_resize(size(px(1440.0), px(900.0)));
    window.run_until_parked();
    (fs, view, window)
}

#[gpui::test]
fn the_gallery_shows_commit_counts_and_uncommitted_badges(cx: &mut TestAppContext) {
    let (_, view, window) = sketchbook(cx);
    let lanes = DrawingRef::in_idea("Universe", "Lanes and stars");
    let moon = DrawingRef::loose("Moon base");
    let (l, m) = view.read_with(window, |v, _| (v.badge(&lanes), v.badge(&moon)));
    let (l, m) = (l.unwrap(), m.unwrap());
    assert_eq!((l.commits, l.uncommitted), (4, false));
    assert_eq!((m.commits, m.uncommitted), (2, true));
    assert!(bounds(window, "card-commits-Universe/Lanes and stars").is_some());
    assert!(bounds(window, "card-uncommitted-Moon base").is_some());
    assert!(bounds(window, "card-uncommitted-Universe/Lanes and stars").is_none());
}

#[gpui::test]
fn the_history_compares_versions_and_restores_one(cx: &mut TestAppContext) {
    let (fs, view, window) = sketchbook(cx);
    // "Open in Imagination" names the drawing by its path in the repository.
    let opened = view.update_in(window, |v, window, cx| {
        v.open_repo_path(demo::LANES_PATH, window, cx)
    });
    assert!(opened);
    window.run_until_parked();
    assert_eq!(
        view.read_with(window, |v, _| v.open_drawing().cloned()),
        Some(DrawingRef::in_idea("Universe", "Lanes and stars"))
    );
    window.simulate_keystrokes("h");
    window.run_until_parked();
    assert!(view.read_with(window, |v, _| v.history_open()));
    let versions = view.read_with(window, |v, _| v.history_versions());
    let titles: Vec<String> = versions
        .iter()
        .map(gitaverse_ui_imagination::view::Version::title)
        .collect();
    assert_eq!(
        titles,
        [
            "Brighter stars and the merge lane",
            "Group the drawings in an idea",
            "Commits as stars",
            "Sketch two lanes"
        ],
        "committed and unchanged: no working copy entry"
    );
    assert!(bounds(window, "history-entry-3").is_some());

    // The move changed nothing that is drawn.
    click(window, "history-entry-1");
    let (summary, changes) = view.read_with(window, |v, _| v.compare_summary()).unwrap();
    assert_eq!(summary, "No changes");
    assert!(changes.is_empty());
    assert!(bounds(window, "history-compare").is_some());

    // The newest commit against the one before: a lane and brighter stars.
    click(window, "history-entry-0");
    let (summary, _) = view.read_with(window, |v, _| v.compare_summary()).unwrap();
    assert!(
        summary.contains("added") && summary.contains("removed"),
        "{summary}"
    );

    // Against the first sketch, chosen as the base: the stars layer came since.
    click(window, "icon-button-history-base-3");
    let (_, changes) = view.read_with(window, |v, _| v.compare_summary()).unwrap();
    assert_eq!(changes, ["Layer “Stars” added"]);

    // Restore the first sketch: one undoable edit, saved as a working-copy change.
    click(window, "history-entry-3");
    click(window, "button-history-restore");
    let drawing = view.read_with(window, |v, _| v.editor().unwrap().drawing().clone());
    assert_eq!(drawing.layers.len(), 1);
    assert_eq!(drawing.stroke_count(), 2);
    assert!(
        bounds(window, "history-compare").is_none(),
        "the canvas shows again"
    );
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    let file = PathBuf::from(REPO)
        .join(".imagination/Universe/Lanes and stars")
        .join(DRAWING_FILE);
    let saved = format::from_json(&fs.file(&file).unwrap()).unwrap();
    assert_eq!(saved, drawing);
    window.simulate_keystrokes("ctrl-z");
    let back = view.read_with(window, |v, _| v.editor().unwrap().drawing().clone());
    assert_eq!(back, demo::lanes_and_stars());

    // Reopened with unsaved changes, the list starts with the working copy.
    window.simulate_keystrokes("h");
    assert!(!view.read_with(window, |v, _| v.history_open()));
    window.simulate_keystrokes("h");
    window.run_until_parked();
    assert!(!view.read_with(window, |v, _| v.history_loading()));
    let first = view.read_with(window, |v, _| v.history_versions()[0].clone());
    assert_eq!(first.id, WORKING_COPY);
    // Escape closes a compare before it leaves the editor.
    click(window, "history-entry-0");
    window.simulate_keystrokes("escape");
    assert!(view.read_with(window, |v, _| v.open_drawing().is_some()));
    assert!(bounds(window, "history-compare").is_none());
}

#[gpui::test]
fn g_fills_with_the_paint_bucket(cx: &mut TestAppContext) {
    let (_, view, window) = sketchbook(cx);
    click(window, "open-Moon base");
    let before = view.read_with(window, |v, _| v.editor().unwrap().drawing().stroke_count());
    window.simulate_keystrokes("g");
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().tool()),
        Tool::Fill
    );
    assert!(bounds(window, "slider-tolerance").is_some());
    assert!(bounds(window, "tool-fill").is_some());
    click(window, "chip-fill-sample-all");
    let c = bounds(window, "imagination-canvas").unwrap();
    window.simulate_click(
        gpui::point(
            c.origin.x + c.size.width * 0.2,
            c.origin.y + c.size.height * 0.2,
        ),
        Modifiers::none(),
    );
    window.run_until_parked();
    let (count, fill) = view.read_with(window, |v, _| {
        let d = v.editor().unwrap().drawing();
        (
            d.stroke_count(),
            d.layers[0].strokes.last().unwrap().fill.clone(),
        )
    });
    assert_eq!(count, before + 1);
    assert!(fill.unwrap().sample_all);
    window.simulate_keystrokes("ctrl-z");
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().drawing().stroke_count()),
        before
    );
}

#[gpui::test]
fn export_png_saves_where_the_dialog_says(cx: &mut TestAppContext) {
    let (fs, view, window) = sketchbook(cx);
    click(window, "open-Moon base");
    click(window, "chip-export");
    assert_eq!(
        view.read_with(window, |v, _| v.export_options()),
        Some(ExportOptions::default())
    );
    assert!(bounds(window, "export-popover").is_some());
    click(window, "chip-export-scale-2");
    click(window, "chip-export-transparent");
    assert_eq!(
        view.read_with(window, |v, _| v.export_options()),
        Some(ExportOptions {
            scale: 2,
            transparent: true
        })
    );
    click(window, "button-export-save");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|dir| {
        assert_eq!(dir, std::path::Path::new(REPO));
        Some(PathBuf::from("/repo/moon.png"))
    });
    cx.run_until_parked();
    let png = fs
        .file(std::path::Path::new("/repo/moon.png"))
        .expect("the export");
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(
        img.dimensions(),
        (demo::DEMO_SIZE.0 * 2, demo::DEMO_SIZE.1 * 2)
    );
    assert_eq!(img.get_pixel(0, 0).0[3], 0, "transparent paper");
    let status = view.read_with(cx, |v, _| v.status().cloned()).unwrap();
    assert!(
        status.0.starts_with("Exported /repo/moon.png"),
        "{status:?}"
    );
    assert!(view.read_with(cx, |v, _| v.export_options()).is_none());
}

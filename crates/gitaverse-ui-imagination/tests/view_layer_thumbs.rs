//! The layers panel's thumbnails on GPUI's headless test platform (rust-coding-standards.md
//! §15.6): every layer and group row shows a picture of its content, drawn in the background a
//! moment after an edit, and an edit redraws only the pictures whose content changed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_precision_loss,
    clippy::many_single_char_names
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::stack::StackItem;
use gitaverse_ui_imagination::storage::MemoryImaginationFs;
use gitaverse_ui_model::ThemeKind;
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, RenderImage, TestAppContext, VisualTestContext,
    point, px, size,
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
    window.run_until_parked();
    click(window, "button-new-drawing");
    click(window, "button-new-create");
    (view, window)
}

/// Lets the thumbnails' delay pass and their background work finish.
fn settle(window: &mut VisualTestContext) {
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
}

/// Drags across the canvas from `a` to `b` (fractions of its size), as a pen stroke.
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

fn thumb(
    view: &Entity<ImaginationView>,
    window: &mut VisualTestContext,
    item: StackItem,
) -> Option<Arc<RenderImage>> {
    view.read_with(window, |v, _| v.layer_thumbnail(item))
}

fn renders(view: &Entity<ImaginationView>, window: &mut VisualTestContext) -> u64 {
    view.read_with(window, |v, _| v.layer_thumbnail_renders())
}

/// Whether an image has a pixel that is not fully transparent.
fn has_ink(image: &RenderImage) -> bool {
    image
        .as_bytes(0)
        .is_some_and(|b| b.as_chunks::<4>().0.iter().any(|px| px[3] > 0))
}

#[gpui::test]
fn every_layer_row_shows_a_thumbnail_redrawn_only_when_its_layer_changes(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    click(window, "button-layer-add");
    click(window, "button-layer-add");
    settle(window);
    for i in 0..3 {
        let image = thumb(&view, window, StackItem::Layer(i))
            .unwrap_or_else(|| panic!("layer {i} has a thumbnail"));
        assert!(!has_ink(&image), "an empty layer's picture is blank");
        assert!(bounds(window, &format!("layer-thumb-{i}")).is_some());
    }
    // Three empty layers look alike: one picture serves them all.
    assert_eq!(renders(&view, window), 1);

    // A stroke on the active (top) layer redraws its picture only, once its delay passed.
    drag(window, (0.3, 0.4), (0.7, 0.6));
    let before = renders(&view, window);
    settle(window);
    assert_eq!(renders(&view, window), before + 1);
    assert!(has_ink(&thumb(&view, window, StackItem::Layer(2)).unwrap()));
    assert!(!has_ink(
        &thumb(&view, window, StackItem::Layer(0)).unwrap()
    ));

    // Hiding a layer, renaming or moving it draws nothing new.
    let before = renders(&view, window);
    click(window, "icon-button-layer-visible-2");
    settle(window);
    click(window, "icon-button-layer-down-2");
    settle(window);
    assert_eq!(renders(&view, window), before);
    assert!(has_ink(&thumb(&view, window, StackItem::Layer(1)).unwrap()));
    assert!(!has_ink(
        &thumb(&view, window, StackItem::Layer(2)).unwrap()
    ));
}

#[gpui::test]
fn a_group_row_shows_its_visible_layers_composited(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    click(window, "button-layer-add");
    drag(window, (0.3, 0.4), (0.7, 0.6));
    // Group the two layers with taps (pen-only use): the top one, then Ctrl-tap the other.
    click(window, "layer-1");
    let b = bounds(window, "layer-0").unwrap();
    window.simulate_click(b.center(), Modifiers::secondary_key());
    window.run_until_parked();
    click(window, "button-layer-group");
    settle(window);
    let id = view.read_with(window, |v, _| v.editor().unwrap().drawing().groups[0].id);
    let group = StackItem::Group(id);
    assert!(has_ink(&thumb(&view, window, group).unwrap()));
    assert!(bounds(window, &format!("group-thumb-{}", id.0)).is_some());

    // Hiding the inked layer empties the group's picture; its own picture stays.
    click(window, "icon-button-layer-visible-1");
    settle(window);
    assert!(!has_ink(&thumb(&view, window, group).unwrap()));
    assert!(has_ink(&thumb(&view, window, StackItem::Layer(1)).unwrap()));
}

#[gpui::test]
fn the_thumbnail_leaves_the_row_room_for_its_name_and_buttons(cx: &mut TestAppContext) {
    let (_view, window) = editor(cx);
    click(window, "button-layer-add");
    settle(window);
    let row = bounds(window, "layer-1").expect("the layer's name");
    let thumb = bounds(window, "layer-thumb-1").expect("the thumbnail");
    let eye = bounds(window, "icon-button-layer-visible-1").expect("the eye");
    let delete = bounds(window, "icon-button-layer-delete-1").expect("the delete button");
    let wheel = bounds(window, "wheel").expect("the side panel");
    // Eye, thumbnail, name, ..., delete from left to right, all inside the side panel.
    assert!(eye.right() <= thumb.left() && thumb.right() <= row.left());
    assert!(row.right() <= delete.left());
    assert!(row.size.width >= px(56.0), "the name keeps room: {row:?}");
    let panel_right = wheel.center().x + px(134.0);
    assert!(delete.right() <= panel_right, "{delete:?}");
    // The page's aspect ratio inside the fixed box.
    assert_eq!(thumb.size.width, px(32.0));
    assert_eq!(thumb.size.height, px(24.0));
}

#[gpui::test]
fn moved_and_deleted_layers_show_their_own_picture_at_once(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    click(window, "button-layer-add");
    click(window, "button-layer-add");
    drag(window, (0.3, 0.4), (0.7, 0.6));
    settle(window);
    assert!(has_ink(&thumb(&view, window, StackItem::Layer(2)).unwrap()));

    // Moved down: the rows swap pictures before the thumbnails' delay passes.
    click(window, "icon-button-layer-down-2");
    assert!(has_ink(&thumb(&view, window, StackItem::Layer(1)).unwrap()));
    assert!(!has_ink(
        &thumb(&view, window, StackItem::Layer(2)).unwrap()
    ));

    // Deleted: the row taking its place does not keep its picture.
    click(window, "icon-button-layer-delete-1");
    assert_eq!(
        view.read_with(window, |v, _| v.editor().unwrap().drawing().layers.len()),
        2
    );
    for i in 0..2 {
        let image = thumb(&view, window, StackItem::Layer(i));
        assert!(image.is_none_or(|im| !has_ink(&im)), "layer {i}");
    }
    // Undone: the layer comes back with its picture, drawn without waiting.
    window.simulate_keystrokes("ctrl-z");
    window.run_until_parked();
    assert!(has_ink(&thumb(&view, window, StackItem::Layer(1)).unwrap()));
    assert!(!has_ink(
        &thumb(&view, window, StackItem::Layer(2)).unwrap()
    ));
}

#[gpui::test]
fn the_paper_has_the_pages_shape(cx: &mut TestAppContext) {
    let (view, window) = editor(cx);
    settle(window);
    let (w, h) = view.read_with(window, |v, _| {
        let d = v.editor().unwrap().drawing();
        (d.width as f32, d.height as f32)
    });
    let paper = bounds(window, "layer-thumb-0-paper").expect("the paper");
    let thumb = bounds(window, "layer-thumb-0").expect("the thumbnail box");
    let ratio = paper.size.width / paper.size.height;
    assert!((ratio - w / h).abs() < 0.05, "{paper:?} for {w}x{h}");
    assert!(paper.left() >= thumb.left() && paper.right() <= thumb.right());
    assert!(paper.top() >= thumb.top() && paper.bottom() <= thumb.bottom());
}

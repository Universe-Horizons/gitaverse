//! The layers panel's thumbnails: a small picture of each layer and group of the current
//! page, at the left of its row.
//!
//! A layer's thumbnail is its strokes alone; a group's is its layers composited with their
//! own and their inner groups' visibility and opacity. The item's own visibility and opacity
//! are left out of its picture (the row shows them: a hidden item's thumbnail is dimmed).
//! Thumbnails are transparent and sit on the page's paper colour.
//!
//! They follow the page overview's machinery ([`super::pages`]): a moment after the last edit
//! ([`super::pages::PAGE_THUMB_DELAY`]), the items whose content changed are found and drawn
//! on GPUI's background executor. What changed is found by a content fingerprint of each item
//! ([`layer_fingerprint`], [`group_fingerprint`]): the images are kept by fingerprint, so a
//! stroke redraws the picture of its layer and of the groups around it only, and moving,
//! adding or deleting layers redraws nothing that was drawn before. A stroke being drawn is
//! not committed, so nothing is redrawn while the pen moves.
//!
//! When the rows move (another page, or layers added, deleted, moved, merged or grouped, by
//! an edit or by undo), each row is pointed at once at its own picture among those drawn (a
//! row whose picture is not drawn shows none), so no row shows another layer's picture, and
//! the missing pictures are drawn without waiting.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "thumbnail sizes are small positive values"
)]

use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher};
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, Styled as _, StyledImage as _, Task, div, img, px,
};

use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::radius;

use super::canvas::straight_image;
use super::pages::PAGE_THUMB_DELAY;
use super::{ImaginationView, Mode};
use crate::model::{Drawing, GroupId, Layer, PageId, Rgb8, Stroke};
use crate::stack::StackItem;

/// A layer row's thumbnail box (logical pixels).
pub(super) const LAYER_THUMB_BOX: (f32, f32) = (32.0, 24.0);
/// The opacity of a hidden item's thumbnail.
const HIDDEN_OPACITY: f32 = 0.35;

/// The pixel size of a layer thumbnail of a `width` × `height` canvas: it fits the row's box
/// at 2× (sharp on a high-density screen), keeping the page's aspect ratio.
pub(crate) fn layer_thumb_size(width: u32, height: u32) -> (u32, u32) {
    let (bw, bh) = (LAYER_THUMB_BOX.0 * 2.0, LAYER_THUMB_BOX.1 * 2.0);
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (bw / w).min(bh / h);
    (
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    )
}

/// The logical size of a thumbnail's paper for a `width` × `height` canvas: the page's shape,
/// as large as fits inside the row box's 1 px border.
pub(crate) fn paper_size(width: u32, height: u32) -> (f32, f32) {
    let (bw, bh) = (LAYER_THUMB_BOX.0 - 2.0, LAYER_THUMB_BOX.1 - 2.0);
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (bw / w).min(bh / h);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// The layers panel's thumbnails of the current page.
#[derive(Default)]
pub(crate) struct LayerThumbs {
    /// The page they show.
    page: Option<PageId>,
    /// The images, by content fingerprint (two items with the same content share one).
    images: HashMap<u64, Arc<RenderImage>>,
    /// The fingerprint each row shows (the previous picture stays until the new one is
    /// drawn).
    shown: HashMap<StackItem, u64>,
    /// The fingerprint each row should show.
    wanted: HashMap<StackItem, u64>,
    /// The page's rows without their content ([`stack_signature`]): a change means rows moved.
    signature: Vec<(usize, Option<GroupId>)>,
    /// Draws the out-of-date thumbnails (a newer edit replaces it, which cancels it).
    task: Option<Task<()>>,
    /// How many thumbnails were drawn (the tests check that an edit redraws few).
    renders: u64,
}

impl LayerThumbs {
    /// The image row `item` shows, if it was drawn.
    pub(crate) fn image(&self, item: StackItem) -> Option<&Arc<RenderImage>> {
        self.images.get(self.shown.get(&item)?)
    }

    /// Every image, when the editor closes.
    pub(crate) fn into_images(self) -> impl Iterator<Item = Arc<RenderImage>> {
        self.images.into_values()
    }

    /// Takes stock of `wanted`: each row shows its picture when it is drawn. With `moved` (the
    /// rows moved), a row whose picture is not drawn shows nothing rather than the picture of
    /// the item that was at its place; else it keeps its previous picture until the new one
    /// is drawn. Returns the images no row needs any more.
    fn apply(&mut self, wanted: HashMap<StackItem, u64>, moved: bool) -> Vec<Arc<RenderImage>> {
        self.wanted = wanted;
        if moved {
            self.shown
                .retain(|item, fp| self.wanted.get(item) == Some(fp));
        } else {
            self.shown.retain(|item, _| self.wanted.contains_key(item));
        }
        for (&item, &fp) in &self.wanted {
            if self.images.contains_key(&fp) {
                self.shown.insert(item, fp);
            }
        }
        self.prune()
    }

    /// Takes out the images no row shows or waits for.
    fn prune(&mut self) -> Vec<Arc<RenderImage>> {
        let keep: HashSet<u64> = self
            .shown
            .values()
            .chain(self.wanted.values())
            .copied()
            .collect();
        let gone: Vec<u64> = self
            .images
            .keys()
            .filter(|k| !keep.contains(k))
            .copied()
            .collect();
        gone.iter().filter_map(|k| self.images.remove(k)).collect()
    }
}

/// A fast 64-bit hasher (the `FxHash` step with a final mix) for content fingerprints.
struct Fingerprint(u64);

const SEED: u64 = 0x517c_c1b7_2722_0a95;

impl Fingerprint {
    const fn new(tag: u64) -> Self {
        Self(tag.wrapping_mul(SEED))
    }

    fn f32(&mut self, v: f32) {
        self.write_u32(v.to_bits());
    }
}

impl Hasher for Fingerprint {
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    fn write_u8(&mut self, i: u8) {
        self.write_u64(u64::from(i));
    }

    fn write_u32(&mut self, i: u32) {
        self.write_u64(u64::from(i));
    }

    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(SEED);
    }

    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }
}

fn hash_stroke(h: &mut Fingerprint, s: &Stroke) {
    h.write_usize(s.brush.index());
    s.color.hash(h);
    h.f32(s.size);
    h.f32(s.opacity);
    s.dynamics.hash(h);
    h.write_usize(s.points.len());
    for p in &s.points {
        h.f32(p.x);
        h.f32(p.y);
        h.f32(p.pressure);
        match p.tilt {
            Some((x, y)) => {
                h.f32(x);
                h.f32(y);
            }
            None => h.write_u8(0),
        }
    }
    if let Some(f) = &s.fill {
        h.write_u32(f.x);
        h.write_u32(f.y);
        h.write_u32(f.width);
        h.write_u32(f.height);
        h.write_usize(f.runs.len());
        for &r in &f.runs {
            h.write_u32(r);
        }
    }
}

/// The content fingerprint of `layer`'s thumbnail on a `width` × `height` canvas (its
/// strokes; not its name, visibility, opacity or lock).
pub(crate) fn layer_fingerprint(layer: &Layer, width: u32, height: u32) -> u64 {
    let mut h = Fingerprint::new(1);
    h.write_u32(width);
    h.write_u32(height);
    h.write_usize(layer.strokes.len());
    for s in &layer.strokes {
        hash_stroke(&mut h, s);
    }
    h.finish()
}

/// The visibility and opacity layer `index` of `d` is composited with in group `id`'s
/// thumbnail: its own and those of its groups inside `id` (not `id`'s or its parents').
fn effect_in_group(d: &Drawing, index: usize, id: GroupId) -> (bool, f32) {
    let Some(layer) = d.layers.get(index) else {
        return (false, 0.0);
    };
    let (mut visible, mut opacity) = (layer.visible, layer.opacity);
    for g in d.ancestors(layer.group) {
        if g == id {
            break;
        }
        if let Some(g) = d.group(g) {
            visible &= g.visible;
            opacity *= g.opacity;
        }
    }
    (visible, opacity)
}

/// The content fingerprint of group `id`'s thumbnail, from its layers' fingerprints `layers`
/// (by layer index) and the effects they are composited with.
pub(crate) fn group_fingerprint(d: &Drawing, id: GroupId, layers: &[u64]) -> u64 {
    let mut h = Fingerprint::new(2);
    h.write_u32(d.width);
    h.write_u32(d.height);
    for i in d.group_range(id).unwrap_or(0..0) {
        let (visible, opacity) = effect_in_group(d, i, id);
        if !visible || opacity <= 0.0 {
            continue;
        }
        h.write_usize(i);
        h.write_u64(layers.get(i).copied().unwrap_or_default());
        h.f32(opacity);
    }
    h.finish()
}

/// What a thumbnail draws: one layer, or a group's layers with their effects, as a drawing of
/// top-level layers (rendered transparent, without paper).
fn thumb_drawing(d: &Drawing, item: StackItem) -> Drawing {
    let layer = |l: &Layer, visible: bool, opacity: f32| Layer {
        visible,
        opacity,
        group: None,
        ..l.clone()
    };
    let layers = match item {
        StackItem::Layer(i) => d
            .layers
            .get(i)
            .map(|l| layer(l, true, 1.0))
            .into_iter()
            .collect(),
        StackItem::Group(id) => d
            .group_range(id)
            .unwrap_or(0..0)
            .filter_map(|i| {
                let (visible, opacity) = effect_in_group(d, i, id);
                (visible && opacity > 0.0)
                    .then(|| d.layers.get(i).map(|l| layer(l, true, opacity)))
                    .flatten()
            })
            .collect(),
    };
    Drawing {
        width: d.width,
        height: d.height,
        background: d.background,
        layers,
        groups: Vec::new(),
    }
}

/// Draws a thumbnail (on the background executor).
fn render_thumb(d: &Drawing) -> Option<Arc<RenderImage>> {
    let (w, _) = layer_thumb_size(d.width, d.height);
    let scale = w as f32 / d.width.max(1) as f32;
    let pixmap = crate::export::render_flat(d, scale, false)?;
    straight_image(&pixmap)
}

/// The fingerprints every layer and group of `d` should show.
fn fingerprints(d: &Drawing) -> HashMap<StackItem, u64> {
    let layers: Vec<u64> = d
        .layers
        .iter()
        .map(|l| layer_fingerprint(l, d.width, d.height))
        .collect();
    let mut out: HashMap<StackItem, u64> = layers
        .iter()
        .enumerate()
        .map(|(i, &fp)| (StackItem::Layer(i), fp))
        .collect();
    for g in &d.groups {
        out.insert(StackItem::Group(g.id), group_fingerprint(d, g.id, &layers));
    }
    out
}

/// A thumbnail to draw: its fingerprint, the rows that show it and what it draws.
type Job = (u64, Vec<StackItem>, Drawing);

/// The page's rows without their content: each layer's group and the address of its stroke
/// list, which moves with the layer (see [`rows_moved`]).
fn stack_signature(d: &Drawing) -> Vec<(usize, Option<GroupId>)> {
    d.layers
        .iter()
        .map(|l| (l.strokes.as_ptr().addr(), l.group))
        .collect()
}

/// Whether the rows moved between two [`stack_signature`]s: layers added, deleted or grouped
/// (the count or the groups changed), or moved (the same stroke lists in another order). A
/// stroke added or undone keeps the rows, even when its layer's list grew to a new address;
/// two empty layers look alike, but so do their pictures.
fn rows_moved(old: &[(usize, Option<GroupId>)], new: &[(usize, Option<GroupId>)]) -> bool {
    if old.len() != new.len() || old.iter().zip(new).any(|(a, b)| a.1 != b.1) {
        return true;
    }
    if old.iter().zip(new).all(|(a, b)| a.0 == b.0) {
        return false;
    }
    let sorted = |s: &[(usize, Option<GroupId>)]| {
        let mut v: Vec<usize> = s.iter().map(|x| x.0).collect();
        v.sort_unstable();
        v
    };
    sorted(old) == sorted(new)
}

/// The fingerprint every row of `d` should show and the pictures to draw (those not in
/// `have`; each once, with the rows that show it, top of the panel first).
fn plan(d: &Drawing, have: &HashSet<u64>) -> (HashMap<StackItem, u64>, Vec<Job>) {
    let wanted = fingerprints(d);
    let mut rows: Vec<(StackItem, u64)> = wanted.iter().map(|(&i, &fp)| (i, fp)).collect();
    // Top of the panel first: groups, then layers from the top.
    rows.sort_by_key(|w| std::cmp::Reverse(w.0));
    let mut jobs: Vec<Job> = Vec::new();
    for (item, fp) in rows {
        if have.contains(&fp) {
            continue;
        }
        if let Some(job) = jobs.iter_mut().find(|j| j.0 == fp) {
            job.1.push(item);
        } else {
            jobs.push((fp, vec![item], thumb_drawing(d, item)));
        }
    }
    (wanted, jobs)
}

impl ImaginationView {
    /// Brings the layer thumbnails up to date. When the rows moved (another page, a layer
    /// added, deleted or moved), every row shows its own picture at once and the missing
    /// pictures are drawn; else, a moment after the last edit, the page is taken stock of and
    /// the changed pictures are drawn, all in the background.
    pub(crate) fn sync_layer_thumbs(&mut self, cx: &mut Context<'_, Self>) {
        let mut retired = Vec::new();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &pane.editor;
        let d = e.drawing();
        let page = e.notebook().page(e.page()).map(|p| p.id);
        let signature = stack_signature(d);
        let t = &mut pane.layer_thumbs;
        let jobs = if t.page != page || rows_moved(&t.signature, &signature) {
            if t.page != page {
                // Another page: its rows show nothing until drawn.
                t.page = page;
                t.shown.clear();
            }
            let have: HashSet<u64> = t.images.keys().copied().collect();
            let (wanted, jobs) = plan(d, &have);
            retired = t.apply(wanted, true);
            Some(jobs)
        } else {
            None
        };
        t.signature = signature;
        t.task = Some(cx.spawn(async move |this, cx| {
            let jobs = if let Some(jobs) = jobs {
                jobs
            } else {
                cx.background_executor().timer(PAGE_THUMB_DELAY).await;
                let Ok(Some((page, d, have))) = this.update(cx, |view, _| {
                    let pane = view.pane_mut()?;
                    let e = &pane.editor;
                    let page = e.notebook().page(e.page()).map(|p| p.id);
                    let have: HashSet<u64> = pane.layer_thumbs.images.keys().copied().collect();
                    Some((page, e.drawing().clone(), have))
                }) else {
                    return;
                };
                // The hashing and the copies of the strokes stay off the UI thread.
                let (wanted, jobs) = cx.background_spawn(async move { plan(&d, &have) }).await;
                let applied = this.update(cx, |view, cx| {
                    let Some(p) = view.pane_mut().filter(|p| p.layer_thumbs.page == page) else {
                        return false;
                    };
                    let retired = p.layer_thumbs.apply(wanted, false);
                    view.retired.extend(retired);
                    cx.notify();
                    true
                });
                if !applied.unwrap_or(false) {
                    return;
                }
                jobs
            };
            for (fp, items, drawing) in jobs {
                let image = cx
                    .background_spawn(async move { render_thumb(&drawing) })
                    .await;
                let alive = this.update(cx, |view, cx| {
                    let mut retired = Vec::new();
                    if let Some(p) = view.pane_mut() {
                        let t = &mut p.layer_thumbs;
                        t.renders += 1;
                        if let Some(image) = image {
                            if let Some(old) = t.images.insert(fp, image) {
                                retired.push(old);
                            }
                            for item in items {
                                if t.wanted.get(&item) == Some(&fp) {
                                    t.shown.insert(item, fp);
                                }
                            }
                        }
                        retired.extend(t.prune());
                    }
                    view.retired.extend(retired);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
        self.retired.extend(retired);
    }

    /// The layer thumbnail drawn so far for `item` of the current page, if any.
    pub fn layer_thumbnail(&self, item: StackItem) -> Option<Arc<RenderImage>> {
        match &self.mode {
            Mode::Editor(p) => p.layer_thumbs.image(item).cloned(),
            Mode::Gallery => None,
        }
    }

    /// How many layer thumbnails were drawn since the drawing was opened.
    pub fn layer_thumbnail_renders(&self) -> u64 {
        match &self.mode {
            Mode::Editor(p) => p.layer_thumbs.renders,
            Mode::Gallery => 0,
        }
    }

    /// The thumbnail of `item` for its row (decorative: the row's name says what it is, so
    /// it stays out of the accessibility tree), dimmed when the item is `hidden`.
    pub(super) fn layer_thumb(
        &self,
        item: StackItem,
        selector: String,
        hidden: bool,
        t: &Theme,
    ) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let drawing = p.editor.drawing();
        let paper = paper(drawing.background);
        let (w, h) = paper_size(drawing.width, drawing.height);
        let image = p.layer_thumbs.image(item).cloned();
        let paper_selector = format!("{selector}-paper");
        div()
            .debug_selector(move || selector.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(LAYER_THUMB_BOX.0))
            .h(px(LAYER_THUMB_BOX.1))
            .rounded(radius::XS)
            .border_1()
            .border_color(t.line2)
            .bg(t.surface)
            .overflow_hidden()
            .when(hidden, |d| d.opacity(HIDDEN_OPACITY))
            .when_some(image, |d, image| {
                d.child(
                    // The paper, the page's shape, under the transparent picture.
                    div()
                        .debug_selector(move || paper_selector.clone())
                        .flex_none()
                        .w(px(w))
                        .h(px(h))
                        .bg(paper)
                        .child(img(image).size_full().object_fit(ObjectFit::Contain)),
                )
            })
            .into_any_element()
    }
}

/// A paper colour as a GPUI colour.
fn paper(c: Rgb8) -> gpui::Rgba {
    gpui::Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "test data")]
mod tests {
    use super::*;
    use crate::model::{BrushKind, Group, StrokePoint};

    fn stroke(y: f32) -> Stroke {
        Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::new(200, 0, 0),
            size: 10.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(5.0, y, 1.0),
                StrokePoint::new(95.0, y, 1.0),
            ],
            fill: None,
            dynamics: None,
        }
    }

    fn drawing() -> Drawing {
        let mut d = Drawing::new(100, 60);
        d.layers.push(Layer::new("Layer 2"));
        d.layers.push(Layer::new("Layer 3"));
        d.layers[0].strokes.push(stroke(10.0));
        d.layers[1].strokes.push(stroke(30.0));
        d.groups.push(Group::new(GroupId(1), "G", None));
        d.layers[1].group = Some(GroupId(1));
        d.layers[2].group = Some(GroupId(1));
        d
    }

    #[test]
    fn thumbnails_fit_the_row_box_at_twice_its_size() {
        assert_eq!(layer_thumb_size(2560, 1600), (64, 40));
        assert_eq!(layer_thumb_size(2480, 3508), (34, 48));
        assert_eq!(layer_thumb_size(2048, 2048), (48, 48));
        assert_eq!(layer_thumb_size(0, 0), (48, 48));
    }

    #[test]
    fn the_paper_keeps_the_page_shape_inside_the_border() {
        let (w, h) = paper_size(2560, 1600);
        assert!(
            (w / h - 1.6).abs() < 1e-3 && w <= 30.0 && h <= 22.0,
            "{w}x{h}"
        );
        let (w, h) = paper_size(2480, 3508);
        assert!(
            h == 22.0 && w < h,
            "a portrait page stays portrait: {w}x{h}"
        );
    }

    #[test]
    fn moving_layers_moves_the_rows_and_strokes_do_not() {
        let mut d = drawing();
        let before = stack_signature(&d);
        let moved = |d: &Drawing| rows_moved(&before, &stack_signature(d));
        d.layers[0].strokes.push(stroke(40.0));
        d.layers[2].strokes.push(stroke(40.0));
        assert!(
            !moved(&d),
            "a stroke keeps the rows, even on a list that grew"
        );
        d.layers[0].strokes.pop();
        assert!(!moved(&d), "an undone stroke keeps the rows");
        let before = stack_signature(&d);
        let moved = |d: &Drawing| rows_moved(&before, &stack_signature(d));
        d.layers.swap(0, 1);
        assert!(moved(&d), "moved layers move the rows");
        d.layers.swap(0, 1);
        assert!(!moved(&d));
        d.layers[0].group = Some(GroupId(1));
        assert!(moved(&d), "grouping moves the rows");
        d.layers[0].group = None;
        d.layers.pop();
        assert!(moved(&d), "a deleted layer moves the rows");
    }

    #[test]
    fn a_stroke_changes_its_layer_and_group_fingerprints_only() {
        let mut d = drawing();
        let before = fingerprints(&d);
        d.layers[2].strokes.push(stroke(50.0));
        let after = fingerprints(&d);
        assert_eq!(
            before[&StackItem::Layer(0)],
            after[&StackItem::Layer(0)],
            "another layer keeps its picture"
        );
        assert_eq!(before[&StackItem::Layer(1)], after[&StackItem::Layer(1)]);
        assert_ne!(before[&StackItem::Layer(2)], after[&StackItem::Layer(2)]);
        assert_ne!(
            before[&StackItem::Group(GroupId(1))],
            after[&StackItem::Group(GroupId(1))]
        );
    }

    #[test]
    fn names_locks_and_own_effects_keep_the_picture() {
        let mut d = drawing();
        let before = fingerprints(&d);
        d.layers[1].name = "Renamed".to_owned();
        d.layers[1].locked = true;
        d.groups[0].visible = false;
        d.groups[0].opacity = 0.5;
        d.layers[0].visible = false;
        assert_eq!(before, fingerprints(&d));
    }

    #[test]
    fn a_group_picture_follows_its_layers_visibility_and_opacity() {
        let mut d = drawing();
        let before = fingerprints(&d)[&StackItem::Group(GroupId(1))];
        d.layers[1].opacity = 0.5;
        let half = fingerprints(&d)[&StackItem::Group(GroupId(1))];
        assert_ne!(before, half);
        d.layers[1].visible = false;
        let hidden = fingerprints(&d)[&StackItem::Group(GroupId(1))];
        assert_ne!(half, hidden);
        // The group's picture leaves a hidden layer out.
        let g = thumb_drawing(&d, StackItem::Group(GroupId(1)));
        assert_eq!(g.layers.len(), 1);
        d.layers[1].visible = true;
        let g = thumb_drawing(&d, StackItem::Group(GroupId(1)));
        assert_eq!(g.layers.len(), 2);
        assert_eq!(g.layers[0].opacity, 0.5);
        assert!(g.groups.is_empty() && g.layers.iter().all(|l| l.group.is_none()));
    }

    #[test]
    fn a_layer_picture_is_its_strokes_alone_at_full_strength() {
        let mut d = drawing();
        d.layers[0].visible = false;
        d.layers[0].opacity = 0.2;
        let l = thumb_drawing(&d, StackItem::Layer(0));
        assert_eq!(l.layers.len(), 1);
        assert!(l.layers[0].visible && l.layers[0].opacity == 1.0);
        let image = render_thumb(&l).unwrap();
        let size = image.size(0);
        assert_eq!(
            (u32::from(size.width), u32::from(size.height)),
            layer_thumb_size(100, 60)
        );
    }
}

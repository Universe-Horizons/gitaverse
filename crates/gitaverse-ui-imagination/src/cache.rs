//! The layer cache: the drawing rasterized into a fixed number of canvas-sized buffers,
//! whatever the number of layers.
//!
//! | Buffer | Holds |
//! |---|---|
//! | `below` | the paper and every visible layer under the active one, composited |
//! | `layer` | the active layer alone (its opacity and visibility, combined with its groups', are applied when compositing) |
//! | `above` | every visible layer over the active one, composited, transparent elsewhere |
//! | `display` | `layer` with the stroke being drawn (only while drawing) |
//! | `live` | the final part of the stroke being drawn at full opacity (only while drawing) |
//!
//! The newest part of the stroke being drawn (whose curve or taper the next input can still
//! change) is a small provisional tail ([`raster::LiveTail`]), merged into `display` over
//! `live` and replaced at every input; it is not a canvas buffer. It starts as a copy of `live`
//! where it lies, so it continues it: the pencil's passes, which depend on what the stroke drew
//! before, take the tail in place of `live` there ([`raster::merge_tail`]).
//!
//! So memory is at most five canvas buffers (plus one temporary while a composite with a
//! translucent or erased layer is rebuilt): 5 × 16 MiB for a 2560 × 1600 canvas, with 1 layer
//! or 100. A change re-rasterizes only the buffer it affects: a new stroke is drawn onto
//! `layer` directly, a hidden lower layer rebuilds `below`, switching the active layer rebuilds
//! all three.
//!
//! Layer groups add no buffer: a group's visibility and opacity multiply into its layers'
//! ([`Drawing::layer_effect`]), which are composited one by one in stacking order.
//!
//! While a stroke is drawn the cache also holds the strokes lifting the pen would commit at
//! that moment ([`LayerCache::set_live_strokes`]), and how many of their first points the
//! stabilizer will not move any more ([`LayerCache::live_fixed`]): the screen-resolution view
//! ([`crate::detail`]) draws them from the vectors, so the live stroke there is the committed
//! one. They are worked out only while the last frame drew from them
//! ([`LayerCache::wants_live_strokes`]), since finishing a copy of the stroke costs time
//! that grows with its length. [`LayerCache::layer_epoch`] changes whenever `layer` is rebuilt
//! (not when strokes are added to it), so the view knows when its own copy of the active layer
//! is out of date.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "pixel coordinates are clamped to the canvas (at most 8192) before every cast"
)]

use std::ops::Range;

use tiny_skia::{BlendMode, Color, Pixmap, PixmapPaint, Transform};

use crate::history::Touched;
use crate::minify;
use crate::model::{BrushKind, Drawing, Layer, Rgb8, Stroke};
use crate::raster::{self, LiveTail, PixelRect};

/// The layer cache of one drawing.
#[derive(Debug)]
pub struct LayerCache {
    width: u32,
    height: u32,
    active: usize,
    below: Option<Pixmap>,
    layer: Option<Pixmap>,
    above: Option<Pixmap>,
    display: Option<Pixmap>,
    live: Option<Pixmap>,
    live_style: Option<raster::LiveStyle>,
    live_dirty: Option<PixelRect>,
    live_tail: Option<LiveTail>,
    revision: u64,
    /// The revision of the last change that was not a live stroke's rectangle.
    full_revision: u64,
    /// The rectangles a live stroke changed since `full_revision`, with their revisions.
    damage: Vec<(u64, PixelRect)>,
    below_revision: u64,
    above_revision: u64,
    rebuilds: u64,
    /// Bumped whenever `layer` is rebuilt from the drawing.
    layer_epoch: u64,
    /// What lifting the pen would commit now (only while drawing).
    live_strokes: Vec<Stroke>,
    /// How many of the first points of each of `live_strokes` stay as they are however the
    /// stroke goes on.
    live_fixed: usize,
    /// Whether the last frame drew the stroke being drawn from `live_strokes` (set by the
    /// viewport, read by the editor).
    wants_live_strokes: std::sync::atomic::AtomicBool,
    /// Tells caches apart (a view's tiles belong to one cache).
    id: u64,
}

fn new_pixmap(w: u32, h: u32) -> Option<Pixmap> {
    let p = Pixmap::new(w, h);
    if p.is_none() {
        tracing::warn!(width = w, height = h, "ui.imagination.pixmapFailed");
    }
    p
}

fn has_eraser(layer: &Layer) -> bool {
    layer.strokes.iter().any(|s| s.brush == BrushKind::Eraser)
}

fn paint(opacity: f32) -> PixmapPaint {
    PixmapPaint {
        opacity: opacity.clamp(0.0, 1.0),
        blend_mode: BlendMode::SourceOver,
        quality: tiny_skia::FilterQuality::Nearest,
    }
}

impl LayerCache {
    /// An empty cache for a `width` × `height` canvas; nothing is allocated until
    /// [`LayerCache::ensure`].
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            active: 0,
            below: None,
            layer: None,
            above: None,
            display: None,
            live: None,
            live_style: None,
            live_dirty: None,
            live_tail: None,
            revision: 1,
            full_revision: 1,
            damage: Vec::new(),
            below_revision: 1,
            above_revision: 1,
            rebuilds: 0,
            layer_epoch: 1,
            live_strokes: Vec::new(),
            live_fixed: usize::MAX,
            wants_live_strokes: std::sync::atomic::AtomicBool::new(true),
            id: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
        }
    }

    /// This cache's identity (unique in the process).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The canvas size.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The active layer the buffers are split around.
    pub fn active(&self) -> usize {
        self.active
    }

    /// Splits the buffers around layer `index`.
    pub fn set_active(&mut self, index: usize) {
        if index != self.active {
            self.active = index;
            self.invalidate_all();
        }
    }

    /// Forgets every buffer's content.
    pub fn invalidate_all(&mut self) {
        self.below = None;
        self.layer = None;
        self.above = None;
        self.bump();
    }

    fn bump(&mut self) {
        self.revision += 1;
        self.full_revision = self.revision;
        self.damage.clear();
    }

    /// What changed since revision `since` (of [`LayerCache::revision`]): `Some(None)` nothing,
    /// `Some(Some(rect))` only that canvas rectangle of the active layer (a live stroke),
    /// `None` anything (draw everything again).
    pub fn damage_since(&self, since: u64) -> Option<Option<PixelRect>> {
        if since < self.full_revision || since > self.revision {
            return None;
        }
        Some(
            self.damage
                .iter()
                .filter(|(r, _)| *r > since)
                .map(|(_, rect)| *rect)
                .reduce(PixelRect::union),
        )
    }

    /// [`LayerCache::damage_since`] as the rectangles themselves (overlapping ones merged), so
    /// a frame composites only them rather than the box around them all.
    pub fn damage_rects_since(&self, since: u64) -> Option<Vec<PixelRect>> {
        if since < self.full_revision || since > self.revision {
            return None;
        }
        let mut out: Vec<PixelRect> = Vec::new();
        for (_, r) in self.damage.iter().filter(|(r, _)| *r > since) {
            let mut r = *r;
            // Merge with every rectangle it overlaps until none is left.
            while let Some(k) = out.iter().position(|o| o.intersect(r).is_some()) {
                r = r.union(out.swap_remove(k));
            }
            out.push(r);
        }
        Some(out)
    }

    /// Forgets what `touched` changed.
    pub fn invalidate(&mut self, touched: Touched) {
        match touched {
            Touched::Meta => {}
            Touched::Stack | Touched::Pages => self.invalidate_all(),
            Touched::Layer(i) => {
                match i.cmp(&self.active) {
                    std::cmp::Ordering::Less => self.below = None,
                    std::cmp::Ordering::Equal => self.layer = None,
                    std::cmp::Ordering::Greater => self.above = None,
                }
                self.bump();
            }
            Touched::Composite(i) => {
                match i.cmp(&self.active) {
                    std::cmp::Ordering::Less => self.below = None,
                    // The compositor applies the active layer's opacity and visibility.
                    std::cmp::Ordering::Equal => {}
                    std::cmp::Ordering::Greater => self.above = None,
                }
                self.bump();
            }
        }
    }

    /// Composites the layers of `d` in `range` over `out` (each with its effective opacity,
    /// hidden ones and those in hidden groups skipped: [`Drawing::layer_effect`]). A layer
    /// that is translucent or holds eraser strokes is drawn into `temp` first, so its eraser
    /// strokes do not cut through the layers under it.
    fn composite(out: &mut Pixmap, d: &Drawing, range: Range<usize>, temp: &mut Option<Pixmap>) {
        for i in range {
            let Some(layer) = d.layers.get(i) else { break };
            let effect = d.layer_effect(i);
            if !effect.visible || effect.opacity <= 0.0 || layer.strokes.is_empty() {
                continue;
            }
            if effect.opacity >= 1.0 && !has_eraser(layer) {
                raster::render_layer(out, layer);
                continue;
            }
            if temp.is_none() {
                *temp = new_pixmap(out.width(), out.height());
            }
            let Some(t) = temp.as_mut() else { continue };
            t.fill(Color::TRANSPARENT);
            raster::render_layer(t, layer);
            out.draw_pixmap(
                0,
                0,
                t.as_ref(),
                &paint(effect.opacity),
                Transform::identity(),
                None,
            );
        }
    }

    /// Rasterizes the buffers that are out of date.
    pub fn ensure(&mut self, d: &Drawing) {
        let active = self.active.min(d.layers.len().saturating_sub(1));
        self.active = active;
        let mut temp = None;
        let rebuilt = self.below.is_none() || self.layer.is_none() || self.above.is_none();
        if self.below.is_none() {
            if let Some(mut p) = new_pixmap(self.width, self.height) {
                let bg = d.background;
                p.fill(Color::from_rgba8(bg.r, bg.g, bg.b, 255));
                Self::composite(&mut p, d, 0..active.min(d.layers.len()), &mut temp);
                self.below = Some(p);
            }
            self.below_revision += 1;
            self.rebuilds += 1;
        }
        if self.layer.is_none() {
            if let Some(mut p) = new_pixmap(self.width, self.height) {
                if let Some(layer) = d.layers.get(active) {
                    raster::render_layer(&mut p, layer);
                }
                self.layer = Some(p);
            }
            self.layer_epoch += 1;
            self.rebuilds += 1;
        }
        if self.above.is_none() {
            if let Some(mut p) = new_pixmap(self.width, self.height) {
                let from = (active + 1).min(d.layers.len());
                Self::composite(&mut p, d, from..d.layers.len(), &mut temp);
                self.above = Some(p);
            }
            self.above_revision += 1;
            self.rebuilds += 1;
        }
        if rebuilt {
            self.bump();
        }
    }

    /// Draws committed strokes onto the active layer's buffer (no re-rasterization).
    pub fn add_strokes(&mut self, strokes: &[Stroke]) {
        if let Some(p) = self.layer.as_mut() {
            for s in strokes {
                raster::render_stroke(p, s);
            }
        }
        self.bump();
    }

    /// Starts a live stroke: allocates the scratch and display buffers (once) and fills the
    /// display with the active layer.
    pub fn begin_live(&mut self, style: raster::LiveStyle) {
        if self.live.is_none() {
            self.live = new_pixmap(self.width, self.height);
        }
        if let (Some(live), Some(dirty)) = (self.live.as_mut(), self.live_dirty.take()) {
            raster::clear_rect(live, dirty);
        }
        if let Some(layer) = &self.layer {
            match self.display.as_mut() {
                Some(d) => d.data_mut().copy_from_slice(layer.data()),
                None => self.display = Some(layer.clone()),
            }
        }
        self.live_style = Some(style);
        self.live_tail = None;
        self.live_strokes.clear();
        self.live_fixed = usize::MAX;
    }

    /// Replaces the strokes lifting the pen would commit now (with the mirror image), while a
    /// stroke is drawn. `fixed` is how many of the first points of each of them stay as they
    /// are however the stroke goes on (`usize::MAX` when the stabilizer moves no stored point:
    /// only the stroke's end can still change). The display changes through
    /// [`LayerCache::live_touched`] and [`LayerCache::set_live_tail`], whose rectangles bound
    /// the change.
    pub fn set_live_strokes(&mut self, strokes: Vec<Stroke>, fixed: usize) {
        if self.live_style.is_some() {
            self.live_strokes = strokes;
            self.live_fixed = fixed;
        }
    }

    /// How many of the first points of each of [`LayerCache::live_strokes`] stay as they are
    /// however the stroke goes on: the averaging stabilizer still moves the points after
    /// them. `usize::MAX` when no stored point moves.
    pub fn live_fixed(&self) -> usize {
        self.live_fixed
    }

    /// The strokes lifting the pen would commit now (empty when not drawing, and while no
    /// frame draws from them, see [`LayerCache::wants_live_strokes`]).
    pub fn live_strokes(&self) -> &[Stroke] {
        &self.live_strokes
    }

    /// Whether the last frame drew the stroke being drawn from [`LayerCache::live_strokes`]
    /// (the screen-resolution view): only then does the editor work them out. Yes until a
    /// frame says otherwise.
    pub fn wants_live_strokes(&self) -> bool {
        self.wants_live_strokes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Records whether a frame draws the stroke being drawn from [`LayerCache::live_strokes`]
    /// (the viewport, after each frame).
    pub fn set_wants_live_strokes(&self, on: bool) {
        self.wants_live_strokes
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// The live scratch buffer, while a stroke is drawn.
    pub fn live_mut(&mut self) -> Option<&mut Pixmap> {
        if self.live_style.is_some() {
            self.live.as_mut()
        } else {
            None
        }
    }

    /// The live scratch buffer (read only), while a stroke is drawn.
    pub fn live_scratch(&self) -> Option<&Pixmap> {
        if self.live_style.is_some() {
            self.live.as_ref()
        } else {
            None
        }
    }

    /// Updates the display in `rect` after the live stroke drew there.
    pub fn live_touched(&mut self, rect: PixelRect) {
        let Some(rect) = rect.clamp(self.width, self.height) else {
            return;
        };
        self.live_dirty = Some(self.live_dirty.map_or(rect, |d| d.union(rect)));
        // Only where the display changes (the screen-resolution view works out its own, see
        // `Detail::live_damage`).
        let changed = match self.live.as_ref() {
            Some(live) => raster::live_change(live, self.live_tail.as_ref(), rect),
            None => vec![rect],
        };
        for r in changed {
            self.refresh_display(r);
        }
    }

    /// Replaces the provisional tail of the live stroke (`None` removes it) and updates the
    /// display where the old and the new tail lie.
    pub fn set_live_tail(&mut self, tail: Option<LiveTail>) {
        if self.live_style.is_none() {
            return;
        }
        // Only where the merged state changes (see `raster::tail_change`).
        let changed = match self.live.as_ref() {
            Some(live) => raster::tail_change(live, self.live_tail.as_ref(), tail.as_ref()),
            None => [self.live_tail.as_ref(), tail.as_ref()]
                .into_iter()
                .flatten()
                .map(|t| t.rect)
                .collect(),
        };
        self.live_tail = tail;
        for r in changed {
            self.refresh_display(r);
        }
    }

    /// Recomposites `rect` of the display: the active layer, then the live stroke (with its
    /// tail) at the stroke opacity.
    fn refresh_display(&mut self, rect: PixelRect) {
        let Some(style) = self.live_style else {
            return;
        };
        let Some(rect) = rect.clamp(self.width, self.height) else {
            return;
        };
        if let (Some(display), Some(layer), Some(live)) = (
            self.display.as_mut(),
            self.layer.as_ref(),
            self.live.as_ref(),
        ) {
            raster::copy_rect(display, layer, rect);
            raster::composite_live(display, live, self.live_tail.as_ref(), rect, style);
        }
        self.revision += 1;
        self.damage.push((self.revision, rect));
    }

    /// Ends the live stroke (after its strokes were committed with [`LayerCache::add_strokes`]
    /// or cancelled): clears the scratch where it was drawn on.
    pub fn end_live(&mut self) {
        if let (Some(live), Some(dirty)) = (self.live.as_mut(), self.live_dirty.take()) {
            raster::clear_rect(live, dirty);
        }
        self.live_style = None;
        self.live_tail = None;
        self.live_strokes.clear();
        self.live_fixed = usize::MAX;
        self.bump();
    }

    /// Whether a live stroke is in progress.
    pub fn is_live(&self) -> bool {
        self.live_style.is_some()
    }

    /// Drops the live buffers (when leaving the editor or under memory pressure).
    pub fn trim(&mut self) {
        if !self.is_live() {
            self.live = None;
            self.display = None;
            self.live_dirty = None;
        }
    }

    /// The composite under the active layer.
    pub fn below(&self) -> Option<&Pixmap> {
        self.below.as_ref()
    }

    /// The active layer, with the live stroke while one is drawn.
    pub fn active_pixels(&self) -> Option<&Pixmap> {
        if self.is_live() {
            self.display.as_ref().or(self.layer.as_ref())
        } else {
            self.layer.as_ref()
        }
    }

    /// The composite over the active layer.
    pub fn above(&self) -> Option<&Pixmap> {
        self.above.as_ref()
    }

    /// Changes whenever any buffer's pixels change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes when `below` or `above` is rebuilt.
    pub fn outer_revision(&self) -> (u64, u64) {
        (self.below_revision, self.above_revision)
    }

    /// Changes when the active layer's buffer is rebuilt from the drawing (not when strokes
    /// are added to it with [`LayerCache::add_strokes`]).
    pub fn layer_epoch(&self) -> u64 {
        self.layer_epoch
    }

    /// How many buffers were rebuilt since the cache was made.
    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    /// The bytes of pixel buffers currently allocated.
    pub fn memory_bytes(&self) -> usize {
        [
            &self.below,
            &self.layer,
            &self.above,
            &self.display,
            &self.live,
        ]
        .iter()
        .filter_map(|p| p.as_ref())
        .map(|p| p.data().len())
        .sum()
    }

    /// The colour seen at canvas pixel `(x, y)`: the composite of the three buffers with the
    /// active layer's opacity and visibility (the eyedropper).
    pub fn sample(&self, x: u32, y: u32, d: &Drawing) -> Option<Rgb8> {
        let mut acc = raster::pixel_rgba(self.below.as_ref()?, x, y)?.map(f32::from);
        let mut over = |px: [u8; 4], opacity: f32| {
            let a = f32::from(px[3]) / 255.0 * opacity;
            for c in 0..3 {
                acc[c] = f32::from(px[c]) * a + acc[c] * (1.0 - a);
            }
        };
        let effect = d.layer_effect(self.active);
        if effect.visible {
            over(
                raster::pixel_rgba(self.active_pixels()?, x, y)?,
                effect.opacity,
            );
        }
        over(raster::pixel_rgba(self.above.as_ref()?, x, y)?, 1.0);
        let to8 = |f: f32| f.round().clamp(0.0, 255.0) as u8;
        Some(Rgb8::new(to8(acc[0]), to8(acc[1]), to8(acc[2])))
    }

    /// The whole drawing as seen, at canvas size (the paint bucket sampling every layer). Uses
    /// the cached buffers (call [`LayerCache::ensure`] first).
    pub fn flatten_full(&self, d: &Drawing) -> Option<Pixmap> {
        self.flatten_scaled(d, self.width, self.height)
    }

    /// Renders the whole drawing into a pixmap of `width` × `height` (scaled to fit), for the
    /// thumbnails (`preview.png`, the page overview's card of the current page). Uses the
    /// cached buffers (call [`LayerCache::ensure`] first).
    ///
    /// Shrinking, each pixel is the area average of the composite over the canvas area it
    /// covers ([`crate::minify`]): the three buffers are composited a band of rows at a time,
    /// as [`LayerCache::flatten_full`] composites them, and averaged, so no canvas-sized
    /// buffer is made and every line keeps its ink. At the canvas size or larger the buffers
    /// are drawn with bilinear filtering.
    pub fn flatten_scaled(&self, d: &Drawing, width: u32, height: u32) -> Option<Pixmap> {
        if width < self.width || height < self.height {
            let mut out = Pixmap::new(width, height)?;
            let effect = d.layer_effect(self.active);
            let layer = self.layer.as_ref()?;
            let mut rows = FlatRows {
                below: self.below.as_ref()?,
                layer: effect.visible.then_some((layer, effect.opacity)),
                above: self.above.as_ref()?,
                band: Vec::new(),
            };
            minify::average_over(
                &mut out,
                (0, 0),
                tiny_skia::IntRect::from_xywh(0, 0, width, height)?,
                &mut rows,
                minify::Axis::fit(self.width, width),
                minify::Axis::fit(self.height, height),
                1.0,
            );
            return Some(out);
        }
        let mut out = Pixmap::new(width, height)?;
        let sx = width as f32 / self.width as f32;
        let sy = height as f32 / self.height as f32;
        let t = Transform::from_scale(sx, sy);
        let scaled = |opacity: f32| PixmapPaint {
            opacity: opacity.clamp(0.0, 1.0),
            blend_mode: BlendMode::SourceOver,
            quality: tiny_skia::FilterQuality::Bilinear,
        };
        out.draw_pixmap(0, 0, self.below.as_ref()?.as_ref(), &scaled(1.0), t, None);
        let effect = d.layer_effect(self.active);
        if effect.visible {
            out.draw_pixmap(
                0,
                0,
                self.layer.as_ref()?.as_ref(),
                &scaled(effect.opacity),
                t,
                None,
            );
        }
        out.draw_pixmap(0, 0, self.above.as_ref()?.as_ref(), &scaled(1.0), t, None);
        Some(out)
    }
}

/// The composite of the cache's three buffers read a band of rows at a time: the paper and the
/// layers below, the active layer at its opacity, then the layers above, each over the one
/// before in premultiplied source-over ([`minify::over`]).
struct FlatRows<'a> {
    below: &'a Pixmap,
    layer: Option<(&'a Pixmap, f32)>,
    above: &'a Pixmap,
    band: Vec<u8>,
}

impl minify::Rows for FlatRows<'_> {
    fn size(&self) -> (u32, u32) {
        (self.below.width(), self.below.height())
    }

    fn rows(&mut self, y: u32, n: u32) -> &[u8] {
        let stride = self.below.width() as usize * 4;
        let range = y as usize * stride..(y as usize + n as usize) * stride;
        let Some(rows) = self.below.data().get(range.clone()) else {
            return &[];
        };
        self.band.clear();
        self.band.extend_from_slice(rows);
        if let Some((layer, opacity)) = self.layer
            && let Some(src) = layer.data().get(range.clone())
        {
            minify::over(&mut self.band, src, opacity);
        }
        if let Some(src) = self.above.data().get(range) {
            minify::over(&mut self.band, src, 1.0);
        }
        &self.band
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use super::*;
    use crate::model::StrokePoint;

    const STYLE: raster::LiveStyle = raster::LiveStyle {
        opacity: 1.0,
        eraser: false,
        color: Rgb8::new(255, 0, 0),
        mode: crate::law::Mode::Solid,
    };

    /// Draws every segment of `s` into the live state, as the editor does while drawing it.
    fn draw_whole(live: &mut Pixmap, s: &Stroke) -> PixelRect {
        let arc = crate::outline::arc_prefix(&s.points);
        let ctx = crate::outline::StrokeCtx {
            points: &s.points,
            arc: &arc,
            total: *arc.last().unwrap(),
            scale: 1.0,
            closes: false,
        };
        let mut w = crate::outline::SpineWalker::new();
        let law = raster::BrushParams::of(s);
        (0..s.points.len() - 1)
            .filter_map(|i| raster::draw_segment(live, &mut w, law, &ctx, i))
            .reduce(PixelRect::union)
            .unwrap()
    }

    fn stroke(brush: BrushKind, color: Rgb8, y: f32) -> Stroke {
        Stroke {
            brush,
            color,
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

    fn drawing(layers: usize) -> Drawing {
        let mut d = Drawing::new(100, 60);
        for i in 1..layers {
            d.layers.push(Layer::new(format!("Layer {}", i + 1)));
        }
        for (i, l) in d.layers.iter_mut().enumerate() {
            l.strokes.push(stroke(
                BrushKind::Ink,
                Rgb8::new((i % 25) as u8 * 10, 0, 0),
                30.0,
            ));
        }
        d
    }

    #[test]
    fn memory_does_not_grow_with_the_layer_count() {
        let mut few = LayerCache::new(100, 60);
        few.ensure(&drawing(2));
        let mut many = LayerCache::new(100, 60);
        many.set_active(20);
        many.ensure(&drawing(40));
        assert_eq!(few.memory_bytes(), many.memory_bytes());
        assert_eq!(many.memory_bytes(), 3 * 100 * 60 * 4);
        many.begin_live(STYLE);
        many.end_live();
        assert_eq!(many.memory_bytes(), 5 * 100 * 60 * 4);
        many.trim();
        assert_eq!(many.memory_bytes(), 3 * 100 * 60 * 4);
    }

    #[test]
    fn only_the_affected_buffer_is_rebuilt() {
        let d = drawing(5);
        let mut c = LayerCache::new(100, 60);
        c.set_active(2);
        c.ensure(&d);
        assert_eq!(c.rebuilds(), 3);
        c.invalidate(Touched::Layer(4));
        c.ensure(&d);
        assert_eq!(c.rebuilds(), 4);
        // The active layer's opacity is applied when compositing: nothing to rebuild.
        c.invalidate(Touched::Composite(2));
        c.ensure(&d);
        assert_eq!(c.rebuilds(), 4);
        c.invalidate(Touched::Composite(0));
        c.ensure(&d);
        assert_eq!(c.rebuilds(), 5);
        c.set_active(1);
        c.ensure(&d);
        assert_eq!(c.rebuilds(), 8);
    }

    #[test]
    fn the_split_composite_matches_the_layer_stack() {
        let mut d = drawing(3);
        d.layers[1].opacity = 0.5;
        d.layers[2]
            .strokes
            .push(stroke(BrushKind::Eraser, Rgb8::BLACK, 30.0));
        // Sample from caches split at every layer: the colour seen must not depend on it.
        let mut seen = Vec::new();
        for active in 0..3 {
            let mut c = LayerCache::new(100, 60);
            c.set_active(active);
            c.ensure(&d);
            seen.push(c.sample(50, 30, &d).unwrap());
        }
        assert!(
            seen.windows(2).all(|w| {
                let (a, b) = (w[0], w[1]);
                a.r.abs_diff(b.r) <= 1 && a.g.abs_diff(b.g) <= 1 && a.b.abs_diff(b.b) <= 1
            }),
            "{seen:?}"
        );
        // Layer 3's eraser only clears layer 3: layer 2 at 50 % over layer 1 shows through.
        assert!(seen[0].r < 200 && seen[0] != Rgb8::WHITE);
    }

    #[test]
    fn a_translucent_group_composites_like_the_export() {
        use crate::model::{Group, GroupId};
        let mut d = drawing(4);
        d.groups.push(Group::new(GroupId(1), "G", None));
        d.groups[0].opacity = 0.4;
        d.layers[1].group = Some(GroupId(1));
        d.layers[2].group = Some(GroupId(1));
        d.layers[2].opacity = 0.5;
        let flat = crate::export::render_flat(&d, 1.0, true).unwrap();
        let want = raster::pixel_rgba(&flat, 50, 30).unwrap();
        for active in 0..4 {
            let mut c = LayerCache::new(100, 60);
            c.set_active(active);
            c.ensure(&d);
            let seen = c.sample(50, 30, &d).unwrap();
            for (a, b) in [seen.r, seen.g, seen.b].into_iter().zip(want) {
                assert!(a.abs_diff(b) <= 1, "active {active}: {seen:?} vs {want:?}");
            }
        }
        // Hiding the group hides both of its layers in every split.
        d.groups[0].visible = false;
        let flat = crate::export::render_flat(&d, 1.0, true).unwrap();
        let want = raster::pixel_rgba(&flat, 50, 30).unwrap();
        let mut c = LayerCache::new(100, 60);
        c.set_active(1);
        c.ensure(&d);
        let seen = c.sample(50, 30, &d).unwrap();
        assert!(seen.r.abs_diff(want[0]) <= 1, "{seen:?} vs {want:?}");
    }

    #[test]
    fn names_and_locks_rebuild_nothing_and_pages_rebuild_everything() {
        let d = drawing(3);
        let mut c = LayerCache::new(100, 60);
        c.set_active(1);
        c.ensure(&d);
        let rebuilds = c.rebuilds();
        let revision = c.revision();
        c.invalidate(Touched::Meta);
        c.ensure(&d);
        assert_eq!(c.rebuilds(), rebuilds);
        assert_eq!(c.revision(), revision);
        c.invalidate(Touched::Pages);
        c.ensure(&d);
        assert_eq!(c.rebuilds(), rebuilds + 3);
    }

    #[test]
    fn the_layer_epoch_moves_on_a_rebuild_not_on_added_strokes() {
        let d = drawing(2);
        let mut c = LayerCache::new(100, 60);
        c.ensure(&d);
        let epoch = c.layer_epoch();
        c.add_strokes(&[stroke(BrushKind::Ink, Rgb8::BLACK, 20.0)]);
        c.ensure(&d);
        assert_eq!(c.layer_epoch(), epoch, "adding strokes keeps the epoch");
        c.invalidate(Touched::Layer(1));
        c.ensure(&d);
        assert_eq!(c.layer_epoch(), epoch, "another layer keeps it");
        c.invalidate(Touched::Layer(0));
        c.ensure(&d);
        assert_eq!(c.layer_epoch(), epoch + 1, "a rebuild moves it on");
        c.set_active(1);
        c.ensure(&d);
        assert_eq!(c.layer_epoch(), epoch + 2);
        assert_ne!(LayerCache::new(1, 1).id(), c.id());
    }

    #[test]
    fn the_live_strokes_last_while_drawing() {
        let d = drawing(1);
        let mut c = LayerCache::new(100, 60);
        c.ensure(&d);
        let s = stroke(BrushKind::Ink, Rgb8::BLACK, 20.0);
        c.set_live_strokes(vec![s.clone()], 3);
        assert!(c.live_strokes().is_empty(), "none without a live stroke");
        assert_eq!(c.live_fixed(), usize::MAX);
        c.begin_live(STYLE);
        c.set_live_strokes(vec![s.clone()], 3);
        assert_eq!(c.live_strokes(), std::slice::from_ref(&s));
        assert_eq!(c.live_fixed(), 3);
        c.end_live();
        assert!(c.live_strokes().is_empty());
        assert_eq!(c.live_fixed(), usize::MAX);
        c.begin_live(STYLE);
        c.set_live_strokes(vec![s], 3);
        c.begin_live(STYLE);
        assert!(c.live_strokes().is_empty(), "a new stroke starts with none");
        assert_eq!(c.live_fixed(), usize::MAX);
    }

    #[test]
    fn live_strokes_show_in_the_display_until_committed() {
        let d = drawing(1);
        let mut c = LayerCache::new(100, 60);
        c.ensure(&d);
        let red = Rgb8::new(255, 0, 0);
        c.begin_live(STYLE);
        let s = stroke(BrushKind::Ink, red, 50.0);
        let rect = draw_whole(c.live_mut().unwrap(), &s);
        c.live_touched(rect);
        assert_eq!(c.sample(50, 50, &d), Some(red));
        c.add_strokes(std::slice::from_ref(&s));
        c.end_live();
        assert_eq!(c.sample(50, 50, &d), Some(red));
        // A cancelled live stroke leaves nothing.
        c.begin_live(STYLE);
        let s2 = stroke(BrushKind::Ink, red, 10.0);
        let rect = draw_whole(c.live_mut().unwrap(), &s2);
        c.live_touched(rect);
        c.end_live();
        assert_eq!(c.sample(50, 10, &d), Some(Rgb8::WHITE));
    }
}

//! Screen-resolution rendering of a zoomed-in view: the canvas drawn from the vectors in tiles.
//!
//! Past one device pixel per canvas pixel (above 50 % on a Retina screen, above 100 %
//! elsewhere), magnifying the
//! layer cache would show its canvas pixels. Instead the view keeps three sets of tiles drawn
//! straight from the strokes at a scale `s` a little above the device zoom: *below* (the paper
//! and the layers under the active one), *active* (the active layer alone; the compositor
//! applies its opacity) and *above*. `s` is the smallest √2^k (k = 1 to 12, so √2 to 64) at or
//! above the device zoom, so a zoom gesture re-renders only when it crosses a step.
//!
//! - A tile is [`TILE`] × [`TILE`] pixels at `s` on a grid fixed to the canvas, rendered with an
//!   [`APRON`] of 2 pixels on each side, so bilinear sampling at its edges reads real
//!   neighbours. Layers are composited as the layer cache does them ([`Drawing::layer_effect`],
//!   a temporary tile for a translucent layer or one holding eraser strokes); a stroke's spine
//!   is flattened once at the tiles' scale ([`crate::outline::spans`]; the pencil's grain
//!   sampled at canvas coordinates), and each tile draws only the runs of spans that reach it
//!   ([`raster::render_span_runs`]); fills go through [`raster::render_fill_view`].
//!   Pixels
//!   outside the canvas stay transparent. A tile nothing touches stores no pixels (transparent,
//!   or the paper for *below*).
//! - Each tile is drawn into the frame as a rectangle of its own, without anti-aliasing,
//!   filled with its pixels through a bilinear pattern: every device pixel belongs to exactly
//!   one tile, so no seam shows at any rotation.
//! - The tiles follow the layer cache's signals: *below* and *above* are dropped when
//!   [`LayerCache::outer_revision`] changes, *active* when [`LayerCache::layer_epoch`] changes
//!   or the active layer is another; strokes added to the active layer with the same epoch are
//!   drawn into the active tiles they touch, as [`LayerCache::add_strokes`] does. A change of
//!   step, canvas size or cache drops everything, and after each frame tiles more than one tile
//!   away from the view are dropped.
//! - While a stroke is drawn, the active tiles it touches are shown as copies with the strokes
//!   lifting the pen would commit ([`LayerCache::live_strokes`]) composited in, with the same
//!   spans and blend as the commit, so lifting the pen changes no pixel. Its spine is walked
//!   again each frame only from the first segment that may have changed (a point it reads
//!   changed, or the taper or the airbrush's dwell can still change it), and the spans that
//!   stayed the same and read only points the stabilizer will not move any more
//!   ([`LayerCache::live_fixed`]) are kept, per tile, in a scratch; when the pen lifts, those
//!   scratches become the stroke's state in the active tiles, so the commit stamps only the
//!   last spans.
//! - The tiles of a frame are capped at [`BUDGET`] bytes: when the visible tiles of all three
//!   sets would exceed it, a lower step is used, and below √2 the view falls back to the layer
//!   cache. The scratches of the stroke being drawn count towards it: a tile that has no room
//!   left for one draws the stroke's spans again each frame instead.
//!   `GITAVERSE_IMAGINATION_DETAIL=0` turns it off.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "tile coordinates are small integers (a canvas is at most 8192 pixels a side, times \
              at most 64)"
)]

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::OnceLock;

use tiny_skia::{
    BlendMode, Color, FilterQuality, Paint, Pattern, Pixmap, PixmapPaint, Rect, SpreadMode,
    Transform,
};

use crate::cache::LayerCache;
use crate::coverage::{self, StampCtx};
use crate::law::{BrushParams, Mode};
use crate::model::{BrushKind, Drawing, Layer, Rgb8, Stroke};
use crate::outline::{self, Span, SpineWalker, StrokeCtx};
use crate::raster::{self, Grid, PixelRect};
use crate::smoothing::REACH;

/// A tile's side, in pixels at its scale.
pub const TILE: u32 = 256;
/// The extra pixels rendered around each tile for the filtering.
pub const APRON: u32 = 2;
/// The most bytes the tiles of a frame may take (all three sets).
pub const BUDGET: usize = 160 * 1024 * 1024;
/// The highest step: √2^12 = 64 pixels per canvas pixel.
const MAX_STEP: i32 = 12;

/// Whether the environment leaves the detail view on: anything but
/// `GITAVERSE_IMAGINATION_DETAIL=0`.
pub fn env_allows(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// [`env_allows`] for this process, read once.
fn enabled_by_env() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let v = std::env::var("GITAVERSE_IMAGINATION_DETAIL").ok();
        let on = env_allows(v.as_deref());
        if !on {
            tracing::info!("ui.imagination.detailOff");
        }
        on
    })
}

/// How the detail view is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailConfig {
    /// Whether it is used at all.
    pub enabled: bool,
    /// The tile side, in pixels.
    pub tile: u32,
    /// The most bytes of tiles a frame may need.
    pub budget: usize,
}

impl Default for DetailConfig {
    fn default() -> Self {
        Self {
            enabled: enabled_by_env(),
            tile: TILE,
            budget: BUDGET,
        }
    }
}

/// The step of a plan whose tiles are at the device zoom itself (see [`Detail::plan`]) rather
/// than at a power of √2.
pub const EXACT_STEP: i32 = 0;

/// The scale of step `k`: √2^k.
pub fn scale_of(step: i32) -> f32 {
    let whole = (1u32 << (step / 2)) as f32;
    if step % 2 == 1 {
        whole * std::f32::consts::SQRT_2
    } else {
        whole
    }
}

/// The step for device zoom `z`: the smallest k from 1 to 12 with √2^k at or above it (12 past
/// 64); `None` at or below one device pixel per canvas pixel.
pub fn step_for(z: f32) -> Option<i32> {
    if z <= 1.0 || !z.is_finite() {
        return None;
    }
    Some(
        (1..=MAX_STEP)
            .find(|k| scale_of(*k) >= z)
            .unwrap_or(MAX_STEP),
    )
}

/// The pixels of one tile.
#[derive(Debug)]
enum Tile {
    /// Nothing drawn: transparent.
    Empty,
    /// The paper alone, inside the canvas (below only).
    Paper,
    /// Its pixels, with the apron: pixel `(0, 0)` is render pixel `origin`.
    Pixels(Pixmap),
}

impl Tile {
    fn bytes(&self) -> usize {
        match self {
            Self::Pixels(p) => p.data().len(),
            Self::Empty | Self::Paper => 0,
        }
    }
}

/// A tile's position on the grid.
type TileId = (i32, i32);

/// A range of tiles, `(x0, y0, x1, y1)` inclusive.
type TileRange = (i32, i32, i32, i32);

/// The three sets.
const BELOW: usize = 0;
const ACTIVE: usize = 1;
const ABOVE: usize = 2;

/// What one frame needs: its step and its visible tiles.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The step (`s` = √2^step).
    pub step: i32,
    /// Pixels per canvas pixel.
    pub scale: f32,
    /// The visible tiles.
    tiles: Vec<TileId>,
    /// The visible tiles' range.
    range: TileRange,
}

impl Plan {
    /// How many tiles are visible.
    pub fn visible(&self) -> usize {
        self.tiles.len()
    }
}

/// What the tiles were drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    cache: u64,
    step: i32,
    /// The scale's bits (an exact plan's scale is not its step's).
    scale: u32,
    size: (u32, u32),
    tile: u32,
}

/// The detail view's tiles.
#[derive(Debug, Default)]
pub struct Detail {
    config: DetailConfig,
    key: Option<Key>,
    outer: (u64, u64),
    epoch: u64,
    active: usize,
    active_strokes: usize,
    sets: [BTreeMap<TileId, Tile>; 3],
    /// The strokes being drawn, at the tiles' scale.
    live: Vec<LiveMarks>,
    /// Tiles rendered since the detail view was made (for tests).
    rendered: u64,
    /// This frame's copies of the active tiles with the strokes being drawn composited, kept
    /// while the frame composites its damaged rectangles (several may cross one tile), dropped
    /// by [`Detail::end_frame`].
    frame_tiles: std::cell::RefCell<BTreeMap<TileId, Pixmap>>,
    /// The active tiles the strokes being drawn reached at the last [`Detail::update_live`],
    /// and those of them whose pixels may have changed since the one before (see
    /// [`Detail::live_damage`]).
    live_reached: std::collections::BTreeSet<TileId>,
    live_damage: Vec<PixelRect>,
}

/// A stroke being drawn at the tiles' scale: its spans, their bounds, and per active tile a
/// scratch holding the state of the first spans (those that did not change from one frame to
/// the next), so a frame stamps only the newer ones.
#[derive(Debug)]
struct LiveMarks {
    stroke: Stroke,
    /// The stroke's length when last walked.
    total: f32,
    spans: Vec<Span>,
    /// After each segment walked: the walker, how many spans there were and their bounds, so
    /// the next frame walks again only from where the stroke changed.
    walked: Vec<(SpineWalker, usize, Option<PixelRect>)>,
    bounds: Option<PixelRect>,
    /// Per tile: the scratch of the spans it holds.
    baked: BTreeMap<TileId, Baked>,
    /// Where the spans that changed at the last walk (the old ones dropped and the new ones
    /// added) reach: the only pixels the walk may have changed.
    changed: Option<PixelRect>,
}

/// One tile's scratch of a stroke being drawn.
#[derive(Debug)]
struct Baked {
    /// The tile-sized state.
    state: Pixmap,
    /// How many spans it holds.
    n: usize,
    /// Once no span after them can change the tile: the state resolved over the tile as it
    /// is, ready to composite, so a frame does not resolve it again.
    shown: Option<Shown>,
    /// Whether every pixel of `state` is at full coverage (Solid and Shaded): no span can
    /// change it (the inside of a wide brush).
    full: bool,
}

/// A resolved scratch (see [`Baked::shown`]): dropped when a span stamped into the scratch
/// reaches the tile.
#[derive(Debug)]
struct Shown {
    /// [`Detail::rendered`] when it was resolved (a tile rendered since may hold other pixels).
    rendered: u64,
    /// Where it lies in the tile.
    rect: PixelRect,
    /// Its pixels, premultiplied, at full opacity; or, with `copy` (the airbrush, which blends
    /// with its own rounding), the tile's pixels with the stroke composited.
    pixels: Pixmap,
    /// Whether `pixels` replace the tile's (rather than go over them).
    copy: bool,
}

impl Baked {
    fn bytes(&self) -> usize {
        self.state.data().len() + self.shown.as_ref().map_or(0, |s| s.pixels.data().len())
    }
}

impl LiveMarks {
    /// Nothing walked yet, for a stroke like `stroke`.
    fn new(stroke: &Stroke) -> Self {
        Self {
            stroke: Stroke {
                points: Vec::new(),
                ..stroke.clone()
            },
            total: 0.0,
            spans: Vec::new(),
            walked: Vec::new(),
            bounds: None,
            baked: BTreeMap::new(),
            changed: None,
        }
    }

    /// Brings the spans up to `stroke` (the same brush, colour, size and dynamics) at scale
    /// `s`: the segments before the first one that may have changed are kept, the rest walked
    /// again. The spans are those of [`outline::spans`]. Returns how many spans are settled:
    /// they did not change, the law says their pixels do not depend on the stroke's length
    /// yet to come, and they read only the first `fixed` points, which the stabilizer will not
    /// move any more (a span that happened to stay the same for a frame while its points were
    /// still settling would be taken back at the next).
    fn rewalk(&mut self, stroke: &Stroke, s: f32, fixed: usize) -> usize {
        let same = self
            .stroke
            .points
            .iter()
            .zip(&stroke.points)
            .take_while(|(a, b)| a == b)
            .count();
        let law = BrushParams::of(stroke);
        let mode = law.mode();
        let arc = outline::arc_prefix(&stroke.points);
        let total = arc.last().copied().unwrap_or(0.0);
        let n = stroke.points.len();
        // The first segment whose pixels depend on the stroke's length (the tapers, the
        // airbrush's dwell), between the last frame's length and this one's.
        let (start, end) = law.unsettled(total.min(self.total));
        let dwelling = start > 0.0;
        let open = if n < 2 || start > 0.0 {
            0
        } else {
            (0..n - 1)
                .rev()
                .take_while(|i| total.min(self.total) - arc[i + 1] < end)
                .last()
                .unwrap_or(n - 1)
        };
        // Segment i reads points i - 2 to i + 3.
        let from = same
            .saturating_sub(REACH.1)
            .min(open)
            .min(self.walked.len());
        let (mut walker, kept, mut bounds) = match from.checked_sub(1) {
            Some(i) => self.walked[i],
            None => (SpineWalker::new(), 0, None),
        };
        self.walked.truncate(from);
        let old = self.spans.split_off(kept);
        let ctx = StrokeCtx {
            points: &stroke.points,
            arc: &arc,
            total,
            scale: s,
            closes: outline::closes(&stroke.points, stroke.size),
        };
        let segments = if n == 0 {
            0
        } else {
            n.saturating_sub(1).max(1)
        };
        let grow = |bounds: &mut Option<PixelRect>, spans: &[Span]| {
            if let Some(r) = raster::spans_bounds(spans, mode) {
                *bounds = Some(bounds.map_or(r, |b| b.union(r)));
            }
        };
        for i in from..segments {
            let start = self.spans.len();
            walker.segment(law, &ctx, i, &mut |sp| self.spans.push(sp));
            grow(&mut bounds, &self.spans[start..]);
            self.walked.push((walker, self.spans.len(), bounds));
        }
        let start = self.spans.len();
        walker.close(law, &ctx, &mut |sp| self.spans.push(sp));
        grow(&mut bounds, &self.spans[start..]);
        self.bounds = bounds;
        self.stroke.clone_from(stroke);
        self.total = total;
        let unchanged = kept
            + old
                .iter()
                .zip(&self.spans[kept..])
                .take_while(|(a, b)| a == b)
                .count();
        // The spray dwelt at the start depends on the stroke's length while it is short,
        // though the first span stays the same.
        let dwell = (mode == Mode::Deposit && dwelling)
            .then(|| self.spans.first())
            .flatten();
        self.changed = old[unchanged - kept..]
            .iter()
            .chain(&self.spans[unchanged..])
            .chain(dwell)
            .map(|sp| sp.rect(mode))
            .reduce(PixelRect::union);
        // The spans of the segments before `segment`.
        let before = |segment: usize| {
            segment
                .checked_sub(1)
                .and_then(|i| self.walked.get(i))
                .map_or(0, |w| w.1)
        };
        // Segment i reads points i - 2 to i + 3: the last one that reads only fixed points is
        // `fixed - REACH.1 - 1`.
        let steady = fixed.saturating_sub(REACH.1).min(self.walked.len());
        unchanged.min(before(open)).min(before(steady))
    }
}

/// A stroke's spans at the tiles' scale and the pixels each one may reach.
struct Marks {
    spans: Vec<Span>,
    reach: Vec<PixelRect>,
}

impl Marks {
    fn new(spans: Vec<Span>, stroke: &Stroke) -> Self {
        let mode = BrushParams::of(stroke).mode();
        let reach = spans.iter().map(|s| s.rect(mode)).collect();
        Self { spans, reach }
    }
}

/// The tiles being drawn, by position: a dense grid over their range.
struct TileIndex {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    slots: Vec<Option<usize>>,
}

impl TileIndex {
    fn new(ids: impl Iterator<Item = TileId> + Clone) -> Self {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (x, y) in ids.clone() {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        let (w, h) = if x0 > x1 {
            (0, 0)
        } else {
            (x1 - x0 + 1, y1 - y0 + 1)
        };
        let mut slots = vec![None; (w * h).max(0) as usize];
        for (k, (x, y)) in ids.enumerate() {
            slots[((y - y0) * w + (x - x0)) as usize] = Some(k);
        }
        Self {
            x0,
            y0,
            w,
            h,
            slots,
        }
    }

    fn get(&self, (x, y): TileId) -> Option<usize> {
        let (cx, cy) = (x - self.x0, y - self.y0);
        if cx < 0 || cy < 0 || cx >= self.w || cy >= self.h {
            return None;
        }
        self.slots[(cy * self.w + cx) as usize]
    }
}

/// The pixels a stroke may touch at scale `s` (render pixels): its points' box grown by the
/// widest dab (tilt broadens up to 1.3 times) and the edge.
fn stroke_bounds(stroke: &Stroke, s: f32) -> Option<PixelRect> {
    if let Some(f) = &stroke.fill {
        let r = PixelRect {
            x0: ((f.x as f32 - 1.0) * s).floor() as i32,
            y0: ((f.y as f32 - 1.0) * s).floor() as i32,
            x1: (((f.x + f.width) as f32 + 1.0) * s).ceil() as i32,
            y1: (((f.y + f.height) as f32 + 1.0) * s).ceil() as i32,
        };
        return Some(r);
    }
    let first = stroke.points.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
    for p in &stroke.points {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    let grow = (stroke.size * 0.5 * 1.3).max(0.5) * s + 3.0;
    Some(PixelRect {
        x0: (x0 * s - grow).floor() as i32,
        y0: (y0 * s - grow).floor() as i32,
        x1: (x1 * s + grow).ceil() as i32,
        y1: (y1 * s + grow).ceil() as i32,
    })
}

fn has_eraser(layer: &Layer) -> bool {
    layer.strokes.iter().any(|s| s.brush == BrushKind::Eraser)
}

/// One tile being rendered.
struct Job {
    id: TileId,
    origin: (i32, i32),
    rect: PixelRect,
    pixels: Option<Pixmap>,
    temp: Option<Pixmap>,
}

impl Detail {
    /// A detail view set up by `config`.
    pub fn new(config: DetailConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// How it is set up.
    pub fn config(&self) -> DetailConfig {
        self.config
    }

    fn side(&self) -> u32 {
        self.config.tile.max(8)
    }

    fn tile_bytes(&self) -> usize {
        let n = (self.side() + 2 * APRON) as usize;
        n * n * 4
    }

    /// The render pixel of tile `id`'s pixel `(0, 0)`.
    fn origin(&self, id: TileId) -> (i32, i32) {
        let t = self.side() as i32;
        (id.0 * t - APRON as i32, id.1 * t - APRON as i32)
    }

    /// The step and the visible tiles of a frame of `size` device pixels showing a canvas of
    /// `canvas` pixels through `t` (canvas to device): `None` when the detail view is off, the
    /// device zoom `zoom` is at most 1, or even the lowest step's tiles would not fit the
    /// budget.
    ///
    /// With `exact` (the zoom has settled), the tiles are at the device zoom itself, so they
    /// show pixel for pixel and their edges are as sharp as they were drawn (at 180 %, tiles at
    /// a power of √2 would be at 4 and scaled down). While the zoom moves from there, those
    /// tiles serve as long as they are at most √2 finer than the zoom, as a step's would.
    pub fn plan(
        &self,
        t: &Transform,
        zoom: f32,
        size: (u32, u32),
        canvas: (u32, u32),
        exact: bool,
    ) -> Option<Plan> {
        if !self.config.enabled {
            return None;
        }
        step_for(zoom)?;
        let fits = |scale: f32| {
            let (tiles, range) = self.visible(t, scale, size, canvas)?;
            (tiles.len() * 3 * self.tile_bytes() <= self.config.budget).then_some(Plan {
                step: EXACT_STEP,
                scale,
                tiles,
                range,
            })
        };
        if exact && let Some(plan) = fits(zoom) {
            return Some(plan);
        }
        if let Some(k) = self.key.filter(|k| k.step == EXACT_STEP) {
            let s = f32::from_bits(k.scale);
            if s >= zoom - 1e-4
                && s < zoom * std::f32::consts::SQRT_2
                && let Some(plan) = fits(s)
            {
                return Some(plan);
            }
        }
        let mut step = step_for(zoom)?;
        while step >= 1 {
            let scale = scale_of(step);
            let (tiles, range) = self.visible(t, scale, size, canvas)?;
            if tiles.len() * 3 * self.tile_bytes() <= self.config.budget {
                return Some(Plan {
                    step,
                    scale,
                    tiles,
                    range,
                });
            }
            step -= 1;
        }
        None
    }

    /// The tiles at `scale` whose rectangle reaches the frame.
    fn visible(
        &self,
        t: &Transform,
        scale: f32,
        size: (u32, u32),
        canvas: (u32, u32),
    ) -> Option<(Vec<TileId>, TileRange)> {
        let side = self.side() as f32;
        let inv = t.invert()?;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut lo = (f32::MAX, f32::MAX);
        let mut hi = (f32::MIN, f32::MIN);
        for (x, y) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
            let mut p = tiny_skia::Point::from_xy(x, y);
            inv.map_point(&mut p);
            lo = (lo.0.min(p.x), lo.1.min(p.y));
            hi = (hi.0.max(p.x), hi.1.max(p.y));
        }
        let count = |c: u32| ((c as f32 * scale) / side).ceil().max(1.0) as i32;
        let (nx, ny) = (count(canvas.0), count(canvas.1));
        let cell = |v: f32| (v * scale / side).floor() as i32;
        let x0 = cell(lo.0).clamp(0, nx - 1);
        let y0 = cell(lo.1).clamp(0, ny - 1);
        let x1 = cell(hi.0).clamp(0, nx - 1);
        let y1 = cell(hi.1).clamp(0, ny - 1);
        let to_device = t.pre_scale(1.0 / scale, 1.0 / scale);
        let mut tiles = Vec::new();
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let (left, top) = (tx as f32 * side, ty as f32 * side);
                let mut box_lo = (f32::MAX, f32::MAX);
                let mut box_hi = (f32::MIN, f32::MIN);
                for (x, y) in [
                    (left, top),
                    (left + side, top),
                    (left, top + side),
                    (left + side, top + side),
                ] {
                    let mut p = tiny_skia::Point::from_xy(x, y);
                    to_device.map_point(&mut p);
                    box_lo = (box_lo.0.min(p.x), box_lo.1.min(p.y));
                    box_hi = (box_hi.0.max(p.x), box_hi.1.max(p.y));
                }
                if box_hi.0 >= -1.0
                    && box_hi.1 >= -1.0
                    && box_lo.0 <= w + 1.0
                    && box_lo.1 <= h + 1.0
                {
                    tiles.push((tx, ty));
                }
            }
        }
        Some((tiles, (x0, y0, x1, y1)))
    }

    /// Brings the tiles up to date with the cache and renders the plan's missing ones.
    pub fn sync(&mut self, plan: &Plan, cache: &LayerCache, d: &Drawing, active: usize) {
        let key = Key {
            cache: cache.id(),
            step: plan.step,
            scale: plan.scale.to_bits(),
            size: (d.width, d.height),
            tile: self.side(),
        };
        let count = d.layers.get(active).map_or(0, |l| l.strokes.len());
        if self.key != Some(key) {
            self.clear();
            self.key = Some(key);
            self.outer = cache.outer_revision();
            self.epoch = cache.layer_epoch();
            self.active = active;
            self.active_strokes = count;
        }
        if cache.outer_revision() != self.outer {
            self.sets[BELOW].clear();
            self.sets[ABOVE].clear();
            self.outer = cache.outer_revision();
        }
        if cache.layer_epoch() != self.epoch || active != self.active || count < self.active_strokes
        {
            self.sets[ACTIVE].clear();
            self.epoch = cache.layer_epoch();
            self.active = active;
            self.active_strokes = count;
        } else if count > self.active_strokes {
            let from = self.active_strokes;
            self.active_strokes = count;
            if let Some(layer) = d.layers.get(active) {
                self.append(&layer.strokes[from..], plan.scale, d);
            }
        }
        for set in [BELOW, ACTIVE, ABOVE] {
            let missing: Vec<TileId> = plan
                .tiles
                .iter()
                .copied()
                .filter(|id| !self.sets[set].contains_key(id))
                .collect();
            if !missing.is_empty() {
                self.render(set, &missing, d, active, plan.scale);
            }
        }
    }

    /// Draws strokes added to the active layer into the active tiles they touch. A stroke that
    /// was being drawn reuses its live scratches (see [`Detail::update_live`]): only the spans
    /// they do not hold yet are drawn, with the same marks and blend.
    fn append(&mut self, strokes: &[Stroke], s: f32, d: &Drawing) {
        let side = self.side() + 2 * APRON;
        let canvas = (d.width, d.height);
        let ids: Vec<TileId> = self.sets[ACTIVE].keys().copied().collect();
        let index = TileIndex::new(ids.iter().copied());
        for stroke in strokes {
            if stroke.fill.is_some() {
                let Some(bounds) = stroke_bounds(stroke, s) else {
                    continue;
                };
                for id in &ids {
                    let origin = self.origin(*id);
                    if self.job_rect(origin).intersect(bounds).is_none() {
                        continue;
                    }
                    if let Some(px) = pixels_of(self.sets[ACTIVE].get_mut(id), side) {
                        raster::render_stroke_view(
                            px,
                            stroke,
                            Grid {
                                offset: origin,
                                scale: s,
                            },
                        );
                        clip_canvas(px, origin, canvas, s);
                    }
                }
                continue;
            }
            // The stroke as it was drawn: its spans, and the scratches of the tiles in view.
            let (spans, mut baked) = match self.live.iter().position(|m| m.stroke == *stroke) {
                Some(k) => {
                    let m = self.live.remove(k);
                    (m.spans, m.baked)
                }
                None => (outline::spans(stroke, s), BTreeMap::new()),
            };
            let marks = Marks::new(spans, stroke);
            let runs = self.runs(&marks, &index);
            for id in &ids {
                let scratch = baked.remove(id).map(|b| (b.state, b.n));
                // A tile no span reaches stays as it is (its scratch, if any, is empty).
                let Some(k) = index.get(*id).filter(|k| !runs[*k].is_empty()) else {
                    continue;
                };
                let origin = self.origin(*id);
                let grid = Grid {
                    offset: origin,
                    scale: s,
                };
                let Some(px) = pixels_of(self.sets[ACTIVE].get_mut(id), side) else {
                    continue;
                };
                match scratch {
                    Some((scratch, n)) => {
                        composite_scratch(px, scratch, n, &marks.spans, stroke, grid);
                    }
                    None => raster::render_span_runs(px, stroke, &marks.spans, &runs[k], grid),
                }
                clip_canvas(px, origin, canvas, s);
            }
        }
    }

    /// The render pixels of the tile whose pixel `(0, 0)` is at `origin` (apron included).
    fn job_rect(&self, origin: (i32, i32)) -> PixelRect {
        let n = (self.side() + 2 * APRON) as i32;
        PixelRect {
            x0: origin.0,
            y0: origin.1,
            x1: origin.0 + n,
            y1: origin.1 + n,
        }
    }

    /// For each tile of `index`, the runs of consecutive spans of `marks` that reach it (apron
    /// included), ascending.
    fn runs(&self, marks: &Marks, index: &TileIndex) -> Vec<Vec<Range<usize>>> {
        let t = self.side() as i32;
        let a = APRON as i32;
        let mut runs: Vec<Vec<Range<usize>>> = vec![Vec::new(); index.slots.len()];
        for (i, r) in marks.reach.iter().enumerate() {
            // Tile k spans render pixels k·t − a to (k + 1)·t + a (exclusive).
            for ty in (r.y0 - a).div_euclid(t)..=(r.y1 + a - 1).div_euclid(t) {
                for tx in (r.x0 - a).div_euclid(t)..=(r.x1 + a - 1).div_euclid(t) {
                    let Some(k) = index.get((tx, ty)) else {
                        continue;
                    };
                    let list = &mut runs[k];
                    match list.last_mut() {
                        Some(run) if run.end == i => run.end = i + 1,
                        _ => list.push(i..i + 1),
                    }
                }
            }
        }
        runs
    }

    /// Renders tiles `ids` of set `set` from the drawing.
    fn render(&mut self, set: usize, ids: &[TileId], d: &Drawing, active: usize, s: f32) {
        let n = d.layers.len();
        let active = active.min(n.saturating_sub(1));
        let layers: Range<usize> = match set {
            BELOW => 0..active.min(n),
            ACTIVE => active.min(n)..(active + 1).min(n),
            _ => (active + 1).min(n)..n,
        };
        let paper = (set == BELOW).then_some(d.background);
        let canvas = (d.width, d.height);
        let side = self.side() + 2 * APRON;
        let mut jobs: Vec<Job> = ids
            .iter()
            .map(|id| {
                let origin = self.origin(*id);
                Job {
                    id: *id,
                    origin,
                    rect: self.job_rect(origin),
                    pixels: None,
                    temp: None,
                }
            })
            .collect();
        let index = TileIndex::new(jobs.iter().map(|j| j.id));
        let Some(all) = jobs.iter().map(|j| j.rect).reduce(PixelRect::union) else {
            return;
        };
        let new_tile = |paper: Option<Rgb8>, origin: (i32, i32)| {
            let mut p = Pixmap::new(side, side)?;
            if let Some(c) = paper {
                fill_paper(&mut p, origin, canvas, s, c);
            }
            Some(p)
        };
        for li in layers {
            let layer = &d.layers[li];
            if layer.strokes.is_empty() {
                continue;
            }
            // The active layer alone (the compositor applies its opacity); the others with
            // their effect, as the layer cache composites them.
            let (opacity, via_temp) = if set == ACTIVE {
                (1.0, false)
            } else {
                let e = d.layer_effect(li);
                if !e.visible || e.opacity <= 0.0 {
                    continue;
                }
                (e.opacity, e.opacity < 1.0 || has_eraser(layer))
            };
            for stroke in &layer.strokes {
                let Some(bounds) = stroke_bounds(stroke, s) else {
                    continue;
                };
                if all.intersect(bounds).is_none() {
                    continue;
                }
                // A fill is drawn into every tile its box reaches; a stroke's spine is
                // flattened once, and each tile gets the runs of spans that reach it.
                let marks = stroke
                    .fill
                    .is_none()
                    .then(|| Marks::new(outline::spans(stroke, s), stroke));
                let runs = marks.as_ref().map(|m| self.runs(m, &index));
                for (k, job) in jobs.iter_mut().enumerate() {
                    let reached = match &runs {
                        Some(runs) => !runs[k].is_empty(),
                        None => job.rect.intersect(bounds).is_some(),
                    };
                    if !reached {
                        continue;
                    }
                    let target = if via_temp {
                        if job.temp.is_none() {
                            job.temp = Pixmap::new(side, side);
                        }
                        job.temp.as_mut()
                    } else {
                        if job.pixels.is_none() {
                            job.pixels = new_tile(paper, job.origin);
                        }
                        job.pixels.as_mut()
                    };
                    let Some(target) = target else {
                        continue;
                    };
                    let grid = Grid {
                        offset: job.origin,
                        scale: s,
                    };
                    match (&marks, &runs) {
                        (Some(m), Some(runs)) => {
                            raster::render_span_runs(target, stroke, &m.spans, &runs[k], grid);
                        }
                        _ => raster::render_stroke_view(target, stroke, grid),
                    }
                }
            }
            if via_temp {
                for job in &mut jobs {
                    let Some(temp) = job.temp.take() else {
                        continue;
                    };
                    if job.pixels.is_none() {
                        job.pixels = new_tile(paper, job.origin);
                    }
                    if let Some(px) = job.pixels.as_mut() {
                        px.draw_pixmap(
                            0,
                            0,
                            temp.as_ref(),
                            &PixmapPaint {
                                opacity: opacity.clamp(0.0, 1.0),
                                blend_mode: BlendMode::SourceOver,
                                quality: FilterQuality::Nearest,
                            },
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
        }
        let inside = |origin: (i32, i32)| {
            let n = side as f32;
            origin.0 >= 0
                && origin.1 >= 0
                && origin.0 as f32 + n <= d.width as f32 * s
                && origin.1 as f32 + n <= d.height as f32 * s
        };
        for job in jobs {
            let tile = match (job.pixels, paper) {
                (Some(mut px), _) => {
                    clip_canvas(&mut px, job.origin, canvas, s);
                    Tile::Pixels(px)
                }
                (None, Some(_)) if inside(job.origin) => Tile::Paper,
                (None, Some(c)) => new_tile(Some(c), job.origin).map_or(Tile::Empty, Tile::Pixels),
                (None, None) => Tile::Empty,
            };
            self.rendered += 1;
            self.sets[set].insert(job.id, tile);
        }
    }

    /// Brings the strokes being drawn (`strokes`, what lifting the pen would commit) up to
    /// date at the plan's scale: the spans that stayed the same since the last frame, and read
    /// only the first `fixed` points of their stroke (the ones the stabilizer will not move
    /// any more, [`LayerCache::live_fixed`]), go into the scratch of each visible active tile
    /// they touch, once, while the budget has room.
    pub fn update_live(&mut self, plan: &Plan, strokes: &[Stroke], fixed: usize) {
        let strokes: Vec<&Stroke> = strokes.iter().filter(|s| s.fill.is_none()).collect();
        let count = strokes.len();
        let same_kind = self.live.len() == strokes.len()
            && self.live.iter().zip(&strokes).all(|(m, s)| {
                m.stroke.brush == s.brush
                    && m.stroke.color == s.color
                    && m.stroke.opacity.to_bits() == s.opacity.to_bits()
                    && m.stroke.size.to_bits() == s.size.to_bits()
                    && m.stroke.dynamics == s.dynamics
            });
        if !same_kind {
            self.live.clear();
        }
        let side = self.side() + 2 * APRON;
        let scratch_bytes = self.tile_bytes();
        let mut room = self.config.budget.saturating_sub(self.memory_bytes());
        let origins: Vec<(TileId, (i32, i32), PixelRect)> = plan
            .tiles
            .iter()
            .map(|id| {
                let o = self.origin(*id);
                (*id, o, self.job_rect(o))
            })
            .collect();
        // The bounds of the strokes composited before the one being brought up to date.
        let mut earlier: Vec<PixelRect> = Vec::new();
        let mut reached = std::collections::BTreeSet::new();
        let mut dirty = std::collections::BTreeSet::new();
        for (k, stroke) in strokes.into_iter().enumerate() {
            if k >= self.live.len() {
                self.live.push(LiveMarks::new(stroke));
            }
            let m = &mut self.live[k];
            let settled = m.rewalk(stroke, plan.scale, fixed);
            m.baked.retain(|_, b| b.n <= settled);
            let Some(bounds) = m.bounds else {
                room += m.baked.len() * scratch_bytes;
                m.baked.clear();
                continue;
            };
            let law = BrushParams::of(stroke);
            let mode = law.mode();
            let ctx = StampCtx { total: m.total };
            let mut reached_k = std::collections::BTreeSet::new();
            let mut kept = std::collections::BTreeSet::new();
            for (id, origin, rect) in &origins {
                if rect.intersect(bounds).is_none() {
                    continue;
                }
                // Changed unless its resolved pixels are kept from the last frame (below).
                reached_k.insert(*id);
                if !m.baked.contains_key(id) {
                    if room < scratch_bytes {
                        continue;
                    }
                    let Some(p) = Pixmap::new(side, side) else {
                        continue;
                    };
                    room -= scratch_bytes;
                    m.baked.insert(
                        *id,
                        Baked {
                            state: p,
                            n: 0,
                            shown: None,
                            full: false,
                        },
                    );
                }
                let Some(b) = m.baked.get_mut(id) else {
                    continue;
                };
                let grid = Grid {
                    offset: *origin,
                    scale: plan.scale,
                };
                if b.n < settled {
                    let touched =
                        coverage::stamp(&mut b.state, &m.spans[b.n..settled], law, &ctx, grid);
                    b.n = settled;
                    if touched.is_some() {
                        if let Some(old) = b.shown.take() {
                            room += old.pixels.data().len();
                        }
                        b.full =
                            mode != Mode::Deposit && coverage::full(&b.state, rect.minus(*origin));
                    }
                }
                // Resolved once the spans still changing cannot change its tile (out of their
                // reach, or every pixel they reach already at its final value), and out of
                // reach of the strokes composited before this one (whose pixels the airbrush's
                // dither would read).
                let rest = &m.spans[b.n..];
                let still = earlier.iter().any(|e| e.intersect(*rect).is_some())
                    || (!b.full
                        && coverage::could_change(&b.state, rest, law, grid, rect.minus(*origin)));
                if still {
                    if let Some(old) = b.shown.take() {
                        room += old.pixels.data().len();
                    }
                    continue;
                }
                if b.shown
                    .as_ref()
                    .is_some_and(|sh| sh.rendered == self.rendered)
                {
                    kept.insert(*id);
                    continue;
                }
                if let Some(old) = b.shown.take() {
                    room += old.pixels.data().len();
                }
                let empty;
                let dst = if let Some(Tile::Pixels(px)) = self.sets[ACTIVE].get(id) {
                    px
                } else {
                    let Some(p) = Pixmap::new(side, side) else {
                        continue;
                    };
                    empty = p;
                    &empty
                };
                if let Some((r, pixels, copy)) =
                    resolved_part(b.state.clone(), &m.spans, stroke, grid, dst)
                {
                    let bytes = pixels.data().len();
                    if room >= bytes {
                        room -= bytes;
                        b.shown = Some(Shown {
                            rendered: self.rendered,
                            rect: r,
                            pixels,
                            copy,
                        });
                    }
                }
            }
            dirty.extend(reached_k.difference(&kept).copied());
            reached.extend(reached_k);
            if let Some(b) = m.bounds {
                earlier.push(b);
            }
        }
        self.live.truncate(count);
        // In a changed tile, only where the changed spans reach; a tile no stroke reaches any
        // more shows what it held before the stroke.
        let t = self.side() as i32;
        let whole = |(x, y): TileId| PixelRect {
            x0: x * t,
            y0: y * t,
            x1: (x + 1) * t,
            y1: (y + 1) * t,
        };
        let changed = self
            .live
            .iter()
            .filter_map(|m| m.changed)
            .reduce(PixelRect::union);
        let mut damage: Vec<PixelRect> = dirty
            .iter()
            .filter_map(|id| changed.and_then(|c| whole(*id).intersect(c)))
            .collect();
        damage.extend(self.live_reached.difference(&reached).map(|id| whole(*id)));
        self.live_reached = reached;
        self.live_damage = damage;
    }

    /// Where the strokes being drawn may have changed the active tiles at the last
    /// [`Detail::update_live`], render pixels (see [`Plan::scale`]): in the tiles whose resolved
    /// pixels it did not keep from the frame before, where the spans that changed reach.
    pub fn live_damage(&self) -> Vec<PixelRect> {
        self.live_damage.clone()
    }

    /// For each stroke being drawn, how many of its spans each active tile's scratch holds
    /// (tests: a scratch only ever grows while the stroke is drawn, when the points its spans
    /// read are the ones that no longer move).
    #[cfg(test)]
    pub(crate) fn live_spans_kept(&self) -> Vec<BTreeMap<TileId, usize>> {
        self.live
            .iter()
            .map(|m| m.baked.iter().map(|(id, b)| (*id, b.n)).collect())
            .collect()
    }

    /// Composites the strokes being drawn into `copy`, a copy of active tile `id`: each one's
    /// settled spans from its scratch, the newer ones stamped into it, at the stroke's opacity
    /// and blend (`destination-out` for the eraser), as the commit draws it.
    fn composite_live(&self, id: TileId, copy: &mut Pixmap, scale: f32) {
        let origin = self.origin(id);
        let side = self.side() + 2 * APRON;
        let job = self.job_rect(origin);
        for m in &self.live {
            if m.bounds.is_none_or(|b| b.intersect(job).is_none()) || m.stroke.opacity <= 0.0 {
                continue;
            }
            let grid = Grid {
                offset: origin,
                scale,
            };
            // Resolved already: no span still changing reaches this tile.
            if let Some(b) = m.baked.get(&id)
                && let Some(sh) = &b.shown
                && sh.rendered == self.rendered
            {
                draw_part(copy, sh.rect, &sh.pixels, sh.copy, &m.stroke);
                continue;
            }
            let (scratch, n) = match m.baked.get(&id) {
                Some(b) => (b.state.clone(), b.n),
                None => match Pixmap::new(side, side) {
                    Some(p) => (p, 0),
                    None => continue,
                },
            };
            composite_scratch(copy, scratch, n, &m.spans, &m.stroke, grid);
        }
    }

    /// Draws the visible tiles of set `set` into `dst` through `t` (canvas to `dst` pixels),
    /// those whose rectangle reaches `dst`; the active set at `opacity`, with `live` composited
    /// into copies of the tiles it touches.
    fn draw_set(
        &self,
        set: usize,
        plan: &Plan,
        dst: &mut Pixmap,
        t: Transform,
        opacity: f32,
        d: &Drawing,
    ) {
        let (paper, canvas) = (d.background, (d.width, d.height));
        let side = self.side();
        let s = plan.scale;
        // Pixel for pixel when the tiles' scale is the device zoom and the view is not rotated
        // (or by a multiple of 90°): their edges stay exactly as sharp as they were rendered.
        let (to_dst, filter) = {
            let to = t.pre_scale(1.0 / s, 1.0 / s);
            match crate::viewport::exact(to) {
                Some(e) => (e, FilterQuality::Nearest),
                None => (to, FilterQuality::Bilinear),
            }
        };
        let (w, h) = (dst.width() as f32, dst.height() as f32);
        for id in &plan.tiles {
            let Some(tile) = self.sets[set].get(id) else {
                continue;
            };
            let origin = self.origin(*id);
            let Some(rect) = Rect::from_xywh(
                (id.0 * side as i32) as f32,
                (id.1 * side as i32) as f32,
                side as f32,
                side as f32,
            ) else {
                continue;
            };
            // Only the tiles that reach `dst`.
            let mut lo = (f32::MAX, f32::MAX);
            let mut hi = (f32::MIN, f32::MIN);
            for (x, y) in [
                (rect.left(), rect.top()),
                (rect.right(), rect.top()),
                (rect.left(), rect.bottom()),
                (rect.right(), rect.bottom()),
            ] {
                let mut p = tiny_skia::Point::from_xy(x, y);
                to_dst.map_point(&mut p);
                lo = (lo.0.min(p.x), lo.1.min(p.y));
                hi = (hi.0.max(p.x), hi.1.max(p.y));
            }
            if hi.0 < -1.0 || hi.1 < -1.0 || lo.0 > w + 1.0 || lo.1 > h + 1.0 {
                continue;
            }
            let job = self.job_rect(origin);
            let touched = set == ACTIVE
                && self
                    .live
                    .iter()
                    .any(|m| m.bounds.is_some_and(|b| b.intersect(job).is_some()));
            let frame_tiles;
            let pixels = if touched {
                if !self.frame_tiles.borrow().contains_key(id) {
                    let mut c = match tile {
                        Tile::Pixels(px) => px.clone(),
                        Tile::Empty | Tile::Paper => {
                            let Some(p) = Pixmap::new(side + 2 * APRON, side + 2 * APRON) else {
                                continue;
                            };
                            p
                        }
                    };
                    self.composite_live(*id, &mut c, s);
                    clip_canvas(&mut c, origin, canvas, s);
                    self.frame_tiles.borrow_mut().insert(*id, c);
                }
                frame_tiles = self.frame_tiles.borrow();
                let Some(c) = frame_tiles.get(id) else {
                    continue;
                };
                c
            } else {
                match tile {
                    Tile::Empty => continue,
                    Tile::Paper => {
                        let mut paint = Paint::default();
                        paint.set_color(Color::from_rgba8(paper.r, paper.g, paper.b, 255));
                        paint.anti_alias = false;
                        dst.fill_rect(rect, &paint, to_dst, None);
                        continue;
                    }
                    Tile::Pixels(px) => px,
                }
            };
            let pattern = Pattern::new(
                pixels.as_ref(),
                SpreadMode::Pad,
                filter,
                opacity.clamp(0.0, 1.0),
                Transform::from_translate(origin.0 as f32, origin.1 as f32),
            );
            let paint = Paint {
                shader: pattern,
                anti_alias: false,
                ..Paint::default()
            };
            dst.fill_rect(rect, &paint, to_dst, None);
        }
    }

    /// Draws the layers under the active one (with the paper).
    pub fn draw_below(&self, plan: &Plan, dst: &mut Pixmap, t: Transform, d: &Drawing) {
        self.draw_set(BELOW, plan, dst, t, 1.0, d);
    }

    /// Draws the layers over the active one.
    pub fn draw_above(&self, plan: &Plan, dst: &mut Pixmap, t: Transform, d: &Drawing) {
        self.draw_set(ABOVE, plan, dst, t, 1.0, d);
    }

    /// Draws the active layer at `opacity`, with the strokes being drawn
    /// ([`Detail::update_live`]).
    pub fn draw_active(
        &self,
        plan: &Plan,
        dst: &mut Pixmap,
        t: Transform,
        opacity: f32,
        d: &Drawing,
    ) {
        self.draw_set(ACTIVE, plan, dst, t, opacity, d);
    }

    /// Drops this frame's copies of the active tiles (see [`Detail::frame_tiles`]).
    pub fn end_frame(&self) {
        self.frame_tiles.borrow_mut().clear();
    }

    /// Drops the tiles more than one tile away from the plan's visible ones, and every tile
    /// but the visible ones when they would exceed the budget.
    pub fn trim(&mut self, plan: &Plan) {
        let (x0, y0, x1, y1) = plan.range;
        for set in &mut self.sets {
            set.retain(|(x, y), _| *x >= x0 - 1 && *x <= x1 + 1 && *y >= y0 - 1 && *y <= y1 + 1);
        }
        if self.memory_bytes() > self.config.budget {
            for set in &mut self.sets {
                set.retain(|id, _| plan.tiles.contains(id));
            }
        }
    }

    /// The bytes of the tiles' pixels (with the scratches of the stroke being drawn).
    pub fn memory_bytes(&self) -> usize {
        self.sets
            .iter()
            .flat_map(BTreeMap::values)
            .map(Tile::bytes)
            .sum::<usize>()
            + self
                .live
                .iter()
                .flat_map(|m| m.baked.values())
                .map(Baked::bytes)
                .sum::<usize>()
    }

    /// How many tiles were rendered since the detail view was made.
    pub fn rendered(&self) -> u64 {
        self.rendered
    }

    /// Drops every tile.
    pub fn clear(&mut self) {
        for set in &mut self.sets {
            set.clear();
        }
        self.live.clear();
        self.key = None;
    }
}

/// The pixels of a tile to draw into (an empty one gets its own), `None` without the tile.
fn pixels_of(tile: Option<&mut Tile>, side: u32) -> Option<&mut Pixmap> {
    let tile = tile?;
    if !matches!(tile, Tile::Pixels(_)) {
        *tile = Tile::Pixels(Pixmap::new(side, side)?);
    }
    match tile {
        Tile::Pixels(px) => Some(px),
        Tile::Empty | Tile::Paper => None,
    }
}

/// Composites a stroke into `target` (pixel `(0, 0)` at render pixel `grid.offset`) from
/// `scratch`, a target-sized state that holds its first `n` spans: the others are stamped into
/// it, then it is resolved and goes onto `target` at the stroke's opacity and blend, as
/// [`raster::render_span_runs`] would draw the whole stroke.
fn composite_scratch(
    target: &mut Pixmap,
    mut scratch: Pixmap,
    n: usize,
    spans: &[Span],
    stroke: &Stroke,
    grid: Grid,
) {
    if stroke.opacity <= 0.0 {
        return;
    }
    let law = BrushParams::of(stroke);
    let ctx = StampCtx {
        total: if law.mode() == Mode::Deposit {
            outline::length(&stroke.points)
        } else {
            0.0
        },
    };
    if let Some(rest) = spans.get(n..) {
        coverage::stamp(&mut scratch, rest, law, &ctx, grid);
    }
    if law.mode() == Mode::Deposit {
        let area = raster::spans_bounds(spans, Mode::Deposit);
        coverage::composite_deposit(
            target,
            grid,
            &scratch,
            grid,
            stroke.color,
            stroke.opacity,
            area,
        );
        return;
    }
    if let Some((r, part, copy)) = resolved_part(scratch, spans, stroke, grid, target) {
        draw_part(target, r, &part, copy, stroke);
    }
}

/// A target-sized state of `stroke` (its spans `spans`) resolved where the stroke reaches
/// (elsewhere the state is empty and changes nothing), over `dst` (the pixels it will be
/// composited onto): that rectangle of the target, its premultiplied pixels, and whether they
/// are `dst`'s pixels with the stroke composited (the airbrush) rather than the stroke's own.
fn resolved_part(
    state: Pixmap,
    spans: &[Span],
    stroke: &Stroke,
    grid: Grid,
    dst: &Pixmap,
) -> Option<(PixelRect, Pixmap, bool)> {
    let mode = BrushParams::of(stroke).mode();
    let r = raster::spans_bounds(spans, mode)?
        .minus(grid.offset)
        .clamp(state.width(), state.height())?
        .clamp(dst.width(), dst.height())?;
    if mode == Mode::Deposit {
        let mut part = dst.clone_rect(tiny_skia::IntRect::from_xywh(
            r.x0,
            r.y0,
            r.width(),
            r.height(),
        )?)?;
        let at = grid.at((grid.offset.0 + r.x0, grid.offset.1 + r.y0));
        coverage::composite_deposit(
            &mut part,
            at,
            &state,
            grid,
            stroke.color,
            stroke.opacity,
            None,
        );
        return Some((r, part, true));
    }
    let mut part = if (r.width(), r.height()) == (state.width(), state.height()) {
        state
    } else {
        state.clone_rect(tiny_skia::IntRect::from_xywh(
            r.x0,
            r.y0,
            r.width(),
            r.height(),
        )?)?
    };
    let at = grid.at((grid.offset.0 + r.x0, grid.offset.1 + r.y0));
    coverage::resolve(&mut part, mode, stroke.color, at, dst, grid);
    Some((r, part, false))
}

/// Draws a resolved part of `stroke` at `r` of `target`, at the stroke's opacity and blend; with
/// `copy`, the part replaces those pixels (see [`resolved_part`]).
fn draw_part(target: &mut Pixmap, r: PixelRect, part: &Pixmap, copy: bool, stroke: &Stroke) {
    if copy {
        let (tw, pw) = (target.width() as usize * 4, part.width() as usize * 4);
        let (src, dst) = (part.data(), target.data_mut());
        for y in 0..r.height() as usize {
            let o = (r.y0 as usize + y) * tw + r.x0 as usize * 4;
            dst[o..o + pw].copy_from_slice(&src[y * pw..(y + 1) * pw]);
        }
        return;
    }
    target.draw_pixmap(
        r.x0,
        r.y0,
        part.as_ref(),
        &PixmapPaint {
            opacity: stroke.opacity.clamp(0.0, 1.0),
            blend_mode: if stroke.brush == BrushKind::Eraser {
                BlendMode::DestinationOut
            } else {
                BlendMode::SourceOver
            },
            quality: FilterQuality::Nearest,
        },
        Transform::identity(),
        None,
    );
}

/// Whether render pixel `(x, y)` at scale `s` lies on a canvas of `canvas` pixels (its centre
/// inside).
fn on_canvas(x: i32, y: i32, canvas: (u32, u32), s: f32) -> bool {
    let (cx, cy) = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
    cx >= 0.0 && cy >= 0.0 && cx < canvas.0 as f32 && cy < canvas.1 as f32
}

/// Fills the pixels of `p` (pixel `(0, 0)` at render pixel `origin`) that lie on the canvas
/// with the paper colour.
fn fill_paper(p: &mut Pixmap, origin: (i32, i32), canvas: (u32, u32), s: f32, c: Rgb8) {
    let w = p.width() as i32;
    let px = [c.r, c.g, c.b, 255];
    let data = p.data_mut();
    for (i, chunk) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as i32 % w, i as i32 / w);
        if on_canvas(x + origin.0, y + origin.1, canvas, s) {
            chunk.copy_from_slice(&px);
        }
    }
}

/// Clears the pixels of `p` (pixel `(0, 0)` at render pixel `origin`) that lie off the canvas.
fn clip_canvas(p: &mut Pixmap, origin: (i32, i32), canvas: (u32, u32), s: f32) {
    let (w, h) = (p.width() as i32, p.height() as i32);
    let inside = on_canvas(origin.0, origin.1, canvas, s)
        && on_canvas(origin.0 + w - 1, origin.1 + h - 1, canvas, s);
    if inside {
        return;
    }
    let data = p.data_mut();
    for (i, chunk) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as i32 % w, i as i32 / w);
        if !on_canvas(x + origin.0, y + origin.1, canvas, s) {
            chunk.fill(0);
        }
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "exact steps")]
mod tests {
    use super::*;

    #[test]
    fn steps_are_powers_of_the_square_root_of_two_at_or_above_the_zoom() {
        assert_eq!(step_for(1.0), None);
        assert_eq!(step_for(0.5), None);
        assert_eq!(step_for(1.01), Some(1));
        assert_eq!(step_for(2.0), Some(2));
        // 180 % on a Retina screen: 3.6 device pixels per canvas pixel, drawn at 4.
        assert_eq!(step_for(3.6), Some(4));
        assert_eq!(scale_of(4), 4.0);
        assert_eq!(step_for(100.0), Some(12));
        assert_eq!(scale_of(12), 64.0);
        assert!((scale_of(3) - 2.0 * std::f32::consts::SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn walking_again_from_a_change_gives_the_whole_walk() {
        use crate::model::{Dynamics, StrokePoint};
        let full: Vec<StrokePoint> = (0..60)
            .map(|k| {
                let t = k as f32 / 59.0;
                StrokePoint::new(
                    10.0 + 200.0 * t,
                    50.0 + (t * 11.0).sin() * 30.0,
                    0.2 + 0.6 * t,
                )
            })
            .collect();
        for (brush, taper) in [
            (BrushKind::Pencil, false),
            (BrushKind::Marker, false),
            (BrushKind::Ink, true),
            (BrushKind::Airbrush, false),
        ] {
            let mut stroke = Stroke {
                brush,
                color: Rgb8::BLACK,
                size: 12.0,
                opacity: 1.0,
                points: Vec::new(),
                fill: None,
                dynamics: Some(Dynamics {
                    taper,
                    ..Dynamics::default_for(brush)
                }),
            };
            let mut m = LiveMarks::new(&stroke);
            for n in 1..=full.len() {
                // Points come in, and the last few change as the stroke's end is finished.
                stroke.points = full[..n].to_vec();
                for p in stroke.points.iter_mut().rev().take(3) {
                    p.pressure *= 0.5;
                }
                let before = m.spans.clone();
                let kept = m.rewalk(&stroke, 3.0, usize::MAX);
                let whole = outline::spans(&stroke, 3.0);
                assert!(m.spans == whole, "{brush:?} at {n} points");
                assert!(before[..kept] == whole[..kept], "{brush:?} at {n} points");
                let mode = BrushParams::of(&stroke).mode();
                assert_eq!(m.bounds, raster::spans_bounds(&whole, mode));
            }
        }
    }

    #[test]
    fn spans_that_read_points_still_settling_are_not_kept() {
        use crate::model::{Dynamics, StrokePoint};
        // A marker stroke (no taper: only its last points can change) walked twice without a
        // change. When every point stays as it is, all its spans count as settled the second
        // time. With the first 20 points fixed (the averaging stabilizer still moves the
        // others), only the spans of the segments that read those alone do: segment 16 reads
        // up to point 19, so the first 17 segments.
        let stroke = Stroke {
            brush: BrushKind::Marker,
            color: Rgb8::BLACK,
            size: 12.0,
            opacity: 1.0,
            points: (0..40u8)
                .map(|k| {
                    let t = f32::from(k) / 39.0;
                    StrokePoint::new(10.0 + 160.0 * t, 50.0 + (t * 9.0).sin() * 20.0, 0.6)
                })
                .collect(),
            fill: None,
            dynamics: Some(Dynamics::default_for(BrushKind::Marker)),
        };
        let whole = outline::spans(&stroke, 2.0);
        let mut free = LiveMarks::new(&stroke);
        assert_eq!(free.rewalk(&stroke, 2.0, usize::MAX), 0, "all of it is new");
        assert_eq!(free.rewalk(&stroke, 2.0, usize::MAX), whole.len());
        let mut settling = LiveMarks::new(&stroke);
        assert_eq!(settling.rewalk(&stroke, 2.0, 20), 0);
        let kept = settling.rewalk(&stroke, 2.0, 20);
        assert_eq!(settling.spans, whole);
        let segments = 20 - REACH.1;
        assert_eq!(kept, settling.walked[segments - 1].1);
        assert!(kept > 0 && kept < whole.len(), "{kept} of {}", whole.len());
        // The spans kept end where segment 16 ends: at point 17.
        let last = whole[kept - 1].b;
        let at = stroke.points[segments];
        assert!(
            (last.x - at.x * 2.0).abs() < 1e-3 && (last.y - at.y * 2.0).abs() < 1e-3,
            "{last:?} for {at:?}"
        );
        // Fewer fixed points than a segment reads: nothing is kept; more than the stroke has:
        // all of it.
        assert_eq!(settling.rewalk(&stroke, 2.0, REACH.1), 0);
        assert_eq!(settling.rewalk(&stroke, 2.0, 0), 0);
        assert_eq!(settling.rewalk(&stroke, 2.0, 400), whole.len());
    }

    #[test]
    fn the_environment_turns_it_off_only_with_zero() {
        assert!(env_allows(None));
        assert!(env_allows(Some("1")));
        assert!(env_allows(Some("")));
        assert!(!env_allows(Some("0")));
        assert!(!env_allows(Some(" 0 ")));
    }
}

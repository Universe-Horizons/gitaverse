//! Stroke rasterization on tiny-skia pixmaps (premultiplied RGBA).
//!
//! Every stroke is drawn from its spine, not from dabs: the stored points become a curve,
//! flattened at the target's resolution into short spans, each the round cone between two
//! discs ([`crate::outline`]); every pixel's coverage is computed exactly from the spans that
//! reach it ([`crate::coverage`], analytic, box-filtered, 256 levels). The union of the spans is
//! the stroke's outline: variable width, round joins, tapered tips that reach a point.
//!
//! - Inside one stroke of the ink pen, the marker and the eraser (and the pencil before engine
//!   4) coverage combines by the maximum, so a stroke does not darken where it crosses or
//!   retraces itself, and the stroke opacity applies once to the whole stroke (a marker stays
//!   flat; an eraser at 50 % removes half everywhere). Separate strokes build up.
//! - The pencil from engine 4 keeps the maximum only within one pass of the pen over a pixel:
//!   where the stroke comes back over itself, each later pass goes over the ones before as a
//!   stroke of its own would, so it builds up like graphite (`law::Mode::Graphite`). The
//!   stroke opacity still applies once.
//! - Where pressure drives the opacity (and for the pencil) a pixel's tone comes from the
//!   stroke's own cross-section through it, so a pressure ramp has no steps.
//! - The airbrush deposits the exact line integral of its kernel along the spans, summed per
//!   pixel and turned into coverage once (`1 - exp(-D)`): flow builds up where a stroke passes
//!   over itself, with no dab stripes.
//!
//! The brushes' widths and tones are their laws ([`BrushParams`], `law`, `pencil`,
//! `airbrush`), per [`crate::model::Engine`]: strokes keep the laws they were drawn with.
//!
//! The same walker ([`SpineWalker`]) and stamper drive the full render ([`render_stroke`]),
//! the live, incremental render of the stroke being drawn ([`draw_segment`], [`draw_tail`]),
//! the screen-resolution tiles ([`render_span_runs`]) and exports at any scale
//! ([`render_stroke_scaled`]). Spans are in global render coordinates and their pixels combine
//! in a way that does not depend on how they are batched (each consumer stamps a stroke's spans
//! in its order and continues a pixel's state, which the pencil's passes need), so the live
//! stroke and the committed one have the same pixels.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "pixel arithmetic: coordinates are clamped to the target before every cast, and \
              colour channels to 0..=255"
)]

use std::ops::Range;

use tiny_skia::{BlendMode, Pixmap, PixmapPaint, Transform};

use crate::coverage::{self, StampCtx};
use crate::law::Mode;
use crate::model::{BrushKind, FillRegion, Layer, Rgb8, Stroke};
use crate::outline::{self, Span, SpineWalker, StrokeCtx};

pub use crate::law::{BrushParams, TILT_FROM};
pub use crate::pencil::{
    GRAIN_FINE_SCALE, PENCIL_ALPHA_EXP, PENCIL_MIN_ALPHA, PENCIL_MIN_WIDTH, PENCIL_V2_ALPHA,
    pencil_grain_factor, pencil_grain_factor_of, pencil_response, pencil_response_of,
};

/// The default diameter and opacity of each brush, in [`BrushKind::ALL`] order: pencil 3 at
/// 100 %, ink pen 6 at 100 %, marker 24 at 80 %, airbrush 80 at 60 %, eraser 30 at 100 %.
pub const BRUSH_DEFAULTS: [(f32, f32); 5] = [
    (3.0, 1.0),
    (6.0, 1.0),
    (24.0, 0.8),
    (80.0, 0.6),
    (30.0, 1.0),
];

/// An integer pixel rectangle, `x0..x1` × `y0..y1` (exclusive ends).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    /// Left.
    pub x0: i32,
    /// Top.
    pub y0: i32,
    /// Right (exclusive).
    pub x1: i32,
    /// Bottom (exclusive).
    pub y1: i32,
}

impl PixelRect {
    /// The smallest rectangle holding both.
    #[must_use]
    pub fn union(self, o: Self) -> Self {
        Self {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    /// The part inside `width` × `height`, `None` when empty.
    pub fn clamp(self, width: u32, height: u32) -> Option<Self> {
        let r = Self {
            x0: self.x0.max(0),
            y0: self.y0.max(0),
            x1: self.x1.min(width as i32),
            y1: self.y1.min(height as i32),
        };
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }

    /// The part inside `o`, `None` when empty.
    pub fn intersect(self, o: Self) -> Option<Self> {
        let r = Self {
            x0: self.x0.max(o.x0),
            y0: self.y0.max(o.y0),
            x1: self.x1.min(o.x1),
            y1: self.y1.min(o.y1),
        };
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }

    /// Moved by `(-dx, -dy)`: from global render pixels to a target whose pixel `(0, 0)` is
    /// at `(dx, dy)`.
    #[must_use]
    pub const fn minus(self, (dx, dy): (i32, i32)) -> Self {
        Self {
            x0: self.x0 - dx,
            y0: self.y0 - dy,
            x1: self.x1 - dx,
            y1: self.y1 - dy,
        }
    }

    /// Width.
    pub fn width(self) -> u32 {
        (self.x1 - self.x0).max(0) as u32
    }

    /// Height.
    pub fn height(self) -> u32 {
        (self.y1 - self.y0).max(0) as u32
    }
}

/// Where a target's pixels lie in a render: its pixel `(0, 0)` is pixel `offset` of a render
/// at `scale` pixels per canvas pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    /// The render pixel of the target's pixel `(0, 0)`.
    pub offset: (i32, i32),
    /// Render pixels per canvas pixel.
    pub scale: f32,
}

impl Grid {
    /// Canvas resolution, the target's pixel `(0, 0)` at canvas pixel `offset`.
    pub const fn canvas(offset: (i32, i32)) -> Self {
        Self { offset, scale: 1.0 }
    }

    /// The same render, the target's pixel `(0, 0)` at render pixel `offset`.
    #[must_use]
    pub const fn at(self, offset: (i32, i32)) -> Self {
        Self {
            offset,
            scale: self.scale,
        }
    }
}

/// Turns a Solid or Shaded state (only its alpha is set) into pixels of `color` at their
/// alpha, premultiplied (see [`coverage::resolve`]).
pub fn colorize(p: &mut Pixmap, color: Rgb8) {
    let (sr, sg, sb) = (
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
    );
    for px in p.data_mut().as_chunks_mut::<4>().0 {
        let a = f32::from(px[3]);
        px[0] = (sr * a + 0.5) as u8;
        px[1] = (sg * a + 0.5) as u8;
        px[2] = (sb * a + 0.5) as u8;
    }
}

/// The global render pixels `spans` may touch in `mode`.
pub fn spans_bounds(spans: &[Span], mode: Mode) -> Option<PixelRect> {
    spans.iter().map(|s| s.rect(mode)).reduce(PixelRect::union)
}

/// The paint a stroke's resolved state is composited with: its opacity, source-over
/// (destination-out for the eraser).
fn paint_of(opacity: f32, eraser: bool) -> PixmapPaint {
    PixmapPaint {
        opacity: opacity.clamp(0.0, 1.0),
        blend_mode: if eraser {
            BlendMode::DestinationOut
        } else {
            BlendMode::SourceOver
        },
        quality: tiny_skia::FilterQuality::Nearest,
    }
}

/// Resolves `state` (its pixel `(0, 0)` at target pixel `(at.0, at.1)` of `target`, whose
/// pixel `(0, 0)` is render pixel `grid.offset`) and composites it onto `target` with `paint`.
#[allow(clippy::too_many_arguments, reason = "one composite's inputs")]
fn finish_state(
    target: &mut Pixmap,
    mut state: Pixmap,
    at: (i32, i32),
    mode: Mode,
    color: Rgb8,
    grid: Grid,
    paint: PixmapPaint,
) {
    let state_grid = grid.at((grid.offset.0 + at.0, grid.offset.1 + at.1));
    if mode == Mode::Deposit {
        // The airbrush blends with its own rounding (see `coverage::composite_deposit`).
        coverage::composite_deposit(target, grid, &state, state_grid, color, paint.opacity, None);
        return;
    }
    coverage::resolve(&mut state, mode, color, state_grid, target, grid);
    target.draw_pixmap(
        at.0,
        at.1,
        state.as_ref(),
        &paint,
        Transform::identity(),
        None,
    );
}

/// What stamping `stroke` needs beyond its law: its length, as its arcs add it up (only the
/// airbrush's dwell needs it), and, for the pencil's passes, the loop it makes when it closes
/// ([`StampCtx::period`]).
pub(crate) fn stamp_ctx(stroke: &Stroke, mode: Mode) -> StampCtx {
    match mode {
        Mode::Deposit => StampCtx::open(outline::length(&stroke.points)),
        Mode::Graphite => {
            let arc = outline::arc_prefix(&stroke.points);
            StampCtx::of(&StrokeCtx {
                points: &stroke.points,
                arc: &arc,
                total: arc.last().copied().unwrap_or(0.0),
                scale: 1.0,
                closes: outline::closes(&stroke.points, stroke.size),
            })
        }
        Mode::Solid | Mode::Shaded => StampCtx::open(0.0),
    }
}

/// Rasterizes a stroke drawn at `scale` (a thumbnail, an export at 2×): its spine is flattened
/// at that scale, so it stays sharp; fills are scaled by coverage.
pub fn render_stroke_scaled(target: &mut Pixmap, stroke: &Stroke, scale: f32) {
    if let Some(fill) = &stroke.fill {
        render_fill_scaled(target, fill, stroke.color, stroke.opacity, scale);
        return;
    }
    render_stroke_view(
        target,
        stroke,
        Grid {
            offset: (0, 0),
            scale,
        },
    );
}

/// Rasterizes a stroke into `target` (see [`Grid`]: a screen-resolution tile at `grid.scale`
/// pixels per canvas pixel, its pixel `(0, 0)` at render pixel `grid.offset`), with its opacity
/// and blend mode; fills are magnified bilinearly ([`render_fill_view`]).
pub fn render_stroke_view(target: &mut Pixmap, stroke: &Stroke, grid: Grid) {
    if let Some(fill) = &stroke.fill {
        render_fill_view(target, fill, stroke.color, stroke.opacity, grid);
        return;
    }
    if stroke.opacity <= 0.0 || stroke.points.is_empty() {
        return;
    }
    let spans = outline::spans(stroke, grid.scale);
    render_span_runs(
        target,
        stroke,
        &spans,
        std::slice::from_ref(&(0..spans.len())),
        grid,
    );
}

/// Rasterizes every stroke of `layer` at `scale` (see [`render_stroke_scaled`]).
pub fn render_layer_scaled(target: &mut Pixmap, layer: &Layer, scale: f32) {
    for stroke in &layer.strokes {
        render_stroke_scaled(target, stroke, scale);
    }
}

/// Rasterizes a stroke onto `target` (a layer), with its opacity and blend mode.
pub fn render_stroke(target: &mut Pixmap, stroke: &Stroke) {
    if let Some(fill) = &stroke.fill {
        render_fill(target, fill, stroke.color, stroke.opacity);
        return;
    }
    render_stroke_view(target, stroke, Grid::canvas((0, 0)));
}

/// Rasterizes only `runs` (ascending ranges) of `spans`, the stroke's spans at `grid.scale`,
/// into `target` (see [`Grid`]) with the stroke's colour, opacity and blend mode: a
/// screen-resolution tile draws only the spans that reach it. The pixels are those the whole
/// stroke gives, as long as the spans left out touch no pixel of `target`.
pub fn render_span_runs(
    target: &mut Pixmap,
    stroke: &Stroke,
    spans: &[Span],
    runs: &[Range<usize>],
    grid: Grid,
) {
    if spans.is_empty() || stroke.opacity <= 0.0 {
        return;
    }
    let law = BrushParams::of(stroke);
    let mode = law.mode();
    let Some(bounds) = runs
        .iter()
        .filter_map(|run| spans_bounds(spans.get(run.clone())?, mode))
        .reduce(PixelRect::union)
        .and_then(|b| b.minus(grid.offset).clamp(target.width(), target.height()))
    else {
        return;
    };
    let Some(mut state) = Pixmap::new(bounds.width(), bounds.height()) else {
        return;
    };
    let at = grid.at((grid.offset.0 + bounds.x0, grid.offset.1 + bounds.y0));
    let ctx = stamp_ctx(stroke, mode);
    for run in runs {
        if let Some(part) = spans.get(run.clone()) {
            coverage::stamp(&mut state, part, law, &ctx, at);
        }
    }
    finish_state(
        target,
        state,
        (bounds.x0, bounds.y0),
        mode,
        stroke.color,
        grid,
        paint_of(stroke.opacity, stroke.brush == BrushKind::Eraser),
    );
}

/// Rasterizes every stroke of `layer` onto `target`, ignoring the layer's opacity and
/// visibility (the compositor applies them).
pub fn render_layer(target: &mut Pixmap, layer: &Layer) {
    for stroke in &layer.strokes {
        render_stroke(target, stroke);
    }
}

/// Stamps segment `i` of a stroke being drawn into the live state (canvas size, scale 1), for
/// good: the compositor resolves it and applies the stroke opacity and the eraser's blend.
/// Returns the pixels touched.
pub fn draw_segment(
    scratch: &mut Pixmap,
    walker: &mut SpineWalker,
    law: BrushParams,
    ctx: &StrokeCtx<'_>,
    i: usize,
) -> Option<PixelRect> {
    let mut spans = Vec::new();
    walker.segment(law, ctx, i, &mut |s| spans.push(s));
    coverage::stamp(
        scratch,
        &spans,
        law,
        &StampCtx::of(ctx),
        Grid::canvas((0, 0)),
    )
}

/// The provisional end of a stroke being drawn: a state shown over the live state until the
/// next input replaces it (see [`draw_tail`]).
#[derive(Debug, Clone)]
pub struct LiveTail {
    /// The tail's state; its pixel `(0, 0)` is canvas pixel `(rect.x0, rect.y0)`.
    pub pixmap: Pixmap,
    /// Where it lies on the canvas (already inside it).
    pub rect: PixelRect,
    /// How it combines with the live state.
    pub mode: Mode,
}

/// One stroke's part of a provisional tail: `segments` walked from `walker` (copied, so the
/// final walk is not moved on), then the closing spans when `close`.
#[derive(Debug, Clone)]
pub struct TailPart<'a> {
    /// The brush.
    pub law: BrushParams,
    /// The stroke as it would be committed now.
    pub ctx: StrokeCtx<'a>,
    /// Where the walk stands before `segments`.
    pub walker: SpineWalker,
    /// The segments to draw.
    pub segments: Range<usize>,
    /// Whether to draw the closing spans after them.
    pub close: bool,
}

/// Draws the provisional end of a stroke being drawn (its parts: a stroke and its mirror
/// image, with the same brush) into a tail on a canvas of `width` × `height`; `None` when
/// there is nothing to show.
///
/// With the live state `scratch` (Solid, Shaded and Graphite strokes), the tail starts as a
/// copy of it, so the spans skip the pixels already at their final value (a wide brush's end
/// mostly lies on its body) and the tail already holds the merged state (merging it again
/// changes nothing: the maximum). A Graphite tail must start so: it continues the live state
/// (the pencil's passes depend on what the stroke drew before), and replaces it where it
/// lies ([`merge_tail`]).
pub fn draw_tail(
    parts: &[TailPart<'_>],
    scratch: Option<&Pixmap>,
    width: u32,
    height: u32,
) -> Option<LiveTail> {
    let mode = parts.first()?.law.mode();
    let mut walked = Vec::with_capacity(parts.len());
    for part in parts {
        let mut walker = part.walker;
        let mut spans = Vec::new();
        for i in part.segments.clone() {
            walker.segment(part.law, &part.ctx, i, &mut |s| spans.push(s));
        }
        if part.close {
            walker.close(part.law, &part.ctx, &mut |s| spans.push(s));
        }
        walked.push(spans);
    }
    let rect = walked
        .iter()
        .filter_map(|spans| spans_bounds(spans, mode))
        .reduce(PixelRect::union)?
        .clamp(width, height)?;
    let base = scratch
        .filter(|s| mode != Mode::Deposit && (s.width(), s.height()) == (width, height))
        .and_then(|s| {
            s.clone_rect(tiny_skia::IntRect::from_xywh(
                rect.x0,
                rect.y0,
                rect.width(),
                rect.height(),
            )?)
        });
    let mut pixmap = match base {
        Some(p) => p,
        None => Pixmap::new(rect.width(), rect.height())?,
    };
    for (part, spans) in parts.iter().zip(&walked) {
        coverage::stamp(
            &mut pixmap,
            spans,
            part.law,
            &StampCtx::of(&part.ctx),
            Grid::canvas((rect.x0, rect.y0)),
        );
    }
    Some(LiveTail { pixmap, rect, mode })
}

/// Combines `rect` of the live state with `tail` (where they overlap) into a state of
/// `rect`'s size, by the tail's mode (a Graphite tail, the live state continued, replaces it).
pub fn merge_tail(scratch: &Pixmap, rect: PixelRect, tail: &LiveTail) -> Option<Pixmap> {
    let r = tiny_skia::IntRect::from_xywh(rect.x0, rect.y0, rect.width(), rect.height())?;
    let mut out = scratch.clone_rect(r)?;
    coverage::merge(&mut out, rect, &tail.pixmap, tail.rect, tail.mode);
    Some(out)
}

/// The rows of 16 canvas pixels the change boxes come in.
const BAND: i32 = 16;
/// The pixels of a row two tails are compared by at once (see [`tail_change`]).
const COMPARE_BLOCK: i32 = 16;

/// Collects changed pixels into one box per band of [`BAND`] rows.
struct Bands {
    out: Vec<PixelRect>,
    band: i32,
    x0: i32,
    x1: i32,
}

impl Bands {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            band: i32::MIN,
            x0: i32::MAX,
            x1: i32::MIN,
        }
    }

    fn flush(&mut self) {
        if self.x0 < self.x1 {
            self.out.push(PixelRect {
                x0: self.x0,
                y0: self.band * BAND,
                x1: self.x1,
                y1: (self.band + 1) * BAND,
            });
        }
        (self.x0, self.x1) = (i32::MAX, i32::MIN);
    }

    /// Row `y` changed over columns `x0..x1`.
    fn row(&mut self, y: i32, x0: i32, x1: i32) {
        let band = y.div_euclid(BAND);
        if band != self.band {
            self.flush();
            self.band = band;
        }
        if x0 < x1 {
            (self.x0, self.x1) = (self.x0.min(x0), self.x1.max(x1));
        }
    }

    /// The boxes, each clipped to `area`.
    fn done(mut self, area: PixelRect) -> Vec<PixelRect> {
        self.flush();
        self.out
            .into_iter()
            .filter_map(|r| r.intersect(area))
            .collect()
    }
}

/// Row `y` of a tail's state over columns `x0..x1` (canvas pixels): its bytes, and the columns
/// they cover (empty off the tail).
fn tail_row(t: Option<&LiveTail>, y: i32, x0: i32, x1: i32) -> (&[u8], i32, i32) {
    match t {
        Some(t) if y >= t.rect.y0 && y < t.rect.y1 => {
            let (a, b) = (x0.max(t.rect.x0), x1.min(t.rect.x1));
            if a >= b {
                return (&[], 0, 0);
            }
            let w = t.pixmap.width() as usize;
            let o = ((y - t.rect.y0) as usize * w + (a - t.rect.x0) as usize) * 4;
            (&t.pixmap.data()[o..o + (b - a) as usize * 4], a, b)
        }
        _ => (&[], 0, 0),
    }
}

/// Where the merged live state (`scratch` with a provisional tail over it) differs between the
/// tails `old` and `new`: boxes of the changed pixels, one per band of 16 rows (canvas pixels),
/// so the display is composited again only where the stroke changed (a wide brush's tail moves
/// a little at each input and mostly lies on its body).
pub fn tail_change(
    scratch: &Pixmap,
    old: Option<&LiveTail>,
    new: Option<&LiveTail>,
) -> Vec<PixelRect> {
    let Some(area) = [old, new]
        .into_iter()
        .flatten()
        .map(|t| t.rect)
        .reduce(PixelRect::union)
    else {
        return Vec::new();
    };
    let mode = old.or(new).map_or(Mode::Solid, |t| t.mode);
    if mode == Mode::Graphite {
        return graphite_tail_change(scratch, old, new, area);
    }
    let sw = scratch.width() as usize;
    let sd = scratch.data();
    let mut bands = Bands::new();
    for y in area.y0..area.y1 {
        let (ob, o0, o1) = tail_row(old, y, area.x0, area.x1);
        let (nb, n0, n1) = tail_row(new, y, area.x0, area.x1);
        let px = |b: &[u8], b0: i32, b1: i32, x: i32| -> [u8; 4] {
            if x >= b0 && x < b1 {
                let i = (x - b0) as usize * 4;
                [b[i], b[i + 1], b[i + 2], b[i + 3]]
            } else {
                [0; 4]
            }
        };
        let row = y as usize * sw * 4;
        let (mut c0, mut c1) = (i32::MAX, i32::MIN);
        let mut check = |x: i32| {
            let (a, b) = (px(ob, o0, o1, x), px(nb, n0, n1, x));
            let differs = match mode {
                // Handled by `graphite_tail_change`; bytes that differ may.
                Mode::Deposit | Mode::Graphite => a != b,
                Mode::Solid | Mode::Shaded => {
                    a[3] != b[3] && {
                        let s = sd[row + x as usize * 4 + 3];
                        a[3].max(s) != b[3].max(s)
                    }
                }
            };
            if differs {
                (c0, c1) = (c0.min(x), c1.max(x + 1));
            }
        };
        // Only the columns either tail covers can differ.
        let (lo, hi) = match (o0 < o1, n0 < n1) {
            (true, true) => (o0.min(n0), o1.max(n1)),
            (true, false) => (o0, o1),
            (false, true) => (n0, n1),
            (false, false) => (0, 0),
        };
        // Where both cover the row, their bytes are compared a block at a time and pixel by
        // pixel only around the blocks that differ (a wide brush's body is the same in both).
        let (m0, m1) = (o0.max(n0), o1.min(n1));
        if o0 < o1 && n0 < n1 && m0 < m1 {
            for x in lo..m0 {
                check(x);
            }
            let mut x = m0;
            while x < m1 {
                let e = (x + COMPARE_BLOCK).min(m1);
                let a = &ob[(x - o0) as usize * 4..(e - o0) as usize * 4];
                let b = &nb[(x - n0) as usize * 4..(e - n0) as usize * 4];
                if a != b {
                    for xx in x..e {
                        check(xx);
                    }
                }
                x = e;
            }
            for x in m1..hi {
                check(x);
            }
        } else {
            for x in lo..hi {
                check(x);
            }
        }
        bands.row(y, c0, c1);
    }
    bands.done(area)
}

/// [`tail_change`] for the pencil's passes: the merged state is a tail's own where it lies
/// (it continues the live state) and the live state elsewhere, and a pixel changes where the
/// value it resolves to does.
fn graphite_tail_change(
    scratch: &Pixmap,
    old: Option<&LiveTail>,
    new: Option<&LiveTail>,
    area: PixelRect,
) -> Vec<PixelRect> {
    let sw = scratch.width() as usize;
    let sd = scratch.data();
    let mut bands = Bands::new();
    for y in area.y0..area.y1 {
        let (ob, o0, o1) = tail_row(old, y, area.x0, area.x1);
        let (nb, n0, n1) = tail_row(new, y, area.x0, area.x1);
        let row = y as usize * sw * 4;
        let value = |b: &[u8], b0: i32, b1: i32, x: i32| {
            let px = if x >= b0 && x < b1 {
                let i = (x - b0) as usize * 4;
                &b[i..i + 4]
            } else {
                let i = row + x as usize * 4;
                &sd[i..i + 4]
            };
            coverage::over(px[0], px[1])
        };
        let (mut c0, mut c1) = (i32::MAX, i32::MIN);
        for x in area.x0..area.x1 {
            if value(ob, o0, o1, x) != value(nb, n0, n1, x) {
                (c0, c1) = (c0.min(x), c1.max(x + 1));
            }
        }
        bands.row(y, c0, c1);
    }
    bands.done(area)
}

/// Where the merged live state changed after `rect` of the live state `scratch` was stamped
/// into, under the provisional `tail` (canvas pixels, boxes per band of 16 rows). A Solid or
/// Shaded pixel the tail already holds at or above its new value shows no change (the tail drew
/// the segment before it was drawn for good); a deposit adds up, so all of `rect` changes; and
/// a Graphite tail replaces the live state where it lies (it drew the segment as the
/// continuation of the state before it), so only the part of `rect` outside it changes.
pub fn live_change(scratch: &Pixmap, tail: Option<&LiveTail>, rect: PixelRect) -> Vec<PixelRect> {
    if let Some(t) = tail.filter(|t| t.mode == Mode::Graphite) {
        return outside(rect, t.rect);
    }
    let Some(t) = tail.filter(|t| t.mode != Mode::Deposit) else {
        return vec![rect];
    };
    let sw = scratch.width() as usize;
    let sd = scratch.data();
    let mut bands = Bands::new();
    for y in rect.y0..rect.y1 {
        let (tb, t0, t1) = tail_row(Some(t), y, rect.x0, rect.x1);
        let row = y as usize * sw * 4;
        let (mut c0, mut c1) = (i32::MAX, i32::MIN);
        for x in rect.x0..rect.x1 {
            let s = sd[row + x as usize * 4 + 3];
            let held = if x >= t0 && x < t1 {
                tb[(x - t0) as usize * 4 + 3]
            } else {
                0
            };
            if s > held {
                (c0, c1) = (c0.min(x), c1.max(x + 1));
            }
        }
        bands.row(y, c0, c1);
    }
    bands.done(rect)
}

/// The parts of `rect` outside `hole`: up to four rectangles (above, below, left, right).
fn outside(rect: PixelRect, hole: PixelRect) -> Vec<PixelRect> {
    let Some(h) = rect.intersect(hole) else {
        return vec![rect];
    };
    [
        PixelRect { y1: h.y0, ..rect },
        PixelRect { y0: h.y1, ..rect },
        PixelRect {
            x1: h.x0,
            y0: h.y0,
            y1: h.y1,
            ..rect
        },
        PixelRect {
            x0: h.x1,
            y0: h.y0,
            y1: h.y1,
            ..rect
        },
    ]
    .into_iter()
    .filter(|r| r.x0 < r.x1 && r.y0 < r.y1)
    .collect()
}

/// How the stroke being drawn is composited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveStyle {
    /// The stroke opacity.
    pub opacity: f32,
    /// `destination-out` (the eraser) instead of source-over.
    pub eraser: bool,
    /// The stroke's colour.
    pub color: Rgb8,
    /// How its state combines and resolves.
    pub mode: Mode,
}

/// Composites `rect` of the live state over `dst` (canvas pixels) with the stroke opacity
/// (`destination-out` for the eraser), with the provisional `tail` merged in where it
/// overlaps: resolved and blended exactly as the commit ([`render_stroke`]) does over the same
/// destination pixels.
pub fn composite_live(
    dst: &mut Pixmap,
    scratch: &Pixmap,
    tail: Option<&LiveTail>,
    rect: PixelRect,
    style: LiveStyle,
) {
    let part = match tail {
        Some(t) => merge_tail(scratch, rect, t),
        None => tiny_skia::IntRect::from_xywh(rect.x0, rect.y0, rect.width(), rect.height())
            .and_then(|r| scratch.clone_rect(r)),
    };
    let Some(part) = part else {
        return;
    };
    finish_state(
        dst,
        part,
        (rect.x0, rect.y0),
        style.mode,
        style.color,
        Grid::canvas((0, 0)),
        paint_of(style.opacity, style.eraser),
    );
}

/// Blends `color` at alpha `a` (0 to 1) over one premultiplied pixel (source-over).
fn blend_px(px: &mut [u8], color: Rgb8, a: f32) {
    let inv = 1.0 - a;
    let blend = |src: u8, dst: u8| (f32::from(src) * a + f32::from(dst) * inv).round() as u8;
    px[0] = blend(color.r, px[0]);
    px[1] = blend(color.g, px[1]);
    px[2] = blend(color.b, px[2]);
    px[3] = (a * 255.0 + f32::from(px[3]) * inv).round().min(255.0) as u8;
}

/// Paints a fill region onto `target` (canvas pixels) with `color` at `opacity`.
pub fn render_fill(target: &mut Pixmap, fill: &FillRegion, color: Rgb8, opacity: f32) {
    let a = opacity.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let (w, h) = (target.width(), target.height());
    let stride = w as usize * 4;
    let data = target.data_mut();
    for (y, x0, x1) in fill.spans() {
        if y >= h {
            break;
        }
        let x1 = x1.min(w);
        if x0 >= x1 {
            continue;
        }
        let row = y as usize * stride;
        for px in data[row + x0 as usize * 4..row + x1 as usize * 4]
            .as_chunks_mut::<4>()
            .0
        {
            blend_px(px, color, a);
        }
    }
}

/// Paints a fill region onto `target` drawn at `scale` (a thumbnail below 1, an export at 1
/// or 2): each canvas pixel covers `scale` × `scale` target pixels, and partly covered target
/// pixels are blended by their coverage.
pub fn render_fill_scaled(
    target: &mut Pixmap,
    fill: &FillRegion,
    color: Rgb8,
    opacity: f32,
    scale: f32,
) {
    if (scale - 1.0).abs() < f32::EPSILON {
        render_fill(target, fill, color, opacity);
        return;
    }
    let a = opacity.clamp(0.0, 1.0);
    if a <= 0.0 || scale <= 0.0 {
        return;
    }
    let (tw, th) = (i64::from(target.width()), i64::from(target.height()));
    // The coverage of the target pixels under the region's bounding box.
    let bx0 = ((fill.x as f32 * scale).floor() as i64).clamp(0, tw);
    let by0 = ((fill.y as f32 * scale).floor() as i64).clamp(0, th);
    let bx1 = (((fill.x + fill.width) as f32 * scale).ceil() as i64).clamp(0, tw);
    let by1 = (((fill.y + fill.height) as f32 * scale).ceil() as i64).clamp(0, th);
    let (cw, ch) = ((bx1 - bx0).max(0) as usize, (by1 - by0).max(0) as usize);
    if cw == 0 || ch == 0 {
        return;
    }
    let mut cov = vec![0.0f32; cw * ch];
    for (y, x0, x1) in fill.spans() {
        let (top, bottom) = (y as f32 * scale, (y + 1) as f32 * scale);
        let (left, right) = (x0 as f32 * scale, x1 as f32 * scale);
        let r0 = (top.floor() as i64).max(by0);
        let r1 = (bottom.ceil() as i64).min(by1);
        let c0 = (left.floor() as i64).max(bx0);
        let c1 = (right.ceil() as i64).min(bx1);
        for r in r0..r1 {
            let v = bottom.min((r + 1) as f32) - top.max(r as f32);
            if v <= 0.0 {
                continue;
            }
            let base = (r - by0) as usize * cw;
            for c in c0..c1 {
                let hz = right.min((c + 1) as f32) - left.max(c as f32);
                if hz > 0.0 {
                    cov[base + (c - bx0) as usize] += v * hz;
                }
            }
        }
    }
    let stride = tw as usize * 4;
    let data = target.data_mut();
    for (i, c) in cov.iter().enumerate() {
        if *c <= 0.0 {
            continue;
        }
        let (r, col) = (i / cw, i % cw);
        let at = (by0 as usize + r) * stride + (bx0 as usize + col) * 4;
        blend_px(&mut data[at..at + 4], color, a * c.min(1.0));
    }
}

/// Paints a fill region into `target` (see [`Grid`]: a render magnified past canvas
/// resolution): the region's canvas-pixel mask magnified bilinearly, so its edges are soft
/// rather than stair-stepped.
pub fn render_fill_view(
    target: &mut Pixmap,
    fill: &FillRegion,
    color: Rgb8,
    opacity: f32,
    grid: Grid,
) {
    let a = opacity.clamp(0.0, 1.0);
    if a <= 0.0 || grid.scale <= 0.0 || fill.width == 0 || fill.height == 0 {
        return;
    }
    let s = grid.scale;
    let (tw, th) = (target.width() as i32, target.height() as i32);
    // The canvas pixels the target sees (one more on each side for the filtering), within the
    // region's box.
    let canvas = |v: i32| v as f32 / s;
    let cx0 = ((canvas(grid.offset.0)).floor() as i64 - 1).max(i64::from(fill.x));
    let cy0 = ((canvas(grid.offset.1)).floor() as i64 - 1).max(i64::from(fill.y));
    let cx1 = ((canvas(grid.offset.0 + tw)).ceil() as i64 + 1).min(i64::from(fill.x + fill.width));
    let cy1 = ((canvas(grid.offset.1 + th)).ceil() as i64 + 1).min(i64::from(fill.y + fill.height));
    if cx0 >= cx1 || cy0 >= cy1 {
        return;
    }
    let (mw, mh) = ((cx1 - cx0) as usize, (cy1 - cy0) as usize);
    let mut mask = vec![0.0f32; mw * mh];
    for (y, x0, x1) in fill.spans() {
        let y = i64::from(y);
        if y < cy0 {
            continue;
        }
        if y >= cy1 {
            break;
        }
        let (a0, a1) = (i64::from(x0).max(cx0), i64::from(x1).min(cx1));
        let row = (y - cy0) as usize * mw;
        for x in a0..a1 {
            mask[row + (x - cx0) as usize] = 1.0;
        }
    }
    let at = |x: i64, y: i64| {
        if x < cx0 || y < cy0 || x >= cx1 || y >= cy1 {
            0.0
        } else {
            mask[(y - cy0) as usize * mw + (x - cx0) as usize]
        }
    };
    // The target pixels over the mask.
    let px0 = (((cx0 as f32 - 0.5) * s).floor() as i32 - grid.offset.0).max(0);
    let py0 = (((cy0 as f32 - 0.5) * s).floor() as i32 - grid.offset.1).max(0);
    let px1 = (((cx1 as f32 + 0.5) * s).ceil() as i32 - grid.offset.0).min(tw);
    let py1 = (((cy1 as f32 + 0.5) * s).ceil() as i32 - grid.offset.1).min(th);
    let inv = 1.0 / s;
    let stride = tw as usize * 4;
    let data = target.data_mut();
    for y in py0..py1 {
        let v = ((y + grid.offset.1) as f32 + 0.5) * inv - 0.5;
        let (fy, ry) = (v.floor(), v - v.floor());
        let my = fy as i64;
        for x in px0..px1 {
            let u = ((x + grid.offset.0) as f32 + 0.5) * inv - 0.5;
            let (fx, rx) = (u.floor(), u - u.floor());
            let mx = fx as i64;
            let top = at(mx, my) + (at(mx + 1, my) - at(mx, my)) * rx;
            let bottom = at(mx, my + 1) + (at(mx + 1, my + 1) - at(mx, my + 1)) * rx;
            let c = top + (bottom - top) * ry;
            if c > 0.0 {
                let i = y as usize * stride + x as usize * 4;
                blend_px(&mut data[i..i + 4], color, a * c.min(1.0));
            }
        }
    }
}

/// Copies `rect` of `src` into `dst` (both the same size).
pub fn copy_rect(dst: &mut Pixmap, src: &Pixmap, rect: PixelRect) {
    let stride = src.width() as usize * 4;
    let (x0, x1) = (rect.x0 as usize * 4, rect.x1 as usize * 4);
    let s = src.data();
    let d = dst.data_mut();
    for y in rect.y0 as usize..rect.y1 as usize {
        let row = y * stride;
        d[row + x0..row + x1].copy_from_slice(&s[row + x0..row + x1]);
    }
}

/// Clears `rect` of `dst` to transparent.
pub fn clear_rect(dst: &mut Pixmap, rect: PixelRect) {
    let stride = dst.width() as usize * 4;
    let (x0, x1) = (rect.x0 as usize * 4, rect.x1 as usize * 4);
    let d = dst.data_mut();
    for y in rect.y0 as usize..rect.y1 as usize {
        let row = y * stride;
        d[row + x0..row + x1].fill(0);
    }
}

/// The un-premultiplied colour of a pixel.
pub fn pixel_rgba(p: &Pixmap, x: u32, y: u32) -> Option<[u8; 4]> {
    let c = p.pixel(x, y)?.demultiply();
    Some([c.red(), c.green(), c.blue(), c.alpha()])
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "test data"
)]
mod tests {
    use super::*;
    use crate::model::{Dynamics, Engine, PressureDrives, StrokePoint};
    use crate::probe::{self, alpha};

    fn line(brush: BrushKind, size: f32, opacity: f32) -> Stroke {
        Stroke {
            brush,
            color: Rgb8::new(200, 0, 0),
            size,
            opacity,
            points: (0..=10)
                .map(|i| StrokePoint::new(10.0 + i as f32 * 8.0, 50.0, 1.0))
                .collect(),
            fill: None,
            dynamics: None,
        }
    }

    fn dynamics(pressure: PressureDrives, tilt: bool, engine: Engine, taper: bool) -> Dynamics {
        Dynamics {
            pressure,
            tilt,
            engine,
            taper,
            taper_length: crate::model::TaperLength::DEFAULT,
        }
    }

    fn coverage_at(p: &Pixmap, x: u32, y: u32) -> u8 {
        p.pixel(x, y).unwrap().alpha()
    }

    #[test]
    fn solid_strokes_are_flat_and_the_eraser_removes() {
        let mut p = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut p, &line(BrushKind::Marker, 12.0, 0.5));
        // A marker at 50 % stays at 50 % everywhere along it.
        for x in [20, 37, 50, 71] {
            let a = coverage_at(&p, x, 50);
            assert!((i32::from(a) - 128).abs() <= 1, "{a}");
        }
        render_stroke(&mut p, &line(BrushKind::Eraser, 20.0, 1.0));
        assert_eq!(p.pixel(50, 50).unwrap().alpha(), 0);
    }

    #[test]
    fn a_single_point_leaves_a_round_dot() {
        let s = Stroke {
            points: vec![StrokePoint::new(20.0, 20.0, 1.0)],
            ..line(BrushKind::Ink, 8.0, 1.0)
        };
        let mut p = Pixmap::new(40, 40).unwrap();
        render_stroke(&mut p, &s);
        assert_eq!(p.pixel(20, 20).unwrap().alpha(), 255);
        assert_eq!(p.pixel(30, 20).unwrap().alpha(), 0);
        // Its area is the disc's (radius 4).
        let ink: f32 = (0..40).map(|x| probe::column_ink(&p, x, 0, 40)).sum();
        assert!(
            (ink - std::f32::consts::PI * 16.0).abs() < 0.01 * ink,
            "{ink}"
        );
    }

    #[test]
    fn rects_clamp_and_union() {
        let a = PixelRect {
            x0: -5,
            y0: 2,
            x1: 10,
            y1: 8,
        };
        let b = PixelRect {
            x0: 3,
            y0: -1,
            x1: 20,
            y1: 4,
        };
        assert_eq!(
            a.union(b),
            PixelRect {
                x0: -5,
                y0: -1,
                x1: 20,
                y1: 8
            }
        );
        assert_eq!(
            a.clamp(8, 8),
            Some(PixelRect {
                x0: 0,
                y0: 2,
                x1: 8,
                y1: 8
            })
        );
        assert_eq!(a.clamp(0, 8), None);
    }

    #[test]
    fn pressure_drives_size_opacity_or_both() {
        let size = BrushParams::new(BrushKind::Ink, 10.0);
        assert!(size.radius(0.2) < size.radius(1.0));
        assert_eq!(size.tone(0.2), 1.0);
        let opacity = size.with_dynamics(dynamics(
            PressureDrives::Opacity,
            false,
            Engine::Classic,
            false,
        ));
        assert_eq!(opacity.radius(0.2), opacity.radius(1.0));
        assert!(opacity.tone(0.2) < opacity.tone(1.0));
        let both = size.with_dynamics(dynamics(
            PressureDrives::Both,
            false,
            Engine::Classic,
            false,
        ));
        assert!(both.radius(0.2) < both.radius(1.0));
        assert!(both.tone(0.2) < both.tone(1.0));
    }

    // ---------------------------------------------------------------- geometry

    fn tapered_ink(from: f32, to: f32, step: f32, y: f32) -> Stroke {
        let n = ((to - from) / step).round() as usize;
        let pts: Vec<(f32, f32, f32)> = (0..=n).map(|i| (from + i as f32 * step, y, 1.0)).collect();
        probe::stroke_from(
            &pts,
            BrushKind::Ink,
            8.0,
            dynamics(PressureDrives::Size, false, Engine::V3, true),
        )
    }

    #[test]
    fn a_tapered_stroke_ends_in_points() {
        let s = tapered_ink(20.0, 220.0, 4.0, 50.5);
        let p = probe::render(&s, 240, 100, 1.0);
        let body = probe::column_ink(&p, 120, 0, 100);
        assert!((body - 8.0).abs() < 0.02, "{body}");
        // Within the last canvas pixel, and one canvas pixel before it.
        for (x, most) in [(219, 0.10), (218, 0.30), (20, 0.10), (21, 0.30)] {
            let w = probe::column_ink(&p, x, 0, 100);
            assert!(w <= most * body, "column {x}: {w} of {body}");
        }
        // The caps are the same at both ends: the stroke is its own mirror image.
        assert!(probe::mirror_diff(&p, &p) <= 1.0 / 255.0 + 1e-6);
        // A short stroke keeps its body: each taper takes at most 30 % of it.
        let short = tapered_ink(60.0, 72.0, 2.0, 50.5);
        let p = probe::render(&short, 120, 100, 1.0);
        let mid = probe::column_ink(&p, 65, 0, 100);
        assert!((mid - 8.0).abs() < 0.05, "{mid}");
        let near_end = probe::column_ink(&p, 63, 0, 100);
        assert!((near_end - 8.0).abs() < 0.05, "{near_end}");
    }

    /// A tapered ink stroke of 8 px along row `y` from `from` to `to` (a point every `step`
    /// pixels), its ends tapered over `sizes` brush sizes.
    fn tapered_ink_of(sizes: f32, from: f32, to: f32, step: f32, y: f32) -> Stroke {
        let mut s = tapered_ink(from, to, step, y);
        if let Some(d) = s.dynamics.as_mut() {
            d.taper_length = crate::model::TaperLength::from_sizes(sizes).unwrap();
        }
        s
    }

    #[test]
    fn a_taper_is_as_long_as_its_length_says_and_ends_in_a_point() {
        // 1, 2.5 and 8 sizes of an 8 px pen: 8, 20 and 64 canvas pixels, on a stroke of 400.
        for (sizes, long) in [(1.0f32, 8.0f32), (2.5, 20.0), (8.0, 64.0)] {
            let s = tapered_ink_of(sizes, 20.0, 420.0, 4.0, 50.5);
            let p = probe::render(&s, 440, 100, 1.0);
            let body = probe::column_ink(&p, 220, 0, 100);
            assert!((body - 8.0).abs() < 0.02, "{sizes} sizes: {body}");
            // The tip is a point: the first column holds a sliver of the body's ink (the most of
            // it on the steepest taper).
            let tip = probe::column_ink(&p, 20, 0, 100);
            assert!(tip <= 0.3 * body, "{sizes} sizes: tip {tip}");
            assert!(tip < probe::column_ink(&p, 21, 0, 100));
            // Each column is the taper's share of the body at its distance from the tip, as
            // far as the length says. A taper of 2.5 sizes or more follows it closely; the
            // steepest one (1 size: its radius grows nearly as fast as it advances) is a
            // little fuller, the envelope of the circles swept along it.
            for x in 20..(20.0 + long) as i32 + 4 {
                let at = (x as f32 + 0.5 - 20.0) / long;
                let want = body * crate::feel::ease(at);
                let got = probe::column_ink(&p, x, 0, 100);
                let fuller = body * crate::feel::ease(at + 0.1);
                let fits = if sizes >= 2.5 {
                    (got - want).abs() <= 0.03 * body
                } else {
                    got >= want - 0.03 * body && got <= fuller + 0.03 * body
                };
                assert!(
                    fits,
                    "{sizes} sizes, column {x}: {got} of {body}, wanted {want}"
                );
            }
            let reached = probe::column_ink(&p, 20 + long as i32 + 1, 0, 100);
            assert!(reached >= 0.99 * body, "{sizes} sizes: {reached}");
            // Both ends alike.
            assert!(probe::mirror_diff(&p, &p) <= 1.0 / 255.0 + 1e-6);
        }
        // A longer taper is thinner at the same distance from the tip.
        let width_at = |sizes: f32, x: i32| {
            let s = tapered_ink_of(sizes, 20.0, 420.0, 4.0, 50.5);
            probe::column_ink(&probe::render(&s, 440, 100, 1.0), x, 0, 100)
        };
        for x in [24, 28, 36] {
            assert!(width_at(1.0, x) > width_at(2.5, x), "column {x}");
            assert!(width_at(2.5, x) > width_at(8.0, x), "column {x}");
        }
    }

    #[test]
    fn a_short_stroke_keeps_its_body_under_the_longest_taper() {
        // A 60 px stroke under an 8-size taper (64 px): each end takes 30 %, 18 px.
        let s = tapered_ink_of(8.0, 60.0, 120.0, 2.0, 50.5);
        let p = probe::render(&s, 180, 100, 1.0);
        for x in [78, 85, 90, 95, 102] {
            let w = probe::column_ink(&p, x, 0, 100);
            assert!((w - 8.0).abs() < 0.05, "column {x}: {w}");
        }
        assert!(probe::column_ink(&p, 60, 0, 100) < 1.0);
        // A 12 px stroke: the same.
        let short = tapered_ink_of(8.0, 60.0, 72.0, 2.0, 50.5);
        let p = probe::render(&short, 120, 100, 1.0);
        for x in [64, 65, 66, 67] {
            let w = probe::column_ink(&p, x, 0, 100);
            assert!((w - 8.0).abs() < 0.05, "column {x}: {w}");
        }
        // At the default length it renders as before (see `tests/taper_default.rs`): the
        // length 2.5 of a stroke is the stroke without the key.
        let plain = tapered_ink(60.0, 72.0, 2.0, 50.5);
        let at_default = tapered_ink_of(2.5, 60.0, 72.0, 2.0, 50.5);
        assert_eq!(plain, at_default);
    }

    // ---------------------------------------------------------------- self-overlap

    /// `stroke` against the brute-force reference: no holes inside, within 3/255 away from
    /// the outline and 0.12 near it.
    fn against_reference(stroke: &Stroke, w: u32, h: u32) -> (f32, usize) {
        let spans = outline::spans(stroke, 1.0);
        let mode = BrushParams::of(stroke).mode();
        let reference = probe::reference(&spans, mode, w, h);
        let mut state = Pixmap::new(w, h).unwrap();
        coverage::stamp(
            &mut state,
            &spans,
            BrushParams::of(stroke),
            &StampCtx::open(0.0),
            Grid::canvas((0, 0)),
        );
        let r = |x: i32, y: i32| {
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                0.0
            } else {
                reference[y as usize * w as usize + x as usize]
            }
        };
        let top = reference.iter().copied().fold(0.0, f32::max);
        let (mut near_worst, mut far_worst, mut conflated) = (0.0f32, 0.0f32, 0usize);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let got = alpha(&state, x, y);
                let want = r(x, y);
                // Within a pixel of the outline: a neighbour is not fully inside or outside.
                let near = (-1..=1).any(|dy| {
                    (-1..=1).any(|dx| {
                        let v = r(x + dx, y + dy);
                        v > 1e-4 && v < top - 1e-4
                    })
                }) || (want > 1e-4 && want < top - 1e-4);
                let d = (got - want).abs();
                if near {
                    near_worst = near_worst.max(d);
                    if d > 0.12 {
                        conflated += 1;
                    }
                } else {
                    far_worst = far_worst.max(d);
                }
            }
        }
        // Inside and away from the outline: the reference's pixels.
        assert!(far_worst <= 3.0 / 255.0, "{far_worst}");
        // Near it, within 0.12, but for a few pixels where two edges of the outline meet
        // inside one pixel (a concave corner): each pixel keeps the larger of the two
        // coverages, which is less than their union's.
        assert!(
            near_worst <= 0.25 && conflated <= 4,
            "{near_worst}, {conflated} pixels"
        );
        (near_worst, conflated)
    }

    fn overlap_shapes() -> Vec<Vec<(f32, f32)>> {
        // A hairpin: one sample turns 180°, coming back 1 px off.
        let mut hairpin: Vec<(f32, f32)> =
            (0..=10).map(|i| (10.0 + i as f32 * 6.0, 30.0)).collect();
        hairpin.extend((0..=10).map(|i| (70.0 - i as f32 * 6.0, 31.0)));
        // A figure eight.
        let eight = (0..=48)
            .map(|i| {
                let t = i as f32 / 48.0 * std::f32::consts::TAU;
                (45.0 + 28.0 * t.sin(), 30.0 + 14.0 * (2.0 * t).sin())
            })
            .collect();
        // A tight curl: a spiral whose turns are narrower than the stroke.
        let curl = (0..=40)
            .map(|i| {
                let t = i as f32 / 40.0 * 3.0 * std::f32::consts::TAU;
                let r = 2.0 + 1.2 * t;
                (45.0 + r * t.cos(), 30.0 + r * t.sin())
            })
            .collect();
        vec![hairpin, eight, curl]
    }

    #[test]
    fn a_stroke_over_itself_has_no_holes_or_seams() {
        for pts in overlap_shapes() {
            for (brush, drives, p) in [
                (BrushKind::Ink, PressureDrives::Size, 1.0),
                (BrushKind::Marker, PressureDrives::Opacity, 0.6),
            ] {
                let points: Vec<(f32, f32, f32)> = pts.iter().map(|(x, y)| (*x, *y, p)).collect();
                let s = probe::stroke_from(
                    &points,
                    brush,
                    12.0,
                    dynamics(drives, false, Engine::V3, false),
                );
                let (near, n) = against_reference(&s, 96, 64);
                eprintln!("{brush:?}: near the outline {near}, {n} pixels over 0.12");
            }
        }
    }

    /// Strokes whose radius changes faster than the pen moves (a press or a lift while the pen
    /// hardly moves): a pressure step across 0.4 px, a pressure ripple with a 4 px period, a
    /// quick press at a standstill, and a dip while slowing.
    fn fast_radius_shapes() -> Vec<Vec<(f32, f32, f32)>> {
        let mut out = Vec::new();
        // A step: light, then full pressure 0.4 px further.
        let mut step: Vec<(f32, f32, f32)> = (0..10)
            .map(|i| (10.0 + i as f32 * 3.0, 30.0, 0.15))
            .collect();
        step.push((37.4, 30.0, 1.0));
        step.extend((1..10).map(|i| (37.4 + i as f32 * 3.0, 30.0, 1.0)));
        out.push(step);
        // A ripple: a sample every 0.5 px.
        out.push(
            (0..140)
                .map(|i| {
                    let x = 12.0 + i as f32 * 0.5;
                    (
                        x,
                        32.0,
                        0.6 + 0.38 * (x * std::f32::consts::TAU / 4.0).sin(),
                    )
                })
                .collect(),
        );
        // A quick press while the pen stands still, then a lift while it stands still again.
        let mut press: Vec<(f32, f32, f32)> = (0..12)
            .map(|i| (20.0 + i as f32 * 0.03, 30.0, 0.1 + 0.08 * i as f32))
            .collect();
        press.extend((1..14).map(|i| (20.33 + i as f32 * 3.0, 30.0 + i as f32 * 0.4, 1.0)));
        press.extend((1..12).map(|i| (59.33 + i as f32 * 0.03, 35.2, 1.0 - 0.08 * i as f32)));
        out.push(press);
        // A dip while slowing down.
        let mut dip = Vec::new();
        let mut x = 10.0f32;
        for i in 0..40 {
            let v = (3.0 - i as f32 * 0.07).max(0.25);
            x += v;
            let p = if (20..26).contains(&i) { 0.25 } else { 0.9 };
            dip.push((x, 30.0, p));
        }
        out.push(dip);
        out
    }

    /// A Shaded stroke covers exactly what the same stroke drawn Solid covers, however fast its
    /// radius changes: tilt shading on (Shaded) at no tilt (tone 1) against tilt shading off.
    #[test]
    fn a_shaded_stroke_covers_what_the_solid_one_does_however_fast_its_radius_changes() {
        for (k, pts) in fast_radius_shapes().into_iter().enumerate() {
            for (brush, size) in [(BrushKind::Ink, 12.0), (BrushKind::Marker, 30.0)] {
                let solid = probe::stroke_from(
                    &pts,
                    brush,
                    size,
                    dynamics(PressureDrives::Size, false, Engine::V3, false),
                );
                let shaded = Stroke {
                    dynamics: Some(dynamics(PressureDrives::Size, true, Engine::V3, false)),
                    ..solid.clone()
                };
                assert_eq!(BrushParams::of(&shaded).mode(), Mode::Shaded);
                let (a, b) = (
                    probe::render(&solid, 120, 70, 2.0),
                    probe::render(&shaded, 120, 70, 2.0),
                );
                let diff = probe::max_diff(&a, &b);
                assert!(
                    diff <= 3.0 / 255.0,
                    "shape {k}, {brush:?}: {}",
                    diff * 255.0
                );
            }
        }
    }

    #[test]
    fn a_stroke_does_not_darken_where_it_crosses_itself() {
        // Solid: a loop crossing itself at (50, 50), at half opacity.
        let pts = [
            (20.0, 50.0, 0.5),
            (80.0, 50.0, 0.5),
            (80.0, 20.0, 0.5),
            (50.0, 20.0, 0.5),
            (50.0, 80.0, 0.5),
        ];
        let mut s = probe::stroke_from(
            &pts,
            BrushKind::Marker,
            12.0,
            Dynamics::default_for(BrushKind::Marker),
        );
        s.opacity = 0.5;
        let p = probe::render(&s, 100, 100, 1.0);
        assert!((alpha(&p, 50, 50) - alpha(&p, 30, 50)).abs() <= 1.0 / 255.0);
        // Shaded: a light pass crossed by a firm one keeps the firm one's tone.
        let pts = [
            (10.0, 50.0, 0.3),
            (50.0, 50.0, 0.3),
            (90.0, 50.0, 0.3),
            (90.0, 10.0, 0.9),
            (50.0, 10.0, 0.9),
            (50.0, 50.0, 0.9),
            (50.0, 90.0, 0.9),
        ];
        let s = probe::stroke_from(
            &pts,
            BrushKind::Marker,
            12.0,
            dynamics(PressureDrives::Opacity, false, Engine::V3, false),
        );
        let p = probe::render(&s, 100, 100, 1.0);
        let (cross, firm, light) = (alpha(&p, 50, 50), alpha(&p, 50, 70), alpha(&p, 30, 50));
        assert!(light < firm - 0.2, "{light} {firm}");
        assert!((cross - firm).abs() <= 1.0 / 255.0, "{cross} vs {firm}");
    }

    // ---------------------------------------------------------------- no coins

    /// The largest step between neighbouring pixels along row `y` over `x0..x1`, less the
    /// ramp's own change per pixel `slope`.
    fn worst_step(p: &Pixmap, y: i32, x0: i32, x1: i32, slope: f32) -> f32 {
        probe::row_profile(p, y, x0, x1)
            .windows(2)
            .map(|w| (w[1] - w[0]).abs() - slope)
            .fold(f32::MIN, f32::max)
    }

    #[test]
    fn a_pressure_ramp_has_no_steps() {
        for (brush, drives) in [
            (BrushKind::Marker, PressureDrives::Opacity),
            (BrushKind::Ink, PressureDrives::Both),
        ] {
            let pts: Vec<(f32, f32, f32)> = (0..=20)
                .map(|i| (40.0 + i as f32 * 20.0, 60.0, 0.2 + 0.8 * i as f32 / 20.0))
                .collect();
            let size = if brush == BrushKind::Marker {
                24.0
            } else {
                12.0
            };
            let s = probe::stroke_from(
                &pts,
                brush,
                size,
                dynamics(drives, false, Engine::V3, false),
            );
            let law = BrushParams::of(&s);
            for scale in [1.0f32, 2.0] {
                let p = probe::render(&s, (480.0 * scale) as u32, (120.0 * scale) as u32, scale);
                let slope = (law.tone(1.0) - law.tone(0.2)) / (400.0 * scale);
                let r_min = law.radius(0.2) * scale;
                let (x0, x1) = (
                    ((40.0 + size) * scale) as i32,
                    ((440.0 - size) * scale) as i32,
                );
                let cy = (60.0 * scale) as i32;
                for dy in [0, (0.8 * r_min) as i32, -(0.8 * r_min) as i32] {
                    let w = worst_step(&p, cy + dy, x0, x1, slope);
                    assert!(w <= 2.0 / 255.0, "{brush:?} at {scale}, row {dy}: {w}");
                }
            }
        }
    }

    #[test]
    fn width_changes_smoothly() {
        // A marker widening from 0.3 to full pressure over 100 px, sampled every 5 px, drawn
        // at 16 render pixels per canvas pixel: its top edge bends by under 0.05 px a pixel.
        let pts: Vec<(f32, f32, f32)> = (0..=20)
            .map(|i| (20.0 + i as f32 * 5.0, 20.0, 0.3 + 0.7 * i as f32 / 20.0))
            .collect();
        let s = probe::stroke_from(
            &pts,
            BrushKind::Marker,
            24.0,
            Dynamics::default_for(BrushKind::Marker),
        );
        let scale = 16.0;
        // Only the band around the top edge, as a tile of the detail view would draw it.
        let (gx0, gy0, w, h) = (22 * 16, 4 * 16, 96 * 16, 12 * 16);
        let mut p = Pixmap::new(w, h).unwrap();
        render_stroke_view(
            &mut p,
            &s,
            Grid {
                offset: (gx0, gy0),
                scale,
            },
        );
        let edges: Vec<f32> = (0..w as i32)
            .map(|x| probe::edge_in_column(&p, x, 0, h as i32 - 1, 1.0).unwrap())
            .collect();
        let worst = edges
            .windows(3)
            .map(|e| (e[0] - 2.0 * e[1] + e[2]).abs())
            .fold(0.0, f32::max);
        assert!(worst <= 0.05, "{worst}");
    }

    // ---------------------------------------------------------------- old laws

    /// Ink per column and peak alpha of each solid brush as the dab renderer drew them before
    /// engine 3 (`(brush, engine, pressure drives both, pressure, ink, peak)`; a straight line
    /// at the brush's defaults, see `old_line`).
    const OLD_LAWS: [(BrushKind, u32, bool, f32, f32, f32); 60] = [
        (BrushKind::Ink, 1, false, 0.1, 1.4078, 1.0),
        (BrushKind::Ink, 1, false, 0.2, 1.9176, 1.0),
        (BrushKind::Ink, 1, false, 0.35, 2.6863, 1.0),
        (BrushKind::Ink, 1, false, 0.6, 3.9569, 1.0),
        (BrushKind::Ink, 1, false, 1.0, 6.0, 1.0),
        (BrushKind::Ink, 1, true, 0.1, 0.2431, 0.1725),
        (BrushKind::Ink, 1, true, 0.2, 0.5059, 0.2627),
        (BrushKind::Ink, 1, true, 0.35, 1.0824, 0.4039),
        (BrushKind::Ink, 1, true, 0.6, 2.502, 0.6314),
        (BrushKind::Ink, 1, true, 1.0, 6.0, 1.0),
        (BrushKind::Ink, 2, false, 0.1, 1.4078, 1.0),
        (BrushKind::Ink, 2, false, 0.2, 1.9176, 1.0),
        (BrushKind::Ink, 2, false, 0.35, 2.6863, 1.0),
        (BrushKind::Ink, 2, false, 0.6, 3.9569, 1.0),
        (BrushKind::Ink, 2, false, 1.0, 6.0, 1.0),
        (BrushKind::Ink, 2, true, 0.1, 0.2431, 0.1725),
        (BrushKind::Ink, 2, true, 0.2, 0.5059, 0.2627),
        (BrushKind::Ink, 2, true, 0.35, 1.0824, 0.4039),
        (BrushKind::Ink, 2, true, 0.6, 2.502, 0.6314),
        (BrushKind::Ink, 2, true, 1.0, 6.0, 1.0),
        (BrushKind::Marker, 1, false, 0.1, 15.7451, 0.8),
        (BrushKind::Marker, 1, false, 0.2, 16.1294, 0.8),
        (BrushKind::Marker, 1, false, 0.35, 16.7059, 0.8),
        (BrushKind::Marker, 1, false, 0.6, 17.6667, 0.8),
        (BrushKind::Marker, 1, false, 1.0, 19.2, 0.8),
        (BrushKind::Marker, 1, true, 0.1, 2.702, 0.1373),
        (BrushKind::Marker, 1, true, 0.2, 4.2706, 0.2118),
        (BrushKind::Marker, 1, true, 0.35, 6.7137, 0.3216),
        (BrushKind::Marker, 1, true, 0.6, 11.1686, 0.5059),
        (BrushKind::Marker, 1, true, 1.0, 19.2, 0.8),
        (BrushKind::Marker, 2, false, 0.1, 8.8314, 0.8),
        (BrushKind::Marker, 2, false, 0.2, 9.9843, 0.8),
        (BrushKind::Marker, 2, false, 0.35, 11.7098, 0.8),
        (BrushKind::Marker, 2, false, 0.6, 14.5921, 0.8),
        (BrushKind::Marker, 2, false, 1.0, 19.2, 0.8),
        (BrushKind::Marker, 2, true, 0.1, 2.8549, 0.2588),
        (BrushKind::Marker, 2, true, 0.2, 4.0118, 0.3216),
        (BrushKind::Marker, 2, true, 0.35, 6.0275, 0.4118),
        (BrushKind::Marker, 2, true, 0.6, 10.2274, 0.5608),
        (BrushKind::Marker, 2, true, 1.0, 19.2, 0.8),
        (BrushKind::Eraser, 1, false, 0.1, 13.8, 1.0),
        (BrushKind::Eraser, 1, false, 0.2, 15.6, 1.0),
        (BrushKind::Eraser, 1, false, 0.35, 18.302, 1.0),
        (BrushKind::Eraser, 1, false, 0.6, 22.8, 1.0),
        (BrushKind::Eraser, 1, false, 1.0, 30.0, 1.0),
        (BrushKind::Eraser, 1, true, 0.1, 2.3804, 0.1725),
        (BrushKind::Eraser, 1, true, 0.2, 4.102, 0.2627),
        (BrushKind::Eraser, 1, true, 0.35, 7.3882, 0.4039),
        (BrushKind::Eraser, 1, true, 0.6, 14.3961, 0.6314),
        (BrushKind::Eraser, 1, true, 1.0, 30.0, 1.0),
        (BrushKind::Eraser, 2, false, 0.1, 13.8, 1.0),
        (BrushKind::Eraser, 2, false, 0.2, 15.6, 1.0),
        (BrushKind::Eraser, 2, false, 0.35, 18.302, 1.0),
        (BrushKind::Eraser, 2, false, 0.6, 22.8, 1.0),
        (BrushKind::Eraser, 2, false, 1.0, 30.0, 1.0),
        (BrushKind::Eraser, 2, true, 0.1, 2.3804, 0.1725),
        (BrushKind::Eraser, 2, true, 0.2, 4.102, 0.2627),
        (BrushKind::Eraser, 2, true, 0.35, 7.3882, 0.4039),
        (BrushKind::Eraser, 2, true, 0.6, 14.3961, 0.6314),
        (BrushKind::Eraser, 2, true, 1.0, 30.0, 1.0),
    ];

    /// A straight line of 161 samples 2 px apart at `p` with `brush`'s defaults, engine
    /// `engine`, rendered (the eraser over black): its mean ink per column and its peak.
    fn old_line(brush: BrushKind, engine: u32, both: bool, p: f32) -> (f32, f32) {
        let defaults = crate::editor::BrushSettings::default_for(brush);
        let mut d = Dynamics {
            engine: Engine::from_number(engine).unwrap(),
            ..Dynamics::default_for(brush)
        };
        if both {
            d.pressure = PressureDrives::Both;
        }
        let pts: Vec<(f32, f32, f32)> = (0..=160)
            .map(|i| (20.0 + i as f32 * 2.0, 100.3, p))
            .collect();
        let mut s = probe::stroke_from(&pts, brush, defaults.size, d);
        s.opacity = defaults.opacity;
        let mut pm = Pixmap::new(380, 200).unwrap();
        if brush == BrushKind::Eraser {
            pm.fill(tiny_skia::Color::BLACK);
        }
        render_stroke(&mut pm, &s);
        let a = |x: i32, y: i32| {
            let v = alpha(&pm, x, y);
            if brush == BrushKind::Eraser {
                1.0 - v
            } else {
                v
            }
        };
        let ink = (100..280)
            .map(|x| (0..200).map(|y| a(x, y)).sum::<f32>())
            .sum::<f32>()
            / 180.0;
        let mut peak: f32 = 0.0;
        for x in 100..280 {
            for y in 0..200 {
                peak = peak.max(a(x, y));
            }
        }
        (ink, peak)
    }

    #[test]
    fn old_strokes_keep_their_widths_and_tones() {
        for (brush, engine, both, p, ink, peak) in OLD_LAWS {
            let (got_ink, got_peak) = old_line(brush, engine, both, p);
            assert!(
                (got_ink - ink).abs() <= 0.02 * ink,
                "{brush:?} engine {engine} both {both} at {p}: ink {got_ink} vs {ink}"
            );
            assert!(
                (got_peak - peak).abs() <= 1.0 / 255.0 + 0.01 * peak,
                "{brush:?} engine {engine} both {both} at {p}: peak {got_peak} vs {peak}"
            );
        }
        // Engine 3 draws ink, marker and eraser as engine 2.
        for brush in [BrushKind::Ink, BrushKind::Marker, BrushKind::Eraser] {
            for both in [false, true] {
                assert_eq!(
                    old_line(brush, 2, both, 0.35),
                    old_line(brush, 3, both, 0.35)
                );
            }
        }
    }

    // ---------------------------------------------------------------- live and committed

    fn wavy(brush: BrushKind, size: f32, opacity: f32) -> Stroke {
        let mut s = line(brush, size, opacity);
        s.points = (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                // Uneven spacing, varying pressure, tilt from upright to flat.
                let u = t * t * 0.5 + t * 0.5;
                let lean = (i % 7) as f32 / 6.0;
                StrokePoint {
                    tilt: Some((lean * 0.8, -lean * 0.6)),
                    ..StrokePoint::new(
                        10.0 + u * 95.0,
                        60.0 + (t * 9.0).sin() * 30.0,
                        0.05 + 0.95 * t,
                    )
                }
            })
            .collect();
        s
    }

    /// The paper the parity tests draw on (not blank, so the airbrush's dither has seeds).
    fn paper(w: u32, h: u32) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        for (i, px) in p.data_mut().chunks_mut(4).enumerate() {
            let v = (i * 37 % 61) as u8;
            px.copy_from_slice(&[180 + v, 170 + v, 160 + v, 255]);
        }
        p
    }

    /// The live render (segments for good into a state, the rest as a provisional tail merged
    /// over it) composited onto paper has the bytes of the committed stroke.
    fn live_matches_commit(stroke: &Stroke, split: usize) {
        let law = BrushParams::of(stroke);
        let (w, h) = (130, 120);
        let mut committed = paper(w, h);
        render_stroke(&mut committed, stroke);
        let arc = outline::arc_prefix(&stroke.points);
        let ctx = StrokeCtx {
            points: &stroke.points,
            arc: &arc,
            total: *arc.last().unwrap(),
            scale: 1.0,
            closes: outline::closes(&stroke.points, stroke.size),
        };
        let mut scratch = Pixmap::new(w, h).unwrap();
        let mut walker = SpineWalker::new();
        let n = stroke.points.len();
        let mut rect: Option<PixelRect> = None;
        for i in 0..split {
            if let Some(r) = draw_segment(&mut scratch, &mut walker, law, &ctx, i) {
                rect = Some(rect.map_or(r, |q| q.union(r)));
            }
        }
        let tail = draw_tail(
            &[TailPart {
                law,
                ctx,
                walker,
                segments: split..(n - 1).max(split + 1),
                close: ctx.closes,
            }],
            Some(&scratch),
            w,
            h,
        );
        let mut live = paper(w, h);
        let all = PixelRect {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        };
        composite_live(
            &mut live,
            &scratch,
            tail.as_ref(),
            all,
            LiveStyle {
                opacity: stroke.opacity,
                eraser: stroke.brush == BrushKind::Eraser,
                color: stroke.color,
                mode: law.mode(),
            },
        );
        assert!(
            live.data() == committed.data(),
            "{:?} {:?} split {split}: live and committed differ by {}",
            stroke.brush,
            stroke.dynamics,
            probe::max_diff(&live, &committed)
        );
    }

    #[test]
    fn the_live_stroke_has_the_bytes_of_the_committed_one() {
        for brush in BrushKind::ALL {
            for engine in [Engine::Classic, Engine::V2, Engine::V3, Engine::V4] {
                for (drives, tilt) in [
                    (PressureDrives::Size, false),
                    (PressureDrives::Opacity, false),
                    (PressureDrives::Both, false),
                    (PressureDrives::Both, true),
                ] {
                    for taper in [false, true] {
                        let mut s = wavy(brush, 14.0, 0.7);
                        s.dynamics = Some(dynamics(drives, tilt, engine, taper));
                        let n = s.points.len();
                        for split in [0, 1, 3, n - 5, n - 2] {
                            live_matches_commit(&s, split);
                        }
                    }
                }
            }
            // A tap.
            let mut dot = wavy(brush, 14.0, 0.7);
            dot.points.truncate(1);
            dot.dynamics = Some(Dynamics::default_for(brush));
            live_matches_commit(&dot, 0);
            // A stroke whose end joins its start.
            outline::force_closes(true);
            let mut ring = wavy(brush, 14.0, 0.7);
            ring.points = (0..30)
                .map(|i| {
                    let a = i as f32 / 29.0 * 5.9;
                    StrokePoint::new(60.0 + 35.0 * a.cos(), 60.0 + 35.0 * a.sin(), 0.6)
                })
                .collect();
            ring.dynamics = Some(Dynamics {
                taper: true,
                ..Dynamics::default_for(brush)
            });
            for split in [0, 3, 25, 28] {
                live_matches_commit(&ring, split);
            }
            outline::force_closes(false);
        }
    }

    #[test]
    fn a_closing_stroke_joins_its_start_at_full_width() {
        outline::force_closes(true);
        let pts: Vec<(f32, f32, f32)> = (0..40)
            .map(|i| {
                let a = i as f32 / 39.0 * 6.1;
                (60.0 + 35.0 * a.cos(), 60.0 + 35.0 * a.sin(), 1.0)
            })
            .collect();
        let s = probe::stroke_from(
            &pts,
            BrushKind::Ink,
            6.0,
            dynamics(PressureDrives::Size, false, Engine::V3, true),
        );
        let p = probe::render(&s, 120, 120, 1.0);
        outline::force_closes(false);
        // Across the seam (at angle 0, x = 95) the ring is as wide as across from it.
        let seam = (85..106).map(|x| alpha(&p, x, 60)).sum::<f32>();
        let across = (15..36).map(|x| alpha(&p, x, 60)).sum::<f32>();
        assert!((across - 6.0).abs() < 0.05, "{across}");
        assert!(seam >= 0.9 * across, "{seam} vs {across}");
    }

    // ---------------------------------------------------------------- determinism

    #[test]
    fn renders_are_the_same_whole_or_in_tiles() {
        for brush in BrushKind::ALL {
            let mut s = wavy(brush, 16.0, 0.8);
            s.dynamics = Some(Dynamics {
                taper: true,
                ..Dynamics::default_for(brush)
            });
            let scale = 1.7;
            let (w, h) = (200, 190);
            let mut whole = paper(w, h);
            render_stroke_view(
                &mut whole,
                &s,
                Grid {
                    offset: (0, 0),
                    scale,
                },
            );
            let mut again = paper(w, h);
            render_stroke_view(
                &mut again,
                &s,
                Grid {
                    offset: (0, 0),
                    scale,
                },
            );
            assert!(whole.data() == again.data(), "{brush:?} twice");
            // 7 × 5 tiles with odd offsets, each drawn on its own.
            let (tw, th) = (31, 41);
            let mut tiled = paper(w, h);
            for ty in 0..5 {
                for tx in 0..7 {
                    let (ox, oy) = (tx * tw - 3, ty * th - 5);
                    let mut tile = Pixmap::new(tw as u32 + 6, th as u32 + 10).unwrap();
                    for y in 0..tile.height() as i32 {
                        for x in 0..tile.width() as i32 {
                            let (gx, gy) = (ox + x, oy + y);
                            if gx >= 0 && gy >= 0 && gx < w as i32 && gy < h as i32 {
                                let px = tiled.pixel(gx as u32, gy as u32).unwrap();
                                let i = (y as usize * tile.width() as usize + x as usize) * 4;
                                tile.data_mut()[i..i + 4].copy_from_slice(&[
                                    px.red(),
                                    px.green(),
                                    px.blue(),
                                    px.alpha(),
                                ]);
                            }
                        }
                    }
                    render_stroke_view(
                        &mut tile,
                        &s,
                        Grid {
                            offset: (ox, oy),
                            scale,
                        },
                    );
                    // Keep the tile's own cell (its border belongs to the neighbours).
                    for y in 0..th {
                        for x in 0..tw {
                            let (gx, gy) = (tx * tw + x, ty * th + y);
                            if gx < w as i32 && gy < h as i32 {
                                let i = ((y + 5) as usize * tile.width() as usize
                                    + (x + 3) as usize)
                                    * 4;
                                let o = (gy as usize * w as usize + gx as usize) * 4;
                                let v: [u8; 4] = tile.data()[i..i + 4].try_into().unwrap();
                                tiled.data_mut()[o..o + 4].copy_from_slice(&v);
                            }
                        }
                    }
                }
            }
            assert!(
                whole.data() == tiled.data(),
                "{brush:?} in tiles: {}",
                probe::max_diff(&whole, &tiled)
            );
        }
    }

    // ---------------------------------------------------------------- the generic properties

    #[test]
    fn a_marker_ring_has_a_smooth_outer_edge() {
        // A marker of radius 30 along a ring of radius 80 (as a fast circle is sampled): the
        // outer edge's radius, from the ink integrated outward, varies by under 0.2 px.
        let mut s = line(BrushKind::Marker, 60.0, 1.0);
        s.dynamics = Some(Dynamics::default_for(BrushKind::Marker));
        let c = 160.0;
        s.points = (0..=110)
            .map(|i| {
                let a = i as f32 / 96.0 * std::f32::consts::TAU;
                StrokePoint::new(c + 80.0 * a.cos(), c + 80.0 * a.sin(), 1.0)
            })
            .collect();
        let p = probe::render(&s, 320, 320, 1.0);
        let radii: Vec<f32> = (0..600)
            .map(|k| {
                let a = 1.0 + 4.0 * k as f32 / 600.0;
                let mut edge = 0.0;
                let mut t = 80.0;
                while t < 115.0 {
                    edge += probe::bilinear(&p, c + t * a.cos(), c + t * a.sin()) * 0.125;
                    t += 0.125;
                }
                edge
            })
            .collect();
        let (lo, hi) = radii
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), r| (l.min(*r), h.max(*r)));
        assert!(hi - lo <= 0.2, "{}", hi - lo);
    }

    #[test]
    fn a_constant_line_has_an_even_width_without_beads() {
        for (brush, size, pressure) in [(BrushKind::Ink, 6.0, 0.5), (BrushKind::Marker, 24.0, 0.5)]
        {
            let mut s = line(brush, size, 1.0);
            s.points = (0..30)
                .map(|i| {
                    let x = 5.0 + i as f32 * 3.7 + (i % 3) as f32 * 0.9;
                    StrokePoint::new(x, 50.3 + x * 0.01, pressure)
                })
                .collect();
            let p = probe::render(&s, 120, 100, 1.0);
            let cols: Vec<f32> = (20..100)
                .map(|x| probe::column_ink(&p, x, 0, 100))
                .collect();
            let m = cols.iter().sum::<f32>() / cols.len() as f32;
            let worst = cols.iter().map(|c| (c - m).abs()).fold(0.0, f32::max) / m;
            assert!(worst <= 0.005, "{brush:?}: {worst}");
        }
    }

    #[test]
    fn the_spine_follows_unevenly_sampled_curves() {
        // A circle of radius 25 sampled every 12° and 24° in turn (a fast stroke at a low
        // rate): every knot stays close to the circle.
        let mut angles = vec![0.0f32];
        while *angles.last().unwrap() < 360.0 {
            let step = if angles.len() % 2 == 0 { 12.0 } else { 24.0 };
            angles.push(angles.last().unwrap() + step);
        }
        let mut s = line(BrushKind::Ink, 2.0, 1.0);
        s.points = angles
            .iter()
            .map(|a| {
                let a = a.to_radians();
                StrokePoint::new(60.0 + 25.0 * a.cos(), 60.0 + 25.0 * a.sin(), 1.0)
            })
            .collect();
        // Away from the stroke's ends (whose missing neighbour bends the end tangent).
        let worst = outline::spans(&s, 1.0)
            .iter()
            .map(|sp| sp.b)
            .filter(|k| {
                let a = (k.y - 60.0)
                    .atan2(k.x - 60.0)
                    .to_degrees()
                    .rem_euclid(360.0);
                (45.0..315.0).contains(&a)
            })
            .map(|k| ((k.x - 60.0).hypot(k.y - 60.0) - 25.0).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.25, "{worst}");
    }

    #[test]
    fn every_brush_follows_pressure_by_default() {
        for brush in BrushKind::ALL {
            let ink = |p: f32| {
                let defaults = crate::editor::BrushSettings::default_for(brush);
                let pts: Vec<(f32, f32, f32)> = (0..=160)
                    .map(|i| (20.0 + i as f32 * 2.0, 100.3, p))
                    .collect();
                let mut s = probe::stroke_from(&pts, brush, defaults.size, defaults.dynamics);
                s.opacity = defaults.opacity;
                let mut pm = Pixmap::new(380, 200).unwrap();
                if brush == BrushKind::Eraser {
                    pm.fill(tiny_skia::Color::BLACK);
                }
                render_stroke(&mut pm, &s);
                let sum = probe::mean_column_ink(&pm, 100, 280);
                if brush == BrushKind::Eraser {
                    200.0 - sum
                } else {
                    sum
                }
            };
            let ratio = ink(1.0) / ink(0.2);
            assert!(ratio >= 1.8, "{brush:?}: {ratio}");
        }
    }

    // ---------------------------------------------------------------- goldens

    /// One stroke of the ink pen, marker and eraser with each response and engine, hashed.
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        expect(
            dead_code,
            reason = "the one test that reads them is pinned to one platform"
        )
    )]
    fn golden_renders() -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for (brush, size, opacity) in [
            (BrushKind::Ink, 6.0, 1.0),
            (BrushKind::Marker, 24.0, 0.5),
            (BrushKind::Eraser, 18.0, 1.0),
        ] {
            for engine in [Engine::Classic, Engine::V2, Engine::V3] {
                for (tag, drives, tilt, taper) in [
                    ("size", PressureDrives::Size, false, false),
                    ("opacity", PressureDrives::Opacity, false, false),
                    ("both+tilt", PressureDrives::Both, true, false),
                    ("size+taper", PressureDrives::Size, false, true),
                ] {
                    let mut s = wavy(brush, size, opacity);
                    s.dynamics = Some(dynamics(drives, tilt, engine, taper));
                    let mut p = Pixmap::new(120, 120).unwrap();
                    if brush == BrushKind::Eraser {
                        p.fill(tiny_skia::Color::from_rgba8(40, 60, 80, 255));
                    }
                    render_stroke(&mut p, &s);
                    out.push((
                        format!("{brush:?} {} {tag}", engine.number()),
                        probe::fnv(&p),
                    ));
                }
            }
        }
        out
    }

    /// The ink pen, marker and eraser render byte for byte as recorded. Pinned to one
    /// platform: tilt shading goes through the platform's `hypot`, whose last bit may differ
    /// elsewhere. Re-recorded when the curve rule changes (see the spec's REST phase).
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn the_solid_brushes_render_byte_identical() {
        const WANT: [(&str, u64); 36] = [
            ("Ink 1 size", 0x70f5_9f27_a4cc_34b4),
            ("Ink 1 opacity", 0xe522_4b0f_4e20_c36d),
            ("Ink 1 both+tilt", 0x04bd_a0ef_12f4_6b05),
            ("Ink 1 size+taper", 0x3db7_aa7a_3f2c_52b7),
            ("Ink 2 size", 0x70f5_9f27_a4cc_34b4),
            ("Ink 2 opacity", 0xe522_4b0f_4e20_c36d),
            ("Ink 2 both+tilt", 0x04bd_a0ef_12f4_6b05),
            ("Ink 2 size+taper", 0x3db7_aa7a_3f2c_52b7),
            ("Ink 3 size", 0x70f5_9f27_a4cc_34b4),
            ("Ink 3 opacity", 0xe522_4b0f_4e20_c36d),
            ("Ink 3 both+tilt", 0x04bd_a0ef_12f4_6b05),
            ("Ink 3 size+taper", 0x3db7_aa7a_3f2c_52b7),
            ("Marker 1 size", 0x30e5_e5d8_3807_b7fa),
            ("Marker 1 opacity", 0x7730_be6c_7530_7a9b),
            ("Marker 1 both+tilt", 0x464d_5ad9_a196_ccac),
            ("Marker 1 size+taper", 0xce40_6d6f_2e22_69af),
            ("Marker 2 size", 0x4aaf_bec3_01ec_1fa7),
            ("Marker 2 opacity", 0xd0f7_f8cc_75a3_e156),
            ("Marker 2 both+tilt", 0xc7e7_67a6_cc15_cc5d),
            ("Marker 2 size+taper", 0x125b_6525_4d69_6e5d),
            ("Marker 3 size", 0x4aaf_bec3_01ec_1fa7),
            ("Marker 3 opacity", 0xd0f7_f8cc_75a3_e156),
            ("Marker 3 both+tilt", 0xc7e7_67a6_cc15_cc5d),
            ("Marker 3 size+taper", 0x125b_6525_4d69_6e5d),
            ("Eraser 1 size", 0x6ce8_65a6_05fe_28ee),
            ("Eraser 1 opacity", 0xb641_4494_d9a1_3ec6),
            ("Eraser 1 both+tilt", 0x0ee9_d792_6767_88bd),
            ("Eraser 1 size+taper", 0xa9de_eb78_50d3_1b03),
            ("Eraser 2 size", 0x6ce8_65a6_05fe_28ee),
            ("Eraser 2 opacity", 0xb641_4494_d9a1_3ec6),
            ("Eraser 2 both+tilt", 0x0ee9_d792_6767_88bd),
            ("Eraser 2 size+taper", 0xa9de_eb78_50d3_1b03),
            ("Eraser 3 size", 0x6ce8_65a6_05fe_28ee),
            ("Eraser 3 opacity", 0xb641_4494_d9a1_3ec6),
            ("Eraser 3 both+tilt", 0x0ee9_d792_6767_88bd),
            ("Eraser 3 size+taper", 0xa9de_eb78_50d3_1b03),
        ];
        let got = golden_renders();
        let all = got.iter().fold(String::new(), |mut out, (name, hash)| {
            use std::fmt::Write as _;
            let h = format!("{hash:016x}");
            let _ = writeln!(
                out,
                "            (\"{name}\", 0x{}_{}_{}_{}),",
                &h[0..4],
                &h[4..8],
                &h[8..12],
                &h[12..16]
            );
            out
        });
        assert_eq!(got.len(), WANT.len(), "\n{all}");
        for ((name, hash), (want_name, want)) in got.iter().zip(WANT) {
            assert_eq!(name, want_name);
            assert_eq!(
                *hash, want,
                "{name} renders differently: 0x{hash:016x}\n{all}"
            );
        }
    }
}

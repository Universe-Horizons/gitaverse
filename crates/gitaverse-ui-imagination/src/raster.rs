//! Stroke rasterization on tiny-skia pixmaps (premultiplied RGBA, canvas pixels).
//!
//! A stroke is a Catmull-Rom curve through its samples, walked at a spacing proportional to the
//! brush radius; each step places a *dab* whose radius and alpha come from the pressure
//! ([`BrushParams`]). Two kinds of brush:
//!
//! - **Solid** (ink pen, marker, eraser): every dab of the stroke is a circle of one path, filled
//!   once with the non-zero rule. Overlaps do not darken, and the stroke opacity applies to the
//!   whole stroke (a marker stays flat; an eraser at 50 % removes half everywhere).
//! - **Built up** (pencil, airbrush): dabs are blended one over the other into a scratch buffer
//!   the size of the stroke's bounds, so slow or repeated passes deepen; the scratch is then
//!   composited with the stroke opacity.
//!
//! What pressure drives comes from the stroke's [`Dynamics`]: the width, the opacity (a solid
//! brush then keeps, per pixel, the strongest dab that touched it, so the stroke still does not
//! darken where it crosses itself: [`DabMode::Strongest`]) or both. With tilt shading a leaning
//! pen broadens, lightens and softens the dabs (the pencil's side).
//!
//! The same [`Walker`] drives the full render ([`render_stroke`]) and the live, incremental
//! render of the stroke being drawn ([`draw_segment`]), so both place the same dabs.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "pixel arithmetic: coordinates are clamped to the canvas (at most 8192) before every \
              cast, and colour channels to 0..=255"
)]

use tiny_skia::{BlendMode, Color, FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};

use crate::model::{BrushKind, Dynamics, FillRegion, Layer, Rgb8, Stroke, StrokePoint};
use crate::smoothing::catmull_rom;

/// The pressure response of a brush at one size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushParams {
    /// The brush.
    pub kind: BrushKind,
    /// The diameter at full pressure.
    pub size: f32,
    /// What pressure drives, and whether tilt shades.
    pub dynamics: Dynamics,
}

/// The default diameter and opacity of each brush, in [`BrushKind::ALL`] order.
pub const BRUSH_DEFAULTS: [(f32, f32); 5] = [
    (3.0, 0.9),
    (6.0, 1.0),
    (24.0, 0.5),
    (80.0, 0.6),
    (30.0, 1.0),
];

/// How a stroke's dabs reach the pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DabMode {
    /// Every dab is a circle of one path, filled once: overlaps do not darken (ink, marker,
    /// eraser whose pressure drives the width).
    OnePath,
    /// Dabs are blended one over the other: slow or repeated passes deepen (pencil, airbrush).
    BuildUp,
    /// Each pixel keeps the strongest dab that touched it: the opacity follows the pressure
    /// and overlaps within the stroke still do not darken (ink, marker, eraser whose pressure
    /// drives the opacity).
    Strongest,
}

impl BrushParams {
    /// The classic response of `kind` at diameter `size` (see [`Dynamics::classic`]).
    pub const fn new(kind: BrushKind, size: f32) -> Self {
        Self {
            kind,
            size,
            dynamics: Dynamics::classic(kind),
        }
    }

    /// The response of `stroke`.
    pub fn of(stroke: &Stroke) -> Self {
        Self {
            kind: stroke.brush,
            size: stroke.size,
            dynamics: stroke.dynamics(),
        }
    }

    /// With `dynamics`.
    #[must_use]
    pub const fn with_dynamics(mut self, dynamics: Dynamics) -> Self {
        self.dynamics = dynamics;
        self
    }

    /// Whether the brush never builds up within a stroke (ink, marker, eraser).
    pub const fn is_solid(self) -> bool {
        matches!(
            self.kind,
            BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser
        )
    }

    /// How the dabs reach the pixels.
    pub const fn mode(self) -> DabMode {
        if !self.is_solid() {
            DabMode::BuildUp
        } else if self.dynamics.pressure.opacity() {
            DabMode::Strongest
        } else {
            DabMode::OnePath
        }
    }

    /// The dab radius at `pressure`.
    pub fn radius(self, pressure: f32) -> f32 {
        let p = if self.dynamics.pressure.size() {
            pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let half = self.size * 0.5;
        let r = match self.kind {
            BrushKind::Pencil => half * (0.6 + 0.4 * p),
            BrushKind::Ink => half * (0.15 + 0.85 * p),
            BrushKind::Marker => half * (0.8 + 0.2 * p),
            BrushKind::Airbrush => half * (0.3 + 0.7 * p),
            BrushKind::Eraser => half * (0.4 + 0.6 * p),
        };
        r.max(0.35)
    }

    /// The distance between dabs of radius `radius`.
    pub fn spacing(self, radius: f32) -> f32 {
        let ratio = match self.kind {
            BrushKind::Pencil => 0.4,
            BrushKind::Airbrush => 0.25,
            BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => 0.35,
        };
        (radius * ratio).max(0.3)
    }

    /// The coverage a pass of the brush reaches at `pressure` (before the stroke opacity).
    fn target(self, pressure: f32) -> f32 {
        let p = if self.dynamics.pressure.opacity() {
            pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        match self.kind {
            BrushKind::Pencil => 0.25 + 0.75 * p,
            BrushKind::Airbrush => 0.04 + 0.36 * p,
            BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => 0.08 + 0.92 * p,
        }
    }

    /// The alpha of one dab at `pressure`, before the stroke opacity. Built-up brushes divide
    /// the target coverage by the number of dabs that overlap a pixel, so the look does not
    /// depend on the spacing.
    pub fn dab_alpha(self, pressure: f32) -> f32 {
        match self.mode() {
            DabMode::OnePath => 1.0,
            DabMode::Strongest => self.target(pressure),
            DabMode::BuildUp => {
                let target = self.target(pressure);
                let r = self.radius(pressure);
                let overlap = (2.0 * r / self.spacing(r)).max(1.0);
                1.0 - (1.0 - target).powf(1.0 / overlap)
            }
        }
    }

    /// The dab at sample `s` (`[x, y, pressure, tilt_x, tilt_y]`): with tilt shading, a leaning
    /// pen broadens the dab (up to 2.5 times), lightens it and softens its edge.
    fn dab(self, s: [f32; 5]) -> Dab {
        let mut radius = self.radius(s[2]);
        let mut alpha = self.dab_alpha(s[2]);
        let mut softness = 0.0;
        if self.dynamics.tilt {
            let lean = s[3].hypot(s[4]).clamp(0.0, 1.0);
            if lean > 0.0 {
                radius *= 1.0 + 1.5 * lean;
                // The same ink spread over a wider dab, and a soft edge like a pencil's side.
                alpha *= 1.0 - 0.6 * lean;
                softness = lean;
            }
        }
        Dab {
            x: s[0],
            y: s[1],
            radius,
            alpha,
            softness,
        }
    }
}

/// One brush imprint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dab {
    /// Centre x.
    pub x: f32,
    /// Centre y.
    pub y: f32,
    /// Radius.
    pub radius: f32,
    /// Alpha before the stroke opacity.
    pub alpha: f32,
    /// 0 for a hard edge, 1 for the airbrush's soft falloff (tilt shading lies between).
    pub softness: f32,
}

/// Walks a stroke's curve and places dabs; it carries the distance to the next dab across
/// segments, so a stroke can be walked a segment at a time while it is drawn.
#[derive(Debug, Clone, Copy, Default)]
pub struct Walker {
    to_next: f32,
    started: bool,
}

/// Steps per pixel of chord when a segment is flattened.
const FLATTEN_STEP: f32 = 0.5;

impl Walker {
    /// A walker at the start of a stroke.
    pub fn new() -> Self {
        Self::default()
    }

    /// Places the dabs of segment `i` (from `points[i]` to `points[i + 1]`), using the points
    /// on either side as the curve's neighbours. A one-point stroke is walked with `i = 0`.
    pub fn segment(
        &mut self,
        params: BrushParams,
        points: &[StrokePoint],
        i: usize,
        emit: &mut impl FnMut(Dab),
    ) {
        let n = points.len();
        if n == 0 || i >= n {
            return;
        }
        let c = |p: &StrokePoint| {
            let (tx, ty) = p.tilt.unwrap_or((0.0, 0.0));
            [p.x, p.y, p.pressure, tx, ty]
        };
        let p1 = c(&points[i]);
        if !self.started {
            self.started = true;
            let first = params.dab(p1);
            self.to_next = params.spacing(first.radius);
            emit(first);
        }
        if i + 1 >= n {
            return;
        }
        let p0 = c(&points[i.saturating_sub(1)]);
        let p2 = c(&points[i + 1]);
        let p3 = c(&points[(i + 2).min(n - 1)]);
        let chord = ((p2[0] - p1[0]).powi(2) + (p2[1] - p1[1]).powi(2)).sqrt();
        let steps = ((chord / FLATTEN_STEP).ceil() as usize).clamp(1, 16_384);
        let mut prev = p1;
        for j in 1..=steps {
            let cur = catmull_rom(p0, p1, p2, p3, j as f32 / steps as f32);
            let len = ((cur[0] - prev[0]).powi(2) + (cur[1] - prev[1]).powi(2)).sqrt();
            let mut along = 0.0;
            while len - along >= self.to_next {
                along += self.to_next;
                let t = along / len;
                let mut s = [0.0; 5];
                for (k, v) in s.iter_mut().enumerate() {
                    *v = prev[k] + (cur[k] - prev[k]) * t;
                }
                let dab = params.dab(s);
                self.to_next = params.spacing(dab.radius);
                emit(dab);
            }
            self.to_next -= len - along;
            prev = cur;
        }
    }
}

/// Every dab of a stroke.
pub fn stroke_dabs(stroke: &Stroke) -> Vec<Dab> {
    let params = BrushParams::of(stroke);
    let mut walker = Walker::new();
    let mut dabs = Vec::new();
    let segments = stroke.points.len().saturating_sub(1).max(1);
    for i in 0..segments {
        walker.segment(params, &stroke.points, i, &mut |d| dabs.push(d));
    }
    dabs
}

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
    /// The pixels a dab touches.
    pub fn of_dab(d: &Dab) -> Self {
        let r = d.radius + 1.0;
        Self {
            x0: (d.x - r).floor() as i32,
            y0: (d.y - r).floor() as i32,
            x1: (d.x + r).ceil() as i32 + 1,
            y1: (d.y + r).ceil() as i32 + 1,
        }
    }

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

    /// Width.
    pub fn width(self) -> u32 {
        (self.x1 - self.x0).max(0) as u32
    }

    /// Height.
    pub fn height(self) -> u32 {
        (self.y1 - self.y0).max(0) as u32
    }
}

/// The bounds of `dabs`, `None` when there are none.
pub fn dabs_bounds(dabs: &[Dab]) -> Option<PixelRect> {
    dabs.iter().map(PixelRect::of_dab).reduce(PixelRect::union)
}

/// Blends one dab into `target` (premultiplied), offset by `(-offset.0, -offset.1)`: source-over,
/// or keeping the strongest coverage when `strongest` (a solid brush whose opacity follows the
/// pressure). `soft` gives the airbrush's falloff; a dab's own `softness` (tilt shading) blends
/// between the hard and the soft edge. Hand-written rather than a tiny-skia path per dab:
/// built-up brushes place hundreds of small dabs per stroke.
pub fn blit_dab(
    target: &mut Pixmap,
    dab: &Dab,
    color: Rgb8,
    soft: bool,
    strongest: bool,
    offset: (i32, i32),
) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    let cx = dab.x - offset.0 as f32;
    let cy = dab.y - offset.1 as f32;
    let (r, alpha) = if dab.radius < 0.5 {
        (0.5, dab.alpha * (dab.radius * 2.0).powi(2))
    } else {
        (dab.radius, dab.alpha)
    };
    let softness = if soft {
        1.0
    } else {
        dab.softness.clamp(0.0, 1.0)
    };
    let x0 = ((cx - r - 1.0).floor() as i32).max(0);
    let y0 = ((cy - r - 1.0).floor() as i32).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i32).min(w - 1);
    let y1 = ((cy + r + 1.0).ceil() as i32).min(h - 1);
    if x0 > x1 || y0 > y1 {
        return;
    }
    let (sr, sg, sb) = (
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
    );
    let stride = w as usize * 4;
    let data = target.data_mut();
    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - cy;
        let row = y as usize * stride;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let d = (dx * dx + dy * dy).sqrt();
            let hard = (r - d + 0.5).clamp(0.0, 1.0);
            let coverage = if softness > 0.0 {
                let t = (1.0 - d / r).clamp(0.0, 1.0);
                hard + (t * t - hard) * softness
            } else {
                hard
            };
            if coverage <= 0.0 {
                continue;
            }
            let sa = alpha * coverage;
            let i = row + x as usize * 4;
            let px = &mut data[i..i + 4];
            if strongest {
                // One colour per stroke: the pixel is that colour at the strongest coverage.
                let a = (sa * 255.0).round().min(255.0);
                if a > f32::from(px[3]) {
                    px[0] = (sr * a).round() as u8;
                    px[1] = (sg * a).round() as u8;
                    px[2] = (sb * a).round() as u8;
                    px[3] = a as u8;
                }
                continue;
            }
            let inv = 1.0 - sa;
            let blend = |src: f32, dst: u8| (src * sa * 255.0 + f32::from(dst) * inv).round() as u8;
            px[0] = blend(sr, px[0]);
            px[1] = blend(sg, px[1]);
            px[2] = blend(sb, px[2]);
            px[3] = (sa * 255.0 + f32::from(px[3]) * inv).round().min(255.0) as u8;
        }
    }
}

fn solid_paint(color: Rgb8, alpha: f32, eraser: bool) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    if eraser {
        paint.set_color(
            Color::from_rgba(0.0, 0.0, 0.0, alpha.clamp(0.0, 1.0)).unwrap_or(Color::BLACK),
        );
        paint.blend_mode = BlendMode::DestinationOut;
    } else {
        paint.set_color(
            Color::from_rgba(
                f32::from(color.r) / 255.0,
                f32::from(color.g) / 255.0,
                f32::from(color.b) / 255.0,
                alpha.clamp(0.0, 1.0),
            )
            .unwrap_or(Color::BLACK),
        );
    }
    paint
}

/// Fills the dabs as circles of one path (the solid brushes).
fn fill_dabs(target: &mut Pixmap, dabs: &[Dab], paint: &Paint<'_>, ox: f32, oy: f32) {
    let mut pb = PathBuilder::with_capacity(dabs.len() * 6, dabs.len() * 13);
    for d in dabs {
        pb.push_circle(d.x - ox, d.y - oy, d.radius);
    }
    if let Some(path) = pb.finish() {
        target.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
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

/// Rasterizes a stroke drawn at `scale` (a thumbnail, an export at 2×): its points and size
/// are scaled, so it stays sharp; fills are scaled by coverage.
pub fn render_stroke_scaled(target: &mut Pixmap, stroke: &Stroke, scale: f32) {
    if let Some(fill) = &stroke.fill {
        render_fill_scaled(target, fill, stroke.color, stroke.opacity, scale);
        return;
    }
    if (scale - 1.0).abs() < f32::EPSILON {
        render_stroke(target, stroke);
        return;
    }
    let mut scaled = Stroke {
        brush: stroke.brush,
        color: stroke.color,
        size: stroke.size * scale,
        opacity: stroke.opacity,
        points: stroke
            .points
            .iter()
            .map(|p| StrokePoint {
                x: p.x * scale,
                y: p.y * scale,
                ..*p
            })
            .collect(),
        fill: None,
        dynamics: stroke.dynamics,
    };
    // A dab narrower than a pixel keeps its ink as coverage (see `blit_dab`).
    scaled.size = scaled.size.max(0.1);
    render_stroke(target, &scaled);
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
    let dabs = stroke_dabs(stroke);
    if dabs.is_empty() || stroke.opacity <= 0.0 {
        return;
    }
    let params = BrushParams::of(stroke);
    let eraser = stroke.brush == BrushKind::Eraser;
    if params.mode() == DabMode::OnePath {
        fill_dabs(
            target,
            &dabs,
            &solid_paint(stroke.color, stroke.opacity, eraser),
            0.0,
            0.0,
        );
        return;
    }
    let Some(bounds) = dabs_bounds(&dabs).and_then(|b| b.clamp(target.width(), target.height()))
    else {
        return;
    };
    let Some(mut scratch) = Pixmap::new(bounds.width(), bounds.height()) else {
        return;
    };
    let soft = stroke.brush == BrushKind::Airbrush;
    let strongest = params.mode() == DabMode::Strongest;
    for d in &dabs {
        blit_dab(
            &mut scratch,
            d,
            stroke.color,
            soft,
            strongest,
            (bounds.x0, bounds.y0),
        );
    }
    target.draw_pixmap(
        bounds.x0,
        bounds.y0,
        scratch.as_ref(),
        &PixmapPaint {
            opacity: stroke.opacity.clamp(0.0, 1.0),
            blend_mode: if eraser {
                BlendMode::DestinationOut
            } else {
                BlendMode::SourceOver
            },
            quality: tiny_skia::FilterQuality::Nearest,
        },
        Transform::identity(),
        None,
    );
}

/// Rasterizes every stroke of `layer` onto `target`, ignoring the layer's opacity and
/// visibility (the compositor applies them).
pub fn render_layer(target: &mut Pixmap, layer: &Layer) {
    for stroke in &layer.strokes {
        render_stroke(target, stroke);
    }
}

/// Draws the dabs of segment `i` of a stroke being drawn into the live scratch buffer, at full
/// opacity (the compositor applies the stroke opacity and the eraser's blend). Returns the
/// pixels touched.
pub fn draw_segment(
    scratch: &mut Pixmap,
    walker: &mut Walker,
    params: BrushParams,
    color: Rgb8,
    points: &[StrokePoint],
    i: usize,
) -> Option<PixelRect> {
    let mut dabs = Vec::new();
    walker.segment(params, points, i, &mut |d| dabs.push(d));
    let bounds = dabs_bounds(&dabs)?.clamp(scratch.width(), scratch.height())?;
    match params.mode() {
        DabMode::OnePath => {
            fill_dabs(scratch, &dabs, &solid_paint(color, 1.0, false), 0.0, 0.0);
        }
        mode => {
            let soft = params.kind == BrushKind::Airbrush;
            for d in &dabs {
                blit_dab(scratch, d, color, soft, mode == DabMode::Strongest, (0, 0));
            }
        }
    }
    Some(bounds)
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

/// Composites `rect` of the live scratch over `dst` with the stroke opacity (`destination-out`
/// for the eraser).
pub fn composite_live(
    dst: &mut Pixmap,
    scratch: &Pixmap,
    rect: PixelRect,
    opacity: f32,
    eraser: bool,
) {
    let Some(r) = tiny_skia::IntRect::from_xywh(rect.x0, rect.y0, rect.width(), rect.height())
    else {
        return;
    };
    let Some(part) = scratch.clone_rect(r) else {
        return;
    };
    dst.draw_pixmap(
        rect.x0,
        rect.y0,
        part.as_ref(),
        &PixmapPaint {
            opacity: opacity.clamp(0.0, 1.0),
            blend_mode: if eraser {
                BlendMode::DestinationOut
            } else {
                BlendMode::SourceOver
            },
            quality: tiny_skia::FilterQuality::Nearest,
        },
        Transform::identity(),
        None,
    );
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
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use super::*;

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

    #[test]
    fn spacing_is_even_along_a_straight_line() {
        let dabs = stroke_dabs(&line(BrushKind::Ink, 10.0, 1.0));
        let gaps: Vec<f32> = dabs.windows(2).map(|w| w[1].x - w[0].x).collect();
        let expected = BrushParams::new(BrushKind::Ink, 10.0).spacing(5.0);
        assert!(gaps.iter().all(|g| (g - expected).abs() < 0.05), "{gaps:?}");
        assert!((dabs[0].x - 10.0).abs() < 1e-4);
        assert!(dabs.last().unwrap().x <= 90.0 && dabs.last().unwrap().x > 88.0);
    }

    #[test]
    fn walking_by_segments_matches_walking_at_once() {
        let s = Stroke {
            points: vec![
                StrokePoint::new(5.0, 5.0, 0.2),
                StrokePoint::new(30.0, 12.0, 0.6),
                StrokePoint::new(42.0, 40.0, 1.0),
                StrokePoint::new(70.0, 44.0, 0.4),
            ],
            ..line(BrushKind::Pencil, 6.0, 1.0)
        };
        let all = stroke_dabs(&s);
        let mut w = Walker::new();
        let mut parts = Vec::new();
        for i in 0..3 {
            w.segment(BrushParams::new(s.brush, s.size), &s.points, i, &mut |d| {
                parts.push(d);
            });
        }
        assert_eq!(all, parts);
    }

    #[test]
    fn pressure_drives_ink_width_and_pencil_alpha() {
        let ink = BrushParams::new(BrushKind::Ink, 10.0);
        assert!(ink.radius(0.1) < ink.radius(1.0) / 2.0);
        assert_eq!(ink.dab_alpha(0.1), 1.0);
        let pencil = BrushParams::new(BrushKind::Pencil, 4.0);
        assert!(pencil.dab_alpha(0.1) < pencil.dab_alpha(1.0));
    }

    #[test]
    fn solid_strokes_are_flat_and_the_eraser_removes() {
        let mut p = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut p, &line(BrushKind::Marker, 12.0, 0.5));
        let c = p.pixel(50, 50).unwrap();
        // A marker at 50 % stays at 50 % even where its dabs overlap.
        assert!((i32::from(c.alpha()) - 128).abs() <= 1, "{}", c.alpha());
        render_stroke(&mut p, &line(BrushKind::Eraser, 20.0, 1.0));
        assert_eq!(p.pixel(50, 50).unwrap().alpha(), 0);
    }

    #[test]
    fn built_up_strokes_composite_with_their_opacity() {
        let mut p = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut p, &line(BrushKind::Pencil, 6.0, 1.0));
        let full = p.pixel(50, 50).unwrap().alpha();
        assert!(full > 200, "{full}");
        let mut q = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut q, &line(BrushKind::Pencil, 6.0, 0.5));
        let half = q.pixel(50, 50).unwrap().alpha();
        assert!(
            (i32::from(half) - i32::from(full) / 2).abs() <= 2,
            "{half} vs {full}"
        );
        // The airbrush is soft: the centre is denser than the edge.
        let mut a = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut a, &line(BrushKind::Airbrush, 40.0, 1.0));
        assert!(a.pixel(50, 50).unwrap().alpha() > a.pixel(50, 65).unwrap().alpha());
        assert_eq!(a.pixel(50, 90).unwrap().alpha(), 0);
    }

    #[test]
    fn a_single_point_leaves_one_dab() {
        let s = Stroke {
            points: vec![StrokePoint::new(20.0, 20.0, 1.0)],
            ..line(BrushKind::Ink, 8.0, 1.0)
        };
        assert_eq!(stroke_dabs(&s).len(), 1);
        let mut p = Pixmap::new(40, 40).unwrap();
        render_stroke(&mut p, &s);
        assert_eq!(p.pixel(20, 20).unwrap().alpha(), 255);
        assert_eq!(p.pixel(30, 20).unwrap().alpha(), 0);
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

    fn coverage(p: &Pixmap, x: u32, y: u32) -> u8 {
        p.pixel(x, y).unwrap().alpha()
    }

    #[test]
    fn a_solid_brush_whose_opacity_follows_pressure_does_not_darken_where_it_crosses() {
        // A loop that crosses itself at (50, 50), at half pressure.
        let mut s = line(BrushKind::Marker, 12.0, 1.0);
        s.points = [
            (20.0, 50.0),
            (80.0, 50.0),
            (80.0, 20.0),
            (50.0, 20.0),
            (50.0, 80.0),
        ]
        .into_iter()
        .map(|(x, y)| StrokePoint::new(x, y, 0.5))
        .collect();
        s.dynamics = Some(Dynamics {
            pressure: crate::model::PressureDrives::Opacity,
            tilt: false,
        });
        assert_eq!(BrushParams::of(&s).mode(), DabMode::Strongest);
        let mut p = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut p, &s);
        let crossing = coverage(&p, 50, 50);
        let alone = coverage(&p, 30, 50);
        assert!(alone > 100 && alone < 200, "half pressure: {alone}");
        assert!(crossing.abs_diff(alone) <= 2, "{crossing} vs {alone}");
        // Full pressure is darker than half.
        for pt in &mut s.points {
            pt.pressure = 1.0;
        }
        let mut full = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut full, &s);
        assert!(coverage(&full, 30, 50) > alone);
    }

    #[test]
    fn pressure_drives_size_opacity_or_both() {
        let size = BrushParams::new(BrushKind::Ink, 10.0);
        assert!(size.radius(0.2) < size.radius(1.0));
        assert_eq!(size.dab_alpha(0.2), 1.0);
        let opacity = size.with_dynamics(Dynamics {
            pressure: crate::model::PressureDrives::Opacity,
            tilt: false,
        });
        assert_eq!(opacity.radius(0.2), opacity.radius(1.0));
        assert!(opacity.dab_alpha(0.2) < opacity.dab_alpha(1.0));
        let both = size.with_dynamics(Dynamics {
            pressure: crate::model::PressureDrives::Both,
            tilt: false,
        });
        assert!(both.radius(0.2) < both.radius(1.0));
        assert!(both.dab_alpha(0.2) < both.dab_alpha(1.0));
        // The airbrush's classic response: pressure drives its flow, not its size.
        let air = BrushParams::new(BrushKind::Airbrush, 40.0);
        assert_eq!(air.radius(0.1), air.radius(1.0));
        assert!(air.dab_alpha(0.1) < air.dab_alpha(1.0));
    }

    #[test]
    fn a_leaning_pencil_shades_broader_and_softer() {
        let mut upright = line(BrushKind::Pencil, 4.0, 1.0);
        upright.dynamics = Some(Dynamics::default_for(BrushKind::Pencil));
        let mut leaning = upright.clone();
        for pt in &mut leaning.points {
            pt.tilt = Some((0.8, 0.0));
        }
        let width = |s: &Stroke| {
            let mut p = Pixmap::new(100, 100).unwrap();
            render_stroke(&mut p, s);
            (0..100).filter(|y| coverage(&p, 50, *y) > 8).count()
        };
        let peak = |s: &Stroke| {
            let mut p = Pixmap::new(100, 100).unwrap();
            render_stroke(&mut p, s);
            coverage(&p, 50, 50)
        };
        assert!(
            width(&leaning) > width(&upright) * 2,
            "{} vs {}",
            width(&leaning),
            width(&upright)
        );
        assert!(peak(&leaning) < peak(&upright));
        // Without tilt shading (the classic pencil), tilt changes nothing.
        let mut classic = leaning.clone();
        classic.dynamics = None;
        assert_eq!(width(&classic), width(&upright));
    }
}

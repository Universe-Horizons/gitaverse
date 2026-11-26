//! Stroke rasterization on tiny-skia pixmaps (premultiplied RGBA).
//!
//! A stroke is a Catmull-Rom curve through its samples, walked at a spacing proportional to the
//! brush radius; each step places a *dab* whose radius and alpha come from the pressure
//! ([`BrushParams`]). The dabs of one stroke go into a scratch buffer the size of the stroke's
//! bounds, which is then composited with the stroke opacity (`destination-out` for the
//! eraser). Two ways a dab reaches the scratch ([`DabMode`]):
//!
//! - **Strongest** (ink pen, marker, eraser, pencil): each pixel keeps the strongest coverage
//!   any dab of the stroke gave it. A stroke does not darken where it crosses or retraces
//!   itself, a single dab (an i dot, a period) reaches the full coverage of its pressure, and
//!   the stroke opacity applies to the whole stroke (a marker stays flat; an eraser at 50 %
//!   removes half everywhere). Separate strokes still build up over each other. Every dab
//!   after the first is swept from the one before it (a *capsule*: radius, alpha, softness and
//!   grain threshold go linearly from one end to the other), so the outline is smooth instead
//!   of a chain of scallops.
//! - **Built up** (airbrush): soft round dabs blended one over the other, so slow or repeated
//!   passes deepen. Each blend rounds to 8 bits with a dithered offset, so faint dabs do not
//!   stack rounding contours into a pattern.
//!
//! What pressure drives comes from the stroke's [`Dynamics`]: the width, the opacity or both,
//! and how much each changes from the stroke's [`Engine`]. The classic engine is the response
//! of every stroke saved before engine 2 and stays as it was; engine 2 (new strokes) gives
//! every brush a response you can see:
//!
//! | Brush | Engine | Radius (share of half the size) | Coverage before the stroke opacity |
//! |---|---|---|---|
//! | Pencil | classic | 0.5 + 0.5p | 0.10 + 0.90·p^0.88 |
//! | Pencil | 2 | 0.35 + 0.65p | through (0, 0.08), (0.1, 0.24), (0.35, 0.64), (0.6, 0.88), (1, 1) |
//! | Ink | both | 0.15 + 0.85p | 0.08 + 0.92p |
//! | Marker | classic | 0.8 + 0.2p | 0.08 + 0.92p |
//! | Marker | 2 | 0.4 + 0.6p | 0.25 + 0.75p |
//! | Airbrush | classic | 0.3 + 0.7p | 0.04 + 0.36p, spread over every overlapping dab |
//! | Airbrush | 2 | 0.6 + 0.4p | 0.08 + 0.32p, reached in one pass at the centre |
//! | Eraser | both | 0.4 + 0.6p | 0.08 + 0.92p |
//!
//! A factor applies only when pressure drives that property (otherwise it is taken at full
//! pressure). With tilt shading a pen laid nearly flat broadens and lightens the dabs a little
//! (the pencil's side); a normal writing grip changes nothing. The pencil's paper grain is a
//! texture fixed to the canvas (the `grain` module): a light touch marks mostly the paper's
//! ridges, firmer pressure fills the pits, full pressure is solid.
//!
//! The position follows a centripetal Catmull-Rom curve through the samples; pressure and tilt
//! are interpolated linearly between them, so they never overshoot.
//!
//! The same [`Walker`] drives the full render ([`render_stroke`]) and the live, incremental
//! render of the stroke being drawn ([`draw_segment`], [`draw_tail`]); it carries the previous
//! dab across segments, and every mode combines dabs per pixel in a way that does not depend on
//! how they are split into batches, so the live stroke and the committed one have the same
//! pixels. A render at another scale ([`render_stroke_scaled`], [`render_stroke_view`]) walks
//! the stroke with its points and size scaled, and samples the grain at canvas coordinates.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "pixel arithmetic: coordinates are clamped to the target before every cast, and \
              colour channels to 0..=255"
)]

use tiny_skia::{BlendMode, Pixmap, PixmapPaint, Transform};

use crate::grain;
use crate::model::{BrushKind, Dynamics, Engine, FillRegion, Layer, Rgb8, Stroke, StrokePoint};
use crate::smoothing::catmull_rom_centripetal;

/// The pressure response of a brush at one size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushParams {
    /// The brush.
    pub kind: BrushKind,
    /// The diameter at full pressure.
    pub size: f32,
    /// What pressure drives, whether tilt shades, and the engine.
    pub dynamics: Dynamics,
}

/// The default diameter and opacity of each brush, in [`BrushKind::ALL`] order: pencil 3 at
/// 100 %, ink pen 6 at 100 %, marker 24 at 80 %, airbrush 80 at 60 %, eraser 30 at 100 %.
pub const BRUSH_DEFAULTS: [(f32, f32); 5] = [
    (3.0, 1.0),
    (6.0, 1.0),
    (24.0, 0.8),
    (80.0, 0.6),
    (30.0, 1.0),
];

/// How a stroke's dabs reach the pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DabMode {
    /// Every dab is fully opaque and each pixel keeps the strongest coverage: overlaps do not
    /// darken (ink, marker, eraser whose pressure drives the width).
    OnePath,
    /// Dabs are blended one over the other: slow or repeated passes deepen (airbrush).
    BuildUp,
    /// Each pixel keeps the strongest dab that touched it: the opacity follows the pressure
    /// and overlaps within the stroke still do not darken (pencil; ink, marker, eraser whose
    /// pressure drives the opacity).
    Strongest,
}

/// Engine 2's pencil coverage over pressure, `(pressure, coverage)`, linear between: a faint
/// line at the lightest touch, about two thirds dark at a writing grip (0.35), solid at full
/// pressure.
pub const PENCIL_V2_ALPHA: [(f32, f32); 5] = [
    (0.0, 0.08),
    (0.1, 0.24),
    (0.35, 0.64),
    (0.6, 0.88),
    (1.0, 1.0),
];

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

    /// Whether the brush is a solid one (ink, marker, eraser): fully opaque dabs unless its
    /// pressure drives the opacity. (The pencil does not build up within a stroke either, but
    /// its pressure always shades it.)
    pub const fn is_solid(self) -> bool {
        matches!(
            self.kind,
            BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser
        )
    }

    /// How the dabs reach the pixels.
    pub const fn mode(self) -> DabMode {
        if matches!(self.kind, BrushKind::Airbrush) {
            DabMode::BuildUp
        } else if !self.is_solid() || self.dynamics.pressure.opacity() {
            DabMode::Strongest
        } else {
            DabMode::OnePath
        }
    }

    const fn v2(self) -> bool {
        matches!(self.dynamics.engine, Engine::V2)
    }

    /// The dab radius at `pressure`.
    pub fn radius(self, pressure: f32) -> f32 {
        let p = if self.dynamics.pressure.size() {
            pressure.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let half = self.size * 0.5;
        let factor = match (self.kind, self.v2()) {
            (BrushKind::Pencil, false) => pencil_width(p),
            (BrushKind::Pencil, true) => 0.35 + 0.65 * p,
            (BrushKind::Ink, _) => 0.15 + 0.85 * p,
            (BrushKind::Marker, false) => 0.8 + 0.2 * p,
            (BrushKind::Airbrush, false) => 0.3 + 0.7 * p,
            (BrushKind::Airbrush, true) => 0.6 + 0.4 * p,
            // Engine 2's marker narrows like the eraser.
            (BrushKind::Marker, true) | (BrushKind::Eraser, _) => 0.4 + 0.6 * p,
        };
        (half * factor).max(0.35)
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
        match (self.kind, self.v2()) {
            // Graphite darkens with pressure, from a faint grey at a light touch to solid
            // black (each pixel keeps its strongest dab, so this is the line's darkness).
            (BrushKind::Pencil, false) => pencil_alpha(p),
            (BrushKind::Pencil, true) => grain::piecewise(&PENCIL_V2_ALPHA, p),
            (BrushKind::Airbrush, false) => 0.04 + 0.36 * p,
            // A light touch still leaves a visible mist; full pressure reaches the same flow.
            (BrushKind::Airbrush, true) => 0.08 + 0.32 * p,
            (BrushKind::Marker, true) => 0.25 + 0.75 * p,
            (BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser, _) => 0.08 + 0.92 * p,
        }
    }

    /// The alpha of one dab at `pressure`, before the stroke opacity. Built-up brushes divide
    /// the target coverage by the number of dabs that overlap a pixel, so the look does not
    /// depend on the spacing (engine 2's airbrush counts the overlap under its soft falloff, so
    /// one pass reaches the target at its centre); the others reach the target with a single
    /// dab.
    pub fn dab_alpha(self, pressure: f32) -> f32 {
        match self.mode() {
            DabMode::OnePath => 1.0,
            DabMode::Strongest => self.target(pressure),
            DabMode::BuildUp => {
                let target = self.target(pressure);
                let r = self.radius(pressure);
                let overlap = if self.v2() {
                    (2.0 * r / (3.0 * self.spacing(r))).max(1.0)
                } else {
                    (2.0 * r / self.spacing(r)).max(1.0)
                };
                1.0 - (1.0 - target).powf(1.0 / overlap)
            }
        }
    }

    /// The dab at sample `s` (`[x, y, pressure, tilt_x, tilt_y]`). With tilt shading, only a
    /// pen leaning past [`TILT_FROM`] shades: eased in, the dab broadens up to 1.3 times and
    /// lightens up to 15 %, and its edge softens only when the pen lies nearly flat. A normal
    /// writing grip (a lean around 0.5 to 0.7) draws exactly as without tilt.
    fn dab(self, s: [f32; 5]) -> Dab {
        let mut radius = self.radius(s[2]);
        let mut alpha = self.dab_alpha(s[2]);
        let mut softness = 0.0;
        if self.dynamics.tilt {
            let lean = s[3].hypot(s[4]);
            let k = grain::smoothstep(TILT_FROM, 1.0, lean);
            if k > 0.0 {
                radius *= 1.0 + 0.3 * k;
                alpha *= 1.0 - 0.15 * k;
                softness = 0.4 * grain::smoothstep(TILT_FLAT, 1.0, lean);
            }
        }
        // The paper tooth shades with the pressure that shades the line: none when pressure
        // drives only the width (a full-darkness line).
        let tooth = if self.kind == BrushKind::Pencil && self.dynamics.pressure.opacity() {
            grain::threshold(self.dynamics.engine, s[2].clamp(0.0, 1.0))
        } else {
            None
        };
        Dab {
            x: s[0],
            y: s[1],
            radius,
            alpha,
            softness,
            tooth,
        }
    }
}

/// The lean (0 upright, 1 flat) from which tilt shading starts.
pub const TILT_FROM: f32 = 0.75;
/// The lean from which tilt shading also softens the dab's edge (the pen nearly flat).
const TILT_FLAT: f32 = 0.92;

/// The classic pencil's width at zero pressure, as a share of its size (full pressure draws the
/// whole size): a light touch draws a line half as wide.
pub const PENCIL_MIN_WIDTH: f32 = 0.5;
/// The classic pencil's darkness (dab alpha) at zero pressure; full pressure reaches 1.
pub const PENCIL_MIN_ALPHA: f32 = 0.10;
/// The exponent of the classic pencil's darkness over pressure: a little under 1, nearly
/// straight, so a writing grip still reads clearly while a light touch stays faint.
pub const PENCIL_ALPHA_EXP: f32 = 0.88;

/// Below this render scale (a page thumbnail, the spread's pictures, a layer thumbnail), one
/// pixel spans several canvas pixels of paper tooth: the pencil's grain is drawn as its average
/// over the paper (an even, lighter tone that follows pressure) instead of per pixel, where it
/// would alias into gaps and a darkness that no longer rises with pressure. Rendering only:
/// the stored strokes are the same.
pub const GRAIN_FINE_SCALE: f32 = 0.5;

/// The classic pencil's width factor at pressure `p` (0 to 1): the share of its size it draws.
fn pencil_width(p: f32) -> f32 {
    PENCIL_MIN_WIDTH + (1.0 - PENCIL_MIN_WIDTH) * p
}

/// The classic pencil's darkness (dab alpha) at pressure `p` (0 to 1).
fn pencil_alpha(p: f32) -> f32 {
    (PENCIL_MIN_ALPHA + (1.0 - PENCIL_MIN_ALPHA) * p.powf(PENCIL_ALPHA_EXP)).min(1.0)
}

/// The pencil's response (pressure drives width and darkness, no tilt) with `engine` at
/// pressure `p` after the pressure curve: the radius factor (the share of half the size), the
/// dab alpha (the darkness of a ridge pixel) and the paper grain threshold (`None` where it is
/// solid). For tests and the handwriting harness.
#[doc(hidden)]
pub fn pencil_response_of(engine: Engine, p: f32) -> (f32, f32, Option<f32>) {
    let params = BrushParams::new(BrushKind::Pencil, 2.0).with_dynamics(Dynamics {
        engine,
        ..Dynamics::classic(BrushKind::Pencil)
    });
    let p = p.clamp(0.0, 1.0);
    (
        params.radius(p),
        params.dab_alpha(p),
        grain::threshold(engine, p),
    )
}

/// The classic pencil's response at pressure `p` (see [`pencil_response_of`]): the radius
/// factor (0.5 to 1), the dab alpha (0.10 to 1) and the grain threshold.
#[doc(hidden)]
pub fn pencil_response(p: f32) -> (f32, f32, Option<f32>) {
    pencil_response_of(Engine::Classic, p)
}

/// The share of a classic pencil dab's coverage that canvas pixel `(x, y)` keeps at pressure
/// `p` at canvas resolution (1 everywhere where the paper is marked solid). For tests and the
/// handwriting harness.
#[doc(hidden)]
pub fn pencil_grain_factor(p: f32, x: i32, y: i32) -> f32 {
    pencil_grain_factor_of(Engine::Classic, p, x, y)
}

/// As [`pencil_grain_factor`], with `engine`.
#[doc(hidden)]
pub fn pencil_grain_factor_of(engine: Engine, p: f32, x: i32, y: i32) -> f32 {
    grain::threshold(engine, p).map_or(1.0, |t| {
        grain::kept(
            t,
            grain::SOFTNESS,
            grain::grain_at(x as f32 + 0.5, y as f32 + 0.5),
        )
    })
}

impl BrushParams {
    /// Whether the dabs keep the strongest coverage per pixel (every mode but build-up).
    pub const fn strongest(self) -> bool {
        !matches!(self.mode(), DabMode::BuildUp)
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
    /// The paper grain threshold (the pencil at less than full pressure): only pixels whose
    /// grain lies above it get the dab's coverage. `None` for a solid dab.
    pub tooth: Option<f32>,
}

/// Walks a stroke's curve and places dabs; it carries the distance to the next dab and the
/// last dab placed across segments, so a stroke can be walked a segment at a time while it is
/// drawn (and the first dab of a segment swept from the last of the one before).
#[derive(Debug, Clone, Copy, Default)]
pub struct Walker {
    to_next: f32,
    started: bool,
    prev: Option<Dab>,
}

/// Steps per pixel of chord when a segment is flattened.
const FLATTEN_STEP: f32 = 0.5;

impl Walker {
    /// A walker at the start of a stroke.
    pub fn new() -> Self {
        Self::default()
    }

    /// The last dab placed (the start of the next capsule).
    pub fn prev(&self) -> Option<Dab> {
        self.prev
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
        self.walk(params, points, i, &mut |_, d| emit(d));
    }

    /// As [`Walker::segment`], also giving each dab's sample (`[x, y, pressure, tilt_x,
    /// tilt_y]`). The position follows a centripetal Catmull-Rom curve; pressure and tilt go
    /// linearly from one point to the next (a spline would overshoot them), clamped to their
    /// ranges.
    fn walk(
        &mut self,
        params: BrushParams,
        points: &[StrokePoint],
        i: usize,
        emit: &mut impl FnMut([f32; 5], Dab),
    ) {
        let n = points.len();
        if n == 0 || i >= n {
            return;
        }
        let c = |p: &StrokePoint| {
            let (tx, ty) = p.tilt.unwrap_or((0.0, 0.0));
            [
                p.x,
                p.y,
                p.pressure.clamp(0.0, 1.0),
                tx.clamp(-1.0, 1.0),
                ty.clamp(-1.0, 1.0),
            ]
        };
        let xy = |s: [f32; 5]| [s[0], s[1]];
        let p1 = c(&points[i]);
        if !self.started {
            self.started = true;
            let first = params.dab(p1);
            self.to_next = params.spacing(first.radius);
            self.prev = Some(first);
            emit(p1, first);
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
            let u = j as f32 / steps as f32;
            let pos = catmull_rom_centripetal(xy(p0), xy(p1), xy(p2), xy(p3), u);
            let mut cur = [pos[0], pos[1], 0.0, 0.0, 0.0];
            for k in 2..5 {
                cur[k] = p1[k] + (p2[k] - p1[k]) * u;
            }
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
                self.prev = Some(dab);
                emit(s, dab);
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
        let r = d.radius.max(0.5) + 1.0;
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

    /// Width.
    pub fn width(self) -> u32 {
        (self.x1 - self.x0).max(0) as u32
    }

    /// Height.
    pub fn height(self) -> u32 {
        (self.y1 - self.y0).max(0) as u32
    }
}

/// The bounds of `dabs` (and of `prev`, the dab the first one is swept from), `None` when
/// there are none.
pub fn dabs_bounds(dabs: &[Dab], prev: Option<&Dab>) -> Option<PixelRect> {
    dabs.iter()
        .chain(prev.filter(|_| !dabs.is_empty()))
        .map(PixelRect::of_dab)
        .reduce(PixelRect::union)
}

/// Where a target's pixels lie in a render: its pixel `(0, 0)` is pixel `offset` of a render
/// at `scale` pixels per canvas pixel (the grain is sampled at canvas coordinates).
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

/// A dab's radius and alpha as drawn: one narrower than half a pixel keeps its ink as alpha.
fn drawn(d: &Dab) -> (f32, f32) {
    if d.radius < 0.5 {
        (0.5, d.alpha * (d.radius * 2.0) * (d.radius * 2.0))
    } else {
        (d.radius, d.alpha)
    }
}

/// Turns a strongest-coverage scratch (only its alpha is drawn, see [`blit_capsule`]) into
/// pixels of `color` at their alpha, premultiplied.
pub fn colorize(p: &mut Pixmap, color: Rgb8) {
    let (sr, sg, sb) = (
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
    );
    for px in p.data_mut().as_chunks_mut::<4>().0 {
        let a = f32::from(px[3]);
        px[0] = (sr * a).round() as u8;
        px[1] = (sg * a).round() as u8;
        px[2] = (sb * a).round() as u8;
    }
}

/// Draws the capsule swept from dab `a` to dab `b` (a disc when they are the same) into a
/// strongest-coverage scratch: each pixel keeps the strongest alpha any capsule of the stroke
/// gave it, so the stroke does not darken where it crosses itself, its tone changes smoothly
/// where pressure changes it, and the order dabs are drawn in does not matter (one stroke has
/// one colour: the colour channels stay 0 until [`colorize`] writes it); `soft`
/// gives the airbrush's falloff (otherwise each end's own `softness` blends between the hard
/// and the soft edge). Radius, alpha, softness and grain threshold go linearly from `a` to `b`
/// along the pixel's projection on the segment between their centres. Hand-written rather than
/// a tiny-skia path per dab: a stroke places hundreds of small dabs.
fn blit_capsule(target: &mut Pixmap, a: &Dab, b: &Dab, soft: bool, grid: Grid) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    let (ox, oy) = (grid.offset.0 as f32, grid.offset.1 as f32);
    let (ax, ay) = (a.x - ox, a.y - oy);
    let (bx, by) = (b.x - ox, b.y - oy);
    let (ra, aa) = drawn(a);
    let (rb, ab) = drawn(b);
    let soft_of = |d: &Dab| {
        if soft {
            1.0
        } else {
            d.softness.clamp(0.0, 1.0)
        }
    };
    let (sa, sb) = (soft_of(a), soft_of(b));
    let gw = grain::SOFTNESS;
    let grained = a.tooth.is_some() || b.tooth.is_some();
    // A solid end counts as the threshold that keeps every pixel. Between texel centres (any
    // scale but 1) the threshold keeping the same share of the paper.
    let fine = |t: f32| {
        if (grid.scale - 1.0).abs() < f32::EPSILON {
            t
        } else {
            grain::fine_threshold(t)
        }
    };
    let (ta, tb) = (
        a.tooth.map_or(-2.0 * gw, fine),
        b.tooth.map_or(-2.0 * gw, fine),
    );
    let reach = ra.max(rb) + 1.0;
    let x0 = ((ax.min(bx) - reach).floor() as i32).max(0);
    let y0 = ((ay.min(by) - reach).floor() as i32).max(0);
    let x1 = ((ax.max(bx) + reach).ceil() as i32).min(w - 1);
    let y1 = ((ay.max(by) + reach).ceil() as i32).min(h - 1);
    if x0 > x1 || y0 > y1 {
        return;
    }
    let (dx, dy) = (bx - ax, by - ay);
    let l2 = dx * dx + dy * dy;
    let inv = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
    let inv_scale = 1.0 / grid.scale;
    let stride = w as usize * 4;
    let data = target.data_mut();
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        let row = y as usize * stride;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let t = (((px - ax) * dx + (py - ay) * dy) * inv).clamp(0.0, 1.0);
            let (cx, cy) = (ax + dx * t, ay + dy * t);
            let (ex, ey) = (px - cx, py - cy);
            let d = (ex * ex + ey * ey).sqrt();
            let r = ra + (rb - ra) * t;
            let hard = (r - d + 0.5).clamp(0.0, 1.0);
            let softness = sa + (sb - sa) * t;
            let mut coverage = if softness > 0.0 {
                let f = (1.0 - d / r).clamp(0.0, 1.0);
                hard + (f * f - hard) * softness
            } else {
                hard
            };
            if coverage <= 0.0 {
                continue;
            }
            if grained {
                let tooth = ta + (tb - ta) * t;
                let g = grain::grain_at(
                    ((x + grid.offset.0) as f32 + 0.5) * inv_scale,
                    ((y + grid.offset.1) as f32 + 0.5) * inv_scale,
                );
                coverage *= grain::kept(tooth, gw, g);
            }
            let s = (aa + (ab - aa) * t) * coverage;
            let a8 = (s * 255.0).round().min(255.0) as u8;
            let i = row + x as usize * 4 + 3;
            if a8 > data[i] {
                data[i] = a8;
            }
        }
    }
}

/// A rounding offset from 0 to 1 for render pixel `(x, y)` under the dab placed at `seed` (an
/// integer hash: the same on every machine, whatever order or batches the dabs are drawn in).
fn dither(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h >> 8) as f32 / 16_777_216.0
}

/// Blends one round dab into `target` source-over (the airbrush's build-up): `soft` gives the
/// airbrush's falloff, and a dab's own `softness` (tilt shading) blends between the hard and the
/// soft edge. Each blend rounds to 8 bits with a dithered offset ([`dither`]) rather than to the
/// nearest level: a faint dab's edge rounded the same way at every pixel left contours that
/// many overlapping dabs stacked into a pattern along the stroke.
fn blit_disc_over(target: &mut Pixmap, dab: &Dab, color: Rgb8, soft: bool, grid: Grid) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    let cx = dab.x - grid.offset.0 as f32;
    let cy = dab.y - grid.offset.1 as f32;
    let (r, alpha) = drawn(dab);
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
    let seed = dab.x.to_bits() ^ dab.y.to_bits().rotate_left(16);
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
            let inv = 1.0 - sa;
            let d = dither(x + grid.offset.0, y + grid.offset.1, seed);
            // A colour channel never exceeds the alpha (premultiplied): both use the same offset.
            let blend =
                |src: f32, dst: u8| (src * sa * 255.0 + f32::from(dst) * inv + d).floor() as u8;
            px[0] = blend(sr, px[0]);
            px[1] = blend(sg, px[1]);
            px[2] = blend(sb, px[2]);
            px[3] = (sa * 255.0 + f32::from(px[3]) * inv + d).floor().min(255.0) as u8;
        }
    }
}

/// Blends `dabs` of a stroke with brush `params` into `target` (see [`Grid`]): each dab swept
/// from the one before it (the first from `prev`, the last dab of the stroke's earlier part,
/// when there is one) into a strongest-coverage scratch (alpha only until [`colorize`]), or
/// the airbrush's soft dabs built up in `color`.
pub fn blit_dabs(
    target: &mut Pixmap,
    dabs: &[Dab],
    prev: Option<&Dab>,
    params: BrushParams,
    color: Rgb8,
    grid: Grid,
) {
    if params.strongest() {
        let mut last = prev.copied();
        for d in dabs {
            blit_capsule(target, last.as_ref().unwrap_or(d), d, false, grid);
            last = Some(*d);
        }
    } else {
        let soft = params.kind == BrushKind::Airbrush;
        for d in dabs {
            blit_disc_over(target, d, color, soft, grid);
        }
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

/// `stroke` drawn at `scale`: its points and size scaled (a dab narrower than a pixel keeps its
/// ink as coverage, see [`blit_dabs`]).
pub fn scaled_stroke(stroke: &Stroke, scale: f32) -> Stroke {
    Stroke {
        brush: stroke.brush,
        color: stroke.color,
        size: (stroke.size * scale).max(0.1),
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
    }
}

/// The dabs of `stroke` drawn at `scale` (in that render's pixels). Below
/// [`GRAIN_FINE_SCALE`] the pencil's grain is folded into the dab's alpha as its mean over the
/// paper.
pub fn view_dabs(stroke: &Stroke, scale: f32) -> Vec<Dab> {
    if (scale - 1.0).abs() < f32::EPSILON {
        return stroke_dabs(stroke);
    }
    let mut dabs = stroke_dabs(&scaled_stroke(stroke, scale));
    if scale < GRAIN_FINE_SCALE {
        // The paper tooth is finer than a pixel here: its average, not a per-pixel threshold.
        let w = grain::SOFTNESS;
        for d in &mut dabs {
            if let Some(tooth) = d.tooth.take() {
                d.alpha *= grain::mean_kept(tooth, w);
            }
        }
    }
    dabs
}

/// Rasterizes a stroke drawn at `scale` (a thumbnail, an export at 2×): its points and size
/// are scaled, so it stays sharp, and the grain is sampled at canvas coordinates; fills are
/// scaled by coverage.
pub fn render_stroke_scaled(target: &mut Pixmap, stroke: &Stroke, scale: f32) {
    if let Some(fill) = &stroke.fill {
        render_fill_scaled(target, fill, stroke.color, stroke.opacity, scale);
        return;
    }
    render_dabs(
        target,
        stroke,
        &view_dabs(stroke, scale),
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
    render_dabs(target, stroke, &view_dabs(stroke, grid.scale), grid);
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
    render_dabs(target, stroke, &stroke_dabs(stroke), Grid::canvas((0, 0)));
}

/// Blends `dabs` (placed along `stroke`, in the pixels of the render `grid` describes) onto
/// `target`, with the stroke's colour, opacity and blend mode (see [`render_stroke`]): into a
/// scratch the size of their bounds within the target, then composited.
pub fn render_dabs(target: &mut Pixmap, stroke: &Stroke, dabs: &[Dab], grid: Grid) {
    render_dab_runs(
        target,
        stroke,
        dabs,
        std::slice::from_ref(&(0..dabs.len())),
        grid,
    );
}

/// As [`render_dabs`], with only the dabs of `runs` (ranges of consecutive dabs, ascending, each
/// swept from the dab before it): a screen-resolution tile leaves out the dabs whose marks do
/// not reach it. The pixels are those [`render_dabs`] gives with all of `dabs`, as long as the
/// dabs left out touch no pixel of `target`.
pub fn render_dab_runs(
    target: &mut Pixmap,
    stroke: &Stroke,
    dabs: &[Dab],
    runs: &[std::ops::Range<usize>],
    grid: Grid,
) {
    if dabs.is_empty() || stroke.opacity <= 0.0 {
        return;
    }
    let params = BrushParams::of(stroke);
    let eraser = stroke.brush == BrushKind::Eraser;
    let before = |run: &std::ops::Range<usize>| run.start.checked_sub(1).and_then(|i| dabs.get(i));
    let Some(bounds) = runs
        .iter()
        .filter_map(|run| dabs_bounds(dabs.get(run.clone())?, before(run)))
        .reduce(PixelRect::union)
        .and_then(|b| {
            PixelRect {
                x0: b.x0 - grid.offset.0,
                y0: b.y0 - grid.offset.1,
                x1: b.x1 - grid.offset.0,
                y1: b.y1 - grid.offset.1,
            }
            .clamp(target.width(), target.height())
        })
    else {
        return;
    };
    let Some(mut scratch) = Pixmap::new(bounds.width(), bounds.height()) else {
        return;
    };
    let at = grid.at((grid.offset.0 + bounds.x0, grid.offset.1 + bounds.y0));
    for run in runs {
        if let Some(part) = dabs.get(run.clone()) {
            blit_dabs(&mut scratch, part, before(run), params, stroke.color, at);
        }
    }
    if params.strongest() {
        colorize(&mut scratch, stroke.color);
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
    let prev = walker.prev();
    let mut dabs = Vec::new();
    walker.segment(params, points, i, &mut |d| dabs.push(d));
    let bounds = dabs_bounds(&dabs, prev.as_ref())?.clamp(scratch.width(), scratch.height())?;
    blit_dabs(
        scratch,
        &dabs,
        prev.as_ref(),
        params,
        color,
        Grid::canvas((0, 0)),
    );
    Some(bounds)
}

/// The provisional end of a stroke being drawn: pixels that are shown over the live scratch
/// until the next input replaces them (see [`draw_tail`]).
#[derive(Debug, Clone)]
pub struct LiveTail {
    /// The tail's pixels at full opacity, premultiplied; its pixel `(0, 0)` is canvas pixel
    /// `(rect.x0, rect.y0)`.
    pub pixmap: Pixmap,
    /// Where it lies on the canvas (already inside it).
    pub rect: PixelRect,
    /// Whether it combines with the scratch by the strongest coverage (else source-over).
    pub strongest: bool,
}

/// Draws the provisional end of a stroke being drawn: the dabs of `segments` of each
/// `(params, points, walker)` (the walker is copied, so the final walk is not moved on), into
/// a tail of the canvas `width` × `height`; `None` when there is nothing to show. Every stroke
/// has the same colour and mode (a stroke and its mirror image).
pub fn draw_tail(
    parts: &[(BrushParams, &[StrokePoint], Walker, std::ops::Range<usize>)],
    color: Rgb8,
    width: u32,
    height: u32,
) -> Option<LiveTail> {
    let mut walked = Vec::new();
    for (params, points, walker, segments) in parts {
        let mut walker = *walker;
        let prev = walker.prev();
        let mut dabs = Vec::new();
        for i in segments.clone() {
            walker.segment(*params, points, i, &mut |d| dabs.push(d));
        }
        walked.push((*params, prev, dabs));
    }
    let params = parts.first()?.0;
    let rect = walked
        .iter()
        .filter_map(|(_, prev, dabs)| dabs_bounds(dabs, prev.as_ref()))
        .reduce(PixelRect::union)?
        .clamp(width, height)?;
    let mut pixmap = Pixmap::new(rect.width(), rect.height())?;
    for (p, prev, dabs) in &walked {
        blit_dabs(
            &mut pixmap,
            dabs,
            prev.as_ref(),
            *p,
            color,
            Grid::canvas((rect.x0, rect.y0)),
        );
    }
    Some(LiveTail {
        pixmap,
        rect,
        strongest: params.strongest(),
    })
}

/// Combines `rect` of the live scratch with `tail` (where they overlap) into a pixmap of
/// `rect`'s size: the strongest coverage of each pixel, or the tail over the scratch.
pub fn merge_tail(scratch: &Pixmap, rect: PixelRect, tail: &LiveTail) -> Option<Pixmap> {
    let r = tiny_skia::IntRect::from_xywh(rect.x0, rect.y0, rect.width(), rect.height())?;
    let mut out = scratch.clone_rect(r)?;
    let x0 = rect.x0.max(tail.rect.x0);
    let x1 = rect.x1.min(tail.rect.x1);
    let y0 = rect.y0.max(tail.rect.y0);
    let y1 = rect.y1.min(tail.rect.y1);
    if x0 >= x1 || y0 >= y1 {
        return Some(out);
    }
    let (ow, tw) = (out.width() as usize, tail.pixmap.width() as usize);
    let src = tail.pixmap.data();
    let dst = out.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let o = ((y - rect.y0) as usize * ow + (x - rect.x0) as usize) * 4;
            let t = ((y - tail.rect.y0) as usize * tw + (x - tail.rect.x0) as usize) * 4;
            let (d, s) = (&mut dst[o..o + 4], &src[t..t + 4]);
            if tail.strongest {
                // Alpha only (see `blit_capsule`): the strongest wins.
                if s[3] > d[3] {
                    d.copy_from_slice(s);
                }
            } else {
                let inv = 1.0 - f32::from(s[3]) / 255.0;
                for k in 0..4 {
                    d[k] = (f32::from(s[k]) + f32::from(d[k]) * inv).round().min(255.0) as u8;
                }
            }
        }
    }
    Some(out)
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

/// How the stroke being drawn is composited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveStyle {
    /// The stroke opacity.
    pub opacity: f32,
    /// `destination-out` (the eraser) instead of source-over.
    pub eraser: bool,
    /// The stroke's colour.
    pub color: Rgb8,
    /// Whether its scratch keeps the strongest coverage (see [`blit_capsule`]).
    pub strongest: bool,
}

/// Composites `rect` of the live scratch over `dst` with the stroke opacity (`destination-out`
/// for the eraser), with the provisional `tail` merged in where it overlaps.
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
    let Some(mut part) = part else {
        return;
    };
    if style.strongest {
        colorize(&mut part, style.color);
    }
    let (opacity, eraser) = (style.opacity, style.eraser);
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
            engine: Engine::Classic,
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
            engine: Engine::Classic,
        });
        assert_eq!(opacity.radius(0.2), opacity.radius(1.0));
        assert!(opacity.dab_alpha(0.2) < opacity.dab_alpha(1.0));
        let both = size.with_dynamics(Dynamics {
            pressure: crate::model::PressureDrives::Both,
            tilt: false,
            engine: Engine::Classic,
        });
        assert!(both.radius(0.2) < both.radius(1.0));
        assert!(both.dab_alpha(0.2) < both.dab_alpha(1.0));
        // The airbrush's classic response: pressure drives its flow, not its size.
        let air = BrushParams::new(BrushKind::Airbrush, 40.0);
        assert_eq!(air.radius(0.1), air.radius(1.0));
        assert!(air.dab_alpha(0.1) < air.dab_alpha(1.0));
    }

    #[test]
    fn a_pencil_shades_only_when_laid_nearly_flat() {
        let mut upright = line(BrushKind::Pencil, 4.0, 1.0);
        upright.dynamics = Some(Dynamics {
            tilt: true,
            ..Dynamics::classic(BrushKind::Pencil)
        });
        let leaning = |lean: f32| {
            let mut s = upright.clone();
            for pt in &mut s.points {
                pt.tilt = Some((lean * 0.8, lean * 0.6));
            }
            s
        };
        let render = |s: &Stroke| {
            let mut p = Pixmap::new(100, 100).unwrap();
            render_stroke(&mut p, s);
            p
        };
        let width = |s: &Stroke| {
            let p = render(s);
            (0..100).filter(|y| coverage(&p, 50, *y) > 8).count()
        };
        let peak = |s: &Stroke| coverage(&render(s), 50, 50);
        // A writing grip (a lean of 0.5 to 0.71) draws exactly as an upright pen.
        for lean in [0.3, 0.5, 0.71] {
            assert_eq!(
                render(&leaning(lean)).data(),
                render(&upright).data(),
                "{lean}"
            );
        }
        // Laid flat: broader (at most 1.3 times) and lighter (at most 15 %).
        let flat = leaning(1.0);
        let (wf, wu) = (width(&flat), width(&upright));
        assert!(
            wf > wu && wf as f32 <= wu as f32 * 1.3 + 1.0,
            "{wf} vs {wu}"
        );
        // (The peak also loses a little to the soft edge of a flat pen.)
        let (pf, pu) = (f32::from(peak(&flat)), f32::from(peak(&upright)));
        assert!(pf < pu && pf >= pu * 0.7, "{pf} vs {pu}");
        // Without tilt shading (the classic pencil), tilt changes nothing.
        let mut classic = flat.clone();
        classic.dynamics = None;
        assert_eq!(render(&classic).data(), render(&upright).data());
    }

    #[test]
    fn an_old_pencil_stroke_with_tilt_shading_still_renders() {
        // A pencil stroke as saved before tilt shading was off by default: tilt shading on,
        // the old opacity of 0.9, drawn at a writing grip (a lean of 0.71).
        let saved = r##"{"format": "gitaverse-imagination-drawing", "version": 1, "width": 100, "height": 40, "background": "#ffffff", "layers": [{"name": "Layer 1", "visible": true, "opacity": 1, "strokes": [{"brush": "pencil", "color": "#202020", "size": 3, "opacity": 0.9, "dynamics": "both+tilt", "points": [[10, 20, 0.5, 0.55, 0.45], [40, 22, 0.6, 0.55, 0.45], [70, 20, 0.5, 0.55, 0.45]]}]}]}"##;
        let nb = crate::format::from_json(saved.as_bytes()).unwrap();
        let s = &nb.pages[0].drawing.layers[0].strokes[0];
        assert!(s.dynamics().tilt);
        let mut p = Pixmap::new(100, 40).unwrap();
        render_stroke(&mut p, s);
        // At a writing grip, tilt shading changes nothing.
        let mut plain = s.clone();
        plain.dynamics = None;
        let mut q = Pixmap::new(100, 40).unwrap();
        render_stroke(&mut q, &plain);
        assert_eq!(p.data(), q.data());
        // As dark as a ridge pixel of a 0.6 press at that opacity (the paper tooth is nearly
        // filled in there), and narrow as a pencil line (0.8 of the size), not a pale smear.
        let column: Vec<u8> = (0..40).map(|y| coverage(&p, 40, y)).collect();
        let darkest = f32::from(*column.iter().max().unwrap()) / 255.0;
        let inked = column.iter().filter(|a| **a > 8).count();
        let (_, ridge, _) = pencil_response(0.6);
        assert!(darkest >= 0.9 * ridge * 0.95, "{column:?}");
        assert!(darkest <= 0.9 * ridge + 0.01, "{column:?}");
        assert!(inked <= 4, "{column:?}");
    }

    #[test]
    fn a_writing_grip_pencil_line_stays_readable() {
        // Handwriting at 0.35 (a light writing grip): its ridge pixels are at least 0.45 dark,
        // not the faint grey of a light touch.
        let mut s = line(BrushKind::Pencil, 3.0, BRUSH_DEFAULTS[0].1);
        for pt in &mut s.points {
            pt.pressure = 0.35;
        }
        let mut p = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut p, &s);
        let darkest = (20..80)
            .flat_map(|x| (40..60).map(move |y| (x, y)))
            .map(|(x, y)| coverage(&p, x, y))
            .max()
            .unwrap();
        assert!(f32::from(darkest) / 255.0 >= 0.45, "{darkest}");
        assert!(pencil_response(0.35).1 >= 0.45);
        // And darker as the pressure rises.
        let pencil = BrushParams::new(BrushKind::Pencil, 3.0);
        let mut last = 0.0;
        for i in 0..=10 {
            let a = pencil.dab_alpha(i as f32 / 10.0);
            assert!(a > last);
            last = a;
        }
    }

    #[test]
    fn a_pencil_does_not_darken_where_it_retraces_itself_and_its_dot_is_full() {
        let mut s = line(BrushKind::Pencil, 3.0, 1.0);
        // There and back along the same line, then across it.
        s.points = [
            (20.0, 50.0),
            (80.0, 50.0),
            (20.0, 50.5),
            (50.0, 20.0),
            (50.0, 80.0),
        ]
        .into_iter()
        .map(|(x, y)| StrokePoint::new(x, y, 0.5))
        .collect();
        let mut p = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut p, &s);
        let mut once = line(BrushKind::Pencil, 3.0, 1.0);
        once.points = vec![
            StrokePoint::new(20.0, 50.0, 0.5),
            StrokePoint::new(80.0, 50.0, 0.5),
        ];
        let mut q = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut q, &once);
        // The same pixels (the paper grain differs from pixel to pixel) after one pass and
        // after going over them two or three times. (The way back is half a pixel off, so its
        // edge may add a little.)
        for x in [30, 50] {
            let (over, single) = (coverage(&p, x, 50), coverage(&q, x, 50));
            assert!(over.abs_diff(single) <= 8, "{x}: {over} vs {single}");
        }
        // A dot (one point) reaches the line's darkness on the same pixel.
        let mut dot = line(BrushKind::Pencil, 3.0, 1.0);
        dot.points = vec![StrokePoint::new(30.5, 50.0, 0.5)];
        let mut d = Pixmap::new(100, 100).unwrap();
        render_stroke(&mut d, &dot);
        let (dot, single) = (coverage(&d, 30, 50), coverage(&q, 30, 50));
        assert!(dot.abs_diff(single) <= 2, "dot {dot} vs line {single}");
        // Separate strokes still build up.
        render_stroke(&mut q, &once);
        assert!(coverage(&q, 30, 50) > single);
    }

    #[test]
    fn interpolated_pressure_and_tilt_stay_between_their_points() {
        let pressures = [0.1, 1.0, 0.2, 0.9, 0.0, 1.0];
        let points: Vec<StrokePoint> = pressures
            .iter()
            .enumerate()
            .map(|(i, p)| StrokePoint {
                tilt: Some((*p, -*p)),
                ..StrokePoint::new(10.0 + i as f32 * 7.0, 30.0 + (i % 2) as f32 * 9.0, *p)
            })
            .collect();
        let params = BrushParams::new(BrushKind::Pencil, 6.0).with_dynamics(Dynamics {
            tilt: true,
            ..Dynamics::classic(BrushKind::Pencil)
        });
        let mut w = Walker::new();
        let mut count = 0;
        for i in 0..points.len() - 1 {
            let (a, b) = (pressures[i], pressures[i + 1]);
            let (lo, hi) = (a.min(b) - 1e-5, a.max(b) + 1e-5);
            w.walk(params, &points, i, &mut |s, _| {
                if count > 0 {
                    assert!(
                        s[2] >= lo && s[2] <= hi,
                        "segment {i}: {} not in {lo}..{hi}",
                        s[2]
                    );
                    assert!(s[3] >= lo && s[3] <= hi && -s[4] >= lo && -s[4] <= hi);
                }
                count += 1;
            });
        }
        assert!(count > 20);
    }

    /// The live render (segment by segment into a scratch, the last ones as a provisional
    /// tail merged over it) has the pixels of the committed stroke.
    fn live_matches_commit(stroke: &Stroke, split: usize) {
        let params = BrushParams::of(stroke);
        let mut committed = Pixmap::new(120, 120).unwrap();
        render_stroke(&mut committed, stroke);
        let mut scratch = Pixmap::new(120, 120).unwrap();
        let mut walker = Walker::new();
        for i in 0..split {
            draw_segment(
                &mut scratch,
                &mut walker,
                params,
                stroke.color,
                &stroke.points,
                i,
            );
        }
        let n = stroke.points.len();
        let tail = draw_tail(
            &[(params, &stroke.points, walker, split..n - 1)],
            stroke.color,
            120,
            120,
        );
        let mut live = Pixmap::new(120, 120).unwrap();
        let all = PixelRect {
            x0: 0,
            y0: 0,
            x1: 120,
            y1: 120,
        };
        composite_live(
            &mut live,
            &scratch,
            tail.as_ref(),
            all,
            LiveStyle {
                opacity: stroke.opacity,
                eraser: false,
                color: stroke.color,
                strongest: params.strongest(),
            },
        );
        let worst = live
            .data()
            .chunks(4)
            .zip(committed.data().chunks(4))
            .map(|(a, b)| a[3].abs_diff(b[3]))
            .max()
            .unwrap();
        assert!(
            worst <= 2,
            "{:?}: live and committed differ by {worst}",
            stroke.brush
        );
    }

    fn wavy(brush: BrushKind, size: f32, opacity: f32) -> Stroke {
        let mut s = line(brush, size, opacity);
        s.points = (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                // Uneven spacing, varying pressure.
                let u = t * t * 0.5 + t * 0.5;
                StrokePoint::new(
                    10.0 + u * 95.0,
                    60.0 + (t * 9.0).sin() * 30.0,
                    0.3 + 0.6 * t,
                )
            })
            .collect();
        s
    }

    #[test]
    fn the_live_stroke_has_the_pixels_of_the_committed_one() {
        for (brush, size, opacity) in [
            (BrushKind::Ink, 6.0, 1.0),
            (BrushKind::Marker, 24.0, 0.5),
            (BrushKind::Pencil, 3.0, 1.0),
            (BrushKind::Airbrush, 30.0, 0.6),
        ] {
            for dynamics in [None, Some(Dynamics::default_for(brush))] {
                let mut s = wavy(brush, size, opacity);
                s.dynamics = dynamics;
                for split in [0, 5, 37, 38] {
                    live_matches_commit(&s, split);
                }
            }
        }
    }

    #[test]
    fn walking_by_segments_matches_walking_at_once_for_every_brush_and_engine() {
        for brush in BrushKind::ALL {
            for dynamics in [Dynamics::classic(brush), Dynamics::default_for(brush)] {
                let mut s = wavy(brush, 12.0, 1.0);
                s.dynamics = Some(dynamics);
                let params = BrushParams::of(&s);
                let all = stroke_dabs(&s);
                // Walked a segment at a time, each segment's capsules start from the walker's
                // last dab: the same dabs, and the same pixels drawn in pieces.
                let mut w = Walker::new();
                let mut parts = Vec::new();
                let mut pieces = Pixmap::new(120, 120).unwrap();
                for i in 0..s.points.len() - 1 {
                    let prev = w.prev();
                    let mut seg = Vec::new();
                    w.segment(params, &s.points, i, &mut |d| seg.push(d));
                    blit_dabs(
                        &mut pieces,
                        &seg,
                        prev.as_ref(),
                        params,
                        s.color,
                        Grid::canvas((0, 0)),
                    );
                    parts.extend(seg);
                }
                assert_eq!(all, parts, "{brush:?}");
                let mut whole = Pixmap::new(120, 120).unwrap();
                blit_dabs(
                    &mut whole,
                    &all,
                    None,
                    params,
                    s.color,
                    Grid::canvas((0, 0)),
                );
                if params.strongest() {
                    assert!(whole.data() == pieces.data(), "{brush:?} {dynamics:?}");
                }
            }
        }
    }

    /// The widths and alphas of engine 2 (radius as a share of half the size; coverage before
    /// the stroke opacity), pressure driving both.
    #[test]
    fn engine_2_follows_its_tables() {
        let both = |brush| {
            BrushParams::new(brush, 2.0).with_dynamics(Dynamics {
                pressure: crate::model::PressureDrives::Both,
                tilt: false,
                engine: Engine::V2,
            })
        };
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        for (p, r, a) in [
            (0.0, 0.35, 0.08),
            (0.1, 0.415, 0.24),
            (0.35, 0.5775, 0.64),
            (0.6, 0.74, 0.88),
            (1.0, 1.0, 1.0),
        ] {
            let pencil = both(BrushKind::Pencil);
            assert!(
                close(pencil.radius(p), r) && close(pencil.dab_alpha(p), a),
                "pencil {p}"
            );
        }
        for p in [0.0, 0.3, 1.0] {
            let marker = both(BrushKind::Marker);
            assert!(close(marker.radius(p), 0.4 + 0.6 * p));
            assert!(close(marker.dab_alpha(p), 0.25 + 0.75 * p));
            let air = both(BrushKind::Airbrush);
            assert!(close(air.radius(p), (0.6 + 0.4 * p).max(0.35)));
            let ink = both(BrushKind::Ink);
            assert!(close(ink.radius(p), (0.15 + 0.85 * p).max(0.35)));
            let eraser = both(BrushKind::Eraser);
            assert!(close(eraser.radius(p), 0.4 + 0.6 * p));
        }
        // The airbrush reaches its flow in one pass at the centre: over the dabs that overlap
        // a pixel under the soft falloff, about 2r / (3 spacing) of them.
        let air = both(BrushKind::Airbrush);
        let r = air.radius(1.0);
        let overlap = 2.0 * r / (3.0 * air.spacing(r));
        assert!(close(air.dab_alpha(1.0), 1.0 - 0.6f32.powf(1.0 / overlap)));
        // A light touch still leaves a mist: 8 % of the flow, against the classic 4 %.
        let r0 = air.radius(0.0);
        let overlap0 = 2.0 * r0 / (3.0 * air.spacing(r0));
        assert!(close(
            air.dab_alpha(0.0),
            1.0 - 0.92f32.powf(1.0 / overlap0)
        ));
    }

    /// Ink per column of a line of `brush` at `p` with the brush's defaults.
    fn default_ink(brush: BrushKind, p: f32) -> f32 {
        let s = crate::editor::BrushSettings::default_for(brush);
        let mut l = line(brush, s.size, s.opacity);
        l.dynamics = Some(s.dynamics);
        l.color = Rgb8::new(0, 0, 0);
        l.points = (0..=160)
            .map(|i| StrokePoint::new(20.0 + i as f32 * 2.0, 100.3, p))
            .collect();
        let mut pm = Pixmap::new(380, 200).unwrap();
        if brush == BrushKind::Eraser {
            pm.fill(tiny_skia::Color::BLACK);
        }
        render_stroke(&mut pm, &l);
        let cols: Vec<f32> = (100..280)
            .map(|x| {
                (0..200)
                    .map(|y| {
                        let a = f32::from(coverage(&pm, x, y)) / 255.0;
                        if brush == BrushKind::Eraser {
                            1.0 - a
                        } else {
                            a
                        }
                    })
                    .sum()
            })
            .collect();
        cols.iter().sum::<f32>() / cols.len() as f32
    }

    #[test]
    fn every_brush_follows_pressure_by_default() {
        for brush in BrushKind::ALL {
            let ratio = default_ink(brush, 1.0) / default_ink(brush, 0.2);
            assert!(ratio >= 1.8, "{brush:?}: {ratio}");
        }
    }

    #[test]
    fn width_alpha_and_darkness_rise_with_pressure_on_every_brush_and_engine() {
        for brush in BrushKind::ALL {
            for engine in [Engine::Classic, Engine::V2] {
                let params = BrushParams::new(brush, 10.0).with_dynamics(Dynamics {
                    pressure: crate::model::PressureDrives::Both,
                    tilt: false,
                    engine,
                });
                let mut last = (0.0, 0.0, 0.0);
                for i in 0..=100 {
                    let p = i as f32 / 100.0;
                    let (r, a) = (params.radius(p), params.dab_alpha(p));
                    let kept = if brush == BrushKind::Pencil {
                        grain::threshold(engine, p)
                            .map_or(1.0, |t| grain::mean_kept(t, grain::SOFTNESS))
                    } else {
                        1.0
                    };
                    let dark = a * kept;
                    assert!(
                        r >= last.0 && a >= last.1 && dark >= last.2 - 1e-6,
                        "{brush:?} {engine:?} {p}"
                    );
                    last = (r, a, dark);
                }
            }
        }
    }

    #[test]
    fn engine_2_does_not_darken_where_a_stroke_crosses_itself() {
        for brush in [BrushKind::Marker, BrushKind::Pencil] {
            let mut s = line(
                brush,
                if brush == BrushKind::Marker {
                    12.0
                } else {
                    8.0
                },
                1.0,
            );
            s.dynamics = Some(Dynamics {
                pressure: crate::model::PressureDrives::Both,
                ..Dynamics::default_for(brush)
            });
            // Full pressure: solid paper for the pencil (the grain would vary per pixel).
            s.points = [
                (20.0, 50.0),
                (80.0, 50.0),
                (80.0, 20.0),
                (50.0, 20.0),
                (50.0, 80.0),
            ]
            .into_iter()
            .map(|(x, y)| {
                StrokePoint::new(x, y, if brush == BrushKind::Pencil { 1.0 } else { 0.7 })
            })
            .collect();
            let mut p = Pixmap::new(100, 100).unwrap();
            render_stroke(&mut p, &s);
            let (crossing, alone) = (coverage(&p, 50, 50), coverage(&p, 30, 50));
            assert!(alone > 100, "{brush:?}: {alone}");
            assert!(
                crossing.abs_diff(alone) <= 2,
                "{brush:?}: {crossing} vs {alone}"
            );
        }
    }

    #[test]
    fn a_marker_ring_has_a_smooth_outer_edge() {
        // A marker of radius 30 along a ring of radius 80 (as a fast circle is sampled): the
        // outer edge's radius, from the ink integrated outward, varies by under 0.6 px.
        let mut s = line(BrushKind::Marker, 60.0, 1.0);
        s.dynamics = Some(Dynamics::default_for(BrushKind::Marker));
        let c = 160.0;
        s.points = (0..=110)
            .map(|i| {
                let a = i as f32 / 96.0 * std::f32::consts::TAU;
                StrokePoint::new(c + 80.0 * a.cos(), c + 80.0 * a.sin(), 1.0)
            })
            .collect();
        let mut p = Pixmap::new(320, 320).unwrap();
        render_stroke(&mut p, &s);
        let at = |x: f32, y: f32| {
            let (u, v) = (x - 0.5, y - 0.5);
            let (x0, y0) = (u.floor(), v.floor());
            let (fx, fy) = (u - x0, v - y0);
            let px = |x: f32, y: f32| f32::from(coverage(&p, x as u32, y as u32)) / 255.0;
            let top = px(x0, y0) + (px(x0 + 1.0, y0) - px(x0, y0)) * fx;
            let bottom = px(x0, y0 + 1.0) + (px(x0 + 1.0, y0 + 1.0) - px(x0, y0 + 1.0)) * fx;
            top + (bottom - top) * fy
        };
        let radii: Vec<f32> = (0..600)
            .map(|k| {
                let a = 1.0 + 4.0 * k as f32 / 600.0;
                let mut edge = 0.0;
                let mut t = 80.0;
                while t < 115.0 {
                    edge += at(c + t * a.cos(), c + t * a.sin()) * 0.125;
                    t += 0.125;
                }
                edge
            })
            .collect();
        let (lo, hi) = radii
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), r| (l.min(*r), h.max(*r)));
        assert!(hi - lo <= 0.6, "{}", hi - lo);
    }

    #[test]
    fn the_grain_looks_the_same_at_every_scale() {
        // A pencil line at 0.3 drawn at scale 2 and box-downsampled to canvas pixels follows
        // the line drawn at canvas resolution: the grain is fixed to the canvas.
        let mut s = line(BrushKind::Pencil, 6.0, 1.0);
        s.dynamics = Some(Dynamics::default_for(BrushKind::Pencil));
        s.color = Rgb8::new(0, 0, 0);
        s.points = (0..=100)
            .map(|i| StrokePoint::new(10.0 + i as f32 * 1.8, 40.3, 0.3))
            .collect();
        let mut one = Pixmap::new(200, 80).unwrap();
        render_stroke(&mut one, &s);
        let mut two = Pixmap::new(400, 160).unwrap();
        render_stroke_scaled(&mut two, &s, 2.0);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for y in 30..51u32 {
            for x in 30..170u32 {
                a.push(f32::from(coverage(&one, x, y)) / 255.0);
                let sum: f32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .iter()
                    .map(|(dx, dy)| f32::from(coverage(&two, 2 * x + dx, 2 * y + dy)))
                    .sum();
                b.push(sum / 4.0 / 255.0);
            }
        }
        let n = a.len() as f32;
        let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
        let cov: f32 = a.iter().zip(&b).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let va: f32 = a.iter().map(|x| (x - ma).powi(2)).sum();
        let vb: f32 = b.iter().map(|y| (y - mb).powi(2)).sum();
        let r = cov / (va * vb).sqrt();
        assert!(r >= 0.9, "Pearson {r}");
        assert!((mb - ma).abs() <= 0.05 * ma, "mean darkness {ma} vs {mb}");
    }

    #[test]
    fn the_pencil_grain_is_paper_tooth_not_speckle() {
        // Along a line's centre row at a light and a writing pressure, neighbouring pixels
        // are alike (lag-1 autocorrelation 0.3 to 0.8), with both engines: tooth about a pixel
        // wide (a coarser one showed as holes in a thin line zoomed in), not speckle.
        for engine in [Engine::Classic, Engine::V2] {
            for p in [0.25, 0.4] {
                let mut s = line(BrushKind::Pencil, 3.0, 1.0);
                s.dynamics = Some(Dynamics {
                    engine,
                    ..Dynamics::classic(BrushKind::Pencil)
                });
                s.points = (0..=200)
                    .map(|i| StrokePoint::new(10.0 + i as f32 * 2.0, 50.5, p))
                    .collect();
                let mut pm = Pixmap::new(420, 100).unwrap();
                render_stroke(&mut pm, &s);
                let core: Vec<f32> = (30..390).map(|x| f32::from(coverage(&pm, x, 50))).collect();
                let m = core.iter().sum::<f32>() / core.len() as f32;
                let d: f32 = core.iter().map(|x| (x - m).powi(2)).sum();
                let lag: f32 = core
                    .windows(2)
                    .map(|w| (w[0] - m) * (w[1] - m))
                    .sum::<f32>()
                    / d;
                assert!((0.3..=0.8).contains(&lag), "{engine:?} {p}: {lag}");
            }
        }
    }

    /// Ink (alpha) summed down each column `x0..x1` of `p`.
    fn column_sums(p: &Pixmap, x0: u32, x1: u32) -> Vec<f32> {
        (x0..x1)
            .map(|x| {
                (0..p.height())
                    .map(|y| f32::from(coverage(p, x, y)) / 255.0)
                    .sum()
            })
            .collect()
    }

    fn variation(v: &[f32]) -> f32 {
        let m = v.iter().sum::<f32>() / v.len() as f32;
        let var = v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32;
        var.sqrt() / m.max(1e-6)
    }

    /// A line at constant `pressure` with samples at an uneven, non-integer spacing and a
    /// slight slope.
    fn uneven_line(brush: BrushKind, size: f32, pressure: f32) -> Stroke {
        let mut s = line(brush, size, 1.0);
        s.points = (0..30)
            .map(|i| {
                let x = 5.0 + i as f32 * 3.7 + (i % 3) as f32 * 0.9;
                StrokePoint::new(x, 50.3 + x * 0.01, pressure)
            })
            .collect();
        s
    }

    /// The column ink of `p` (columns 20 to 100), smoothed over 9 columns.
    fn smoothed_columns(p: &Pixmap) -> Vec<f32> {
        column_sums(p, 20, 100)
            .windows(9)
            .map(|w| w.iter().sum::<f32>() / 9.0)
            .collect()
    }

    #[test]
    fn a_constant_line_has_an_even_width_without_beads() {
        for (brush, size, pressure) in [
            (BrushKind::Ink, 6.0, 0.5),
            (BrushKind::Marker, 24.0, 0.5),
            // At full pressure the pencil has no paper grain: as even as the ink.
            (BrushKind::Pencil, 3.0, 1.0),
        ] {
            let mut p = Pixmap::new(120, 100).unwrap();
            render_stroke(&mut p, &uneven_line(brush, size, pressure));
            let v = variation(&smoothed_columns(&p));
            assert!(v <= 0.005, "{brush:?}: {v}");
        }
    }

    #[test]
    fn a_grainy_pencil_line_is_even_under_its_grain() {
        // At half pressure the paper grain varies from pixel to pixel. Its dabs alone (the
        // grain left out) are as even as the ink, and the grain is exactly the threshold
        // model: each pixel keeps `pencil_grain_factor` of that coverage.
        let s = uneven_line(BrushKind::Pencil, 3.0, 0.5);
        let mut grainy = Pixmap::new(120, 100).unwrap();
        render_stroke(&mut grainy, &s);
        let mut dabs = stroke_dabs(&s);
        assert!(dabs.iter().all(|d| d.tooth.is_some()));
        for d in &mut dabs {
            d.tooth = None;
        }
        let mut plain = Pixmap::new(120, 100).unwrap();
        blit_dabs(
            &mut plain,
            &dabs,
            None,
            BrushParams::of(&s),
            s.color,
            Grid::canvas((0, 0)),
        );
        let v = variation(&smoothed_columns(&plain));
        assert!(v <= 0.005, "without the grain: {v}");
        let mut worst: f32 = 0.0;
        for x in 0..120u32 {
            for y in 0..100u32 {
                let a = f32::from(coverage(&plain, x, y)) / 255.0;
                let expected = a * pencil_grain_factor(0.5, x as i32, y as i32);
                let got = f32::from(coverage(&grainy, x, y)) / 255.0;
                worst = worst.max((got - expected).abs());
            }
        }
        assert!(worst <= 1.5 / 255.0, "{worst}");
    }

    #[test]
    fn dabs_follow_unevenly_sampled_curves() {
        // A circle of radius 25 sampled every 12° and 24° in turn (a fast stroke at a low
        // rate): every dab stays close to the circle (a uniform spline strays 0.34 px).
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
        let worst = stroke_dabs(&s)
            .iter()
            .filter(|d| {
                let a = (d.y - 60.0)
                    .atan2(d.x - 60.0)
                    .to_degrees()
                    .rem_euclid(360.0);
                (45.0..315.0).contains(&a)
            })
            .map(|d| ((d.x - 60.0).hypot(d.y - 60.0) - 25.0).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.25, "{worst}");
    }

    // ---------------------------------------------------------------- the pencil's response

    /// One row of the pencil's target response (size 3, opacity 1, pressure drives both, no
    /// tilt, no taper).
    struct Target {
        /// The pressure after the curve.
        p: f32,
        /// The diameter as a share of the size.
        width: f32,
        /// The alpha of a ridge pixel.
        alpha: f32,
        /// The mean share of paper marked (low, high).
        grain: (f32, f32),
        /// Ink per column at size 3 (low, high).
        ink: (f32, f32),
    }

    const PENCIL_TABLE: [Target; 4] = [
        Target {
            p: 0.05,
            width: 0.525,
            alpha: 0.16,
            grain: (0.40, 0.45),
            ink: (0.10, 0.15),
        },
        Target {
            p: 0.20,
            width: 0.60,
            alpha: 0.31,
            grain: (0.65, 0.70),
            ink: (0.35, 0.45),
        },
        Target {
            p: 0.50,
            width: 0.75,
            alpha: 0.58,
            grain: (0.92, 0.96),
            ink: (1.2, 1.3),
        },
        Target {
            p: 1.00,
            width: 1.00,
            alpha: 1.00,
            grain: (1.0, 1.0),
            ink: (2.95, 3.0),
        },
    ];

    /// The mean share of a pencil dab's coverage the paper keeps at pressure `p`, over a
    /// 256 × 256 block of canvas pixels.
    fn mean_grain(p: f32) -> f32 {
        let mut sum = 0.0f64;
        for y in 0..256 {
            for x in 0..256 {
                sum += f64::from(pencil_grain_factor(p, x, y));
            }
        }
        (sum / 65536.0) as f32
    }

    /// The mean darkness of a pencil line's ridge at pressure `p`: its alpha times the share
    /// of the paper it marks.
    fn mean_darkness(p: f32) -> f32 {
        pencil_response(p).1 * mean_grain(p)
    }

    fn within(v: f32, target: f32, tolerance: f32) -> bool {
        (v - target).abs() <= target * tolerance
    }

    #[test]
    fn the_pencil_response_follows_the_table() {
        for Target {
            p, width, alpha, ..
        } in PENCIL_TABLE
        {
            let (w, a, tooth) = pencil_response(p);
            assert!(within(w, width, 0.10), "width at {p}: {w} vs {width}");
            assert!(within(a, alpha, 0.10), "alpha at {p}: {a} vs {alpha}");
            assert_eq!(tooth.is_none(), p >= 1.0, "{p}");
            // The brush's own radius and alpha are the response (size 3: half is 1.5).
            let pencil = BrushParams::new(BrushKind::Pencil, 3.0);
            assert!((pencil.radius(p) - 1.5 * w).abs() < 1e-6);
            assert!((pencil.dab_alpha(p) - a).abs() < 1e-6);
        }
        // Width, darkness and mean darkness all rise with every step of pressure.
        let mut last = (0.0, 0.0, 0.0);
        for i in 0..=100 {
            let p = i as f32 / 100.0;
            let (w, a, _) = pencil_response(p);
            let d = mean_darkness(p);
            assert!(
                w > last.0 && a > last.1 && d > last.2,
                "{p}: {w} {a} {d} vs {last:?}"
            );
            last = (w, a, d);
        }
        // A firm press against a light one.
        let alpha = |p: f32| pencil_response(p).1;
        assert!(
            alpha(1.0) / alpha(0.2) >= 2.8,
            "{}",
            alpha(1.0) / alpha(0.2)
        );
        let ratio = mean_darkness(1.0) / mean_darkness(0.05);
        assert!(ratio >= 8.0, "{ratio}");
        // The handwriting check point: a 0.35 grip reads clearly, about 0.35 dark on average.
        assert!(alpha(0.35) >= 0.45, "{}", alpha(0.35));
        assert!(
            within(mean_darkness(0.35), 0.35, 0.10),
            "{}",
            mean_darkness(0.35)
        );
    }

    #[test]
    fn the_pencil_grain_is_a_threshold_that_pressure_fills_in() {
        let ranges = [(0.05, 0.35, 0.5), (0.2, 0.6, 0.75), (0.5, 0.9, 1.0)];
        for (p, lo, hi) in ranges {
            let g = mean_grain(p);
            assert!(g >= lo && g <= hi, "mean grain at {p}: {g}");
        }
        for Target {
            p, grain: (lo, hi), ..
        } in PENCIL_TABLE
        {
            let g = mean_grain(p);
            assert!(
                g >= lo * 0.9 && g <= (hi * 1.1).min(1.0),
                "table grain at {p}: {g}"
            );
        }
        assert_eq!(mean_grain(1.0), 1.0);
        // A light touch leaves the pits at the floor (not a dimmer over every pixel), and never
        // below it: a pit lightens the line, it does not cut a hole in it.
        let factors: Vec<f32> = (0..64)
            .flat_map(|y| (0..64).map(move |x| pencil_grain_factor(0.05, x, y)))
            .collect();
        let pits = factors
            .iter()
            .filter(|f| (**f - grain::FLOOR).abs() < 1e-6)
            .count();
        assert!(pits > 64 * 64 / 4, "{pits}");
        assert!(factors.iter().all(|f| *f >= grain::FLOOR - 1e-6));
    }

    /// A 160 px horizontal pencil line at pressure `p` (as the pressure audit draws it), and
    /// its mean ink per column (alpha summed down a column) away from the ends.
    fn pencil_ink(p: f32) -> f32 {
        let mut s = line(BrushKind::Pencil, 3.0, 1.0);
        s.color = Rgb8::new(0, 0, 0);
        s.points = (0..=160)
            .map(|i| StrokePoint::new(20.0 + i as f32, 50.3, p))
            .collect();
        let mut pm = Pixmap::new(200, 100).unwrap();
        render_stroke(&mut pm, &s);
        let cols: Vec<f32> = (40..160)
            .map(|x| {
                (30..70)
                    .map(|y| f32::from(coverage(&pm, x, y)) / 255.0)
                    .sum()
            })
            .collect();
        cols.iter().sum::<f32>() / cols.len() as f32
    }

    #[test]
    fn a_pencil_line_carries_far_more_ink_when_pressed_firmly() {
        for Target {
            p, ink: (lo, hi), ..
        } in PENCIL_TABLE
        {
            let ink = pencil_ink(p);
            assert!(
                ink >= lo * 0.9 && ink <= hi * 1.1,
                "ink per column at {p}: {ink}"
            );
        }
        let (light, writing, firm) = (pencil_ink(0.05), pencil_ink(0.2), pencil_ink(1.0));
        assert!(firm / writing >= 5.0, "{firm} / {writing}");
        assert!(light < 0.25, "{light}");
    }

    #[test]
    fn the_average_tooth_is_the_mean_of_the_paper() {
        for p in [0.05, 0.2, 0.35, 0.5] {
            let tooth = grain::threshold(Engine::Classic, p).unwrap();
            let (avg, mean) = (grain::mean_kept(tooth, grain::SOFTNESS), mean_grain(p));
            assert!((avg - mean).abs() < 0.01, "{p}: {avg} vs {mean}");
        }
    }

    /// A 160 px horizontal pencil line at pressure `p` drawn at `scale` (a thumbnail): its ink
    /// per canvas column (alpha summed down a column, over the scale) away from the ends, and
    /// the share of its columns left without any.
    fn scaled_pencil_ink(p: f32, scale: f32, y: f32) -> (f32, f32) {
        let mut s = line(BrushKind::Pencil, 3.0, 1.0);
        s.color = Rgb8::new(0, 0, 0);
        s.points = (0..=160)
            .map(|i| StrokePoint::new(20.0 + i as f32, y, p))
            .collect();
        let (w, h) = ((200.0 * scale).ceil() as u32, (100.0 * scale).ceil() as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        render_stroke_scaled(&mut pm, &s, scale);
        let cols: Vec<f32> = ((40.0 * scale) as u32..(160.0 * scale) as u32)
            .map(|x| (0..h).map(|y| f32::from(coverage(&pm, x, y)) / 255.0).sum())
            .collect();
        let ink = cols.iter().sum::<f32>() / cols.len() as f32 / scale;
        let gaps = cols.iter().filter(|c| **c < 0.02).count() as f32 / cols.len() as f32;
        (ink, gaps)
    }

    #[test]
    fn a_thumbnail_pencil_line_darkens_with_pressure_without_gaps() {
        for scale in [0.33, 0.2, 0.125] {
            for y in [50.0, 50.3, 51.5] {
                let mut last = 0.0;
                for p in [0.05, 0.2, 0.35, 0.5, 1.0] {
                    let (ink, gaps) = scaled_pencil_ink(p, scale, y);
                    assert!(ink > last, "scale {scale}, y {y}, {p}: {ink} after {last}");
                    assert!(
                        gaps == 0.0,
                        "scale {scale}, y {y}, {p}: {gaps} of the columns bare"
                    );
                    last = ink;
                }
            }
        }
        // At half scale and above the grain is still drawn per pixel (sampled at canvas
        // coordinates).
        let mut s = line(BrushKind::Pencil, 3.0, 1.0);
        s.points = vec![
            StrokePoint::new(10.0, 10.0, 0.2),
            StrokePoint::new(90.0, 10.0, 0.2),
        ];
        let mut a = Pixmap::new(50, 10).unwrap();
        render_stroke_scaled(&mut a, &s, 0.5);
        let scaled = scaled_stroke(&s, 0.5);
        let dabs = stroke_dabs(&scaled);
        assert!(dabs.iter().all(|d| d.tooth.is_some()));
        let mut b = Pixmap::new(50, 10).unwrap();
        render_dabs(
            &mut b,
            &scaled,
            &dabs,
            Grid {
                offset: (0, 0),
                scale: 0.5,
            },
        );
        assert!(a.data() == b.data(), "half scale changed");
    }

    #[test]
    fn a_live_pencil_stroke_has_exactly_the_committed_pixels() {
        // Light to firm, so the paper grain's threshold changes along the stroke.
        let mut s = wavy(BrushKind::Pencil, 3.0, 1.0);
        let n = s.points.len();
        for (i, pt) in s.points.iter_mut().enumerate() {
            pt.pressure = 0.05 + 0.95 * i as f32 / (n - 1) as f32;
        }
        let params = BrushParams::of(&s);
        let mut committed = Pixmap::new(120, 120).unwrap();
        render_stroke(&mut committed, &s);
        for split in [0, 1, 7, 20, n - 2] {
            let mut scratch = Pixmap::new(120, 120).unwrap();
            let mut walker = Walker::new();
            for i in 0..split {
                draw_segment(&mut scratch, &mut walker, params, s.color, &s.points, i);
            }
            let tail = draw_tail(
                &[(params, &s.points, walker, split..n - 1)],
                s.color,
                120,
                120,
            );
            let mut live = Pixmap::new(120, 120).unwrap();
            let all = PixelRect {
                x0: 0,
                y0: 0,
                x1: 120,
                y1: 120,
            };
            composite_live(
                &mut live,
                &scratch,
                tail.as_ref(),
                all,
                LiveStyle {
                    opacity: 1.0,
                    eraser: false,
                    color: s.color,
                    strongest: true,
                },
            );
            assert!(live.data() == committed.data(), "split {split}");
        }
    }

    /// FNV-1a over the pixmap's bytes.
    fn fnv(p: &Pixmap) -> u64 {
        p.data().iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// One stroke of every brush but the pencil, with each pressure response, hashed.
    fn golden_renders() -> Vec<(String, u64)> {
        use crate::model::PressureDrives;
        let mut out = Vec::new();
        for (brush, size, opacity) in [
            (BrushKind::Ink, 6.0, 1.0),
            (BrushKind::Marker, 24.0, 0.5),
            (BrushKind::Airbrush, 30.0, 0.6),
            (BrushKind::Eraser, 18.0, 1.0),
        ] {
            for (tag, dynamics) in [
                ("classic", None),
                (
                    "opacity",
                    Some(Dynamics {
                        pressure: PressureDrives::Opacity,
                        tilt: false,
                        engine: Engine::Classic,
                    }),
                ),
                (
                    "both+tilt",
                    Some(Dynamics {
                        pressure: PressureDrives::Both,
                        tilt: true,
                        engine: Engine::Classic,
                    }),
                ),
                ("engine 2", Some(Dynamics::default_for(brush))),
            ] {
                let mut s = wavy(brush, size, opacity);
                s.dynamics = dynamics;
                for (i, pt) in s.points.iter_mut().enumerate() {
                    let lean = (i % 7) as f32 / 6.0;
                    pt.tilt = Some((lean * 0.8, -lean * 0.6));
                }
                let mut p = Pixmap::new(120, 120).unwrap();
                if brush == BrushKind::Eraser {
                    p.fill(tiny_skia::Color::from_rgba8(40, 60, 80, 255));
                }
                render_stroke(&mut p, &s);
                out.push((format!("{brush:?} {tag}"), fnv(&p)));
            }
        }
        out
    }

    /// Every brush but the pencil renders byte for byte as recorded: the ink pen, marker and
    /// eraser with capsule coverage (each pixel keeping the strongest capsule), the airbrush with
    /// its dithered build-up (re-recorded once for each; a solid brush's classic response kept
    /// its hash through both), and with engine 2. Pinned to one platform: the airbrush and tilt
    /// shading go through the platform's `powf` and `hypot`, whose last bit may differ
    /// elsewhere.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn the_other_brushes_render_byte_identical() {
        const WANT: [(&str, u64); 16] = [
            // Capsule coverage, each pixel keeping the strongest capsule.
            ("Ink classic", 0x9be7_7d7e_1293_d7c6),
            ("Ink opacity", 0x94db_0ad2_da86_49d6),
            ("Ink both+tilt", 0xac9e_0583_3c7d_47ff),
            ("Ink engine 2", 0x9be7_7d7e_1293_d7c6),
            ("Marker classic", 0xfb2b_bed9_4c64_4962),
            ("Marker opacity", 0xdef3_e92b_3b27_2ffc),
            ("Marker both+tilt", 0x8c4a_d6bc_b2ad_f617),
            ("Marker engine 2", 0xf148_3cb9_e167_5335),
            // Dithered rounding of the build-up.
            ("Airbrush classic", 0x907e_423f_740c_9749),
            ("Airbrush opacity", 0x907e_423f_740c_9749),
            ("Airbrush both+tilt", 0xf6c3_1019_3f36_b24d),
            ("Airbrush engine 2", 0xb658_537b_cbf9_472b),
            // Capsule coverage, each pixel keeping the strongest capsule.
            ("Eraser classic", 0x4b6b_a726_1687_dfb8),
            ("Eraser opacity", 0x8f2e_2a8d_dd73_85ac),
            ("Eraser both+tilt", 0x1cc7_7480_bdd4_9f40),
            ("Eraser engine 2", 0x4b6b_a726_1687_dfb8),
        ];
        let got = golden_renders();
        assert_eq!(got.len(), WANT.len());
        let all = got.iter().fold(String::new(), |mut out, (name, hash)| {
            use std::fmt::Write as _;
            let _ = writeln!(out, "(\"{name}\", 0x{hash:016x}),");
            out
        });
        for ((name, hash), (want_name, want)) in got.iter().zip(WANT) {
            assert_eq!(name, want_name);
            assert_eq!(
                *hash, want,
                "{name} renders differently: 0x{hash:016x}\n{all}"
            );
        }
    }
}

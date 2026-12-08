//! The spine of a stroke: its stored points turned into a curve, flattened at the render scale
//! into short *spans*, each the round cone between two discs (the convex hull of the two
//! discs). The union of a stroke's spans is its outline: variable width, round joins, tapered
//! tips that reach a point. `coverage` turns spans into pixels.
//!
//! - The position follows [`smoothing::segment_curve`], one cubic Hermite segment per pair of
//!   stored points; pressure and tilt follow a monotone cubic (Fritsch-Carlson) over the
//!   points' arc lengths, so they change smoothly and never overshoot.
//! - Each segment is cut into as many spans as keep the chord within the law's tolerance of
//!   the curve, no span longer than the law allows, and the radius changing gently from knot
//!   to knot (`k = max(k_pos, k_len, k_r)`).
//! - A knot's radius is the law's ([`BrushParams::radius`]) at the render scale (at least 0.35
//!   render pixels, so thin lines stay visible in thumbnails) times tilt shading times the
//!   taper's share ([`Tapers::factor`], drawn from the arc length); its tone is the law's
//!   ([`BrushParams::tone`]) times tilt shading.
//! - A stroke that closes ([`smoothing::closes`]) has no end taper; its end joins its start
//!   with a closing segment and retraces the start taper at full width ([`SpineWalker::close`]).
//!
//! All arithmetic is in `f32` in a fixed order, in global render coordinates: a segment's spans
//! are a pure function of the points it reads (`i - 2 ..= i + 3`), their arc lengths, the
//! stroke's length (only through the taper), the scale and whether it closes (only through the
//! end taper), so the live stroke drawn a segment at a time is the committed one.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "span counts are small (at most 4096) and pixel coordinates fit in i32"
)]

use crate::feel::Tapers;
use crate::law::{BrushParams, Mode};
use crate::model::{Stroke, StrokePoint};
use crate::raster::PixelRect;
use crate::smoothing::{self, Hermite, Neighbours, REACH};

/// The most spans one stored segment is cut into.
const MAX_SPANS: f32 = 4096.0;
/// The largest second difference of the radius over three consecutive knots, render pixels.
const RADIUS_BEND: f32 = 0.05;

/// A knot of the spine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Knot {
    /// Horizontal position, render pixels, global: render pixel `(i, j)` has its centre at
    /// `(i + 0.5, j + 0.5)`.
    pub x: f32,
    /// Vertical position, render pixels.
    pub y: f32,
    /// Radius, render pixels, after tilt and taper (0 at a pointed tip).
    pub r: f32,
    /// Shaded: the tone before the stroke opacity (0..=1). Deposit: the centre optical depth
    /// of one long pass.
    pub tone: f32,
    /// The pressure after the curve (0..=1).
    pub p: f32,
    /// The edge softness from tilt shading (0..=1).
    pub soft: f32,
    /// The arc length from the stroke's first point, canvas pixels.
    pub s: f32,
}

/// Two consecutive knots: the round cone between their discs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    /// The first knot.
    pub a: Knot,
    /// The second knot.
    pub b: Knot,
    /// The position of the knot before `a`; `None` at the stroke's first knot (its start cap).
    pub before: Option<[f32; 2]>,
    /// The radius of the knot before `a` (0 without one): a Shaded span also paints the part of
    /// the previous span's cone that bulges past `a` (see `coverage`).
    pub before_r: f32,
    /// Whether `b` is the last knot drawn (its end cap).
    pub last: bool,
}

impl Span {
    /// The render pixels the span may touch in `mode`, global (exclusive ends): the box of
    /// both discs grown by a pixel.
    pub fn rect(&self, mode: Mode) -> PixelRect {
        let (a, b) = (&self.a, &self.b);
        let (mut x0, mut y0) = ((a.x - a.r).min(b.x - b.r), (a.y - a.r).min(b.y - b.r));
        let (mut x1, mut y1) = ((a.x + a.r).max(b.x + b.r), (a.y + a.r).max(b.y + b.r));
        // A Shaded (or Graphite) span paints the previous cone's bulge past `a`, inside the
        // disc before.
        if let (Mode::Shaded | Mode::Graphite, Some(p)) = (mode, self.before)
            && self.before_r > a.r
        {
            let r = self.before_r;
            (x0, y0) = (x0.min(p[0] - r), y0.min(p[1] - r));
            (x1, y1) = (x1.max(p[0] + r), y1.max(p[1] + r));
        }
        PixelRect {
            x0: (x0 - 1.0).floor() as i32,
            y0: (y0 - 1.0).floor() as i32,
            x1: (x1 + 1.0).ceil() as i32 + 1,
            y1: (y1 + 1.0).ceil() as i32 + 1,
        }
    }
}

/// What a walk needs to know about the stroke.
#[derive(Debug, Clone, Copy)]
pub struct StrokeCtx<'a> {
    /// The stored points.
    pub points: &'a [StrokePoint],
    /// [`arc_prefix`] of the points.
    pub arc: &'a [f32],
    /// The stroke's length now (the last arc).
    pub total: f32,
    /// Render pixels per canvas pixel.
    pub scale: f32,
    /// Whether the end joins the start ([`closes`] on the points as they are now).
    pub closes: bool,
}

/// The distance between two stored points, as the arc lengths add it up.
pub fn step(a: &StrokePoint, b: &StrokePoint) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    (dx * dx + dy * dy).sqrt()
}

/// The arc length at each stored point: the sum, left to right in `f32`, of the distances
/// ([`step`]) between consecutive points.
pub fn arc_prefix(points: &[StrokePoint]) -> Vec<f32> {
    let mut out = Vec::with_capacity(points.len());
    let mut s = 0.0f32;
    for (k, p) in points.iter().enumerate() {
        if k > 0 {
            s += step(&points[k - 1], p);
        }
        out.push(s);
    }
    out
}

/// The length of a stroke: the last of [`arc_prefix`], computed the same way.
pub fn length(points: &[StrokePoint]) -> f32 {
    let mut s = 0.0f32;
    for w in points.windows(2) {
        s += step(&w[0], &w[1]);
    }
    s
}

#[cfg(test)]
thread_local! {
    /// A test seam: every stroke closes ([`closes`]).
    static FORCE_CLOSES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes every stroke close (tests of the closing mechanics), until called with `false`.
#[cfg(test)]
pub(crate) fn force_closes(on: bool) {
    FORCE_CLOSES.with(|c| c.set(on));
}

/// Whether a stroke of diameter `size` through `points` closes ([`smoothing::closes`]).
pub fn closes(points: &[StrokePoint], size: f32) -> bool {
    #[cfg(test)]
    if FORCE_CLOSES.with(std::cell::Cell::get) && points.len() >= 4 {
        return true;
    }
    smoothing::closes(points, size)
}

/// The monotone cubic's slope at point `k` of the values `v` over the arc lengths `arc`
/// (Fritsch-Carlson: 0 at a local extremum, the weighted harmonic mean of the neighbouring
/// secants elsewhere, the three-point rule clipped to monotonicity at the ends).
fn pchip_slope(v: &impl Fn(usize) -> f32, arc: &[f32], k: usize, n: usize) -> f32 {
    let h = |j: usize| arc[j + 1] - arc[j];
    let d = |j: usize| {
        let hj = h(j);
        if hj < 1e-6 {
            0.0
        } else {
            (v(j + 1) - v(j)) / hj
        }
    };
    if n < 3 {
        return if n == 2 { d(0) } else { 0.0 };
    }
    let end = |h0: f32, h1: f32, d0: f32, d1: f32| {
        if h0 + h1 < 1e-6 {
            return d0;
        }
        let m = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
        if m * d0 <= 0.0 {
            0.0
        } else if d0 * d1 < 0.0 && m.abs() > 3.0 * d0.abs() {
            3.0 * d0
        } else {
            m
        }
    };
    if k == 0 {
        end(h(0), h(1), d(0), d(1))
    } else if k == n - 1 {
        end(h(n - 2), h(n - 3), d(n - 2), d(n - 3))
    } else {
        let (d0, d1) = (d(k - 1), d(k));
        if d0 * d1 <= 0.0 {
            0.0
        } else {
            let w1 = 2.0 * h(k) + h(k - 1);
            let w2 = h(k) + 2.0 * h(k - 1);
            (w1 + w2) / (w1 / d0 + w2 / d1)
        }
    }
}

/// A monotone cubic between points `i` and `i + 1` of one channel.
#[derive(Debug, Clone, Copy)]
struct Cubic {
    v0: f32,
    v1: f32,
    t0: f32,
    t1: f32,
    linear: bool,
}

impl Cubic {
    fn new(v: &impl Fn(usize) -> f32, arc: &[f32], i: usize, n: usize) -> Self {
        let h = arc[i + 1] - arc[i];
        let (v0, v1) = (v(i), v(i + 1));
        if h < 1e-6 {
            return Self {
                v0,
                v1,
                t0: 0.0,
                t1: 0.0,
                linear: true,
            };
        }
        Self {
            v0,
            v1,
            t0: pchip_slope(v, arc, i, n) * h,
            t1: pchip_slope(v, arc, i + 1, n) * h,
            linear: false,
        }
    }

    fn at(&self, u: f32) -> f32 {
        if self.linear {
            return self.v0 + (self.v1 - self.v0) * u;
        }
        let (u2, u3) = (u * u, u * u * u);
        (2.0 * u3 - 3.0 * u2 + 1.0) * self.v0
            + (u3 - 2.0 * u2 + u) * self.t0
            + (-2.0 * u3 + 3.0 * u2) * self.v1
            + (u3 - u2) * self.t1
    }
}

/// The neighbours of segment `i` (see [`Neighbours`]).
fn neighbours(points: &[StrokePoint], i: usize) -> Neighbours {
    std::array::from_fn(|k| {
        (i + k)
            .checked_sub(REACH.0)
            .and_then(|j| points.get(j))
            .map(|p| [p.x, p.y])
    })
}

/// How one stretch of spine is drawn: its curve and channels.
struct Stretch {
    /// The curve, render pixels.
    h: Hermite,
    p: Cubic,
    tx: Option<Cubic>,
    ty: Option<Cubic>,
    /// The arc at its start and its length, canvas pixels.
    s0: f32,
    ds: f32,
    /// The end knot's exact position, pressure and tilt.
    end: ([f32; 2], f32, Option<(f32, f32)>),
    /// Whether the start taper applies.
    start_taper: bool,
    /// Whether the end taper applies.
    end_taper: bool,
}

/// Walks a stroke a stored segment at a time: it carries the last knot and the position of
/// the one before it, so the next segment's first span knows its `before`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpineWalker {
    last: Option<Knot>,
    before: Option<[f32; 2]>,
    before_r: f32,
    /// A deposit's spans run over several candidate knots while the spray stays straight and
    /// even (see [`Coalesce`]): the furthest candidate the span from `last` may still reach,
    /// and the curve's direction there.
    pending: Option<(Knot, [f32; 2])>,
    /// The curve's direction at `last` (unit, render pixels).
    last_dir: [f32; 2],
    /// How far from `last` the candidates the pending span ran over lie, at most (render
    /// pixels).
    spread: f32,
}

/// How far a deposit's span may run over candidate knots (the airbrush's line integral is
/// exact along a straight span of even radius and depth, so its spans need knots only where
/// the spine bends or the spray changes): its radius and depth change by at most a few
/// percent, and either the span stays within `eps` of the curve and at most `len` long, or
/// every candidate it runs over lies within a sixth of the radius of its start (the pen
/// circling or scribbling on one spot: the span then deposits as much as the path it stands
/// for, see `airbrush::prepare`, and the spray's shape barely changes, its error is second
/// order in that distance).
#[derive(Debug, Clone, Copy)]
struct Coalesce {
    eps: f32,
    len: f32,
}

impl Coalesce {
    /// Whether the span from `a` (curve direction `da`) to `b` (direction `db`) is within
    /// tolerance. For a gently turning curve the chord's distance from it is about a quarter of
    /// its length times the angle between the chord and either end's direction.
    /// The new spread (see [`SpineWalker::spread`]) when the span from `a` (curve direction
    /// `da`, its candidates so far within `spread` of it) may run on to `b` (direction `db`),
    /// `None` when it may not.
    fn reaches(self, a: &Knot, da: [f32; 2], b: &Knot, db: [f32; 2], spread: f32) -> Option<f32> {
        if (b.r - a.r).abs() > (0.03 * a.r.max(b.r)).max(0.25)
            || (b.tone - a.tone).abs() > 0.03 * a.tone.max(b.tone) + 1e-4
            || (b.soft - a.soft).abs() > 0.02
        {
            return None;
        }
        let (cx, cy) = (b.x - a.x, b.y - a.y);
        let l = (cx * cx + cy * cy).sqrt();
        let spread = spread.max(l);
        if spread <= a.r.min(b.r) / 6.0 {
            return Some(spread);
        }
        if l > self.len || da[0] * db[0] + da[1] * db[1] < 0.94 {
            return None;
        }
        let off = |d: [f32; 2]| (d[0] * cy - d[1] * cx).abs();
        (off(da).max(off(db)) <= 4.0 * self.eps).then_some(spread)
    }
}

/// The unit direction of `h` at `u` (its derivative), `fallback` where it vanishes.
fn direction(h: &Hermite, u: f32, fallback: [f32; 2]) -> [f32; 2] {
    let u2 = u * u;
    let a = 6.0 * u2 - 6.0 * u;
    let b = 3.0 * u2 - 4.0 * u + 1.0;
    let c = -6.0 * u2 + 6.0 * u;
    let d = 3.0 * u2 - 2.0 * u;
    let x = a * h.p1[0] + b * h.m1[0] + c * h.p2[0] + d * h.m2[0];
    let y = a * h.p1[1] + b * h.m1[1] + c * h.p2[1] + d * h.m2[1];
    let l = (x * x + y * y).sqrt();
    if l > 1e-6 { [x / l, y / l] } else { fallback }
}

impl SpineWalker {
    /// A walker at the start of a stroke.
    pub fn new() -> Self {
        Self::default()
    }

    /// The knot of `law` at render position `pos` with pressure `p`, tilt `tilt` and arc `s`.
    #[allow(clippy::too_many_arguments, reason = "one knot's inputs")]
    fn knot(
        law: BrushParams,
        ctx: &StrokeCtx<'_>,
        tapers: Tapers,
        pos: [f32; 2],
        p: f32,
        tilt: Option<(f32, f32)>,
        s: f32,
        taper: (bool, bool),
    ) -> Knot {
        let p = p.clamp(0.0, 1.0);
        let (bt, tt, soft) = law.tilt(tilt);
        let factor = if taper.0 || taper.1 {
            let t = Tapers {
                start: if taper.0 { tapers.start } else { 0.0 },
                end: tapers.end,
            };
            t.factor(s, ctx.total, taper.1)
        } else {
            1.0
        };
        Knot {
            x: pos[0],
            y: pos[1],
            // At least 0.35 render pixels before tilt and taper, so a thin line stays visible in
            // a thumbnail (at scale 1 and above the law's floor is the larger).
            r: (law.radius(p) * ctx.scale).max(0.35) * bt * factor,
            tone: law.tone(p) * tt,
            p,
            soft,
            s,
        }
    }

    /// The start knot of a stroke.
    fn first(law: BrushParams, ctx: &StrokeCtx<'_>, tapers: Tapers) -> Knot {
        let p0 = &ctx.points[0];
        Self::knot(
            law,
            ctx,
            tapers,
            [p0.x * ctx.scale, p0.y * ctx.scale],
            p0.pressure,
            p0.tilt,
            0.0,
            (true, !ctx.closes),
        )
    }

    /// Emits the spans of segment `i` (from point `i` to point `i + 1`); a one-point stroke is
    /// walked with `i = 0` and gives one span whose ends are the same knot (a disc).
    pub fn segment(
        &mut self,
        law: BrushParams,
        ctx: &StrokeCtx<'_>,
        i: usize,
        emit: &mut impl FnMut(Span),
    ) {
        let n = ctx.points.len();
        if n == 0 || i >= n {
            return;
        }
        let tapers = law.tapers();
        if n == 1 {
            if self.last.is_none() {
                let k = Self::first(law, ctx, tapers);
                self.last = Some(k);
                emit(Span {
                    a: k,
                    b: k,
                    before: None,
                    before_r: 0.0,
                    last: !ctx.closes,
                });
            }
            return;
        }
        if i + 1 >= n {
            return;
        }
        if self.last.is_none() {
            self.last = Some(Self::first(law, ctx, tapers));
            self.before = None;
            self.before_r = 0.0;
        }
        let pts = ctx.points;
        let pressure = |k: usize| pts[k].pressure.clamp(0.0, 1.0);
        let tilted = law.dynamics.tilt;
        let tilt_x = |k: usize| pts[k].tilt.map_or(0.0, |t| t.0.clamp(-1.0, 1.0));
        let tilt_y = |k: usize| pts[k].tilt.map_or(0.0, |t| t.1.clamp(-1.0, 1.0));
        let s = ctx.scale;
        let c = smoothing::segment_curve(&neighbours(pts, i));
        let end = &pts[i + 1];
        let stretch = Stretch {
            h: Hermite {
                p1: [c.p1[0] * s, c.p1[1] * s],
                p2: [c.p2[0] * s, c.p2[1] * s],
                m1: [c.m1[0] * s, c.m1[1] * s],
                m2: [c.m2[0] * s, c.m2[1] * s],
            },
            p: Cubic::new(&pressure, ctx.arc, i, n),
            tx: tilted.then(|| Cubic::new(&tilt_x, ctx.arc, i, n)),
            ty: tilted.then(|| Cubic::new(&tilt_y, ctx.arc, i, n)),
            s0: ctx.arc[i],
            ds: ctx.arc[i + 1] - ctx.arc[i],
            end: ([end.x * s, end.y * s], end.pressure, end.tilt),
            start_taper: true,
            end_taper: !ctx.closes,
        };
        let last = i + 2 == n && !ctx.closes;
        self.walk(law, ctx, tapers, &stretch, last, None, emit);
    }

    /// Emits the spans of `stretch`; the last one has `last` set. With `stop`, stops after the
    /// first knot at or past that arc length (and marks that span last).
    #[allow(clippy::too_many_arguments, reason = "one walk's inputs")]
    fn walk(
        &mut self,
        law: BrushParams,
        ctx: &StrokeCtx<'_>,
        tapers: Tapers,
        st: &Stretch,
        last: bool,
        stop: Option<f32>,
        emit: &mut impl FnMut(Span),
    ) -> bool {
        let Some(mut prev) = self.last else {
            return false;
        };
        let taper = (st.start_taper, st.end_taper);
        let at = |u: f32| -> Knot {
            if u >= 1.0 {
                return Self::knot(
                    law,
                    ctx,
                    tapers,
                    st.end.0,
                    st.end.1,
                    st.end.2,
                    st.s0 + st.ds,
                    taper,
                );
            }
            let tilt = match (&st.tx, &st.ty) {
                (Some(x), Some(y)) => Some((x.at(u), y.at(u))),
                _ => None,
            };
            Self::knot(
                law,
                ctx,
                tapers,
                st.h.at(u),
                st.p.at(u),
                tilt,
                st.s0 + u * st.ds,
                taper,
            )
        };
        // How many spans: the chord within the tolerance of the curve, no span too long, the
        // radius changing gently.
        let mid = at(0.5);
        let end = at(1.0);
        let r_max = prev.r.max(mid.r).max(end.r);
        let (eps, max_len) = law.flatten(r_max);
        let h = &st.h;
        let c1 = [h.p1[0] + h.m1[0] / 3.0, h.p1[1] + h.m1[1] / 3.0];
        let c2 = [h.p2[0] - h.m2[0] / 3.0, h.p2[1] - h.m2[1] / 3.0];
        let dd = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
            let (x, y) = (a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1]);
            (x * x + y * y).sqrt()
        };
        let bend = dd(h.p1, c1, c2).max(dd(c1, c2, h.p2));
        let k_pos = (6.0 * bend / (8.0 * eps.max(1e-4))).sqrt().ceil();
        let chord = {
            let (x, y) = (h.p2[0] - h.p1[0], h.p2[1] - h.p1[1]);
            (x * x + y * y).sqrt()
        };
        let k_len = (chord / max_len.max(1e-3)).ceil();
        let tol = (0.02 * r_max).max(0.25);
        let k_r1 = (2.0 * (mid.r - prev.r).abs().max((end.r - mid.r).abs()) / tol).ceil();
        let d2 = (prev.r - 2.0 * mid.r + end.r).abs();
        let k_r2 = (2.0 * (d2 / RADIUS_BEND).sqrt()).ceil();
        let k = k_pos.max(k_len).max(k_r1).max(k_r2).clamp(1.0, MAX_SPANS) as u32;
        let coalesce = (law.mode() == Mode::Deposit && stop.is_none()).then_some(Coalesce {
            eps,
            len: 4.0 * max_len,
        });
        let chord_dir = if chord > 1e-6 {
            [(h.p2[0] - h.p1[0]) / chord, (h.p2[1] - h.p1[1]) / chord]
        } else {
            self.last_dir
        };
        if self.before.is_none() && self.pending.is_none() && prev.s <= 0.0 {
            self.last_dir = direction(h, 0.0, chord_dir);
        }
        for j in 1..=k {
            let u = j as f32 / k as f32;
            let knot = if j == k { end } else { at(u) };
            let stopping = stop.is_some_and(|s| knot.s >= s);
            let closing = (last && j == k) || stopping;
            if let Some(co) = coalesce {
                let dir = direction(h, u, chord_dir);
                if let Some(spread) = co.reaches(&prev, self.last_dir, &knot, dir, self.spread) {
                    // Still within tolerance: the span may run on.
                    self.pending = Some((knot, dir));
                    self.spread = spread;
                    if !closing {
                        continue;
                    }
                } else if let Some((p, pdir)) = self.pending.take() {
                    // The span ends at the furthest candidate it reached.
                    emit(Span {
                        a: prev,
                        b: p,
                        before: self.before,
                        before_r: self.before_r,
                        last: false,
                    });
                    self.before = Some([prev.x, prev.y]);
                    self.before_r = prev.r;
                    prev = p;
                    self.last = Some(p);
                    self.last_dir = pdir;
                    if let Some(spread) = co.reaches(&prev, self.last_dir, &knot, dir, 0.0) {
                        self.pending = Some((knot, dir));
                        self.spread = spread;
                        if !closing {
                            continue;
                        }
                    }
                }
                self.pending = None;
                self.last_dir = dir;
                self.spread = 0.0;
            }
            emit(Span {
                a: prev,
                b: knot,
                before: self.before,
                before_r: self.before_r,
                last: closing,
            });
            self.before = Some([prev.x, prev.y]);
            self.before_r = prev.r;
            prev = knot;
            self.last = Some(knot);
            if stopping {
                return true;
            }
        }
        false
    }

    /// Emits the span to a deposit's pending candidate knot, as the stroke's last (see
    /// [`SpineWalker::pending`]).
    fn flush(&mut self, emit: &mut impl FnMut(Span)) {
        if let (Some(prev), Some((p, dir))) = (self.last, self.pending.take()) {
            emit(Span {
                a: prev,
                b: p,
                before: self.before,
                before_r: self.before_r,
                last: true,
            });
            self.before = Some([prev.x, prev.y]);
            self.before_r = prev.r;
            self.last = Some(p);
            self.last_dir = dir;
            self.spread = 0.0;
        }
    }

    /// Emits the spans after the last segment of a stroke that closes (`ctx.closes`): the
    /// closing segment from the last point to the first (leaving along the curve, arriving
    /// along the start's own direction), then, unless the brush deposits, the start retraced at
    /// full width up to where its taper ends, so the seam has neither a thin spot nor a kink.
    pub fn close(&mut self, law: BrushParams, ctx: &StrokeCtx<'_>, emit: &mut impl FnMut(Span)) {
        let pts = ctx.points;
        let n = pts.len();
        if !ctx.closes || n < 3 || self.last.is_none() {
            self.flush(emit);
            return;
        }
        let tapers = law.tapers();
        let s = ctx.scale;
        let deposit = law.mode() == Mode::Deposit;
        let (ls, _) = tapers.lengths(ctx.total);
        let retrace = !deposit && ls > 0.0;
        let (pl, p0) = (&pts[n - 1], &pts[0]);
        let chord = step(pl, p0);
        if chord >= 0.05 {
            let xy = |k: usize| pts.get(k).map(|p| [p.x, p.y]);
            let nb: Neighbours = [xy(n - 3), xy(n - 2), xy(n - 1), xy(0), xy(1), xy(2)];
            let leave = smoothing::segment_curve(&nb).m1;
            let start = smoothing::segment_curve(&neighbours(pts, 0)).m1;
            let l = (start[0] * start[0] + start[1] * start[1]).sqrt();
            let arrive = if l > 1e-6 {
                [start[0] / l * chord, start[1] / l * chord]
            } else {
                [p0.x - pl.x, p0.y - pl.y]
            };
            let tilt = |p: &StrokePoint| p.tilt.unwrap_or((0.0, 0.0));
            let lin = |a: f32, b: f32| Cubic {
                v0: a,
                v1: b,
                t0: b - a,
                t1: b - a,
                linear: true,
            };
            let st = Stretch {
                h: Hermite {
                    p1: [pl.x * s, pl.y * s],
                    p2: [p0.x * s, p0.y * s],
                    m1: [leave[0] * s, leave[1] * s],
                    m2: [arrive[0] * s, arrive[1] * s],
                },
                p: lin(pl.pressure.clamp(0.0, 1.0), p0.pressure.clamp(0.0, 1.0)),
                tx: law
                    .dynamics
                    .tilt
                    .then(|| lin(tilt(pl).0.clamp(-1.0, 1.0), tilt(p0).0.clamp(-1.0, 1.0))),
                ty: law
                    .dynamics
                    .tilt
                    .then(|| lin(tilt(pl).1.clamp(-1.0, 1.0), tilt(p0).1.clamp(-1.0, 1.0))),
                s0: ctx.total,
                ds: chord,
                end: ([p0.x * s, p0.y * s], p0.pressure, p0.tilt),
                start_taper: false,
                end_taper: false,
            };
            self.walk(law, ctx, tapers, &st, !retrace, None, emit);
        }
        self.flush(emit);
        if !retrace {
            return;
        }
        // The start again, as first drawn but without its taper.
        let untapered = StrokeCtx {
            closes: true,
            ..*ctx
        };
        for i in 0..n - 1 {
            let c = smoothing::segment_curve(&neighbours(pts, i));
            let pressure = |k: usize| pts[k].pressure.clamp(0.0, 1.0);
            let tilt_x = |k: usize| pts[k].tilt.map_or(0.0, |t| t.0.clamp(-1.0, 1.0));
            let tilt_y = |k: usize| pts[k].tilt.map_or(0.0, |t| t.1.clamp(-1.0, 1.0));
            let end = &pts[i + 1];
            let st = Stretch {
                h: Hermite {
                    p1: [c.p1[0] * s, c.p1[1] * s],
                    p2: [c.p2[0] * s, c.p2[1] * s],
                    m1: [c.m1[0] * s, c.m1[1] * s],
                    m2: [c.m2[0] * s, c.m2[1] * s],
                },
                p: Cubic::new(&pressure, ctx.arc, i, n),
                tx: law
                    .dynamics
                    .tilt
                    .then(|| Cubic::new(&tilt_x, ctx.arc, i, n)),
                ty: law
                    .dynamics
                    .tilt
                    .then(|| Cubic::new(&tilt_y, ctx.arc, i, n)),
                s0: ctx.arc[i],
                ds: ctx.arc[i + 1] - ctx.arc[i],
                end: ([end.x * s, end.y * s], end.pressure, end.tilt),
                start_taper: false,
                end_taper: false,
            };
            let done = self.walk(law, &untapered, tapers, &st, i + 2 == n, Some(ls), emit);
            if done {
                return;
            }
        }
    }
}

/// Every span of `stroke` at `scale` (its segments, then [`SpineWalker::close`]).
pub fn spans(stroke: &Stroke, scale: f32) -> Vec<Span> {
    let law = BrushParams::of(stroke);
    let arc = arc_prefix(&stroke.points);
    let ctx = StrokeCtx {
        points: &stroke.points,
        arc: &arc,
        total: arc.last().copied().unwrap_or(0.0),
        scale,
        closes: closes(&stroke.points, stroke.size),
    };
    let mut walker = SpineWalker::new();
    let mut out = Vec::new();
    let segments = stroke.points.len().saturating_sub(1).max(1);
    for i in 0..segments {
        walker.segment(law, &ctx, i, &mut |s| out.push(s));
    }
    walker.close(law, &ctx, &mut |s| out.push(s));
    out
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "exact knots")]
mod tests {
    use super::*;
    use crate::model::{BrushKind, Dynamics, Rgb8};

    fn stroke(points: Vec<StrokePoint>, dynamics: Dynamics) -> Stroke {
        Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::BLACK,
            size: 6.0,
            opacity: 1.0,
            points,
            fill: None,
            dynamics: Some(dynamics),
        }
    }

    #[test]
    fn consecutive_segments_share_their_knots_and_end_on_the_points() {
        let pts: Vec<StrokePoint> = (0..12)
            .map(|i| {
                let t = i as f32;
                StrokePoint::new(
                    10.0 + t * 7.0,
                    40.0 + (t * 0.7).sin() * 15.0,
                    0.2 + 0.06 * t,
                )
            })
            .collect();
        let s = stroke(pts.clone(), Dynamics::default_for(BrushKind::Ink));
        let spans = spans(&s, 2.0);
        for w in spans.windows(2) {
            assert_eq!(w[0].b, w[1].a);
            assert_eq!(w[1].before, Some([w[0].a.x, w[0].a.y]));
        }
        assert_eq!(spans[0].before, None);
        assert!(spans.last().unwrap().last);
        assert_eq!(spans.iter().filter(|s| s.last).count(), 1);
        for p in &pts {
            assert!(
                spans
                    .iter()
                    .any(|s| s.b.x == p.x * 2.0 && s.b.y == p.y * 2.0 && s.b.p == p.pressure)
                    || (spans[0].a.x == p.x * 2.0 && spans[0].a.y == p.y * 2.0)
            );
        }
    }

    #[test]
    fn a_tapered_stroke_ends_in_points() {
        let pts: Vec<StrokePoint> = (0..30)
            .map(|i| StrokePoint::new(10.0 + i as f32 * 4.0, 50.0, 0.8))
            .collect();
        let s = stroke(
            pts,
            Dynamics {
                taper: true,
                ..Dynamics::default_for(BrushKind::Ink)
            },
        );
        let spans = spans(&s, 1.0);
        assert_eq!(spans[0].a.r, 0.0);
        assert_eq!(spans.last().unwrap().b.r, 0.0);
        let body = spans[spans.len() / 2].a.r;
        assert!((body - 3.0 * (0.15 + 0.85 * 0.8)).abs() < 1e-5);
    }

    #[test]
    fn the_knots_of_a_taper_follow_its_length() {
        // A 6 px pen on a stroke of 232 px: each end thins over 1, 2.5 or 8 sizes (6, 15 and
        // 48 px), from a point at the tip to the body, and the stroke's middle is the body.
        for (sizes, long) in [(1.0f32, 6.0f32), (2.5, 15.0), (8.0, 48.0)] {
            let pts: Vec<StrokePoint> = (0..59)
                .map(|i| StrokePoint::new(10.0 + i as f32 * 4.0, 50.0, 0.8))
                .collect();
            let s = stroke(
                pts,
                Dynamics {
                    taper: true,
                    taper_length: crate::model::TaperLength::from_sizes(sizes).unwrap(),
                    ..Dynamics::default_for(BrushKind::Ink)
                },
            );
            let spans = spans(&s, 1.0);
            let body = 3.0 * (0.15 + 0.85 * 0.8);
            let total = length(&s.points);
            assert_eq!(spans[0].a.r, 0.0, "{sizes} sizes");
            assert_eq!(spans.last().unwrap().b.r, 0.0, "{sizes} sizes");
            let mut reached = false;
            for sp in &spans {
                let k = sp.b;
                let want = body
                    * crate::feel::ease(k.s / long).min(crate::feel::ease((total - k.s) / long));
                assert!(
                    (k.r - want).abs() < 1e-4,
                    "{sizes} sizes, arc {}: {} not {want}",
                    k.s,
                    k.r
                );
                reached |= k.s >= long && (k.r - body).abs() < 1e-5;
            }
            assert!(
                reached,
                "{sizes} sizes: the body is reached where the length says"
            );
        }
    }

    #[test]
    fn pressure_follows_a_monotone_cubic() {
        let pressures = [0.1, 1.0, 0.2, 0.9, 0.0, 1.0, 1.0, 0.5];
        let pts: Vec<StrokePoint> = pressures
            .iter()
            .enumerate()
            .map(|(i, p)| StrokePoint::new(10.0 + i as f32 * 7.0, 30.0 + (i % 2) as f32 * 9.0, *p))
            .collect();
        let s = stroke(
            pts,
            Dynamics {
                pressure: crate::model::PressureDrives::Both,
                ..Dynamics::default_for(BrushKind::Ink)
            },
        );
        let spans = spans(&s, 1.0);
        // Between two points the pressure stays between their pressures.
        let arc = arc_prefix(&s.points);
        for sp in &spans {
            let k = arc.iter().rposition(|a| *a <= sp.b.s - 1e-4).unwrap_or(0);
            let (a, b) = (pressures[k], pressures[(k + 1).min(pressures.len() - 1)]);
            assert!(sp.b.p >= a.min(b) - 1e-5 && sp.b.p <= a.max(b) + 1e-5);
        }
        assert!(spans.len() > 20);
    }

    #[test]
    fn arcs_add_up_left_to_right() {
        let pts = vec![
            StrokePoint::new(0.0, 0.0, 1.0),
            StrokePoint::new(3.0, 4.0, 1.0),
            StrokePoint::new(3.0, 5.5, 1.0),
        ];
        assert_eq!(arc_prefix(&pts), vec![0.0, 5.0, 6.5]);
        assert_eq!(length(&pts), 6.5);
        assert_eq!(arc_prefix(&[]), Vec::<f32>::new());
    }
}

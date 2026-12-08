//! From spans to pixels: each pixel's coverage computed exactly from the spans that reach it,
//! into a per-stroke *state*, then turned into colour once ([`resolve`]).
//!
//! The state is a pixmap used as raw bytes, 4 per pixel:
//!
//! | Mode | Bytes | Combine |
//! |---|---|---|
//! | Solid, Shaded | `[0, 0, 0, a]`, `a` = value × 255 rounded | the maximum |
//! | Graphite | `[d, m, q, q]`: the passes before the current one composited (`d`), the current pass's strongest value (`m`), and the arc length of the latest cover (`q`, a little-endian `u16` in quarter canvas pixels, modulo 16,384 px, or modulo the loop of a closed stroke shorter than that) | the maximum within a pass; a new pass goes over the ones before ([`over`]) |
//! | Deposit | one little-endian `u32`, optical depth in 1/65536 | saturating add |
//!
//! The maximum and the sum are commutative and associative: the pixels do not depend on the
//! order or the batching of the spans. Graphite's combine depends on their order, and only on
//! it: a pixel's state is a function of the spans that cover it, in the stroke's order, so
//! every consumer stamps a stroke's spans in that order and continues a pixel's state (a
//! batch, a tile or the provisional tail starts from the state the spans before it left),
//! never merges two states. That is what makes the live stroke (drawn in pieces, with a
//! provisional tail) the committed one.
//!
//! *Graphite* (the pencil from engine 4) is Shaded per pass. A span covers a pixel at the arc
//! length of the pixel's foot on the span (`s` of its knots, clamped to the span); the gap
//! from the arc length the stroke last covered it at says whether the pen stayed on it (the
//! same pass: the maximum, as Shaded) or travelled away and came back (a new pass: the passes
//! so far composite into `d`, as one stroke over another, and the new pass starts at the
//! span's value), with the thresholds of [`crate::pencil::PASS_SAME`] and
//! [`crate::pencil::PASS_NEW`] (in between, a part of a new pass, eased in). A stroke that
//! closes measures its gaps around its loop ([`StampCtx::period`]), so its end joins its
//! start in one pass. The pixel's value is `d` and `m` composited ([`over`]); with no second
//! pass it is `m`, exactly Shaded's.
//!
//! Per span and pixel centre `P` (global render pixels): the exact distance to the round cone
//! of the span (`sd`), and the box-filtered coverage of the edge, `min(2r, clamp(0.5 - sd))`, so
//! a line thinner than a pixel keeps exactly its width as ink and a tip fades to nothing.
//! *Shaded* strokes take their tone from the pixel's own cross-section: the span whose axis the
//! pixel projects into (its slab), a joint's disc outside both neighbouring slabs (its wedge),
//! or the end caps; tone never comes from a neighbouring disc, so a pressure ramp has no
//! steps. The pencil's paper tooth shades there ([`crate::pencil::shade`]). *Deposit* adds the
//! airbrush's line integral ([`crate::airbrush::at`]).

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "pixel arithmetic: coordinates are clamped to the target before every cast, and \
              values to 0..=255 or 0..=u32::MAX"
)]

use std::sync::OnceLock;

use tiny_skia::Pixmap;

use crate::law::{BrushParams, Mode};
use crate::model::{BrushKind, Rgb8};
use crate::outline::{self, Span, StrokeCtx};
use crate::pencil::{self, PASS_NEW, PASS_SAME, Tooth};
use crate::raster::{Grid, PixelRect};
use crate::{airbrush, grain};

/// Per-stroke data the brush hooks need beyond the law.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StampCtx {
    /// The stroke's length now, canvas pixels.
    pub total: f32,
    /// A stroke that closes: the length of its loop (its length and the closing chord back
    /// to its start), canvas pixels; its arc lengths repeat after it, and a pencil's passes
    /// are judged around it ([`Mode::Graphite`]). 0 for an open stroke.
    pub period: f32,
}

impl StampCtx {
    /// An open stroke now `total` long.
    pub const fn open(total: f32) -> Self {
        Self { total, period: 0.0 }
    }

    /// A stroke walked with `ctx`: its length, and its loop when it closes.
    pub fn of(ctx: &StrokeCtx<'_>) -> Self {
        let period = match (ctx.closes, ctx.points.first(), ctx.points.last()) {
            (true, Some(first), Some(last)) if ctx.points.len() >= 2 => {
                ctx.total + outline::step(last, first)
            }
            _ => 0.0,
        };
        Self {
            total: ctx.total,
            period,
        }
    }
}

/// A span prepared for the pixel loop.
#[derive(Debug, Clone, Copy)]
struct Cone {
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    ra: f32,
    rb: f32,
    dx: f32,
    dy: f32,
    h: f32,
    inv_h: f32,
    /// `sqrt(h - (ra - rb)²)`, `ra - rb`.
    cx: f32,
    cb: f32,
    /// One disc holds the other.
    contained: bool,
    sa: f32,
    sb: f32,
    soft: bool,
    ta: f32,
    tb: f32,
    pa: f32,
    pb: f32,
    /// `A - before`, `None` at the stroke's start.
    back: Option<(f32, f32)>,
    last: bool,
    /// The capsule radius bounding the cone, plus a pixel.
    reach: f32,
    /// The cone inset by [`INSET`] (where every pixel centre is fully covered): its radii, and
    /// the corners of the band between the discs (`None` when one disc holds the other); `None`
    /// when the inset is empty or the edge is soft.
    inner: Option<Inset>,
}

/// A cone inset by [`INSET`]: its radii and the corners of its band (see [`Cone::inner`]).
type Inset = (f32, f32, Option<[[f32; 2]; 4]>);

/// How far inside a cone a pixel centre must lie to be fully covered without working out its
/// distance: half a pixel, and a margin far above the rounding of the distance.
const INSET: f32 = 0.55;

impl Cone {
    fn new(s: &Span) -> Self {
        let (a, b) = (&s.a, &s.b);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let h = dx * dx + dy * dy;
        let cb = a.r - b.r;
        let contained = h <= cb * cb + 1e-6;
        let back = s.before.and_then(|p| {
            let (x, y) = (a.x - p[0], a.y - p[1]);
            (x * x + y * y > 1e-12).then_some((x, y))
        });
        Self {
            ax: a.x,
            ay: a.y,
            bx: b.x,
            by: b.y,
            ra: a.r,
            rb: b.r,
            dx,
            dy,
            h,
            inv_h: if h > 1e-12 { 1.0 / h } else { 0.0 },
            cx: if contained { 0.0 } else { (h - cb * cb).sqrt() },
            cb,
            contained,
            sa: a.soft.clamp(0.0, 1.0),
            sb: b.soft.clamp(0.0, 1.0),
            soft: a.soft > 0.0 || b.soft > 0.0,
            ta: a.tone,
            tb: b.tone,
            pa: a.p,
            pb: b.p,
            back,
            last: s.last,
            reach: a.r.max(b.r) + 1.0,
            inner: Self::inset(a, b, h, contained, a.soft > 0.0 || b.soft > 0.0),
        }
    }

    /// See [`Cone::inner`]. The inset of a round cone is the round cone of the inset discs.
    fn inset(
        a: &outline::Knot,
        b: &outline::Knot,
        h: f32,
        contained: bool,
        soft: bool,
    ) -> Option<Inset> {
        let (ia, ib) = (a.r - INSET, b.r - INSET);
        if soft || ia <= 0.05 || ib <= 0.05 {
            return None;
        }
        if contained || h <= 1e-12 {
            return Some((ia, ib, None));
        }
        let l = h.sqrt();
        let (ux, uy) = ((b.x - a.x) / l, (b.y - a.y) / l);
        let (nx, ny) = (-uy, ux);
        // The outward normals of the two tangent lines: m·u = (rb - ra) / L.
        let sn = (ib - ia) / l;
        let cs = (1.0 - sn * sn).max(0.0).sqrt();
        let m = |side: f32| (sn * ux + side * cs * nx, sn * uy + side * cs * ny);
        let (p, q) = (m(1.0), m(-1.0));
        Some((
            ia,
            ib,
            Some([
                [a.x + ia * p.0, a.y + ia * p.1],
                [b.x + ib * p.0, b.y + ib * p.1],
                [b.x + ib * q.0, b.y + ib * q.1],
                [a.x + ia * q.0, a.y + ia * q.1],
            ]),
        ))
    }

    /// The x-interval of row centre `y` inside the inset cone (every pixel centre there is
    /// fully covered), `None` where there is none. The inset cone is convex, so its row is one
    /// interval: the union of its discs' chords and its band's.
    #[inline]
    fn interior(&self, y: f32) -> Option<(f32, f32)> {
        let (ia, ib, quad) = self.inner?;
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for (cx, cy, r) in [(self.ax, self.ay, ia), (self.bx, self.by, ib)] {
            let dy = y - cy;
            if dy.abs() < r {
                let w = (r * r - dy * dy).sqrt();
                lo = lo.min(cx - w);
                hi = hi.max(cx + w);
            }
        }
        if let Some(q) = quad {
            for k in 0..4 {
                let (p0, p1) = (q[k], q[(k + 1) % 4]);
                if (y - p0[1]) * (y - p1[1]) <= 0.0 && (p1[1] - p0[1]).abs() > 1e-9 {
                    let x = p0[0] + (y - p0[1]) * (p1[0] - p0[0]) / (p1[1] - p0[1]);
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
            }
        }
        (lo < hi).then_some((lo, hi))
    }

    /// The axis parameter of `P` (unclamped) and its signed distance to the cone.
    #[inline]
    fn distance(&self, px: f32, py: f32) -> (f32, f32) {
        let (qx0, qy0) = (px - self.ax, py - self.ay);
        let t = (qx0 * self.dx + qy0 * self.dy) * self.inv_h;
        if self.contained {
            let sd = if self.ra >= self.rb {
                (qx0 * qx0 + qy0 * qy0).sqrt() - self.ra
            } else {
                let (ex, ey) = (px - self.bx, py - self.by);
                (ex * ex + ey * ey).sqrt() - self.rb
            };
            return (t, sd);
        }
        let qx = (qx0 * self.dy - qy0 * self.dx).abs() * self.inv_h;
        let qy = t;
        let k = self.cx * qy - self.cb * qx;
        let n = qx * qx + qy * qy;
        let sd = if k < 0.0 {
            (self.h * n).sqrt() - self.ra
        } else if k > self.cx {
            (self.h * (n + 1.0 - 2.0 * qy)).max(0.0).sqrt() - self.rb
        } else {
            self.cx * qx + self.cb * qy - self.ra
        };
        (t, sd)
    }

    /// The coverage of `P` given its axis parameter `t` and distance `sd`, and the distance
    /// from the axis point and the radius there.
    #[inline]
    fn coverage(&self, px: f32, py: f32, t: f32, sd: f32) -> (f32, f32, f32) {
        let tc = t.clamp(0.0, 1.0);
        let r = self.ra + (self.rb - self.ra) * tc;
        let hard = (0.5 - sd).clamp(0.0, 1.0).min(2.0 * r);
        let (ex, ey) = (px - (self.ax + self.dx * tc), py - (self.ay + self.dy * tc));
        let e = (ex * ex + ey * ey).sqrt();
        if !self.soft {
            return (hard, e, r);
        }
        let sg = self.sa + (self.sb - self.sa) * tc;
        let soft = if e < r {
            let f = 1.0 - e / r;
            f * f
        } else {
            0.0
        };
        (hard + (soft - hard) * sg, e, r)
    }

    /// The x-interval of pixel centres on row centre `y` within reach of the cone.
    #[inline]
    fn row(&self, y: f32, rr: f32) -> Option<(f32, f32)> {
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for (cx, cy) in [(self.ax, self.ay), (self.bx, self.by)] {
            let dy = y - cy;
            if dy.abs() <= rr {
                let w = (rr * rr - dy * dy).sqrt();
                lo = lo.min(cx - w);
                hi = hi.max(cx + w);
            }
        }
        if self.h > 1e-12 {
            let l = self.h.sqrt();
            let (ux, uy) = (self.dx / l, self.dy / l);
            let dy = y - self.ay;
            // |(x - ax) uy - dy ux| <= rr and 0 <= (x - ax) ux + dy uy <= l.
            let mut a = f32::NEG_INFINITY;
            let mut b = f32::INFINITY;
            let mut ok = true;
            let mut clip = |coef: f32, off: f32, min: f32, max: f32| {
                // min <= coef·X + off <= max, X = x - ax.
                if coef.abs() < 1e-9 {
                    if off < min || off > max {
                        ok = false;
                    }
                } else {
                    let (p, q) = ((min - off) / coef, (max - off) / coef);
                    a = a.max(p.min(q));
                    b = b.min(p.max(q));
                }
            };
            clip(uy, -dy * ux, -rr, rr);
            clip(ux, dy * uy, 0.0, l);
            if ok && a <= b {
                lo = lo.min(self.ax + a);
                hi = hi.max(self.ax + b);
            }
        }
        (lo <= hi).then_some((lo, hi))
    }
}

/// `v` (0 to 1, or a little over) as a byte, rounded to the nearest level: a cast after adding
/// a half, rather than `f32::round`, which is a library call on the baseline x86-64 target and
/// would cost more than the rest of a pixel.
#[inline]
fn level(v: f32) -> u8 {
    (v * 255.0 + 0.5).min(255.0) as u8
}

/// The pixel columns `x0..x1` of `target` (pixel `(0, 0)` at render pixel `ox`) whose centres
/// lie in `lo..=hi`.
#[inline]
fn columns(lo: f32, hi: f32, ox: i32, x0: i32, x1: i32) -> (i32, i32) {
    let a = ((lo - 0.5).ceil() as i32 - ox).max(x0);
    let b = ((hi - 0.5).floor() as i32 - ox + 1).min(x1);
    (a, b)
}

/// A shade for a Shaded stroke.
trait Shader {
    fn shade(&self, p: f32, u: f32, gx: f32, gy: f32, tone: f32) -> f32;
}

struct Plain;

impl Shader for Plain {
    #[inline]
    fn shade(&self, _: f32, _: f32, _: f32, _: f32, tone: f32) -> f32 {
        tone
    }
}

struct Graphite {
    engine: crate::model::Engine,
    inv_scale: f32,
    scale: f32,
}

impl Shader for Graphite {
    #[inline]
    fn shade(&self, p: f32, u: f32, gx: f32, gy: f32, tone: f32) -> f32 {
        pencil::shade(
            &Tooth {
                engine: self.engine,
                p,
                u,
                cx: gx * self.inv_scale,
                cy: gy * self.inv_scale,
                scale: self.scale,
            },
            tone,
        )
    }
}

/// The pixels a stamp changed, as a box (target pixels).
#[derive(Debug, Default)]
struct Changed(Option<PixelRect>);

impl Changed {
    /// Row `y` changed from column `x0` to `x1` (inclusive); nothing when `x0 > x1`.
    #[inline]
    fn row(&mut self, y: i32, x0: i32, x1: i32) {
        if x0 > x1 {
            return;
        }
        let r = PixelRect {
            x0,
            y0: y,
            x1: x1 + 1,
            y1: y + 1,
        };
        self.0 = Some(self.0.map_or(r, |c| c.union(r)));
    }
}

/// Stamps `spans` of a stroke with `law` into a state `target` whose pixel `(0, 0)` is render
/// pixel `grid.offset`; returns the box of the pixels it changed (target pixels; for Deposit,
/// those the spans reach). A wide brush's newest span mostly lies on pixels already at their
/// final value, so the box is often far smaller than the span's.
pub fn stamp(
    target: &mut Pixmap,
    spans: &[Span],
    law: BrushParams,
    ctx: &StampCtx,
    grid: Grid,
) -> Option<PixelRect> {
    let mut touched: Option<PixelRect> = None;
    let (w, h) = (target.width() as i32, target.height() as i32);
    for s in spans {
        let r = s.rect(law.mode());
        let Some(r) = (PixelRect {
            x0: r.x0 - grid.offset.0,
            y0: r.y0 - grid.offset.1,
            x1: r.x1 - grid.offset.0,
            y1: r.y1 - grid.offset.1,
        })
        .clamp(w as u32, h as u32) else {
            continue;
        };
        touched = Some(touched.map_or(r, |t| t.union(r)));
    }
    let touched = touched?;
    let mut changed = Changed::default();
    match law.mode() {
        Mode::Solid => {
            let (mut prev, mut full) = (FullRows::default(), FullRows::default());
            for s in spans {
                solid(
                    target,
                    &Cone::new(s),
                    grid,
                    (&prev, &mut full),
                    &mut changed,
                );
                std::mem::swap(&mut prev, &mut full);
            }
        }
        Mode::Shaded => {
            if law.kind == BrushKind::Pencil && pencil::textured(law.dynamics) {
                let g = Graphite {
                    engine: law.dynamics.engine,
                    inv_scale: 1.0 / grid.scale,
                    scale: grid.scale,
                };
                for s in spans {
                    shaded(
                        target,
                        &Cone::new(s),
                        prev_cone(s).as_ref(),
                        grid,
                        &g,
                        &mut changed,
                    );
                }
            } else {
                for s in spans {
                    shaded(
                        target,
                        &Cone::new(s),
                        prev_cone(s).as_ref(),
                        grid,
                        &Plain,
                        &mut changed,
                    );
                }
            }
        }
        Mode::Graphite => {
            let passes = Passes::new(law, *ctx, grid.scale);
            let g = Graphite {
                engine: law.dynamics.engine,
                inv_scale: 1.0 / grid.scale,
                scale: grid.scale,
            };
            for s in spans {
                graphite(
                    target,
                    s,
                    prev_cone(s).as_ref(),
                    grid,
                    (&g, passes),
                    &mut changed,
                );
            }
        }
        Mode::Deposit => {
            for s in spans {
                let air =
                    airbrush::prepare(law.dynamics.engine, s, ctx.total, law.size, grid.scale);
                deposit(target, &air, grid);
            }
            return Some(touched);
        }
    }
    changed.0
}

/// The rows `y0..y1` of `target` a cone may touch.
fn rows(c: &Cone, grid: Grid, h: i32) -> (i32, i32) {
    let top = c.ay.min(c.by) - c.reach;
    let bottom = c.ay.max(c.by) + c.reach;
    let y0 = ((top - 0.5).ceil() as i32 - grid.offset.1).max(0);
    let y1 = ((bottom - 0.5).floor() as i32 - grid.offset.1 + 1).min(h);
    (y0, y1)
}

/// The columns of a Solid cone's inset interval, row by row from `y0`: what [`solid`] set to
/// full (or found full) on each row it stamped; empty on a row without one.
#[derive(Debug, Default)]
struct FullRows {
    y0: i32,
    cols: Vec<(i32, i32)>,
}

impl FullRows {
    /// The full columns on row `y` (empty off the rows).
    fn at(&self, y: i32) -> (i32, i32) {
        usize::try_from(y - self.y0)
            .ok()
            .and_then(|i| self.cols.get(i).copied())
            .unwrap_or((0, 0))
    }

    /// Starts again for a cone stamped from row `y0`.
    fn reset(&mut self, y0: i32) {
        self.y0 = y0;
        self.cols.clear();
    }
}

/// Stamps cone `c` of a Solid stroke and records its inset interval in `full`. `prev` holds
/// that of the cone stamped just before it into the same `target`: those pixels are full
/// already (it set them or found them so), so they are skipped without being read, which
/// changes nothing but the time. A wide brush's next cone mostly lies inside the one before.
fn solid(
    target: &mut Pixmap,
    c: &Cone,
    grid: Grid,
    (prev, full): (&FullRows, &mut FullRows),
    changed: &mut Changed,
) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    let (y0, y1) = rows(c, grid, h);
    full.reset(y0);
    let stride = w as usize * 4;
    let data = target.data_mut();
    for y in y0..y1 {
        let gy = (y + grid.offset.1) as f32 + 0.5;
        let Some((lo, hi)) = c.row(gy, c.reach) else {
            full.cols.push((0, 0));
            continue;
        };
        let (x0, x1) = columns(lo, hi, grid.offset.0, 0, w);
        // Fully covered without the distance: the inset cone's interval.
        let (f0, f1) = c
            .interior(gy)
            .map_or((x0, x0), |(a, b)| columns(a, b, grid.offset.0, x0, x1));
        full.cols.push((f0, f1));
        // Full already: the previous cone's inset interval.
        let (s0, s1) = prev.at(y);
        let row = y as usize * stride;
        let (mut c0, mut c1) = (i32::MAX, i32::MIN);
        let (before, after) = if s0 < s1 {
            (x0..x1.min(s0), x0.max(s1)..x1)
        } else {
            (x0..x1, x1..x1)
        };
        for x in before.chain(after) {
            let i = row + x as usize * 4 + 3;
            if data[i] == 255 {
                continue;
            }
            if x >= f0 && x < f1 {
                data[i] = 255;
                (c0, c1) = (c0.min(x), c1.max(x));
                continue;
            }
            let gx = (x + grid.offset.0) as f32 + 0.5;
            let (t, sd) = c.distance(gx, gy);
            if sd >= 0.5 {
                continue;
            }
            let (cov, _, _) = c.coverage(gx, gy, t, sd);
            let a8 = level(cov);
            if a8 > data[i] {
                data[i] = a8;
                (c0, c1) = (c0.min(x), c1.max(x));
            }
        }
        changed.row(y, c0, c1);
    }
}

/// The previous span's cone (from the knot before `a` to `a`), when a Shaded span needs it:
/// its own cone grows past the disc at `a` (its back is outside the previous cone), or the
/// previous cone shrinks into `a` (its front bulges past the disc at `a`). The previous cone takes
/// `a`'s tone, pressure and softness.
fn prev_cone(s: &Span) -> Option<Cone> {
    let p = s.before?;
    if s.b.r <= s.a.r + 1e-4 && s.before_r <= s.a.r + 1e-4 {
        return None;
    }
    let k = outline::Knot {
        x: p[0],
        y: p[1],
        r: s.before_r,
        ..s.a
    };
    Some(Cone::new(&Span {
        a: k,
        b: s.a,
        before: None,
        before_r: 0.0,
        last: false,
    }))
}

/// The pixel rows of `target` within reach of `c` (and of `extra`, if any).
fn rows_with(c: &Cone, extra: Option<&Cone>, grid: Grid, h: i32) -> (i32, i32) {
    let (mut y0, mut y1) = rows(c, grid, h);
    if let Some(e) = extra {
        let (a, b) = rows(e, grid, h);
        (y0, y1) = (y0.min(a), y1.max(b));
    }
    (y0, y1)
}

/// A Shaded span's pixels. Each pixel of the stroke takes its tone from one place, so a
/// pressure ramp has no steps, and every pixel of the union of the cones is painted by some
/// span, so a radius that changes faster than the pen moves leaves no holes:
///
/// - its slab (`0 <= t <= 1`), at the tone there;
/// - behind `a` (`t < 0`): at the stroke's start, its start cap; past the previous span's end
///   (the outside of a turn), its wedge; and where the cone grows past the disc at `a` faster
///   than the previous cone reaches (a press while the pen hardly moves), the pixels the
///   previous cone does not fully cover. All at `a`'s tone;
/// - past `b` (`t > 1`), only the last span: its end cap at `b`'s tone;
/// - the previous cone's bulge past the disc at `a` (a lift while the pen hardly moves: the
///   disc before reaches further than this span), where this cone does not fully cover it, at
///   `a`'s tone.
///
/// Anywhere else a neighbour's slab or wedge covers the pixel. The value is the coverage
/// times the shade, the largest of the regions that reach the pixel.
fn shaded(
    target: &mut Pixmap,
    c: &Cone,
    prev: Option<&Cone>,
    grid: Grid,
    shader: &impl Shader,
    changed: &mut Changed,
) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    // The previous cone's front bulges past `a`: this span paints it.
    let bulge = prev.filter(|p| p.ra > c.ra + 1e-4);
    // This cone's back grows past `a`.
    let grow = prev.filter(|_| c.rb > c.ra + 1e-4);
    let (y0, y1) = rows_with(c, bulge, grid, h);
    let stride = w as usize * 4;
    let most = level(c.ta.max(c.tb).clamp(0.0, 1.0));
    // A steep cone (its radius changes by much of its length): a pixel inside it may lie
    // further from the axis than the radius there, so its depth comes from the distance.
    let steep = (c.rb - c.ra).abs() > 0.3 * c.h.sqrt();
    let data = target.data_mut();
    for y in y0..y1 {
        let gy = (y + grid.offset.1) as f32 + 0.5;
        let mut span = c.row(gy, c.reach);
        if let Some(b) = bulge
            && let Some((lo, hi)) = b.row(gy, b.reach)
        {
            span = Some(span.map_or((lo, hi), |(l, r)| (l.min(lo), r.max(hi))));
        }
        let Some((lo, hi)) = span else {
            continue;
        };
        let (x0, x1) = columns(lo, hi, grid.offset.0, 0, w);
        let row = y as usize * stride;
        let (mut c0, mut c1) = (i32::MAX, i32::MIN);
        for x in x0..x1 {
            let i = row + x as usize * 4 + 3;
            if data[i] >= most {
                continue;
            }
            let gx = (x + grid.offset.0) as f32 + 0.5;
            let t = ((gx - c.ax) * c.dx + (gy - c.ay) * c.dy) * c.inv_h;
            // The pixel's region: 0 its slab, 1 the start cap or wedge, 2 the end cap, 3 the
            // back where this cone outgrows the previous one; `None`: none of this span's.
            let region = if (0.0..=1.0).contains(&t) {
                Some(0)
            } else if t < 0.0 {
                match c.back {
                    None => Some(1),
                    Some((bx, by)) if (gx - c.ax) * bx + (gy - c.ay) * by > 0.0 => Some(1),
                    Some(_) => grow.and_then(|p| (p.distance(gx, gy).1 > -0.5).then_some(3)),
                }
            } else if c.last {
                Some(2)
            } else {
                None
            };
            let mut v = 0.0f32;
            let mut own: Option<(f32, f32)> = None;
            if let Some(region) = region {
                let (t, sd) = c.distance(gx, gy);
                own = Some((t, sd));
                if sd < 0.5 {
                    let (cov, e, r) = c.coverage(gx, gy, t, sd);
                    if cov > 0.0 {
                        let (tone, p, u) = match region {
                            0 => {
                                let u = if r > 0.0 {
                                    if steep {
                                        (e / r).min(1.0 + sd / r)
                                    } else {
                                        e / r
                                    }
                                } else {
                                    1.0
                                };
                                (c.ta + (c.tb - c.ta) * t, c.pa + (c.pb - c.pa) * t, u)
                            }
                            1 => (c.ta, c.pa, if c.ra > 0.0 { e / c.ra } else { 1.0 }),
                            3 => (c.ta, c.pa, (1.0 + sd / c.rb.max(1e-6)).max(0.0)),
                            _ => {
                                let (ex, ey) = (gx - c.bx, gy - c.by);
                                let d = (ex * ex + ey * ey).sqrt();
                                (c.tb, c.pb, if c.rb > 0.0 { d / c.rb } else { 1.0 })
                            }
                        };
                        v = cov * shader.shade(p, u, gx, gy, tone).clamp(0.0, 1.0);
                    }
                }
            }
            // The previous cone's bulge past `a`, where this cone does not fully cover it.
            if let Some(b) = bulge {
                let tp = ((gx - b.ax) * b.dx + (gy - b.ay) * b.dy) * b.inv_h;
                if tp > 1.0 {
                    let (tp, sdp) = b.distance(gx, gy);
                    let sd = own.map_or_else(|| c.distance(gx, gy).1, |o| o.1);
                    if sdp < 0.5 && sd > -0.5 {
                        let (cov, _, _) = b.coverage(gx, gy, tp, sdp);
                        let u = (1.0 + sdp / b.ra.max(1e-6)).max(0.0);
                        v = v.max(cov * shader.shade(c.pa, u, gx, gy, c.ta).clamp(0.0, 1.0));
                    }
                }
            }
            if v <= 0.0 {
                continue;
            }
            let a8 = level(v);
            if a8 > data[i] {
                data[i] = a8;
                (c0, c1) = (c0.min(x), c1.max(x));
            }
        }
        changed.row(y, c0, c1);
    }
}

/// Arc lengths are stored in this many parts of a canvas pixel ([`Mode::Graphite`]).
const ARC_UNITS: f32 = 4.0;
/// The stored arc length wraps after this many canvas pixels (a `u16` of [`ARC_UNITS`]): on
/// an open stroke a gap is read as the shorter way round, up to half of it (8,192 px). A
/// closed stroke whose loop is shorter stores its arcs modulo the loop ([`Passes::arc`]), so
/// they never wrap.
const ARC_WRAP: f32 = 65_536.0 / ARC_UNITS;

/// Arc length `s` (canvas pixels) as stored ([`ARC_UNITS`], modulo [`ARC_WRAP`]).
#[inline]
fn arc(s: f32) -> u16 {
    // A cast after adding a half, as in `level`; the wrap keeps the low 16 bits.
    ((s.max(0.0) * ARC_UNITS + 0.5) as u32 & 0xffff) as u16
}

/// Pass `m` (the current pass's value) over the passes before it, `d`: source-over of one
/// alpha over another as tiny-skia composites a stroke over the strokes under it
/// (`m + d·(255 − m)/255`, its division by 255 rounded as it rounds it), so passes in one
/// stroke build up as separate strokes do. `over(0, m)` is `m`.
#[inline]
pub(crate) fn over(d: u8, m: u8) -> u8 {
    let (d, m) = (u32::from(d), u32::from(m));
    (m + ((d * (255 - m) + 255) >> 8)).min(255) as u8
}

/// Where a pencil's passes end ([`Mode::Graphite`]), for one stroke at one scale.
#[derive(Debug, Clone, Copy)]
struct Passes {
    /// A gap shorter than this is the same pass, canvas pixels.
    same: f32,
    /// From this gap on, a new pass.
    new: f32,
    /// The stroke's loop when it closes and it is shorter than the stored arcs' wrap
    /// ([`StampCtx::period`], [`ARC_WRAP`]); 0 otherwise.
    period: f32,
}

impl Passes {
    fn new(law: BrushParams, ctx: StampCtx, scale: f32) -> Self {
        let width = law.pass_width(scale);
        Self {
            same: PASS_SAME * width,
            new: PASS_NEW * width,
            period: if ctx.period > 0.0 && ctx.period < ARC_WRAP {
                ctx.period
            } else {
                0.0
            },
        }
    }

    /// Arc length `s` (canvas pixels) as stored ([`arc`]): on a closed stroke, modulo its
    /// loop, which is shorter than the wrap, so a stored arc never wraps there; an arc under
    /// the loop's length is stored as on an open stroke.
    #[inline]
    fn arc(self, s: f32) -> u16 {
        if self.period > 0.0 {
            arc(s.rem_euclid(self.period))
        } else {
            arc(s)
        }
    }

    /// How much of a new pass a cover at arc `q` is when the stroke last covered the pixel
    /// at `last` (stored arcs, [`Passes::arc`]): 0 the same pass, 1 a new one, eased in
    /// between. On an open stroke the gap is the shorter way round the wrap; on a closed one,
    /// the shorter way round the loop.
    #[inline]
    fn weight(self, last: u16, q: u16) -> f32 {
        let gap = if self.period > 0.0 {
            let r = (f32::from(q) - f32::from(last)).abs() / ARC_UNITS % self.period;
            r.min(self.period - r)
        } else {
            f32::from((q.wrapping_sub(last) as i16).unsigned_abs()) / ARC_UNITS
        };
        if gap < self.same {
            0.0
        } else if gap >= self.new {
            1.0
        } else {
            grain::smoothstep(self.same, self.new, gap)
        }
    }
}

/// A Graphite pixel's passes `(d, m)` after a cover with value `v` that is `w` of a new pass
/// ([`Passes::weight`]): the same pass keeps the strongest value; a new one composites the
/// passes so far into `d` ([`over`]) and starts at `v`; part of a new one moves `d` that part
/// of the way and gives the pixel that part of the way from the same pass's value to the new
/// pass's, so a retraced line darkens without an edge.
#[inline]
fn combine(d: u8, m: u8, v: u8, w: f32) -> (u8, u8) {
    if w <= 0.0 {
        return (d, m.max(v));
    }
    let before = over(d, m);
    if w >= 1.0 {
        return (before, v);
    }
    let same = f32::from(over(d, m.max(v)));
    let new = f32::from(over(before, v));
    let want = same + (new - same) * w;
    let nd = level((f32::from(d) + (f32::from(before) - f32::from(d)) * w) / 255.0);
    let room = 255.0 - f32::from(nd);
    let nm = if room > 0.0 {
        ((want - f32::from(nd)) / room).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (nd, level(nm))
}

/// A Graphite span's pixels: the regions and the value of [`shaded`], and the pixel's passes
/// ([`combine`]) after the cover, which is at the arc length of the pixel's foot on the span.
/// Every pixel the span covers is visited (no pixel is final: a later pass darkens it), but a
/// pixel already at the span's strongest tone in the same pass only takes the new arc length,
/// without its shade worked out.
fn graphite(
    target: &mut Pixmap,
    s: &Span,
    prev: Option<&Cone>,
    grid: Grid,
    (shader, passes): (&impl Shader, Passes),
    changed: &mut Changed,
) {
    let c = &Cone::new(s);
    let (w, h) = (target.width() as i32, target.height() as i32);
    let bulge = prev.filter(|p| p.ra > c.ra + 1e-4);
    let grow = prev.filter(|_| c.rb > c.ra + 1e-4);
    let (y0, y1) = rows_with(c, bulge, grid, h);
    let stride = w as usize * 4;
    let most = level(c.ta.max(c.tb).clamp(0.0, 1.0));
    let steep = (c.rb - c.ra).abs() > 0.3 * c.h.sqrt();
    let sa = s.a.s;
    let mut ds = s.b.s - sa;
    if passes.period > 0.0 && ds.abs() > 0.5 * passes.period {
        // Round the loop: a closed stroke's closing segment ends at its length and the start
        // retraced after it begins again at 0, the same place.
        ds -= passes.period * (ds / passes.period).round();
    }
    let data = target.data_mut();
    for y in y0..y1 {
        let gy = (y + grid.offset.1) as f32 + 0.5;
        let mut span = c.row(gy, c.reach);
        if let Some(b) = bulge
            && let Some((lo, hi)) = b.row(gy, b.reach)
        {
            span = Some(span.map_or((lo, hi), |(l, r)| (l.min(lo), r.max(hi))));
        }
        let Some((lo, hi)) = span else {
            continue;
        };
        let (x0, x1) = columns(lo, hi, grid.offset.0, 0, w);
        let row = y as usize * stride;
        let (mut c0, mut c1) = (i32::MAX, i32::MIN);
        for x in x0..x1 {
            let gx = (x + grid.offset.0) as f32 + 0.5;
            let t = ((gx - c.ax) * c.dx + (gy - c.ay) * c.dy) * c.inv_h;
            // The pixel's region, as in `shaded`.
            let region = if (0.0..=1.0).contains(&t) {
                Some(0)
            } else if t < 0.0 {
                match c.back {
                    None => Some(1),
                    Some((bx, by)) if (gx - c.ax) * bx + (gy - c.ay) * by > 0.0 => Some(1),
                    Some(_) => grow.and_then(|p| (p.distance(gx, gy).1 > -0.5).then_some(3)),
                }
            } else if c.last {
                Some(2)
            } else {
                None
            };
            // Its own cover (region, coverage, distance from the axis point, radius there)
            // and the previous cone's bulge (coverage, depth), where they reach it.
            let mut own = None;
            let mut own_sd = None;
            if let Some(region) = region {
                let (t, sd) = c.distance(gx, gy);
                own_sd = Some(sd);
                if sd < 0.5 {
                    let (cov, e, r) = c.coverage(gx, gy, t, sd);
                    if cov > 0.0 {
                        own = Some((region, t, sd, cov, e, r));
                    }
                }
            }
            let mut side = None;
            if let Some(b) = bulge {
                let tp = ((gx - b.ax) * b.dx + (gy - b.ay) * b.dy) * b.inv_h;
                if tp > 1.0 {
                    let (tp, sdp) = b.distance(gx, gy);
                    let sd = own_sd.unwrap_or_else(|| c.distance(gx, gy).1);
                    if sdp < 0.5 && sd > -0.5 {
                        let (cov, _, _) = b.coverage(gx, gy, tp, sdp);
                        if cov > 0.0 {
                            side = Some((cov, (1.0 + sdp / b.ra.max(1e-6)).max(0.0)));
                        }
                    }
                }
            }
            if own.is_none() && side.is_none() {
                continue;
            }
            let i = row + x as usize * 4;
            let q = passes.arc(sa + t.clamp(0.0, 1.0) * ds);
            let (d, m) = (data[i], data[i + 1]);
            let weight = passes.weight(u16::from_le_bytes([data[i + 2], data[i + 3]]), q);
            let (nd, nm) = if weight <= 0.0 && m >= most {
                // The same pass, already at the most this span gives.
                (d, m)
            } else {
                let mut v = 0.0f32;
                if let Some((region, t, sd, cov, e, r)) = own {
                    let (tone, p, u) = match region {
                        0 => {
                            let u = if r > 0.0 {
                                if steep {
                                    (e / r).min(1.0 + sd / r)
                                } else {
                                    e / r
                                }
                            } else {
                                1.0
                            };
                            (c.ta + (c.tb - c.ta) * t, c.pa + (c.pb - c.pa) * t, u)
                        }
                        1 => (c.ta, c.pa, if c.ra > 0.0 { e / c.ra } else { 1.0 }),
                        3 => (c.ta, c.pa, (1.0 + sd / c.rb.max(1e-6)).max(0.0)),
                        _ => {
                            let (ex, ey) = (gx - c.bx, gy - c.by);
                            let d = (ex * ex + ey * ey).sqrt();
                            (c.tb, c.pb, if c.rb > 0.0 { d / c.rb } else { 1.0 })
                        }
                    };
                    v = cov * shader.shade(p, u, gx, gy, tone).clamp(0.0, 1.0);
                }
                if let Some((cov, u)) = side {
                    v = v.max(cov * shader.shade(c.pa, u, gx, gy, c.ta).clamp(0.0, 1.0));
                }
                combine(d, m, level(v), weight)
            };
            let [q0, q1] = q.to_le_bytes();
            let new = [nd, nm, q0, q1];
            if data[i..i + 4] != new {
                data[i..i + 4].copy_from_slice(&new);
                (c0, c1) = (c0.min(x), c1.max(x));
            }
        }
        changed.row(y, c0, c1);
    }
}

/// The spacing of the lattice a deposit of kernel radius `r` (render pixels) is worked out on
/// and interpolated from (1: every pixel). The spray is smooth over its radius, so a lattice of
/// up to a 24th of it, at most 8 pixels, interpolates (bicubic, so the slope stays continuous)
/// within far less than a level and costs a fraction of the line integral at every pixel.
fn lattice_step(r: f32) -> i32 {
    if r >= 192.0 {
        8
    } else if r >= 96.0 {
        4
    } else if r >= 48.0 {
        2
    } else {
        1
    }
}

/// The uniform Catmull-Rom weights of the four nodes around a point `t` (0..1) of the way from
/// the second to the third.
#[inline]
fn cubic_weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

fn deposit(target: &mut Pixmap, air: &airbrush::Air, grid: Grid) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    let [bx0, by0, bx1, by1] = airbrush::reach(air);
    let y0 = ((by0 - 0.5).ceil() as i32 - grid.offset.1).max(0);
    let y1 = ((by1 - 0.5).floor() as i32 - grid.offset.1 + 1).min(h);
    if y0 >= y1 {
        return;
    }
    // The capsule the deposit lies in, as a cone for its rows' intervals.
    let (a, b, r) = airbrush::extent(air);
    let knot = |p: [f32; 2]| outline::Knot {
        x: p[0],
        y: p[1],
        r,
        tone: 0.0,
        p: 0.0,
        soft: 0.0,
        s: 0.0,
    };
    let capsule = Cone::new(&Span {
        a: knot(a),
        b: knot(b),
        before: None,
        before_r: 0.0,
        last: true,
    });
    // The lattice: node (i, j) at the centre of render pixel (i·k, j·k), global, so a pixel's
    // value does not depend on the target it is stamped into.
    let k = lattice_step(r);
    let nodes = (k > 1).then(|| {
        // A pixel more than the reach on each side (the rows' intervals reach half a pixel
        // further than the box).
        let gx0 = ((bx0 - 1.5).floor() as i32).max(grid.offset.0);
        let gx1 = ((bx1 + 1.5).ceil() as i32)
            .min(grid.offset.0 + w)
            .max(gx0 + 1);
        // One node more on each side for the cubic.
        let i0 = gx0.div_euclid(k) - 1;
        let i1 = (gx1 - 1).div_euclid(k) + 3;
        let j0 = (y0 + grid.offset.1).div_euclid(k) - 1;
        let j1 = (y1 - 1 + grid.offset.1).div_euclid(k) + 3;
        let nw = (i1 - i0).max(0) as usize;
        let mut v = Vec::with_capacity(nw * (j1 - j0).max(0) as usize);
        for j in j0..j1 {
            let py = (j * k) as f32 + 0.5;
            for i in i0..i1 {
                v.push(airbrush::at(air, (i * k) as f32 + 0.5, py));
            }
        }
        (v, i0, j0, nw)
    });
    let inv_k = 1.0 / k as f32;
    let stride = w as usize * 4;
    let data = target.data_mut();
    for y in y0..y1 {
        let gyi = y + grid.offset.1;
        let gy = gyi as f32 + 0.5;
        let Some((lo, hi)) = capsule.row(gy, r + 0.5) else {
            continue;
        };
        let (mut x0, mut x1) = columns(lo, hi, grid.offset.0, 0, w);
        if let Some((_, i0, _, nw)) = &nodes {
            // Within the lattice (it covers the reach and a pixel more).
            x0 = x0.max((i0 + 1) * k - grid.offset.0);
            x1 = x1.min((i0 + *nw as i32 - 2) * k - grid.offset.0);
        }
        if x0 >= x1 {
            continue;
        }
        let row = y as usize * stride;
        let cells = &mut data[row + x0 as usize * 4..row + x1 as usize * 4];
        let add = |px: &mut [u8; 4], d: f32| {
            if d > 0.0 {
                // Rounded to the nearest unit (`d` is positive): a cast, not a call to `round`.
                let q = (d * 65536.0 + 0.5).min(4.0e9) as u32;
                *px = u32::from_le_bytes(*px).saturating_add(q).to_le_bytes();
            }
        };
        match &nodes {
            None => {
                let mut gx = (x0 + grid.offset.0) as f32 + 0.5;
                for px in cells.as_chunks_mut::<4>().0 {
                    add(px, airbrush::at(air, gx, gy));
                    gx += 1.0;
                }
            }
            Some((v, i0, j0, nw)) => {
                let j = gyi.div_euclid(k) - j0;
                let wy = cubic_weights(gyi.rem_euclid(k) as f32 * inv_k);
                let rows: [&[f32]; 4] = std::array::from_fn(|c| {
                    let r = (j - 1 + c as i32) as usize;
                    &v[r * nw..(r + 1) * nw]
                });
                // The nodes' column values on this row (cubic in y).
                let col = |i: usize| -> f32 { (0..4).map(|c| wy[c] * rows[c][i]).sum() };
                let wx: [[f32; 4]; 8] = std::array::from_fn(|m| cubic_weights(m as f32 * inv_k));
                let gxi = x0 + grid.offset.0;
                let mut i = (gxi.div_euclid(k) - i0) as usize;
                let mut m = gxi.rem_euclid(k) as usize;
                let mut win = [col(i - 1), col(i), col(i + 1), col(i + 2)];
                for px in cells.as_chunks_mut::<4>().0 {
                    let w = &wx[m];
                    add(
                        px,
                        w[0] * win[0] + w[1] * win[1] + w[2] * win[2] + w[3] * win[3],
                    );
                    m += 1;
                    if m == k as usize {
                        m = 0;
                        i += 1;
                        if i + 2 < *nw {
                            win = [win[1], win[2], win[3], col(i + 2)];
                        }
                    }
                }
            }
        }
    }
}

/// Whether stamping `spans` into state `target` (its pixel `(0, 0)` at render pixel
/// `grid.offset`) could change any of its pixels inside `area` (target pixels). Exact for Solid
/// strokes (a pixel changes when the span's value there is above it); for Shaded strokes, when
/// a pixel within a span's reach is below the span's strongest tone; for Deposit and Graphite
/// strokes (a later pass darkens any pixel), when a span reaches `area` at all. A tile of a
/// stroke being drawn that the spans still changing cannot change keeps the pixels it showed
/// (the inside of a wide brush, behind its end).
pub fn could_change(
    target: &Pixmap,
    spans: &[Span],
    law: BrushParams,
    grid: Grid,
    area: PixelRect,
) -> bool {
    let mode = law.mode();
    let Some(area) = area.clamp(target.width(), target.height()) else {
        return false;
    };
    let stride = target.width() as usize * 4;
    let data = target.data();
    for s in spans {
        let r = s.rect(mode).minus(grid.offset);
        let Some(r) = r.intersect(area) else {
            continue;
        };
        if matches!(mode, Mode::Deposit | Mode::Graphite) {
            return true;
        }
        let c = Cone::new(s);
        let prev = if mode == Mode::Shaded {
            prev_cone(s)
        } else {
            None
        };
        let most = if mode == Mode::Shaded {
            level(c.ta.max(c.tb).clamp(0.0, 1.0))
        } else {
            255
        };
        for y in r.y0..r.y1 {
            let gy = (y + grid.offset.1) as f32 + 0.5;
            let mut span = c.row(gy, c.reach);
            if let Some(p) = &prev
                && let Some((lo, hi)) = p.row(gy, p.reach)
            {
                span = Some(span.map_or((lo, hi), |(l, h)| (l.min(lo), h.max(hi))));
            }
            let Some((lo, hi)) = span else {
                continue;
            };
            let (x0, x1) = columns(lo, hi, grid.offset.0, r.x0, r.x1);
            let row = y as usize * stride;
            for x in x0..x1 {
                let v = data[row + x as usize * 4 + 3];
                if v >= most {
                    continue;
                }
                if mode == Mode::Shaded {
                    return true;
                }
                let gx = (x + grid.offset.0) as f32 + 0.5;
                let (t, sd) = c.distance(gx, gy);
                if sd < 0.5 && level(c.coverage(gx, gy, t, sd).0) > v {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether every pixel of state `target` inside `area` (target pixels) is at 255 (Solid and
/// Shaded only): nothing can raise it.
pub fn full(target: &Pixmap, area: PixelRect) -> bool {
    let Some(area) = area.clamp(target.width(), target.height()) else {
        return true;
    };
    let stride = target.width() as usize * 4;
    let data = target.data();
    (area.y0..area.y1).all(|y| {
        let row = y as usize * stride;
        data[row + area.x0 as usize * 4..row + area.x1 as usize * 4]
            .iter()
            .skip(3)
            .step_by(4)
            .all(|v| *v == 255)
    })
}

/// Combines state `src` (its pixel `(0, 0)` at `src_rect`'s corner) into state `dst` (at
/// `dst_rect`'s corner) where they overlap, by `mode`'s rule. The rects are in one coordinate
/// system and give each pixmap's position and size. A Graphite `src` replaces `dst`: two
/// states of one stroke do not merge, so `src` must be `dst` continued (a provisional tail
/// stamped on a copy of the live state, see `raster::draw_tail`).
pub fn merge(dst: &mut Pixmap, dst_rect: PixelRect, src: &Pixmap, src_rect: PixelRect, mode: Mode) {
    let Some(r) = dst_rect.intersect(src_rect) else {
        return;
    };
    let (dw, sw) = (dst.width() as usize, src.width() as usize);
    let s = src.data();
    let d = dst.data_mut();
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let o = ((y - dst_rect.y0) as usize * dw + (x - dst_rect.x0) as usize) * 4;
            let t = ((y - src_rect.y0) as usize * sw + (x - src_rect.x0) as usize) * 4;
            match mode {
                Mode::Solid | Mode::Shaded => {
                    if s[t + 3] > d[o + 3] {
                        d[o + 3] = s[t + 3];
                    }
                }
                Mode::Graphite => d[o..o + 4].copy_from_slice(&s[t..t + 4]),
                Mode::Deposit => {
                    let a = u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
                    let b = u32::from_le_bytes([s[t], s[t + 1], s[t + 2], s[t + 3]]);
                    d[o..o + 4].copy_from_slice(&a.saturating_add(b).to_le_bytes());
                }
            }
        }
    }
}

/// `1 - exp(-D)` at `D = i / 256`, `i` in `0..=4096`.
fn coverage_table() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=4096)
            .map(|i| (1.0 - (-f64::from(i) / 256.0).exp()) as f32)
            .collect()
    })
}

/// The coverage `1 - exp(-D)` of optical depth `D` (a table, linear between its entries).
pub(crate) fn deposit_alpha(depth: f32) -> f32 {
    let x = depth * 256.0;
    if x >= 4096.0 {
        return 1.0;
    }
    if x <= 0.0 {
        return 0.0;
    }
    let t = coverage_table();
    let i = x as usize;
    let f = x - i as f32;
    t[i] + (t[i + 1] - t[i]) * f
}

/// A rounding offset from 0 to 1 for render pixel `(x, y)` under `seed` (an integer hash: the
/// same on every machine).
pub(crate) fn dither(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h >> 8) as f32 / 16_777_216.0
}

/// Four rounding offsets in `[0, 65536)` for render pixel `(x, y)` under `seed`, one per
/// channel, from one hash (8 bits each: steps of 1/256, centred), in the 1/65536 of a level the
/// blend works in.
#[inline]
fn dither4(x: i32, y: i32, seed: u32) -> [u32; 4] {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    let b = h.to_le_bytes();
    let f = |v: u8| (u32::from(v) << 8) | 0x80;
    [f(b[0]), f(b[1]), f(b[2]), f(b[3])]
}

/// Composites a Deposit state (its pixel `(0, 0)` at render pixel `state_grid.offset`) over
/// `dst` (its pixel `(0, 0)` at render pixel `dst_grid.offset`), source-over, in `color` at
/// `opacity`, where both lie and only inside `area` (global render pixels, `None`: everywhere).
///
/// Each pixel blends in fixed point (`out = colour·a + dst·(1 − a)` per premultiplied channel,
/// `a = (1 − exp(−D))·opacity` in 1/65536) and every channel rounds down after its own offset from a hash of
/// the render pixel and of the destination pixel's four bytes. A blend rounded to the nearest
/// level gives the same error at every pixel of one alpha over one colour, so a tap's annuli
/// and a horizontal pass's rows would each carry one error, and stacked strokes would add them
/// up into contour rings and streaks; with a per-pixel, per-channel offset the error is noise
/// with no bias. The live display and the commit composite over the same destination pixels,
/// so they round alike.
pub fn composite_deposit(
    dst: &mut Pixmap,
    dst_grid: Grid,
    state: &Pixmap,
    state_grid: Grid,
    color: Rgb8,
    opacity: f32,
    area: Option<PixelRect>,
) {
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    let s_rect = PixelRect {
        x0: state_grid.offset.0,
        y0: state_grid.offset.1,
        x1: state_grid.offset.0 + state.width() as i32,
        y1: state_grid.offset.1 + state.height() as i32,
    };
    let d_rect = PixelRect {
        x0: dst_grid.offset.0,
        y0: dst_grid.offset.1,
        x1: dst_grid.offset.0 + dst.width() as i32,
        y1: dst_grid.offset.1 + dst.height() as i32,
    };
    let Some(mut r) = s_rect.intersect(d_rect) else {
        return;
    };
    if let Some(a) = area {
        let Some(c) = r.intersect(a) else {
            return;
        };
        r = c;
    }
    let (sw, dw) = (state.width() as usize, dst.width() as usize);
    let c = [
        u32::from(color.r),
        u32::from(color.g),
        u32::from(color.b),
        255,
    ];
    let op = (opacity * 65536.0 + 0.5) as u32;
    let table = coverage_table_16();
    let s = state.data();
    let d = dst.data_mut();
    let n = r.width() as usize * 4;
    for gy in r.y0..r.y1 {
        let so = ((gy - s_rect.y0) as usize * sw + (r.x0 - s_rect.x0) as usize) * 4;
        let doff = ((gy - d_rect.y0) as usize * dw + (r.x0 - d_rect.x0) as usize) * 4;
        let src = s[so..so + n].as_chunks::<4>().0;
        let out = d[doff..doff + n].as_chunks_mut::<4>().0;
        for (gx, (q, px)) in (r.x0..).zip(src.iter().zip(out)) {
            let q = u32::from_le_bytes(*q);
            if q == 0 {
                continue;
            }
            // The coverage in 1/65536 (`1 - exp(-D)`, `D = q / 65536`, the table at steps of
            // 1/256 of depth, linear between), times the opacity.
            let i = (q >> 8) as usize;
            let cov = if i >= 4096 {
                65536
            } else {
                let (t0, t1) = (table[i], table[i + 1]);
                t0 + (((t1 - t0) * (q & 255)) >> 8)
            };
            let a = (cov * op + 32768) >> 16;
            let inv = 65536 - a;
            let k = dither4(gx, gy, u32::from_le_bytes(*px));
            let blend = |ch: usize| ((c[ch] * a + u32::from(px[ch]) * inv + k[ch]) >> 16).min(255);
            let alpha = blend(3);
            *px = [
                blend(0).min(alpha) as u8,
                blend(1).min(alpha) as u8,
                blend(2).min(alpha) as u8,
                alpha as u8,
            ];
        }
    }
}

/// [`coverage_table`] in 1/65536, rounded.
fn coverage_table_16() -> &'static [u32] {
    static TABLE: OnceLock<Vec<u32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=4096)
            .map(|i| ((1.0 - (-f64::from(i) / 256.0).exp()) * 65536.0).round() as u32)
            .collect()
    })
}

/// Turns a state (its pixel `(0, 0)` at render pixel `grid.offset`) into premultiplied `color`
/// at its alpha, before the stroke opacity. Solid and Shaded: the alpha is byte 3. Graphite:
/// the current pass over the passes before it ([`over`]). Deposit:
/// `1 - exp(-D)`, rounded down after a dithered offset seeded by the destination pixel it will
/// be composited over (`dst`, its pixel `(0, 0)` at render pixel `dst_grid.offset`; 0 off
/// `dst`): identical strokes stacked on one spot land on different destination pixels, so
/// they do not round alike (no contour rings), and the live display and the commit composite
/// over the same destination pixels, so they round alike.
pub fn resolve(
    state: &mut Pixmap,
    mode: Mode,
    color: Rgb8,
    grid: Grid,
    dst: &Pixmap,
    dst_grid: Grid,
) {
    let (sr, sg, sb) = (
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
    );
    let w = state.width() as i32;
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let dd = dst.data();
    for (k, px) in state
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        let a = match mode {
            Mode::Solid | Mode::Shaded => f32::from(px[3]),
            Mode::Graphite => {
                let a = over(px[0], px[1]);
                px[3] = a;
                f32::from(a)
            }
            Mode::Deposit => {
                let q = u32::from_le_bytes(*px);
                if q == 0 {
                    px.fill(0);
                    continue;
                }
                let alpha = deposit_alpha(q as f32 / 65536.0);
                let (x, y) = (k as i32 % w, k as i32 / w);
                let (gx, gy) = (x + grid.offset.0, y + grid.offset.1);
                let (dx, dy) = (gx - dst_grid.offset.0, gy - dst_grid.offset.1);
                let seed = if dx >= 0 && dy >= 0 && dx < dw && dy < dh {
                    let i = (dy as usize * dw as usize + dx as usize) * 4;
                    u32::from_le_bytes([dd[i], dd[i + 1], dd[i + 2], dd[i + 3]])
                } else {
                    0
                };
                // Rounded down (the value is positive: a cast is the floor).
                let a8 = ((alpha * 255.0 + dither(gx, gy, seed)) as u32).min(255) as u8;
                px[3] = a8;
                let a = f32::from(a8);
                // Each colour channel rounds with its own offset, never above the alpha.
                px[0] = (sr * a + dither(gx, gy, seed ^ 0x6a09_e667)) as u8;
                px[1] = (sg * a + dither(gx, gy, seed ^ 0xbb67_ae85)) as u8;
                px[2] = (sb * a + dither(gx, gy, seed ^ 0x3c6e_f372)) as u8;
                continue;
            }
        };
        px[0] = (sr * a + 0.5) as u8;
        px[1] = (sg * a + 0.5) as u8;
        px[2] = (sb * a + 0.5) as u8;
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "exact table values")]
mod tests {
    use super::*;
    use outline::Knot;

    fn knot(x: f32, y: f32, r: f32) -> Knot {
        Knot {
            x,
            y,
            r,
            tone: 1.0,
            p: 1.0,
            soft: 0.0,
            s: 0.0,
        }
    }

    /// The round cone's distance against brute force over densely sampled discs.
    #[test]
    fn the_round_cone_distance_is_exact() {
        let cases = [
            (knot(10.0, 10.0, 4.0), knot(30.0, 17.0, 1.5)),
            (knot(10.0, 10.0, 0.0), knot(20.0, 10.0, 3.0)),
            (knot(10.0, 10.0, 6.0), knot(12.0, 11.0, 1.0)),
            (knot(10.0, 10.0, 2.0), knot(10.0, 10.0, 2.0)),
        ];
        for (a, b) in cases {
            let c = Cone::new(&Span {
                a,
                b,
                before: None,
                before_r: 0.0,
                last: true,
            });
            for j in 0..40 {
                for i in 0..50 {
                    let (px, py) = (i as f32 * 0.9 - 2.0, j as f32 * 0.8 - 3.0);
                    let mut best = f32::MAX;
                    for k in 0..=4000 {
                        let t = k as f32 / 4000.0;
                        let (cx, cy) = (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
                        let r = a.r + (b.r - a.r) * t;
                        best = best.min((px - cx).hypot(py - cy) - r);
                    }
                    let (_, sd) = c.distance(px, py);
                    assert!((sd - best).abs() < 2e-3, "{sd} vs {best} at {px},{py}");
                }
            }
        }
    }

    /// The fully covered interior filled without the distance gives the bytes the distance
    /// gives, for cones of every shape (thin, wide, tapering, one disc holding the other).
    #[test]
    fn the_interior_fill_is_exact() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        for _ in 0..300 {
            let a = knot(
                20.0 + rnd() * 90.0,
                20.0 + rnd() * 90.0,
                0.3 + rnd() * 50.0 * rnd(),
            );
            let b = knot(
                a.x + (rnd() - 0.5) * 60.0 * rnd(),
                a.y + (rnd() - 0.5) * 60.0 * rnd(),
                0.3 + rnd() * 50.0 * rnd(),
            );
            let span = Span {
                a,
                b,
                before: None,
                before_r: 0.0,
                last: true,
            };
            let mut p = Pixmap::new(130, 130).unwrap();
            let grid = Grid::canvas((3, -2));
            stamp(
                &mut p,
                &[span],
                BrushParams::new(BrushKind::Ink, 6.0),
                &StampCtx::open(0.0),
                grid,
            );
            let c = Cone::new(&span);
            for y in 0..130 {
                for x in 0..130 {
                    let (gx, gy) = ((x + 3) as f32 + 0.5, (y - 2) as f32 + 0.5);
                    let (t, sd) = c.distance(gx, gy);
                    let want = if sd >= 0.5 {
                        0
                    } else {
                        level(c.coverage(gx, gy, t, sd).0)
                    };
                    let got = p.pixel(x as u32, y as u32).unwrap().alpha();
                    assert_eq!(got, want, "{span:?} at {x},{y}");
                }
            }
        }
    }

    /// A Solid stamp skips the columns the previous span filled (`FullRows`): the spans of a
    /// slow, wide stroke, of a quick one and of one whose width changes, stamped in one call,
    /// give the bytes and the changed box that stamping them one call each (nothing skipped)
    /// gives, on an empty state and on one with a stroke in it already.
    #[test]
    fn skipping_the_previous_span_changes_no_pixel() {
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        let law = BrushParams::new(BrushKind::Eraser, 100.0);
        let grid = Grid::canvas((-7, 4));
        let mut skipped = 0usize;
        for (step, radius, swell) in [
            (0.45, 60.0, 0.0),
            (0.45, 3.0, 0.0),
            (4.0, 25.0, 0.0),
            (0.8, 40.0, 0.4),
            (12.0, 70.0, 0.2),
            (0.3, 0.6, 0.0),
        ] {
            let (mut x, mut y, mut heading) = (40.0f32, 120.0f32, 0.0f32);
            let knots: Vec<Knot> = (0..160)
                .map(|k| {
                    heading += (rnd() - 0.5) * 0.3;
                    x += step * heading.cos();
                    y += step * heading.sin() + (rnd() - 0.5) * 0.4;
                    let r = radius * (1.0 + swell * (k as f32 * 0.2).sin()) + rnd() * 0.3;
                    knot(x, y, r)
                })
                .collect();
            let spans: Vec<Span> = knots
                .windows(2)
                .enumerate()
                .map(|(k, w)| Span {
                    a: w[0],
                    b: w[1],
                    before: None,
                    before_r: 0.0,
                    last: k + 2 == knots.len(),
                })
                .collect();
            for prefilled in [false, true] {
                let mut base = Pixmap::new(260, 240).unwrap();
                if prefilled {
                    let across = Span {
                        a: knot(0.0, 60.0, 30.0),
                        b: knot(250.0, 200.0, 12.0),
                        before: None,
                        before_r: 0.0,
                        last: true,
                    };
                    stamp(&mut base, &[across], law, &StampCtx::open(0.0), grid);
                }
                let mut whole = base.clone();
                let together = stamp(&mut whole, &spans, law, &StampCtx::open(0.0), grid);
                let mut one_by_one = base.clone();
                let mut apart: Option<PixelRect> = None;
                for span in &spans {
                    let r = stamp(
                        &mut one_by_one,
                        std::slice::from_ref(span),
                        law,
                        &StampCtx::open(0.0),
                        grid,
                    );
                    apart = match (apart, r) {
                        (Some(a), Some(b)) => Some(a.union(b)),
                        (a, b) => a.or(b),
                    };
                }
                let what = format!("step {step}, radius {radius}, prefilled {prefilled}");
                assert!(
                    whole.data() == one_by_one.data(),
                    "{what}: the pixels differ"
                );
                assert_eq!(together, apart, "{what}: the changed box differs");
                // The skip had something to skip: rows where a span's previous one had full
                // columns.
                let (mut prev, mut full) = (FullRows::default(), FullRows::default());
                let mut scratch = base.clone();
                for span in &spans {
                    let cone = Cone::new(span);
                    solid(
                        &mut scratch,
                        &cone,
                        grid,
                        (&prev, &mut full),
                        &mut Changed::default(),
                    );
                    let rows = full.y0..full.y0 + full.cols.len() as i32;
                    skipped += rows.filter(|y| prev.at(*y).0 < prev.at(*y).1).count();
                    std::mem::swap(&mut prev, &mut full);
                }
                assert!(scratch.data() == whole.data(), "{what}");
            }
        }
        assert!(skipped > 10_000, "{skipped}");
    }

    #[test]
    fn a_hairline_keeps_its_width_as_ink() {
        // A horizontal line 0.4 px wide: each column holds 0.4 of ink.
        let mut p = Pixmap::new(40, 10).unwrap();
        let span = Span {
            a: knot(5.0, 5.3, 0.2),
            b: knot(35.0, 5.3, 0.2),
            before: None,
            before_r: 0.0,
            last: true,
        };
        stamp(
            &mut p,
            &[span],
            BrushParams::new(BrushKind::Ink, 0.4),
            &StampCtx::open(30.0),
            Grid::canvas((0, 0)),
        );
        for x in 10..30u32 {
            let ink: f32 = (0..10)
                .map(|y| f32::from(p.pixel(x, y).unwrap().alpha()) / 255.0)
                .sum();
            assert!((ink - 0.4).abs() < 2.0 / 255.0, "{x}: {ink}");
        }
    }

    #[test]
    fn the_deposit_resolves_through_one_minus_exp() {
        assert_eq!(deposit_alpha(0.0), 0.0);
        assert_eq!(deposit_alpha(17.0), 1.0);
        for d in [0.01f32, 0.3, 1.0, 2.5, 7.9] {
            assert!((deposit_alpha(d) - (1.0 - (-d).exp())).abs() < 2e-6, "{d}");
        }
    }
}

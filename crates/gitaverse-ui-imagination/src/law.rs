//! Brush laws: what a stroke's pressure, tilt and length make of its width and tone, and how
//! its spans reach the pixels ([`Mode`]).
//!
//! `p` is the pressure after the curve. A factor applies only when pressure drives that
//! property (otherwise it is taken at full pressure). The radius is a share of half the size,
//! at least 0.35 canvas pixels before the taper. The tone is before the stroke opacity.
//!
//! | Brush | Engine | Radius factor | Tone (opacity dynamics) |
//! |---|---|---|---|
//! | Pencil | all | see [`crate::pencil`] | see [`crate::pencil`] |
//! | Ink | all | 0.15 + 0.85p | 0.08 + 0.92p |
//! | Marker | 1 | 0.8 + 0.2p | 0.08 + 0.92p |
//! | Marker | 2, 3 | 0.4 + 0.6p | 0.25 + 0.75p |
//! | Eraser | all | 0.4 + 0.6p | 0.08 + 0.92p |
//! | Airbrush | all | see [`crate::airbrush`] | its centre depth, see [`crate::airbrush`] |
//!
//! Engine 3 changes only the pencil, the airbrush and the drawn taper ([`Dynamics::taper`]):
//! ink, marker and eraser keep engine 2's laws. Engine 4 keeps every law of engine 3 and
//! changes only how a pencil stroke's spans combine ([`Mode::Graphite`]); only pencil strokes
//! are written with it. With tilt shading a pen laid nearly flat broadens and lightens the
//! stroke a little (the pencil's side); a writing grip changes nothing.

use crate::feel::Tapers;
use crate::model::{BrushKind, Dynamics, Engine, Stroke};
use crate::pencil::PASS_NEW;
use crate::{airbrush, grain, pencil};

/// The lean (0 upright, 1 flat) from which tilt shading starts.
pub const TILT_FROM: f32 = 0.75;
/// The lean from which tilt shading also softens the edge (the pen nearly flat).
const TILT_FLAT: f32 = 0.92;

/// How a stroke's spans reach its state (see `coverage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Coverage only, the maximum per pixel (ink, marker and eraser whose pressure drives the
    /// size, without tilt shading).
    Solid,
    /// Coverage times a shade from the pixel's own cross-section of the stroke (its slab, a
    /// joint's wedge or an end cap), the maximum per pixel (the pencil before engine 4; any
    /// brush whose pressure drives the opacity or with tilt shading).
    Shaded,
    /// The pencil from engine 4: shaded as [`Mode::Shaded`], the maximum per pixel within one
    /// pass of the pen over it, and each later pass composited over the ones before as a
    /// stroke of its own would be, so a line drawn over again without lifting builds up like
    /// graphite. A pass ends where the pen travelled away from the pixel and came back (see
    /// `coverage` and [`crate::pencil::PASS_SAME`]).
    Graphite,
    /// The airbrush's optical depth, summed per pixel in fixed point.
    Deposit,
}

/// The pressure response of a brush at one size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushParams {
    /// The brush.
    pub kind: BrushKind,
    /// The diameter at full pressure.
    pub size: f32,
    /// What pressure drives, whether tilt shades, the taper and the engine.
    pub dynamics: Dynamics,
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

    const fn engine(self) -> Engine {
        self.dynamics.engine
    }

    /// How the stroke's spans reach the pixels.
    pub const fn mode(self) -> Mode {
        match self.kind {
            BrushKind::Airbrush => Mode::Deposit,
            BrushKind::Pencil => match self.engine() {
                Engine::V4 => Mode::Graphite,
                Engine::Classic | Engine::V2 | Engine::V3 => Mode::Shaded,
            },
            BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => {
                if self.dynamics.pressure.opacity() || self.dynamics.tilt {
                    Mode::Shaded
                } else {
                    Mode::Solid
                }
            }
        }
    }

    /// The radius in canvas pixels at pressure `p`, before tilt and taper.
    pub fn radius(self, p: f32) -> f32 {
        let p = if self.dynamics.pressure.size() {
            p.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let factor = match self.kind {
            BrushKind::Pencil => pencil::radius_factor(self.engine(), p),
            BrushKind::Airbrush => airbrush::radius_factor(self.engine(), p),
            BrushKind::Ink => 0.15 + 0.85 * p,
            BrushKind::Marker if self.engine() == Engine::Classic => 0.8 + 0.2 * p,
            // Engine 2's marker narrows like the eraser.
            BrushKind::Marker | BrushKind::Eraser => 0.4 + 0.6 * p,
        };
        (self.size * 0.5 * factor).max(0.35)
    }

    /// The tone at pressure `p` before the stroke opacity: for a shaded stroke its darkness
    /// (1 when pressure does not drive the opacity), for the airbrush the centre optical depth
    /// of one long pass ([`airbrush::depth`]).
    pub fn tone(self, p: f32) -> f32 {
        let p = if self.dynamics.pressure.opacity() {
            p.clamp(0.0, 1.0)
        } else {
            1.0
        };
        match self.kind {
            BrushKind::Pencil => pencil::tone(self.engine(), p),
            BrushKind::Airbrush => airbrush::depth(self.engine(), p),
            BrushKind::Marker if self.engine() != Engine::Classic => 0.25 + 0.75 * p,
            BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => 0.08 + 0.92 * p,
        }
    }

    /// Tilt shading at `tilt` (each axis -1 to 1): (radius factor, tone factor, edge
    /// softness), `(1, 1, 0)` without tilt shading. Only a pen leaning past [`TILT_FROM`]
    /// shades: eased in, the stroke broadens up to 1.3 times and lightens up to 15 %, and its
    /// edge softens only when the pen lies nearly flat.
    pub fn tilt(self, tilt: Option<(f32, f32)>) -> (f32, f32, f32) {
        if !self.dynamics.tilt {
            return (1.0, 1.0, 0.0);
        }
        let (tx, ty) = tilt.unwrap_or((0.0, 0.0));
        let lean = tx.hypot(ty);
        let k = grain::smoothstep(TILT_FROM, 1.0, lean);
        if k <= 0.0 {
            return (1.0, 1.0, 0.0);
        }
        (
            1.0 + 0.3 * k,
            1.0 - 0.15 * k,
            0.4 * grain::smoothstep(TILT_FLAT, 1.0, lean),
        )
    }

    /// The stroke's tapers: the pen taper when [`Dynamics::taper`] is on, as long as the
    /// stroke's [`Dynamics::taper_length`], with the brush's own (the pencil's lift-off,
    /// [`pencil::tapers`], whatever the length).
    pub fn tapers(self) -> Tapers {
        let own = match self.kind {
            BrushKind::Pencil => pencil::tapers(self.engine(), self.size),
            _ => Tapers::NONE,
        };
        if self.dynamics.taper {
            own.union(Tapers::pen(self.size, self.dynamics.taper_length))
        } else {
            own
        }
    }

    /// The arc lengths (canvas pixels) at the start and the end of a stroke now `total` long
    /// within which its pixels can still change as it grows: the tapers', at the start the
    /// airbrush's dwell ([`airbrush::unsettled_start`]), and at the end of an engine-4 pencil
    /// stroke at least the gap that starts a new pass at canvas resolution and finer
    /// ([`PASS_NEW`] times [`BrushParams::pass_width`]): a stroke that closes judges its
    /// passes around its loop, so its end may join its start in one pass (see `coverage`),
    /// and a segment out of that reach is judged alike whether the stroke closes or not.
    pub fn unsettled(self, total: f32) -> (f32, f32) {
        let (mut start, mut end) = self.tapers().unsettled(total);
        if self.kind == BrushKind::Airbrush {
            start = start.max(airbrush::unsettled_start(self.engine(), self.size, total));
        }
        if self.mode() == Mode::Graphite {
            end = end.max(PASS_NEW * self.pass_width(1.0));
        }
        (start, end)
    }

    /// The width a pencil's passes are measured in ([`Mode::Graphite`],
    /// [`crate::pencil::PASS_SAME`]) at render `scale`, canvas pixels: the widest the line's
    /// marks reach across at that render, so a pass is judged alike on the canvas, zoomed in
    /// and in a thumbnail. That is the size (the line's width at full pressure; 1.3 times with
    /// tilt shading, which broadens it that far), at least the thinnest line a render draws
    /// (0.35 render pixels each side, see `outline`), and the antialiased edge, which marks
    /// pixels up to half a render pixel past the line on each side.
    pub fn pass_width(self, scale: f32) -> f32 {
        let scale = scale.max(1e-6);
        let broad = if self.dynamics.tilt { 1.3 } else { 1.0 };
        (self.size * broad).max(0.7 / scale) + 1.0 / scale
    }

    /// Whether a segment spanning arc `s0..s1` of a stroke now `total` long is settled: its
    /// pixels stay as they are however the stroke goes on.
    pub fn settled(self, s0: f32, s1: f32, total: f32) -> bool {
        let (start, end) = self.unsettled(total);
        s0 >= start && total - s1 >= end
    }

    /// The flattening at render radius `r`: (position tolerance, longest span), render
    /// pixels.
    pub fn flatten(self, r: f32) -> (f32, f32) {
        match self.mode() {
            Mode::Deposit => airbrush::flatten(r),
            Mode::Solid | Mode::Shaded | Mode::Graphite => (0.05, r.clamp(1.0, 24.0)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "exact table values")]
mod tests {
    use super::*;
    use crate::model::PressureDrives;

    fn both(kind: BrushKind, engine: Engine) -> BrushParams {
        BrushParams::new(kind, 2.0).with_dynamics(Dynamics {
            pressure: PressureDrives::Both,
            tilt: false,
            engine,
            taper: false,
            taper_length: crate::model::TaperLength::DEFAULT,
        })
    }

    #[test]
    fn ink_marker_and_eraser_follow_their_tables() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        for engine in [Engine::Classic, Engine::V2, Engine::V3] {
            for p in [0.0, 0.3, 1.0] {
                let ink = both(BrushKind::Ink, engine);
                assert!(close(ink.radius(p), (0.15 + 0.85 * p).max(0.35)));
                assert!(close(ink.tone(p), 0.08 + 0.92 * p));
                let eraser = both(BrushKind::Eraser, engine);
                assert!(close(eraser.radius(p), 0.4 + 0.6 * p));
                let marker = both(BrushKind::Marker, engine);
                if engine == Engine::Classic {
                    assert!(close(marker.radius(p), 0.8 + 0.2 * p));
                    assert!(close(marker.tone(p), 0.08 + 0.92 * p));
                } else {
                    assert!(close(marker.radius(p), 0.4 + 0.6 * p));
                    assert!(close(marker.tone(p), 0.25 + 0.75 * p));
                }
            }
        }
    }

    #[test]
    fn modes_follow_the_dynamics() {
        let ink = BrushParams::new(BrushKind::Ink, 6.0);
        assert_eq!(ink.mode(), Mode::Solid);
        assert_eq!(ink.tone(0.2), 1.0, "a solid stroke's tone is full");
        assert_eq!(both(BrushKind::Ink, Engine::V3).mode(), Mode::Shaded);
        let tilted = ink.with_dynamics(Dynamics {
            tilt: true,
            ..Dynamics::classic(BrushKind::Ink)
        });
        assert_eq!(tilted.mode(), Mode::Shaded);
        assert_eq!(
            BrushParams::new(BrushKind::Pencil, 3.0).mode(),
            Mode::Shaded
        );
        assert_eq!(
            BrushParams::new(BrushKind::Airbrush, 3.0).mode(),
            Mode::Deposit
        );
    }

    #[test]
    fn tilt_shades_only_a_pen_laid_nearly_flat() {
        let p = BrushParams::new(BrushKind::Ink, 6.0).with_dynamics(Dynamics {
            tilt: true,
            ..Dynamics::classic(BrushKind::Ink)
        });
        assert_eq!(p.tilt(Some((0.5, 0.5))), (1.0, 1.0, 0.0));
        let (r, t, s) = p.tilt(Some((0.8, 0.6)));
        assert!((r - 1.3).abs() < 1e-5 && (t - 0.85).abs() < 1e-5 && (s - 0.4).abs() < 1e-5);
        assert_eq!(
            BrushParams::new(BrushKind::Ink, 6.0).tilt(Some((1.0, 0.0))),
            (1.0, 1.0, 0.0)
        );
    }

    #[test]
    fn a_settled_segment_is_out_of_reach_of_the_tapers() {
        let ink = BrushParams::new(BrushKind::Ink, 4.0).with_dynamics(Dynamics {
            taper: true,
            ..Dynamics::default_for(BrushKind::Ink)
        });
        // Tapers of 10 px: a 20 px stroke's start can still lengthen, a 40 px one's cannot.
        assert!(!ink.settled(12.0, 13.0, 20.0));
        assert!(ink.settled(12.0, 13.0, 40.0));
        assert!(!ink.settled(12.0, 13.0, 22.0), "within the end taper");
        let plain = BrushParams::new(BrushKind::Ink, 4.0);
        assert!(plain.settled(0.0, 1.0, 1.0));
    }
}

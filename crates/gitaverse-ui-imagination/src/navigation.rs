//! Canvas navigation by pen alone: the maths of the hand, zoom and rotate tools, the on-canvas
//! navigation puck and the barrel-button drags (no GPUI; the view feeds it pointer positions in
//! the canvas view's logical pixels).
//!
//! - **Scrubby zoom** ([`scrub_factor`]): dragging up or right zooms in, down or left zooms
//!   out, continuously and around the point where the drag started; the zoom tool, the right
//!   barrel button and the puck's ring use it.
//! - **Taps** ([`is_tap`]): a press that barely moves. The zoom tool zooms in (out with Alt or
//!   its toggle) by [`TAP_ZOOM`] around a tapped point; the rotate tool resets the rotation.
//! - **Rotation** ([`snap_rotation`]): 15° steps while Shift is held, and a light pull to 0°,
//!   90°, 180° and 270° otherwise; [`angle_delta`] measures a twist around a centre.
//! - **The puck** ([`Puck`]): a small round control in a corner of the canvas: its centre pans,
//!   the top and bottom of its ring zoom with a vertical drag, the left and right of its ring
//!   rotate with a twist around its centre.

#![allow(
    clippy::many_single_char_names,
    reason = "geometry uses the usual one-letter names"
)]

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// How far a press may move (view pixels) and still count as a tap. A tap is told from a drag
/// by distance alone: a pen resting still and lifting is a tap however long it rested (GPUI's
/// pointer events carry no timestamps, and a frame drawn between them must not turn a tap
/// into a drag).
pub const TAP_DISTANCE: f32 = 3.0;
/// The zoom factor of one tap of the zoom tool.
pub const TAP_ZOOM: f32 = 1.5;
/// Scrubby zoom: the zoom doubles for every this many view pixels dragged up or right.
pub const SCRUB_PIXELS_PER_DOUBLING: f32 = 120.0;
/// The rotation step while Shift is held, in degrees.
pub const ROTATION_STEP_DEGREES: f32 = 15.0;
/// How close (degrees) a rotation must come to a right angle to be pulled onto it.
pub const SOFT_SNAP_DEGREES: f32 = 4.0;
/// The puck's radius (logical pixels).
pub const PUCK_RADIUS: f32 = 46.0;
/// The share of the puck's radius its centre (the pan handle) covers.
pub const PUCK_CENTRE: f32 = 0.42;
/// The puck's distance from the canvas's bottom-right corner (logical pixels).
pub const PUCK_MARGIN: f32 = 16.0;
/// The height of the row of Fit and 100% buttons under the puck.
pub const PUCK_BUTTONS: f32 = 30.0;
/// The zoom presets of the zoom menu (Fit is the first entry, outside this list).
pub const ZOOM_PRESETS: [f32; 3] = [0.5, 1.0, 2.0];

/// Whether a press that moved at most `distance` view pixels from where it touched down is a
/// tap.
pub fn is_tap(distance: f32) -> bool {
    distance < TAP_DISTANCE
}

/// The zoom factor of a scrubby-zoom drag of `(dx, dy)` view pixels from where it started (up
/// and right zoom in). Factors compose: the factor of a whole drag is the product of its steps.
pub fn scrub_factor(dx: f32, dy: f32) -> f32 {
    ((dx - dy) / SCRUB_PIXELS_PER_DOUBLING).exp2()
}

/// The zoom factor of a vertical drag of `dy` view pixels (up zooms in): the puck's ring.
pub fn vertical_zoom_factor(dy: f32) -> f32 {
    (-dy / SCRUB_PIXELS_PER_DOUBLING).exp2()
}

/// The angle of `p` around `centre`, in radians, clockwise on screen from the positive x axis.
pub fn angle_around(centre: (f32, f32), p: (f32, f32)) -> f32 {
    (p.1 - centre.1).atan2(p.0 - centre.0)
}

/// The signed change from angle `from` to angle `to`, wrapped to `-π..=π` (a twist across
/// the ±180° seam is a small step, not almost a full turn).
pub fn angle_delta(from: f32, to: f32) -> f32 {
    let d = (to - from).rem_euclid(TAU);
    if d > PI { d - TAU } else { d }
}

/// The rotation to show for an unsnapped rotation `radians`: the nearest 15° step when `steps`
/// (Shift), otherwise `radians` itself unless it is within [`SOFT_SNAP_DEGREES`] of a right
/// angle, which it then sits on. The result is in `0..2π`.
pub fn snap_rotation(radians: f32, steps: bool) -> f32 {
    let r = radians.rem_euclid(TAU);
    let snapped = if steps {
        let step = ROTATION_STEP_DEGREES.to_radians();
        (r / step).round() * step
    } else {
        let right = (r / FRAC_PI_2).round() * FRAC_PI_2;
        if (r - right).abs() <= SOFT_SNAP_DEGREES.to_radians() {
            right
        } else {
            r
        }
    };
    let s = snapped.rem_euclid(TAU);
    // `rem_euclid` can return TAU itself for values a hair below it.
    if (TAU - s).abs() < 1e-5 { 0.0 } else { s }
}

/// A part of the navigation puck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PuckPart {
    /// The centre: drag to pan.
    Centre,
    /// The top or bottom of the ring: drag up or down to zoom.
    ZoomRing,
    /// The left or right of the ring: twist around the centre to rotate.
    TwistRing,
}

/// The navigation puck's geometry: a disc of [`PUCK_RADIUS`] at `centre` (view pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Puck {
    /// The puck's centre.
    pub centre: (f32, f32),
    /// The puck's radius.
    pub radius: f32,
}

impl Puck {
    /// The puck of a canvas view of `view` logical pixels: in its bottom-right corner, above
    /// the row of Fit and 100% buttons.
    pub fn in_view(view: (f32, f32)) -> Self {
        let r = PUCK_RADIUS;
        Self {
            centre: (
                view.0 - PUCK_MARGIN - r,
                view.1 - PUCK_MARGIN - PUCK_BUTTONS - r,
            ),
            radius: r,
        }
    }

    /// The part of the puck at `p`, `None` outside it.
    pub fn hit(&self, p: (f32, f32)) -> Option<PuckPart> {
        let (dx, dy) = (p.0 - self.centre.0, p.1 - self.centre.1);
        let d = dx.hypot(dy);
        if d > self.radius {
            None
        } else if d <= self.radius * PUCK_CENTRE {
            Some(PuckPart::Centre)
        } else if dy.abs() >= dx.abs() {
            Some(PuckPart::ZoomRing)
        } else {
            Some(PuckPart::TwistRing)
        }
    }
}

/// The zoom of `ZOOM_PRESETS` (or fit) shown as a percentage label.
pub fn zoom_label(zoom: f32) -> String {
    format!("{:.0}%", zoom * 100.0)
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
    use crate::transform::ViewTransform;

    #[test]
    fn taps_barely_move() {
        assert!(is_tap(0.0));
        assert!(is_tap(2.9));
        assert!(!is_tap(3.0));
    }

    #[test]
    fn scrubby_zoom_goes_in_up_and_right_and_composes() {
        assert_eq!(scrub_factor(0.0, 0.0), 1.0);
        assert!((scrub_factor(SCRUB_PIXELS_PER_DOUBLING, 0.0) - 2.0).abs() < 1e-5);
        assert!((scrub_factor(0.0, -SCRUB_PIXELS_PER_DOUBLING) - 2.0).abs() < 1e-5);
        assert!((scrub_factor(0.0, SCRUB_PIXELS_PER_DOUBLING) - 0.5).abs() < 1e-5);
        assert!((scrub_factor(-SCRUB_PIXELS_PER_DOUBLING, 0.0) - 0.5).abs() < 1e-5);
        // Two steps make the factor of the whole drag.
        let whole = scrub_factor(30.0, -50.0);
        let steps = scrub_factor(10.0, -20.0) * scrub_factor(20.0, -30.0);
        assert!((whole - steps).abs() < 1e-5);
        assert!((vertical_zoom_factor(-SCRUB_PIXELS_PER_DOUBLING) - 2.0).abs() < 1e-5);
    }

    #[test]
    fn zooming_about_a_point_keeps_that_point_under_the_pen() {
        let mut t = ViewTransform::fitted((2560.0, 1600.0), (1200.0, 800.0));
        let anchor = (300.0, 200.0);
        let q = t.to_canvas(anchor);
        t.zoom_about(anchor, scrub_factor(60.0, -60.0));
        let s = t.to_screen(q);
        assert!((s.0 - anchor.0).abs() < 1e-2 && (s.1 - anchor.1).abs() < 1e-2);
        assert!(
            (t.zoom - ViewTransform::fitted((2560.0, 1600.0), (1200.0, 800.0)).zoom * 2.0).abs()
                < 1e-4
        );
    }

    #[test]
    fn twists_wrap_across_the_seam() {
        let a = 179f32.to_radians();
        let b = (-179f32).to_radians();
        assert!((angle_delta(a, b) - 2f32.to_radians()).abs() < 1e-5);
        assert!((angle_delta(b, a) + 2f32.to_radians()).abs() < 1e-5);
        assert!((angle_around((0.0, 0.0), (0.0, 10.0)) - FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn rotation_snaps_to_steps_with_shift_and_lightly_to_right_angles() {
        let deg = |d: f32| d.to_radians();
        let back = |r: f32| r.to_degrees();
        assert!((back(snap_rotation(deg(37.0), true)) - 30.0).abs() < 1e-3);
        assert!((back(snap_rotation(deg(38.0), true)) - 45.0).abs() < 1e-3);
        assert!((back(snap_rotation(deg(-8.0), true)) - 345.0).abs() < 1e-3);
        // Light snapping without Shift: near a right angle it sits on it, elsewhere it is free.
        assert_eq!(snap_rotation(deg(3.0), false), 0.0);
        assert_eq!(snap_rotation(deg(358.0), false), 0.0);
        assert!((back(snap_rotation(deg(92.5), false)) - 90.0).abs() < 1e-3);
        assert!((back(snap_rotation(deg(181.0), false)) - 180.0).abs() < 1e-3);
        assert!((back(snap_rotation(deg(10.0), false)) - 10.0).abs() < 1e-3);
        assert!((back(snap_rotation(deg(275.0), false)) - 275.0).abs() < 1e-3);
    }

    #[test]
    fn the_puck_sits_in_the_corner_and_tells_its_parts_apart() {
        let p = Puck::in_view((1000.0, 700.0));
        assert_eq!(p.centre, (1000.0 - 16.0 - 46.0, 700.0 - 16.0 - 30.0 - 46.0));
        let (cx, cy) = p.centre;
        assert_eq!(p.hit((cx, cy)), Some(PuckPart::Centre));
        assert_eq!(p.hit((cx, cy - 40.0)), Some(PuckPart::ZoomRing));
        assert_eq!(p.hit((cx, cy + 40.0)), Some(PuckPart::ZoomRing));
        assert_eq!(p.hit((cx + 40.0, cy)), Some(PuckPart::TwistRing));
        assert_eq!(p.hit((cx - 40.0, cy + 5.0)), Some(PuckPart::TwistRing));
        assert_eq!(p.hit((cx + 50.0, cy)), None);
        assert_eq!(zoom_label(1.0), "100%");
    }
}

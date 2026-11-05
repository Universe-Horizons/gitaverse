//! `AppKit` tablet data as pen samples: the platform-independent half of the macOS source.
//!
//! `gitaverse-ui-macos-pen` copies each tablet `NSEvent` into a [`TabletEvent`] with `AppKit`'s own
//! values; [`TabletState`] turns them into [`TabletSample`]s that [`match_sample`] pairs with
//! GPUI's pointer events, as on X11. Nothing here calls `AppKit`, so it is unit-tested on every
//! platform:
//!
//! - **Position:** `AppKit`'s `locationInWindow` is in points from the bottom-left corner. GPUI
//!   flips it with the content view's height into points from the top-left; the samples are
//!   kept in physical pixels like X11's, so the flipped point is multiplied by the window's
//!   backing scale ([`window_position`]).
//! - **Pressure** is clamped to 0..=1. **Tilt** is clamped to -1..=1 with y negated, so that
//!   positive y leans towards the user as on X11 ([`normalize_tilt`]). Tilt is stored only once
//!   the device has reported a non-zero tilt since it came near, so a pen without tilt sensors
//!   does not write `0, 0` into every point.
//! - **Proximity:** a pen is near between its entering and leaving proximity events. A tablet
//!   sample while nothing is near (the pen was already near when the editor opened) counts as
//!   the pen coming near; a plain mouse event means no pen drives the pointer (its leaving
//!   event can go to another application). Which end is near comes from the proximity event's
//!   device type ([`pen_end`]).

use std::collections::VecDeque;
use std::time::Instant;

pub use gitaverse_ui_macos_pen::{PointEvent, ProximityEvent, TabletEvent, device_type};

use super::{PenSample, TabletSample, match_sample, push_sample};

/// Which device is near the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenEnd {
    /// The pen's tip.
    Tip,
    /// The pen's eraser end.
    Eraser,
    /// A puck (tablet mouse).
    Puck,
    /// A device `AppKit` did not name (or a pen first seen through a sample).
    Unknown,
}

impl PenEnd {
    /// The status line's name for it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Tip => "pen tip",
            Self::Eraser => "eraser end (eraser tool)",
            Self::Puck => "puck",
            Self::Unknown => "pen",
        }
    }
}

/// The end for an `NSPointingDeviceType` value.
pub fn pen_end(device: usize) -> PenEnd {
    match device {
        device_type::PEN => PenEnd::Tip,
        device_type::ERASER => PenEnd::Eraser,
        device_type::CURSOR => PenEnd::Puck,
        _ => PenEnd::Unknown,
    }
}

/// The window position in physical pixels from the top-left corner, as X11 samples are, of
/// `AppKit`'s `location` (points from the bottom-left), for a content view `content_height`
/// points high and a backing scale of `backing_scale` pixels per point.
#[expect(
    clippy::cast_possible_truncation,
    reason = "window coordinates fit in f32"
)]
pub fn window_position(
    location: (f64, f64),
    content_height: f64,
    backing_scale: f64,
) -> (f32, f32) {
    let scale = if backing_scale.is_finite() && backing_scale > 0.0 {
        backing_scale
    } else {
        1.0
    };
    (
        (location.0 * scale) as f32,
        ((content_height - location.1) * scale) as f32,
    )
}

/// `AppKit`'s pressure, clamped to 0..=1 (0 when not a number).
pub fn normalize_pressure(pressure: f32) -> f32 {
    if pressure.is_nan() {
        0.0
    } else {
        pressure.clamp(0.0, 1.0)
    }
}

/// `AppKit`'s tilt in the drawing's convention: each axis -1..=1, x positive to the right and y
/// positive towards the user (`AppKit`'s y is positive away from the user, so it is negated).
#[expect(clippy::cast_possible_truncation, reason = "tilt is -1..=1")]
pub fn normalize_tilt(tilt: (f64, f64)) -> (f32, f32) {
    let axis = |v: f64| {
        if v.is_nan() {
            0.0
        } else {
            v.clamp(-1.0, 1.0) as f32
        }
    };
    // `0.0 - y` rather than `-y`, so a zero tilt stays +0.
    (axis(tilt.0), axis(0.0 - tilt.1))
}

/// The device near the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Near {
    device_id: usize,
    end: PenEnd,
}

/// What the macOS source knows: proximity, the recent samples and the last pen state.
#[derive(Debug, Clone, Default)]
pub struct TabletState {
    near: Option<Near>,
    /// The last device a proximity event named, kept when a mouse event clears `near`, so the
    /// end is known again when its samples resume.
    known: Option<Near>,
    tilt_seen: bool,
    samples: VecDeque<TabletSample>,
    last: Option<PenSample>,
}

impl TabletState {
    /// Records one event.
    pub fn apply(&mut self, event: TabletEvent, now: Instant) {
        match event {
            TabletEvent::Proximity(p) if p.entering => {
                let near = Near {
                    device_id: p.device_id,
                    end: pen_end(p.device_type),
                };
                self.near = Some(near);
                self.known = Some(near);
                self.tilt_seen = false;
                self.samples.clear();
                self.last = None;
            }
            TabletEvent::Proximity(p) => {
                if self.near.is_none_or(|n| n.device_id == p.device_id) {
                    self.leave();
                }
            }
            TabletEvent::Mouse => self.leave(),
            TabletEvent::Point(p) => self.point(&p, now),
        }
    }

    fn leave(&mut self) {
        self.near = None;
        self.tilt_seen = false;
        self.samples.clear();
        self.last = None;
    }

    fn point(&mut self, p: &PointEvent, now: Instant) {
        if self.near.is_none() {
            let end = self
                .known
                .filter(|k| k.device_id == p.device_id)
                .map_or(PenEnd::Unknown, |k| k.end);
            self.near = Some(Near {
                device_id: p.device_id,
                end,
            });
        }
        let (x, y) = window_position(p.location, p.content_height, p.backing_scale);
        let tilt = normalize_tilt(p.tilt);
        if tilt != (0.0, 0.0) {
            self.tilt_seen = true;
        }
        let pen = PenSample {
            pressure: normalize_pressure(p.pressure),
            tilt: self.tilt_seen.then_some(tilt),
        };
        self.last = Some(pen);
        push_sample(&mut self.samples, TabletSample { x, y, pen, at: now });
    }

    /// Whether a pen (or puck) is near the tablet.
    pub fn has_tablet(&self) -> bool {
        self.near.is_some()
    }

    /// The end near the tablet.
    pub fn end(&self) -> Option<PenEnd> {
        self.near.map(|n| n.end)
    }

    /// Whether the eraser end is near.
    pub fn eraser_end(&self) -> bool {
        self.end() == Some(PenEnd::Eraser)
    }

    /// The pen state for a GPUI pointer event at `pos` (logical pixels, `scale` GPUI's scale
    /// factor), when a pen is near and a sample matches.
    pub fn sample(&self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
        self.near?;
        match_sample(&self.samples, pos, scale, now)
    }

    /// The status line's description: which end is near, and the last pressure and tilt read.
    pub fn label(&self) -> String {
        let Some(near) = self.near else {
            return "macOS tablet events, no pen near the tablet".to_owned();
        };
        let end = near.end.label();
        match self.last {
            None => format!("macOS tablet, {end}"),
            Some(PenSample {
                pressure,
                tilt: Some((tx, ty)),
            }) => format!("macOS tablet, {end}, pressure {pressure:.2}, tilt {tx:.2} {ty:.2}"),
            Some(PenSample {
                pressure,
                tilt: None,
            }) => format!("macOS tablet, {end}, pressure {pressure:.2}, no tilt"),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    clippy::unchecked_time_subtraction,
    reason = "test data"
)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn point(location: (f64, f64), pressure: f32, tilt: (f64, f64)) -> TabletEvent {
        TabletEvent::Point(PointEvent {
            location,
            content_height: 600.0,
            backing_scale: 2.0,
            pressure,
            tilt,
            device_id: 7,
        })
    }

    fn proximity(entering: bool, device_type: usize) -> TabletEvent {
        TabletEvent::Proximity(ProximityEvent {
            entering,
            device_type,
            device_id: 7,
        })
    }

    #[test]
    fn positions_are_flipped_and_scaled_to_physical_pixels() {
        // 10 points from the left and 20 from the bottom of a 600-point view at 2x.
        assert_eq!(window_position((10.0, 20.0), 600.0, 2.0), (20.0, 1160.0));
        // At 1x the flip alone.
        assert_eq!(window_position((10.0, 600.0), 600.0, 1.0), (10.0, 0.0));
        // A broken scale counts as 1.
        assert_eq!(window_position((10.0, 20.0), 600.0, 0.0), (10.0, 580.0));
        assert_eq!(
            window_position((10.0, 20.0), 600.0, f64::NAN),
            (10.0, 580.0)
        );
    }

    #[test]
    fn pressure_and_tilt_are_normalized() {
        assert_eq!(normalize_pressure(0.42), 0.42);
        assert_eq!(normalize_pressure(1.5), 1.0);
        assert_eq!(normalize_pressure(-0.1), 0.0);
        assert_eq!(normalize_pressure(f32::NAN), 0.0);
        // y is negated: AppKit's "away from the user" becomes negative.
        assert_eq!(normalize_tilt((0.25, 0.5)), (0.25, -0.5));
        assert_eq!(normalize_tilt((-2.0, -3.0)), (-1.0, 1.0));
        assert_eq!(normalize_tilt((f64::NAN, 0.0)), (0.0, 0.0));
        assert!(normalize_tilt((0.0, 0.0)).1.is_sign_positive());
    }

    #[test]
    fn device_types_map_to_pen_ends() {
        assert_eq!(pen_end(device_type::PEN), PenEnd::Tip);
        assert_eq!(pen_end(device_type::ERASER), PenEnd::Eraser);
        assert_eq!(pen_end(device_type::CURSOR), PenEnd::Puck);
        assert_eq!(pen_end(device_type::UNKNOWN), PenEnd::Unknown);
        assert_eq!(pen_end(42), PenEnd::Unknown);
    }

    #[test]
    fn samples_match_gpui_positions_while_the_pen_is_near() {
        let now = Instant::now();
        let mut s = TabletState::default();
        assert!(!s.has_tablet());
        assert!(s.label().contains("no pen near"));
        s.apply(proximity(true, device_type::PEN), now);
        assert!(s.has_tablet());
        assert_eq!(s.end(), Some(PenEnd::Tip));
        assert!(!s.eraser_end());
        s.apply(point((100.0, 550.0), 0.6, (0.2, 0.4)), now);
        // GPUI reports (100, 600 - 550) logical pixels at a scale of 2.
        let pen = s.sample((100.0, 50.0), 2.0, now).unwrap();
        assert_eq!(pen.pressure, 0.6);
        assert_eq!(pen.tilt, Some((0.2, -0.4)));
        assert_eq!(s.sample((300.0, 50.0), 2.0, now), None);
        assert_eq!(
            s.sample((100.0, 50.0), 2.0, now + Duration::from_secs(1)),
            None
        );
        assert!(
            s.label()
                .contains("pen tip, pressure 0.60, tilt 0.20 -0.40")
        );
        // The pen leaves: nothing matches any more.
        s.apply(proximity(false, device_type::PEN), now);
        assert!(!s.has_tablet());
        assert_eq!(s.sample((100.0, 50.0), 2.0, now), None);
    }

    #[test]
    fn tilt_is_kept_only_once_the_device_reported_some() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(point((10.0, 590.0), 0.5, (0.0, 0.0)), now);
        assert_eq!(s.sample((10.0, 10.0), 2.0, now).unwrap().tilt, None);
        assert!(s.label().ends_with("no tilt"));
        s.apply(point((10.0, 590.0), 0.5, (0.1, 0.0)), now);
        s.apply(point((10.0, 590.0), 0.5, (0.0, 0.0)), now);
        assert_eq!(
            s.sample((10.0, 10.0), 2.0, now).unwrap().tilt,
            Some((0.0, 0.0))
        );
        // A new proximity starts over.
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(point((10.0, 590.0), 0.5, (0.0, 0.0)), now);
        assert_eq!(s.sample((10.0, 10.0), 2.0, now).unwrap().tilt, None);
    }

    #[test]
    fn the_eraser_end_is_reported_while_near() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::ERASER), now);
        assert!(s.eraser_end());
        assert!(s.label().contains("eraser end"));
        // Another device leaving does not end this one's proximity.
        s.apply(
            TabletEvent::Proximity(ProximityEvent {
                entering: false,
                device_type: device_type::PEN,
                device_id: 8,
            }),
            now,
        );
        assert!(s.eraser_end());
        s.apply(proximity(false, device_type::ERASER), now);
        assert!(!s.eraser_end());
        assert!(!s.has_tablet());
    }

    #[test]
    fn a_sample_without_proximity_means_a_pen_and_a_mouse_means_none() {
        let now = Instant::now();
        let mut s = TabletState::default();
        // The pen was near before the editor opened: its first sample counts.
        s.apply(point((10.0, 590.0), 0.3, (0.0, 0.0)), now);
        assert!(s.has_tablet());
        assert_eq!(s.end(), Some(PenEnd::Unknown));
        assert_eq!(s.sample((10.0, 10.0), 2.0, now).unwrap().pressure, 0.3);
        // A mouse moves the pointer: no pen.
        s.apply(TabletEvent::Mouse, now);
        assert!(!s.has_tablet());
        assert_eq!(s.sample((10.0, 10.0), 2.0, now), None);
        // The eraser was named by a proximity event, then a mouse event cleared it; the
        // eraser's next sample brings it back as the eraser.
        s.apply(proximity(true, device_type::ERASER), now);
        s.apply(TabletEvent::Mouse, now);
        assert!(!s.eraser_end());
        s.apply(point((10.0, 590.0), 0.3, (0.0, 0.0)), now);
        assert!(s.eraser_end());
    }
}

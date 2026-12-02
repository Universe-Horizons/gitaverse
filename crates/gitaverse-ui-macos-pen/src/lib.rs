//! Gitaverse macOS pen: tablet pressure, tilt and proximity from `AppKit`.
//!
//! GPUI's macOS backend (gpui-pre 0.3.9) turns a Wacom pen's `NSEvent`s into plain mouse
//! events and drops their tablet data. [`LocalMonitor`] installs an `NSEvent` local monitor
//! (`+[NSEvent addLocalMonitorForEventsMatchingMask:handler:]`) that sees the same events
//! first, copies their tablet data into a [`TabletEvent`] and returns each event unchanged, so
//! GPUI still receives it. While a monitor is installed, `AppKit`'s mouse coalescing is turned
//! off (a pen's drags would otherwise reach GPUI once per display frame, not at the tablet's
//! rate). Dropping the monitor removes it and restores coalescing.
//!
//! A pen's event carries two pressures. `NSEvent`'s `pressure` answers, for a mouse event with
//! the tablet-point subtype, with the mouse event's own pressure whenever that is not 0, and
//! macOS keeps that one in 8 bits (256 steps). The tablet point's own pressure has 16 bits and
//! is a field of the event's `CGEvent` (`kCGTabletEventPointPressure`). The monitor copies both
//! ([`PointEvent::pressure`], [`PointEvent::tablet_pressure`]) and [`pen_pressure`] says which
//! one is the pen's.
//!
//! This is the one crate of the workspace allowed unsafe code (ADR-0008): three calls into
//! `AppKit` that objc2 marks unsafe. Everything that can be written without `AppKit`, and so tested
//! on any platform (coordinate flipping, the backing scale, tilt, proximity, the eraser end), is
//! in `gitaverse-ui-imagination`'s `pressure::appkit`. On other platforms this crate holds only
//! the event types and [`pen_pressure`].

#[cfg(target_os = "macos")]
mod monitor;

#[cfg(target_os = "macos")]
pub use monitor::LocalMonitor;

/// `NSPointingDeviceType` values (`pointingDeviceType` of a proximity event).
pub mod device_type {
    /// `NSPointingDeviceTypeUnknown`.
    pub const UNKNOWN: usize = 0;
    /// `NSPointingDeviceTypePen`: the pen's tip.
    pub const PEN: usize = 1;
    /// `NSPointingDeviceTypeCursor`: a puck (tablet mouse).
    pub const CURSOR: usize = 2;
    /// `NSPointingDeviceTypeEraser`: the pen's eraser end.
    pub const ERASER: usize = 3;
}

/// What a tablet event says, copied out of the `NSEvent` as `AppKit` reports it (no conversion).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TabletEvent {
    /// A pen sample in the monitored window: a mouse event with the tablet-point subtype, or a
    /// tablet-point event.
    Point(PointEvent),
    /// The pen (or its eraser end) came near the tablet or left it.
    Proximity(ProximityEvent),
    /// A mouse event that did not come from a tablet (a mouse or a trackpad moves the pointer,
    /// so no pen is driving it).
    Mouse,
    /// A tablet sample addressed to another window, or to none: counted, not used.
    OtherWindow,
}

/// A tablet sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointEvent {
    /// `locationInWindow`: points from the window's bottom-left corner (y grows upwards).
    pub location: (f64, f64),
    /// The height of the window's content view in points (GPUI flips y with it).
    pub content_height: f64,
    /// `backingScaleFactor` of the window (pixels per point).
    pub backing_scale: f64,
    /// `NSEvent`'s `pressure`, 0 to 1. For a mouse event with the tablet-point subtype it is
    /// the mouse event's pressure whenever that is not 0, which macOS keeps in 8 bits (256
    /// steps); only otherwise, and for a tablet-point event, is it the tablet point's own.
    pub pressure: f32,
    /// The tablet point's own pressure, 0 to 1, which macOS keeps in 16 bits
    /// (`kCGTabletEventPointPressure` of the event's `CGEvent`). `None` when `AppKit` has no
    /// `CGEvent` for the event. [`Self::pen_pressure`] chooses between the two.
    pub tablet_pressure: Option<f64>,
    /// `tilt`, each axis -1 to 1 (`AppKit`'s y is positive away from the user).
    pub tilt: (f64, f64),
    /// `deviceID`, which matches the device's proximity events.
    pub device_id: usize,
    /// `timestamp`: when the event happened, seconds since the machine started.
    pub timestamp: f64,
}

impl PointEvent {
    /// The pen's pressure of this sample ([`pen_pressure`] of its two pressures).
    pub fn pen_pressure(&self) -> f32 {
        pen_pressure(self.tablet_pressure, self.pressure)
    }
}

/// The pen's pressure of a tablet sample: the tablet point's own (`tablet`, 16 bits) when the
/// event carries one above 0, otherwise `NSEvent`'s (`event`).
///
/// A tablet point's pressure of 0 says nothing by itself: a hovering pen has none, and a
/// driver that fills only the mouse event's pressure leaves the field at 0. `NSEvent`'s
/// `pressure` is right in both cases, so it is the fallback (as it is when the event has no
/// `CGEvent`, or the field is not a number). The value is not clamped here:
/// `gitaverse-ui-imagination`'s `pressure::appkit` normalizes it like every other reading.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a pressure of 0 to 1 in 16 bits is exact enough in an f32 (24 bits)"
)]
pub fn pen_pressure(tablet: Option<f64>, event: f32) -> f32 {
    match tablet {
        // A NaN fails the comparison and so falls back as well.
        Some(own) if own > 0.0 => own as f32,
        _ => event,
    }
}

/// A proximity change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProximityEvent {
    /// `isEnteringProximity`.
    pub entering: bool,
    /// `pointingDeviceType` (see [`device_type`]).
    pub device_type: usize,
    /// `deviceID`.
    pub device_id: usize,
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    reason = "test data"
)]
mod tests {
    use super::*;

    /// One 256-step level and one 65,536-step level of the same press.
    const COARSE: f32 = 166.0 / 255.0;
    const FINE: f64 = 42_880.0 / 65_535.0;

    #[test]
    fn the_tablet_points_own_pressure_is_the_pens_when_it_has_one() {
        assert_eq!(pen_pressure(Some(FINE), COARSE), FINE as f32);
        // The lightest touch: the mouse event's 8 bits still say 0.
        assert_eq!(
            pen_pressure(Some(131.0 / 65_535.0), 0.0),
            (131.0 / 65_535.0_f64) as f32
        );
        // Full pressure, and the first step above nothing.
        assert_eq!(pen_pressure(Some(1.0), 1.0), 1.0);
        assert_eq!(
            pen_pressure(Some(1.0 / 65_535.0), 0.0),
            (1.0 / 65_535.0_f64) as f32
        );
    }

    #[test]
    fn without_a_tablet_pressure_the_events_own_is_kept() {
        // The tablet point says 0: a driver that fills only the mouse pressure, or a pen
        // that hovers.
        assert_eq!(pen_pressure(Some(0.0), COARSE), COARSE);
        assert_eq!(pen_pressure(Some(0.0), 0.0), 0.0);
        // No `CGEvent`, or a field that is not a pressure.
        assert_eq!(pen_pressure(None, COARSE), COARSE);
        assert_eq!(pen_pressure(Some(f64::NAN), COARSE), COARSE);
        assert_eq!(pen_pressure(Some(-0.25), COARSE), COARSE);
        assert_eq!(pen_pressure(Some(-0.0), COARSE), COARSE);
    }

    #[test]
    fn the_choice_does_not_clamp() {
        // Normalizing is `pressure::appkit`'s, for either reading.
        assert_eq!(pen_pressure(Some(1.5), 0.5), 1.5);
        assert_eq!(pen_pressure(None, 1.5), 1.5);
        assert!(pen_pressure(None, f32::NAN).is_nan());
    }

    #[test]
    fn sixteen_bits_survive_the_f32() {
        // Every one of the 65,536 levels stays a level of its own, in order.
        let mut last = -1.0_f32;
        for level in 0..=u16::MAX {
            let own = f64::from(level) / 65_535.0;
            let pen = pen_pressure(Some(own), 0.5);
            if level == 0 {
                // No pressure in the tablet point: the event's own.
                assert_eq!(pen, 0.5);
                continue;
            }
            assert!(pen > last, "level {level}");
            assert!((f64::from(pen) - own).abs() < 1e-7, "level {level}");
            last = pen;
        }
        assert_eq!(last, 1.0);
    }

    #[test]
    fn a_point_event_chooses_between_its_own_two_pressures() {
        let mut point = PointEvent {
            location: (10.0, 20.0),
            content_height: 600.0,
            backing_scale: 2.0,
            pressure: COARSE,
            tablet_pressure: Some(FINE),
            tilt: (0.0, 0.0),
            device_id: 7,
            timestamp: 100.0,
        };
        assert_eq!(point.pen_pressure(), FINE as f32);
        point.tablet_pressure = None;
        assert_eq!(point.pen_pressure(), COARSE);
    }
}

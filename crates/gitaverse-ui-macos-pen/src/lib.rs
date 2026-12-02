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
//! one is the pen's: the tablet point's own while it is the same press as `NSEvent`'s, read
//! finer (the two at most one 8-bit step apart, [`MOUSE_PRESSURE_STEP`]), and `NSEvent`'s
//! otherwise ([`pressure_choice`], [`PressureChoice`]). So the pen's pressure is never more
//! than one 8-bit step from the one `NSEvent` gives, whatever a tablet's driver puts into the
//! tablet point.
//!
//! This is the one crate of the workspace allowed unsafe code (ADR-0008): three calls into
//! `AppKit` that objc2 marks unsafe. Everything that can be written without `AppKit`, and so tested
//! on any platform (coordinate flipping, the backing scale, tilt, proximity, the eraser end), is
//! in `gitaverse-ui-imagination`'s `pressure::appkit`. On other platforms this crate holds only
//! the event types and the choice between the two pressures.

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
    /// `CGEvent` for the event. [`Self::pen_pressure`] chooses between the two, and
    /// [`Self::pressure_choice`] says which it took.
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

    /// Which of this sample's two pressures is the pen's ([`pressure_choice`]).
    pub fn pressure_choice(&self) -> PressureChoice {
        pressure_choice(self.tablet_pressure, self.pressure)
    }
}

/// One step of the mouse event's pressure, which macOS keeps in 8 bits: 1/255 of the range
/// (0.0039). `NSEvent` gives a pen's pressure in these steps.
pub const MOUSE_PRESSURE_STEP: f64 = 1.0 / 255.0;

/// How far apart a tablet point's two pressures may be and still be two readings of one
/// press: one step of the 8-bit one, whichever way the press was cut down to 8 bits
/// (truncating, as macOS does with the mouse pressure, leaves the finer reading up to a step
/// above; rounding, half a step either side), and a millionth more for the rounding of
/// `NSEvent`'s `f32`. That is far less than a 16-bit level (0.000015), so no level is judged
/// differently for it.
const SAME_PRESS: f64 = MOUSE_PRESSURE_STEP + 1e-6;

/// Which of a tablet sample's two pressures is the pen's ([`pressure_choice`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PressureChoice {
    /// The tablet point's own (16 bits): it is the same press as `NSEvent`'s, read finer, or
    /// `NSEvent` has none to hold against it.
    Tablet,
    /// `NSEvent`'s: the tablet point carries none (a hovering pen, a driver that fills only
    /// the mouse event's pressure, an event without a `CGEvent`).
    Event,
    /// `NSEvent`'s, although the tablet point carries one: the two are more than
    /// [`MOUSE_PRESSURE_STEP`] apart, so the tablet point's is not a finer reading of the
    /// same press (a driver that shapes the two differently).
    Apart,
}

/// Which of a tablet sample's two pressures is the pen's: the tablet point's own (`tablet`,
/// 16 bits) or `NSEvent`'s (`event`, 8 bits on a pen's mouse events).
///
/// - A tablet point's pressure of 0 says nothing by itself: a hovering pen has none, and a
///   driver that fills only the mouse event's pressure leaves the field at 0. `NSEvent`'s
///   `pressure` is right in both cases ([`PressureChoice::Event`]), as it is when the event
///   has no `CGEvent` or the field is not a number.
/// - The tablet point's own is taken while it refines `NSEvent`'s: the two are at most one
///   8-bit step apart ([`MOUSE_PRESSURE_STEP`]), or `NSEvent` has none (0, as for a touch
///   lighter than one step on a system that does not answer with the tablet point's then)
///   ([`PressureChoice::Tablet`]).
/// - Farther apart, they are not two readings of one press: a driver shapes the tablet
///   point's pressure differently from the mouse event's. `NSEvent`'s is the one the app
///   drew with before it read the tablet point, so it is kept ([`PressureChoice::Apart`]),
///   and the caller counts the sample.
///
/// So wherever `NSEvent` has a pressure, the pen's is within one 8-bit step of it: reading
/// the tablet point can make a pen's pressure finer, never different.
pub fn pressure_choice(tablet: Option<f64>, event: f32) -> PressureChoice {
    // A NaN fails the comparison and so counts as none.
    let Some(own) = tablet.filter(|own| *own > 0.0) else {
        return PressureChoice::Event;
    };
    if event.is_nan() || event <= 0.0 {
        return PressureChoice::Tablet;
    }
    if (own - f64::from(event)).abs() <= SAME_PRESS {
        PressureChoice::Tablet
    } else {
        PressureChoice::Apart
    }
}

/// The pen's pressure of a tablet sample: the tablet point's own (`tablet`, 16 bits) when
/// [`pressure_choice`] takes it, otherwise `NSEvent`'s (`event`).
///
/// The value is not clamped here: `gitaverse-ui-imagination`'s `pressure::appkit` normalizes
/// it like every other reading.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a pressure of 0 to 1 in 16 bits is exact enough in an f32 (24 bits)"
)]
pub fn pen_pressure(tablet: Option<f64>, event: f32) -> f32 {
    match (pressure_choice(tablet, event), tablet) {
        (PressureChoice::Tablet, Some(own)) => own as f32,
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

    /// One level of the tablet point's 16 bits.
    const LEVEL: f64 = 1.0 / 65_535.0;

    /// `NSEvent`'s pressure for a tablet point at `level` of 65,535: the 8 bits macOS keeps
    /// of the same press as the mouse pressure (it truncates).
    fn coarse_of(level: u16) -> f32 {
        f32::from(u8::try_from(level / 257).expect("a level of 8 bits")) / 255.0
    }

    #[test]
    fn the_tablet_points_own_pressure_is_the_pens_when_it_refines_the_events() {
        // The same press read twice: 166 / 255 and 42,880 / 65,535.
        assert_eq!(pressure_choice(Some(FINE), COARSE), PressureChoice::Tablet);
        assert_eq!(pen_pressure(Some(FINE), COARSE), FINE as f32);
        // The lightest touch: the mouse event's 8 bits still say 0.
        assert_eq!(
            pressure_choice(Some(131.0 * LEVEL), 0.0),
            PressureChoice::Tablet
        );
        assert_eq!(
            pen_pressure(Some(131.0 * LEVEL), 0.0),
            (131.0 * LEVEL) as f32
        );
        // Full pressure, and the first step above nothing.
        assert_eq!(pen_pressure(Some(1.0), 1.0), 1.0);
        assert_eq!(pen_pressure(Some(LEVEL), 0.0), LEVEL as f32);
        // An `NSEvent` pressure that is no pressure has nothing to hold against it.
        assert_eq!(pen_pressure(Some(FINE), f32::NAN), FINE as f32);
        assert_eq!(pen_pressure(Some(FINE), -0.25), FINE as f32);
        assert_eq!(pen_pressure(Some(FINE), -0.0), FINE as f32);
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
        // None of these is a disagreement: the tablet point has nothing to disagree with.
        for tablet in [Some(0.0), None, Some(f64::NAN), Some(-0.25), Some(-0.0)] {
            assert_eq!(pressure_choice(tablet, COARSE), PressureChoice::Event);
            assert_eq!(pressure_choice(tablet, 0.0), PressureChoice::Event);
        }
    }

    #[test]
    fn two_pressures_apart_keep_the_events_own() {
        // A driver that shapes the two differently: the tablet point is not a finer reading
        // of the press `NSEvent` gives, so `NSEvent`'s (what the app drew with before it read
        // the tablet point) stays the pen's.
        for tablet in [0.123_456, 0.5, 0.66, 0.999, 1.0, 1.5] {
            assert_eq!(
                pressure_choice(Some(tablet), COARSE),
                PressureChoice::Apart,
                "{tablet}"
            );
            assert_eq!(pen_pressure(Some(tablet), COARSE), COARSE, "{tablet}");
        }
        // Up to one 8-bit step either way it is the same press, read finer: the 257 levels
        // above 166 / 255 and the 257 below.
        let coarse = 166.0 * 257.0;
        for n in [-257.0, -256.0, -1.0, 0.0, 1.0, 128.0, 256.0, 257.0] {
            let own = (coarse + n) * LEVEL;
            assert_eq!(
                pressure_choice(Some(own), COARSE),
                PressureChoice::Tablet,
                "{n}"
            );
            assert_eq!(pen_pressure(Some(own), COARSE), own as f32, "{n}");
        }
        // One 16-bit level farther it is not.
        for n in [-258.0, 258.0] {
            let own = (coarse + n) * LEVEL;
            assert_eq!(
                pressure_choice(Some(own), COARSE),
                PressureChoice::Apart,
                "{n}"
            );
            assert_eq!(pen_pressure(Some(own), COARSE), COARSE, "{n}");
        }
        assert!((MOUSE_PRESSURE_STEP - 257.0 * LEVEL).abs() < 1e-12);
    }

    #[test]
    fn the_pens_pressure_is_never_more_than_a_step_from_the_events_own() {
        // Whatever a driver puts into the tablet point: where `NSEvent` has a pressure, the
        // pen's is within one 8-bit step of it.
        for event_level in 1..=255_u8 {
            let event = f32::from(event_level) / 255.0;
            for tablet_level in (0..=u16::MAX).step_by(97) {
                let own = f64::from(tablet_level) * LEVEL;
                let pen = f64::from(pen_pressure(Some(own), event));
                assert!(
                    (pen - f64::from(event)).abs() <= MOUSE_PRESSURE_STEP + 2e-6,
                    "{tablet_level} {event_level}: {pen}"
                );
            }
        }
    }

    #[test]
    fn the_choice_does_not_clamp() {
        // Normalizing is `pressure::appkit`'s, for either reading.
        assert_eq!(pen_pressure(Some(1.5), 1.498), 1.5);
        assert_eq!(pen_pressure(Some(1.5), 0.0), 1.5);
        assert_eq!(pen_pressure(None, 1.5), 1.5);
        assert!(pen_pressure(None, f32::NAN).is_nan());
    }

    #[test]
    fn sixteen_bits_survive_the_f32() {
        // Every one of the 65,536 levels, with the 8 bits macOS keeps of it as `NSEvent`'s
        // pressure, stays a level of its own, in order.
        let mut last = -1.0_f32;
        for level in 0..=u16::MAX {
            let own = f64::from(level) * LEVEL;
            let event = coarse_of(level);
            let pen = pen_pressure(Some(own), event);
            if level == 0 {
                // No pressure in the tablet point: the event's own, which has none either.
                assert_eq!(pressure_choice(Some(own), event), PressureChoice::Event);
                assert_eq!(pen, 0.0);
                continue;
            }
            assert_eq!(
                pressure_choice(Some(own), event),
                PressureChoice::Tablet,
                "level {level}"
            );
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
        assert_eq!(point.pressure_choice(), PressureChoice::Tablet);
        point.tablet_pressure = None;
        assert_eq!(point.pen_pressure(), COARSE);
        assert_eq!(point.pressure_choice(), PressureChoice::Event);
        point.tablet_pressure = Some(0.123_456);
        assert_eq!(point.pen_pressure(), COARSE);
        assert_eq!(point.pressure_choice(), PressureChoice::Apart);
    }
}

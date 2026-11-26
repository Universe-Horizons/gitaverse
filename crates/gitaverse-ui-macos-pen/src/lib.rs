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
//! This is the one crate of the workspace allowed unsafe code (ADR-0008): three calls into
//! `AppKit` that objc2 marks unsafe. Everything that can be written without `AppKit`, and so tested
//! on any platform (coordinate flipping, the backing scale, tilt, proximity, the eraser end), is
//! in `gitaverse-ui-imagination`'s `pressure::appkit`. On other platforms this crate holds only
//! the event types.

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
    /// `pressure`, 0 to 1.
    pub pressure: f32,
    /// `tilt`, each axis -1 to 1 (`AppKit`'s y is positive away from the user).
    pub tilt: (f64, f64),
    /// `deviceID`, which matches the device's proximity events.
    pub device_id: usize,
    /// `timestamp`: when the event happened, seconds since the machine started.
    pub timestamp: f64,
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

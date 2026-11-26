//! The `NSEvent` local monitor (macOS only).
//!
//! `AppKit` calls a local monitor's handler on the main thread, from the application's event
//! dispatch, before the event reaches the window, so the tablet data is recorded before GPUI
//! turns the same event into a mouse event. The handler returns the event it was given, which
//! leaves it unchanged for GPUI.
//!
//! While any monitor is installed, `AppKit`'s mouse coalescing is off: with it, `AppKit` merges
//! the drags queued within a display frame into one, so a pen sampled at 133 to 200 Hz reached
//! GPUI at 60 to 120 Hz and handwriting lost the detail between frames. The first monitor
//! records the application's setting and the last one dropped restores it ([`Coalescing`]).
//!
//! Only the accessors valid for each kind of event are read: `AppKit` raises an Objective-C
//! exception for an accessor of the wrong kind (for example `pointingDeviceType` on a
//! tablet-point event), and an exception cannot unwind through Rust.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventSubtype, NSEventType, NSView};

use crate::{PointEvent, ProximityEvent, TabletEvent};

/// The handler block's type, as `addLocalMonitorForEventsMatchingMask:handler:` takes it.
type Handler = RcBlock<dyn Fn(NonNull<NSEvent>) -> *mut NSEvent>;

/// An installed local monitor; dropping it removes the monitor.
///
/// It is neither `Send` nor `Sync` (it holds Objective-C objects), so it is dropped on the
/// thread that installed it, the main thread.
pub struct LocalMonitor {
    monitor: Retained<AnyObject>,
    /// Kept alive with the monitor (`AppKit` holds its own copy too).
    _handler: Handler,
    /// Coalescing stays off while the monitor is installed. Declared last: dropped after
    /// `Drop::drop` has removed the monitor.
    _coalescing: Coalescing,
}

impl std::fmt::Debug for LocalMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalMonitor").finish_non_exhaustive()
    }
}

thread_local! {
    /// The monitors installed on this (the main) thread, and the coalescing setting before
    /// the first.
    static COALESCING: Cell<(usize, bool)> = const { Cell::new((0, true)) };
}

/// Mouse coalescing turned off for as long as a monitor holds this; the application's own
/// setting comes back when the last one is dropped.
struct Coalescing;

impl Coalescing {
    /// Turns coalescing off (on the main thread: `mtm` proves it).
    fn off(_mtm: MainThreadMarker) -> Self {
        COALESCING.with(|c| {
            let (count, before) = c.get();
            let before = if count == 0 {
                NSEvent::isMouseCoalescingEnabled()
            } else {
                before
            };
            NSEvent::setMouseCoalescingEnabled(false);
            c.set((count + 1, before));
        });
        Self
    }
}

impl Drop for Coalescing {
    fn drop(&mut self) {
        COALESCING.with(|c| {
            let (count, before) = c.get();
            let count = count.saturating_sub(1);
            if count == 0 {
                NSEvent::setMouseCoalescingEnabled(before);
            }
            c.set((count, before));
        });
    }
}

/// The events the monitor sees: left-button mouse events and hover (a pen's are tablet events
/// in disguise, with the tablet-point subtype) and the tablet event types.
fn mask() -> NSEventMask {
    NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::LeftMouseDragged
        | NSEventMask::MouseMoved
        | NSEventMask::TabletPoint
        | NSEventMask::TabletProximity
}

impl LocalMonitor {
    /// Installs a monitor that reports the tablet events of the window whose content holds
    /// `ns_view` (raw-window-handle's `AppKitWindowHandle::ns_view`, GPUI's view) to
    /// `on_event`. Proximity events are reported whatever window they name, because `AppKit`
    /// sends them to the application rather than to a window. A tablet sample for another
    /// window, or for none, is reported as [`TabletEvent::OtherWindow`], without its data.
    ///
    /// # Errors
    ///
    /// A message when not called on the main thread, when the view is not in a window, or when
    /// `AppKit` refuses the monitor.
    #[expect(
        unsafe_code,
        reason = "AppKit FFI: the raw NSView pointer and the monitor installation (ADR-0008)"
    )]
    pub fn install(
        ns_view: NonNull<c_void>,
        on_event: impl Fn(TabletEvent) + 'static,
    ) -> Result<Self, String> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "the pen monitor must be installed on the main thread".to_owned())?;
        // SAFETY: raw-window-handle's AppKit handle is a pointer to a live NSView: GPUI hands
        // it out only for an open window, and the caller passes it straight from
        // `HasWindowHandle::window_handle`. The reference does not outlive this call.
        let view: &NSView = unsafe { ns_view.cast::<NSView>().as_ref() };
        let window_number = view
            .window()
            .ok_or_else(|| "GPUI's view is not in a window".to_owned())?
            .windowNumber();
        let handler: Handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            report(event, window_number, mtm, &on_event);
            // The event itself, unchanged: GPUI receives it as if there were no monitor.
            event.as_ptr()
        });
        // SAFETY: the handler always returns the event it was given, which is a valid pointer
        // (the method's only safety requirement on the block).
        let monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask(), &handler) }
                .ok_or_else(|| "AppKit did not install the event monitor".to_owned())?;
        Ok(Self {
            monitor,
            _handler: handler,
            _coalescing: Coalescing::off(mtm),
        })
    }
}

impl Drop for LocalMonitor {
    #[expect(unsafe_code, reason = "AppKit FFI: removing the monitor (ADR-0008)")]
    fn drop(&mut self) {
        // SAFETY: `monitor` is the object `addLocalMonitorForEventsMatchingMask:handler:`
        // returned, which is what `removeMonitor:` takes, and it is removed once. The type is
        // not `Send`, so this runs on the main thread that installed it.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
    }
}

/// Reads the tablet data of one event and passes it on.
#[expect(
    unsafe_code,
    reason = "AppKit FFI: the event pointer of the handler (ADR-0008)"
)]
fn report(
    event: NonNull<NSEvent>,
    window_number: isize,
    mtm: MainThreadMarker,
    on_event: &impl Fn(TabletEvent),
) {
    // SAFETY: AppKit calls the handler with a valid NSEvent that it keeps alive for the whole
    // call; the reference does not outlive it.
    let event: &NSEvent = unsafe { event.as_ref() };
    if let Some(tablet) = read(event, window_number, mtm) {
        on_event(tablet);
    }
}

/// What kind of tablet data an event carries.
enum Kind {
    Point,
    Proximity,
    Mouse,
}

/// The tablet data of `event`, reading only the accessors valid for its type and subtype.
fn read(event: &NSEvent, window_number: isize, mtm: MainThreadMarker) -> Option<TabletEvent> {
    let ty = event.r#type();
    let kind = if ty == NSEventType::TabletPoint {
        Kind::Point
    } else if ty == NSEventType::TabletProximity {
        Kind::Proximity
    } else if ty == NSEventType::LeftMouseDown
        || ty == NSEventType::LeftMouseUp
        || ty == NSEventType::LeftMouseDragged
        || ty == NSEventType::MouseMoved
    {
        // `subtype` is valid for mouse events.
        match event.subtype() {
            NSEventSubtype::TabletPoint => Kind::Point,
            NSEventSubtype::TabletProximity => Kind::Proximity,
            _ => Kind::Mouse,
        }
    } else {
        return None;
    };
    match kind {
        Kind::Proximity => Some(TabletEvent::Proximity(ProximityEvent {
            entering: event.isEnteringProximity(),
            device_type: event.pointingDeviceType().0,
            device_id: event.deviceID(),
        })),
        Kind::Mouse => (event.windowNumber() == window_number).then_some(TabletEvent::Mouse),
        Kind::Point => {
            if event.windowNumber() != window_number {
                return Some(TabletEvent::OtherWindow);
            }
            let Some(window) = event.window(mtm) else {
                return Some(TabletEvent::OtherWindow);
            };
            // GPUI flips y with the content view's height (`content_size`), so the same is
            // recorded here.
            let content_height = window.contentView()?.frame().size.height;
            let location = event.locationInWindow();
            let tilt = event.tilt();
            Some(TabletEvent::Point(PointEvent {
                location: (location.x, location.y),
                content_height,
                backing_scale: window.backingScaleFactor(),
                pressure: event.pressure(),
                tilt: (tilt.x, tilt.y),
                device_id: event.deviceID(),
                timestamp: event.timestamp(),
            }))
        }
    }
}

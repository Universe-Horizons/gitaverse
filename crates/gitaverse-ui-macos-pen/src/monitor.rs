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
//!
//! A tablet point's pressure is read twice ([`point`]): `NSEvent`'s `pressure`, and the tablet
//! point's own from the event's `CGEvent` ([`tablet_point_pressure`]). On a mouse event with
//! the tablet-point subtype `NSEvent` answers with the mouse event's pressure whenever that is
//! not 0, and macOS keeps that one in 8 bits (`NXEventData.mouse.pressure`, 0 to 255), while
//! the tablet point's own has 16 (`NXTabletPointData.pressure`, 0 to 65535). Reading the
//! `CGEvent` needs no unsafe code: objc2-app-kit and objc2-core-graphics wrap both calls. The
//! monitor reports both as it read them; which one is the pen's is the pure
//! [`crate::pressure_choice`].

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventSubtype, NSEventType, NSView};
use objc2_core_graphics::{CGEvent, CGEventField};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Point,
    Proximity,
    Mouse,
}

/// The kind of `event`, from its type and, for a mouse event, its subtype; `None` for an event
/// that is neither a tablet nor a watched mouse event.
fn kind(event: &NSEvent) -> Option<Kind> {
    let ty = event.r#type();
    if ty == NSEventType::TabletPoint {
        Some(Kind::Point)
    } else if ty == NSEventType::TabletProximity {
        Some(Kind::Proximity)
    } else if ty == NSEventType::LeftMouseDown
        || ty == NSEventType::LeftMouseUp
        || ty == NSEventType::LeftMouseDragged
        || ty == NSEventType::MouseMoved
    {
        // `subtype` is valid for mouse events.
        Some(match event.subtype() {
            NSEventSubtype::TabletPoint => Kind::Point,
            NSEventSubtype::TabletProximity => Kind::Proximity,
            _ => Kind::Mouse,
        })
    } else {
        None
    }
}

/// The tablet data of `event`, reading only the accessors valid for its type and subtype.
fn read(event: &NSEvent, window_number: isize, mtm: MainThreadMarker) -> Option<TabletEvent> {
    match kind(event)? {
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
            Some(TabletEvent::Point(point(
                event,
                content_height,
                window.backingScaleFactor(),
            )))
        }
    }
}

/// The tablet data of a tablet point (`event` is one: [`kind`] says [`Kind::Point`]) in a
/// window whose content view is `content_height` points high, at `backing_scale` pixels per
/// point.
fn point(event: &NSEvent, content_height: f64, backing_scale: f64) -> PointEvent {
    let location = event.locationInWindow();
    let tilt = event.tilt();
    PointEvent {
        location: (location.x, location.y),
        content_height,
        backing_scale,
        pressure: event.pressure(),
        tablet_pressure: tablet_point_pressure(event),
        tilt: (tilt.x, tilt.y),
        device_id: event.deviceID(),
        timestamp: event.timestamp(),
    }
}

/// The tablet point's own pressure of a tablet point (`event` is one), 0 to 1 in 16 bits: the
/// double field `kCGTabletEventPointPressure` (19) of the event's `CGEvent`, "the tablet pen
/// pressure" of `CGEventTypes.h`. `None` when `AppKit` has no `CGEvent` for the event.
///
/// Only for a tablet point: on a mouse event without the tablet-point subtype the field is
/// not a pressure (it reads 0 whatever was put there).
fn tablet_point_pressure(event: &NSEvent) -> Option<f64> {
    let cg_event = event.CGEvent()?;
    Some(CGEvent::double_value_field(
        Some(&cg_event),
        CGEventField::TabletEventPointPressure,
    ))
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    reason = "test data"
)]
mod tests {
    //! The reader on synthetic events, without a pen: `CGEvent`s built like a tablet driver's
    //! (a mouse event with the tablet-point subtype and both pressures set), turned into
    //! `NSEvent`s and read back. Nothing is posted to the system, and no window or running
    //! application is needed. The tests take turns ([`on_appkit`]): `AppKit` is not made for
    //! several threads at once.

    use std::sync::{Mutex, PoisonError};

    use objc2::rc::{Retained, autoreleasepool};
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{CGEventMouseSubtype, CGEventType, CGMouseButton};

    use super::*;
    use crate::{MOUSE_PRESSURE_STEP, PressureChoice, pen_pressure};

    /// One step of the mouse event's pressure (8 bits) and of the tablet point's (16 bits).
    const MOUSE_STEP: f64 = MOUSE_PRESSURE_STEP;
    const TABLET_STEP: f64 = 1.0 / 65_535.0;

    /// The mouse events the monitor watches.
    const MOUSE_TYPES: [CGEventType; 4] = [
        CGEventType::LeftMouseDown,
        CGEventType::LeftMouseUp,
        CGEventType::LeftMouseDragged,
        CGEventType::MouseMoved,
    ];

    /// Runs `check` while no other test uses `AppKit`, in an autorelease pool of its own.
    ///
    /// `AppKit` makes an `NSEvent` of a `CGEvent` with Carbon event calls (`HIToolbox`'s
    /// `CreateEventWithCGEvent`), which set themselves up on first use without a lock. With
    /// the test threads doing that at once, the test binary crashed in about one run of
    /// fifteen (a corrupted heap under `TypeManager::InstallStandardProcs`). So the tests take
    /// turns, and each gives its events back before the next one starts (the pool) instead of
    /// when its thread ends. The application reads its events on the main thread only.
    fn on_appkit(check: impl FnOnce()) {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        // A test that failed while it had its turn leaves nothing behind to protect.
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        autoreleasepool(|_| check());
    }

    /// A mouse event of type `ty` and `subtype` whose tablet point's pressure is `tablet` and
    /// whose mouse pressure is `mouse`. Only inside [`on_appkit`].
    fn mouse_event(
        ty: CGEventType,
        subtype: CGEventMouseSubtype,
        tablet: f64,
        mouse: f64,
    ) -> Retained<NSEvent> {
        let event =
            CGEvent::new_mouse_event(None, ty, CGPoint::new(100.0, 100.0), CGMouseButton::Left)
                .expect("Core Graphics makes a mouse event");
        // The subtype first: it is what gives the event its tablet point.
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::MouseEventSubtype,
            i64::from(subtype.0),
        );
        CGEvent::set_double_value_field(
            Some(&event),
            CGEventField::TabletEventPointPressure,
            tablet,
        );
        CGEvent::set_double_value_field(Some(&event), CGEventField::MouseEventPressure, mouse);
        NSEvent::eventWithCGEvent(&event).expect("AppKit makes an NSEvent of the CGEvent")
    }

    /// A pen's sample as a tablet driver sends it. Only inside [`on_appkit`].
    fn pen_event(ty: CGEventType, tablet: f64, mouse: f64) -> Retained<NSEvent> {
        mouse_event(ty, CGEventMouseSubtype::TabletPoint, tablet, mouse)
    }

    /// The tablet-point reading of `event`, in a 600-point window at 2 pixels per point.
    fn read_point(event: &NSEvent) -> PointEvent {
        assert_eq!(kind(event), Some(Kind::Point));
        point(event, 600.0, 2.0)
    }

    #[test]
    fn a_pens_mouse_event_gives_the_tablet_points_16_bit_pressure() {
        // One press, as a driver sends it: the tablet point at 42,880 of 65,535 and the mouse
        // pressure the same press. `NSEvent` answers with the mouse pressure's 8 bits (166 of
        // 255), the tablet point reads its 16, and that finer reading is the pen's pressure.
        on_appkit(|| {
            for ty in MOUSE_TYPES {
                let press = 42_880.0 * TABLET_STEP;
                // A quarter of a level above it, so the level is the same whether macOS
                // truncates or rounds.
                let event = pen_event(ty, press + TABLET_STEP / 4.0, press);
                let p = read_point(&event);
                let coarse = f64::from(p.pressure);
                assert!((coarse - 166.0 * MOUSE_STEP).abs() < 1e-6, "{coarse}");
                let own = p.tablet_pressure.expect("the event has a CGEvent");
                assert!((own - press).abs() < 1e-9, "{own}");
                // The 8 bits lose what the 16 keep, and the two are one press.
                assert!(own > coarse && own - coarse < MOUSE_STEP);
                assert_eq!(p.pressure_choice(), PressureChoice::Tablet);
                assert_eq!(p.pen_pressure(), own as f32);
                assert_eq!(p.pen_pressure(), pen_pressure(Some(own), p.pressure));
            }
        });
    }

    #[test]
    fn two_pressures_set_apart_are_both_read_and_the_events_own_is_kept() {
        // Tablet pressure and mouse pressure set apart, to tell which one each accessor
        // gives back. On macOS 27 `NSEvent` answered 166 / 255 (the mouse pressure, in 8 bits)
        // and the tablet point read 8090 / 65535. A driver that sent such a pair would shape
        // its two pressures differently: the pen's pressure then stays `NSEvent`'s, the one
        // the app drew with before it read the tablet point.
        on_appkit(|| {
            for ty in MOUSE_TYPES {
                let event = pen_event(ty, 0.123_456, 0.654_321);
                let p = read_point(&event);
                let coarse = f64::from(p.pressure);
                assert!((coarse - 0.654_321).abs() < MOUSE_STEP, "{coarse}");
                assert!((coarse * 255.0 - (coarse * 255.0).round()).abs() < 1e-4);
                let own = p.tablet_pressure.expect("the event has a CGEvent");
                assert!((own - 0.123_456).abs() < TABLET_STEP, "{own}");
                assert!((own * 65_535.0 - (own * 65_535.0).round()).abs() < 1e-6);
                assert_eq!(p.pressure_choice(), PressureChoice::Apart);
                assert_eq!(p.pen_pressure(), p.pressure);
                assert_eq!(p.pen_pressure(), pen_pressure(Some(own), p.pressure));
            }
        });
    }

    #[test]
    fn the_four_events_of_the_first_measurement_read_as_they_did() {
        // The (tablet, mouse) pairs the defect was found with (a left-mouse-dragged event of
        // the tablet-point subtype): `NSEvent` gave the mouse pressure in 8 bits whenever it
        // was set (166, 127 and 25 of 255) and the tablet point's own only without it, while
        // the tablet point read 8090, 32793, 6553 and 21842 of 65535. The pen's pressure is
        // the tablet point's wherever the two are one press, and `NSEvent`'s for the first
        // pair, whose pressures were set apart.
        on_appkit(|| {
            for (tablet, mouse, choice) in [
                (0.123_456, 0.654_321, PressureChoice::Apart),
                (0.500_4, 0.500_4, PressureChoice::Tablet),
                (0.1, 0.1, PressureChoice::Tablet),
                (0.333_3, 0.0, PressureChoice::Tablet),
            ] {
                let event = pen_event(CGEventType::LeftMouseDragged, tablet, mouse);
                let p = read_point(&event);
                let own = p.tablet_pressure.expect("the event has a CGEvent");
                assert!((own - tablet).abs() < TABLET_STEP, "{tablet}: {own}");
                let coarse = f64::from(p.pressure);
                if mouse > 0.0 {
                    assert!((coarse - mouse).abs() < MOUSE_STEP, "{mouse}: {coarse}");
                    assert!((coarse * 255.0 - (coarse * 255.0).round()).abs() < 1e-4);
                    // The 8 bits lose what the 16 keep.
                    assert!((own - tablet).abs() < (coarse - mouse).abs());
                } else {
                    assert_eq!(p.pressure, own as f32);
                }
                assert_eq!(p.pressure_choice(), choice, "{tablet} {mouse}");
                let pen = if choice == PressureChoice::Apart {
                    p.pressure
                } else {
                    own as f32
                };
                assert_eq!(p.pen_pressure(), pen, "{tablet} {mouse}");
            }
        });
    }

    #[test]
    fn every_one_of_the_16_bits_is_read() {
        // Levels a quarter of a step above a 16-bit level, so the level set is the same
        // whether macOS truncates or rounds; neighbours (257 and 258) differ in the last bit.
        on_appkit(|| {
            for level in [
                1_u16, 2, 127, 255, 256, 257, 258, 4660, 32_768, 43_981, 65_534,
            ] {
                let exact = f64::from(level) * TABLET_STEP;
                let event = pen_event(
                    CGEventType::LeftMouseDragged,
                    exact + TABLET_STEP / 4.0,
                    exact,
                );
                let p = read_point(&event);
                let own = p.tablet_pressure.expect("the event has a CGEvent");
                assert!((own - exact).abs() < 1e-9, "level {level}: {own}");
                assert_eq!(p.pen_pressure(), exact as f32, "level {level}");
            }
            // Full pressure.
            let event = pen_event(CGEventType::LeftMouseDragged, 1.0, 1.0);
            assert_eq!(read_point(&event).pen_pressure(), 1.0);
        });
    }

    #[test]
    fn the_events_own_pressure_is_kept_when_the_tablet_point_has_none() {
        on_appkit(|| {
            // A driver that fills only the mouse pressure: the tablet point says 0.
            let event = pen_event(CGEventType::LeftMouseDragged, 0.0, 0.654_321);
            let p = read_point(&event);
            assert_eq!(p.tablet_pressure, Some(0.0));
            assert_eq!(p.pen_pressure(), p.pressure);
            assert!((f64::from(p.pressure) - 0.654_321).abs() < MOUSE_STEP);
            // A hovering pen: neither has any.
            let event = pen_event(CGEventType::MouseMoved, 0.0, 0.0);
            let p = read_point(&event);
            assert_eq!((p.pressure, p.tablet_pressure), (0.0, Some(0.0)));
            assert_eq!(p.pen_pressure(), 0.0);
        });
    }

    #[test]
    fn a_touch_too_light_for_8_bits_keeps_its_pressure() {
        // Under 1 / 255 the mouse pressure is 0, and `NSEvent` then answers with the tablet
        // point's own: either way the pen's pressure is the fine one.
        on_appkit(|| {
            let event = pen_event(CGEventType::LeftMouseDown, 0.002, 0.002);
            let p = read_point(&event);
            let own = p.tablet_pressure.expect("the event has a CGEvent");
            assert!(own > 0.0 && (own - 0.002).abs() < TABLET_STEP, "{own}");
            assert_eq!(p.pen_pressure(), own as f32);
            assert_eq!(p.pressure, own as f32);
        });
    }

    #[test]
    fn a_tablet_point_event_is_read_the_same_way() {
        // A tablet-point event of its own (not a mouse event): what a pen pressing harder
        // without moving sends.
        on_appkit(|| {
            let event = CGEvent::new(None).expect("Core Graphics makes an event");
            CGEvent::set_type(Some(&event), CGEventType::TabletPointer);
            CGEvent::set_double_value_field(
                Some(&event),
                CGEventField::TabletEventPointPressure,
                0.123_456,
            );
            let event = NSEvent::eventWithCGEvent(&event).expect("AppKit makes an NSEvent");
            let p = read_point(&event);
            let own = p.tablet_pressure.expect("the event has a CGEvent");
            assert!((own - 0.123_456).abs() < TABLET_STEP, "{own}");
            assert_eq!(p.pen_pressure(), own as f32);
            // Here `NSEvent` has only the one pressure to give.
            assert_eq!(p.pressure, own as f32);
        });
    }

    #[test]
    fn a_plain_mouse_event_is_not_read_as_a_pen() {
        on_appkit(|| {
            for ty in MOUSE_TYPES {
                let event = mouse_event(ty, CGEventMouseSubtype::Default, 0.123_456, 0.654_321);
                assert_eq!(kind(&event), Some(Kind::Mouse));
                // Why the tablet field is read for tablet points only: here it is not one.
                assert_eq!(tablet_point_pressure(&event), Some(0.0));
            }
            // An event the monitor does not watch.
            let event = mouse_event(
                CGEventType::RightMouseDown,
                CGEventMouseSubtype::TabletPoint,
                0.5,
                0.5,
            );
            assert_eq!(kind(&event), None);
        });
    }

    #[test]
    fn a_synthetic_event_belongs_to_no_window() {
        // So the monitor reports it as a sample for another window, without its data: this is
        // why these tests read `point` directly.
        on_appkit(|| {
            let event = pen_event(CGEventType::LeftMouseDragged, 0.5, 0.5);
            assert_eq!(event.windowNumber(), 0);
        });
    }
}

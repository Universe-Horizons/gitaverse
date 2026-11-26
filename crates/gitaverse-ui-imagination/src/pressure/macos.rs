//! The macOS source: pen pressure, tilt and proximity from `AppKit`.
//!
//! An `NSEvent` local monitor (`gitaverse_ui_macos_pen::LocalMonitor`) is installed while an
//! editor is open in the window and removed when this source is dropped. `AppKit` runs it on the
//! main thread before GPUI handles the same event, so each tablet event is recorded in the
//! [`TabletState`] before GPUI's pointer event asks for it. The conversion is the pure
//! [`super::appkit`] module. While the monitor is installed `AppKit`'s mouse coalescing is
//! off, so a pen's drags reach GPUI at the tablet's rate rather than once per display frame.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Instant;

use gitaverse_ui_macos_pen::LocalMonitor;

use super::appkit::TabletState;
use super::{PenSample, PressureSource, diag};

/// Pen pressure and tilt from `AppKit` tablet events.
pub struct AppKitPressure {
    state: Rc<RefCell<TabletState>>,
    _monitor: LocalMonitor,
}

impl std::fmt::Debug for AppKitPressure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppKitPressure")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl AppKitPressure {
    /// Installs the monitor for the window of `ns_view` (raw-window-handle's `AppKit` handle of
    /// GPUI's window).
    ///
    /// # Errors
    ///
    /// The reason when the monitor cannot be installed (not on the main thread, no window).
    pub fn install(ns_view: NonNull<c_void>) -> Result<Self, String> {
        let state = Rc::new(RefCell::new(TabletState::default()));
        let sink = Rc::clone(&state);
        let monitor = LocalMonitor::install(ns_view, move |event| {
            // The editor borrows the state only briefly and never while AppKit dispatches, but
            // an event that would find it borrowed is dropped rather than panicking.
            if let Ok(mut state) = sink.try_borrow_mut() {
                state.apply(event, Instant::now());
            }
        })?;
        tracing::info!("ui.imagination.appkitMonitorInstalled");
        Ok(Self {
            state,
            _monitor: monitor,
        })
    }
}

impl PressureSource for AppKitPressure {
    fn label(&self) -> String {
        self.state
            .try_borrow()
            .map_or_else(|_| "macOS tablet events".to_owned(), |s| s.label())
    }

    fn is_hardware(&self) -> bool {
        true
    }

    fn has_tablet(&self) -> bool {
        self.state.try_borrow().is_ok_and(|s| s.has_tablet())
    }

    fn tablet_seen(&self) -> bool {
        self.state.try_borrow().is_ok_and(|s| s.tablet_seen())
    }

    fn eraser_end(&self) -> bool {
        self.state.try_borrow().is_ok_and(|s| s.eraser_end())
    }

    fn begin_stroke(&mut self, _pos: (f32, f32), _now: Instant) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.begin_stroke();
        }
    }

    fn end_stroke(&mut self) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.end_stroke();
        }
    }

    fn live(&mut self, _now: Instant) -> Option<diag::LiveSample> {
        self.state.try_borrow().ok().and_then(|s| s.live())
    }

    fn diag(&self) -> diag::SourceDiag {
        self.state
            .try_borrow()
            .map(|s| s.diag())
            .unwrap_or_default()
    }

    fn last_match(&self) -> Option<diag::TraceMatch> {
        self.state.try_borrow().ok().and_then(|s| s.last_match())
    }

    fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
        self.state
            .try_borrow_mut()
            .ok()
            .and_then(|mut s| s.sample(pos, scale, now))
    }

    fn event_time(&self) -> Option<Instant> {
        self.state.try_borrow().ok().and_then(|s| s.event_time())
    }
}

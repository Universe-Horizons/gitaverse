//! Pen pressure and tilt.
//!
//! GPUI's pointer events carry no pressure or tilt on Linux or Windows (gpui-pre 0.3.9):
//! `MousePressureEvent` is the macOS Force Touch trackpad only, and a Wacom pen arrives as
//! plain mouse events. So pressure comes from a [`PressureSource`] beside GPUI:
//!
//! - [`x11::XInputPressure`] (X11): a second X connection selects `XInput2` motion events on
//!   GPUI's window and reads the tablet's `Abs Pressure`, `Abs Tilt X` and `Abs Tilt Y`
//!   valuators, normalized with the ranges `XIQueryDevice` reports. Samples are matched to
//!   GPUI's pointer events by position and age.
//! - [`VelocityPressure`] (everywhere else, and on X11 without a tablet): pressure simulated
//!   from the pointer speed, slow is heavy and fast is light, with a short taper at the start.
//!   Real pressure on Wayland, Windows and macOS needs GPUI to forward the platform's pen data
//!   (`wl_tablet_v2`, `WM_POINTER`, `NSEvent.pressure`), which is a GPUI patch.
//!
//! [`PenInput`] combines them: the tablet when it has a matching sample, the simulation
//! otherwise.

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub mod x11;
pub mod xi2;

use std::time::{Duration, Instant};

/// A pen state: pressure 0..=1 and, when reported, tilt -1..=1 on each axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenSample {
    /// Pressure.
    pub pressure: f32,
    /// Tilt.
    pub tilt: Option<(f32, f32)>,
}

/// A source of pen pressure for pointer events.
pub trait PressureSource {
    /// A short description for the status line (`XInput2: Wacom Intuos Pen`).
    fn label(&self) -> String;
    /// Whether the pressure comes from hardware (not simulated).
    fn is_hardware(&self) -> bool;
    /// A stroke starts at `pos` (window logical pixels).
    fn begin_stroke(&mut self, pos: (f32, f32), now: Instant);
    /// The pen state for a pointer event at `pos` (window logical pixels; `scale` is the
    /// window's scale factor), or `None` when this source has nothing for it.
    fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample>;
}

/// Pressure simulated from pointer speed (the fallback without a tablet).
#[derive(Debug, Clone)]
pub struct VelocityPressure {
    last: Option<((f32, f32), Instant)>,
    speed: f32,
    pressure: f32,
    samples: u32,
    /// Speed (logical pixels per second) at which pressure reaches its minimum.
    pub fast: f32,
    /// The lightest simulated pressure.
    pub min_pressure: f32,
}

impl Default for VelocityPressure {
    fn default() -> Self {
        Self {
            last: None,
            speed: 0.0,
            pressure: 1.0,
            samples: 0,
            fast: 3000.0,
            min_pressure: 0.35,
        }
    }
}

/// Samples over which a stroke tapers in.
const TAPER_SAMPLES: u32 = 5;

impl PressureSource for VelocityPressure {
    fn label(&self) -> String {
        "Simulated from speed".to_owned()
    }

    fn is_hardware(&self) -> bool {
        false
    }

    fn begin_stroke(&mut self, pos: (f32, f32), now: Instant) {
        self.last = Some((pos, now));
        self.speed = 0.0;
        self.pressure = 1.0;
        self.samples = 0;
    }

    fn sample(&mut self, pos: (f32, f32), _scale: f32, now: Instant) -> Option<PenSample> {
        if let Some((prev, at)) = self.last {
            let dt = now
                .saturating_duration_since(at)
                .max(Duration::from_millis(1));
            let dist = ((pos.0 - prev.0).powi(2) + (pos.1 - prev.1).powi(2)).sqrt();
            let v = dist / dt.as_secs_f32();
            self.speed += (v - self.speed) * 0.35;
        }
        self.last = Some((pos, now));
        let t = (self.speed / self.fast).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        let target = 1.0 - smooth * (1.0 - self.min_pressure);
        self.pressure += (target - self.pressure) * 0.5;
        self.samples = self.samples.saturating_add(1);
        let taper = (f32::from(u8::try_from(self.samples.min(TAPER_SAMPLES)).unwrap_or(u8::MAX))
            / f32::from(u8::try_from(TAPER_SAMPLES).unwrap_or(1)))
        .mul_add(0.6, 0.4);
        Some(PenSample {
            pressure: (self.pressure * taper).clamp(0.0, 1.0),
            tilt: None,
        })
    }
}

/// The pressure the editor uses: the hardware source when it has a sample, the speed-based
/// simulation otherwise.
pub struct PenInput {
    hardware: Option<Box<dyn PressureSource>>,
    simulated: VelocityPressure,
    last_hardware: bool,
    /// Why the hardware source is not available (shown in the status line).
    pub unavailable: Option<String>,
}

impl std::fmt::Debug for PenInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenInput")
            .field("hardware", &self.hardware.as_ref().map(|h| h.label()))
            .field("unavailable", &self.unavailable)
            .finish_non_exhaustive()
    }
}

impl Default for PenInput {
    fn default() -> Self {
        Self::simulated()
    }
}

impl PenInput {
    /// Speed-simulated pressure only.
    pub fn simulated() -> Self {
        Self {
            hardware: None,
            simulated: VelocityPressure::default(),
            last_hardware: false,
            unavailable: None,
        }
    }

    /// With a hardware source.
    pub fn with_hardware(source: Box<dyn PressureSource>) -> Self {
        Self {
            hardware: Some(source),
            ..Self::simulated()
        }
    }

    /// Connects the platform's hardware source to the window, if there is one: the `XInput2`
    /// side channel on X11. Never fails: without it, pressure is simulated.
    pub fn for_window(window: &gpui::Window) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        // `gpui::Window::window_handle` (inherent) is GPUI's own handle; the raw one is the
        // trait method.
        let id = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xcb(h)) => Some(h.window.get()),
            Ok(RawWindowHandle::Xlib(h)) => u32::try_from(h.window).ok(),
            Ok(_) | Err(_) => None,
        };
        let Some(id) = id else {
            let mut input = Self::simulated();
            input.unavailable = Some("not an X11 window".to_owned());
            return input;
        };
        Self::for_x11_window(id)
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn for_x11_window(id: u32) -> Self {
        match x11::XInputPressure::connect(id) {
            Ok(source) => Self::with_hardware(Box::new(source)),
            Err(why) => {
                tracing::info!(reason = %why, "ui.imagination.xinputUnavailable");
                let mut input = Self::simulated();
                input.unavailable = Some(why);
                input
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn for_x11_window(_id: u32) -> Self {
        Self::simulated()
    }

    /// A stroke starts.
    pub fn begin_stroke(&mut self, pos: (f32, f32), now: Instant) {
        self.simulated.begin_stroke(pos, now);
        if let Some(h) = self.hardware.as_mut() {
            h.begin_stroke(pos, now);
        }
    }

    /// The pen state for a pointer event.
    pub fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> PenSample {
        let simulated = self.simulated.sample(pos, scale, now);
        if let Some(s) = self
            .hardware
            .as_mut()
            .and_then(|h| h.sample(pos, scale, now))
        {
            self.last_hardware = true;
            return s;
        }
        self.last_hardware = false;
        simulated.unwrap_or(PenSample {
            pressure: 1.0,
            tilt: None,
        })
    }

    /// What the status line says about pressure.
    pub fn status(&self) -> String {
        match (&self.hardware, self.last_hardware) {
            (Some(h), true) => format!("Pen pressure: {}", h.label()),
            (Some(h), false) => format!(
                "Pen pressure: {} (no pen sample yet, simulating)",
                h.label()
            ),
            (None, _) => match &self.unavailable {
                Some(why) => format!("Pen pressure: simulated from speed ({why})"),
                None => "Pen pressure: simulated from speed".to_owned(),
            },
        }
    }

    /// Whether the last sample came from hardware.
    pub fn last_was_hardware(&self) -> bool {
        self.last_hardware
    }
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

    #[test]
    fn slow_strokes_are_heavier_than_fast_ones() {
        let t0 = Instant::now();
        let run = |step: f32| {
            let mut v = VelocityPressure::default();
            v.begin_stroke((0.0, 0.0), t0);
            let mut p = 0.0;
            for i in 1..=30u32 {
                let now = t0 + Duration::from_millis(u64::from(i) * 8);
                p = v.sample((step * i as f32, 0.0), 1.0, now).unwrap().pressure;
            }
            p
        };
        let slow = run(0.5);
        let fast = run(60.0);
        assert!(slow > 0.9, "{slow}");
        assert!(fast < 0.5, "{fast}");
    }

    #[test]
    fn strokes_taper_in() {
        let t0 = Instant::now();
        let mut v = VelocityPressure::default();
        v.begin_stroke((0.0, 0.0), t0);
        let first = v
            .sample((0.1, 0.0), 1.0, t0 + Duration::from_millis(8))
            .unwrap();
        let mut later = first;
        for i in 2..10u64 {
            later = v
                .sample(
                    (0.1 * i as f32, 0.0),
                    1.0,
                    t0 + Duration::from_millis(8 * i),
                )
                .unwrap();
        }
        assert!(first.pressure < later.pressure);
        assert!(first.pressure >= 0.4);
    }

    struct Fixed(Option<PenSample>);
    impl PressureSource for Fixed {
        fn label(&self) -> String {
            "Fixed".to_owned()
        }
        fn is_hardware(&self) -> bool {
            true
        }
        fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {}
        fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
            self.0
        }
    }

    #[test]
    fn hardware_samples_win_and_missing_ones_fall_back() {
        let t0 = Instant::now();
        let real = PenSample {
            pressure: 0.2,
            tilt: Some((0.1, -0.1)),
        };
        let mut input = PenInput::with_hardware(Box::new(Fixed(Some(real))));
        input.begin_stroke((0.0, 0.0), t0);
        assert_eq!(input.sample((1.0, 1.0), 1.0, t0), real);
        assert!(input.last_was_hardware());
        assert!(input.status().contains("Fixed"));
        let mut input = PenInput::with_hardware(Box::new(Fixed(None)));
        input.begin_stroke((0.0, 0.0), t0);
        let s = input.sample((1.0, 1.0), 1.0, t0 + Duration::from_millis(8));
        assert!(!input.last_was_hardware());
        assert!(s.pressure > 0.0 && s.tilt.is_none());
        assert!(PenInput::simulated().status().contains("simulated"));
    }
}

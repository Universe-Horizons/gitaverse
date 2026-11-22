//! Pen pressure and tilt.
//!
//! GPUI's pointer events carry no pressure or tilt (gpui-pre 0.3.9): `MousePressureEvent` is
//! the macOS Force Touch trackpad only, and a Wacom pen arrives as plain mouse events. So
//! pressure comes from a [`PressureSource`] beside GPUI:
//!
//! - [`x11::XInputPressure`] (X11): a second X connection selects `XInput2` motion events on
//!   GPUI's window and reads the tablet's `Abs Pressure`, `Abs Tilt X` and `Abs Tilt Y`
//!   valuators, normalized with the ranges `XIQueryDevice` reports.
//! - `macos::AppKitPressure` (macOS): an `NSEvent` local monitor (crate `gitaverse-ui-macos-pen`)
//!   sees each tablet event before GPUI does and records its pressure, tilt and proximity; the
//!   conversion is the pure [`appkit`] module. The pen's eraser end takes the eraser while it
//!   is near the tablet ([`EraserSwitch`]).
//! - [`VelocityPressure`] (everywhere else, and without a tablet): pressure simulated from the
//!   pointer speed, slow is heavy and fast is light, with a short taper at the start. Real
//!   pressure on Wayland and Windows needs GPUI to forward the platform's pen data
//!   (`wl_tablet_v2`, `WM_POINTER`), which is a GPUI patch.
//!
//! Hardware samples are kept as [`TabletSample`]s at physical window positions in a
//! [`SampleQueue`] and paired with GPUI's pointer events by position and age: each pointer event
//! takes the oldest unused sample at its exact position (the event it came from), and the
//! samples before it are dropped. [`PenInput`] combines the sources: once a stroke has a
//! hardware sample, a pointer event without one keeps the last hardware pen state (a width
//! blip otherwise); only a stroke without any hardware sample is simulated.
//!
//! Each sample also carries the event's own time ([`EventClock`] maps the platform's event
//! clock onto [`Instant`]), so the stabilizer and the simulation see the pen's real sample
//! intervals rather than when the events happened to be handled.

pub mod appkit;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub mod x11;
pub mod xi2;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::editor::{Editor, Tool};
use crate::model::BrushKind;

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
    /// Whether a tablet is there now: on X11 one is plugged in, on macOS a pen is near the
    /// tablet. Without one, [`PenInput`] simulates pressure. A source that cannot tell says
    /// yes.
    fn has_tablet(&self) -> bool {
        true
    }
    /// Whether the pen's eraser end is the one near the tablet.
    fn eraser_end(&self) -> bool {
        false
    }
    /// A stroke starts at `pos` (window logical pixels).
    fn begin_stroke(&mut self, pos: (f32, f32), now: Instant);
    /// The pen state for a pointer event at `pos` (window logical pixels; `scale` is the
    /// window's scale factor), or `None` when this source has nothing for it.
    fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample>;
    /// When the event of the sample the last [`Self::sample`] returned happened (the platform's
    /// event time on the [`Instant`] clock), if the source knows.
    fn event_time(&self) -> Option<Instant> {
        None
    }
}

/// How long a tablet sample stays usable for matching (by when it was read, not by its event
/// time).
pub const MAX_AGE: Duration = Duration::from_millis(150);
/// Two positions this close (physical pixels) are the same event's: GPUI's and the side
/// channel's copies of one position differ only by float rounding.
pub const EXACT: f32 = 0.02;
/// How many recent samples are kept.
pub const KEEP: usize = 64;

/// A hardware sample at a window position in physical pixels, from the top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabletSample {
    /// Horizontal position in the window.
    pub x: f32,
    /// Vertical position in the window.
    pub y: f32,
    /// The pen state.
    pub pen: PenSample,
    /// When it was read (for its age).
    pub at: Instant,
    /// When the event happened, on the [`Instant`] clock ([`EventClock`]), if the platform
    /// says.
    pub time: Option<Instant>,
}

/// Keeps `sample`, dropping the oldest beyond [`KEEP`].
pub fn push_sample(samples: &mut VecDeque<TabletSample>, sample: TabletSample) {
    if samples.len() >= KEEP {
        samples.pop_front();
    }
    samples.push_back(sample);
}

/// The sample for a GPUI pointer event at `pos` (logical pixels, `scale` the window's scale
/// factor) among `samples` (oldest first), younger than [`MAX_AGE`] and within `2 + 2·scale`
/// physical pixels: the oldest one at the exact position ([`EXACT`]), else the nearest (the
/// oldest of equals). With `newest`, the newest exact one instead (else the nearest, the newest
/// of equals): a button press comes after the motion that brought the pen there, and a pen
/// resting on one spot sends several samples there. The sample and every sample before it are
/// removed: they belong to this event or to earlier ones.
pub fn match_sample(
    samples: &mut VecDeque<TabletSample>,
    pos: (f32, f32),
    scale: f32,
    now: Instant,
    newest: bool,
) -> Option<TabletSample> {
    let (px, py) = (pos.0 * scale, pos.1 * scale);
    let tolerance = 2.0 + 2.0 * scale;
    let mut best: Option<(usize, f32)> = None;
    for (i, s) in samples.iter().enumerate() {
        if now.saturating_duration_since(s.at) > MAX_AGE {
            continue;
        }
        let (dx, dy) = ((s.x - px).abs(), (s.y - py).abs());
        if dx > tolerance || dy > tolerance {
            continue;
        }
        let d = dx.hypot(dy);
        let better = match best {
            None => true,
            Some((_, b)) if newest => d <= EXACT || (b > EXACT && d <= b),
            Some((_, b)) => b > EXACT && d < b,
        };
        if better {
            best = Some((i, d));
        }
    }
    let (i, _) = best?;
    let sample = samples.get(i).copied();
    samples.drain(..=i);
    sample
}

/// The recent hardware samples of a source and their pairing with pointer events
/// ([`match_sample`]).
#[derive(Debug, Clone, Default)]
pub struct SampleQueue {
    samples: VecDeque<TabletSample>,
    /// A stroke just started: the next pointer event is the press.
    press: bool,
    /// The event time of the sample [`Self::take`] returned last.
    time: Option<Instant>,
}

impl SampleQueue {
    /// Keeps `sample` (bounded by [`KEEP`]).
    pub fn push(&mut self, sample: TabletSample) {
        push_sample(&mut self.samples, sample);
    }

    /// Forgets every sample.
    pub fn clear(&mut self) {
        self.samples.clear();
        self.time = None;
    }

    /// A stroke starts: the next [`Self::take`] is for the button press.
    pub fn begin_stroke(&mut self) {
        self.press = true;
    }

    /// The sample for a pointer event at `pos`, removed with the ones before it.
    pub fn take(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<TabletSample> {
        let newest = std::mem::take(&mut self.press);
        let sample = match_sample(&mut self.samples, pos, scale, now, newest);
        self.time = sample.and_then(|s| s.time);
        sample
    }

    /// The event time of the sample [`Self::take`] returned last.
    pub fn event_time(&self) -> Option<Instant> {
        self.time
    }

    /// How many samples are waiting.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Whether no sample is waiting.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

/// Maps a platform's event clock (seconds; `XInput2` server milliseconds, `NSEvent`
/// timestamps) onto [`Instant`], keeping the intervals between events exact.
///
/// The first event is taken to have happened when it was read; an event that would then land
/// after the moment it was read moves the mapping back (it cannot have happened in the future),
/// so the mapping settles on the shortest delivery delay. An event more than a second before it
/// was read means the clocks parted (a wrapped server clock, a suspended machine): the mapping
/// starts over.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventClock {
    anchor: Option<(Instant, f64)>,
}

/// The longest believable delay between an event and its reading.
const MAX_DELAY: Duration = Duration::from_secs(1);

impl EventClock {
    /// The [`Instant`] of an event stamped `secs` on the platform's clock and read at `now`.
    pub fn at(&mut self, secs: f64, now: Instant) -> Instant {
        if !secs.is_finite() {
            return now;
        }
        if let Some((instant, base)) = self.anchor {
            let d = secs - base;
            let t = if d >= 0.0 {
                Duration::try_from_secs_f64(d)
                    .ok()
                    .and_then(|d| instant.checked_add(d))
            } else {
                Duration::try_from_secs_f64(-d)
                    .ok()
                    .and_then(|d| instant.checked_sub(d))
            };
            if let Some(t) = t
                && t <= now
                && now.saturating_duration_since(t) <= MAX_DELAY
            {
                return t;
            }
        }
        self.anchor = Some((now, secs));
        now
    }
}

/// A tool change asked for by the pen's eraser end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolChange {
    /// The eraser end came near the tablet: take the eraser.
    Eraser,
    /// It left: go back to `tool`, with `last_brush` as the brush B returns to.
    Restore {
        /// The tool in the hand before.
        tool: Tool,
        /// The editor's last brush before.
        last_brush: BrushKind,
    },
}

impl ToolChange {
    /// Applies the change to the editor.
    pub fn apply(self, editor: &mut Editor) {
        match self {
            Self::Eraser => editor.set_tool(Tool::Brush(BrushKind::Eraser)),
            Self::Restore { tool, last_brush } => {
                // `set_tool` records a brush as the last one; choosing `last_brush` first
                // restores it when `tool` is the eyedropper.
                editor.set_tool(Tool::Brush(last_brush));
                editor.set_tool(tool);
            }
        }
    }
}

/// Switches to the eraser while the pen's eraser end is near the tablet, and back afterwards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EraserSwitch {
    saved: Option<(Tool, BrushKind)>,
}

impl EraserSwitch {
    /// The change for the eraser end being near (`eraser_near`) while the editor has `tool`
    /// and `last_brush`. Going back happens only if the eraser is still in the hand: a tool the
    /// user chose meanwhile is kept.
    pub fn update(
        &mut self,
        eraser_near: bool,
        tool: Tool,
        last_brush: BrushKind,
    ) -> Option<ToolChange> {
        let eraser = Tool::Brush(BrushKind::Eraser);
        match (eraser_near, self.saved) {
            (true, None) => {
                self.saved = Some((tool, last_brush));
                (tool != eraser).then_some(ToolChange::Eraser)
            }
            (false, Some((before, last_brush))) => {
                self.saved = None;
                (tool == eraser && before != eraser).then_some(ToolChange::Restore {
                    tool: before,
                    last_brush,
                })
            }
            _ => None,
        }
    }

    /// Whether the eraser end is in charge (the tool before it is saved).
    pub fn active(&self) -> bool {
        self.saved.is_some()
    }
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

/// What [`PenInput`] knows about the stroke being drawn.
#[derive(Debug, Clone, Copy, Default)]
struct StrokeInput {
    /// Pointer events sampled since the stroke started (the press is the first).
    events: u32,
    /// The last hardware pen state of the stroke.
    held: Option<PenSample>,
    /// The hardware pen state before it.
    before: Option<PenSample>,
    /// What a pointer event without a hardware sample got (the run of misses keeps it).
    fill: Option<PenSample>,
    /// The hardware pressure of the press, `None` when the press was simulated.
    press: Option<f32>,
    /// Whether a hardware sample with pressure arrived.
    contact: bool,
    /// The event time of the last sample.
    time: Option<Instant>,
    /// A better pressure for the stroke's first point (see [`PenInput::take_first_pressure`]).
    first: Option<PenSample>,
}

/// How many pointer events after the press may still correct its pressure.
const FIRST_CONTACT_EVENTS: u32 = 2;

/// The pressure the editor uses: the hardware source when it has a sample (holding the last
/// one through a missed match), the speed-based simulation for strokes without any.
pub struct PenInput {
    hardware: Option<Box<dyn PressureSource>>,
    simulated: VelocityPressure,
    last_hardware: bool,
    eraser: EraserSwitch,
    stroke: StrokeInput,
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
            eraser: EraserSwitch::default(),
            stroke: StrokeInput::default(),
            unavailable: None,
        }
    }

    /// Speed-simulated pressure, with the reason there is no hardware source.
    fn unavailable(why: String) -> Self {
        Self {
            unavailable: Some(why),
            ..Self::simulated()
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
    /// side channel on X11, the `NSEvent` monitor on macOS. Never fails: without it, pressure
    /// is simulated.
    pub fn for_window(window: &gpui::Window) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        // `gpui::Window::window_handle` (inherent) is GPUI's own handle; the raw one is the
        // trait method.
        match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xcb(h)) => Self::for_x11_window(h.window.get()),
            Ok(RawWindowHandle::Xlib(h)) => match u32::try_from(h.window) {
                Ok(id) => Self::for_x11_window(id),
                Err(_) => Self::unavailable("not an X11 window id".to_owned()),
            },
            Ok(RawWindowHandle::AppKit(h)) => Self::for_appkit_view(h.ns_view),
            Ok(_) | Err(_) => Self::unavailable("not an X11 or macOS window".to_owned()),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn for_x11_window(id: u32) -> Self {
        match x11::XInputPressure::connect(id) {
            Ok(source) => Self::with_hardware(Box::new(source)),
            Err(why) => {
                tracing::info!(reason = %why, "ui.imagination.xinputUnavailable");
                Self::unavailable(why)
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn for_x11_window(_id: u32) -> Self {
        Self::simulated()
    }

    #[cfg(target_os = "macos")]
    fn for_appkit_view(ns_view: std::ptr::NonNull<std::ffi::c_void>) -> Self {
        match macos::AppKitPressure::install(ns_view) {
            Ok(source) => Self::with_hardware(Box::new(source)),
            Err(why) => {
                tracing::info!(reason = %why, "ui.imagination.appkitUnavailable");
                Self::unavailable(why)
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn for_appkit_view(_ns_view: std::ptr::NonNull<std::ffi::c_void>) -> Self {
        Self::simulated()
    }

    /// Takes the eraser while the pen's eraser end is near the tablet and gives the previous
    /// tool back when it leaves (see [`EraserSwitch`]). Returns whether the tool changed.
    /// Called on pointer events outside a stroke.
    pub fn sync_eraser_end(&mut self, editor: &mut Editor) -> bool {
        let near = self
            .hardware
            .as_ref()
            .is_some_and(|h| h.has_tablet() && h.eraser_end());
        match self.eraser.update(near, editor.tool(), editor.last_brush()) {
            Some(change) => {
                change.apply(editor);
                true
            }
            None => false,
        }
    }

    /// A stroke starts.
    pub fn begin_stroke(&mut self, pos: (f32, f32), now: Instant) {
        self.stroke = StrokeInput::default();
        self.simulated.begin_stroke(pos, now);
        if let Some(h) = self.hardware.as_mut() {
            h.begin_stroke(pos, now);
        }
    }

    /// The pen state for a pointer event (the first after [`Self::begin_stroke`] is the
    /// press). Once the stroke has had a hardware sample, an event without one keeps the last
    /// hardware state; a stroke without any is simulated from speed.
    pub fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> PenSample {
        let event = self.stroke.events;
        self.stroke.events = event.saturating_add(1);
        let hardware = self
            .hardware
            .as_mut()
            .filter(|h| h.has_tablet())
            .and_then(|h| h.sample(pos, scale, now).map(|s| (s, h.event_time())));
        let time = hardware.and_then(|(_, t)| t);
        self.stroke.time = time;
        let simulated = self.simulated.sample(pos, scale, time.unwrap_or(now));
        if let Some((s, _)) = hardware {
            self.last_hardware = true;
            let st = &mut self.stroke;
            if event == 0 {
                st.press = Some(s.pressure);
            } else if event <= FIRST_CONTACT_EVENTS
                && !st.contact
                && s.pressure > 0.0
                && st.press.is_none_or(|p| p < s.pressure)
            {
                st.first = Some(s);
            }
            st.contact |= s.pressure > 0.0;
            st.before = st.held.replace(s);
            st.fill = None;
            return s;
        }
        if let Some(held) = self.stroke.held {
            self.last_hardware = true;
            let st = &mut self.stroke;
            // The pressure goes on as it went over the last two samples (one step; a longer run
            // of misses keeps it).
            let fill = *st.fill.get_or_insert_with(|| PenSample {
                pressure: st.before.map_or(held.pressure, |b| {
                    (2.0 * held.pressure - b.pressure).clamp(0.0, 1.0)
                }),
                tilt: held.tilt,
            });
            return fill;
        }
        self.last_hardware = false;
        simulated.unwrap_or(PenSample {
            pressure: 1.0,
            tilt: None,
        })
    }

    /// When the event of the last [`Self::sample`] happened, if the hardware source knows (the
    /// editor's stroke timing; `None` means use the time it was handled).
    pub fn event_time(&self) -> Option<Instant> {
        self.stroke.time
    }

    /// The pen state the stroke's first point should have had, once: the first hardware
    /// sample with pressure, when it arrives within two events of the press and the press had
    /// none (it matched a hovering sample, or no sample and was simulated) or less.
    pub fn take_first_pressure(&mut self) -> Option<PenSample> {
        self.stroke.first.take()
    }

    /// What the status line says about pressure.
    pub fn status(&self) -> String {
        match (&self.hardware, self.last_hardware) {
            (Some(h), _) if !h.has_tablet() => {
                format!("Pen pressure: {}; simulated from speed", h.label())
            }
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

    fn tablet_sample(x: f32, y: f32, pressure: f32, at: Instant) -> TabletSample {
        TabletSample {
            x,
            y,
            pen: PenSample {
                pressure,
                tilt: None,
            },
            at,
            time: Some(at),
        }
    }

    #[test]
    fn matching_uses_position_scale_and_age() {
        let now = Instant::now();
        let mut q = VecDeque::new();
        q.push_back(tablet_sample(
            200.0,
            100.0,
            0.3,
            now - Duration::from_millis(400),
        ));
        q.push_back(tablet_sample(
            200.0,
            100.0,
            0.6,
            now - Duration::from_millis(20),
        ));
        q.push_back(tablet_sample(500.0, 500.0, 0.9, now));
        // Too far away: nothing taken, nothing dropped.
        assert_eq!(match_sample(&mut q, (150.0, 50.0), 2.0, now, false), None);
        assert_eq!(q.len(), 3);
        // A scale of 2: the GPUI position (100, 50) is the physical (200, 100). The stale
        // sample is skipped (and dropped with the match).
        let s = match_sample(&mut q, (100.0, 50.0), 2.0, now, false).unwrap();
        assert_eq!(s.pen.pressure, 0.6);
        assert_eq!(q.len(), 1);
        // Used up.
        assert_eq!(match_sample(&mut q, (100.0, 50.0), 2.0, now, false), None);
        // Only a stale sample is near.
        let mut q = VecDeque::from([tablet_sample(
            200.0,
            100.0,
            0.3,
            now - Duration::from_millis(400),
        )]);
        assert_eq!(match_sample(&mut q, (100.0, 50.0), 2.0, now, false), None);
    }

    #[test]
    fn slow_writing_pairs_each_event_with_its_own_sample() {
        // Slow writing: a frame's worth of samples 0.3 px apart are queued (all within the
        // tolerance) before GPUI's events for them are handled. Each event gets the pressure of
        // its own sample, not the newest nearby.
        let now = Instant::now();
        let mut q = SampleQueue::default();
        let xs: Vec<f32> = (0..8).map(|i| 300.0 + 0.3 * i as f32).collect();
        for (i, x) in xs.iter().enumerate() {
            q.push(tablet_sample(*x, 80.0, 0.2 + 0.05 * i as f32, now));
        }
        for (i, x) in xs.iter().enumerate() {
            let s = q.take((*x, 80.0), 1.0, now).unwrap();
            assert!(
                (s.pen.pressure - (0.2 + 0.05 * i as f32)).abs() < 1e-6,
                "{i}"
            );
        }
        assert!(q.is_empty());
    }

    #[test]
    fn a_missing_exact_sample_takes_the_nearest_and_the_press_the_newest() {
        let now = Instant::now();
        let mut q = SampleQueue::default();
        // Hovering, then the pen rests on one spot while its pressure rises.
        q.push(tablet_sample(98.0, 50.0, 0.0, now));
        q.push(tablet_sample(100.0, 50.0, 0.0, now));
        q.push(tablet_sample(100.0, 50.0, 0.04, now));
        q.push(tablet_sample(100.0, 50.0, 0.08, now));
        // The press takes the newest sample at its position and drops the hover.
        q.begin_stroke();
        assert_eq!(q.take((100.0, 50.0), 1.0, now).unwrap().pen.pressure, 0.08);
        assert!(q.is_empty());
        // Later events: no sample at 101, so the nearest (the oldest of equals).
        q.push(tablet_sample(100.5, 50.0, 0.3, now));
        q.push(tablet_sample(101.5, 50.0, 0.4, now));
        q.push(tablet_sample(102.0, 50.0, 0.5, now));
        assert_eq!(q.take((101.0, 50.0), 1.0, now).unwrap().pen.pressure, 0.3);
        assert_eq!(q.take((102.0, 50.0), 1.0, now).unwrap().pen.pressure, 0.5);
        assert!(q.is_empty());
        assert_eq!(q.event_time(), Some(now));
    }

    #[test]
    fn the_event_clock_keeps_intervals_and_never_runs_ahead() {
        let t0 = Instant::now();
        let mut c = EventClock::default();
        // The first event: read 3 ms after it happened, but nothing tells yet.
        assert_eq!(c.at(10.000, t0), t0);
        // A burst read at once keeps the 5 ms intervals.
        let read = t0 + Duration::from_millis(12);
        let a = c.at(10.005, read);
        let b = c.at(10.010, read);
        assert_eq!(b.duration_since(a), Duration::from_millis(5));
        assert_eq!(a.duration_since(t0), Duration::from_millis(5));
        // An event that would land after its reading moves the mapping back.
        let read = t0 + Duration::from_millis(14);
        assert_eq!(c.at(10.020, read), read);
        let next = c.at(10.025, read + Duration::from_millis(9));
        assert_eq!(next, read + Duration::from_millis(5));
        // A wrapped clock (far in the past) starts over.
        let late = read + Duration::from_millis(30);
        assert_eq!(c.at(0.001, late), late);
        assert_eq!(c.at(f64::NAN, late), late);
    }

    /// A source that answers from a script, one entry per pointer event.
    struct Script(VecDeque<Option<f32>>);
    impl PressureSource for Script {
        fn label(&self) -> String {
            "Script".to_owned()
        }
        fn is_hardware(&self) -> bool {
            true
        }
        fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {}
        fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
            self.0.pop_front().flatten().map(|pressure| PenSample {
                pressure,
                tilt: None,
            })
        }
    }

    #[test]
    fn a_missed_sample_mid_stroke_keeps_the_pen_pressure() {
        let t0 = Instant::now();
        let script = [0.40, 0.42, 0.44, 0.46, 0.48, 0.50, 0.52, 0.54];
        let mut events: VecDeque<Option<f32>> = script.iter().copied().map(Some).collect();
        events[4] = None;
        let mut input = PenInput::with_hardware(Box::new(Script(events)));
        input.begin_stroke((0.0, 0.0), t0);
        let got: Vec<f32> = (0..script.len())
            .map(|i| {
                let at = t0 + Duration::from_millis(5 * i as u64);
                input.sample((i as f32 * 3.0, 0.0), 1.0, at).pressure
            })
            .collect();
        assert!(input.last_was_hardware());
        for i in 1..got.len() - 1 {
            for j in [i - 1, i + 1] {
                let jump = (got[i] - got[j]).abs() / got[j];
                assert!(jump <= 0.05, "event {i}: {} next to {}", got[i], got[j]);
            }
        }
        assert!((got[4] - 0.48).abs() < 1e-6, "{}", got[4]);
        // A stroke without any hardware sample is simulated.
        let mut input = PenInput::with_hardware(Box::new(Script(VecDeque::new())));
        input.begin_stroke((0.0, 0.0), t0);
        let s = input.sample((5.0, 0.0), 1.0, t0 + Duration::from_millis(5));
        assert!(!input.last_was_hardware());
        assert!(s.pressure > 0.0);
    }

    #[test]
    fn the_first_contact_corrects_a_press_without_pressure() {
        let t0 = Instant::now();
        let run = |events: Vec<Option<f32>>| {
            let mut input = PenInput::with_hardware(Box::new(Script(events.into())));
            input.begin_stroke((0.0, 0.0), t0);
            (0..4u64)
                .map(|i| {
                    input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
                    input.take_first_pressure().map(|p| p.pressure)
                })
                .collect::<Vec<_>>()
        };
        // The press matched a hovering sample: the first sample with pressure corrects it.
        assert_eq!(
            run(vec![Some(0.0), Some(0.3), Some(0.4), Some(0.5)]),
            [None, Some(0.3), None, None]
        );
        // The press had no sample at all (simulated).
        assert_eq!(
            run(vec![None, None, Some(0.2), Some(0.5)]),
            [None, None, Some(0.2), None]
        );
        // Too late, or the press already had more.
        assert_eq!(
            run(vec![Some(0.0), Some(0.0), Some(0.0), Some(0.5)]),
            [None; 4]
        );
        assert_eq!(
            run(vec![Some(0.6), Some(0.3), Some(0.4), Some(0.5)]),
            [None; 4]
        );
    }

    #[test]
    fn the_sample_buffer_is_bounded() {
        let now = Instant::now();
        let mut q = VecDeque::new();
        for i in 0..(KEEP + 10) {
            push_sample(&mut q, tablet_sample(i as f32, 0.0, 0.5, now));
        }
        assert_eq!(q.len(), KEEP);
        assert_eq!(q.front().unwrap().x, 10.0);
    }

    /// A source with a tablet that can come and go, and an eraser end.
    struct Pen {
        near: bool,
        eraser: bool,
    }
    impl PressureSource for Pen {
        fn label(&self) -> String {
            "Pen".to_owned()
        }
        fn is_hardware(&self) -> bool {
            true
        }
        fn has_tablet(&self) -> bool {
            self.near
        }
        fn eraser_end(&self) -> bool {
            self.eraser
        }
        fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {}
        fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
            Some(PenSample {
                pressure: 0.25,
                tilt: None,
            })
        }
    }

    #[test]
    fn without_a_tablet_pressure_is_simulated_and_the_status_says_so() {
        let t0 = Instant::now();
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: false,
            eraser: false,
        }));
        input.begin_stroke((0.0, 0.0), t0);
        let s = input.sample((1.0, 0.0), 1.0, t0 + Duration::from_millis(8));
        assert!(!input.last_was_hardware());
        assert_ne!(s.pressure, 0.25);
        assert_eq!(input.status(), "Pen pressure: Pen; simulated from speed");
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        assert_eq!(input.sample((1.0, 0.0), 1.0, t0).pressure, 0.25);
        assert_eq!(input.status(), "Pen pressure: Pen");
    }

    #[test]
    fn the_eraser_end_takes_the_eraser_and_gives_the_tool_back() {
        let eraser = Tool::Brush(BrushKind::Eraser);
        let marker = Tool::Brush(BrushKind::Marker);
        let mut s = EraserSwitch::default();
        // Nothing near: nothing changes.
        assert_eq!(s.update(false, marker, BrushKind::Marker), None);
        // The eraser end comes near: the eraser, once.
        assert_eq!(
            s.update(true, marker, BrushKind::Marker),
            Some(ToolChange::Eraser)
        );
        assert!(s.active());
        assert_eq!(s.update(true, eraser, BrushKind::Eraser), None);
        // It leaves: the marker comes back.
        assert_eq!(
            s.update(false, eraser, BrushKind::Eraser),
            Some(ToolChange::Restore {
                tool: marker,
                last_brush: BrushKind::Marker
            })
        );
        assert!(!s.active());
        assert_eq!(s.update(false, marker, BrushKind::Marker), None);
        // A tool chosen while the eraser end was near is kept.
        s.update(true, marker, BrushKind::Marker);
        assert_eq!(s.update(false, Tool::Eyedropper, BrushKind::Eraser), None);
        // The eraser already in the hand: nothing to switch, nothing to restore.
        assert_eq!(s.update(true, eraser, BrushKind::Eraser), None);
        assert_eq!(s.update(false, eraser, BrushKind::Eraser), None);
    }

    #[test]
    fn switching_the_editor_restores_the_tool_and_the_last_brush() {
        use crate::model::Notebook;
        let mut editor = Editor::new(Notebook::new(64, 64), (100.0, 100.0));
        editor.set_tool(Tool::Brush(BrushKind::Pencil));
        editor.set_tool(Tool::Eyedropper);
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: true,
        }));
        assert!(input.sync_eraser_end(&mut editor));
        assert_eq!(editor.tool(), Tool::Brush(BrushKind::Eraser));
        assert!(!input.sync_eraser_end(&mut editor));
        // The pen is turned round: its tip comes near.
        input.hardware = Some(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        assert!(input.sync_eraser_end(&mut editor));
        assert_eq!(editor.tool(), Tool::Eyedropper);
        assert_eq!(editor.last_brush(), BrushKind::Pencil);
        // Without hardware the switch never fires.
        let mut plain = PenInput::simulated();
        assert!(!plain.sync_eraser_end(&mut editor));
        assert_eq!(editor.tool(), Tool::Eyedropper);
    }
}

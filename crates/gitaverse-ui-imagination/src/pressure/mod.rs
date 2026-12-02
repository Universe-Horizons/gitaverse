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
//!   conversion is the pure [`appkit`] module. The pressure is the tablet point's own, which
//!   macOS keeps in 16 bits, not the 8 bits `NSEvent` gives for a pen's mouse events, as long
//!   as the two are the same press (at most one 8-bit step apart); a sample whose two
//!   pressures disagree keeps `NSEvent`'s and is counted. The pen's eraser end takes the
//!   eraser while it is near the tablet ([`EraserSwitch`]).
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
//!
//! A pointer event at the same position as the one before (GPUI replays the last drag while
//! the pen rests) takes the newest sample instead, so a pen pressing harder in place reaches
//! the stroke. A press that matched a hovering sample (pressure 0) is unknown, and the first
//! sample with pressure within [`FIRST_CONTACT_EVENTS`] events or [`FIRST_CONTACT_TIME`] of
//! it corrects the stroke's first points (both windows, here and in the editor, are measured on
//! the events' own times). Only a sample with pressure is held for the misses after it: until
//! the first contact they are simulated, and a pen-up at 0 is not held. [`diag`] keeps what
//! each stroke got (hardware, held or simulated pressure, and whether the pen's pressures came
//! in fine steps or only in 256) for the Pen popover, and the optional pen trace.
//!
//! [`PenInput`] also measures how the hand presses: when a stroke ends, the body of its own pen
//! pressures (never simulated or held ones) is added to a [`HandPressures`] kept for as long
//! as the input lives, which the Pen popover's "Fit to my hand" turns into a pressure curve
//! ([`PenInput::hand`]). Only strokes that show how the hand presses to draw are measured:
//! not an eraser's ([`PenInput::begin_brush_stroke`]), not one of the pen's eraser end, and
//! not one the editor refused or dropped ([`PenInput::cancel_stroke`]).

pub mod appkit;
pub mod diag;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub mod x11;
pub mod xi2;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::editor::{Editor, Tool};
use crate::feel::HandPressures;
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
    /// Whether a tablet has been seen since this source started, even if no pen is near now
    /// (the Pen popover's hints stay when it is opened with a mouse). By default
    /// [`Self::has_tablet`].
    fn tablet_seen(&self) -> bool {
        self.has_tablet()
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
    /// Drains whatever the source has read and returns the newest hardware sample, whatever
    /// the pointer is doing (the Pen popover's test strip). Samples drained here stay
    /// available for matching pointer events.
    fn live(&mut self, _now: Instant) -> Option<diag::LiveSample> {
        None
    }
    /// What the source knows about itself (event tally, ranges, stray mouse events).
    fn diag(&self) -> diag::SourceDiag {
        diag::SourceDiag::default()
    }
    /// How the last [`Self::sample`] that returned a sample found it (the pen trace); `None`
    /// when the source does not say.
    fn last_match(&self) -> Option<diag::TraceMatch> {
        None
    }
    /// The stroke ended (the pen lifted, or the stroke was handed over to a navigation drag).
    fn end_stroke(&mut self) {}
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
    match_sample_with_distance(samples, pos, scale, now, newest).map(|(s, _)| s)
}

/// [`match_sample`], with the distance (physical pixels) between the event and its sample.
fn match_sample_with_distance(
    samples: &mut VecDeque<TabletSample>,
    pos: (f32, f32),
    scale: f32,
    now: Instant,
    newest: bool,
) -> Option<(TabletSample, f32)> {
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
    let (i, d) = best?;
    let sample = samples.get(i).copied();
    samples.drain(..=i);
    sample.map(|s| (s, d))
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
    /// The position of the last [`Self::take`] (a replay comes at the same one).
    last_pos: Option<(f32, f32)>,
    /// The sample pushed last, used or not (the live pressure).
    latest: Option<TabletSample>,
    /// How the last [`Self::take`] that found a sample found it.
    matched: Option<diag::TraceMatch>,
}

impl SampleQueue {
    /// Keeps `sample` (bounded by [`KEEP`]).
    pub fn push(&mut self, sample: TabletSample) {
        self.latest = Some(sample);
        push_sample(&mut self.samples, sample);
    }

    /// Forgets every sample.
    pub fn clear(&mut self) {
        self.samples.clear();
        self.time = None;
        self.latest = None;
    }

    /// A stroke starts: the next [`Self::take`] is for the button press.
    pub fn begin_stroke(&mut self) {
        self.press = true;
        self.last_pos = None;
    }

    /// The sample for a pointer event at `pos`, removed with the ones before it. The press,
    /// and an event at the same position as the one before (GPUI replaying the last drag while
    /// the pen rests), take the newest sample there; any other event the oldest.
    pub fn take(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<TabletSample> {
        let replay = self.last_pos == Some(pos);
        self.last_pos = Some(pos);
        let newest = std::mem::take(&mut self.press) || replay;
        let found = match_sample_with_distance(&mut self.samples, pos, scale, now, newest);
        if let Some((_, d)) = found {
            self.matched = Some(if d <= EXACT {
                diag::TraceMatch::Hit
            } else {
                diag::TraceMatch::Nearest
            });
        }
        let sample = found.map(|(s, _)| s);
        self.time = sample.and_then(|s| s.time);
        sample
    }

    /// The sample pushed last, whether or not a pointer event took it (`None` after
    /// [`Self::clear`]).
    pub fn latest(&self) -> Option<TabletSample> {
        self.latest
    }

    /// How the last [`Self::take`] that found a sample found it.
    pub fn last_match(&self) -> Option<diag::TraceMatch> {
        self.matched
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
    /// The last hardware pen state of the stroke with pressure (what an event without a
    /// sample gets; before the first contact such an event is simulated).
    held: Option<PenSample>,
    /// The hardware pressure of the press, `None` when it is unknown: the press was simulated
    /// or matched a sample without pressure (a hovering pen).
    press: Option<f32>,
    /// When the stroke started: the press's event time when the source knows it, else when it
    /// was handled (the editor's stroke start).
    press_at: Option<Instant>,
    /// The position of the last pointer event (a replay comes at the same one).
    last_pos: Option<(f32, f32)>,
    /// Whether a hardware sample with pressure arrived.
    contact: bool,
    /// The event time of the last sample.
    time: Option<Instant>,
    /// A better pressure for the stroke's first point (see [`PenInput::take_first_pressure`]).
    first: Option<PenSample>,
}

/// How many pointer events after the press may still correct its pressure (or longer, within
/// [`FIRST_CONTACT_TIME`]).
pub const FIRST_CONTACT_EVENTS: u32 = 4;
/// How long after the press the first sample with pressure may still correct it (or later, up
/// to [`FIRST_CONTACT_EVENTS`] events).
pub const FIRST_CONTACT_TIME: Duration = Duration::from_millis(40);

/// Why there is no pen pressure in a Wayland session (GPUI does not forward `wl_tablet_v2`).
pub const WAYLAND: &str = "Wayland session: pen pressure needs an X11 session";

/// The most pen pressures of one stroke kept for [`PenInput::hand`]: ten minutes of a pen that
/// sends 200 samples a second. A longer stroke is measured on what came before that.
pub const HAND_STROKE_CAP: usize = 120_000;

/// The pressure the editor uses: the hardware source when it has a sample (holding the last
/// one through a missed match), the speed-based simulation for strokes without any.
pub struct PenInput {
    hardware: Option<Box<dyn PressureSource>>,
    simulated: VelocityPressure,
    last_hardware: bool,
    eraser: EraserSwitch,
    stroke: StrokeInput,
    stats: diag::StrokeStats,
    /// The pen's own pressures of the stroke being drawn, in the order they came (before the
    /// curve): what a hardware sample gave with pressure, at most [`HAND_STROKE_CAP`] of them.
    /// Kept only while the stroke is [`Self::measured`].
    pressures: Vec<f32>,
    /// Whether the stroke being drawn shows how the hand presses to draw: its brush is not
    /// the eraser, and the pen's eraser end was not the one near when it began.
    measured: bool,
    /// How the hand presses: the bodies of the measured strokes that ended since this input
    /// was made.
    hand: HandPressures,
    /// Between [`Self::begin_stroke`] and [`Self::end_stroke`].
    in_stroke: bool,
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
            stats: diag::StrokeStats::default(),
            pressures: Vec::new(),
            measured: false,
            hand: HandPressures::new(),
            in_stroke: false,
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
            Ok(RawWindowHandle::Wayland(_)) => Self::unavailable(WAYLAND.to_owned()),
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
    /// Called on pointer events outside a stroke. A pen stroke the editor is no longer drawing
    /// (it refused it, or dropped it: Escape, undo, a page turn) ends here, so the source does
    /// not keep the pen near for plain mouse events. It ends as a cancelled stroke
    /// ([`Self::cancel_stroke`]): the editor keeps a stroke only when the pen's ends with it.
    pub fn sync_eraser_end(&mut self, editor: &mut Editor) -> bool {
        if self.in_stroke && !editor.is_drawing() {
            self.cancel_stroke();
        }
        let near = self.eraser_end_near();
        match self.eraser.update(near, editor.tool(), editor.last_brush()) {
            Some(change) => {
                change.apply(editor);
                true
            }
            None => false,
        }
    }

    /// Whether the pen's eraser end is the one near the tablet.
    fn eraser_end_near(&self) -> bool {
        self.hardware
            .as_ref()
            .is_some_and(|h| h.has_tablet() && h.eraser_end())
    }

    /// A stroke starts, drawn with a brush that leaves a mark (any but the eraser: see
    /// [`Self::begin_brush_stroke`], which is the call for a caller that knows the brush).
    pub fn begin_stroke(&mut self, pos: (f32, f32), now: Instant) {
        self.begin(pos, now, true);
    }

    /// A stroke of `brush` starts.
    ///
    /// The brush says whether the stroke shows how the hand presses to draw, which is what
    /// [`Self::hand`] measures: a stroke of the eraser does not (a hand presses differently
    /// to rub something out), so it is not measured. Neither is any stroke begun while the
    /// pen's eraser end is the one near the tablet, whatever the brush: that end is another
    /// sensor than the tip. Everything else about the stroke is the same.
    pub fn begin_brush_stroke(&mut self, brush: BrushKind, pos: (f32, f32), now: Instant) {
        self.begin(pos, now, brush != BrushKind::Eraser);
    }

    /// A stroke starts; `draws` is whether its brush leaves a mark (not the eraser).
    fn begin(&mut self, pos: (f32, f32), now: Instant, draws: bool) {
        self.stroke = StrokeInput {
            press_at: Some(now),
            ..StrokeInput::default()
        };
        self.stats = diag::StrokeStats {
            pen_near: self.has_hardware(),
            ..diag::StrokeStats::default()
        };
        self.pressures.clear();
        self.measured = draws && !self.eraser_end_near();
        self.in_stroke = true;
        self.simulated.begin_stroke(pos, now);
        if let Some(h) = self.hardware.as_mut() {
            h.begin_stroke(pos, now);
        }
    }

    /// The stroke ended and is kept: the pen lifted (the editor's `end_stroke`). The body of
    /// the stroke's own pen pressures is added to [`Self::hand`] when the stroke is one that
    /// measures the hand ([`Self::begin_brush_stroke`]; once: ending a stroke again adds
    /// nothing), and the pen trace is written out.
    pub fn end_stroke(&mut self) {
        self.in_stroke = false;
        if self.measured {
            self.hand.add_stroke(&self.pressures);
        }
        self.measured = false;
        self.pressures.clear();
        if let Some(h) = self.hardware.as_mut() {
            h.end_stroke();
        }
        diag::flush_trace();
    }

    /// The stroke ended without being kept: the editor refused it (a hidden or locked layer)
    /// or dropped it (Escape). It ends as [`Self::end_stroke`] ends it, but adds nothing to
    /// [`Self::hand`]: a stroke that is not in the drawing does not say how the hand draws.
    pub fn cancel_stroke(&mut self) {
        self.measured = false;
        self.end_stroke();
    }

    /// The pen state for a pointer event (the first after [`Self::begin_stroke`] is the
    /// press). Once the stroke has had a hardware sample, an event without one keeps the last
    /// hardware state; a stroke without any is simulated from speed. Each event is counted in
    /// [`Self::stroke_stats`] and traced ([`diag::trace`]).
    pub fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> PenSample {
        let event = self.stroke.events;
        self.stroke.events = event.saturating_add(1);
        let replay = self.stroke.last_pos == Some(pos);
        self.stroke.last_pos = Some(pos);
        let hardware = self
            .hardware
            .as_mut()
            .filter(|h| h.has_tablet())
            .and_then(|h| {
                h.sample(pos, scale, now)
                    .map(|s| (s, h.event_time(), h.last_match()))
            });
        let time = hardware.and_then(|(_, t, _)| t);
        self.stroke.time = time;
        // The event's time as the editor gets it (its stroke times), so the first-contact
        // window here and the editor's first-segment hold run on the same clock.
        let when = time.unwrap_or(now);
        if event == 0 {
            self.stroke.press_at = Some(when);
        }
        let simulated = self.simulated.sample(pos, scale, when);
        let open = self.first_contact_open(event, when);
        let (pen, kind) = if let Some((s, _, _)) = hardware {
            self.last_hardware = true;
            let st = &mut self.stroke;
            if event == 0 {
                // A press without pressure matched a hovering sample: unknown, not zero.
                st.press = (s.pressure > 0.0).then_some(s.pressure);
            } else if open
                && !st.contact
                && s.pressure > 0.0
                && st.press.is_none_or(|p| p < s.pressure)
            {
                st.first = Some(s);
            }
            st.contact |= s.pressure > 0.0;
            // Only a sample with pressure is held: a hovering one (before the first contact)
            // or a pen-up at 0 must not become the pressure of the misses after it.
            if s.pressure > 0.0 {
                st.held = Some(s);
            }
            (s, diag::SampleKind::Hardware)
        } else if let Some(held) = self.stroke.held {
            // The last hardware state, exactly (no extrapolation: a run of misses, such as
            // GPUI's replays of a resting pen, must not drift).
            self.last_hardware = true;
            (held, diag::SampleKind::Filled)
        } else {
            self.last_hardware = false;
            let s = simulated.unwrap_or(PenSample {
                pressure: 1.0,
                tilt: None,
            });
            (s, diag::SampleKind::Simulated)
        };
        self.stats.record_at(pen.pressure, kind, when);
        // What the pen itself reported with pressure is how the hand pressed: a hovering
        // sample, a pen-up at 0, a held value and a simulated one are not. Nor is any sample
        // of a stroke that does not measure the hand (an eraser's, the eraser end's).
        if self.measured
            && kind == diag::SampleKind::Hardware
            && pen.pressure > 0.0
            && self.pressures.len() < HAND_STROKE_CAP
        {
            self.pressures.push(pen.pressure);
        }
        diag::trace(|| diag::TraceRow {
            at: now,
            source: diag::TraceSource::Gpui,
            kind: if event == 0 { "press" } else { "move" },
            subtype: if replay && event > 0 {
                "replay".to_owned()
            } else {
                String::new()
            },
            x: pos.0,
            y: pos.1,
            scale,
            pressure: hardware.map(|(s, _, _)| s.pressure),
            matched: Some(match hardware {
                Some((_, _, m)) => m.unwrap_or(diag::TraceMatch::Hit),
                None => diag::TraceMatch::Miss,
            }),
            used: Some(pen.pressure),
            tablet: None,
            nsevent: None,
        });
        pen
    }

    /// Whether a sample at pointer event `event` (0 is the press), at `when` (its event time,
    /// else when it was handled, as the editor's stroke times), may still correct the press:
    /// within [`FIRST_CONTACT_EVENTS`] events or [`FIRST_CONTACT_TIME`] of the press's time on
    /// the same basis.
    fn first_contact_open(&self, event: u32, when: Instant) -> bool {
        event <= FIRST_CONTACT_EVENTS
            || self
                .stroke
                .press_at
                .is_some_and(|at| when.saturating_duration_since(at) <= FIRST_CONTACT_TIME)
    }

    /// When the event of the last [`Self::sample`] happened, if the hardware source knows (the
    /// editor's stroke timing; `None` means use the time it was handled).
    pub fn event_time(&self) -> Option<Instant> {
        self.stroke.time
    }

    /// The pen state the stroke's first points should have had, once: the first hardware
    /// sample with pressure, when it arrives within [`FIRST_CONTACT_EVENTS`] events or
    /// [`FIRST_CONTACT_TIME`] of the press and the press had none (it matched a hovering
    /// sample, or no sample and was simulated) or less.
    pub fn take_first_pressure(&mut self) -> Option<PenSample> {
        let first = self.stroke.first.take();
        if let Some(f) = first {
            self.stats.first_corrected = Some(f.pressure);
        }
        first
    }

    /// The hardware pressure of the stroke's press: `None` when it is unknown (simulated, or
    /// a sample without pressure).
    pub fn press_pressure(&self) -> Option<f32> {
        self.stroke.press
    }

    /// What the status line says about pressure. It always starts with `Pen pressure: `, and
    /// ends with the source's event tally when it has one (`; events seen: 1520 pen, 3 mouse`).
    pub fn status(&self) -> String {
        let status = self.base_status();
        let diag = self.source_diag();
        let status = match diag.mouse_events_during_pen {
            0 => status,
            1 => format!("{status}; 1 plain mouse event during pen"),
            n => format!("{status}; {n} plain mouse events during pen"),
        };
        match tally_text(&diag.event_tally) {
            Some(tally) => format!("{status}; events seen: {tally}"),
            None => status,
        }
    }

    fn base_status(&self) -> String {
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

    /// What the current stroke's pointer events got, or the last stroke's after it ended.
    pub fn stroke_stats(&self) -> &diag::StrokeStats {
        &self.stats
    }

    /// How the hand presses, measured on the strokes that ended since this input was made (a
    /// view keeps one input for all its drawings, so that is the session): the pen's own
    /// pressures before the curve, from the body of each stroke with at least
    /// [`HAND_STROKE_MIN`](crate::feel::HAND_STROKE_MIN) of them
    /// ([`HandPressures::add_stroke`]). Pressures simulated from speed (a mouse, a trackpad) and
    /// those held through a missed sample are never counted. It lives in memory only.
    ///
    /// The strokes that count are those drawn with the pen's tip and a brush that leaves a
    /// mark, and kept: not a stroke of the eraser ([`Self::begin_brush_stroke`]), not one
    /// begun while the pen's eraser end was near, and not one the editor refused or dropped
    /// ([`Self::cancel_stroke`]). A stroke stays counted when it is undone afterwards: it was
    /// still how the hand pressed.
    pub fn hand(&self) -> &HandPressures {
        &self.hand
    }

    /// The newest hardware sample, draining the source (drained samples still pair with
    /// pointer events). `None` without a hardware source or tablet.
    pub fn live(&mut self, now: Instant) -> Option<diag::LiveSample> {
        self.hardware
            .as_mut()
            .filter(|h| h.has_tablet())
            .and_then(|h| h.live(now))
    }

    /// What the hardware source knows about itself (default without one).
    pub fn source_diag(&self) -> diag::SourceDiag {
        self.hardware.as_ref().map(|h| h.diag()).unwrap_or_default()
    }

    /// Whether a hardware source exists and a tablet is there.
    pub fn has_hardware(&self) -> bool {
        self.hardware.as_ref().is_some_and(|h| h.has_tablet())
    }

    /// Whether a hardware source exists and has seen a tablet since it started, even if no pen
    /// is near now ([`PressureSource::tablet_seen`]).
    pub fn tablet_seen(&self) -> bool {
        self.hardware.as_ref().is_some_and(|h| h.tablet_seen())
    }
}

/// The status line's name for the pen events whose two pressures were apart (macOS,
/// [`appkit::PRESSURES_APART`]): a count within the pen events, shown right after them.
const APART_LABEL: &str = "with pressures apart";

/// The status line's name for a kind of tablet event in [`diag::SourceDiag::event_tally`].
fn tally_label(kind: &'static str) -> &'static str {
    match kind {
        "point" | "motion" => "pen",
        "other window" => "for other windows",
        appkit::PRESSURES_APART => APART_LABEL,
        other => other,
    }
}

/// The event tally as the status line shows it (`1520 pen, 3 mouse, 2 proximity`): pen events
/// first, then those of them whose two pressures were apart (`1520 pen, 12 with pressures
/// apart, 3 mouse`), then the other kinds in the tally's order, kinds with the same label
/// added up. `None` when it is empty.
fn tally_text(tally: &[(&'static str, u32)]) -> Option<String> {
    let mut merged: Vec<(&'static str, u32)> = Vec::new();
    for (kind, n) in tally {
        let label = tally_label(kind);
        match merged.iter_mut().find(|(l, _)| *l == label) {
            Some((_, total)) => *total = total.saturating_add(*n),
            None => merged.push((label, *n)),
        }
    }
    merged.sort_by_key(|(label, _)| match *label {
        "pen" => 0,
        APART_LABEL => 1,
        _ => 2,
    });
    (!merged.is_empty()).then(|| {
        merged
            .iter()
            .map(|(label, n)| format!("{n} {label}"))
            .collect::<Vec<_>>()
            .join(", ")
    })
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
        // The miss gets the held pressure exactly; the hardware events their own.
        assert_eq!(got[4], 0.46);
        for (i, (g, s)) in got.iter().zip(script).enumerate() {
            if i != 4 {
                assert_eq!(*g, s, "event {i}");
            }
        }
        // A stroke without any hardware sample is simulated.
        let mut input = PenInput::with_hardware(Box::new(Script(VecDeque::new())));
        input.begin_stroke((0.0, 0.0), t0);
        let s = input.sample((5.0, 0.0), 1.0, t0 + Duration::from_millis(5));
        assert!(!input.last_was_hardware());
        assert!(s.pressure > 0.0);
    }

    #[test]
    fn a_run_of_misses_holds_the_pressure_without_overshoot() {
        // A rising pressure, then the pen rests and GPUI replays the drag with no new sample.
        let t0 = Instant::now();
        let mut events: VecDeque<Option<f32>> =
            [Some(0.2), Some(0.4), Some(0.6)].into_iter().collect();
        events.extend(std::iter::repeat_n(None, 10));
        let mut input = PenInput::with_hardware(Box::new(Script(events)));
        input.begin_stroke((0.0, 0.0), t0);
        let got: Vec<f32> = (0..13u64)
            .map(|i| {
                let at = t0 + Duration::from_millis(16 * i);
                input.sample((3.0f32.min(i as f32), 0.0), 1.0, at).pressure
            })
            .collect();
        assert!(got[3..].iter().all(|p| *p == 0.6), "{got:?}");
        let stats = input.stroke_stats();
        assert_eq!((stats.hardware, stats.filled, stats.simulated), (3, 10, 0));
    }

    /// Runs a script through a stroke, one event every `step_ms`, and returns what
    /// `take_first_pressure` handed out after each event.
    fn first_contact(events: Vec<Option<f32>>, step_ms: u64) -> Vec<Option<f32>> {
        let t0 = Instant::now();
        let n = events.len();
        let mut input = PenInput::with_hardware(Box::new(Script(events.into())));
        input.begin_stroke((0.0, 0.0), t0);
        (0..n as u64)
            .map(|i| {
                input.sample(
                    (i as f32, 0.0),
                    1.0,
                    t0 + Duration::from_millis(step_ms * i),
                );
                input.take_first_pressure().map(|p| p.pressure)
            })
            .collect()
    }

    #[test]
    fn the_first_contact_corrects_a_press_without_pressure() {
        // The press matched a hovering sample: the first sample with pressure corrects it.
        assert_eq!(
            first_contact(vec![Some(0.0), Some(0.3), Some(0.4), Some(0.5)], 5),
            [None, Some(0.3), None, None]
        );
        // The press had no sample at all (simulated).
        assert_eq!(
            first_contact(vec![None, None, Some(0.2), Some(0.5)], 5),
            [None, None, Some(0.2), None]
        );
        // Up to four events after the press, however slow.
        assert_eq!(
            first_contact(
                vec![Some(0.0), Some(0.0), Some(0.0), Some(0.0), Some(0.4)],
                30
            ),
            [None, None, None, None, Some(0.4)]
        );
        // The press already had more.
        assert_eq!(
            first_contact(vec![Some(0.6), Some(0.3), Some(0.4), Some(0.5)], 5),
            [None; 4]
        );
    }

    #[test]
    fn the_first_contact_window_is_four_events_or_forty_ms() {
        let late = vec![
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.4),
        ];
        // Event 5, 25 ms after the press: still corrects.
        assert_eq!(first_contact(late.clone(), 5)[5], Some(0.4));
        // Event 5, 50 ms after the press: too late.
        assert_eq!(first_contact(late, 10), [None; 6]);
    }

    #[test]
    fn misses_after_a_hovering_press_are_not_zero() {
        // The press matched a hovering sample (0), then misses, then the first contact on
        // event 6, 60 ms later: outside the first-contact window.
        let t0 = Instant::now();
        let mut events: VecDeque<Option<f32>> = [Some(0.0)].into_iter().collect();
        events.extend(std::iter::repeat_n(None, 5));
        events.extend([Some(0.4), None, Some(0.0), None]);
        let mut input = PenInput::with_hardware(Box::new(Script(events)));
        input.begin_stroke((0.0, 0.0), t0);
        let got: Vec<f32> = (0..10u64)
            .map(|i| {
                let at = t0 + Duration::from_millis(10 * i);
                input.sample((i as f32 * 3.0, 0.0), 1.0, at).pressure
            })
            .collect();
        // The press itself is the hovering sample; the misses before any contact are
        // simulated, never 0.
        assert_eq!(got[0], 0.0);
        assert!(got[1..6].iter().all(|p| *p > 0.0), "{got:?}");
        assert_eq!(got[6], 0.4);
        // After contact a miss holds it, and a pen-up at 0 is not held either.
        assert_eq!(got[7], 0.4);
        assert_eq!(got[8], 0.0);
        assert_eq!(got[9], 0.4);
        assert_eq!(input.take_first_pressure(), None);
        let stats = input.stroke_stats();
        assert_eq!((stats.hardware, stats.filled, stats.simulated), (3, 2, 5));
    }

    /// A source that answers from a script of (pressure, event time), one per pointer event.
    struct Timed(VecDeque<(Option<f32>, Option<Instant>)>, Option<Instant>);
    impl PressureSource for Timed {
        fn label(&self) -> String {
            "Timed".to_owned()
        }
        fn is_hardware(&self) -> bool {
            true
        }
        fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {}
        fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
            let (pressure, time) = self.0.pop_front().unwrap_or((None, None));
            self.1 = pressure.and(time);
            pressure.map(|pressure| PenSample {
                pressure,
                tilt: None,
            })
        }
        fn event_time(&self) -> Option<Instant> {
            self.1
        }
    }

    #[test]
    fn the_first_contact_window_runs_on_the_event_clock() {
        // The press (a hovering sample) was delivered 45 ms after it happened; the first
        // contact comes on event 5, handled 30 ms after the press was. On the editor's clock
        // (the press's event time) that is 75 ms: too late for the first segment, so the pen
        // must not correct it either.
        let t0 = Instant::now();
        let press_time = t0.checked_sub(Duration::from_millis(45)).unwrap_or(t0);
        let mut events: VecDeque<(Option<f32>, Option<Instant>)> =
            [(Some(0.0), Some(press_time))].into_iter().collect();
        events.extend(std::iter::repeat_n((None, None), 4));
        events.push_back((Some(0.4), None));
        let mut input = PenInput::with_hardware(Box::new(Timed(events, None)));
        input.begin_stroke((0.0, 0.0), t0);
        for i in 0..6u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(6 * i));
        }
        assert_eq!(input.event_time(), None);
        assert_eq!(input.take_first_pressure(), None);
    }

    #[test]
    fn a_press_without_pressure_is_unknown() {
        let t0 = Instant::now();
        let mut input = PenInput::with_hardware(Box::new(Script([Some(0.0)].into())));
        input.begin_stroke((0.0, 0.0), t0);
        input.sample((1.0, 1.0), 1.0, t0);
        assert_eq!(input.press_pressure(), None);
        let mut input = PenInput::with_hardware(Box::new(Script([Some(0.3)].into())));
        input.begin_stroke((0.0, 0.0), t0);
        input.sample((1.0, 1.0), 1.0, t0);
        assert_eq!(input.press_pressure(), Some(0.3));
    }

    #[test]
    fn a_late_first_contact_raises_the_leading_points() {
        use crate::model::Notebook;
        let t0 = Instant::now();
        let mut editor = Editor::new(Notebook::new(200, 100), (400.0, 300.0));
        editor.set_tool(Tool::Brush(BrushKind::Marker));
        let script = [
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.4),
            Some(0.5),
            Some(0.5),
        ];
        let mut input = PenInput::with_hardware(Box::new(Script(script.into())));
        input.begin_stroke((20.0, 20.0), t0);
        let pen = input.sample((20.0, 20.0), 1.0, t0);
        editor.begin_stroke((20.0, 20.0), pen, t0).unwrap();
        for i in 1..6u64 {
            let at = t0 + Duration::from_millis(5 * i);
            let p = (20.0 + 4.0 * i as f32, 20.0);
            let pen = input.sample(p, 1.0, at);
            editor.extend_stroke(p, pen, at);
            if let Some(first) = input.take_first_pressure() {
                assert_eq!(i, 3);
                editor.correct_first_pressure(first);
            }
        }
        editor.end_stroke();
        assert_eq!(input.stroke_stats().first_corrected, Some(0.4));
        let points = &editor.drawing().layers[0].strokes[0].points;
        let pressures: Vec<f32> = points.iter().map(|p| p.pressure).collect();
        for p in &pressures[..4] {
            assert!((p - 0.4).abs() < 0.01, "{pressures:?}");
        }
        assert!(
            pressures[4..].iter().all(|p| (p - 0.5).abs() < 0.01),
            "{pressures:?}"
        );
    }

    #[test]
    fn a_replay_at_the_same_position_takes_the_newest_sample() {
        let now = Instant::now();
        let mut q = SampleQueue::default();
        q.push(tablet_sample(100.0, 50.0, 0.3, now));
        assert_eq!(q.take((100.0, 50.0), 1.0, now).unwrap().pen.pressure, 0.3);
        assert_eq!(q.last_match(), Some(diag::TraceMatch::Hit));
        // The pen rests there and presses harder: pressure-only samples, then GPUI replays the
        // drag at the same position. The replay takes the newest.
        for p in [0.4, 0.5, 0.6] {
            q.push(tablet_sample(100.0, 50.0, p, now));
        }
        assert_eq!(q.take((100.0, 50.0), 1.0, now).unwrap().pen.pressure, 0.6);
        assert!(q.is_empty());
        assert_eq!(q.latest().unwrap().pen.pressure, 0.6);
        // Moving on: the oldest again (one sample per event).
        q.push(tablet_sample(101.5, 50.0, 0.61, now));
        q.push(tablet_sample(101.5, 50.0, 0.62, now));
        assert_eq!(q.take((101.0, 50.0), 1.0, now).unwrap().pen.pressure, 0.61);
        assert_eq!(q.last_match(), Some(diag::TraceMatch::Nearest));
        q.clear();
        assert_eq!(q.latest(), None);
    }

    #[test]
    fn stroke_stats_count_every_event_and_survive_the_stroke() {
        let t0 = Instant::now();
        let script: VecDeque<Option<f32>> = [Some(0.1), None, Some(0.7), Some(0.3), None]
            .into_iter()
            .collect();
        let mut input = PenInput::with_hardware(Box::new(Script(script)));
        input.begin_stroke((0.0, 0.0), t0);
        for i in 0..5u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
        }
        input.end_stroke();
        let s = input.stroke_stats().clone();
        assert_eq!(s.events, 5);
        assert_eq!(s.events, s.hardware + s.filled + s.simulated);
        assert_eq!((s.hardware, s.filled, s.simulated), (3, 2, 0));
        assert_eq!(s.pressure_min, Some(0.1));
        assert_eq!(s.pressure_max, Some(0.7));
        assert_eq!(
            s.samples,
            [
                (0.1, diag::SampleKind::Hardware),
                (0.1, diag::SampleKind::Filled),
                (0.7, diag::SampleKind::Hardware),
                (0.3, diag::SampleKind::Hardware),
                (0.3, diag::SampleKind::Filled),
            ]
        );
        // Kept after the stroke; a new stroke starts over. Simulated events count too, and the
        // samples are capped.
        let mut input = PenInput::simulated();
        input.begin_stroke((0.0, 0.0), t0);
        let n = diag::STROKE_SAMPLES_CAP + 10;
        for i in 0..n {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(i as u64));
        }
        let s = input.stroke_stats();
        assert_eq!(s.events as usize, n);
        assert_eq!(s.simulated as usize, n);
        assert_eq!(s.samples.len(), diag::STROKE_SAMPLES_CAP);
        input.begin_stroke((0.0, 0.0), t0);
        assert_eq!(*input.stroke_stats(), diag::StrokeStats::default());
    }

    /// Draws one stroke of `events` pointer events with `input`, 5 ms apart, and ends it.
    fn draw_stroke(input: &mut PenInput, events: usize, t0: Instant) {
        input.begin_stroke((0.0, 0.0), t0);
        for i in 0..events {
            input.sample(
                (i as f32, 0.0),
                1.0,
                t0 + Duration::from_millis(5 * i as u64),
            );
        }
        input.end_stroke();
    }

    #[test]
    fn the_hand_is_measured_on_the_bodies_of_the_pens_own_strokes() {
        let t0 = Instant::now();
        let mut script: VecDeque<Option<f32>> = VecDeque::new();
        // A stroke that lands at 0.1, draws at 0.6 and lifts at 0.1: 100 pen samples.
        script.extend((0..100).map(|i| Some(if (15..85).contains(&i) { 0.6 } else { 0.1 })));
        // 19 pen samples: a dot.
        script.extend(std::iter::repeat_n(Some(0.9), 19));
        // A press that matched a hovering sample, 20 samples at 0.3 with a miss after each
        // (held), and the pen-up at 0: 42 events, 20 of them the pen's own with pressure.
        script.push_back(Some(0.0));
        for _ in 0..20 {
            script.extend([Some(0.3), None]);
        }
        script.push_back(Some(0.0));
        let mut input = PenInput::with_hardware(Box::new(Script(script)));
        assert!(input.hand().is_empty());

        // The body of the first stroke: its 70 samples in the middle, all at 0.6. Nothing is
        // counted before the stroke ends.
        input.begin_stroke((0.0, 0.0), t0);
        for i in 0..100u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
        }
        assert!(input.hand().is_empty());
        input.end_stroke();
        assert_eq!(input.hand().len(), 70);
        assert_eq!(
            (input.hand().quantile(0.0), input.hand().quantile(1.0)),
            (Some(0.6), Some(0.6))
        );
        // Ending it again (the view ends a stroke the editor dropped, then its drag) adds
        // nothing.
        input.end_stroke();
        assert_eq!(input.hand().len(), 70);
        // The dot is too short to say how the hand presses.
        draw_stroke(&mut input, 19, t0);
        assert_eq!(input.hand().len(), 70);
        // Held values and samples without pressure are not the pen's own presses: the third
        // stroke counts as 20 samples, 14 of them its body.
        draw_stroke(&mut input, 42, t0);
        let stats = input.stroke_stats();
        assert_eq!((stats.hardware, stats.filled, stats.simulated), (22, 20, 0));
        assert_eq!(input.hand().len(), 84);
        assert_eq!(input.hand().quantile(0.0), Some(0.3));
        // The script is over: the next stroke has no pen sample, is simulated from speed, and
        // counts nothing. Neither does anything a mouse draws.
        draw_stroke(&mut input, 100, t0);
        assert_eq!(input.stroke_stats().simulated, 100);
        assert_eq!(input.hand().len(), 84);
        let mut mouse = PenInput::simulated();
        draw_stroke(&mut mouse, 200, t0);
        assert!(mouse.hand().is_empty());
        // A stroke that never ended is not counted with the next one.
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        input.begin_stroke((0.0, 0.0), t0);
        for i in 0..50u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
        }
        draw_stroke(&mut input, 20, t0);
        assert_eq!(input.hand().len(), 14);
    }

    #[test]
    fn a_very_long_stroke_is_measured_on_its_first_ten_minutes() {
        // More pen samples than `HAND_STROKE_CAP`: the buffer stops there, and the body is
        // that of the samples kept (the 84,000 in their middle), not of the whole stroke.
        let t0 = Instant::now();
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        draw_stroke(&mut input, HAND_STROKE_CAP + 5000, t0);
        assert_eq!(
            input.stroke_stats().hardware as usize,
            HAND_STROKE_CAP + 5000
        );
        assert_eq!(input.hand().len(), HAND_STROKE_CAP * 7 / 10);
        assert_eq!(input.hand().quantile(0.5), Some(0.25));
    }

    /// Draws one stroke of `events` pointer events with `brush`, 5 ms apart, and ends it.
    fn draw_brush_stroke(input: &mut PenInput, brush: BrushKind, events: usize, t0: Instant) {
        input.begin_brush_stroke(brush, (0.0, 0.0), t0);
        for i in 0..events {
            input.sample(
                (i as f32, 0.0),
                1.0,
                t0 + Duration::from_millis(5 * i as u64),
            );
        }
        input.end_stroke();
    }

    #[test]
    fn an_erasers_stroke_does_not_measure_the_hand() {
        // A hand presses differently to rub something out than to draw: 100 pen samples of
        // the eraser tool, drawn with the pen's tip, count nothing.
        let t0 = Instant::now();
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        draw_brush_stroke(&mut input, BrushKind::Eraser, 100, t0);
        // The stroke's diagnostics are an eraser stroke's like any other's.
        let stats = input.stroke_stats();
        assert_eq!((stats.events, stats.hardware), (100, 100));
        assert!(input.hand().is_empty());
        // Every brush that leaves a mark is measured: the 70 samples of each stroke's body.
        let drawing = [
            BrushKind::Pencil,
            BrushKind::Ink,
            BrushKind::Marker,
            BrushKind::Airbrush,
        ];
        for (n, brush) in drawing.into_iter().enumerate() {
            draw_brush_stroke(&mut input, brush, 100, t0);
            assert_eq!(input.hand().len(), 70 * (n + 1), "{brush:?}");
            // Erasing between two strokes changes nothing, and does not hold back the next.
            draw_brush_stroke(&mut input, BrushKind::Eraser, 100, t0);
            assert_eq!(input.hand().len(), 70 * (n + 1), "{brush:?}");
        }
        // A caller that does not name the brush draws with one that leaves a mark.
        draw_stroke(&mut input, 100, t0);
        assert_eq!(input.hand().len(), 70 * 5);
    }

    #[test]
    fn the_pens_eraser_end_does_not_measure_the_hand() {
        // The eraser end is another sensor than the tip. While it is the end near the tablet,
        // no stroke is measured, whatever the brush (the eraser it takes, or a brush chosen
        // in the rail meanwhile).
        let t0 = Instant::now();
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: true,
        }));
        for brush in BrushKind::ALL {
            draw_brush_stroke(&mut input, brush, 100, t0);
            assert_eq!(input.stroke_stats().hardware, 100);
            assert!(input.hand().is_empty(), "{brush:?}");
        }
        draw_stroke(&mut input, 100, t0);
        assert!(input.hand().is_empty());
        // What counts is the end that was near when the stroke began: the source naming the
        // tip before the stroke ends does not make it one of the tip's.
        input.begin_brush_stroke(BrushKind::Pencil, (0.0, 0.0), t0);
        input.hardware = Some(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        for i in 0..100u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
        }
        input.end_stroke();
        assert!(input.hand().is_empty());
        // With the tip near, the next stroke is measured.
        draw_brush_stroke(&mut input, BrushKind::Pencil, 100, t0);
        assert_eq!(input.hand().len(), 70);
        // An eraser end that is remembered but not near (the pen was put down) decides
        // nothing: such a stroke has no pen sample anyway.
        input.hardware = Some(Box::new(Pen {
            near: false,
            eraser: true,
        }));
        draw_brush_stroke(&mut input, BrushKind::Pencil, 100, t0);
        assert_eq!(input.stroke_stats().simulated, 100);
        assert_eq!(input.hand().len(), 70);
    }

    #[test]
    fn a_stroke_that_is_not_kept_does_not_measure_the_hand() {
        use crate::model::Notebook;
        let t0 = Instant::now();
        let mut input = PenInput::with_hardware(Box::new(Pen {
            near: true,
            eraser: false,
        }));
        // The editor refused or dropped the stroke: the view cancels the pen's.
        input.begin_brush_stroke(BrushKind::Pencil, (0.0, 0.0), t0);
        for i in 0..100u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
        }
        input.cancel_stroke();
        assert_eq!(input.stroke_stats().hardware, 100);
        assert!(input.hand().is_empty());
        // Ending it afterwards (the drag's own end) adds nothing either.
        input.end_stroke();
        assert!(input.hand().is_empty());
        // Escape: the editor drops its stroke, and the next pointer event outside a stroke
        // finds the pen's still open.
        let mut editor = Editor::new(Notebook::new(200, 100), (400.0, 300.0));
        editor.set_tool(Tool::Brush(BrushKind::Pencil));
        let draw = |input: &mut PenInput, editor: &mut Editor| {
            input.begin_brush_stroke(BrushKind::Pencil, (20.0, 20.0), t0);
            let pen = input.sample((20.0, 20.0), 1.0, t0);
            editor.begin_stroke((20.0, 20.0), pen, t0).unwrap();
            for i in 1..100u64 {
                let at = t0 + Duration::from_millis(5 * i);
                let p = (20.0 + i as f32, 20.0);
                let pen = input.sample(p, 1.0, at);
                editor.extend_stroke(p, pen, at);
            }
        };
        draw(&mut input, &mut editor);
        editor.cancel_stroke();
        input.sync_eraser_end(&mut editor);
        assert_eq!(editor.drawing().stroke_count(), 0);
        assert!(input.hand().is_empty());
        // The same stroke, kept: the pen lifts, and its body counts.
        draw(&mut input, &mut editor);
        editor.end_stroke();
        input.end_stroke();
        assert_eq!(editor.drawing().stroke_count(), 1);
        assert_eq!(input.hand().len(), 70);
        // A cancelled stroke does not take away what was counted before it.
        draw(&mut input, &mut editor);
        editor.cancel_stroke();
        input.sync_eraser_end(&mut editor);
        assert_eq!(input.hand().len(), 70);
    }

    /// A trace sink that keeps the rows of one test (rows are told apart by their scale).
    struct Rows(std::sync::Arc<std::sync::Mutex<Vec<diag::TraceRow>>>, f32);
    impl diag::TraceSink for Rows {
        fn row(&mut self, row: &diag::TraceRow) {
            if row.scale == self.1 {
                self.0.lock().unwrap().push(row.clone());
            }
        }
    }

    #[test]
    fn each_pointer_event_is_traced_with_its_match() {
        let t0 = Instant::now();
        let rows = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        // An unusual scale marks this test's rows (other tests may sample meanwhile).
        let scale = 3.25;
        diag::install_trace_sink(Box::new(Rows(rows.clone(), scale)));
        assert!(diag::trace_enabled());
        let script: VecDeque<Option<f32>> = [Some(0.2), None, Some(0.5)].into_iter().collect();
        let mut input = PenInput::with_hardware(Box::new(Script(script)));
        input.begin_stroke((0.0, 0.0), t0);
        input.sample((1.0, 2.0), scale, t0);
        input.sample((1.0, 2.0), scale, t0 + Duration::from_millis(16));
        input.sample((4.0, 2.0), scale, t0 + Duration::from_millis(20));
        drop(diag::remove_trace_sink());
        let rows = rows.lock().unwrap().clone();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.source == diag::TraceSource::Gpui));
        assert_eq!(
            rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
            ["press", "move", "move"]
        );
        assert_eq!(rows[1].subtype, "replay");
        assert_eq!(rows[2].subtype, "");
        assert_eq!(
            rows.iter().map(|r| r.matched).collect::<Vec<_>>(),
            [
                Some(diag::TraceMatch::Hit),
                Some(diag::TraceMatch::Miss),
                Some(diag::TraceMatch::Hit)
            ]
        );
        assert_eq!(
            rows.iter().map(|r| r.pressure).collect::<Vec<_>>(),
            [Some(0.2), None, Some(0.5)]
        );
        assert_eq!(
            rows.iter().map(|r| r.used).collect::<Vec<_>>(),
            [Some(0.2), Some(0.2), Some(0.5)]
        );
        assert_eq!((rows[2].x, rows[2].y), (4.0, 2.0));
    }

    #[test]
    fn the_status_names_the_wayland_session_and_stray_mouse_events() {
        struct Stray;
        impl PressureSource for Stray {
            fn label(&self) -> String {
                "macOS tablet, pen tip".to_owned()
            }
            fn is_hardware(&self) -> bool {
                true
            }
            fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {}
            fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
                None
            }
            fn diag(&self) -> diag::SourceDiag {
                diag::SourceDiag {
                    mouse_events_during_pen: 3,
                    ..diag::SourceDiag::default()
                }
            }
        }
        let input = PenInput::unavailable(WAYLAND.to_owned());
        assert_eq!(
            input.status(),
            "Pen pressure: simulated from speed (Wayland session: pen pressure needs an X11 session)"
        );
        let input = PenInput::with_hardware(Box::new(Stray));
        assert!(input.has_hardware());
        assert_eq!(input.source_diag().mouse_events_during_pen, 3);
        assert_eq!(
            input.status(),
            "Pen pressure: macOS tablet, pen tip (no pen sample yet, simulating); 3 plain mouse events during pen"
        );
        assert!(!PenInput::simulated().has_hardware());
        assert_eq!(PenInput::simulated().live(Instant::now()), None);
    }

    #[test]
    fn the_status_line_counts_the_tablet_events() {
        struct Tallied(Vec<(&'static str, u32)>);
        impl PressureSource for Tallied {
            fn label(&self) -> String {
                "macOS tablet, pen tip".to_owned()
            }
            fn is_hardware(&self) -> bool {
                true
            }
            fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {}
            fn sample(&mut self, _: (f32, f32), _: f32, _: Instant) -> Option<PenSample> {
                None
            }
            fn diag(&self) -> diag::SourceDiag {
                diag::SourceDiag {
                    mouse_events_during_pen: 1,
                    event_tally: self.0.clone(),
                    ..diag::SourceDiag::default()
                }
            }
        }
        let input = PenInput::with_hardware(Box::new(Tallied(vec![
            ("mouse", 3),
            ("other window", 4),
            ("point", 1520),
            ("proximity", 2),
        ])));
        assert_eq!(
            input.status(),
            "Pen pressure: macOS tablet, pen tip (no pen sample yet, simulating); 1 plain mouse \
             event during pen; events seen: 1520 pen, 3 mouse, 4 for other windows, 2 proximity"
        );
        // X11's "motion" and "point" are both pen events; other kinds keep their names.
        let input = PenInput::with_hardware(Box::new(Tallied(vec![
            ("motion", 10),
            ("point", 5),
            ("press", 1),
        ])));
        assert!(input.status().starts_with("Pen pressure: "));
        assert!(
            input.status().ends_with("; events seen: 15 pen, 1 press"),
            "{}",
            input.status()
        );
        // Pen events whose two pressures were apart (macOS) are named right after the pen
        // events they are part of.
        let input = PenInput::with_hardware(Box::new(Tallied(vec![
            ("mouse", 3),
            ("point", 1520),
            (appkit::PRESSURES_APART, 12),
            ("proximity", 2),
        ])));
        assert!(
            input.status().ends_with(
                "; events seen: 1520 pen, 12 with pressures apart, 3 mouse, 2 proximity"
            ),
            "{}",
            input.status()
        );
        // An empty tally adds nothing.
        let input = PenInput::with_hardware(Box::new(Tallied(Vec::new())));
        assert!(!input.status().contains("events seen"));
        // The default `tablet_seen` is `has_tablet`; without hardware, none.
        assert!(input.tablet_seen());
        assert!(!PenInput::simulated().tablet_seen());
    }

    #[test]
    fn stroke_stats_are_timed_by_the_events_clock() {
        let t0 = Instant::now();
        let script: VecDeque<Option<f32>> = (0..40).map(|_| Some(0.5)).collect();
        let mut input = PenInput::with_hardware(Box::new(Script(script)));
        input.begin_stroke((0.0, 0.0), t0);
        for i in 0..40u64 {
            input.sample((i as f32, 0.0), 1.0, t0 + Duration::from_millis(5 * i));
        }
        let s = input.stroke_stats();
        assert_eq!(s.duration(), Some(Duration::from_millis(195)));
        // 39 gaps of 5 ms: 200 a second.
        assert!((s.rate().unwrap() - 200.0).abs() < 0.01);
        // A pen was near (the source has a tablet) when the stroke began.
        assert!(s.pen_near);
        let mut mouse = PenInput::simulated();
        mouse.begin_stroke((0.0, 0.0), t0);
        assert!(!mouse.stroke_stats().pen_near);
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

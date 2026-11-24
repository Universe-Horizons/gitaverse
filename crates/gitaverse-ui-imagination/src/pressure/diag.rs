//! Pen diagnostics: plain data that the pressure pipeline writes, and that the Pen popover,
//! the last-stroke line and the `GITAVERSE_PEN_TRACE` writer read.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Where the pressure handed to the editor for one pointer event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleKind {
    /// A hardware sample matched the event.
    Hardware,
    /// No sample matched, and the stroke's held hardware value was reused.
    Filled,
    /// No hardware sample in this stroke yet (or no tablet): simulated from speed.
    Simulated,
}

/// At most this many per-event pressures are kept per stroke (for the sparkline).
pub const STROKE_SAMPLES_CAP: usize = 1024;

/// What one stroke's pointer events got. `PenInput::begin_stroke` resets it, every
/// `PenInput::sample` updates it, and it is kept after the stroke until the next one begins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StrokeStats {
    /// Pointer events; always hardware + filled + simulated.
    pub events: u32,
    /// Events a hardware sample matched.
    pub hardware: u32,
    /// Events that reused the stroke's held hardware value.
    pub filled: u32,
    /// Events simulated from speed.
    pub simulated: u32,
    /// Lowest pressure handed to the editor (before the user's curve), all kinds.
    pub pressure_min: Option<f32>,
    /// Highest pressure handed to the editor (before the user's curve), all kinds.
    pub pressure_max: Option<f32>,
    /// The first [`STROKE_SAMPLES_CAP`] events in order: (pressure before the curve, kind).
    pub samples: Vec<(f32, SampleKind)>,
    /// The pressure the first-contact correction gave the first point, if it ran.
    pub first_corrected: Option<f32>,
}

impl StrokeStats {
    /// Counts one pointer event that got `pressure` from `kind`.
    pub fn record(&mut self, pressure: f32, kind: SampleKind) {
        self.events = self.events.saturating_add(1);
        let count = match kind {
            SampleKind::Hardware => &mut self.hardware,
            SampleKind::Filled => &mut self.filled,
            SampleKind::Simulated => &mut self.simulated,
        };
        *count = count.saturating_add(1);
        self.pressure_min = Some(self.pressure_min.map_or(pressure, |m| m.min(pressure)));
        self.pressure_max = Some(self.pressure_max.map_or(pressure, |m| m.max(pressure)));
        if self.samples.len() < STROKE_SAMPLES_CAP {
            self.samples.push((pressure, kind));
        }
    }
}

/// The newest hardware pressure, whatever the pointer is doing (the popover's test strip).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveSample {
    /// Raw pressure 0..=1, before the user's curve (the driver's curve is already in it).
    pub pressure: f32,
    /// When it was read.
    pub at: Instant,
}

/// What the hardware source knows about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceDiag {
    /// macOS: plain (non-tablet) mouse events that arrived while the pen was near, counted
    /// since it came near.
    pub mouse_events_during_pen: u32,
    /// X11: the tablet's pressure valuator range (min, max), for example (0.0, 65535.0).
    pub pressure_range: Option<(f64, f64)>,
    /// Tablet events by kind ("point", "proximity", "mouse", "motion", ...), sorted by name.
    pub event_tally: Vec<(&'static str, u32)>,
}

/// Counts events by kind, kept sorted by name (for [`SourceDiag::event_tally`]).
pub fn tally(counts: &mut Vec<(&'static str, u32)>, kind: &'static str) {
    match counts.binary_search_by(|(k, _)| k.cmp(&kind)) {
        Ok(i) => {
            if let Some((_, n)) = counts.get_mut(i) {
                *n = n.saturating_add(1);
            }
        }
        Err(i) => counts.insert(i, (kind, 1)),
    }
}

/// Which side of the pipeline wrote a trace row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceSource {
    /// The hardware side channel (`NSEvent` monitor, `XInput2`).
    Monitor,
    /// A GPUI pointer event handed to `PenInput::sample`.
    Gpui,
}

/// How a GPUI pointer event found its hardware sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceMatch {
    /// A sample at the event's exact position.
    Hit,
    /// The nearest sample within tolerance.
    Nearest,
    /// No sample.
    Miss,
}

/// One row of the pen trace.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceRow {
    /// Monitor rows: the sample's event time (`TabletSample::time`, else `at`). GPUI rows: the
    /// `now` of `PenInput::sample`.
    pub at: Instant,
    /// Which side wrote it.
    pub source: TraceSource,
    /// Monitor: "point" | "proximity" | "mouse" | "motion" | "press" | "release". GPUI:
    /// "press" (first event of a stroke) | "move".
    pub kind: &'static str,
    /// Monitor: device id / pen end / X11 device name. GPUI: "" or "replay" (same position as
    /// the previous event).
    pub subtype: String,
    /// Monitor: the `TabletSample` position (physical window px, as pushed into the
    /// `SampleQueue`). GPUI: the logical position passed to `PenInput::sample`.
    pub x: f32,
    /// See [`Self::x`].
    pub y: f32,
    /// GPUI rows: the window scale passed to `PenInput::sample`. Monitor rows: 0.0.
    pub scale: f32,
    /// Monitor: the event's raw pressure. GPUI: the matched sample's raw pressure, None on a
    /// miss.
    pub pressure: Option<f32>,
    /// GPUI rows only.
    pub matched: Option<TraceMatch>,
    /// GPUI rows only: the pressure handed to the editor (before the user's curve).
    pub used: Option<f32>,
}

/// Receives trace rows (`pen_trace::CsvTrace` implements it as a CSV file).
pub trait TraceSink: Send {
    /// One row.
    fn row(&mut self, row: &TraceRow);
    /// Writes out whatever rows are buffered.
    fn flush(&mut self) {}
}

static TRACE_ON: AtomicBool = AtomicBool::new(false);
static TRACE_SINK: Mutex<Option<Box<dyn TraceSink>>> = Mutex::new(None);

/// Installs the process-wide sink (replacing any earlier one).
pub fn install_trace_sink(sink: Box<dyn TraceSink>) {
    let mut slot = TRACE_SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some(sink);
    TRACE_ON.store(true, Ordering::Release);
}

/// Removes the process-wide sink, if any (tests).
pub fn remove_trace_sink() -> Option<Box<dyn TraceSink>> {
    let mut slot = TRACE_SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    TRACE_ON.store(false, Ordering::Release);
    slot.take()
}

/// Whether a sink is installed (cheap: one atomic load).
pub fn trace_enabled() -> bool {
    TRACE_ON.load(Ordering::Acquire)
}

/// Writes out the rows the sink has buffered (at the end of each stroke, so the last stroke
/// before the app quits is in the file).
pub fn flush_trace() {
    if !trace_enabled() {
        return;
    }
    let mut slot = TRACE_SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(sink) = slot.as_mut() {
        sink.flush();
    }
}

/// Sends a row to the sink. The closure runs only when one is installed.
pub fn trace(row: impl FnOnce() -> TraceRow) {
    if !trace_enabled() {
        return;
    }
    let mut slot = TRACE_SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(sink) = slot.as_mut() {
        sink.row(&row());
    }
}

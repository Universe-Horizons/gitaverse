//! Pen diagnostics: plain data that the pressure pipeline writes, and that the Pen popover,
//! the last-stroke line and the `GITAVERSE_PEN_TRACE` writer read.
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

/// A stroke shorter than this has no [`StrokeStats::duration`] or [`StrokeStats::rate`]: a
/// tap's few events say nothing about the pen's event rate.
pub const MIN_TIMED: Duration = Duration::from_millis(50);

/// A gap between two events longer than this is a pause (a pen resting mid-stroke sends no
/// motion), left out of [`StrokeStats::rate`].
pub const MAX_GAP: Duration = Duration::from_millis(50);

/// A pen pressure this close to a multiple of 1/255 is on the 256-step grid
/// ([`StrokeStats::pressure_steps`]). An 8-bit reading is on it exactly; the allowance is as
/// wide as the rounding of a trace written with four decimals (5e-5), so such a trace is judged
/// like the stroke it recorded, and narrow enough that 97 of 100 levels of a 16-bit reading are
/// off the grid (a 16-bit step is 1.5e-5).
pub const GRID_TOLERANCE: f32 = 6e-5;

/// A stroke needs this many pen pressures that can tell the two grids apart
/// ([`StrokeStats::graded`]) before [`StrokeStats::pressure_steps`] says anything.
pub const MIN_GRADED: u32 = 8;

/// A stroke is said to have come in 256 steps only when its pen pressures sat on at least this
/// many different ones: a pressure that happens to rest on one step proves nothing.
pub const MIN_LEVELS: u32 = 4;

/// How finely a stroke's pen pressures were stepped ([`StrokeStats::pressure_steps`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PressureSteps {
    /// The pressures took values between the 256 steps: the pen's finer reading arrived.
    Fine,
    /// Every pressure sat on one of 256 evenly spaced steps (a multiple of 1/255): an 8-bit
    /// reading.
    Coarse,
}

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
    /// The earliest time of an event recorded with [`Self::record_at`] (its event time, else
    /// when it was handled).
    pub first_at: Option<Instant>,
    /// The latest time of an event recorded with [`Self::record_at`].
    pub last_at: Option<Instant>,
    /// The time of the event recorded last with [`Self::record_at`].
    pub prev_at: Option<Instant>,
    /// The gaps between consecutive events, in the order they came, that were at most
    /// [`MAX_GAP`] long: how many, and their total.
    pub gaps: u32,
    /// See [`Self::gaps`].
    pub active: Duration,
    /// Whether a pen was near the tablet when the stroke began (`PenInput::begin_stroke`; on
    /// X11, whether a tablet is plugged in): a stroke drawn with a mouse or a trackpad gets no
    /// pen hints.
    pub pen_near: bool,
    /// The hardware pressures that can tell a 256-step reading from a finer one: those whose
    /// nearest multiple of 1/255 is neither 0 nor 1 (no pressure and full pressure are on
    /// every grid, and a pen pressed to its limit stays on one value).
    pub graded: u32,
    /// The [`Self::graded`] pressures off the 256-step grid: farther than [`GRID_TOLERANCE`]
    /// from every multiple of 1/255.
    pub fine: u32,
    /// The steps the other [`Self::graded`] pressures sat on: bit `k % 64` of word `k / 64`
    /// for the step `k / 255`.
    pub levels: [u64; 4],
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
        if kind == SampleKind::Hardware {
            self.grade(pressure);
        }
    }

    /// Holds one pen pressure against the 256-step grid.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a step from 1 to 254"
    )]
    fn grade(&mut self, pressure: f32) {
        let steps = f64::from(pressure) * 255.0;
        let step = steps.round();
        // Not a number is in no range.
        if !(1.0..=254.0).contains(&step) {
            return;
        }
        self.graded = self.graded.saturating_add(1);
        if (steps - step).abs() > f64::from(GRID_TOLERANCE) * 255.0 {
            self.fine = self.fine.saturating_add(1);
        } else if let Some(word) = self.levels.get_mut(step as usize / 64) {
            *word |= 1 << (step as usize % 64);
        }
    }

    /// Whether the stroke's pen pressures came in fine steps or only on the 256-step grid
    /// (what `NSEvent`'s `pressure` gives for a pen's mouse events on macOS, and what an 8-bit
    /// tablet sends). Only the pressures a hardware sample gave are held against the grid
    /// ([`Self::graded`]); filled and simulated ones say nothing about the pen.
    ///
    /// `None` when the stroke cannot tell: fewer than [`MIN_GRADED`] such pressures (a tap, a
    /// stroke drawn with a mouse), all of them on fewer than [`MIN_LEVELS`] steps, or a few off
    /// the grid among a majority on it.
    pub fn pressure_steps(&self) -> Option<PressureSteps> {
        if self.graded < MIN_GRADED {
            return None;
        }
        if self.fine.saturating_mul(2) >= self.graded {
            return Some(PressureSteps::Fine);
        }
        let levels: u32 = self.levels.iter().map(|word| word.count_ones()).sum();
        (self.fine == 0 && levels >= MIN_LEVELS).then_some(PressureSteps::Coarse)
    }

    /// Counts one pointer event that got `pressure` from `kind` and happened `at`.
    pub fn record_at(&mut self, pressure: f32, kind: SampleKind, at: Instant) {
        self.record(pressure, kind);
        self.first_at = Some(self.first_at.map_or(at, |t| t.min(at)));
        self.last_at = Some(self.last_at.map_or(at, |t| t.max(at)));
        // An event out of order (an earlier time than the one before) adds no gap.
        if let Some(gap) = self.prev_at.and_then(|p| at.checked_duration_since(p))
            && gap <= MAX_GAP
        {
            self.gaps = self.gaps.saturating_add(1);
            self.active += gap;
        }
        self.prev_at = Some(at);
    }

    /// The time from the first event to the last: `None` with fewer than 2 events, without
    /// times, or under [`MIN_TIMED`].
    pub fn duration(&self) -> Option<Duration> {
        if self.events < 2 {
            return None;
        }
        let d = self.last_at?.saturating_duration_since(self.first_at?);
        (d >= MIN_TIMED).then_some(d)
    }

    /// Pointer events per second while the pen moved: the gaps between consecutive events
    /// over their total, pauses longer than [`MAX_GAP`] left out (`None` when
    /// [`Self::duration`] is, or when the pen moved for less than [`MIN_TIMED`] in all).
    #[expect(clippy::cast_possible_truncation, reason = "a rate fits an f32")]
    pub fn rate(&self) -> Option<f32> {
        self.duration()?;
        if self.active < MIN_TIMED {
            return None;
        }
        Some((f64::from(self.gaps) / self.active.as_secs_f64()) as f32)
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
    /// On macOS the kind "pressures apart" counts, a second time, the points whose two
    /// pressures were too far apart for the tablet point's own to be used.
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
    /// Monitor: device id / pen end / X11 device name; a macOS tablet point whose two
    /// pressures were too far apart for the tablet point's own to be used ends with `apart`.
    /// GPUI: "" or "replay" (same position as the previous event).
    pub subtype: String,
    /// Monitor: the `TabletSample` position (physical window px, as pushed into the
    /// `SampleQueue`). GPUI: the logical position passed to `PenInput::sample`.
    pub x: f32,
    /// See [`Self::x`].
    pub y: f32,
    /// GPUI rows: the window scale passed to `PenInput::sample`. Monitor rows: 0.0.
    pub scale: f32,
    /// Monitor: the pen's pressure of the event, 0..=1 (on macOS the tablet point's own while
    /// it is within one 8-bit step of `NSEvent`'s, else `NSEvent`'s: [`Self::tablet`],
    /// [`Self::nsevent`]). GPUI: the matched sample's pressure, None on a miss.
    pub pressure: Option<f32>,
    /// GPUI rows only.
    pub matched: Option<TraceMatch>,
    /// GPUI rows only: the pressure handed to the editor (before the user's curve).
    pub used: Option<f32>,
    /// Rows of a macOS tablet point only: the tablet point's own pressure as the event
    /// carried it (16 bits; `None` when it had no `CGEvent`), before it was chosen or clamped.
    /// [`Self::pressure`] is this one when it is above 0 and no more than one 8-bit step
    /// (1/255) from [`Self::nsevent`], or `nsevent` is 0.
    pub tablet: Option<f32>,
    /// Rows of a macOS tablet point only: `NSEvent`'s `pressure` of the same event (8 bits on
    /// a pen's mouse events), which [`Self::pressure`] falls back to.
    pub nsevent: Option<f32>,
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

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    reason = "test data"
)]
mod tests {
    use super::*;

    #[test]
    fn a_stroke_is_timed_by_its_events() {
        let t0 = Instant::now();
        let mut s = StrokeStats::default();
        assert_eq!((s.duration(), s.rate()), (None, None));
        // 100 events 5 ms apart: 495 ms, about 202 a second.
        for i in 0..100u64 {
            s.record_at(
                0.5,
                SampleKind::Hardware,
                t0 + Duration::from_millis(5 + 5 * i),
            );
        }
        assert_eq!(s.duration(), Some(Duration::from_millis(495)));
        let rate = s.rate().unwrap();
        assert!((rate - 200.0).abs() < 0.01, "{rate}");
        // Events out of order still span from the earliest to the latest, and add no gap.
        s.record_at(0.5, SampleKind::Filled, t0);
        assert_eq!(s.duration(), Some(Duration::from_millis(500)));
        assert!((s.rate().unwrap() - 200.0).abs() < 0.01);
    }

    #[test]
    fn a_pause_mid_stroke_does_not_lower_the_rate() {
        let t0 = Instant::now();
        let mut s = StrokeStats::default();
        // 50 events 5 ms apart, the pen rests 400 ms, then 50 more.
        for i in 0..100u64 {
            let rest = if i >= 50 { 400 } else { 0 };
            s.record_at(
                0.5,
                SampleKind::Hardware,
                t0 + Duration::from_millis(5 * i + rest),
            );
        }
        assert_eq!(s.duration(), Some(Duration::from_millis(895)));
        assert!((s.rate().unwrap() - 200.0).abs() < 0.01, "{:?}", s.rate());
        // Only pauses: no rate.
        let mut slow = StrokeStats::default();
        for i in 0..10u64 {
            slow.record_at(
                0.5,
                SampleKind::Hardware,
                t0 + Duration::from_millis(100 * i),
            );
        }
        assert!(slow.duration().is_some());
        assert_eq!(slow.rate(), None);
    }

    /// A stroke whose hardware samples are `pressures`.
    fn pen_stroke(pressures: impl IntoIterator<Item = f32>) -> StrokeStats {
        let mut s = StrokeStats::default();
        for p in pressures {
            s.record(p, SampleKind::Hardware);
        }
        s
    }

    /// 40 pressures of a press from 0.2 to 0.8, each cut to one of `levels` + 1 evenly spaced
    /// values, as a tablet with that many steps reports it (macOS cuts, it does not round).
    fn stepped(levels: u32) -> impl Iterator<Item = f32> + Clone {
        (0..40u32).map(move |i| {
            let p = 0.2 + 0.6 * f64::from(i) / 39.0 + 0.000_123;
            ((p * f64::from(levels)).floor() / f64::from(levels)) as f32
        })
    }

    #[test]
    fn a_stroke_says_whether_its_pressures_came_in_fine_steps_or_256() {
        // 8 bits: every pressure is a multiple of 1/255.
        let coarse = pen_stroke(stepped(255));
        assert_eq!((coarse.graded, coarse.fine), (40, 0));
        assert_eq!(coarse.pressure_steps(), Some(PressureSteps::Coarse));
        // 16 bits (what macOS keeps of a tablet point) and the 12 of a 4,096-level pen.
        for levels in [65_535, 4095] {
            let fine = pen_stroke(stepped(levels));
            assert_eq!(fine.graded, 40, "{levels}");
            // 9 in 10 at least: a few levels fall within the allowance of a 256-step one.
            assert!(fine.fine >= 36, "{levels}: {}", fine.fine);
            assert_eq!(fine.pressure_steps(), Some(PressureSteps::Fine), "{levels}");
        }
        // 10 and 11 bits (older tablets on X11) are finer than 256 too.
        for levels in [1023, 2047] {
            assert_eq!(
                pen_stroke(stepped(levels)).pressure_steps(),
                Some(PressureSteps::Fine),
                "{levels}"
            );
        }
    }

    #[test]
    fn nearly_every_16_bit_level_is_off_the_256_step_grid() {
        // Over the whole range: 97 of 100, and every multiple of 257 (an 8-bit level) is on.
        let all = pen_stroke((1..u16::MAX).map(|k| (f64::from(k) / 65_535.0) as f32));
        assert_eq!(all.graded, 65_534 - 2 * 128);
        let share = f64::from(all.fine) / f64::from(all.graded);
        assert!((0.96..0.975).contains(&share), "{share}");
        assert_eq!(all.levels.iter().map(|w| w.count_ones()).sum::<u32>(), 254);
        // The allowance is three 16-bit steps wide: four steps beside an 8-bit level is off
        // the grid...
        let beside = |steps: f64| {
            pen_stroke((0..8).map(|i| (f64::from(50 + i) / 255.0 + steps / 65_535.0) as f32))
        };
        assert_eq!((beside(3.0).graded, beside(3.0).fine), (8, 0));
        assert_eq!((beside(4.0).graded, beside(4.0).fine), (8, 8));
        assert_eq!((beside(-4.0).graded, beside(-4.0).fine), (8, 8));
        // ...and an 8-bit level read back from a trace with four decimals is still on it.
        let rounded = pen_stroke((0..8).map(|i| {
            let p = f64::from(50 + i) / 255.0;
            ((p * 10_000.0).round() / 10_000.0) as f32
        }));
        assert_eq!((rounded.graded, rounded.fine), (8, 0));
        assert_eq!(rounded.pressure_steps(), Some(PressureSteps::Coarse));
    }

    #[test]
    fn a_stroke_that_cannot_tell_says_nothing_about_its_steps() {
        assert_eq!(StrokeStats::default().pressure_steps(), None);
        // Too few pen pressures (a tap).
        let tap = pen_stroke(stepped(255).take(7));
        assert_eq!((tap.graded, tap.pressure_steps()), (7, None));
        assert!(pen_stroke(stepped(255).take(8)).pressure_steps().is_some());
        // No pressure and full pressure are on every grid: a pen pressed to its limit, or
        // lifting, does not count.
        let ends = pen_stroke([0.0, 1.0, 0.0, 1.0, 0.001, 0.999, 1.0, 1.0, 1.0, 1.0]);
        assert_eq!(
            (ends.events, ends.graded, ends.pressure_steps()),
            (10, 0, None)
        );
        // One pressure held all along, on a step: fewer than four steps prove nothing (a
        // test pen sending exactly 0.2 has 16 bits as well).
        let held = pen_stroke([0.2; 30]);
        assert_eq!(
            (held.graded, held.fine, held.pressure_steps()),
            (30, 0, None)
        );
        let three = pen_stroke([0.2, 0.4, 0.6].repeat(10));
        assert_eq!(three.pressure_steps(), None);
        let four = pen_stroke([0.2, 0.4, 0.6, 0.8].repeat(10));
        assert_eq!(four.pressure_steps(), Some(PressureSteps::Coarse));
        // One pressure held all along, off the grid: no 256-step reading gives it.
        assert_eq!(
            pen_stroke([0.123; 30]).pressure_steps(),
            Some(PressureSteps::Fine)
        );
        // A few fine pressures among a majority on the grid: neither.
        let mut mixed = pen_stroke(stepped(255));
        for p in [0.123, 0.456, 0.789] {
            mixed.record(p, SampleKind::Hardware);
        }
        assert_eq!((mixed.graded, mixed.fine), (43, 3));
        assert_eq!(mixed.pressure_steps(), None);
        // Not a number is no pressure.
        assert_eq!(pen_stroke([f32::NAN; 20]).graded, 0);
    }

    #[test]
    fn only_the_pens_own_pressures_are_held_against_the_grid() {
        // Filled events repeat a pen pressure and simulated ones come from the pointer's
        // speed: neither says how the pen's pressure is stepped.
        let mut s = StrokeStats::default();
        for p in stepped(65_535) {
            s.record(p, SampleKind::Simulated);
            s.record(p, SampleKind::Filled);
        }
        assert_eq!((s.events, s.graded, s.fine), (80, 0, 0));
        assert_eq!(s.pressure_steps(), None);
        for p in stepped(255) {
            s.record(p, SampleKind::Hardware);
        }
        assert_eq!(s.pressure_steps(), Some(PressureSteps::Coarse));
        // The sparkline's cap does not stop the count.
        let long = pen_stroke(stepped(65_535).cycle().take(3000));
        assert_eq!(long.samples.len(), STROKE_SAMPLES_CAP);
        assert_eq!(long.graded, 3000);
    }

    #[test]
    fn short_untimed_or_single_event_strokes_have_no_rate() {
        let t0 = Instant::now();
        // Under 50 ms.
        let mut s = StrokeStats::default();
        s.record_at(0.5, SampleKind::Hardware, t0);
        s.record_at(0.5, SampleKind::Hardware, t0 + Duration::from_millis(49));
        assert_eq!((s.duration(), s.rate()), (None, None));
        s.record_at(0.5, SampleKind::Hardware, t0 + Duration::from_millis(50));
        assert_eq!(s.duration(), Some(MIN_TIMED));
        assert_eq!(s.rate(), Some(40.0));
        // One event.
        let mut one = StrokeStats::default();
        one.record_at(0.5, SampleKind::Hardware, t0);
        assert_eq!(one.duration(), None);
        // `record` stores no time.
        let mut untimed = StrokeStats::default();
        for _ in 0..10 {
            untimed.record(0.5, SampleKind::Simulated);
        }
        assert_eq!((untimed.first_at, untimed.last_at), (None, None));
        assert_eq!((untimed.duration(), untimed.rate()), (None, None));
    }
}

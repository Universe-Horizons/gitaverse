//! The pen trace: `GITAVERSE_PEN_TRACE=<file.csv>` appends one row per tablet event (the macOS
//! monitor or the X11 side channel) and one per pointer event GPUI delivered to the stroke, as
//! the pressure pipeline sees them ([`crate::pressure::diag`]). A trace from a user's tablet is
//! reproduced here with `cargo run -p gitaverse-ui-imagination --example pen_replay`.
//!
//! The columns are `t,source,type,subtype,x,y,scale,pressure,matched,used`: `t` is the seconds
//! since the first row (six decimals), `source` is `monitor` or `gpui`, `type` the row's kind,
//! `matched` is `hit`, `nearest`, `miss` or empty, and `pressure` and `used` are empty when
//! there is none. Numbers have a fixed number of decimals, so the same input gives the same
//! file.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "trace values are small; a pressure or a pixel position fits an f32"
)]

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::editor::{Editor, Tool};
use crate::model::{BrushKind, Drawing, Notebook, Rgb8};
use crate::pressure::diag::{StrokeStats, TraceMatch, TraceRow, TraceSink, TraceSource};
use crate::pressure::{PenInput, PenSample, PressureSource, SampleQueue, TabletSample};

/// The environment variable that names the trace file.
pub const ENV: &str = "GITAVERSE_PEN_TRACE";

/// The CSV header.
pub const HEADER: &str = "t,source,type,subtype,x,y,scale,pressure,matched,used";

/// Rows written between flushes.
const FLUSH_ROWS: u32 = 64;
/// The longest time between flushes while rows arrive.
const FLUSH_EVERY: Duration = Duration::from_secs(1);

/// A [`TraceSink`] that writes the trace as CSV.
pub struct CsvTrace {
    out: Option<BufWriter<std::fs::File>>,
    first: Option<Instant>,
    unflushed: u32,
    last_flush: Instant,
}

impl std::fmt::Debug for CsvTrace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CsvTrace")
            .field("open", &self.out.is_some())
            .finish_non_exhaustive()
    }
}

impl CsvTrace {
    /// Appends to `path` (created if missing; the header is written into an empty file).
    ///
    /// # Errors
    ///
    /// The file cannot be opened or written.
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let empty = file.metadata()?.len() == 0;
        let mut out = BufWriter::new(file);
        if empty {
            writeln!(out, "{HEADER}")?;
            out.flush()?;
        }
        Ok(Self {
            out: Some(out),
            first: None,
            unflushed: 0,
            last_flush: Instant::now(),
        })
    }

    fn write(&mut self, row: &TraceRow) -> std::io::Result<()> {
        let first = *self.first.get_or_insert(row.at);
        let t = if row.at >= first {
            row.at.duration_since(first).as_secs_f64()
        } else {
            -first.duration_since(row.at).as_secs_f64()
        };
        let line = format_row(t, row);
        let Some(out) = self.out.as_mut() else {
            return Ok(());
        };
        writeln!(out, "{line}")?;
        self.unflushed += 1;
        if self.unflushed >= FLUSH_ROWS || self.last_flush.elapsed() >= FLUSH_EVERY {
            out.flush()?;
            self.unflushed = 0;
            self.last_flush = Instant::now();
        }
        Ok(())
    }
}

impl TraceSink for CsvTrace {
    fn row(&mut self, row: &TraceRow) {
        if let Err(e) = self.write(row) {
            tracing::warn!("pen trace disabled: {e}");
            self.out = None;
        }
    }

    fn flush(&mut self) {
        let Some(out) = self.out.as_mut() else {
            return;
        };
        if let Err(e) = out.flush() {
            tracing::warn!("pen trace disabled: {e}");
            self.out = None;
            return;
        }
        self.unflushed = 0;
        self.last_flush = Instant::now();
    }
}

impl Drop for CsvTrace {
    fn drop(&mut self) {
        if let Some(out) = self.out.as_mut() {
            let _ = out.flush();
        }
    }
}

/// One CSV line (without the newline) for `row`, `t` seconds after the first row.
#[must_use]
pub fn format_row(t: f64, row: &TraceRow) -> String {
    let source = match row.source {
        TraceSource::Monitor => "monitor",
        TraceSource::Gpui => "gpui",
    };
    let matched = match row.matched {
        Some(TraceMatch::Hit) => "hit",
        Some(TraceMatch::Nearest) => "nearest",
        Some(TraceMatch::Miss) => "miss",
        None => "",
    };
    let subtype: String = row
        .subtype
        .chars()
        .map(|c| {
            if matches!(c, ',' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let opt = |v: Option<f32>| v.map_or_else(String::new, |v| format!("{v:.4}"));
    let mut line = String::new();
    let _ = write!(
        line,
        "{t:.6},{source},{},{subtype},{:.3},{:.3},{:.4},{},{matched},{}",
        row.kind,
        row.x,
        row.y,
        row.scale,
        opt(row.pressure),
        opt(row.used),
    );
    line
}

/// The sink the environment asks for: `None` when the variable is unset or empty, or the file
/// cannot be opened (that is logged). A leading `~/` is the home folder.
#[must_use]
pub fn sink_for(value: Option<&str>) -> Option<CsvTrace> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    let path = match value.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
        None => PathBuf::from(value),
    };
    match CsvTrace::create(&path) {
        Ok(sink) => Some(sink),
        Err(e) => {
            tracing::warn!("pen trace {}: {e}", path.display());
            None
        }
    }
}

/// Installs the trace sink when `GITAVERSE_PEN_TRACE` names a file. Does nothing when it is
/// unset or empty, and only the first call does anything.
pub fn install_from_env() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let value = std::env::var(ENV).ok();
        if let Some(sink) = sink_for(value.as_deref()) {
            crate::pressure::diag::install_trace_sink(Box::new(sink));
        }
    });
}

/// One row of a trace file, as read back.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedRow {
    /// Seconds since the first row.
    pub t: f64,
    /// Where the row came from.
    pub source: TraceSource,
    /// The row's kind (`point`, `proximity`, `press`, `move`, ...).
    pub kind: String,
    /// The row's subtype.
    pub subtype: String,
    /// Position.
    pub x: f32,
    /// Position.
    pub y: f32,
    /// The window scale (GPUI rows).
    pub scale: f32,
    /// The pressure, if the row had one.
    pub pressure: Option<f32>,
    /// How the stroke matched a sample (GPUI rows).
    pub matched: Option<TraceMatch>,
    /// The pressure handed to the editor (GPUI rows).
    pub used: Option<f32>,
}

/// Reads a trace written by [`CsvTrace`]. The header line, blank lines and `#` comments are
/// skipped.
///
/// # Errors
///
/// A line that does not have the ten columns or holds a number that is not one; the message
/// names the line.
pub fn read_csv(text: &str) -> Result<Vec<ParsedRow>, String> {
    let mut rows = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line == HEADER {
            continue;
        }
        let at = |msg: &str| format!("line {}: {msg}", n + 1);
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() != 10 {
            return Err(at(&format!("{} columns, expected 10", cols.len())));
        }
        let num = |s: &str, what: &str| -> Result<f64, String> {
            s.parse::<f64>()
                .map_err(|_| at(&format!("bad {what} {s:?}")))
        };
        let opt = |s: &str, what: &str| -> Result<Option<f32>, String> {
            if s.is_empty() {
                Ok(None)
            } else {
                num(s, what).map(|v| Some(v as f32))
            }
        };
        let source = match cols[1] {
            "monitor" => TraceSource::Monitor,
            "gpui" => TraceSource::Gpui,
            other => return Err(at(&format!("bad source {other:?}"))),
        };
        let matched = match cols[8] {
            "" => None,
            "hit" => Some(TraceMatch::Hit),
            "nearest" => Some(TraceMatch::Nearest),
            "miss" => Some(TraceMatch::Miss),
            other => return Err(at(&format!("bad match {other:?}"))),
        };
        rows.push(ParsedRow {
            t: num(cols[0], "time")?,
            source,
            kind: cols[2].to_owned(),
            subtype: cols[3].to_owned(),
            x: num(cols[4], "x")? as f32,
            y: num(cols[5], "y")? as f32,
            scale: num(cols[6], "scale")? as f32,
            pressure: opt(cols[7], "pressure")?,
            matched,
            used: opt(cols[9], "used")?,
        });
    }
    Ok(rows)
}

// ------------------------------------------------------------------ replay

/// A tiny trace, to see the replay run: a pen pressing with a few hover samples before it, two
/// strokes (the second one has a pointer event the tablet sent nothing for). Used by
/// `pen_replay --synthetic` and the tests.
pub const SYNTHETIC: &str = "\
t,source,type,subtype,x,y,scale,pressure,matched,used
0.000000,monitor,point,pen,100.000,100.000,0.0000,0.0000,,
0.008000,monitor,point,pen,101.000,100.500,0.0000,0.0000,,
0.016000,monitor,point,pen,102.000,101.000,0.0000,0.2000,,
0.016500,gpui,press,,102.000,101.000,1.0000,0.2000,hit,0.2000
0.024000,monitor,point,pen,110.000,104.000,0.0000,0.4000,,
0.024500,gpui,move,,110.000,104.000,1.0000,0.4000,hit,0.4000
0.032000,monitor,point,pen,120.000,106.000,0.0000,0.7000,,
0.032500,gpui,move,,120.000,106.000,1.0000,0.7000,hit,0.7000
0.040500,gpui,move,,131.000,107.000,1.0000,,miss,0.7000
0.048000,monitor,point,pen,140.000,106.000,0.0000,0.5000,,
0.048500,gpui,move,,140.000,106.000,1.0000,0.5000,hit,0.5000
0.500000,monitor,point,pen,100.000,140.000,0.0000,0.3000,,
0.500500,gpui,press,,100.000,140.000,1.0000,0.3000,hit,0.3000
0.508000,monitor,point,pen,112.000,142.000,0.0000,0.9000,,
0.508500,gpui,move,,112.000,142.000,1.0000,0.9000,hit,0.9000
0.516000,monitor,point,pen,125.000,141.000,0.0000,0.8000,,
0.516500,gpui,move,,125.000,141.000,1.0000,0.8000,hit,0.8000
";

/// What [`replay`] made of a trace.
#[derive(Debug)]
pub struct Replay {
    /// The strokes drawn with the Pencil on a white page.
    pub image: tiny_skia::Pixmap,
    /// What each stroke's pointer events got, in order.
    pub strokes: Vec<StrokeStats>,
}

/// The side channel of a replay: the monitor rows' samples, visible once their time came.
struct ReplaySource {
    feed: std::collections::VecDeque<TabletSample>,
    visible: SampleQueue,
}

impl ReplaySource {
    fn drain(&mut self, now: Instant) {
        while self.feed.front().is_some_and(|s| s.at <= now) {
            if let Some(s) = self.feed.pop_front() {
                self.visible.push(s);
            }
        }
    }
}

impl PressureSource for ReplaySource {
    fn label(&self) -> String {
        "trace replay".to_owned()
    }
    fn is_hardware(&self) -> bool {
        true
    }
    fn begin_stroke(&mut self, _: (f32, f32), now: Instant) {
        self.drain(now);
        self.visible.begin_stroke();
    }
    fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
        self.drain(now);
        self.visible.take(pos, scale, now).map(|s| s.pen)
    }
    fn event_time(&self) -> Option<Instant> {
        self.visible.event_time()
    }
}

/// Feeds a trace through the pressure pipeline and the editor the way the view does: each
/// monitor row with a pressure becomes a tablet sample (position in physical pixels), each
/// `press` row of the GPUI source starts a stroke and each `move` row extends it. Draws with
/// the Pencil.
///
/// # Errors
///
/// The trace has no GPUI rows, or the page cannot be allocated.
pub fn replay(rows: &[ParsedRow]) -> Result<Replay, String> {
    let gpui: Vec<&ParsedRow> = rows
        .iter()
        .filter(|r| r.source == TraceSource::Gpui && matches!(r.kind.as_str(), "press" | "move"))
        .collect();
    if gpui.is_empty() {
        return Err("the trace has no gpui press or move rows".to_owned());
    }
    let t_min = rows.iter().map(|r| r.t).fold(f64::INFINITY, f64::min);
    let t0 = Instant::now();
    let at = |t: f64| t0 + Duration::from_secs_f64((t - t_min).max(0.0));
    let feed = rows
        .iter()
        .filter(|r| r.source == TraceSource::Monitor)
        .filter_map(|r| {
            let pressure = r.pressure?;
            Some(TabletSample {
                x: r.x,
                y: r.y,
                pen: PenSample {
                    pressure,
                    tilt: None,
                },
                at: at(r.t),
                time: Some(at(r.t)),
            })
        })
        .collect();
    let mut input = PenInput::with_hardware(Box::new(ReplaySource {
        feed,
        visible: SampleQueue::default(),
    }));
    // The page: the strokes' bounding box with a margin, at the window's logical scale.
    let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for r in &gpui {
        lo = (lo.0.min(r.x), lo.1.min(r.y));
        hi = (hi.0.max(r.x), hi.1.max(r.y));
    }
    let margin = 40.0;
    let (w, h) = (
        ((hi.0 - lo.0) + 2.0 * margin).ceil().clamp(64.0, 4096.0),
        ((hi.1 - lo.1) + 2.0 * margin).ceil().clamp(64.0, 4096.0),
    );
    let mut d = Drawing::new(w as u32, h as u32);
    d.background = Rgb8::WHITE;
    let mut editor = Editor::new(Notebook::from_drawing(d), (w, h));
    editor.set_tool(Tool::Brush(BrushKind::Pencil));
    editor.view.zoom = 1.0;
    editor.ensure_cache();
    let canvas = |r: &ParsedRow| (r.x - lo.0 + margin, r.y - lo.1 + margin);
    let mut strokes = Vec::new();
    let mut open = false;
    for r in gpui {
        let now = at(r.t);
        let pos = (r.x, r.y);
        let scale = if r.scale > 0.0 { r.scale } else { 1.0 };
        if r.kind == "press" || !open {
            if open {
                editor.end_stroke();
                strokes.push(input.stroke_stats().clone());
            }
            input.begin_stroke(pos, now);
            let pen = input.sample(pos, scale, now);
            let when = input.event_time().unwrap_or(now);
            open = editor.begin_stroke(canvas(r), pen, when).is_ok();
        } else {
            let pen = input.sample(pos, scale, now);
            let when = input.event_time().unwrap_or(now);
            editor.extend_stroke(canvas(r), pen, when);
            if let Some(first) = input.take_first_pressure() {
                editor.correct_first_pressure(first);
            }
        }
    }
    if open {
        editor.end_stroke();
        strokes.push(input.stroke_stats().clone());
    }
    let image = crate::export::render_flat(editor.drawing(), 1.0, true)
        .ok_or_else(|| "the page could not be drawn".to_owned())?;
    Ok(Replay { image, strokes })
}

#[cfg(test)]
#[allow(clippy::float_cmp, clippy::unwrap_used, reason = "test data")]
mod tests {
    use super::*;

    fn row(at: Instant, source: TraceSource, kind: &'static str) -> TraceRow {
        TraceRow {
            at,
            source,
            kind,
            subtype: String::new(),
            x: 10.5,
            y: 20.25,
            scale: 0.0,
            pressure: Some(0.42),
            matched: None,
            used: None,
        }
    }

    #[test]
    fn rows_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!("gitaverse-pen-trace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trace.csv");
        let _ = std::fs::remove_file(&path);
        let t0 = Instant::now();
        {
            let mut sink = CsvTrace::create(&path).unwrap();
            let mut a = row(t0, TraceSource::Monitor, "point");
            a.subtype = "Wacom, pen".to_owned();
            sink.row(&a);
            let mut b = row(t0 + Duration::from_millis(12), TraceSource::Gpui, "press");
            b.scale = 2.0;
            b.matched = Some(TraceMatch::Miss);
            b.pressure = None;
            b.used = Some(0.3);
            sink.row(&b);
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(HEADER));
        let rows = read_csv(&text).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].t, 0.0);
        assert_eq!(rows[0].source, TraceSource::Monitor);
        assert_eq!(rows[0].subtype, "Wacom  pen");
        assert_eq!(rows[0].pressure, Some(0.42));
        assert_eq!(rows[0].matched, None);
        assert_eq!(rows[0].used, None);
        assert!((rows[1].t - 0.012).abs() < 1e-6);
        assert_eq!(rows[1].source, TraceSource::Gpui);
        assert_eq!(rows[1].kind, "press");
        assert_eq!(rows[1].scale, 2.0);
        assert_eq!(rows[1].pressure, None);
        assert_eq!(rows[1].matched, Some(TraceMatch::Miss));
        assert_eq!(rows[1].used, Some(0.3));
        // Appending again does not repeat the header.
        drop(CsvTrace::create(&path).unwrap());
        let again = std::fs::read_to_string(&path).unwrap();
        assert_eq!(again.matches(HEADER).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_flush_writes_the_buffered_rows_while_the_sink_lives() {
        // The process-wide sink is never dropped: the stroke's end flushes it.
        let dir =
            std::env::temp_dir().join(format!("gitaverse-pen-trace-flush-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trace.csv");
        let _ = std::fs::remove_file(&path);
        let t0 = Instant::now();
        let mut sink = CsvTrace::create(&path).unwrap();
        for i in 0..3u64 {
            sink.row(&row(
                t0 + Duration::from_millis(i),
                TraceSource::Gpui,
                "move",
            ));
        }
        let before = std::fs::read_to_string(&path).unwrap();
        assert_eq!(read_csv(&before).unwrap().len(), 0);
        TraceSink::flush(&mut sink);
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(read_csv(&after).unwrap().len(), 3);
        drop(sink);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn formatting_is_fixed_and_empty_for_none() {
        let t0 = Instant::now();
        let mut r = row(t0, TraceSource::Gpui, "move");
        r.pressure = None;
        r.matched = Some(TraceMatch::Nearest);
        r.used = Some(0.5);
        r.scale = 1.0;
        assert_eq!(
            format_row(1.5, &r),
            "1.500000,gpui,move,,10.500,20.250,1.0000,,nearest,0.5000"
        );
    }

    #[test]
    fn an_unset_or_empty_variable_makes_no_sink() {
        assert!(sink_for(None).is_none());
        assert!(sink_for(Some("")).is_none());
        assert!(sink_for(Some("  ")).is_none());
    }

    #[test]
    fn the_synthetic_trace_replays() {
        let rows = read_csv(SYNTHETIC).unwrap();
        let replay = replay(&rows).unwrap();
        assert_eq!(replay.strokes.len(), 2);
        for stats in &replay.strokes {
            assert_eq!(
                stats.events,
                stats.hardware + stats.filled + stats.simulated
            );
            assert!(stats.events >= 3);
            assert_eq!(stats.simulated, 0, "{stats:?}");
        }
        // The first stroke pressed at 0.2 and reached 0.7.
        let first = &replay.strokes[0];
        assert!(first.pressure_max.unwrap() >= 0.69, "{first:?}");
        assert!(
            replay.image.pixels().iter().any(|p| p.red() < 250),
            "something was drawn"
        );
    }

    #[test]
    fn a_trace_without_gpui_rows_is_refused() {
        let rows = read_csv("0.0,monitor,point,pen,1,1,0,0.5,,").unwrap();
        assert!(replay(&rows).is_err());
    }

    #[test]
    fn a_bad_line_is_named() {
        let err = read_csv("1,2,3").unwrap_err();
        assert!(err.contains("line 1"), "{err}");
        let err = read_csv(&format!("{HEADER}\nx,gpui,move,,1,1,1,,,\n")).unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }
}

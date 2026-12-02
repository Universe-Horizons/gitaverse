//! The pen trace: `GITAVERSE_PEN_TRACE=<file.csv>` appends one row per tablet event (the macOS
//! monitor or the X11 side channel) and one per pointer event GPUI delivered to the stroke, as
//! the pressure pipeline sees them ([`crate::pressure::diag`]). A trace from a user's tablet is
//! reproduced here with `cargo run -p gitaverse-ui-imagination --example pen_replay`.
//!
//! The columns are `t,source,type,subtype,x,y,scale,pressure,matched,used,tablet,nsevent`: `t`
//! is the seconds since the first row (six decimals), `source` is `monitor` or `gpui`, `type`
//! the row's kind, `matched` is `hit`, `nearest`, `miss` or empty, and `pressure` and `used`
//! are empty when there is none. Numbers have a fixed number of decimals, so the same input
//! gives the same file.
//!
//! Pressures have six decimals, enough to tell every one of a tablet point's 65,536 levels
//! apart (a level is 0.000015) and so to see whether a pen's pressure arrived in fine steps or
//! on the 256-step grid (multiples of 1/255, 0.003922). The last two columns are filled on the
//! rows of a macOS tablet point only, with the two pressures the event carried: `tablet`, the
//! tablet point's own (16 bits; empty when the event had none to read), and `nsevent`,
//! `NSEvent`'s (8 bits on a pen's mouse events). `pressure` is `tablet` when that is above 0
//! and no more than one 8-bit step (1/255) from `nsevent` (or `nsevent` is 0), else `nsevent`,
//! clamped to 0..=1. A row whose two pressures were farther apart, so that `nsevent` was used
//! although `tablet` had a value, ends its `subtype` with `apart` (`7 tip apart`).
//!
//! Traces written before those two columns existed have ten columns and four decimals in
//! their pressures. [`read_csv`] reads both, and a file may hold both: appending to an older
//! trace writes the new header line before the new rows.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "trace values are small; a pressure or a pixel position fits an f32"
)]

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{BufRead as _, BufReader, BufWriter, Read as _, Write as _};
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
pub const HEADER: &str = "t,source,type,subtype,x,y,scale,pressure,matched,used,tablet,nsevent";

/// The header of traces written before the `tablet` and `nsevent` columns existed: their rows
/// have ten columns.
pub const HEADER_10: &str = "t,source,type,subtype,x,y,scale,pressure,matched,used";

/// How much of a file's first line is read to see whether it is [`HEADER`].
const FIRST_LINE_MAX: u64 = 256;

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
    /// Appends to `path` (created if missing). The header is written into an empty file, and
    /// into one that starts with another header (a trace written before the `tablet` and
    /// `nsevent` columns existed), so the rows after it are named.
    ///
    /// # Errors
    ///
    /// The file cannot be opened, read or written.
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        // The start of the first line, as bytes: a file that is not text, or whose first line
        // is longer than any header, gets the header like any other.
        let mut first = Vec::new();
        BufReader::new(&file)
            .take(FIRST_LINE_MAX)
            .read_until(b'\n', &mut first)?;
        let mut out = BufWriter::new(file);
        if first.trim_ascii_end() != HEADER.as_bytes() {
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
    // Six decimals: a 16-bit pressure level is 0.000015.
    let opt = |v: Option<f32>| v.map_or_else(String::new, |v| format!("{v:.6}"));
    let mut line = String::new();
    let _ = write!(
        line,
        "{t:.6},{source},{},{subtype},{:.3},{:.3},{:.4},{},{matched},{},{},{}",
        row.kind,
        row.x,
        row.y,
        row.scale,
        opt(row.pressure),
        opt(row.used),
        opt(row.tablet),
        opt(row.nsevent),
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
    /// The tablet point's own pressure as the event carried it (rows of a macOS tablet point;
    /// `None` in a trace written before the column existed).
    pub tablet: Option<f32>,
    /// `NSEvent`'s pressure of the same event (rows of a macOS tablet point; `None` in a trace
    /// written before the column existed).
    pub nsevent: Option<f32>,
}

/// Reads a trace written by [`CsvTrace`]. Header lines (also the one of older traces, and one
/// in the middle of a file that was appended to), blank lines and `#` comments are skipped. A
/// row has the twelve columns of [`HEADER`], or the ten of a trace written before `tablet` and
/// `nsevent` existed ([`HEADER_10`]), which are then `None`.
///
/// # Errors
///
/// A line that has neither ten nor twelve columns, or holds a number that is not one; the
/// message names the line.
pub fn read_csv(text: &str) -> Result<Vec<ParsedRow>, String> {
    let mut rows = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line == HEADER || line == HEADER_10 {
            continue;
        }
        let at = |msg: &str| format!("line {}: {msg}", n + 1);
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() != 10 && cols.len() != 12 {
            return Err(at(&format!(
                "{} columns, expected 12 (or the 10 of an older trace)",
                cols.len()
            )));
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
            tablet: opt(cols.get(10).copied().unwrap_or(""), "tablet pressure")?,
            nsevent: opt(cols.get(11).copied().unwrap_or(""), "NSEvent pressure")?,
        });
    }
    Ok(rows)
}

// ------------------------------------------------------------------ replay

/// A tiny trace, to see the replay run: a pen pressing with a few hover samples before it, two
/// strokes (the second one has a pointer event the tablet sent nothing for). Used by
/// `pen_replay --synthetic` and the tests. It is kept in the ten-column form of traces written
/// before the `tablet` and `nsevent` columns existed, which must keep replaying.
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
#[allow(
    clippy::float_cmp,
    clippy::unwrap_used,
    clippy::cast_precision_loss,
    reason = "test data"
)]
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
            tablet: None,
            nsevent: None,
        }
    }

    /// A stroke of 40 pen samples 5 ms apart pressing from 0.2 to 0.8, as trace text: each
    /// sample's monitor row, then the pointer event that took it. `pressure(i)` is sample
    /// `i`'s, and `line` writes one row.
    fn stroke_trace(
        pressure: impl Fn(u32) -> f32,
        line: impl Fn(f64, &TraceRow) -> String,
    ) -> String {
        let t0 = Instant::now();
        let mut text = String::new();
        for i in 0..40u32 {
            let p = pressure(i);
            let t = f64::from(i) * 0.005;
            let mut sample = row(t0, TraceSource::Monitor, "point");
            sample.subtype = "7 tip".to_owned();
            (sample.x, sample.y) = (100.0 + i as f32, 100.0);
            sample.pressure = Some(p);
            let pointer = TraceRow {
                source: TraceSource::Gpui,
                kind: if i == 0 { "press" } else { "move" },
                subtype: String::new(),
                scale: 1.0,
                matched: Some(TraceMatch::Hit),
                used: Some(p),
                ..sample.clone()
            };
            // Only a macOS tablet point's row names the event's two pressures.
            sample.tablet = Some(p);
            sample.nsevent = Some((p * 255.0).floor() / 255.0);
            text.push_str(&line(t, &sample));
            text.push('\n');
            text.push_str(&line(t + 0.0002, &pointer));
            text.push('\n');
        }
        text
    }

    /// A row as traces had it before the `tablet` and `nsevent` columns: ten columns, four
    /// decimals in the pressures.
    fn line_10(t: f64, row: &TraceRow) -> String {
        let full = format_row(t, row);
        let cols: Vec<&str> = full.split(',').collect();
        let short = |v: &str| {
            v.parse::<f64>()
                .map_or_else(|_| String::new(), |v| format!("{v:.4}"))
        };
        format!(
            "{},{},{}",
            cols[..7].join(","),
            short(cols[7]),
            [cols[8].to_owned(), short(cols[9])].join(",")
        )
    }

    /// Sample `i` of a press from 0.2 to 0.8 on a tablet with `levels` + 1 pressure levels.
    fn press(levels: u32) -> impl Fn(u32) -> f32 {
        move |i| {
            let p = 0.2 + 0.6 * f64::from(i) / 39.0 + 0.000_123;
            ((p * f64::from(levels)).floor() / f64::from(levels)) as f32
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
        assert_eq!((rows[0].tablet, rows[0].nsevent), (None, None));
        assert_eq!((rows[1].tablet, rows[1].nsevent), (None, None));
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
            "1.500000,gpui,move,,10.500,20.250,1.0000,,nearest,0.500000,,"
        );
    }

    #[test]
    fn a_tablet_points_row_keeps_both_pressures_to_the_16_bit_level() {
        let t0 = Instant::now();
        // Level 8090 of 65,535, and what `NSEvent` says of the same press: 31 of 255.
        let level = |k: u16| (f64::from(k) / 65_535.0) as f32;
        let mut r = row(t0, TraceSource::Monitor, "point");
        r.subtype = "7 tip".to_owned();
        r.pressure = Some(level(8090));
        r.tablet = Some(level(8090));
        r.nsevent = Some(31.0 / 255.0);
        assert_eq!(
            format_row(0.0, &r),
            "0.000000,monitor,point,7 tip,10.500,20.250,0.0000,0.123445,,,0.123445,0.121569"
        );
        // They come back as written.
        let rows = read_csv(&format_row(0.0, &r)).unwrap();
        assert_eq!(rows[0].pressure, Some(0.123_445));
        assert_eq!(rows[0].tablet, Some(0.123_445));
        assert_eq!(rows[0].nsevent, Some(0.121_569));
        // Neighbouring levels are written apart, so the steps can be read off the file: all
        // 65,536 of them.
        let mut written = move |k: u16| {
            r.pressure = Some(level(k));
            let line = format_row(0.0, &r);
            line.split(',').nth(7).unwrap().to_owned()
        };
        assert_eq!(
            [written(8089), written(8090), written(8091)],
            ["0.123430", "0.123445", "0.123461"]
        );
        let all: std::collections::BTreeSet<String> = (0..=u16::MAX).map(written).collect();
        assert_eq!(all.len(), 65_536);
    }

    #[test]
    fn a_trace_written_before_the_two_columns_still_reads() {
        // The built-in trace is one: ten columns under the old header.
        assert!(SYNTHETIC.starts_with(HEADER_10));
        assert!(!SYNTHETIC.contains(HEADER));
        let rows = read_csv(SYNTHETIC).unwrap();
        assert_eq!(rows.len(), 17);
        assert!(
            rows.iter()
                .all(|r| r.tablet.is_none() && r.nsevent.is_none())
        );
        assert_eq!(rows[2].pressure, Some(0.2));
        assert_eq!(rows[3].used, Some(0.2));
        // A row with eleven columns is neither form.
        let err = read_csv("0.0,monitor,point,pen,1,1,0,0.5,,,0.5").unwrap_err();
        assert!(
            err.contains("line 1") && err.contains("11 columns"),
            "{err}"
        );
    }

    #[test]
    fn appending_to_an_older_trace_names_the_new_rows() {
        let dir =
            std::env::temp_dir().join(format!("gitaverse-pen-trace-older-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("trace.csv");
        let older =
            format!("{HEADER_10}\n0.000000,monitor,point,pen,1.000,2.000,0.0000,0.6510,,\n");
        std::fs::write(&path, &older).unwrap();
        let t0 = Instant::now();
        {
            let mut sink = CsvTrace::create(&path).unwrap();
            let mut r = row(t0, TraceSource::Monitor, "point");
            r.tablet = Some(0.654_307);
            r.nsevent = Some(166.0 / 255.0);
            sink.row(&r);
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // The older rows are untouched, and the new header comes before the new row.
        assert!(text.starts_with(&older));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[2], HEADER);
        let rows = read_csv(&text).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].pressure, rows[0].tablet), (Some(0.651), None));
        assert_eq!(rows[1].tablet, Some(0.654_307));
        assert_eq!(rows[1].nsevent, Some(0.650_98));
        // A file that already starts with the current header gets none.
        let path = dir.join("current.csv");
        drop(CsvTrace::create(&path).unwrap());
        drop(CsvTrace::create(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{HEADER}\n")
        );
        // A file that is not text, without a line end in sight, is appended to all the same.
        let path = dir.join("other.bin");
        let bytes = vec![0xff_u8; 4096];
        std::fs::write(&path, &bytes).unwrap();
        drop(CsvTrace::create(&path).unwrap());
        let after = std::fs::read(&path).unwrap();
        assert_eq!(after.len(), bytes.len() + HEADER.len() + 1);
        assert!(after.starts_with(&bytes));
        assert!(after.ends_with(format!("{HEADER}\n").as_bytes()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replayed_stroke_says_how_its_pressures_were_stepped() {
        use crate::pressure::diag::PressureSteps;
        let steps = |text: &str| {
            let replay = replay(&read_csv(text).unwrap()).unwrap();
            assert_eq!(replay.strokes.len(), 1);
            let stats = &replay.strokes[0];
            assert_eq!((stats.events, stats.hardware), (40, 40), "{stats:?}");
            stats.pressure_steps()
        };
        // A pen whose 16 bits arrived, and the same press read in 8 bits.
        assert_eq!(
            steps(&stroke_trace(press(65_535), format_row)),
            Some(PressureSteps::Fine)
        );
        assert_eq!(
            steps(&stroke_trace(press(255), format_row)),
            Some(PressureSteps::Coarse)
        );
        // An older trace has four decimals: an 8-bit pressure rounded to them still counts
        // as on the 256-step grid, so the replay says of it what the app would have said.
        let older = stroke_trace(press(255), line_10);
        assert!(older.lines().all(|l| l.split(',').count() == 10), "{older}");
        assert!(older.contains(",0.2000,,") && older.contains(",0.7843,hit,0.7843"));
        assert_eq!(steps(&older), Some(PressureSteps::Coarse));
        assert_eq!(
            steps(&stroke_trace(press(65_535), line_10)),
            Some(PressureSteps::Fine)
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

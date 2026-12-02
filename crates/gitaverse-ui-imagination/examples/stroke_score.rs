//! The stroke scorecard: measures real, recorded strokes and what the engine makes of them.
//!
//! Loads a `drawing.json` (by default the recorded sheet, `tests/fixtures/real_strokes`),
//! feeds every stroke's points to the editor again as pen input (`Editor::begin_stroke`,
//! `extend_stroke`, `end_stroke`, a sample every 5 ms, each stroke with its own brush, size,
//! opacity, colour and dynamics, unrotated at the zoom given) and prints the scorecard twice
//! side by side: for the input and for the strokes the engine stored. Then it prints how far
//! the stored strokes are from the input's. Run it before and after a change to the pressure
//! curve, the stabilizer, the minimum point distance or the brush laws: the difference
//! between the two prints is what the change does to a real hand's strokes.
//!
//! ```text
//! cargo run --release -p gitaverse-ui-imagination --example stroke_score -- \
//!   [<drawing.json>] [--smoothing <0-100>] [--firmness <0-1>] [--min-pressure <0-0.9>] \
//!   [--zoom <0.05-32>] [--out <folder>]
//! ```
//!
//! - `--smoothing`: every brush's Smoothing as the side panel shows it (20 by default; 0
//!   stores the pen's samples raw).
//! - `--firmness`, `--min-pressure`: the Pen popover's pressure curve as the settings keep it
//!   (0.5 and 0 by default: the linear curve without a minimum; 0 is soft, 1 firm).
//! - `--zoom`: view pixels per canvas pixel (1 by default). The stabilizer and the minimum
//!   point distance work in view pixels; from 8 the editor keeps every point of the input.
//! - `--out`: also writes each page as the input draws it (`input.png`) and as the stored
//!   strokes draw it (`stored.png`; `input-2.png`, `stored-2.png` and so on for more pages),
//!   and the stored strokes as a sheet of their own (`drawing.json`, with the input's
//!   `groups.json`): the app opens it, two of them compare line by line (one stroke per line),
//!   and the scorecard reads it again.
//!
//! The measures are those of `tests/support/scorecard` (shared with
//! `tests/stroke_quality.rs`, which holds them to the reference values of the recorded
//! sheet); the crate README's "Stroke scorecard" says what each one means. A `groups.json`
//! beside the drawing (one group name for each stroke) names the line samples: the strokes of
//! its `lines` group get their turning and tremor measured.
//!
//! A release build is the one to use: the editor draws the live stroke at every sample, which
//! is slow unoptimized.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a developer tool that prints"
)]

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use gitaverse_ui_imagination::feel::{MAX_MIN_PRESSURE, PressureCurve};
use gitaverse_ui_imagination::model::{BrushKind, Notebook};
use gitaverse_ui_imagination::transform::{MAX_ZOOM, MIN_ZOOM};
use gitaverse_ui_imagination::{export, format};

#[path = "../tests/support/scorecard/mod.rs"]
mod scorecard;

use scorecard::{DRAWING, FIXTURE, GROUPS, Replay, Scorecard, Shape, Sheet, fixture_dir, report};

const USAGE: &str = "usage: stroke_score [<drawing.json>] [--smoothing <0-100>] \
                     [--firmness <0-1>] [--min-pressure <0-0.9>] [--zoom <0.05-32>] \
                     [--out <folder>]";

/// What the command line asks for.
struct Options {
    /// The drawing to score (`None`: the recorded sheet).
    drawing: Option<PathBuf>,
    /// How its strokes are replayed.
    replay: Replay,
    /// The folder the pictures and the stored sheet are written to.
    out: Option<PathBuf>,
}

/// The value of flag `name`: a number in `range`.
fn number(name: &str, value: Option<String>, range: RangeInclusive<f32>) -> Result<f32, String> {
    let text = value.ok_or_else(|| format!("{name} needs a value"))?;
    match text.parse::<f32>() {
        Ok(v) if range.contains(&v) => Ok(v),
        _ => Err(format!(
            "{name} takes a number from {} to {}, not {text}",
            range.start(),
            range.end()
        )),
    }
}

/// Reads the command line; `Ok(None)` when it asks for the usage.
fn options(mut args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut replay = Replay::default();
    let (mut firmness, mut min) = (replay.curve.firmness, replay.curve.min);
    let (mut drawing, mut out) = (None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoothing" => replay.smoothing = number(&arg, args.next(), 0.0..=100.0)? / 100.0,
            "--firmness" => firmness = number(&arg, args.next(), 0.0..=1.0)?,
            "--min-pressure" => min = number(&arg, args.next(), 0.0..=MAX_MIN_PRESSURE)?,
            "--zoom" => replay.zoom = number(&arg, args.next(), MIN_ZOOM..=MAX_ZOOM)?,
            "--out" => {
                let folder = args.next().ok_or("--out needs a folder")?;
                out = Some(PathBuf::from(folder));
            }
            "-h" | "--help" => return Ok(None),
            flag if flag.starts_with('-') => return Err(format!("unknown flag {flag}")),
            path => {
                if drawing.replace(PathBuf::from(path)).is_some() {
                    return Err("one drawing at a time".to_owned());
                }
            }
        }
    }
    replay.curve = PressureCurve::new(firmness, min);
    Ok(Some(Options {
        drawing,
        replay,
        out,
    }))
}

/// Writes `bytes` to `file` and says so.
fn write(file: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(file, bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    println!("wrote {}", file.display());
    Ok(())
}

/// Writes each page of `notebook` on its paper as `<name>.png` (`<name>-2.png` and so on for
/// the pages after the first) in `folder`.
fn write_pages(notebook: &Notebook, folder: &Path, name: &str) -> Result<(), String> {
    for (i, page) in notebook.pages.iter().enumerate() {
        let png = export::render_flat(&page.drawing, 1.0, true)
            .and_then(|pixmap| export::encode_rgba_png(&pixmap))
            .ok_or_else(|| format!("page {} could not be drawn", i + 1))?;
        let file = if i == 0 {
            format!("{name}.png")
        } else {
            format!("{name}-{}.png", i + 1)
        };
        write(&folder.join(file), &png)?;
    }
    Ok(())
}

/// Whether `a` and `b` are one file (both exist and resolve to the same path).
fn same_file(a: &Path, b: &Path) -> bool {
    matches!(
        (std::fs::canonicalize(a), std::fs::canonicalize(b)),
        (Ok(a), Ok(b)) if a == b
    )
}

/// How many strokes of each brush `card` counts, in words.
fn brushes(card: &Scorecard) -> String {
    let parts: Vec<String> = BrushKind::ALL
        .iter()
        .filter(|brush| card.brushes[brush.index()] > 0)
        .map(|brush| format!("{} {}", card.brushes[brush.index()], brush.as_str()))
        .collect();
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(", ")
    }
}

/// Scores the drawing `options` names and writes what they ask for.
fn run(options: &Options) -> Result<(), String> {
    let (sheet, path, shown) = match &options.drawing {
        Some(path) => (Sheet::load(path)?, path.clone(), path.display().to_string()),
        None => (
            Sheet::fixture()?,
            fixture_dir().join(DRAWING),
            format!("{FIXTURE}/{DRAWING}"),
        ),
    };
    // The stored sheet is written as `drawing.json` too: never over the one being read.
    let stored_sheet = options.out.as_ref().map(|folder| folder.join(DRAWING));
    if let Some(file) = stored_sheet.as_ref().filter(|file| same_file(file, &path)) {
        return Err(format!(
            "{} is the drawing being read: give --out another folder",
            file.display()
        ));
    }
    let stored = options.replay.run(&sheet.notebook)?;
    let lines = sheet.lines();
    let input = Scorecard::of_notebook(&sheet.notebook, &lines);
    println!("stroke scorecard");
    println!("drawing  {shown}");
    println!("strokes  {}", brushes(&input));
    println!("replay   {}", options.replay.describe());
    if sheet.groups.is_none() {
        println!("lines    none: no groups.json beside the drawing names the line samples");
    }
    println!();
    print!(
        "{}",
        report::text(
            &input,
            &Scorecard::of_notebook(&stored, &lines),
            &Shape::of_notebooks(&sheet.notebook, &stored),
        )
    );
    if let (Some(folder), Some(file)) = (&options.out, &stored_sheet) {
        std::fs::create_dir_all(folder)
            .map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
        println!();
        write_pages(&sheet.notebook, folder, "input")?;
        write_pages(&stored, folder, "stored")?;
        write(file, format::to_json(&stored).as_bytes())?;
        if let Some(groups) = &sheet.groups {
            let names: Vec<String> = groups
                .iter()
                .map(|name| serde_json::Value::from(name.as_str()).to_string())
                .collect();
            let text = format!("[{}]\n", names.join(", "));
            write(&folder.join(GROUPS), text.as_bytes())?;
        }
    }
    Ok(())
}

fn main() {
    let options = match options(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(why) => {
            eprintln!("{why}\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(why) = run(&options) {
        eprintln!("{why}");
        std::process::exit(1);
    }
}

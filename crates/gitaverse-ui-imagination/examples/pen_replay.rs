//! Reproduces a pen trace here: feeds a `GITAVERSE_PEN_TRACE` CSV through the pressure
//! pipeline and the editor as the view does (a GPUI `press` row starts a stroke, `move` rows
//! extend it, monitor rows are the tablet's samples), writes the Pencil strokes as a PNG and
//! prints each stroke's counts (events = pen + filled + simulated), its events per second, its
//! pressure range and whether the pen's pressures came in fine steps or in 256 steps only. It
//! reads traces with and without the `tablet` and `nsevent` columns.
//!
//! ```text
//! cargo run -p gitaverse-ui-imagination --example pen_replay -- <trace.csv> <outdir>
//! cargo run -p gitaverse-ui-imagination --example pen_replay -- --synthetic <outdir>
//! ```
//!
//! Record a trace with `GITAVERSE_PEN_TRACE=~/pen.csv` (see `gitaverse_ui_imagination::pen_trace`).

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::exit,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    missing_docs,
    reason = "a developer tool that prints"
)]

use std::path::PathBuf;

use gitaverse_ui_imagination::pen_trace::{SYNTHETIC, read_csv, replay};
use gitaverse_ui_imagination::view::steps_text;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (name, text, out) = match args.as_slice() {
        [flag, out] if flag == "--synthetic" => (
            "synthetic".to_owned(),
            SYNTHETIC.to_owned(),
            PathBuf::from(out),
        ),
        [csv, out] => {
            let text = std::fs::read_to_string(csv).unwrap_or_else(|e| {
                eprintln!("cannot read {csv}: {e}");
                std::process::exit(1);
            });
            let stem = PathBuf::from(csv)
                .file_stem()
                .map_or_else(|| "trace".to_owned(), |s| s.to_string_lossy().into_owned());
            (stem, text, PathBuf::from(out))
        }
        _ => {
            eprintln!(
                "usage: pen_replay <trace.csv> <outdir>   |   pen_replay --synthetic <outdir>"
            );
            std::process::exit(2);
        }
    };
    let rows = read_csv(&text).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let result = replay(&rows).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    std::fs::create_dir_all(&out).unwrap();
    let mut flat = Vec::with_capacity(result.image.data().len() * 3 / 4);
    for c in result.image.pixels() {
        let c = c.demultiply();
        let a = f32::from(c.alpha()) / 255.0;
        for v in [c.red(), c.green(), c.blue()] {
            flat.push((f32::from(v) * a + 255.0 * (1.0 - a)).round() as u8);
        }
    }
    let png = out.join(format!("{name}.png"));
    image::save_buffer(
        &png,
        &flat,
        result.image.width(),
        result.image.height(),
        image::ColorType::Rgb8,
    )
    .unwrap();
    println!(
        "{} rows, {} strokes -> {}",
        rows.len(),
        result.strokes.len(),
        png.display()
    );
    for (i, s) in result.strokes.iter().enumerate() {
        let range = match (s.pressure_min, s.pressure_max) {
            (Some(lo), Some(hi)) => format!("{lo:.2}-{hi:.2}"),
            _ => "none".to_owned(),
        };
        let rate = match (s.duration(), s.rate()) {
            (Some(d), Some(r)) => format!("{r:.0} a second over {:.3} s", d.as_secs_f64()),
            _ => "too short to time".to_owned(),
        };
        println!(
            "stroke {}: {} events = {} pen + {} filled + {} simulated ({rate}); pressure {range} before the curve{}; first point corrected to {}",
            i + 1,
            s.events,
            s.hardware,
            s.filled,
            s.simulated,
            steps_text(s.pressure_steps()),
            s.first_corrected
                .map_or_else(|| "-".to_owned(), |p| format!("{p:.2}")),
        );
    }
}

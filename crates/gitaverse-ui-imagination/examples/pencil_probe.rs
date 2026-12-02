//! Pencil evidence: renders engine-3 pencil strokes (and the same input with engine 2) through
//! the stroke renderer at several scales and writes them as PNGs, with a few numbers printed.
//!
//! ```text
//! cargo run -p gitaverse-ui-imagination --example pencil_probe -- /path/to/out
//! ```
//!
//! Cases (each `<case>_e3.png` and `<case>_e2.png`):
//!
//! - `scales_<scale>`: pencil lines of size 3 and 10 with pressure rising from 0.1 to 0.6 (the
//!   judge's scales probe), at 1, 2, 4 and 8 render pixels per canvas pixel;
//! - `zigzag_<scale>`: a quick zig-zag like the one in the user's photo, at 1 and 3.6 (180 %
//!   on a Retina screen);
//! - `hand_<scale>`: cursive handwriting at 1, 3.6 and 8;
//! - `passes_<scale>`: one and two full-pressure passes, and a writing grip, at 1 and 4;
//! - `lift_8`: the end of a line where the pen lifts, at 8.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a probe printed for a person"
)]

use std::path::{Path, PathBuf};

use gitaverse_ui_imagination::model::{
    BrushKind, Dynamics, Engine, PressureDrives, Rgb8, Stroke, StrokePoint,
};
use gitaverse_ui_imagination::raster::render_stroke_scaled;
use tiny_skia::{Color, Pixmap};

/// A pencil stroke of `size` through `points` (canvas px, pressure) with `engine`.
fn pencil(points: &[(f32, f32, f32)], size: f32, engine: Engine) -> Stroke {
    Stroke {
        brush: BrushKind::Pencil,
        color: Rgb8::new(29, 29, 31),
        size,
        opacity: 1.0,
        points: points
            .iter()
            .map(|(x, y, p)| StrokePoint::new(*x, *y, *p))
            .collect(),
        fill: None,
        dynamics: Some(Dynamics {
            pressure: PressureDrives::Both,
            tilt: false,
            engine,
            taper: false,
            taper_length: gitaverse_ui_imagination::model::TaperLength::DEFAULT,
        }),
    }
}

/// `len + 1` points along `along(t)` for t in 0..=1, with pressure `pressure(t)`.
fn path(
    len: usize,
    along: impl Fn(f32) -> (f32, f32),
    pressure: impl Fn(f32) -> f32,
) -> Vec<(f32, f32, f32)> {
    (0..=len)
        .map(|i| {
            let t = i as f32 / len as f32;
            let (x, y) = along(t);
            (x, y, pressure(t))
        })
        .collect()
}

/// Renders `strokes` on white paper of `w` × `h` canvas px at `scale` and saves it.
fn save(out: &Path, name: &str, strokes: &[Stroke], w: f32, h: f32, scale: f32) {
    let mut pm = Pixmap::new((w * scale).ceil() as u32, (h * scale).ceil() as u32).unwrap();
    pm.fill(Color::WHITE);
    for s in strokes {
        render_stroke_scaled(&mut pm, s, scale);
    }
    let rgb: Vec<u8> = pm
        .data()
        .chunks(4)
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();
    let file = out.join(format!("{name}.png"));
    image::save_buffer(&file, &rgb, pm.width(), pm.height(), image::ColorType::Rgb8).unwrap();
    // The mean darkness of the page, per canvas px (the same at every scale for one drawing).
    let dark: f32 =
        rgb.iter().map(|v| 1.0 - f32::from(*v) / 255.0).sum::<f32>() / 3.0 / (scale * scale);
    println!("{name}: {} × {}, ink {dark:.1}", pm.width(), pm.height());
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/pencil-probe"), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    for (engine, tag) in [(Engine::V3, "e3"), (Engine::V2, "e2")] {
        // The scales probe: two ramps.
        let ramps = [
            pencil(
                &path(100, |t| (20.0 + 200.0 * t, 20.0), |t| 0.1 + 0.5 * t),
                3.0,
                engine,
            ),
            pencil(
                &path(100, |t| (20.0 + 200.0 * t, 45.0), |t| 0.1 + 0.5 * t),
                10.0,
                engine,
            ),
        ];
        for scale in [1.0, 2.0, 4.0, 8.0] {
            let (x, w) = if scale > 2.0 {
                (100.0, 60.0)
            } else {
                (0.0, 240.0)
            };
            let shifted: Vec<Stroke> = ramps
                .iter()
                .map(|s| {
                    let mut s = s.clone();
                    for p in &mut s.points {
                        p.x -= x;
                    }
                    s
                })
                .collect();
            save(
                &out,
                &format!("scales_{scale}_{tag}"),
                &shifted,
                w,
                60.0,
                scale,
            );
        }
        // A quick zig-zag ending in a small loop, like the user's photo.
        let zig = pencil(
            &path(
                400,
                |t| {
                    let x = 20.0 + 160.0 * t;
                    let phase = (t * 6.0).fract();
                    let tri = if phase < 0.5 {
                        phase * 2.0
                    } else {
                        2.0 - phase * 2.0
                    };
                    (x, 60.0 - 30.0 * tri * (1.0 - 0.5 * t))
                },
                |t| 0.25 + 0.2 * (1.0 - t),
            ),
            3.0,
            engine,
        );
        for scale in [1.0, 3.6] {
            save(
                &out,
                &format!("zigzag_{scale}_{tag}"),
                std::slice::from_ref(&zig),
                200.0,
                80.0,
                scale,
            );
        }
        // Cursive handwriting: loops along a baseline, pressure swelling in the down strokes.
        let hand = pencil(
            &path(
                900,
                |t| {
                    let a = t * std::f32::consts::TAU * 6.0;
                    (
                        20.0 + 150.0 * t + 6.0 * a.sin(),
                        40.0 - 12.0 * a.cos() - 4.0 * (a * 0.5).sin(),
                    )
                },
                |t| {
                    let a = t * std::f32::consts::TAU * 6.0;
                    0.35 + 0.25 * a.sin().max(0.0) - 0.15 * t
                },
            ),
            3.0,
            engine,
        );
        for scale in [1.0, 3.6, 8.0] {
            save(
                &out,
                &format!("hand_{scale}_{tag}"),
                std::slice::from_ref(&hand),
                190.0,
                70.0,
                scale,
            );
        }
        // One and two full passes, and a writing grip.
        let full = pencil(&path(80, |t| (10.0 + 80.0 * t, 10.0), |_| 1.0), 3.0, engine);
        let once = pencil(&path(80, |t| (10.0 + 80.0 * t, 20.0), |_| 1.0), 3.0, engine);
        let grip = pencil(
            &path(80, |t| (10.0 + 80.0 * t, 30.0), |_| 0.35),
            3.0,
            engine,
        );
        for scale in [1.0, 4.0] {
            save(
                &out,
                &format!("passes_{scale}_{tag}"),
                &[full.clone(), full.clone(), once.clone(), grip.clone()],
                100.0,
                40.0,
                scale,
            );
        }
        let lift = pencil(&path(40, |t| (10.0 + 30.0 * t, 10.0), |_| 0.6), 6.0, engine);
        save(&out, &format!("lift_8_{tag}"), &[lift], 50.0, 20.0, 8.0);
    }
}

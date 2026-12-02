//! Renders the airbrush's evidence probes into a folder as PNG files, and prints their
//! measurements:
//!
//! - `rings.png`: the judge's `rings` case (three short strokes per size, four sizes, from one
//!   spot and from spots a fraction of a pixel apart) on blue-grey paper;
//! - `rings2.png`: 1, 4 and 8 taps stacked at size 380;
//! - `parallel.png`: five parallel passes a quarter of the size apart (size 80, opacity 60 %)
//!   at pressures 0.3, 0.6 and 1, engine 2 above and engine 3 below, with the stripe contrast
//!   of each band;
//! - `sky.png`: a sky band of fourteen wide passes as the judge drew it (engine 2, the saved
//!   drawing as it now renders) and the same strokes with engine 3;
//! - `flow.png`: one pass and one tap per pressure, engine 2 above and engine 3 below, with
//!   their centre coverage at opacity 1.
//!
//! ```text
//! cargo run -p gitaverse-ui-imagination --example airbrush_probe -- <folder>
//! ```

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    reason = "evidence written for a person"
)]

use std::path::{Path, PathBuf};

use gitaverse_ui_imagination::model::{
    BrushKind, Dynamics, Engine, PressureDrives, Rgb8, Stroke, StrokePoint,
};
use gitaverse_ui_imagination::preview::encode_png;
use gitaverse_ui_imagination::raster::render_stroke;
use tiny_skia::{Color, Pixmap};

fn spray(
    engine: Engine,
    size: f32,
    opacity: f32,
    color: Rgb8,
    points: &[(f32, f32, f32)],
) -> Stroke {
    Stroke {
        brush: BrushKind::Airbrush,
        color,
        size,
        opacity,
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

/// A straight pass from `(x0, y0)` to `(x1, y1)` sampled about every 3 px at pressure `p`.
fn pass(x0: f32, y0: f32, x1: f32, y1: f32, p: f32) -> Vec<(f32, f32, f32)> {
    let n = ((x1 - x0).hypot(y1 - y0) / 3.0).ceil().max(1.0) as usize;
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, p)
        })
        .collect()
}

fn paper(w: u32, h: u32, c: Rgb8) -> Pixmap {
    let mut p = Pixmap::new(w, h).unwrap();
    p.fill(Color::from_rgba8(c.r, c.g, c.b, 255));
    p
}

fn save(dir: &Path, name: &str, p: &Pixmap) {
    let path = dir.join(name);
    std::fs::write(&path, encode_png(p).unwrap()).unwrap();
    println!("wrote {}", path.display());
}

/// The alpha-equivalent darkness of pixel `(x, y)` on white paper with black spray.
fn ink(p: &Pixmap, x: i32, y: i32) -> f32 {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    1.0 - f32::from(p.data()[i]) / 255.0
}

/// The mean darkness of row `y` over columns `x0..x1`.
fn row(p: &Pixmap, y: i32, x0: i32, x1: i32) -> f32 {
    (x0..x1).map(|x| ink(p, x, y)).sum::<f32>() / (x1 - x0) as f32
}

const RINGS_PAPER: Rgb8 = Rgb8::new(0xa8, 0xbc, 0xd8);

fn rings(dir: &Path) {
    let mut img = paper(1000, 500, RINGS_PAPER);
    let sizes = [
        (380.0, Rgb8::new(0xff, 0xe9, 0xb0)),
        (260.0, Rgb8::new(0xff, 0xf0, 0xc0)),
        (160.0, Rgb8::new(0xff, 0xf8, 0xdc)),
        (90.0, Rgb8::WHITE),
    ];
    // Left: every stroke from one spot. Right: from spots a fraction of a pixel apart.
    let offsets = [
        [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
        [(0.22, 0.0), (0.59, 0.29), (0.96, 0.58)],
    ];
    for (side, cx) in [250.0f32, 750.0].into_iter().enumerate() {
        for (k, (size, color)) in sizes.iter().enumerate() {
            for (j, dx) in [4.0f32, 5.0, 6.0].into_iter().enumerate() {
                let (ox, oy) = offsets[side][j];
                let (ox, oy) = (ox - 0.11 * k as f32 * side as f32, oy);
                let s = spray(
                    Engine::V3,
                    *size,
                    1.0,
                    *color,
                    &[(cx + ox, 250.0 + oy, 1.0), (cx + ox + dx, 251.0, 1.0)],
                );
                render_stroke(&mut img, &s);
            }
        }
    }
    save(dir, "rings.png", &img);
    let mut img = paper(1500, 500, RINGS_PAPER);
    for (cx, taps) in [(250.0f32, 1), (750.0, 4), (1250.0, 8)] {
        let s = spray(
            Engine::V3,
            380.0,
            1.0,
            Rgb8::new(0xff, 0xe9, 0xb0),
            &[(cx, 250.0, 1.0)],
        );
        for _ in 0..taps {
            render_stroke(&mut img, &s);
        }
    }
    save(dir, "rings2.png", &img);
}

fn parallel(dir: &Path) {
    let mut img = paper(1200, 620, Rgb8::WHITE);
    for (band, engine) in [Engine::V2, Engine::V3].into_iter().enumerate() {
        for (col, p) in [0.3f32, 0.6, 1.0].into_iter().enumerate() {
            let (x0, y0) = (20.0 + 400.0 * col as f32, 60.0 + 300.0 * band as f32);
            for k in 0..5 {
                let y = y0 + 20.0 * k as f32;
                let s = spray(
                    engine,
                    80.0,
                    0.6,
                    Rgb8::BLACK,
                    &pass(x0, y, x0 + 360.0, y, p),
                );
                render_stroke(&mut img, &s);
            }
            // The band between the second and the fourth pass, columns away from the ends.
            let rows: Vec<f32> = (0..=40)
                .map(|d| row(&img, y0 as i32 + 20 + d, x0 as i32 + 100, x0 as i32 + 260))
                .collect();
            let (lo, hi) = rows
                .iter()
                .fold((f32::MAX, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
            let mean = rows.iter().sum::<f32>() / rows.len() as f32;
            println!(
                "parallel engine {} pressure {p}: mean {mean:.3}, stripes {:.2} %",
                engine.number(),
                (hi - lo) / mean * 100.0
            );
        }
    }
    save(dir, "parallel.png", &img);
}

/// The judge's sky band: fourteen passes of size 200 at pressure 0.9, back and forth, from
/// dark blue to light, about 30 px apart.
fn sky(dir: &Path) {
    let colors = [
        0x0046_6eb9,
        0x0046_6eb9,
        0x0050_78be,
        0x0050_78be,
        0x005b_82c3,
        0x005b_82c3,
        0x0066_8cc9,
        0x0066_8cc9,
        0x0071_96ce,
        0x0071_96ce,
        0x007c_a1d4,
        0x007c_a1d4,
        0x0087_abd9,
        0x0087_abd9,
    ];
    let ys = [
        -0.6, 35.3, 58.4, 95.7, 121.2, 154.7, 178.7, 214.4, 238.6, 275.7, 301.0, 335.4, 360.6,
        393.3,
    ];
    let mut img = paper(1600, 880, Rgb8::new(0xf6, 0xf1, 0xe6));
    for (band, engine) in [Engine::V2, Engine::V3].into_iter().enumerate() {
        let mut layer = Pixmap::new(1600, 440).unwrap();
        for (k, (c, y)) in colors.iter().zip(ys).enumerate() {
            let color = Rgb8::new((c >> 16) as u8, (c >> 8) as u8, *c as u8);
            let (x0, x1) = if k % 2 == 0 {
                (-60.0, 1660.0)
            } else {
                (1660.0, -60.0)
            };
            render_stroke(
                &mut layer,
                &spray(engine, 200.0, 1.0, color, &pass(x0, y, x1, y, 0.9)),
            );
        }
        img.draw_pixmap(
            0,
            440 * band as i32,
            layer.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }
    save(dir, "sky.png", &img);
}

fn flow(dir: &Path) {
    let mut img = paper(900, 460, Rgb8::WHITE);
    for (band, engine) in [Engine::V2, Engine::V3].into_iter().enumerate() {
        let y = 60.0 + 230.0 * band as f32;
        for (k, p) in [0.25f32, 0.5, 0.75, 1.0].into_iter().enumerate() {
            let x = 30.0 + 210.0 * k as f32;
            let s = spray(engine, 80.0, 1.0, Rgb8::BLACK, &pass(x, y, x + 150.0, y, p));
            render_stroke(&mut img, &s);
            let tap = spray(engine, 80.0, 1.0, Rgb8::BLACK, &[(x + 75.0, y + 110.0, p)]);
            render_stroke(&mut img, &tap);
            println!(
                "flow engine {} pressure {p}: pass {:.3}, tap {:.3}",
                engine.number(),
                ink(&img, (x + 75.0) as i32, y as i32),
                ink(&img, (x + 75.0) as i32, (y + 110.0) as i32)
            );
        }
    }
    save(dir, "flow.png", &img);
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    std::fs::create_dir_all(&dir).unwrap();
    rings(&dir);
    parallel(&dir);
    sky(&dir);
    flow(&dir);
}

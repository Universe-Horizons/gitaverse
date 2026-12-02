//! The gallery thumbnail (`preview.png`) made several ways from the same drawings, timed, with
//! the pictures written for a look:
//!
//! - `bilinear`: the composite drawn smaller through a bilinear filter (`preview.png` before
//!   area averaging: each thumbnail pixel blends the four canvas pixels nearest its centre);
//! - `area`: [`preview::render`], the layer cache's composite area-averaged band by band (what
//!   a save writes, on the foreground, when the first page is the open one);
//! - `vector`: [`export::thumbnail`], the strokes drawn again at the thumbnail's scale (the
//!   other choice: what the page overview's cards of the other pages are);
//! - `closed`: [`preview::render_page`], a layer cache of the page built and read (what a save
//!   writes, in the background, when another page is open).
//!
//! It also says how many thumbnail pixels of `area` differ when the cache is split at the
//! first layer instead of the last, and in `closed`.
//!
//! Each drawing is the first page of a `drawing.json` given on the command line, plus a
//! synthetic page of several thousand strokes (`--strokes N`, default 5000). The times are the
//! medians of `--runs` runs (default 5); `area` and `bilinear` do not include building the
//! layer cache, which the open drawing already has, and `closed` does. `encode` is the PNG
//! encoding, which a save runs in the background.
//!
//! ```text
//! cargo run --release -p gitaverse-ui-imagination --example preview_probe -- \
//!   [--out DIR] [--strokes N] [--runs N] [drawing.json ...]
//! ```

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a measurement printed for a person"
)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gitaverse_ui_imagination::cache::LayerCache;
use gitaverse_ui_imagination::model::{BrushKind, Drawing, Layer, Rgb8, Stroke, StrokePoint};
use gitaverse_ui_imagination::{export, format, preview};
use tiny_skia::{BlendMode, FilterQuality, Pixmap, PixmapPaint, Transform};

/// A small deterministic generator (no rand dependency).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// A 2560 × 1600 page of `count` strokes: mostly thin pencil and ink lines, like handwriting,
/// some marker and airbrush, on two layers.
fn synthetic(count: usize) -> Drawing {
    let mut rng = Lcg(0x5eed_0007);
    let mut d = Drawing::new(2560, 1600);
    d.layers.clear();
    for l in 0..2 {
        let mut layer = Layer::new(format!("Layer {}", l + 1));
        for s in 0..count / 2 {
            let brush = match s % 10 {
                0..=4 => BrushKind::Pencil,
                5..=7 => BrushKind::Ink,
                8 => BrushKind::Marker,
                _ => BrushKind::Airbrush,
            };
            let size = match brush {
                BrushKind::Pencil => 1.5 + rng.next() * 2.0,
                BrushKind::Ink => 2.0 + rng.next() * 6.0,
                BrushKind::Marker => 12.0 + rng.next() * 12.0,
                BrushKind::Airbrush => 30.0 + rng.next() * 40.0,
                BrushKind::Eraser => 10.0,
            };
            let (mut x, mut y) = (rng.next() * 2560.0, rng.next() * 1600.0);
            let (mut dx, mut dy) = (rng.next() * 6.0 - 3.0, rng.next() * 6.0 - 3.0);
            let n = 20 + (rng.next() * 60.0) as usize;
            let mut points = Vec::with_capacity(n);
            for _ in 0..n {
                points.push(StrokePoint::new(x, y, 0.2 + rng.next() * 0.8));
                dx = (dx + rng.next() * 1.6 - 0.8).clamp(-4.0, 4.0);
                dy = (dy + rng.next() * 1.6 - 0.8).clamp(-4.0, 4.0);
                x = (x + dx).clamp(0.0, 2559.0);
                y = (y + dy).clamp(0.0, 1599.0);
            }
            let mut stroke = Stroke {
                brush,
                color: Rgb8::new(
                    (rng.next() * 120.0) as u8,
                    (rng.next() * 120.0) as u8,
                    (rng.next() * 160.0) as u8,
                ),
                size,
                opacity: 0.6 + rng.next() * 0.4,
                points,
                fill: None,
                dynamics: None,
            };
            stroke.quantize();
            layer.strokes.push(stroke);
        }
        d.layers.push(layer);
    }
    d
}

/// The thumbnail before area averaging: the three buffers drawn smaller through a bilinear
/// filter, one after the other.
fn bilinear(cache: &LayerCache, d: &Drawing) -> Option<Pixmap> {
    let (w, h) = preview::preview_size(d.width, d.height);
    let mut out = Pixmap::new(w, h)?;
    let t = Transform::from_scale(w as f32 / d.width as f32, h as f32 / d.height as f32);
    let paint = |opacity: f32| PixmapPaint {
        opacity,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    out.draw_pixmap(0, 0, cache.below()?.as_ref(), &paint(1.0), t, None);
    let effect = d.layer_effect(cache.active());
    if effect.visible {
        let layer = cache.active_pixels()?;
        out.draw_pixmap(0, 0, layer.as_ref(), &paint(effect.opacity), t, None);
    }
    out.draw_pixmap(0, 0, cache.above()?.as_ref(), &paint(1.0), t, None);
    Some(out)
}

/// How many pixels of `a` and `b` differ, and by how many levels at most.
fn differ(a: &Pixmap, b: &Pixmap) -> String {
    let mut n = 0;
    let mut worst = 0;
    for (p, q) in a
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.data().as_chunks::<4>().0)
    {
        let d = p
            .iter()
            .zip(q)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        n += usize::from(d > 0);
        worst = worst.max(d);
    }
    format!("{n} px (at most {worst})")
}

fn median(mut v: Vec<Duration>) -> f64 {
    v.sort();
    v[v.len() / 2].as_secs_f64() * 1000.0
}

fn timed(runs: usize, mut f: impl FnMut() -> Option<Pixmap>) -> (Pixmap, f64) {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..runs {
        let a = Instant::now();
        last = f();
        times.push(a.elapsed());
    }
    (last.expect("a thumbnail"), median(times))
}

fn main() {
    let mut out = std::env::temp_dir().join("preview-probe");
    let mut strokes = 5000;
    let mut runs = 5;
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out = PathBuf::from(args.next().expect("--out DIR")),
            "--strokes" => {
                strokes = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--strokes N");
            }
            "--runs" => runs = args.next().and_then(|v| v.parse().ok()).expect("--runs N"),
            _ => inputs.push(PathBuf::from(a)),
        }
    }
    std::fs::create_dir_all(&out).expect("the output folder");
    let mut pages: Vec<(String, Drawing)> = Vec::new();
    for path in &inputs {
        let bytes = std::fs::read(path).expect("a drawing.json");
        let nb = format::from_json(&bytes).expect("a drawing");
        let name = path.parent().and_then(|p| p.file_name()).map_or_else(
            || "drawing".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        pages.push((name, nb.pages[0].drawing.clone()));
    }
    if strokes > 0 {
        pages.push((format!("synthetic-{strokes}"), synthetic(strokes)));
    }
    println!(
        "{:28} {:>11} {:>8} | {:>9} {:>9} {:>9} {:>9} | {:>7} | ms, median of {runs}",
        "drawing", "canvas", "strokes", "bilinear", "area", "vector", "closed", "encode"
    );
    for (name, page) in &pages {
        let mut cache = LayerCache::new(page.width, page.height);
        cache.set_active(page.layers.len().saturating_sub(1));
        cache.ensure(page);
        let (before, t_before) = timed(runs, || bilinear(&cache, page));
        let (area, t_area) = timed(runs, || preview::render(&cache, page));
        let (vector, t_vector) =
            timed(runs, || export::thumbnail(page, preview::PREVIEW_LONG_SIDE));
        let (closed, t_closed) = timed(runs.min(3), || preview::render_page(page));
        // The same page split at its first layer instead of its last.
        let mut other = LayerCache::new(page.width, page.height);
        other.ensure(page);
        let split = preview::render(&other, page).unwrap();
        let mut encode = Vec::new();
        let mut png = Vec::new();
        for _ in 0..runs {
            let start = Instant::now();
            png = preview::encode_png(&area).unwrap();
            encode.push(start.elapsed());
        }
        println!(
            "{name:28} {:>5} x {:<5} {:>7} | {t_before:9.2} {t_area:9.2} {t_vector:9.2} \
             {t_closed:9.2} | {:7.2} | against area: split at the first layer {}, closed {}",
            page.width,
            page.height,
            page.stroke_count(),
            median(encode),
            differ(&area, &split),
            differ(&area, &closed),
        );
        for (kind, pic) in [
            ("bilinear", &before),
            ("area", &area),
            ("vector", &vector),
            ("closed", &closed),
        ] {
            let bytes = preview::encode_png(pic).unwrap();
            std::fs::write(out.join(format!("{name}-{kind}.png")), bytes).unwrap();
        }
        let again = preview::encode_png(&preview::render(&cache, page).unwrap()).unwrap();
        assert_eq!(png, again, "the area thumbnail is deterministic");
    }
    println!("pictures in {}", out.display());
}

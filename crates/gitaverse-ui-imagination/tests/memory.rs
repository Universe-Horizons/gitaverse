//! Peak memory of a large drawing: 2560 × 1600, 10 layers, 2,000 strokes. Builds the layer
//! cache, draws a live stroke, composites a 1600 × 1000 view frame and a Retina frame at 180 %
//! from screen-resolution tiles, renders the thumbnail and serializes the drawing, then reads
//! the process's peak resident set (`VmHWM`, Linux only).
//!
//! Alone in its own test binary so no other test shares the process.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    clippy::assert_is_empty
)]

use std::time::{Duration, Instant};

use gitaverse_ui_imagination::detail::DetailConfig;
use gitaverse_ui_imagination::editor::Editor;
use gitaverse_ui_imagination::format;
use gitaverse_ui_imagination::model::{
    BrushKind, Drawing, Layer, Notebook, Rgb8, Stroke, StrokePoint,
};
use gitaverse_ui_imagination::pressure::PenSample;
use gitaverse_ui_imagination::preview;
use gitaverse_ui_imagination::viewport::{FrameStyle, Viewport};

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

fn big_drawing() -> Drawing {
    let mut rng = Lcg(0x1234_5678);
    let mut d = Drawing::new(2560, 1600);
    d.layers.clear();
    for l in 0..10 {
        let mut layer = Layer::new(format!("Layer {}", l + 1));
        if l % 3 == 2 {
            layer.opacity = 0.7;
        }
        for s in 0..200 {
            let brush = match s % 10 {
                0..=3 => BrushKind::Ink,
                4..=5 => BrushKind::Pencil,
                6..=7 => BrushKind::Marker,
                8 => BrushKind::Airbrush,
                _ => BrushKind::Eraser,
            };
            let size = match brush {
                BrushKind::Pencil => 2.0 + rng.next() * 3.0,
                BrushKind::Ink => 3.0 + rng.next() * 8.0,
                BrushKind::Marker => 12.0 + rng.next() * 20.0,
                BrushKind::Airbrush => 40.0 + rng.next() * 60.0,
                BrushKind::Eraser => 10.0 + rng.next() * 20.0,
            };
            let (mut x, mut y) = (rng.next() * 2560.0, rng.next() * 1600.0);
            let (mut dx, mut dy) = (rng.next() * 8.0 - 4.0, rng.next() * 8.0 - 4.0);
            let n = 30 + (rng.next() * 50.0) as usize;
            let mut points = Vec::with_capacity(n);
            for _ in 0..n {
                points.push(StrokePoint::new(x, y, 0.3 + rng.next() * 0.7));
                dx += rng.next() * 2.0 - 1.0;
                dy += rng.next() * 2.0 - 1.0;
                x = (x + dx).clamp(0.0, 2559.0);
                y = (y + dy).clamp(0.0, 1599.0);
            }
            let mut stroke = Stroke {
                brush,
                color: Rgb8::new(
                    (rng.next() * 255.0) as u8,
                    (rng.next() * 255.0) as u8,
                    (rng.next() * 255.0) as u8,
                ),
                size,
                opacity: 0.5 + rng.next() * 0.5,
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

fn status_kib(field: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find(|l| l.starts_with(field))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[test]
fn peak_memory_of_a_2560_by_1600_drawing_with_10_layers_and_2000_strokes() {
    let base_rss = status_kib("VmRSS:");
    let d = big_drawing();
    assert_eq!(d.stroke_count(), 2000);
    let points: usize = d
        .layers
        .iter()
        .flat_map(|l| &l.strokes)
        .map(|s| s.points.len())
        .sum();

    let t0 = Instant::now();
    let mut editor = Editor::new(Notebook::from_drawing(d), (1600.0, 1000.0));
    // Split the cache in the middle of the stack.
    editor.set_active(5);
    editor.ensure_cache();
    let build = t0.elapsed();

    // A live stroke, then commit it.
    let t1 = Instant::now();
    let pen = PenSample {
        pressure: 0.8,
        tilt: None,
    };
    editor.begin_stroke((100.0, 100.0), pen, t1).unwrap();
    for i in 1..200u64 {
        let f = i as f32;
        editor.extend_stroke(
            (100.0 + f * 5.0, 100.0 + (f * 0.1).sin() * 80.0),
            pen,
            t1 + Duration::from_millis(8 * i),
        );
    }
    editor.end_stroke();

    let mut viewport = Viewport::default();
    let style = FrameStyle {
        workspace: Rgb8::new(4, 5, 11),
        outline: [255, 255, 255, 36],
        ruler: [142, 124, 255, 255],
    };
    let t2 = Instant::now();
    let frame = viewport
        .render(
            editor.cache(),
            editor.drawing(),
            editor.active(),
            &editor.view,
            1.0,
            (1600, 1000),
            style,
            true,
        )
        .unwrap();
    let image = gitaverse_ui_imagination::viewport::to_render_image(frame).unwrap();
    let frame_time = t2.elapsed();

    // A Retina window at 180 % (1512 x 982 logical pixels, scale 2): the view drawn from the
    // vectors in screen-resolution tiles, from a fresh viewport (every visible tile rendered).
    let retina = (3024, 1964);
    editor.view.set_view((1512.0, 982.0));
    editor.view.zoom = 1.8;
    editor.view.pan = ((1280.0 - 900.0) * 1.8, (800.0 - 600.0) * 1.8);
    let mut detail_view = Viewport::with_detail(DetailConfig {
        enabled: true,
        ..DetailConfig::default()
    });
    let t3 = Instant::now();
    detail_view
        .render(
            editor.cache(),
            editor.drawing(),
            editor.active(),
            &editor.view,
            2.0,
            retina,
            style,
            false,
        )
        .unwrap();
    let detail_time = t3.elapsed();
    let tiles = detail_view.detail().memory_bytes();
    let detail_bytes = detail_view.memory_bytes();

    let thumb = preview::render(editor.cache(), editor.drawing()).unwrap();
    let png = preview::encode_png(&thumb).unwrap();
    let json = format::to_json(editor.notebook());

    let cache_bytes = editor.cache().memory_bytes();
    let view_bytes = viewport.memory_bytes();
    let peak = status_kib("VmHWM:");
    let rss = status_kib("VmRSS:");
    eprintln!(
        "imagination memory: {} strokes, {points} points; cache {:.1} MiB, viewport {:.1} MiB, frame image {:.1} MiB; \
         drawing.json {:.2} MiB, preview.png {} KiB; RSS before {base_rss:?} KiB, after {rss:?} KiB, peak (VmHWM) {peak:?} KiB; \
         cache build {build:?}, frame {frame_time:?}; Retina 180 % detail frame {detail_time:?} \
         ({:.2} x the cache build), tiles {:.1} MiB, viewport with tiles {:.1} MiB",
        editor.drawing().stroke_count(),
        cache_bytes as f64 / 1_048_576.0,
        view_bytes as f64 / 1_048_576.0,
        image.as_bytes(0).unwrap().len() as f64 / 1_048_576.0,
        json.len() as f64 / 1_048_576.0,
        png.len() / 1024,
        detail_time.as_secs_f64() / build.as_secs_f64().max(1e-9),
        tiles as f64 / 1_048_576.0,
        detail_bytes as f64 / 1_048_576.0,
    );
    // The tiles stay within their budget.
    assert!(tiles > 0 && tiles <= gitaverse_ui_imagination::detail::BUDGET);
    // Five canvas buffers at most (below, layer, above, display, live).
    assert!(cache_bytes <= 5 * 2560 * 1600 * 4);
    if let Some(peak) = peak {
        // A regression guard well above the measured value (see the crate README).
        assert!(peak < 400 * 1024, "peak RSS {peak} KiB");
    }
}

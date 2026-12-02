//! Measures the input-to-paint path of a live stroke on a 2560 × 1600 canvas: for each pointer
//! sample, the editor's work (smoothing, the dabs of the new segment into the live buffer, the
//! changed rectangle composited onto the active layer's display buffer), the viewport's frame
//! (the layers under and over the active one are kept at view resolution) and the frame turned
//! into the image GPUI paints. Two views: 1600 × 1000 with the canvas fitted, and a Retina
//! window at 180 % (1512 × 982 logical pixels at scale 2). GPUI's texture upload and the platform's presentation come on
//! top and are not measured here. Then an A4 page (2480 × 3508) fitted on a 1920 × 1080 screen
//! of scale 1 (a Wacom One 14 as the only screen: about 29 %, the zoomed-out view's area
//! averaging over the whole page), as it is and turned by 15°.
//!
//! Last, a slow line (a sample every 0.45 view pixels, 1600 × 1000 fitted): the editor's part
//! per sample once the stroke is longer than the part still settling, with the averaging
//! stabilizer and with classic smoothing, at the default smoothing (20) and at 100.
//!
//! Then tapered ends: a line of 1,200 samples 3 canvas pixels apart (a 3,600 px arc on the
//! canvas, smoothing 20, 1600 × 1000 fitted) with the ends not tapered and tapered over 1, 2.5
//! and 8 brush sizes: the editor's part per sample over its samples 600 to 1,200. Until 30 %
//! of the stroke reaches the start taper's full length, that taper still changes with the
//! stroke's length, so no segment is final and the whole stroke is redrawn at every sample.
//!
//! ```text
//! cargo run -p gitaverse-ui-imagination --example latency \
//!   --config 'profile.dev.package.gitaverse-ui-imagination.opt-level=3' \
//!   --config 'profile.dev.package.tiny-skia.opt-level=3'
//! ```

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::many_single_char_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a measurement printed for a person"
)]

use std::time::{Duration, Instant};

use gitaverse_ui_imagination::editor::{Editor, Tool};
use gitaverse_ui_imagination::model::{BrushKind, Drawing, Layer, Notebook, Rgb8, TaperLength};
use gitaverse_ui_imagination::pressure::PenSample;
use gitaverse_ui_imagination::viewport::{FrameStyle, Viewport, to_render_image};

const STYLE: FrameStyle = FrameStyle {
    workspace: Rgb8::new(20, 20, 28),
    outline: [255, 255, 255, 40],
    ruler: [140, 120, 255, 255],
};

fn percentile(v: &mut [Duration], p: f32) -> Duration {
    v.sort();
    let i = ((v.len() - 1) as f32 * p).round() as usize;
    v[i]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// One case: a view of `view` logical pixels at the window's `scale`, zoomed to `zoom` around
/// canvas point `centre` (`None`: the canvas fitted) and turned by `angle` radians, with a wavy
/// stroke from `from` across `span` canvas pixels.
struct Case {
    name: &'static str,
    view: (f32, f32),
    scale: f32,
    zoom: Option<(f32, (f32, f32))>,
    angle: f32,
    from: (f32, f32),
    span: (f32, f32),
}

/// A blank canvas of `size` with three layers (the stroke goes on the middle one).
fn canvas(size: (u32, u32)) -> Drawing {
    let mut d = Drawing::new(size.0, size.1);
    d.layers.push(Layer::new("Layer 2"));
    d.layers.push(Layer::new("Layer 3"));
    d
}

fn main() {
    let d = canvas((2560, 1600));
    for case in [
        Case {
            name: "1600 x 1000, fitted",
            view: (1600.0, 1000.0),
            scale: 1.0,
            zoom: None,
            angle: 0.0,
            from: (300.0, 800.0),
            span: (1900.0, 300.0),
        },
        // A 14-inch laptop's window at 180 %: a 3024 x 1964 frame, every layer drawn from
        // the vectors at screen resolution.
        Case {
            name: "Retina 180 %, 1512 x 982",
            view: (1512.0, 982.0),
            scale: 2.0,
            zoom: Some((1.8, (800.0, 700.0))),
            angle: 0.0,
            from: (450.0, 700.0),
            span: (700.0, 180.0),
        },
    ] {
        println!("{}", case.name);
        run(&d, &case);
    }
    let a4 = canvas((2480, 3508));
    for (name, angle) in [
        ("A4 on 1920 x 1080 at scale 1, fitted", 0.0),
        (
            "A4 on 1920 x 1080 at scale 1, fitted, turned 15 deg",
            15_f32.to_radians(),
        ),
    ] {
        println!("{name}");
        run(
            &a4,
            &Case {
                name,
                view: (1920.0, 1080.0),
                scale: 1.0,
                zoom: None,
                angle,
                from: (300.0, 1700.0),
                span: (1900.0, 300.0),
            },
        );
    }
    slow_lines(&d);
    tapered_lines(&d);
}

/// The tapered line's samples, canvas pixels apart.
const TAPER_STEP: f32 = 3.0;
/// The tapered line's samples.
const TAPER_SAMPLES: u32 = 1200;
/// The samples left out of the tapered line's figures.
const TAPER_WARMUP: u32 = 600;

/// The editor's part per sample on a long arc, with and without tapered ends, 1600 × 1000
/// fitted, smoothing 20.
fn tapered_lines(d: &Drawing) {
    println!(
        "tapered ends, 1600 x 1000 fitted, smoothing 20, a sample every {TAPER_STEP} canvas px: \
         editor's part p50 / p95 over samples {TAPER_WARMUP} to {TAPER_SAMPLES}, \
         not tapered | 1 | 2.5 | 8 sizes"
    );
    for (brush, label, size) in [
        (BrushKind::Ink, "ink pen", None),
        (BrushKind::Marker, "marker", None),
        (BrushKind::Marker, "marker 120", Some(120.0)),
        (BrushKind::Airbrush, "airbrush 300", Some(300.0)),
    ] {
        let mut cells = Vec::new();
        for length in [None, Some(1.0), Some(2.5), Some(8.0)] {
            let mut e = Editor::new(Notebook::from_drawing(d.clone()), (1600.0, 1000.0));
            e.set_active(1);
            e.set_tool(Tool::Brush(brush));
            if let Some(size) = size {
                e.set_size(size);
            }
            e.set_smoothing(0.2);
            e.set_taper(length.is_some());
            if let Some(sizes) = length {
                e.set_taper_length(TaperLength::from_sizes(sizes).unwrap());
            }
            e.ensure_cache();
            let pen = PenSample {
                pressure: 0.7,
                tilt: None,
            };
            // Most of a circle of radius 600 around the canvas's centre.
            let at = |s: f32| {
                let a = s / 600.0;
                (1280.0 + 600.0 * a.cos(), 800.0 + 600.0 * a.sin())
            };
            let t0 = Instant::now();
            e.begin_stroke(at(0.0), pen, t0).unwrap();
            let mut input = vec![];
            for i in 1..=TAPER_SAMPLES {
                let p = at(i as f32 * TAPER_STEP);
                let now = t0 + Duration::from_millis(u64::from(i) * 5);
                let a = Instant::now();
                e.extend_stroke(p, pen, now);
                if i > TAPER_WARMUP {
                    input.push(a.elapsed());
                }
            }
            e.end_stroke();
            cells.push(format!(
                "{:6.3} / {:6.3} ms",
                ms(percentile(&mut input, 0.5)),
                ms(percentile(&mut input, 0.95)),
            ));
        }
        println!("{label:12} {}", cells.join(" | "));
    }
}

/// The slow line's samples, view pixels apart.
const SLOW_STEP: f32 = 0.45;
/// The slow line's samples.
const SLOW_SAMPLES: u32 = 1000;
/// The samples left out of the slow line's figures: by then (112 view pixels) the stroke is
/// well past the part still settling (30.5 view pixels from a smoothing of 20 on).
const SLOW_WARMUP: u32 = 250;

/// The editor's part per sample on a slow line with a slight tremor, 1600 × 1000 fitted.
fn slow_lines(d: &Drawing) {
    println!(
        "slow line, 1600 x 1000 fitted, a sample every {SLOW_STEP} view px: editor's part \
         p50 / p95, averaging | classic smoothing"
    );
    for smoothing in [0.2, 1.0] {
        for (brush, label, size) in [
            (BrushKind::Ink, "ink pen", None),
            (BrushKind::Pencil, "pencil", None),
            (BrushKind::Marker, "marker", None),
            (BrushKind::Airbrush, "airbrush", None),
            (BrushKind::Marker, "marker 120", Some(120.0)),
            (BrushKind::Airbrush, "airbrush 300", Some(300.0)),
            (BrushKind::Eraser, "eraser 500", Some(500.0)),
        ] {
            let mut cells = Vec::new();
            for classic in [false, true] {
                let mut e = Editor::new(Notebook::from_drawing(d.clone()), (1600.0, 1000.0));
                e.set_active(1);
                e.set_tool(Tool::Brush(brush));
                if let Some(size) = size {
                    e.set_size(size);
                }
                e.set_smoothing(smoothing);
                e.set_classic_smoothing(classic);
                e.ensure_cache();
                let step = SLOW_STEP / e.view.zoom;
                let pen = PenSample {
                    pressure: 0.7,
                    tilt: Some((0.3, -0.1)),
                };
                let from = (600.0, 800.0);
                let t0 = Instant::now();
                e.begin_stroke(from, pen, t0).unwrap();
                let mut input = vec![];
                for i in 1..=SLOW_SAMPLES {
                    let s = i as f32 * step;
                    // A gentle bend, and a hand's tremor of 0.3 view px every 8 view px.
                    let tremor =
                        (s * e.view.zoom / 8.0 * std::f32::consts::TAU).sin() * 0.3 / e.view.zoom;
                    let p = (from.0 + s, from.1 - 0.0004 * s * s + tremor);
                    let pen = PenSample {
                        pressure: 0.7 + 0.05 * (s / 40.0).sin(),
                        ..pen
                    };
                    let now = t0 + Duration::from_millis(u64::from(i) * 5);
                    let a = Instant::now();
                    e.extend_stroke(p, pen, now);
                    if i > SLOW_WARMUP {
                        input.push(a.elapsed());
                    }
                }
                e.end_stroke();
                cells.push(format!(
                    "{:6.3} / {:6.3} ms",
                    ms(percentile(&mut input, 0.5)),
                    ms(percentile(&mut input, 0.95)),
                ));
            }
            println!(
                "smoothing {:3} {label:12} {} | {}",
                (smoothing * 100.0).round(),
                cells[0],
                cells[1]
            );
        }
    }
}

fn run(d: &Drawing, case: &Case) {
    let (view, scale) = (case.view, case.scale);
    for (brush, label, size) in [
        (BrushKind::Ink, "ink pen", None),
        (BrushKind::Pencil, "pencil", None),
        (BrushKind::Marker, "marker", None),
        (BrushKind::Airbrush, "airbrush", None),
        // Wide brushes: their unfinished end is a wide disc drawn again at every input.
        (BrushKind::Airbrush, "airbrush 300", Some(300.0)),
        (BrushKind::Eraser, "eraser 500", Some(500.0)),
    ] {
        let mut e = Editor::new(Notebook::from_drawing(d.clone()), view);
        if let Some((zoom, centre)) = case.zoom {
            e.view.zoom = zoom;
            e.view.pan = ((1280.0 - centre.0) * zoom, (800.0 - centre.1) * zoom);
        }
        e.view.rotation = case.angle;
        e.set_active(1);
        e.set_tool(Tool::Brush(brush));
        if let Some(size) = size {
            e.set_size(size);
        }
        e.ensure_cache();
        let mut vp = Viewport::default();
        let size = ((view.0 * scale) as u32, (view.1 * scale) as u32);
        // The first frame builds the view-resolution buffers.
        vp.render(
            e.cache(),
            e.drawing(),
            e.active(),
            &e.view,
            scale,
            size,
            STYLE,
            false,
        );
        let pen = PenSample {
            pressure: 0.7,
            tilt: Some((0.3, -0.1)),
        };
        let t0 = Instant::now();
        e.begin_stroke(case.from, pen, t0).unwrap();
        let (mut input, mut frame, mut image, mut total) = (vec![], vec![], vec![], vec![]);
        // A wavy stroke at 200 Hz, as a tablet reports it.
        for i in 1..=400u32 {
            let t = i as f32 / 400.0;
            let p = (
                case.from.0 + t * case.span.0,
                case.from.1 + (t * 12.0).sin() * case.span.1,
            );
            let now = t0 + Duration::from_millis(u64::from(i) * 5);
            let a = Instant::now();
            e.extend_stroke(p, pen, now);
            let b = Instant::now();
            vp.render(
                e.cache(),
                e.drawing(),
                e.active(),
                &e.view,
                scale,
                size,
                STYLE,
                false,
            );
            let f = vp.image();
            let c = Instant::now();
            drop(f);
            input.push(b - a);
            frame.push(c - b);
            total.push(c - a);
            image.push(Duration::ZERO);
        }
        // A frame drawn from a fresh viewport (its view-resolution buffers built too, and on
        // a Retina screen zoomed in, every visible tile), and a whole image conversion.
        image.clear();
        let mut composite = vec![];
        for _ in 0..10 {
            let a = Instant::now();
            let mut whole = Viewport::default();
            let px = whole
                .render(
                    e.cache(),
                    e.drawing(),
                    e.active(),
                    &e.view,
                    scale,
                    size,
                    STYLE,
                    false,
                )
                .cloned();
            let b = Instant::now();
            let _img = px.as_ref().and_then(to_render_image);
            let c = Instant::now();
            composite.push(b - a);
            image.push(c - b);
        }
        e.end_stroke();
        println!(
            "{label:12} input p50 {:6.2} ms p95 {:6.2} | frame+image p50 {:6.2} p95 {:6.2} | \
             fresh frame p50 {:6.2} | whole image p50 {:6.2} | total p50 {:6.2} p95 {:6.2} ms",
            ms(percentile(&mut input, 0.5)),
            ms(percentile(&mut input, 0.95)),
            ms(percentile(&mut frame, 0.5)),
            ms(percentile(&mut frame, 0.95)),
            ms(percentile(&mut composite, 0.5)),
            ms(percentile(&mut image, 0.5)),
            ms(percentile(&mut total, 0.5)),
            ms(percentile(&mut total, 0.95)),
        );
    }
}

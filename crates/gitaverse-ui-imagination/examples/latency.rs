//! Measures the input-to-paint path of a live stroke on a 2560 × 1600 canvas: for each pointer
//! sample, the editor's work (smoothing, the dabs of the new segment into the live buffer, the
//! changed rectangle composited onto the active layer's display buffer), the viewport's frame
//! (the layers under and over the active one are kept at view resolution) and the frame turned
//! into the image GPUI paints. GPUI's texture upload and the platform's presentation come on
//! top and are not measured here.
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
use gitaverse_ui_imagination::model::{BrushKind, Drawing, Layer, Notebook, Rgb8};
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

fn main() {
    let view = (1600.0, 1000.0);
    let scale = 1.0;
    let mut d = Drawing::new(2560, 1600);
    d.layers.push(Layer::new("Layer 2"));
    d.layers.push(Layer::new("Layer 3"));
    for (brush, label) in [
        (BrushKind::Ink, "ink pen"),
        (BrushKind::Pencil, "pencil"),
        (BrushKind::Marker, "marker"),
        (BrushKind::Airbrush, "airbrush"),
    ] {
        let mut e = Editor::new(Notebook::from_drawing(d.clone()), view);
        e.set_active(1);
        e.set_tool(Tool::Brush(brush));
        e.ensure_cache();
        let mut vp = Viewport::default();
        let size = (view.0 as u32, view.1 as u32);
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
        e.begin_stroke((300.0, 800.0), pen, t0).unwrap();
        let (mut input, mut frame, mut image, mut total) = (vec![], vec![], vec![], vec![]);
        // A wavy stroke across the canvas at 200 Hz, as a tablet reports it.
        for i in 1..=400u32 {
            let t = i as f32 / 400.0;
            let p = (300.0 + t * 1900.0, 800.0 + (t * 12.0).sin() * 300.0);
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
        // A frame drawn from a fresh viewport (its view-resolution buffers built too), and a
        // whole image conversion.
        image.clear();
        let mut composite = vec![];
        for _ in 0..50 {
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
            "{label:9} input p50 {:6.2} ms p95 {:6.2} | frame+image p50 {:6.2} p95 {:6.2} | \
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

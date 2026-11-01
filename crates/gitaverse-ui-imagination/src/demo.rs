//! The demo repository's sketchbook: a few drawings made from code, so the demo's Imagination
//! tab has something to browse. `gitaverse-desktop` seeds them into an in-memory folder; nothing
//! is written to disk.

#![allow(
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    reason = "small loop indices turned into coordinates; x, y, t as in the formulas"
)]

use crate::cache::LayerCache;
use crate::format;
use crate::model::{BrushKind, Drawing, Layer, Rgb8, Stroke, StrokePoint};
use crate::preview;
use crate::storage::{Library, StorageError};

/// The idea the demo's drawings are grouped in.
pub const DEMO_IDEA: &str = "Universe";
/// The canvas size of the demo drawings (small, so seeding them stays cheap).
pub const DEMO_SIZE: (u32, u32) = (960, 600);

fn stroke(brush: BrushKind, color: Rgb8, size: f32, points: Vec<StrokePoint>) -> Stroke {
    let mut s = Stroke {
        brush,
        color,
        size,
        opacity: 1.0,
        points,
    };
    s.quantize();
    s
}

/// A swept curve through `n` points of `f(t)` for `t` in 0..=1, pressure rising then falling.
fn curve(n: usize, f: impl Fn(f32) -> (f32, f32)) -> Vec<StrokePoint> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let (x, y) = f(t);
            StrokePoint::new(x, y, 0.35 + 0.6 * (std::f32::consts::PI * t).sin())
        })
        .collect()
}

/// "Lanes and stars": three branch lanes merging, with commits as stars.
pub fn lanes_and_stars() -> Drawing {
    let (w, h) = DEMO_SIZE;
    let mut d = Drawing::new(w, h);
    d.background = Rgb8::new(0x0b, 0x10, 0x20);
    let lanes = [
        (Rgb8::new(0x7c, 0xc4, 0xff), 300.0, 0.0),
        (Rgb8::new(0xff, 0x9f, 0x6e), 200.0, 90.0),
        (Rgb8::new(0xb3, 0x8c, 0xff), 420.0, -110.0),
    ];
    let mut strokes = Vec::new();
    for (color, y, bend) in lanes {
        strokes.push(stroke(
            BrushKind::Marker,
            color,
            10.0,
            curve(48, |t| {
                let x = 80.0 + t * 800.0;
                let pull = (1.0 - (t * 2.0 - 1.0).powi(2)) * bend;
                (x, y + pull * (1.0 - t))
            }),
        ));
    }
    let mut stars = Vec::new();
    for (i, (color, y, bend)) in lanes.iter().enumerate() {
        for k in 0..5 {
            let t = 0.12 + 0.18 * k as f32 + 0.03 * i as f32;
            let pull = (1.0 - (t * 2.0 - 1.0).powi(2)) * bend;
            let (x, y) = (80.0 + t * 800.0, y + pull * (1.0 - t));
            stars.push(stroke(
                BrushKind::Airbrush,
                *color,
                34.0,
                vec![
                    StrokePoint::new(x, y, 0.9),
                    StrokePoint::new(x + 0.5, y, 0.9),
                ],
            ));
            stars.push(stroke(
                BrushKind::Ink,
                Rgb8::WHITE,
                9.0,
                vec![
                    StrokePoint::new(x, y, 1.0),
                    StrokePoint::new(x + 0.5, y, 1.0),
                ],
            ));
        }
    }
    "Lanes".clone_into(&mut d.layers[0].name);
    d.layers[0].strokes = strokes;
    let mut top = Layer::new("Stars");
    top.strokes = stars;
    d.layers.push(top);
    d
}

/// "Moon base": a pencil sketch of a dome on a crater rim.
pub fn moon_base() -> Drawing {
    let (w, h) = DEMO_SIZE;
    let mut d = Drawing::new(w, h);
    let graphite = Rgb8::new(0x2b, 0x2f, 0x3a);
    let mut strokes = vec![
        stroke(
            BrushKind::Pencil,
            graphite,
            6.0,
            curve(60, |t| (60.0 + t * 840.0, 430.0 - 40.0 * (t * 6.0).sin())),
        ),
        stroke(
            BrushKind::Ink,
            graphite,
            5.0,
            curve(60, |t| {
                let a = std::f32::consts::PI * (1.0 - t);
                (480.0 + 170.0 * a.cos(), 410.0 - 150.0 * a.sin())
            }),
        ),
        stroke(
            BrushKind::Ink,
            Rgb8::new(0x3a, 0x7b, 0xd5),
            7.0,
            curve(20, |t| (420.0 + t * 120.0, 300.0)),
        ),
    ];
    for k in 0..6 {
        let x = 350.0 + 52.0 * k as f32;
        strokes.push(stroke(
            BrushKind::Pencil,
            graphite,
            4.0,
            curve(12, |t| (x, 410.0 - t * 40.0)),
        ));
    }
    strokes.push(stroke(
        BrushKind::Airbrush,
        Rgb8::new(0xff, 0xd2, 0x6e),
        120.0,
        vec![
            StrokePoint::new(780.0, 120.0, 0.6),
            StrokePoint::new(781.0, 120.0, 0.6),
        ],
    ));
    "Sketch".clone_into(&mut d.layers[0].name);
    d.layers[0].strokes = strokes;
    d
}

/// The thumbnail of a drawing, as the editor writes it.
fn thumbnail(d: &Drawing) -> Option<Vec<u8>> {
    let mut cache = LayerCache::new(d.width, d.height);
    cache.ensure(d);
    preview::render(&cache, d)
        .as_ref()
        .and_then(preview::encode_png)
}

/// Writes the demo drawings (with thumbnails) into `library` unless it already has drawings.
///
/// # Errors
///
/// The [`StorageError`] of the first write that failed.
pub async fn seed(library: &Library) -> Result<(), StorageError> {
    if library.catalog().await?.all().next().is_some() {
        return Ok(());
    }
    let idea = library.create_idea(DEMO_IDEA).await?;
    for (idea, name, drawing) in [
        (Some(idea.as_str()), "Lanes and stars", lanes_and_stars()),
        (None, "Moon base", moon_base()),
    ] {
        let r = library.create_drawing(idea, name, &drawing).await?;
        library
            .save(
                &r,
                format::to_json(&drawing).into_bytes(),
                thumbnail(&drawing),
            )
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures_lite::future::block_on;

    use super::*;
    use crate::storage::{DrawingRef, MemoryImaginationFs};

    #[test]
    fn the_demo_sketchbook_is_seeded_once_in_memory() {
        let fs = MemoryImaginationFs::new();
        let lib = Library::new("/demo", Arc::new(fs.clone()));
        block_on(seed(&lib)).unwrap();
        let c = block_on(lib.catalog()).unwrap();
        assert_eq!(c.drawings, [DrawingRef::loose("Moon base")]);
        assert_eq!(
            c.ideas[0].drawings,
            [DrawingRef::in_idea(DEMO_IDEA, "Lanes and stars")]
        );
        for r in c.all() {
            let png = block_on(lib.preview(r)).expect("a thumbnail");
            assert!(png.starts_with(b"\x89PNG"));
            let d = block_on(lib.load(r)).unwrap();
            assert!(d.stroke_count() > 0);
        }
        let files = fs.files().len();
        block_on(seed(&lib)).unwrap();
        assert_eq!(fs.files().len(), files);
    }
}

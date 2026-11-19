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
use crate::model::{BrushKind, Drawing, Layer, Notebook, Rgb8, Stroke, StrokePoint};
use crate::preview;
use crate::storage::{Library, StorageError};
use gitaverse_ui_model::imagination::MemoryImaginationGit;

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
        fill: None,
        dynamics: None,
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

/// The lanes of "Lanes and stars": colour, height and bend.
const LANES: [(Rgb8, f32, f32); 3] = [
    (Rgb8::new(0x7c, 0xc4, 0xff), 300.0, 0.0),
    (Rgb8::new(0xff, 0x9f, 0x6e), 200.0, 90.0),
    (Rgb8::new(0xb3, 0x8c, 0xff), 420.0, -110.0),
];

/// A star: an airbrushed glow and a white ink core; a bright one has a dense glow (several
/// passes build it up) and a white inner glow.
fn star(color: Rgb8, x: f32, y: f32, bright: bool) -> Vec<Stroke> {
    let mut out = Vec::new();
    if bright {
        // The airbrush builds up where it lingers: circling the spot many times makes a dense
        // glow where a single dab is faint.
        let circling = |loops: usize| -> Vec<StrokePoint> {
            (0..=loops * 12)
                .map(|k| {
                    let a = k as f32 / 12.0 * std::f32::consts::TAU;
                    StrokePoint::new(x + 2.0 * a.cos(), y + 2.0 * a.sin(), 1.0)
                })
                .collect()
        };
        out.push(stroke(BrushKind::Airbrush, color, 56.0, circling(16)));
        let mut inner = stroke(BrushKind::Airbrush, Rgb8::WHITE, 20.0, circling(6));
        inner.opacity = 0.7;
        out.push(inner);
        out.push(stroke(
            BrushKind::Ink,
            Rgb8::WHITE,
            9.0,
            vec![
                StrokePoint::new(x, y, 1.0),
                StrokePoint::new(x + 0.5, y, 1.0),
            ],
        ));
    } else {
        out.push(stroke(
            BrushKind::Airbrush,
            color,
            34.0,
            vec![
                StrokePoint::new(x, y, 0.9),
                StrokePoint::new(x + 0.5, y, 0.9),
            ],
        ));
        out.push(stroke(
            BrushKind::Ink,
            Rgb8::WHITE,
            9.0,
            vec![
                StrokePoint::new(x, y, 1.0),
                StrokePoint::new(x + 0.5, y, 1.0),
            ],
        ));
    }
    out
}

/// "Lanes and stars" at one point of its history: the first `lanes` lanes, with or without
/// stars, and the stars faint or bright.
fn lanes_and_stars_at(lanes: usize, stars: Option<bool>) -> Drawing {
    let (w, h) = DEMO_SIZE;
    let mut d = Drawing::new(w, h);
    d.background = Rgb8::new(0x0b, 0x10, 0x20);
    let lane_y = |t: f32, y: f32, bend: f32| {
        let pull = (1.0 - (t * 2.0 - 1.0).powi(2)) * bend;
        y + pull * (1.0 - t)
    };
    let mut strokes = Vec::new();
    for &(color, y, bend) in LANES.iter().take(lanes) {
        strokes.push(stroke(
            BrushKind::Marker,
            color,
            10.0,
            curve(48, |t| (80.0 + t * 800.0, lane_y(t, y, bend))),
        ));
    }
    "Lanes".clone_into(&mut d.layers[0].name);
    d.layers[0].strokes = strokes;
    if let Some(bright) = stars {
        let mut top = Layer::new("Stars");
        for (i, &(color, y, bend)) in LANES.iter().take(lanes).enumerate() {
            for k in 0..5 {
                let t = 0.12 + 0.18 * k as f32 + 0.03 * i as f32;
                top.strokes
                    .extend(star(color, 80.0 + t * 800.0, lane_y(t, y, bend), bright));
            }
        }
        d.layers.push(top);
    }
    d
}

/// "Lanes and stars": three branch lanes merging, with commits as bright stars.
pub fn lanes_and_stars() -> Drawing {
    lanes_and_stars_at(3, Some(true))
}

/// "Moon base": a pencil sketch of a dome on a crater rim.
pub fn moon_base() -> Drawing {
    moon_base_at(true)
}

/// "Moon base" with or without its sun.
fn moon_base_at(sun: bool) -> Drawing {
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
    if sun {
        strokes.push(stroke(
            BrushKind::Airbrush,
            Rgb8::new(0xff, 0xd2, 0x6e),
            120.0,
            vec![
                StrokePoint::new(780.0, 120.0, 0.6),
                StrokePoint::new(781.0, 120.0, 0.6),
            ],
        ));
    }
    "Sketch".clone_into(&mut d.layers[0].name);
    d.layers[0].strokes = strokes;
    d
}

/// Where the demo's "Lanes and stars" lives, repository-relative.
pub const LANES_PATH: &str = ".imagination/Universe/Lanes and stars/drawing.json";
/// Where "Lanes and stars" was before it moved into the idea.
const LANES_FIRST_PATH: &str = ".imagination/Lanes and stars/drawing.json";
/// Where the demo's "Moon base" lives, repository-relative.
pub const MOON_PATH: &str = ".imagination/Moon base/drawing.json";

/// The two versions of "Lanes and stars" its newest commit compares (the diff pane's demo
/// pictures): `(before, after)` as `drawing.json` bytes.
pub fn lanes_diff_versions() -> (Vec<u8>, Vec<u8>) {
    (
        json(lanes_and_stars_at(2, Some(false))),
        json(lanes_and_stars()),
    )
}

/// The demo's git history of its sketchbook (made up, in memory): "Lanes and stars" was
/// sketched loose, given stars, moved into the "Universe" idea and given brighter stars and a
/// third lane; "Moon base" has two commits and uncommitted changes.
pub fn seed_history(git: &MemoryImaginationGit) {
    const DAY: i64 = 86_400_000;
    let now = gitaverse_ui_model::demo::DEMO_NOW;
    let lanes1 = json(lanes_and_stars_at(2, None));
    let lanes2 = json(lanes_and_stars_at(2, Some(false)));
    let lanes3 = json(lanes_and_stars());
    let moon1 = json(moon_base_at(false));
    let moon2 = json(moon_base());
    git.commit(
        "Sketch two lanes",
        "Ana Ruiz",
        now - 9 * DAY,
        &[],
        &[(LANES_FIRST_PATH, Some(&lanes1))],
    );
    git.commit(
        "Pencil the moon base",
        "Bo Chen",
        now - 8 * DAY,
        &[],
        &[(MOON_PATH, Some(&moon1))],
    );
    git.commit(
        "Commits as stars",
        "Ana Ruiz",
        now - 6 * DAY,
        &[],
        &[(LANES_FIRST_PATH, Some(&lanes2))],
    );
    git.commit(
        "Group the drawings in an idea",
        "Bo Chen",
        now - 4 * DAY,
        &[(LANES_FIRST_PATH, LANES_PATH)],
        &[],
    );
    git.commit(
        "Add the sun",
        "Bo Chen",
        now - 3 * DAY,
        &[],
        &[(MOON_PATH, Some(&moon2))],
    );
    git.commit(
        "Brighter stars and the merge lane",
        "Ana Ruiz",
        now - DAY,
        &[],
        &[(LANES_PATH, Some(&lanes3))],
    );
    git.set_uncommitted(&[
        ".imagination/Moon base/drawing.json",
        ".imagination/Moon base/preview.png",
    ]);
}

/// The `drawing.json` bytes of `d` as a one-page notebook.
fn json(d: Drawing) -> Vec<u8> {
    format::to_json(&Notebook::from_drawing(d)).into_bytes()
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
        let png = thumbnail(&drawing);
        let notebook = Notebook::from_drawing(drawing);
        let r = library.create_drawing(idea, name, &notebook).await?;
        library
            .save(&r, format::to_json(&notebook).into_bytes(), png)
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

    #[test]
    fn the_demo_history_follows_the_move_and_ends_at_the_seeded_drawings() {
        use gitaverse_ui_model::imagination::ImaginationGit as _;
        let git = MemoryImaginationGit::new();
        seed_history(&git);
        let lanes = block_on(git.history(LANES_PATH.to_owned())).unwrap();
        let summaries: Vec<&str> = lanes.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(
            summaries,
            [
                "Brighter stars and the merge lane",
                "Group the drawings in an idea",
                "Commits as stars",
                "Sketch two lanes"
            ]
        );
        let newest = block_on(git.read_at(lanes[0].oid.clone(), LANES_PATH.to_owned()))
            .unwrap()
            .unwrap();
        assert_eq!(
            format::from_json(&newest).unwrap(),
            Notebook::from_drawing(lanes_and_stars())
        );
        assert_eq!(
            block_on(git.history(MOON_PATH.to_owned())).unwrap().len(),
            2
        );
        assert_eq!(
            block_on(git.uncommitted(".imagination/".to_owned()))
                .unwrap()
                .len(),
            2
        );
        let (before, after) = lanes_diff_versions();
        let diff = crate::diff::diff_drawings(
            &format::from_json(&before).unwrap().pages[0].drawing,
            &format::from_json(&after).unwrap().pages[0].drawing,
        );
        assert!(!diff.added.is_empty() && !diff.removed.is_empty());
    }

    #[test]
    fn the_bright_stars_are_bright() {
        // The middle of a star's glow, between its core and its rim, is far brighter than the
        // night sky (the stars of the first version were barely visible there).
        let star_at = |d: &Drawing| {
            let p = crate::export::render_flat(d, 1.0, true).unwrap();
            // The first star of the middle lane, at (176, 300), 10 px above its centre.
            let px = crate::raster::pixel_rgba(&p, 176, 290).unwrap();
            u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2])
        };
        let faint = star_at(&lanes_and_stars_at(3, Some(false)));
        let bright = star_at(&lanes_and_stars());
        assert!(bright > 2 * faint, "{bright} vs {faint}");
    }
}

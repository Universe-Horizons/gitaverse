//! A deterministic handwriting render harness: synthetic but realistic pen input (cursive and
//! print words, digits, loops, a pressure ramp, a circle) fed through the same path a live
//! stroke takes in the view (`Editor::begin_stroke` / `extend_stroke` / `end_stroke` with
//! timestamps: the stabilizer, the pressure curve, the dynamics, the taper and the rasterizer),
//! written as PNGs for a before/after look, with metrics printed to stdout.
//!
//! ```text
//! cargo run -p gitaverse-ui-imagination --example handwriting -- /path/to/out
//! ```
//!
//! The output folder gets, for every case, `<case>.png` (the page at canvas resolution),
//! `<case>_zoom.png` (a crop of the small cursive words magnified, the rendered ink on the
//! left and the same with the ideal pen path in red on the right) and, for the live/commit
//! comparison, `<case>_livediff.png`. `metrics.txt` repeats what is printed.
//!
//! The shape error and the live/commit difference leave out the end hooks the engine cuts
//! when the pen lifts (`crate::hooks`): the shape is measured against the ideal path less
//! the points nearest to a cut hook, and "live≠commit" over the strokes whose end was not cut,
//! so both stay at what the engine gives a stroke it does not cut (lifting the pen changes no
//! pixel). The cuts are reported apart, at the end of each line: how many strokes lost an end
//! hook, how far the ideal path's hook lies from the stored stroke, and the live/commit
//! difference of those strokes.
//!
//! The `pencil_pressure` case draws the pencil's pressure response on a page of its own:
//! lines at 0.05, 0.2, 0.35, 0.5 and 1.0, a 0 → 1 ramp and handwriting at a constant 0.3 and
//! 0.6 (`pencil_pressure*.png`, also as the canvas shows them at zoom 0.5 and 0.33), directly
//! and through the fake `XInput2` channel (`pencil_pressure_xi2*.png`). Each line's rows
//! touched, peak alpha, mean darkness and ink per column go to `metrics.txt`.
//!
//! The stroke quality cases (also alone with `-- <out> quality`): `brushes` draws every brush
//! at its classic response with the old defaults, at its current defaults and at size 16, as
//! constant-pressure lines and a ramp (`brushes_<variant>_<brush>.png`, `brushes.png` and the
//! same page on a Retina screen at 180 %, `brushes_retina180.png`), with each line's width,
//! peak alpha, ink per column, core alpha, its variation and lag-1 autocorrelation; `edges`
//! measures a marker ring's outer-edge ripple and a size-16 ink line's edge transition and
//! wobble on screen, and draws the marker of photo 2 on a zigzag and on loops; `retina` draws
//! the photos' look-alikes (`retina_pencil.png`, `retina_marker.png`) and compares the frame
//! just before the pen lifts with the frame after it, for every brush.
//!
//! The pen model: the path is a Catmull-Rom curve through hand-placed control points (a
//! repeated point is a sharp corner); the pen's speed follows the two-thirds power law (slow
//! in the turns, near zero at corners, accelerating from the touch-down); pressure ramps in
//! and out and is heavier where the pen is slower; tilt leans a little and wanders. Samples
//! are taken at the tablet's rate and delivered as the view would see them: each one with its
//! own time, coalesced to 60 Hz (only the newest per frame) or in 60 Hz bursts that share one
//! timestamp. An optional variant also routes pressure through `PenInput` and a fake `XInput2`
//! side channel (hover samples at zero pressure, samples arriving a few milliseconds late) to
//! exercise the position matching.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::too_many_arguments,
    clippy::needless_pass_by_value,
    clippy::suboptimal_flops,
    missing_docs,
    reason = "a developer harness that writes images and prints measurements"
)]

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gitaverse_ui_imagination::editor::{Editor, Tool};
use gitaverse_ui_imagination::model::{BrushKind, Drawing, Notebook, Rgb8};
use gitaverse_ui_imagination::pressure::{
    PenInput, PenSample, PressureSource, SampleQueue, TabletSample,
};
use gitaverse_ui_imagination::smoothing::{catmull_rom, catmull_rom_centripetal};
use tiny_skia::Pixmap;

// ------------------------------------------------------------------ deterministic noise

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32) / ((1u64 << 24) as f32)
    }
    /// Roughly normal, mean 0, sd 1.
    fn gauss(&mut self) -> f32 {
        (0..4).map(|_| self.next()).sum::<f32>().mul_add(1.0, -2.0) * 1.732
    }
}

// ------------------------------------------------------------------ glyphs

type Pt = (f32, f32);

/// A glyph: strokes of control points in x-height units (y up, baseline 0), and its advance.
struct Glyph {
    strokes: Vec<Vec<Pt>>,
    advance: f32,
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32, from: f32, to: f32, n: usize) -> Vec<Pt> {
    (0..=n)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / n as f32).to_radians();
            (cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

/// Cursive lowercase: one connected path per letter, joined into one stroke per word.
fn cursive(c: char) -> Glyph {
    let (pts, advance): (Vec<Pt>, f32) = match c {
        'h' => (
            vec![
                (0.0, 0.05),
                (0.3, 1.2),
                (0.38, 1.85),
                (0.22, 2.0),
                (0.12, 1.75),
                (0.15, 1.0),
                (0.18, 0.0),
                (0.18, 0.0),
                (0.28, 0.6),
                (0.45, 0.95),
                (0.6, 0.8),
                (0.62, 0.3),
                (0.72, 0.02),
                (0.88, 0.15),
            ],
            0.88,
        ),
        'o' => (
            vec![
                (0.0, 0.15),
                (0.3, 0.8),
                (0.55, 1.0),
                (0.3, 0.95),
                (0.12, 0.6),
                (0.2, 0.1),
                (0.45, 0.02),
                (0.62, 0.45),
                (0.55, 1.0),
                (0.75, 0.85),
                (0.9, 0.82),
            ],
            0.9,
        ),
        'l' => (
            vec![
                (0.0, 0.5),
                (0.3, 1.3),
                (0.38, 1.88),
                (0.22, 2.0),
                (0.12, 1.7),
                (0.17, 0.6),
                (0.28, 0.03),
                (0.48, 0.15),
            ],
            0.48,
        ),
        'a' => (
            vec![
                (0.0, 0.2),
                (0.55, 0.85),
                (0.35, 1.0),
                (0.1, 0.7),
                (0.1, 0.2),
                (0.3, 0.0),
                (0.55, 0.4),
                (0.6, 0.95),
                (0.6, 0.95),
                (0.6, 0.3),
                (0.7, 0.0),
                (0.85, 0.15),
            ],
            0.85,
        ),
        'm' => (
            vec![
                (0.0, 0.05),
                (0.1, 0.8),
                (0.17, 0.95),
                (0.26, 0.8),
                (0.27, 0.0),
                (0.27, 0.0),
                (0.32, 0.6),
                (0.45, 0.95),
                (0.55, 0.8),
                (0.55, 0.0),
                (0.55, 0.0),
                (0.6, 0.6),
                (0.72, 0.95),
                (0.82, 0.8),
                (0.82, 0.15),
                (0.95, 0.0),
                (1.05, 0.15),
            ],
            1.05,
        ),
        'u' => (
            vec![
                (0.0, 0.3),
                (0.08, 0.95),
                (0.08, 0.95),
                (0.07, 0.25),
                (0.22, 0.0),
                (0.42, 0.15),
                (0.5, 0.95),
                (0.5, 0.95),
                (0.5, 0.25),
                (0.6, 0.0),
                (0.75, 0.15),
            ],
            0.75,
        ),
        'n' => (
            vec![
                (0.0, 0.05),
                (0.1, 0.8),
                (0.17, 0.95),
                (0.26, 0.8),
                (0.27, 0.0),
                (0.27, 0.0),
                (0.32, 0.6),
                (0.45, 0.95),
                (0.55, 0.8),
                (0.55, 0.15),
                (0.65, 0.0),
                (0.8, 0.15),
            ],
            0.8,
        ),
        'd' => (
            vec![
                (0.0, 0.2),
                (0.55, 0.85),
                (0.35, 1.0),
                (0.1, 0.7),
                (0.1, 0.2),
                (0.3, 0.0),
                (0.55, 0.4),
                (0.62, 2.0),
                (0.62, 2.0),
                (0.6, 0.3),
                (0.7, 0.0),
                (0.85, 0.15),
            ],
            0.85,
        ),
        'e' => (
            vec![
                (0.0, 0.2),
                (0.25, 0.4),
                (0.5, 0.75),
                (0.35, 0.95),
                (0.15, 0.7),
                (0.18, 0.15),
                (0.4, 0.0),
                (0.6, 0.15),
            ],
            0.6,
        ),
        _ => (vec![(0.0, 0.0), (0.5, 0.0)], 0.5),
    };
    Glyph {
        strokes: vec![pts],
        advance,
    }
}

/// Print letters and digits: one stroke per pen-down.
fn print(c: char) -> Glyph {
    let (strokes, advance): (Vec<Vec<Pt>>, f32) = match c {
        'G' => {
            let mut arc = ellipse(0.5, 0.75, 0.48, 0.75, 50.0, 330.0, 14);
            arc.push((0.92, 0.38));
            arc.push((0.92, 0.75));
            arc.push((0.92, 0.75));
            arc.push((0.6, 0.75));
            (vec![arc], 1.05)
        }
        'i' => (
            vec![vec![(0.1, 1.0), (0.1, 0.0)], vec![(0.1, 1.45), (0.1, 1.45)]],
            0.35,
        ),
        't' => (
            vec![
                vec![(0.2, 1.6), (0.2, 0.15), (0.3, 0.0), (0.42, 0.05)],
                vec![(0.0, 1.0), (0.45, 1.0)],
            ],
            0.55,
        ),
        'a' => (
            vec![
                vec![
                    (0.6, 0.75),
                    (0.4, 1.0),
                    (0.1, 0.75),
                    (0.08, 0.3),
                    (0.35, 0.0),
                    (0.6, 0.3),
                ],
                vec![(0.62, 1.0), (0.62, 0.0)],
            ],
            0.8,
        ),
        'v' => (
            vec![vec![(0.0, 1.0), (0.3, 0.0), (0.3, 0.0), (0.6, 1.0)]],
            0.7,
        ),
        'e' => (
            vec![vec![
                (0.08, 0.5),
                (0.65, 0.5),
                (0.65, 0.5),
                (0.6, 0.85),
                (0.35, 1.0),
                (0.1, 0.75),
                (0.1, 0.25),
                (0.35, 0.0),
                (0.65, 0.15),
            ]],
            0.75,
        ),
        'r' => (
            vec![
                vec![(0.1, 1.0), (0.1, 0.0)],
                vec![(0.1, 0.6), (0.3, 0.95), (0.55, 0.9)],
            ],
            0.6,
        ),
        's' => (
            vec![vec![
                (0.55, 0.85),
                (0.35, 1.0),
                (0.1, 0.85),
                (0.15, 0.6),
                (0.45, 0.4),
                (0.55, 0.15),
                (0.35, 0.0),
                (0.05, 0.1),
            ]],
            0.65,
        ),
        '0' => (vec![ellipse(0.3, 0.75, 0.3, 0.75, 100.0, 470.0, 16)], 0.75),
        '1' => (
            vec![vec![(0.05, 1.2), (0.25, 1.5), (0.25, 1.5), (0.25, 0.0)]],
            0.5,
        ),
        '2' => (
            vec![vec![
                (0.05, 1.2),
                (0.3, 1.5),
                (0.55, 1.2),
                (0.45, 0.8),
                (0.05, 0.0),
                (0.05, 0.0),
                (0.6, 0.0),
            ]],
            0.75,
        ),
        '3' => (
            vec![vec![
                (0.05, 1.35),
                (0.3, 1.5),
                (0.55, 1.25),
                (0.3, 0.8),
                (0.3, 0.8),
                (0.6, 0.4),
                (0.3, 0.0),
                (0.0, 0.15),
            ]],
            0.75,
        ),
        '4' => (
            vec![vec![
                (0.45, 0.0),
                (0.45, 1.5),
                (0.45, 1.5),
                (0.0, 0.45),
                (0.0, 0.45),
                (0.65, 0.45),
            ]],
            0.8,
        ),
        '5' => (
            vec![vec![
                (0.55, 1.5),
                (0.1, 1.5),
                (0.1, 1.5),
                (0.05, 0.85),
                (0.05, 0.85),
                (0.35, 0.95),
                (0.6, 0.5),
                (0.35, 0.0),
                (0.0, 0.15),
            ]],
            0.75,
        ),
        '6' => (
            vec![vec![
                (0.5, 1.45),
                (0.2, 1.2),
                (0.05, 0.5),
                (0.3, 0.0),
                (0.55, 0.4),
                (0.3, 0.8),
                (0.07, 0.5),
            ]],
            0.75,
        ),
        '7' => (
            vec![vec![(0.0, 1.5), (0.6, 1.5), (0.6, 1.5), (0.2, 0.0)]],
            0.75,
        ),
        '8' => (
            vec![vec![
                (0.3, 0.8),
                (0.55, 1.15),
                (0.3, 1.5),
                (0.05, 1.15),
                (0.3, 0.8),
                (0.6, 0.4),
                (0.3, 0.0),
                (0.0, 0.4),
                (0.3, 0.8),
            ]],
            0.75,
        ),
        '9' => (
            vec![vec![
                (0.55, 1.1),
                (0.3, 0.75),
                (0.05, 1.1),
                (0.3, 1.5),
                (0.55, 1.1),
                (0.5, 0.4),
                (0.2, 0.0),
            ]],
            0.75,
        ),
        _ => (vec![], 0.5),
    };
    Glyph { strokes, advance }
}

/// The dense ideal path of control points (a repeated point is a corner), canvas pixels.
fn dense(ctrl: &[Pt]) -> Vec<Pt> {
    if ctrl.len() < 2 {
        return ctrl.to_vec();
    }
    let n = ctrl.len();
    let mut out = vec![ctrl[0]];
    for i in 0..n - 1 {
        let p0 = ctrl[i.saturating_sub(1)];
        let (p1, p2) = (ctrl[i], ctrl[i + 1]);
        let p3 = ctrl[(i + 2).min(n - 1)];
        let len = (p2.0 - p1.0).hypot(p2.1 - p1.1);
        let steps = ((len / 0.1).ceil() as usize).max(1);
        if len < 1e-4 {
            continue;
        }
        for j in 1..=steps {
            let q = catmull_rom(
                [p0.0, p0.1],
                [p1.0, p1.1],
                [p2.0, p2.1],
                [p3.0, p3.1],
                j as f32 / steps as f32,
            );
            out.push((q[0], q[1]));
        }
    }
    out
}

/// Lays text out: strokes in canvas pixels at `origin` (baseline, left) with x-height `xh`.
fn layout(text: &str, cursive_words: bool, origin: Pt, xh: f32) -> Vec<Vec<Pt>> {
    let to = |x0: f32, p: Pt| (origin.0 + (x0 + p.0) * xh, origin.1 - p.1 * xh);
    let mut strokes = Vec::new();
    let mut x = 0.0;
    if cursive_words {
        for word in text.split(' ') {
            let mut path: Vec<Pt> = vec![to(x - 0.25, (0.0, 0.0))];
            for c in word.chars() {
                let g = cursive(c);
                for p in &g.strokes[0] {
                    path.push(to(x, *p));
                }
                x += g.advance;
            }
            strokes.push(dense(&path));
            x += 0.7;
        }
    } else {
        for c in text.chars() {
            if c == ' ' {
                x += 0.6;
                continue;
            }
            let g = print(c);
            for s in &g.strokes {
                let pts: Vec<Pt> = s.iter().map(|p| to(x, *p)).collect();
                strokes.push(dense(&pts));
            }
            x += g.advance + 0.15;
        }
    }
    strokes
}

/// A row of cursive loops (a prolate cycloid), like "eeee" or "llll".
fn loops(origin: Pt, xh: f32, tall: f32, count: usize) -> Vec<Pt> {
    let n = count * 80;
    (0..=n)
        .map(|i| {
            let t = i as f32 / 80.0 * std::f32::consts::TAU;
            let x = 0.12 * t - 0.32 * t.sin();
            let y = 0.5 * tall * (1.0 - t.cos());
            (origin.0 + x * xh, origin.1 - y * xh)
        })
        .collect()
}

/// The page every case writes.
struct Page {
    width: u32,
    height: u32,
    strokes: Vec<Vec<Pt>>,
    /// Strokes with a forced pressure profile (the ramp): index → (from, to).
    ramps: Vec<(usize, f32, f32)>,
    /// The x-height of each stroke, for its speed.
    xh: Vec<f32>,
    /// The crop of the small cursive rows, magnified in `_zoom.png`.
    crop: (u32, u32, u32, u32),
}

fn page() -> Page {
    let mut strokes = Vec::new();
    let mut xh = Vec::new();
    let mut ramps = Vec::new();
    let mut add = |s: Vec<Vec<Pt>>, h: f32, strokes: &mut Vec<Vec<Pt>>| {
        for st in s {
            strokes.push(st);
            xh.push(h);
        }
    };
    add(
        layout("hola mundo", true, (20.0, 40.0), 8.0),
        8.0,
        &mut strokes,
    );
    add(
        layout("hola mundo", true, (20.0, 85.0), 12.0),
        12.0,
        &mut strokes,
    );
    add(
        layout("Gitaverse 0123456789", false, (20.0, 135.0), 10.0),
        10.0,
        &mut strokes,
    );
    add(
        layout("hola mundo", true, (20.0, 215.0), 22.0),
        22.0,
        &mut strokes,
    );
    add(vec![loops((20.0, 260.0), 10.0, 1.0, 8)], 10.0, &mut strokes);
    add(
        vec![loops((150.0, 260.0), 10.0, 2.0, 6)],
        10.0,
        &mut strokes,
    );
    // A pressure ramp, light to full, and a full-to-light one.
    let ramp: Vec<Pt> = (0..=600).map(|i| (20.0 + i as f32 * 0.5, 290.0)).collect();
    ramps.push((strokes.len(), 0.05, 0.95));
    add(vec![ramp], 10.0, &mut strokes);
    let diag: Vec<Pt> = (0..=400)
        .map(|i| (20.0 + i as f32 * 0.5, 310.0 + i as f32 * 0.12))
        .collect();
    ramps.push((strokes.len(), 0.5, 0.5));
    add(vec![diag], 10.0, &mut strokes);
    // A circle written fast, and a long constant-pressure horizontal line.
    let circle: Vec<Pt> = (0..=720)
        .map(|i| {
            let a = (i as f32 * 0.5).to_radians();
            (300.0 + 25.0 * a.cos(), 330.0 + 25.0 * a.sin())
        })
        .collect();
    add(vec![circle], 30.0, &mut strokes);
    let line: Vec<Pt> = (0..=500).map(|i| (20.0 + i as f32 * 0.5, 370.0)).collect();
    ramps.push((strokes.len(), 0.5, 0.5));
    add(vec![line], 10.0, &mut strokes);
    Page {
        width: 360,
        height: 390,
        strokes,
        ramps,
        xh,
        crop: (10, 15, 150, 80),
    }
}

// ------------------------------------------------------------------ the hand

#[derive(Debug, Clone, Copy, PartialEq)]
enum Delivery {
    /// Every tablet sample is a pointer event with its own time.
    Each,
    /// Only the newest sample of each 60 Hz frame reaches the view.
    Coalesce60,
    /// Every sample reaches the view, in 60 Hz bursts that share the frame's time.
    Burst60,
}

#[derive(Debug, Clone, Copy)]
struct Hand {
    hz: f32,
    delivery: Delivery,
    /// The pressure of the body of a stroke.
    base: f32,
    /// Sensor noise, view pixels (sd).
    noise: f32,
    /// Route pressure through `PenInput` and a fake `XInput2` channel, with this lag (ms).
    xi2_lag: Option<f32>,
    /// With `xi2_lag`: every n-th tablet sample reaches the side channel 3 ms after its own
    /// pointer event (a missed match).
    xi2_late: Option<usize>,
    /// How fast the hand writes: 1 normal, below 1 slower (more samples queued per frame).
    pace: f32,
    /// The pen's lean (tilt x, y in -1..=1 of the tablet's ±64°), `None` for a tablet that
    /// reports no tilt.
    tilt: Option<Pt>,
}

impl Hand {
    const fn tablet(hz: f32) -> Self {
        Self {
            hz,
            delivery: Delivery::Each,
            base: 0.55,
            noise: 0.0,
            xi2_lag: None,
            xi2_late: None,
            pace: 1.0,
            tilt: Some((0.35, -0.25)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    t: f32,
    p: Pt,
    pressure: f32,
    tilt: Option<Pt>,
}

/// The pen's samples along `path` (canvas pixels) at `zoom`: speed by the two-thirds power
/// law in view pixels, pressure ramping in and out.
fn pen_samples(
    path: &[Pt],
    xh: f32,
    zoom: f32,
    hand: Hand,
    ramp: Option<(f32, f32)>,
    rng: &mut Rng,
) -> Vec<Sample> {
    if path.len() == 1 || path.windows(2).all(|w| w[0] == w[1]) {
        // A dot: the pen rests 60 ms.
        let n = (0.06 * hand.hz) as usize + 1;
        return (0..n)
            .map(|i| Sample {
                t: i as f32 / hand.hz,
                p: path[0],
                pressure: 0.2 + 0.4 * (i as f32 / n as f32),
                tilt: hand.tilt,
            })
            .collect();
    }
    let n = path.len();
    // Arc length (view pixels) and radius of curvature at each point.
    let mut s = vec![0.0f32; n];
    for i in 1..n {
        s[i] = s[i - 1] + (path[i].0 - path[i - 1].0).hypot(path[i].1 - path[i - 1].1) * zoom;
    }
    let total = s[n - 1];
    let vxh = xh * zoom;
    let mut v = vec![0.0f32; n];
    for i in 0..n {
        let a = path[i.saturating_sub(2)];
        let b = path[i];
        let c = path[(i + 2).min(n - 1)];
        let (d1, d2) = ((b.0 - a.0, b.1 - a.1), (c.0 - b.0, c.1 - b.1));
        let l1 = d1.0.hypot(d1.1);
        let l2 = d2.0.hypot(d2.1);
        let r = if l1 < 1e-5 || l2 < 1e-5 {
            1e-3
        } else {
            let cross = (d1.0 * d2.1 - d1.1 * d2.0) / (l1 * l2);
            let dot = (d1.0 * d2.0 + d1.1 * d2.1) / (l1 * l2);
            let ang = cross.atan2(dot).abs();
            if ang < 1e-5 {
                1e5
            } else {
                f32::midpoint(l1, l2) * zoom / ang
            }
        };
        let vv = 25.0 * vxh.powf(2.0 / 3.0) * r.powf(1.0 / 3.0);
        v[i] = vv.clamp(1.5 * vxh, 60.0 * vxh);
    }
    // The pen cannot change speed instantly: it slows into a corner and speeds up out of it
    // with a bounded acceleration, so each point is at most as fast as any point within
    // reach allows (v² ≤ v_j² + 2·a·d).
    let accel = 400.0 * vxh;
    let reach = (60.0 * vxh).powi(2) / (2.0 * accel);
    let mut vs = v.clone();
    for i in 0..n {
        let mut best = v[i];
        let mut j = i;
        while j > 0 && s[i] - s[j - 1] <= reach {
            j -= 1;
            best = best.min((v[j] * v[j] + 2.0 * accel * (s[i] - s[j])).sqrt());
        }
        let mut j = i;
        while j + 1 < n && s[j + 1] - s[i] <= reach {
            j += 1;
            best = best.min((v[j] * v[j] + 2.0 * accel * (s[j] - s[i])).sqrt());
        }
        vs[i] = best;
    }
    for i in 0..n {
        let start = (s[i] / (0.4 * vxh)).clamp(0.0, 1.0);
        let end = ((total - s[i]) / (0.3 * vxh)).clamp(0.0, 1.0);
        vs[i] *= 0.15 + 0.85 * start.min(end).sqrt();
    }
    let mean_v = vs.iter().sum::<f32>() / n as f32;
    // Time at each point.
    let mut t = vec![0.0f32; n];
    for i in 1..n {
        let ds = s[i] - s[i - 1];
        t[i] = t[i - 1] + ds / (f32::midpoint(vs[i], vs[i - 1]).max(1e-3) * hand.pace);
    }
    let duration = t[n - 1];
    let mut out = Vec::new();
    let mut k = 0;
    let steps = (duration * hand.hz).ceil() as usize;
    for j in 0..=steps {
        let tj = (j as f32 / hand.hz).min(duration);
        while k + 1 < n - 1 && t[k + 1] < tj {
            k += 1;
        }
        let span = (t[k + 1] - t[k]).max(1e-6);
        let u = ((tj - t[k]) / span).clamp(0.0, 1.0);
        let p = (
            path[k].0 + (path[k + 1].0 - path[k].0) * u,
            path[k].1 + (path[k + 1].1 - path[k].1) * u,
        );
        let sj = s[k] + (s[k + 1] - s[k]) * u;
        let vj = vs[k] + (vs[k + 1] - vs[k]) * u;
        let pressure = if let Some((from, to)) = ramp {
            from + (to - from) * sj / total.max(1e-3)
        } else {
            let body =
                hand.base + 0.15 * (1.0 - vj / mean_v).clamp(-1.0, 1.0) + 0.04 * (sj * 0.15).sin();
            let into = (sj / (0.6 * vxh)).clamp(0.0, 1.0);
            let out_ = ((total - sj) / (0.5 * vxh)).clamp(0.0, 1.0);
            let ease = |x: f32| x * x * (3.0 - 2.0 * x);
            let lift = ease(into).min(ease(out_));
            0.1 + (body - 0.1) * lift
        };
        let noise = hand.noise / zoom;
        let p = (p.0 + rng.gauss() * noise, p.1 + rng.gauss() * noise);
        out.push(Sample {
            t: tj,
            p,
            pressure: pressure.clamp(0.02, 0.98),
            tilt: hand
                .tilt
                .map(|(x, y)| (x + 0.05 * (tj * 3.0).sin(), y + 0.04 * (tj * 2.0).cos())),
        });
        if tj >= duration {
            break;
        }
    }
    out
}

// ------------------------------------------------------------------ a fake XInput2 channel

struct FakeXi2 {
    feed: VecDeque<TabletSample>,
    visible: SampleQueue,
    lag: Duration,
}

impl FakeXi2 {
    fn drain(&mut self, now: Instant) {
        while let Some(s) = self.feed.front() {
            if s.at + self.lag <= now {
                let mut s = *s;
                s.at += self.lag;
                self.visible.push(s);
                self.feed.pop_front();
            } else {
                break;
            }
        }
    }
}

impl PressureSource for FakeXi2 {
    fn label(&self) -> String {
        "fake XInput2".to_owned()
    }
    fn is_hardware(&self) -> bool {
        true
    }
    fn begin_stroke(&mut self, _: (f32, f32), now: Instant) {
        self.drain(now);
        self.visible.begin_stroke();
    }
    fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
        self.drain(now);
        self.visible.take(pos, scale, now).map(|s| s.pen)
    }
    fn event_time(&self) -> Option<Instant> {
        self.visible.event_time()
    }
}

// ------------------------------------------------------------------ driving the editor

struct Case {
    name: String,
    brush: BrushKind,
    size: Option<f32>,
    opacity: Option<f32>,
    zoom: f32,
    hand: Hand,
    /// Turn tilt shading on (as pencil strokes saved before it was off by default).
    tilt_shading: bool,
}

struct Rendered {
    flat: Pixmap,
    /// The largest per-pixel alpha difference between the live display and the committed
    /// layer, over the strokes whose end hook was not cut, and its map: lifting the pen
    /// changes no pixel, so this is 0.
    live_diff: Vec<u8>,
    /// The same over the strokes whose end hook was cut when the pen lifted (the one
    /// exception: the hook's pixels change, those of the segments before it whose curve read
    /// it, and a tapered end's).
    cut_diff: Vec<u8>,
    stored: Vec<Vec<Pt>>,
    /// For each committed stroke whose end hook was cut, the stroke as the pen drew it (as
    /// lifting would commit it with the hook kept, `LayerCache::live_strokes`): the stored
    /// stroke is its first points.
    kept: Vec<Option<Vec<Pt>>>,
    /// The side channel's pressure error against each sample's own, per pointer event.
    pen_errs: Vec<f32>,
    /// Each committed stroke's stored pressures.
    stored_pressure: Vec<Vec<f32>>,
    /// Each stroke's strongest pen pressure (the hand's, before the curve).
    raw_peak: Vec<f32>,
}

fn run(case: &Case, page: &Page) -> Rendered {
    let mut d = Drawing::new(page.width, page.height);
    d.background = Rgb8::WHITE;
    let mut e = Editor::new(Notebook::from_drawing(d), (1200.0, 900.0));
    e.set_tool(Tool::Brush(case.brush));
    if let Some(s) = case.size {
        e.set_size(s);
    }
    if let Some(o) = case.opacity {
        e.set_opacity(o);
    }
    if case.tilt_shading {
        e.set_tilt_shading(true);
    }
    let mut stored_pressure = Vec::new();
    let mut raw_peak = Vec::new();
    e.view.zoom = case.zoom;
    e.ensure_cache();
    let t0 = Instant::now();
    let mut clock = 0.0f32;
    let mut rng = Rng(0x5eed);
    let (w, h) = (page.width as usize, page.height as usize);
    let mut live_diff = vec![0u8; w * h];
    let mut cut_diff = vec![0u8; w * h];
    let mut stored = Vec::new();
    let mut kept = Vec::new();
    let mut pen_errs: Vec<f32> = Vec::new();
    // The window position of canvas point p: zoom and an origin (the view's scale is 1).
    let win = |p: Pt| (100.0 + p.0 * case.zoom, 80.0 + p.1 * case.zoom);
    for (si, path) in page.strokes.iter().enumerate() {
        let ramp = page.ramps.iter().find(|r| r.0 == si).map(|r| (r.1, r.2));
        let samples = pen_samples(path, page.xh[si], case.zoom, case.hand, ramp, &mut rng);
        raw_peak.push(samples.iter().map(|s| s.pressure).fold(0.0, f32::max));
        let at = |t: f32| t0 + Duration::from_secs_f32(t);
        // The view's events: (time, sample).
        let mut events: Vec<(f32, Sample)> = Vec::new();
        let frame = 1.0 / 60.0;
        match case.hand.delivery {
            Delivery::Each => events.extend(samples.iter().map(|s| (clock + s.t, *s))),
            Delivery::Coalesce60 => {
                events.push((clock + samples[0].t, samples[0]));
                let mut next = frame;
                let mut pending: Option<Sample> = None;
                for s in &samples[1..] {
                    while s.t >= next {
                        if let Some(p) = pending.take() {
                            events.push((clock + next, p));
                        }
                        next += frame;
                    }
                    pending = Some(*s);
                }
                if let Some(p) = pending {
                    events.push((clock + next, p));
                }
            }
            Delivery::Burst60 => {
                events.push((clock + samples[0].t, samples[0]));
                for s in &samples[1..] {
                    let f = (s.t / frame).ceil() * frame;
                    events.push((clock + f, *s));
                }
            }
        }
        // The pen input, when pressure goes through the side channel.
        let mut input = case.hand.xi2_lag.map(|lag| {
            let mut feed = VecDeque::new();
            // Hover samples before the touch: no pressure.
            for k in (1..=6).rev() {
                let p = samples[0].p;
                let wp = win((p.0 - k as f32 * 0.6 / case.zoom, p.1 + k as f32 * 0.4));
                feed.push_back(TabletSample {
                    x: wp.0,
                    y: wp.1,
                    pen: PenSample {
                        pressure: 0.0,
                        tilt: samples[0].tilt,
                    },
                    at: at((clock - k as f32 * 0.005).max(0.0)),
                    time: Some(at((clock - k as f32 * 0.005).max(0.0))),
                });
            }
            for (j, s) in samples.iter().enumerate() {
                let wp = win(s.p);
                // A late sample reaches the channel 3 ms after its own pointer event.
                let late = case.hand.xi2_late.is_some_and(|n| j > 2 && j % n == n / 2);
                feed.push_back(TabletSample {
                    x: wp.0,
                    y: wp.1,
                    pen: PenSample {
                        pressure: s.pressure,
                        tilt: s.tilt,
                    },
                    at: at(clock + s.t + if late { 0.003 } else { 0.0 }),
                    time: Some(at(clock + s.t)),
                });
            }
            PenInput::with_hardware(Box::new(FakeXi2 {
                feed,
                visible: SampleQueue::default(),
                lag: Duration::from_secs_f32(lag / 1000.0),
            }))
        });
        // As the view does: the pen state, the event's own time when the side channel has
        // one, and the first point's correction when the press had no pressure. The pressure's
        // error against the sample's own is kept for the input metrics.
        let mut pen_for =
            |s: &Sample, t: f32, first: bool| -> (PenSample, Instant, Option<PenSample>) {
                match input.as_mut() {
                    Some(inp) => {
                        if first {
                            inp.begin_stroke(win(s.p), at(t));
                        }
                        let pen = inp.sample(win(s.p), 1.0, at(t));
                        let when = inp.event_time().unwrap_or(at(t));
                        (pen, when, inp.take_first_pressure())
                    }
                    None => (
                        PenSample {
                            pressure: s.pressure,
                            tilt: s.tilt,
                        },
                        at(t),
                        None,
                    ),
                }
            };
        let xi2 = case.hand.xi2_lag.is_some();
        let (t_first, first) = events[0];
        let (pen, when, _) = pen_for(&first, t_first, true);
        let press = pen_errs.len();
        if xi2 {
            pen_errs.push((pen.pressure - first.pressure).abs());
        }
        e.begin_stroke(first.p, pen, when).unwrap();
        for (t, s) in &events[1..] {
            let (pen, when, fix) = pen_for(s, *t, false);
            if xi2 {
                pen_errs.push((pen.pressure - s.pressure).abs());
            }
            e.extend_stroke(s.p, pen, when);
            if let Some(fix) = fix {
                e.correct_first_pressure(fix);
                pen_errs[press] = (fix.pressure - first.pressure).abs();
            }
        }
        // What lifting the pen would commit with an end hook kept: the stroke on screen.
        let shown = e.cache().live_strokes().first().map(|s| s.points.clone());
        let count = e.drawing().layers[e.active()].strokes.len();
        let before = e.cache().active_pixels().unwrap().clone();
        e.end_stroke();
        let after = e.cache().active_pixels().unwrap();
        // The committed stroke, when there is one, and whether its end hook was cut: it is
        // the first points of the stroke on screen and fewer (any other difference is the
        // engine's, and counts against "lifting changes no pixel").
        let committed = e.drawing().layers[e.active()]
            .strokes
            .get(count)
            .map(|st| st.points.clone());
        let cut = match (&shown, &committed) {
            (Some(shown), Some(st)) => st.len() < shown.len() && shown[..st.len()] == st[..],
            _ => false,
        };
        let diff = if cut { &mut cut_diff } else { &mut live_diff };
        for (i, (a, b)) in before
            .data()
            .chunks(4)
            .zip(after.data().chunks(4))
            .enumerate()
        {
            let dlt = a[3].abs_diff(b[3]);
            diff[i] = diff[i].max(dlt);
        }
        if let Some(st) = committed {
            stored.push(st.iter().map(|p| (p.x, p.y)).collect());
            stored_pressure.push(st.iter().map(|p| p.pressure).collect());
            kept.push(
                shown
                    .filter(|_| cut)
                    .map(|k| k.iter().map(|p| (p.x, p.y)).collect()),
            );
        }
        clock += events.last().unwrap().0 - clock + 0.15;
    }
    let flat = gitaverse_ui_imagination::export::render_flat(e.drawing(), 1.0, true).unwrap();
    Rendered {
        flat,
        live_diff,
        cut_diff,
        stored,
        kept,
        pen_errs,
        stored_pressure,
        raw_peak,
    }
}

// ------------------------------------------------------------------ images

struct Img {
    w: usize,
    h: usize,
    px: Vec<[u8; 3]>,
}

impl Img {
    fn from_pixmap(p: &Pixmap) -> Self {
        let px = p
            .pixels()
            .iter()
            .map(|c| {
                let c = c.demultiply();
                let a = f32::from(c.alpha()) / 255.0;
                let ch = |v: u8| (f32::from(v) * a + 255.0 * (1.0 - a)).round() as u8;
                [ch(c.red()), ch(c.green()), ch(c.blue())]
            })
            .collect();
        Self {
            w: p.width() as usize,
            h: p.height() as usize,
            px,
        }
    }

    fn crop_scale(&self, (x, y, w, h): (u32, u32, u32, u32), k: usize) -> Self {
        let (w, h) = (w as usize, h as usize);
        let mut px = vec![[255; 3]; w * k * h * k];
        for yy in 0..h * k {
            for xx in 0..w * k {
                let sx = (x as usize + xx / k).min(self.w - 1);
                let sy = (y as usize + yy / k).min(self.h - 1);
                px[yy * w * k + xx] = self.px[sy * self.w + sx];
            }
        }
        Self {
            w: w * k,
            h: h * k,
            px,
        }
    }

    /// Draws `path` (source pixels) in red, mapped by the crop and the scale.
    fn overlay(&mut self, path: &[Pt], crop: (u32, u32), k: f32, color: [u8; 3]) {
        for win in path.windows(2) {
            let (a, b) = (win[0], win[1]);
            let len = (b.0 - a.0).hypot(b.1 - a.1) * k;
            let steps = (len * 2.0).ceil().max(1.0) as usize;
            for j in 0..=steps {
                let u = j as f32 / steps as f32;
                let x = ((a.0 + (b.0 - a.0) * u - crop.0 as f32) * k).floor();
                let y = ((a.1 + (b.1 - a.1) * u - crop.1 as f32) * k).floor();
                if x >= 0.0 && y >= 0.0 && (x as usize) < self.w && (y as usize) < self.h {
                    self.px[y as usize * self.w + x as usize] = color;
                }
            }
        }
    }

    fn beside(&self, o: &Self) -> Self {
        let gap = 8;
        let w = self.w + gap + o.w;
        let h = self.h.max(o.h);
        let mut px = vec![[200; 3]; w * h];
        for y in 0..self.h {
            px[y * w..y * w + self.w].copy_from_slice(&self.px[y * self.w..(y + 1) * self.w]);
        }
        for y in 0..o.h {
            let at = y * w + self.w + gap;
            px[at..at + o.w].copy_from_slice(&o.px[y * o.w..(y + 1) * o.w]);
        }
        Self { w, h, px }
    }

    fn save(&self, path: &Path) {
        let flat: Vec<u8> = self.px.iter().flatten().copied().collect();
        image::save_buffer(
            path,
            &flat,
            self.w as u32,
            self.h as u32,
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}

// ------------------------------------------------------------------ measurements

/// The distance from `p` to the polyline `line`, and the arc length along it of the nearest
/// point.
fn nearest_on(p: Pt, line: &[Pt]) -> (f32, f32) {
    let (mut best, mut at, mut s) = (f32::MAX, 0.0, 0.0);
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 {
            (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy);
        if d < best {
            (best, at) = (d, s + t * l2.sqrt());
        }
        s += l2.sqrt();
    }
    (best, at)
}

/// How far the curve the rasterizer walks through the stored points (Catmull-Rom) leaves the
/// ideal path, worst and mean over every third ideal point, less the end hook the engine cut
/// when the pen lifted: the ideal points nearest to the part of the stroke as drawn (`kept`,
/// whose first points are the stored ones) after the stored stroke's last point are left out.
/// Returns (worst, mean) over the rest and the worst distance of those left out from the
/// stored stroke (0 when nothing was cut).
fn fidelity_uncut(ideal: &[Pt], stored: &[Pt], kept: Option<&[Pt]>) -> (f32, f32, f32) {
    if stored.len() < 2 {
        return (0.0, 0.0, 0.0);
    }
    let curve = walked(stored);
    let (on, off) = uncut_points(ideal, stored, kept);
    let dist = |p: &Pt| nearest_on(*p, &curve).0;
    let worst = on.iter().map(dist).fold(0.0, f32::max);
    let mean = on.iter().map(dist).sum::<f32>() / on.len().max(1) as f32;
    let cut = off.iter().map(dist).fold(0.0, f32::max);
    (worst, mean, cut)
}

/// Every third point of the ideal path, split into those off the end hook the engine cut and
/// those on it (nearest to the part of the stroke as drawn, `kept`, after the stored stroke's
/// last point). All are off it when nothing was cut.
fn uncut_points(ideal: &[Pt], stored: &[Pt], kept: Option<&[Pt]>) -> (Vec<Pt>, Vec<Pt>) {
    let every = ideal.iter().step_by(3).copied();
    let Some(kept) = kept.filter(|k| k.len() > stored.len() && !stored.is_empty()) else {
        return (every.collect(), Vec::new());
    };
    let cut_from: f32 = kept[..stored.len()]
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum();
    every.partition(|p| nearest_on(*p, kept).1 <= cut_from + 1e-3)
}

/// Ink (darkness, 0..1 of black on white) summed down each column of rows `y0..y1`, for
/// columns `x0..x1`.
fn column_ink(img: &Img, x0: usize, x1: usize, y0: usize, y1: usize) -> Vec<f32> {
    (x0..x1)
        .map(|x| {
            (y0..y1)
                .map(|y| 1.0 - f32::from(img.px[y * img.w + x][1]) / 255.0)
                .sum()
        })
        .collect()
}

/// Peak darkness down each column.
fn column_peak(img: &Img, x0: usize, x1: usize, y0: usize, y1: usize) -> Vec<f32> {
    (x0..x1)
        .map(|x| {
            (y0..y1)
                .map(|y| 1.0 - f32::from(img.px[y * img.w + x][1]) / 255.0)
                .fold(0.0, f32::max)
        })
        .collect()
}

fn cv(v: &[f32]) -> f32 {
    let m = v.iter().sum::<f32>() / v.len() as f32;
    let var = v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32;
    var.sqrt() / m.max(1e-6)
}

fn main() {
    let out: PathBuf = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("handwriting-out"), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    // `-- <out> quality`: only the stroke quality cases (brushes, edges, retina).
    if std::env::args().nth(2).as_deref() == Some("quality") {
        let mut report = String::new();
        quality(&out, &mut report);
        print!("{report}");
        std::fs::write(out.join("metrics.txt"), report).unwrap();
        return;
    }
    let page = page();
    let mut cases = Vec::new();
    for b in BrushKind::ALL {
        cases.push(Case {
            name: format!("{}_200hz", b.as_str()),
            brush: b,
            size: None,
            opacity: None,
            zoom: 1.0,
            hand: Hand::tablet(200.0),
            tilt_shading: false,
        });
    }
    for b in [BrushKind::Pencil, BrushKind::Ink] {
        let n = b.as_str();
        for (tag, hand, zoom) in [
            ("133hz", Hand::tablet(133.0), 1.0),
            (
                "mouse60",
                Hand {
                    delivery: Delivery::Coalesce60,
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "burst60",
                Hand {
                    delivery: Delivery::Burst60,
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "noise",
                Hand {
                    noise: 0.25,
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "light",
                Hand {
                    base: 0.25,
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "xi2lag4",
                Hand {
                    xi2_lag: Some(4.0),
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "xi2lag0",
                Hand {
                    xi2_lag: Some(0.0),
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "xi2miss",
                Hand {
                    xi2_lag: Some(0.0),
                    xi2_late: Some(7),
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "xi2slow",
                Hand {
                    xi2_lag: Some(0.0),
                    delivery: Delivery::Burst60,
                    pace: 0.3,
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "notilt",
                Hand {
                    tilt: None,
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "grip",
                Hand {
                    tilt: Some((0.55, 0.45)),
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            (
                "lightgrip",
                Hand {
                    base: 0.3,
                    tilt: Some((0.55, 0.45)),
                    ..Hand::tablet(200.0)
                },
                1.0,
            ),
            ("zoom200", Hand::tablet(200.0), 2.0),
            ("zoom50", Hand::tablet(200.0), 0.5),
        ] {
            cases.push(Case {
                name: format!("{n}_{tag}"),
                brush: b,
                size: None,
                opacity: None,
                zoom,
                hand,
                tilt_shading: false,
            });
        }
    }
    for size in [1.5, 6.0] {
        cases.push(Case {
            name: format!("pencil_size{size}"),
            brush: BrushKind::Pencil,
            size: Some(size),
            opacity: None,
            zoom: 1.0,
            hand: Hand::tablet(200.0),
            tilt_shading: false,
        });
    }
    // A pencil as strokes were saved before: tilt shading on, the old default opacity, at a
    // normal and a light writing grip.
    for (tag, base) in [("oldgrip", 0.55), ("oldlightgrip", 0.3)] {
        cases.push(Case {
            name: format!("pencil_{tag}"),
            brush: BrushKind::Pencil,
            size: None,
            opacity: Some(0.9),
            zoom: 1.0,
            hand: Hand {
                base,
                tilt: Some((0.55, 0.45)),
                ..Hand::tablet(200.0)
            },
            tilt_shading: true,
        });
    }
    for op in [0.3, 0.6] {
        cases.push(Case {
            name: format!("pencil_opacity{op}"),
            brush: BrushKind::Pencil,
            size: None,
            opacity: Some(op),
            zoom: 1.0,
            hand: Hand::tablet(200.0),
            tilt_shading: false,
        });
    }
    let mut report = String::new();
    let mut input_report = String::new();
    let mut render_report = String::new();
    for case in &cases {
        let r = run(case, &page);
        let img = Img::from_pixmap(&r.flat);
        img.save(&out.join(format!("{}.png", case.name)));
        // The magnified crop, plain and with the ideal path in red.
        let k = 6;
        let plain = img.crop_scale(page.crop, k);
        let mut lined = img.crop_scale(page.crop, k);
        for s in &page.strokes {
            lined.overlay(s, (page.crop.0, page.crop.1), k as f32, [230, 20, 20]);
        }
        for s in &r.stored {
            for p in s {
                let x = ((p.0 - page.crop.0 as f32) * k as f32) as i64;
                let y = ((p.1 - page.crop.1 as f32) * k as f32) as i64;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (x, y) = (x + dx, y + dy);
                    if x >= 0 && y >= 0 && (x as usize) < lined.w && (y as usize) < lined.h {
                        lined.px[y as usize * lined.w + x as usize] = [20, 120, 255];
                    }
                }
            }
        }
        plain
            .beside(&lined)
            .save(&out.join(format!("{}_zoom.png", case.name)));
        // Details, magnified: the start of the constant line, the circle, the loops, the
        // print row and the big word.
        for (tag, rect, k) in [
            ("line", (16, 362, 60, 16), 12),
            ("circle", (270, 300, 60, 60), 8),
            ("loops", (14, 236, 100, 30), 8),
            ("print", (14, 112, 120, 30), 8),
            ("big", (14, 160, 120, 62), 6),
            ("ramp", (14, 282, 160, 16), 6),
        ] {
            let plain = img.crop_scale(rect, k);
            let mut lined = img.crop_scale(rect, k);
            for s in &page.strokes {
                lined.overlay(s, (rect.0, rect.1), k as f32, [230, 20, 20]);
            }
            plain
                .beside(&lined)
                .save(&out.join(format!("{}_{tag}.png", case.name)));
        }
        // The live/commit difference, and the same where an end hook was cut.
        let (w, h) = (page.width as usize, page.height as usize);
        let cut_strokes = r.kept.iter().filter(|k| k.is_some()).count();
        let cut_max = r.cut_diff.iter().copied().max().unwrap_or(0);
        let cut_px = r.cut_diff.iter().filter(|v| **v > 8).count();
        let diff_max = r.live_diff.iter().copied().max().unwrap_or(0);
        let diff_px = r.live_diff.iter().filter(|v| **v > 8).count();
        let mut nz: Vec<u8> = r.live_diff.iter().copied().filter(|v| *v > 0).collect();
        nz.sort_unstable();
        let diff_med = nz.get(nz.len() / 2).copied().unwrap_or(0);
        let diff_p90 = nz.get(nz.len() * 9 / 10).copied().unwrap_or(0);
        if diff_max > 8 {
            let px = r
                .live_diff
                .iter()
                .map(|v| {
                    let s = (u16::from(*v) * 4).min(255) as u8;
                    [255, 255 - s, 255 - s]
                })
                .collect();
            Img { w, h, px }.save(&out.join(format!("{}_livediff.png", case.name)));
        }
        // Shape: how far the stored points leave the ideal path (the small cursive word), less
        // the end hooks the engine cut (how far the ideal path's cut hooks lie from the stored
        // stroke is `cut_shape`).
        let mut worst: f32 = 0.0;
        let mut cut_shape: f32 = 0.0;
        let mut mean = 0.0;
        let mut cnt = 0.0;
        let kept = |i: usize| r.kept.get(i).and_then(Option::as_deref);
        for (i, s) in page.strokes.iter().enumerate().take(4) {
            if let Some(st) = r.stored.get(i) {
                // Against the curve the rasterizer walks (Catmull-Rom through the points).
                let (wst, m, c) = fidelity_uncut(s, st, kept(i));
                worst = worst.max(wst);
                cut_shape = cut_shape.max(c);
                mean += m;
                cnt += 1.0;
            }
        }
        // The fast circle: how far its curve strays from the true circle.
        let ci = page.strokes.len() - 2;
        let (circle_worst, circle_mean) = r.stored.get(ci).map_or((0.0, 0.0), |st| {
            let (wst, m, c) = fidelity_uncut(&page.strokes[ci], st, kept(ci));
            cut_shape = cut_shape.max(c);
            (wst, m)
        });
        // Beading and width along the constant-pressure line (y 370) and diagonal.
        let line = column_ink(&img, 40, 250, 362, 380);
        let line_peak = column_peak(&img, 40, 250, 362, 380);
        let line_mean = line.iter().sum::<f32>() / line.len() as f32;
        let peak_mean = line_peak.iter().sum::<f32>() / line_peak.len() as f32;
        // The ramp at y 290: ink width at light, mid and full pressure.
        let ramp = column_ink(&img, 20, 320, 278, 302);
        let at = |f: f32| {
            let i = (f * 299.0) as usize;
            ramp[i.saturating_sub(3)..(i + 3).min(299)]
                .iter()
                .sum::<f32>()
                / 6.0
        };
        let ramp_peak = column_peak(&img, 20, 320, 278, 302);
        let at_peak = |f: f32| ramp_peak[(f * 299.0) as usize];
        let points: usize = r.stored.iter().map(Vec::len).sum();
        let _ = writeln!(
            report,
            "{:22} shape worst {:5.2} mean {:5.3} px circle {:4.2}/{:5.3} | line ink/col {:5.2} cv {:5.3} peak {:4.2} \
             peak-cv {:5.3} | ramp ink 10% {:4.2} 30% {:4.2} 60% {:4.2} 95% {:4.2} \
             peak 10% {:4.2} 30% {:4.2} 95% {:4.2} | live≠commit max {:3} px>8 {:5} med {:3} p90 {:3} | points {} \
             | end hooks cut {:3}: shape there {:4.2} px, live≠commit there max {:3} px>8 {:5}",
            case.name,
            worst,
            mean / cnt,
            circle_worst,
            circle_mean,
            line_mean,
            cv(&line),
            peak_mean,
            cv(&line_peak),
            at(0.06),
            at(0.28),
            at(0.6),
            at(0.95),
            at_peak(0.06),
            at_peak(0.28),
            at_peak(0.95),
            diff_max,
            diff_px,
            diff_med,
            diff_p90,
            points,
            cut_strokes,
            cut_shape,
            cut_max,
            cut_px,
        );
        input_metrics(&mut input_report, &case.name, &page, &r);
        render_metrics(&mut render_report, &case.name, &page, &r, &img);
    }
    pencil_pressure(&out, &mut report);
    quality(&out, &mut report);
    print!("{report}");
    print!("{render_report}");
    std::fs::write(out.join("render_metrics.txt"), &render_report).unwrap();
    std::fs::write(out.join("metrics.txt"), report).unwrap();
    print!("{input_report}");
    std::fs::write(out.join("input_metrics.txt"), input_report).unwrap();
}

// ------------------------------------------------------------------ the pencil's pressure response

/// The pressures of the `pencil_pressure` lines (after the curve, which is the default
/// straight one).
const PP_LINES: [f32; 5] = [0.05, 0.2, 0.35, 0.5, 1.0];
/// The y of line `i` (a pixel centre, so its centre row is fully covered at every pressure).
fn pp_line_y(i: usize) -> f32 {
    20.5 + 20.0 * i as f32
}
/// The y of the ramp, 0 to 1 from left to right (x 20 to 340).
const PP_RAMP_Y: f32 = 130.5;
const PP_W: u32 = 360;
const PP_H: u32 = 260;

/// The `pencil_pressure` page: each stroke's path and its pressure from start to end.
fn pp_page() -> Vec<(Vec<Pt>, f32, f32)> {
    let mut out = Vec::new();
    for (i, p) in PP_LINES.iter().enumerate() {
        let y = pp_line_y(i);
        out.push((vec![(20.0, y), (300.0, y)], *p, *p));
    }
    out.push((vec![(20.0, PP_RAMP_Y), (340.0, PP_RAMP_Y)], 0.0, 1.0));
    // Handwriting at a constant light (0.3) and medium (0.6) grip, at two sizes.
    for (p, y) in [(0.3, 185.0), (0.6, 235.0)] {
        for (x, xh) in [(20.0, 12.0), (215.0, 8.0)] {
            for word in layout("hola mundo", true, (x, y), xh) {
                out.push((word, p, p));
            }
        }
    }
    out
}

/// Points every `step` pixels along `path`, with the share of the path walked.
fn pp_resample(path: &[Pt], step: f32) -> Vec<(Pt, f32)> {
    let mut len = vec![0.0f32];
    for w in path.windows(2) {
        len.push(len.last().unwrap() + (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1));
    }
    let total = *len.last().unwrap();
    if total < step {
        // A dot: the pen rests 60 ms.
        return (0..12).map(|_| (path[0], 0.0)).collect();
    }
    let n = (total / step).ceil() as usize;
    let mut out = Vec::with_capacity(n + 1);
    let mut k = 0;
    for j in 0..=n {
        let s = (j as f32 * step).min(total);
        while k + 2 < len.len() && len[k + 1] < s {
            k += 1;
        }
        let span = (len[k + 1] - len[k]).max(1e-6);
        let u = ((s - len[k]) / span).clamp(0.0, 1.0);
        let (a, b) = (path[k], path[k + 1]);
        out.push(((a.0 + (b.0 - a.0) * u, a.1 + (b.1 - a.1) * u), s / total));
    }
    out
}

/// Draws the `pencil_pressure` page with the default pencil (size 3, opacity 1, pressure
/// drives both, no tilt, no taper) in black, a sample every 5 ms and 0.75 px (150 px/s). With
/// `xi2`, pressure goes through `PenInput` and the fake `XInput2` channel: six hover samples
/// at zero pressure before each touch, every 7th sample 3 ms late. Returns the page and each
/// stroke's stored pressures.
fn pp_run(xi2: bool) -> (Pixmap, Vec<Vec<f32>>) {
    let mut d = Drawing::new(PP_W, PP_H);
    d.background = Rgb8::WHITE;
    let mut e = Editor::new(Notebook::from_drawing(d), (1200.0, 900.0));
    e.set_tool(Tool::Brush(BrushKind::Pencil));
    e.set_rgb(Rgb8::BLACK);
    e.view.zoom = 1.0;
    e.ensure_cache();
    let t0 = Instant::now();
    let at = |t: f32| t0 + Duration::from_secs_f32(t);
    let win = |p: Pt| (100.0 + p.0, 80.0 + p.1);
    let mut clock = 0.2f32;
    let mut stored = Vec::new();
    for (path, from, to) in pp_page() {
        let samples: Vec<(f32, Pt, f32)> = pp_resample(&path, 0.75)
            .into_iter()
            .enumerate()
            .map(|(j, (p, f))| (clock + j as f32 * 0.005, p, from + (to - from) * f))
            .collect();
        let mut input = xi2.then(|| {
            let mut feed = VecDeque::new();
            let first = samples[0].1;
            for k in (1..=6).rev() {
                let wp = win((first.0 - k as f32 * 0.6, first.1 + k as f32 * 0.4));
                let t = at(clock - k as f32 * 0.005);
                feed.push_back(TabletSample {
                    x: wp.0,
                    y: wp.1,
                    pen: PenSample {
                        pressure: 0.0,
                        tilt: None,
                    },
                    at: t,
                    time: Some(t),
                });
            }
            for (j, (t, p, pressure)) in samples.iter().enumerate() {
                let wp = win(*p);
                let late = j > 2 && j % 7 == 3;
                feed.push_back(TabletSample {
                    x: wp.0,
                    y: wp.1,
                    pen: PenSample {
                        pressure: *pressure,
                        tilt: None,
                    },
                    at: at(t + if late { 0.003 } else { 0.0 }),
                    time: Some(at(*t)),
                });
            }
            PenInput::with_hardware(Box::new(FakeXi2 {
                feed,
                visible: SampleQueue::default(),
                lag: Duration::ZERO,
            }))
        });
        let mut pen_for = |t: f32, p: Pt, pressure: f32, first: bool| match input.as_mut() {
            Some(inp) => {
                if first {
                    inp.begin_stroke(win(p), at(t));
                }
                let pen = inp.sample(win(p), 1.0, at(t));
                let when = inp.event_time().unwrap_or(at(t));
                (pen, when, inp.take_first_pressure())
            }
            None => (
                PenSample {
                    pressure,
                    tilt: None,
                },
                at(t),
                None,
            ),
        };
        let (t, p, pressure) = samples[0];
        let (pen, when, _) = pen_for(t, p, pressure, true);
        e.begin_stroke(p, pen, when).unwrap();
        for (t, p, pressure) in &samples[1..] {
            let (pen, when, fix) = pen_for(*t, *p, *pressure, false);
            e.extend_stroke(*p, pen, when);
            if let Some(fix) = fix {
                e.correct_first_pressure(fix);
            }
        }
        e.end_stroke();
        if let Some(st) = e
            .drawing()
            .layers
            .get(e.active())
            .and_then(|l| l.strokes.last())
        {
            stored.push(st.points.iter().map(|p| p.pressure).collect());
        }
        clock = samples.last().unwrap().0 + 0.15;
    }
    let flat = gitaverse_ui_imagination::export::render_flat(e.drawing(), 1.0, true).unwrap();
    (flat, stored)
}

/// `p` drawn at `k` with bilinear sampling, as the canvas shows a page below 2× zoom (no
/// mipmaps: the worst case for the paper grain's aliasing).
fn pp_minify(p: &Pixmap, k: f32) -> Pixmap {
    let w = (p.width() as f32 * k).ceil() as u32;
    let h = (p.height() as f32 * k).ceil() as u32;
    let mut out = Pixmap::new(w, h).unwrap();
    out.fill(tiny_skia::Color::WHITE);
    out.draw_pixmap(
        0,
        0,
        p.as_ref(),
        &tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            ..tiny_skia::PixmapPaint::default()
        },
        tiny_skia::Transform::from_scale(k, k),
        None,
    );
    out
}

/// One line's measurements over columns `x0..x1` around row `y` (its centre row): rows
/// touched (any pixel of a 9-column block darker than 0.02), peak alpha (the centre row's
/// darkest pixel: a paper ridge), mean darkness (the centre row's mean: alpha × the share of
/// paper marked) and ink per column (darkness summed down a column).
fn pp_line(img: &Img, x0: usize, x1: usize, y: usize) -> (f32, f32, f32, f32) {
    let (y0, y1) = (y - 6, y + 7);
    let blocks: Vec<f32> = (x0..x1)
        .step_by(9)
        .map(|bx| {
            (y0..y1)
                .filter(|yy| (bx..(bx + 9).min(x1)).any(|xx| darkness(img, xx, *yy) > 0.02))
                .count() as f32
        })
        .collect();
    let rows = blocks.iter().sum::<f32>() / blocks.len() as f32;
    let centre: Vec<f32> = (x0..x1).map(|x| darkness(img, x, y)).collect();
    let peak = centre.iter().copied().fold(0.0, f32::max);
    let mean = centre.iter().sum::<f32>() / centre.len() as f32;
    let ink = column_ink(img, x0, x1, y0, y1);
    (rows, peak, mean, ink.iter().sum::<f32>() / ink.len() as f32)
}

/// The `pencil_pressure` case: five lines at 0.05, 0.2, 0.35, 0.5 and 1.0, a 0 → 1 ramp and
/// handwriting at a constant 0.3 and 0.6, written as PNGs (also as the canvas shows them at
/// fit-like zooms of 0.5 and 0.33), with their measurements appended to `report`.
fn pencil_pressure(out: &Path, report: &mut String) {
    use gitaverse_ui_imagination::raster::{pencil_grain_factor, pencil_response};
    let _ = writeln!(
        report,
        "\n== pencil_pressure (size 3, opacity 1, pressure drives both, no tilt, no taper, black)\n\
         response:  p    | diam px | ridge alpha | mean grain | mean dark"
    );
    for p in [0.05, 0.2, 0.35, 0.5, 1.0] {
        let (w, a, _) = pencil_response(p);
        let mut g = 0.0f64;
        for y in 0..256 {
            for x in 0..256 {
                g += f64::from(pencil_grain_factor(p, x, y));
            }
        }
        let g = (g / 65536.0) as f32;
        let _ = writeln!(
            report,
            "           {p:4.2} | {:7.3} | {a:11.3} | {g:10.3} | {:9.3}",
            3.0 * w,
            a * g
        );
    }
    for (tag, xi2) in [("pencil_pressure", false), ("pencil_pressure_xi2", true)] {
        let (flat, stored) = pp_run(xi2);
        let img = Img::from_pixmap(&flat);
        img.save(&out.join(format!("{tag}.png")));
        img.crop_scale((14, 10, 200, 128), 4)
            .save(&out.join(format!("{tag}_lines.png")));
        img.crop_scale((14, 120, 332, 22), 4)
            .save(&out.join(format!("{tag}_ramp.png")));
        img.crop_scale((14, 160, 340, 90), 3)
            .save(&out.join(format!("{tag}_words.png")));
        let _ = writeln!(
            report,
            "{tag}: line  p    | rows touched | peak alpha | mean dark | ink/col | stored p"
        );
        let mut inks = Vec::new();
        for (i, p) in PP_LINES.iter().enumerate() {
            let (rows, peak, mean, ink) = pp_line(&img, 60, 260, pp_line_y(i) as usize);
            inks.push(ink);
            let s = &stored[i];
            let (lo, hi) = s
                .iter()
                .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
            let _ = writeln!(
                report,
                "      {p:4.2} | {rows:12.2} | {peak:10.3} | {mean:9.3} | {ink:7.3} | {lo:.3}..{hi:.3}"
            );
        }
        let _ = writeln!(
            report,
            "      ratios: ink 1.0/0.2 {:.2}, ink 1.0/0.05 {:.2}",
            inks[4] / inks[1],
            inks[4] / inks[0]
        );
        // The ramp: ±3 columns around each pressure, and whether it darkens steadily.
        let ramp_at = |img: &Img, k: f32, f: f32| {
            let x = ((20.0 + 320.0 * f) * k) as usize;
            let y = (PP_RAMP_Y * k) as usize;
            let x0 = x.saturating_sub(3).max((20.0 * k) as usize + 1);
            let x1 = (x + 4).min((340.0 * k) as usize - 1);
            let ink = column_ink(img, x0, x1, y.saturating_sub(5), y + 6);
            let peak = column_peak(img, x0, x1, y.saturating_sub(5), y + 6);
            (
                ink.iter().sum::<f32>() / ink.len() as f32,
                peak.iter().sum::<f32>() / peak.len() as f32,
            )
        };
        let drops = |img: &Img, k: f32| {
            let y = (PP_RAMP_Y * k) as usize;
            let ink = column_ink(
                img,
                (24.0 * k) as usize,
                (336.0 * k) as usize,
                y.saturating_sub(5),
                y + 6,
            );
            let avg: Vec<f32> = ink
                .chunks(((12.0 * k) as usize).max(2))
                .map(|c| c.iter().sum::<f32>() / c.len() as f32)
                .collect();
            avg.windows(2).filter(|w| w[1] < w[0] - 0.02).count()
        };
        let mut line = String::from("      ramp ink/col (peak):");
        for f in [0.05, 0.2, 0.35, 0.5, 0.8, 1.0] {
            let (ink, peak) = ramp_at(&img, 1.0, f);
            let _ = write!(line, " {f:.2} {ink:.2} ({peak:.2})");
        }
        let _ = writeln!(report, "{line} | drops {}", drops(&img, 1.0));
        // The words: the darkest 5 % of their inked pixels (the readable core) and the mean.
        for (p, y0) in [(0.3, 165usize), (0.6, 215usize)] {
            let mut px: Vec<f32> = (y0..y0 + 30)
                .flat_map(|y| (14..350).map(move |x| (x, y)))
                .map(|(x, y)| darkness(&img, x, y))
                .filter(|d| *d > 0.02)
                .collect();
            let mean = px.iter().sum::<f32>() / px.len().max(1) as f32;
            let core = percentile_of(&mut px, 0.95);
            let _ = writeln!(
                report,
                "      words at {p:.1}: inked px {} mean dark {mean:.3} core (p95) {core:.3}",
                px.len()
            );
        }
        // As the canvas shows the page at fit-like zooms (bilinear, no mipmaps).
        for (k, name) in [(0.5, "fit50"), (0.33, "fit33")] {
            let small = Img::from_pixmap(&pp_minify(&flat, k));
            small.save(&out.join(format!("{tag}_{name}.png")));
            small
                .crop_scale((0, 0, small.w as u32, small.h as u32), 3)
                .save(&out.join(format!("{tag}_{name}_x3.png")));
            let mut line = format!("      at zoom {k}: line peak");
            for (i, p) in PP_LINES.iter().enumerate() {
                let y = (pp_line_y(i) * k) as usize;
                let peak = column_peak(
                    &small,
                    (60.0 * k) as usize,
                    (260.0 * k) as usize,
                    y.saturating_sub(3),
                    y + 4,
                );
                let _ = write!(
                    line,
                    " {p:.2} {:.2} (cv {:.2})",
                    peak.iter().sum::<f32>() / peak.len() as f32,
                    cv(&peak)
                );
            }
            let _ = writeln!(report, "{line} | ramp drops {}", drops(&small, k));
        }
    }
}

// ------------------------------------------------------------------ input metrics

/// The sharp turns (cusps and corners) of an ideal path: points where it turns more than 100°
/// within ±0.3 px.
fn cusps(ideal: &[Pt]) -> Vec<Pt> {
    let k = 3;
    let n = ideal.len();
    if n < 2 * k + 1 {
        return Vec::new();
    }
    let turn = |i: usize| {
        let (a, b, c) = (ideal[i - k], ideal[i], ideal[i + k]);
        let (d1, d2) = ((b.0 - a.0, b.1 - a.1), (c.0 - b.0, c.1 - b.1));
        let l = d1.0.hypot(d1.1) * d2.0.hypot(d2.1);
        if l < 1e-9 {
            0.0
        } else {
            ((d1.0 * d2.0 + d1.1 * d2.1) / l)
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees()
        }
    };
    let angles: Vec<f32> = (0..n)
        .map(|i| if i < k || i + k >= n { 0.0 } else { turn(i) })
        .collect();
    (k..n - k)
        .filter(|&i| {
            angles[i] > 100.0
                && (i - k..i).all(|j| angles[j] < angles[i])
                && (i + 1..=i + k).all(|j| angles[j] <= angles[i])
        })
        .map(|i| ideal[i])
        .collect()
}

/// The distance from `p` to the polyline `line`.
fn to_polyline(p: Pt, line: &[Pt]) -> f32 {
    line.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 0.0 {
                (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
        })
        .fold(f32::MAX, f32::min)
}

/// Input quality: how much of the sharp turns of the small (8 px x-height) cursive words the
/// stored curve cuts off, and, through the side channel, how far the pressure strays from each
/// sample's own.
fn input_metrics(report: &mut String, name: &str, page: &Page, r: &Rendered) {
    let mut cuts = Vec::new();
    for (i, s) in page.strokes.iter().enumerate().take(4) {
        if page.xh[i] > 8.0 {
            continue;
        }
        if let Some(st) = r.stored.get(i) {
            let curve = walked(st);
            cuts.extend(cusps(s).into_iter().map(|c| to_polyline(c, &curve)));
        }
    }
    let worst = cuts.iter().copied().fold(0.0, f32::max);
    let mean = cuts.iter().sum::<f32>() / cuts.len().max(1) as f32;
    // The shape of the four small cursive words, as in metrics.txt, to three decimals, and
    // where its worst deviation is.
    // Less the end hooks the engine cut, as there.
    let kept = |i: usize| r.kept.get(i).and_then(Option::as_deref);
    let mut shape: (f32, Pt) = (0.0, (0.0, 0.0));
    for (i, s) in page.strokes.iter().enumerate().take(4) {
        if let Some(st) = r.stored.get(i) {
            let curve = walked(st);
            for p in uncut_points(s, st, kept(i)).0 {
                let d = to_polyline(p, &curve);
                if d > shape.0 {
                    shape = (d, p);
                }
            }
        }
    }
    let ci = page.strokes.len() - 2;
    let circle = r.stored.get(ci).map_or((0.0, 0.0), |st| {
        let (worst, mean, _) = fidelity_uncut(&page.strokes[ci], st, kept(ci));
        (worst, mean)
    });
    let points: usize = r.stored.iter().map(Vec::len).sum();
    let pen = if r.pen_errs.is_empty() {
        "pressure from the pen".to_owned()
    } else {
        let max = r.pen_errs.iter().copied().fold(0.0, f32::max);
        let mean = r.pen_errs.iter().sum::<f32>() / r.pen_errs.len() as f32;
        let big = r.pen_errs.iter().filter(|e| **e > 0.025).count();
        format!(
            "xi2 pressure err max {max:5.3} mean {mean:6.4} >0.025 {big:4} of {:5}",
            r.pen_errs.len()
        )
    };
    let _ = writeln!(
        report,
        "{name:22} cusp cut (8 px) worst {worst:4.2} mean {mean:5.3} over {:2} | shape worst {:5.3} at ({:.1}, {:.1}) circle {:5.3}/{:5.3} | {pen} | points {points}",
        cuts.len(),
        shape.0,
        shape.1.0,
        shape.1.1,
        circle.0,
        circle.1
    );
}

// ------------------------------------------------------------------ render metrics

/// The curve the rasterizer walks through stored points (centripetal Catmull-Rom), densely.
fn walked(ctrl: &[Pt]) -> Vec<Pt> {
    if ctrl.len() < 2 {
        return ctrl.to_vec();
    }
    let n = ctrl.len();
    let mut out = vec![ctrl[0]];
    for i in 0..n - 1 {
        let p0 = ctrl[i.saturating_sub(1)];
        let (p1, p2) = (ctrl[i], ctrl[i + 1]);
        let p3 = ctrl[(i + 2).min(n - 1)];
        let len = (p2.0 - p1.0).hypot(p2.1 - p1.1);
        if len < 1e-4 {
            continue;
        }
        let steps = ((len / 0.1).ceil() as usize).max(1);
        for j in 1..=steps {
            let q = catmull_rom_centripetal(
                [p0.0, p0.1],
                [p1.0, p1.1],
                [p2.0, p2.1],
                [p3.0, p3.1],
                j as f32 / steps as f32,
            );
            out.push((q[0], q[1]));
        }
    }
    out
}

fn darkness(img: &Img, x: usize, y: usize) -> f32 {
    1.0 - f32::from(img.px[y * img.w + x][1]) / 255.0
}

fn bbox(path: &[Pt]) -> (f32, f32, f32, f32) {
    path.iter().fold(
        (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
        |(a, b, c, d), p| (a.min(p.0), b.min(p.1), c.max(p.0), d.max(p.1)),
    )
}

fn percentile_of(v: &mut [f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[((v.len() - 1) as f32 * p).round() as usize]
}

/// How the ink looks: the width of the constant line, self-overlap on the big word, the i of
/// the print row (its dot against its stem, the stem's stored pressure and width), whether the
/// ramp darkens steadily, and the live/commit difference as a share of the inked pixels.
fn render_metrics(report: &mut String, name: &str, page: &Page, r: &Rendered, img: &Img) {
    // The constant line (y 370): rows darker than 0.05 per column, and its column ink
    // smoothed over 9 columns (paper grain varies from pixel to pixel).
    let widths: Vec<f32> = (40..250)
        .map(|x| (362..380).filter(|y| darkness(img, x, *y) > 0.05).count() as f32)
        .collect();
    let line_width = widths.iter().sum::<f32>() / widths.len() as f32;
    let ink = column_ink(img, 40, 250, 362, 380);
    let smooth: Vec<f32> = ink
        .windows(9)
        .map(|w| w.iter().sum::<f32>() / 9.0)
        .collect();
    let smooth_cv = cv(&smooth);
    // Self-overlap on the big cursive words (the last cursive row): the 99th percentile of
    // the inked pixels' darkness against the median core darkness (each column's peak).
    let (bx, by, bw, bh) = (14usize, 160usize, 330usize, 62usize);
    let mut px = Vec::new();
    let mut cores = Vec::new();
    for x in bx..bx + bw {
        let mut peak: f32 = 0.0;
        for y in by..by + bh {
            let d = darkness(img, x, y);
            if d > 0.05 {
                px.push(d);
            }
            peak = peak.max(d);
        }
        if peak > 0.05 {
            cores.push(peak);
        }
    }
    let p99 = percentile_of(&mut px, 0.99);
    let core = percentile_of(&mut cores, 0.5);
    // The print row's i: stroke 5 is its stem, 6 its dot (after four cursive words and G).
    let (stem, dot) = (&page.strokes[5], &page.strokes[6]);
    let (sx0, sy0, sx1, sy1) = bbox(stem);
    let mut stem_peaks = Vec::new();
    let mut stem_widths = Vec::new();
    let y_from = (sy0 + 0.3 * (sy1 - sy0)) as usize;
    let y_to = (sy0 + 0.7 * (sy1 - sy0)) as usize;
    for y in y_from..=y_to {
        let row: Vec<f32> = ((sx0 - 6.0) as usize..=(sx1 + 6.0) as usize)
            .map(|x| darkness(img, x, y))
            .collect();
        stem_peaks.push(row.iter().copied().fold(0.0, f32::max));
        // Twice its right half, 3 px (G's bar is just left of it, t's stem 4.5 px right).
        let cx = f32::midpoint(sx0, sx1).floor() as usize;
        let right: f32 = (cx..=cx + 2).map(|x| darkness(img, x, y)).sum();
        stem_widths.push(2.0 * right);
    }
    let stem_dark = percentile_of(&mut stem_peaks, 0.5);
    let stem_ink = percentile_of(&mut stem_widths, 0.5);
    let (dx0, dy0, dx1, dy1) = bbox(dot);
    let mut dot_peak: f32 = 0.0;
    // (Rows from 4 px above to 2 px below it: the stem's top is 4.5 px below.)
    for y in (dy0 - 4.0) as usize..=(dy1 + 2.0) as usize {
        for x in (dx0 - 4.0) as usize..=(dx1 + 4.0) as usize {
            dot_peak = dot_peak.max(darkness(img, x, y));
        }
    }
    let stem_pressure = r
        .stored_pressure
        .get(5)
        .map_or(0.0, |p| p.iter().copied().fold(0.0, f32::max));
    let stem_raw = r.raw_peak.get(5).copied().unwrap_or(1.0);
    // The constant line's ink per column at its middle, for the stem's width.
    let line_ink = ink.iter().sum::<f32>() / ink.len() as f32;
    // The ramp: peak darkness averaged over 6 columns, every 6 columns; a step down of more
    // than 0.02 breaks monotony.
    let ramp = column_peak(img, 20, 320, 278, 302);
    let avg: Vec<f32> = ramp
        .chunks(6)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect();
    let drops = avg.windows(2).filter(|w| w[1] < w[0] - 0.02).count();
    // Live against commit, as a share of the inked pixels.
    let inked = img
        .px
        .iter()
        .filter(|p| 1.0 - f32::from(p[1]) / 255.0 > 0.02)
        .count()
        .max(1);
    let diff8 = r.live_diff.iter().filter(|v| **v > 8).count();
    // Where the circle strays most from the curve through its stored points, as an angle
    // (0° is where it starts, at the right; it runs clockwise on screen).
    let ci = page.strokes.len() - 2;
    let mut circle_at = (0.0f32, 0.0f32);
    if let Some(st) = r.stored.get(ci) {
        let curve = walked(st);
        let kept = r.kept.get(ci).and_then(Option::as_deref);
        for p in &uncut_points(&page.strokes[ci], st, kept).0 {
            let d = to_polyline(*p, &curve);
            if d > circle_at.0 {
                circle_at = (
                    d,
                    (p.1 - 330.0)
                        .atan2(p.0 - 300.0)
                        .to_degrees()
                        .rem_euclid(360.0),
                );
            }
        }
    }
    // How far the stored points themselves are off the circle (input, not the curve).
    let points_off = r.stored.get(ci).map_or(0.0, |st| {
        st.iter()
            .map(|p| ((p.0 - 300.0).hypot(p.1 - 330.0) - 25.0).abs())
            .fold(0.0, f32::max)
    });
    let _ = writeln!(
        report,
        "{name:22} circle worst {:4.2} at {:3.0}° (points off {points_off:4.2}) | line width {line_width:4.2} smooth-cv {smooth_cv:5.3} | big p99 {p99:4.2} core {core:4.2} ratio {:4.2} | \
         i dot {dot_peak:4.2} stem {stem_dark:4.2} ratio {:4.2} | stem p {stem_pressure:4.2} of raw {stem_raw:4.2} ({:4.2}) ink {:4.2}x line | \
         ramp drops {drops} | live px>8 {:5.2}% of {inked}",
        circle_at.0,
        circle_at.1,
        p99 / core.max(1e-3),
        dot_peak / stem_dark.max(1e-3),
        stem_pressure / stem_raw.max(1e-3),
        stem_ink / line_ink.max(1e-3),
        100.0 * diff8 as f32 / inked as f32,
    );
}

// ------------------------------------------------------------------ stroke quality: brushes, edges, retina

/// The ink of the quality cases (a near-black, as in the photos).
const Q_INK: Rgb8 = Rgb8::new(0x1d, 0x1d, 0x1f);
/// The frame colours of the on-screen renders.
const Q_STYLE: gitaverse_ui_imagination::viewport::FrameStyle =
    gitaverse_ui_imagination::viewport::FrameStyle {
        workspace: Rgb8::new(20, 20, 28),
        outline: [255, 255, 255, 40],
        ruler: [140, 120, 255, 255],
    };
/// A Retina screen's scale factor, the zoom of the photos and the view (logical pixels) of a
/// 14-inch laptop's window.
const Q_RETINA: f32 = 2.0;
const Q_ZOOM: f32 = 1.8;
const Q_VIEW: (f32, f32) = (1512.0, 982.0);
/// The pressures of the constant lines.
const Q_PRESSURES: [f32; 8] = [0.1, 0.2, 0.25, 0.35, 0.4, 0.6, 0.8, 1.0];
/// Each brush's size and opacity before this round (the classic defaults).
const Q_OLD_DEFAULTS: [(f32, f32); 5] = [
    (3.0, 1.0),
    (6.0, 1.0),
    (24.0, 0.5),
    (80.0, 0.6),
    (30.0, 1.0),
];

fn q_stroke(
    brush: BrushKind,
    size: f32,
    opacity: f32,
    dynamics: Option<gitaverse_ui_imagination::model::Dynamics>,
    points: Vec<gitaverse_ui_imagination::model::StrokePoint>,
) -> gitaverse_ui_imagination::model::Stroke {
    let mut s = gitaverse_ui_imagination::model::Stroke {
        brush,
        color: Q_INK,
        size,
        opacity,
        points,
        fill: None,
        dynamics,
    };
    s.quantize();
    s
}

/// A drawing of `w` × `h` with `strokes` on its one layer.
fn q_drawing(w: u32, h: u32, strokes: Vec<gitaverse_ui_imagination::model::Stroke>) -> Drawing {
    let mut d = Drawing::new(w, h);
    d.layers[0].strokes = strokes;
    d
}

/// A view of `Q_VIEW` at `zoom` with canvas point `centre` in its middle.
fn q_view(
    d: &Drawing,
    centre: Pt,
    zoom: f32,
    rotation: f32,
) -> gitaverse_ui_imagination::transform::ViewTransform {
    let mut v = gitaverse_ui_imagination::transform::ViewTransform::fitted(
        (d.width as f32, d.height as f32),
        Q_VIEW,
    );
    v.zoom = zoom;
    v.rotation = rotation;
    v.pan = (
        (d.width as f32 * 0.5 - centre.0) * zoom,
        (d.height as f32 * 0.5 - centre.1) * zoom,
    );
    v
}

/// What the canvas shows of `d` on a Retina screen at `zoom`, `centre` in the middle (device
/// pixels, through the app's viewport).
fn q_screen(d: &Drawing, centre: Pt, zoom: f32) -> Pixmap {
    let mut cache = gitaverse_ui_imagination::cache::LayerCache::new(d.width, d.height);
    cache.ensure(d);
    let view = q_view(d, centre, zoom, 0.0);
    let mut vp = gitaverse_ui_imagination::viewport::Viewport::default();
    let size = ((Q_VIEW.0 * Q_RETINA) as u32, (Q_VIEW.1 * Q_RETINA) as u32);
    vp.render(&cache, d, 0, &view, Q_RETINA, size, Q_STYLE, false)
        .unwrap()
        .clone()
}

fn q_save(p: &Pixmap, path: &Path) {
    Img::from_pixmap(p).save(path);
}

/// A crop of `p` (device pixels).
fn q_crop(p: &Pixmap, x: u32, y: u32, w: u32, h: u32) -> Pixmap {
    let w = w.min(p.width() - x);
    let h = h.min(p.height() - y);
    p.clone_rect(tiny_skia::IntRect::from_xywh(x as i32, y as i32, w, h).unwrap())
        .unwrap()
}

/// Alpha at a pixel, 0 outside.
fn q_alpha(p: &Pixmap, x: i64, y: i64) -> f32 {
    if x < 0 || y < 0 {
        return 0.0;
    }
    p.pixel(x as u32, y as u32)
        .map_or(0.0, |c| f32::from(c.alpha()) / 255.0)
}

/// Bilinear sample of `f` at a continuous position (pixel centres at `i + 0.5`).
fn q_bilinear(f: &dyn Fn(i64, i64) -> f32, x: f32, y: f32) -> f32 {
    let (u, v) = (x - 0.5, y - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let top = f(x0, y0) + (f(x0 + 1, y0) - f(x0, y0)) * fx;
    let bottom = f(x0, y0 + 1) + (f(x0 + 1, y0 + 1) - f(x0, y0 + 1)) * fx;
    top + (bottom - top) * fy
}

/// Darkness of a frame pixel on white paper: 0 for paper, 1 for the ink colour.
fn q_dark(p: &Pixmap, x: i64, y: i64) -> f32 {
    if x < 0 || y < 0 || x >= i64::from(p.width()) || y >= i64::from(p.height()) {
        return 0.0;
    }
    let c = p.pixel(x as u32, y as u32).unwrap();
    (255.0 - f32::from(c.green())) / (255.0 - f32::from(Q_INK.g))
}

fn q_mean(v: &[f32]) -> f32 {
    v.iter().sum::<f32>() / v.len().max(1) as f32
}

fn q_sd(v: &[f32]) -> f32 {
    let m = q_mean(v);
    (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

fn q_lag1(v: &[f32]) -> f32 {
    let m = q_mean(v);
    let d: f32 = v.iter().map(|x| (x - m).powi(2)).sum();
    if d <= 1e-12 {
        return 0.0;
    }
    v.windows(2).map(|w| (w[0] - m) * (w[1] - m)).sum::<f32>() / d
}

/// The residual of `v` after a straight-line fit: (sd, peak-to-peak).
fn q_ripple(v: &[f32]) -> (f32, f32) {
    let n = v.len() as f32;
    let xm = (n - 1.0) / 2.0;
    let ym = q_mean(v);
    let sxy: f32 = v
        .iter()
        .enumerate()
        .map(|(i, y)| (i as f32 - xm) * (y - ym))
        .sum();
    let sxx: f32 = (0..v.len()).map(|i| (i as f32 - xm).powi(2)).sum();
    let b = sxy / sxx.max(1e-9);
    let r: Vec<f32> = v
        .iter()
        .enumerate()
        .map(|(i, y)| y - (ym + b * (i as f32 - xm)))
        .collect();
    let (lo, hi) = r
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, c), &x| (a.min(x), c.max(x)));
    (q_sd(&r), hi - lo)
}

/// One line's measurements: width (ink per column / peak), peak alpha, ink per column, mean
/// core alpha, core CV, core lag-1 autocorrelation, width ripple sd.
struct QLine {
    width: f32,
    peak: f32,
    ink: f32,
    core: f32,
    core_cv: f32,
    lag1: f32,
    ripple: f32,
}

const Q_SLOPE: f32 = 0.07;

/// Measures the line drawn from `x0` at height `y` (slope [`Q_SLOPE`]) in layer `l`, over
/// columns `xa..xb`, rows within `band` of the centre line.
fn q_measure(l: &Pixmap, x0: f32, y: f32, xa: u32, xb: u32, band: f32) -> QLine {
    let centre = |x: f32| y + Q_SLOPE * (x - x0);
    let mut widths = Vec::new();
    let mut peaks = Vec::new();
    let mut sums = Vec::new();
    let mut core = Vec::new();
    for x in xa..xb {
        let c = centre(x as f32 + 0.5);
        let (ya, yb) = ((c - band).max(0.0) as i64, (c + band) as i64);
        let mut s = 0.0;
        let mut m: f32 = 0.0;
        for yy in ya..yb {
            let a = q_alpha(l, i64::from(x), yy);
            s += a;
            m = m.max(a);
        }
        widths.push(if m > 0.0 { s / m } else { 0.0 });
        peaks.push(m);
        sums.push(s);
        core.push(q_alpha(l, i64::from(x), c.floor() as i64));
    }
    QLine {
        width: q_mean(&widths),
        peak: q_mean(&peaks),
        ink: q_mean(&sums),
        core: q_mean(&core),
        core_cv: q_sd(&core) / q_mean(&core).max(1e-6),
        lag1: q_lag1(&core),
        ripple: q_ripple(&sums).0,
    }
}

/// The layer of `strokes` on a `w` × `h` canvas; for the eraser, the paint it removed from a
/// solid layer, as alpha.
fn q_layer(
    w: u32,
    h: u32,
    strokes: &[gitaverse_ui_imagination::model::Stroke],
    eraser: bool,
) -> Pixmap {
    use gitaverse_ui_imagination::raster::render_stroke;
    let mut p = Pixmap::new(w, h).unwrap();
    if !eraser {
        for s in strokes {
            render_stroke(&mut p, s);
        }
        return p;
    }
    p.fill(tiny_skia::Color::from_rgba8(0x1d, 0x1d, 0x1f, 255));
    for s in strokes {
        render_stroke(&mut p, s);
    }
    let mut q = Pixmap::new(w, h).unwrap();
    for (a, b) in q.pixels_mut().iter_mut().zip(p.pixels()) {
        *a = tiny_skia::ColorU8::from_rgba(0, 0, 0, 255 - b.alpha()).premultiply();
    }
    q
}

/// `brushes`: each brush's response to pressure, as constant lines and a ramp.
fn quality_brushes(out: &Path, report: &mut String) {
    use gitaverse_ui_imagination::editor::BrushSettings;
    use gitaverse_ui_imagination::model::StrokePoint;
    let _ = writeln!(
        report,
        "\n== brushes: constant lines (slope {Q_SLOPE}), canvas resolution; width = ink per column / peak alpha\n\
         variant  brush      size  p     | width  peak   ink    core   coreCV lag1   ripple-sd"
    );
    for b in BrushKind::ALL {
        let settings = BrushSettings::default_for(b);
        let (old_size, old_opacity) = Q_OLD_DEFAULTS[b.index()];
        for (variant, size, opacity, dynamics) in [
            ("classic", old_size, old_opacity, None),
            (
                "default",
                settings.size,
                settings.opacity,
                Some(settings.dynamics),
            ),
            ("s16", 16.0, settings.opacity, Some(settings.dynamics)),
        ] {
            let (x0, x1) = (30.0f32, 490.0f32);
            let gap = (size * 1.6).max(14.0);
            let ys: Vec<f32> = (0..=Q_PRESSURES.len())
                .map(|i| 20.5 + size + i as f32 * gap)
                .collect();
            let w = 520;
            let h = (ys[Q_PRESSURES.len()] + size + 30.0) as u32;
            let line = |y: f32, f: &dyn Fn(f32) -> f32| -> Vec<StrokePoint> {
                (0..=230)
                    .map(|i| {
                        let u = i as f32 / 230.0;
                        let x = x0 + (x1 - x0) * u;
                        StrokePoint::new(x, y + Q_SLOPE * (x - x0), f(u))
                    })
                    .collect()
            };
            let mut strokes = vec![q_stroke(b, size, opacity, dynamics, line(ys[0], &|u| u))];
            for (k, p) in Q_PRESSURES.iter().enumerate() {
                let p = *p;
                strokes.push(q_stroke(
                    b,
                    size,
                    opacity,
                    dynamics,
                    line(ys[k + 1], &move |_| p),
                ));
            }
            let l = q_layer(w, h, &strokes, b == BrushKind::Eraser);
            q_save(
                &l,
                &out.join(format!("brushes_{variant}_{}.png", b.as_str())),
            );
            for (k, p) in Q_PRESSURES.iter().enumerate() {
                let m = q_measure(&l, x0, ys[k + 1], 70, 450, gap * 0.5);
                let _ = writeln!(
                    report,
                    "{variant:8} {:10} {size:5.1} {p:4.2}  | {:6.2} {:6.3} {:6.3} {:6.3} {:6.3} {:6.3} {:6.3}",
                    b.as_str(),
                    m.width,
                    m.peak,
                    m.ink,
                    m.core,
                    m.core_cv,
                    m.lag1,
                    m.ripple,
                );
            }
        }
    }
    // One page of every brush at its defaults: a ramp and short constant lines.
    let mut strokes = Vec::new();
    let mut y = 20.0f32;
    let mut erase_band = None;
    for b in BrushKind::ALL {
        let s = BrushSettings::default_for(b);
        let r = s.size * 0.5;
        y += r + 8.0;
        let ramp_y = y;
        y += s.size + 10.0;
        if b == BrushKind::Eraser {
            erase_band = Some((ramp_y - r - 6.0, y + r + 6.0));
        }
        strokes.push(q_stroke(
            b,
            s.size,
            s.opacity,
            Some(s.dynamics),
            (0..=200)
                .map(|i| {
                    let u = i as f32 / 200.0;
                    StrokePoint::new(30.0 + 900.0 * u, ramp_y, u)
                })
                .collect(),
        ));
        for (k, p) in [0.1f32, 0.25, 0.4, 0.6, 0.8, 1.0].iter().enumerate() {
            let x = 30.0 + k as f32 * 155.0;
            strokes.push(q_stroke(
                b,
                s.size,
                s.opacity,
                Some(s.dynamics),
                (0..=30)
                    .map(|i| StrokePoint::new(x + i as f32 * 4.0, y + i as f32 * 0.2, *p))
                    .collect(),
            ));
        }
        y += r + 12.0;
    }
    let (w, h) = (960, (y + 10.0) as u32);
    let mut d = q_drawing(w, h, Vec::new());
    if let Some((top, bottom)) = erase_band {
        // Paint under the eraser: a dark band to erase from.
        let (by, bh) = (top as u32, (bottom - top) as u32);
        let region = gitaverse_ui_imagination::model::FillRegion::from_mask(
            (0, by),
            (w, bh),
            std::iter::repeat_n(true, (w * bh) as usize),
        );
        d.layers[0]
            .strokes
            .push(gitaverse_ui_imagination::model::Stroke::fill(
                region,
                Rgb8::new(0x3a, 0x5a, 0x8c),
                1.0,
            ));
    }
    d.layers[0].strokes.extend(strokes);
    let mut flat = Pixmap::new(w, h).unwrap();
    flat.fill(tiny_skia::Color::WHITE);
    gitaverse_ui_imagination::raster::render_layer(&mut flat, &d.layers[0]);
    q_save(&flat, &out.join("brushes.png"));
    let screen = q_screen(&d, (420.0, 150.0), Q_ZOOM);
    q_save(&screen, &out.join("brushes_retina180.png"));
}

/// The outer edge's radius along rays over angles `from..to` of a ring centred at `c`
/// (radius `ring`, brush radius `r`), in the pixels of `f` (alpha 0..1 at a pixel), `k`
/// pixels per canvas pixel: the ink integrated outward from the ring's centre line.
fn q_ring_edge(
    f: &dyn Fn(i64, i64) -> f32,
    c: Pt,
    ring: f32,
    r: f32,
    k: f32,
    from: f32,
    to: f32,
) -> Vec<f32> {
    let step = 0.125;
    (0..1500)
        .map(|i| {
            let a = from + (to - from) * i as f32 / 1500.0;
            let (ca, sa) = (a.cos(), a.sin());
            let mut edge = 0.0;
            let mut t = ring * k;
            while t < (ring + r + 4.0) * k {
                edge += q_bilinear(f, c.0 + t * ca, c.1 + t * sa) * step;
                t += step;
            }
            ring * k + edge
        })
        .collect()
}

/// The top edge of a dark line on white whose centre crosses `(cx, cy)` (device pixels) with
/// slope [`Q_SLOPE`], `k` device pixels per canvas pixel, over 1000 columns: the mean
/// transition from darkness 0.1 to 0.9 down a column, the peak-to-peak of the 0.5 crossing
/// after a straight-line fit, and the columns measured.
fn q_edge(p: &Pixmap, cx: f32, cy: f32, k: f32) -> (f32, f32, usize) {
    let (mut transitions, mut crossings) = (Vec::new(), Vec::new());
    for x in (cx - 500.0) as i64..(cx + 500.0) as i64 {
        // The line's centre at this column, then up to above its top edge.
        let yc = cy + Q_SLOPE * (x as f32 + 0.5 - cx);
        let from = (yc - 8.0 * k - 6.0) as i64;
        let mut at = [None; 3];
        let mut prev = q_dark(p, x, from);
        for y in from + 1..yc as i64 {
            let v = q_dark(p, x, y);
            for (j, level) in [0.1f32, 0.5, 0.9].iter().enumerate() {
                if at[j].is_none() && prev < *level && v >= *level {
                    at[j] = Some(y as f32 - 1.0 + (level - prev) / (v - prev));
                }
            }
            prev = v;
        }
        if let [Some(a), Some(m), Some(c)] = at {
            transitions.push(c - a);
            crossings.push(m);
        }
    }
    (
        q_mean(&transitions),
        q_ripple(&crossings).1,
        transitions.len(),
    )
}

/// `edges`: the outline of round brushes, at canvas resolution and on screen.
fn quality_edges(out: &Path, report: &mut String) {
    use gitaverse_ui_imagination::editor::BrushSettings;
    use gitaverse_ui_imagination::model::StrokePoint;
    let _ = writeln!(report, "\n== edges");
    // A marker of radius 30 along a ring of radius 80.
    let marker = BrushSettings::default_for(BrushKind::Marker);
    let centre = (160.0f32, 160.0f32);
    let ring: Vec<StrokePoint> = (0..=110)
        .map(|i| {
            let a = i as f32 / 96.0 * std::f32::consts::TAU;
            StrokePoint::new(centre.0 + 80.0 * a.cos(), centre.1 + 80.0 * a.sin(), 1.0)
        })
        .collect();
    let s = q_stroke(
        BrushKind::Marker,
        60.0,
        marker.opacity,
        Some(marker.dynamics),
        ring,
    );
    let l = q_layer(320, 320, std::slice::from_ref(&s), false);
    let peak = (0..320 * 320)
        .map(|i| q_alpha(&l, i % 320, i / 320))
        .fold(0.0, f32::max);
    let canvas = q_ring_edge(
        &|x, y| q_alpha(&l, x, y) / peak,
        centre,
        80.0,
        30.0,
        1.0,
        1.0,
        5.0,
    );
    let d = q_drawing(320, 320, vec![s]);
    let screen = q_screen(&d, centre, Q_ZOOM);
    let k = Q_ZOOM * Q_RETINA;
    let dc = (screen.width() as f32 * 0.5, screen.height() as f32 * 0.5);
    let dpeak = (0..i64::from(screen.width()))
        .map(|x| q_dark(&screen, x, i64::from(screen.height() / 2)))
        .fold(0.0, f32::max);
    // On screen only the part of the ring in the frame: the left and right arcs.
    let device = q_ring_edge(
        &|x, y| q_dark(&screen, x, y) / dpeak,
        dc,
        80.0,
        30.0,
        k,
        -0.35,
        0.35,
    );
    let _ = writeln!(
        report,
        "ring (marker r 30 on radius 80): outer-edge ripple p-p {:.3} canvas px; on screen at Retina 180 % {:.3} device px",
        q_ripple(&canvas).1,
        q_ripple(&device).1,
    );
    q_save(&screen, &out.join("edges_ring.png"));
    // An ink line of size 16 at slope 0.07 on screen.
    let ink = BrushSettings::default_for(BrushKind::Ink);
    let pts: Vec<StrokePoint> = (0..=100)
        .map(|i| {
            let x = 40.0 + i as f32 * 4.0;
            StrokePoint::new(x, 100.0 + Q_SLOPE * (x - 40.0), 1.0)
        })
        .collect();
    let s = q_stroke(BrushKind::Ink, 16.0, 1.0, Some(ink.dynamics), pts);
    let d = q_drawing(480, 200, vec![s]);
    let mid = (240.0f32, 100.0 + Q_SLOPE * 200.0);
    let screen = q_screen(&d, mid, Q_ZOOM);
    q_save(
        &q_crop(
            &screen,
            screen.width() / 2 - 300,
            screen.height() / 2 - 120,
            600,
            240,
        ),
        &out.join("edges_ink16.png"),
    );
    let (transition, wobble, columns) = q_edge(
        &screen,
        screen.width() as f32 * 0.5,
        screen.height() as f32 * 0.5,
        k,
    );
    let _ = writeln!(
        report,
        "ink 16 at slope 0.07, Retina 180 %: edge transition (alpha 0.1 to 0.9) {transition:.3} device px; edge wobble p-p {wobble:.3} device px ({columns} columns)",
    );
    // For reference, the same line rendered straight at the device resolution (no tiles, no
    // resampling): the least this measure gives for an anti-aliased edge.
    let (w, h) = ((480.0 * k) as u32, (200.0 * k) as u32);
    let mut ideal = Pixmap::new(w, h).unwrap();
    ideal.fill(tiny_skia::Color::WHITE);
    gitaverse_ui_imagination::raster::render_stroke_scaled(&mut ideal, &d.layers[0].strokes[0], k);
    let (transition, wobble, _) = q_edge(&ideal, mid.0 * k, mid.1 * k, k);
    let _ = writeln!(
        report,
        "  reference, rendered at 3.6 device px per canvas px directly: transition {transition:.3}, wobble {wobble:.3} device px",
    );
    // The marker of photo 2 on a zigzag and on loops, through the editor.
    let loops = |t: f32| -> Pt {
        let ph = t * 4.0 * std::f32::consts::TAU;
        (
            40.0 + 300.0 * t - 35.0 * ph.sin(),
            130.0 - 25.0 * (1.0 - ph.cos()),
        )
    };
    let zig = |t: f32| -> Pt {
        let ph = (t * 5.0).fract();
        let tri = if ph < 0.5 { ph * 2.0 } else { 2.0 - ph * 2.0 };
        (40.0 + 300.0 * t, 80.0 + 50.0 * tri)
    };
    let pr = |t: f32| 0.45 + 0.25 * (t * 30.0).sin();
    for (name, path) in [("loops", &loops as &dyn Fn(f32) -> Pt), ("zigzag", &zig)] {
        let smp = q_samples(path, &pr, 1500.0, 200.0, true);
        let s = q_through_editor(BrushKind::Marker, 60.0, Q_ZOOM, &smp, 400, 220);
        let d = q_drawing(400, 220, vec![s]);
        q_save(
            &q_screen(&d, (190.0, 110.0), Q_ZOOM),
            &out.join(format!("edges_marker60_{name}.png")),
        );
    }
}

/// Pen samples along `path(t)` at `hz`, moving `speed` canvas pixels a second with an eased
/// start and end, pressure `pr(t)`; with `coalesce`, only the newest sample of each 60 Hz frame
/// (with the frame's time).
fn q_samples(
    path: &dyn Fn(f32) -> Pt,
    pr: &dyn Fn(f32) -> f32,
    speed: f32,
    hz: f32,
    coalesce: bool,
) -> Vec<(Pt, f32, f32)> {
    let n = 4000;
    let mut len = vec![0.0f32; n + 1];
    let mut prev = path(0.0);
    for i in 1..=n {
        let p = path(i as f32 / n as f32);
        len[i] = len[i - 1] + (p.0 - prev.0).hypot(p.1 - prev.1);
        prev = p;
    }
    let total = len[n];
    let dur = total / speed;
    let count = (dur * hz).ceil() as usize;
    let mut out: Vec<(Pt, f32, f32)> = Vec::new();
    let mut frame = -1i64;
    for k in 0..=count {
        let time = (k as f32 / hz).min(dur);
        let u = time / dur;
        let s = u * u * (3.0 - 2.0 * u) * total;
        let i = len.partition_point(|&l| l < s).min(n);
        let t = i as f32 / n as f32;
        let item = (path(t), pr(t), time);
        if coalesce {
            let f = (time * 60.0) as i64;
            let at = (f as f32 + 1.0) / 60.0;
            if f == frame {
                *out.last_mut().unwrap() = (item.0, item.1, at);
                continue;
            }
            frame = f;
            out.push((item.0, item.1, at));
        } else {
            out.push(item);
        }
    }
    out
}

/// A stroke drawn through the editor (its defaults for `brush`, at `size`) at `zoom`.
fn q_through_editor(
    brush: BrushKind,
    size: f32,
    zoom: f32,
    smp: &[(Pt, f32, f32)],
    w: u32,
    h: u32,
) -> gitaverse_ui_imagination::model::Stroke {
    let mut e = Editor::new(Notebook::new(w, h), Q_VIEW);
    e.view.zoom = zoom;
    e.set_tool(Tool::Brush(brush));
    e.set_size(size);
    e.set_rgb(Q_INK);
    let t0 = Instant::now();
    let at = |t: f32| t0 + Duration::from_secs_f32(t);
    let pen = |p: f32| PenSample {
        pressure: p,
        tilt: None,
    };
    let (p, pr, t) = smp[0];
    e.begin_stroke(p, pen(pr), at(t)).unwrap();
    for &(p, pr, t) in &smp[1..] {
        e.extend_stroke(p, pen(pr), at(t));
    }
    e.end_stroke();
    e.drawing().layers[e.active()]
        .strokes
        .last()
        .unwrap()
        .clone()
}

/// The pen path of photo 1: a long down-stroke, then a run of arches.
fn q_photo1(t: f32) -> Pt {
    if t < 0.15 {
        let u = t / 0.15;
        (95.0 - 55.0 * u, 30.0 + 120.0 * u.powf(0.9))
    } else if t < 0.3 {
        let u = (t - 0.15) / 0.15;
        (40.0 + 70.0 * u, 150.0 - 70.0 * u)
    } else {
        let u = (t - 0.3) / 0.7;
        let x = 110.0 + 260.0 * u;
        let ph = u * 6.5 * std::f32::consts::TAU;
        (
            x + 10.0 * ph.sin(),
            115.0 - 32.0 * ph.cos().abs().powf(0.8) + 22.0 * u,
        )
    }
}

/// `retina`: the photos' look-alikes on a Retina screen at 180 %, and the live stroke against
/// the committed one there.
fn quality_retina(out: &Path, report: &mut String) {
    let _ = writeln!(report, "\n== retina (scale 2, zoom 1.8, view 1512 x 982)");
    let pr1 = |t: f32| {
        if t < 0.15 {
            0.75 - t
        } else {
            0.32 + 0.06 * (t * 40.0).sin()
        }
    };
    let smp = q_samples(&q_photo1, &pr1, 700.0, 200.0, true);
    let s = q_through_editor(BrushKind::Pencil, 3.0, Q_ZOOM, &smp, 420, 200);
    let d = q_drawing(420, 200, vec![s]);
    q_save(
        &q_screen(&d, (210.0, 100.0), Q_ZOOM),
        &out.join("retina_pencil.png"),
    );
    let scribble = |t: f32| -> Pt {
        let ph = t * 3.0 * std::f32::consts::TAU;
        (
            60.0 + 280.0 * t + 30.0 * ph.cos(),
            110.0 - 45.0 * ph.sin() + 20.0 * t,
        )
    };
    let pr2 = |t: f32| 0.3 + 0.6 * (t * 9.0).sin().abs();
    let smp = q_samples(&scribble, &pr2, 900.0, 200.0, true);
    let s = q_through_editor(BrushKind::Marker, 24.0, Q_ZOOM, &smp, 420, 220);
    let d = q_drawing(420, 220, vec![s]);
    q_save(
        &q_screen(&d, (210.0, 110.0), Q_ZOOM),
        &out.join("retina_marker.png"),
    );
    // Live against committed: frames while drawing (only the changed rectangles), the frame
    // just before the pen lifts, and the frame after.
    for b in BrushKind::ALL {
        let mut d = Drawing::new(600, 400);
        if b == BrushKind::Eraser {
            let region = gitaverse_ui_imagination::model::FillRegion::from_mask(
                (0, 0),
                (600, 400),
                std::iter::repeat_n(true, 600 * 400),
            );
            d.layers[0]
                .strokes
                .push(gitaverse_ui_imagination::model::Stroke::fill(
                    region,
                    Rgb8::new(0x3a, 0x5a, 0x8c),
                    1.0,
                ));
        }
        let mut e = Editor::new(Notebook::from_drawing(d), Q_VIEW);
        e.view = q_view(e.drawing(), (300.0, 200.0), Q_ZOOM, 0.0);
        e.set_tool(Tool::Brush(b));
        e.set_rgb(Q_INK);
        e.ensure_cache();
        let mut vp = gitaverse_ui_imagination::viewport::Viewport::default();
        let size = ((Q_VIEW.0 * Q_RETINA) as u32, (Q_VIEW.1 * Q_RETINA) as u32);
        let frame = |vp: &mut gitaverse_ui_imagination::viewport::Viewport, e: &Editor| {
            vp.render(
                e.cache(),
                e.drawing(),
                e.active(),
                &e.view,
                Q_RETINA,
                size,
                Q_STYLE,
                false,
            )
            .unwrap()
            .clone()
        };
        frame(&mut vp, &e);
        let path = |t: f32| -> Pt {
            let ph = t * 2.0 * std::f32::consts::TAU;
            (130.0 + 340.0 * t, 200.0 + 70.0 * ph.sin())
        };
        let smp = q_samples(&path, &|t| 0.2 + 0.7 * t, 600.0, 200.0, true);
        let t0 = Instant::now();
        let at = |t: f32| t0 + Duration::from_secs_f32(t);
        let pen = |p: f32| PenSample {
            pressure: p,
            tilt: None,
        };
        let (p, pr, t) = smp[0];
        e.begin_stroke(p, pen(pr), at(t)).unwrap();
        for &(p, pr, t) in &smp[1..] {
            e.extend_stroke(p, pen(pr), at(t));
            frame(&mut vp, &e);
        }
        let before = frame(&mut vp, &e);
        e.end_stroke();
        let after = frame(&mut vp, &e);
        let worst = before
            .data()
            .iter()
            .zip(after.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        let differing = before
            .data()
            .chunks(4)
            .zip(after.data().chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        let _ = writeln!(
            report,
            "live_vs_commit_retina {:9}: largest channel difference {worst}, pixels differing {differing}",
            b.as_str()
        );
    }
}

/// The quality cases (`brushes`, `edges`, `retina`).
fn quality(out: &Path, report: &mut String) {
    quality_brushes(out, report);
    quality_edges(out, report);
    quality_retina(out, report);
}

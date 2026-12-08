//! Engine 4's pencil builds up where a stroke goes over itself (`law::Mode::Graphite`): the
//! passes of one stroke against the same passes drawn as separate strokes, a pass drawn once
//! against engine 3, the tip of a hairpin, crossings and scribbles, and the promise that the
//! pixels do not depend on how the spans are batched (the live stroke is the committed one).

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "test data"
)]

use tiny_skia::Pixmap;

use crate::coverage::{self, StampCtx};
use crate::law::{BrushParams, Mode};
use crate::model::{BrushKind, Dynamics, Engine, PressureDrives, Rgb8, Stroke};
use crate::outline::{self, SpineWalker, StrokeCtx};
use crate::pencil::{PASS_NEW, PASS_SAME};
use crate::probe::{self, alpha};
use crate::raster::{
    Grid, LiveStyle, PixelRect, TailPart, composite_live, draw_segment, draw_tail,
    render_stroke_scaled,
};

/// A stroke's points: `x`, `y`, pressure.
type Points = Vec<(f32, f32, f32)>;

/// The pencil's default response with `engine` (pressure drives width and darkness).
fn pencil_dynamics(engine: Engine) -> Dynamics {
    Dynamics {
        engine,
        ..Dynamics::default_for(BrushKind::Pencil)
    }
}

/// A pencil stroke of `size` through `points` (`x`, `y`, pressure) with `engine`.
fn pencil(points: &[(f32, f32, f32)], size: f32, engine: Engine) -> Stroke {
    probe::stroke_from(points, BrushKind::Pencil, size, pencil_dynamics(engine))
}

/// Points every `step` canvas pixels along the polyline `path`, at pressure `p`.
fn walk(path: &[(f32, f32)], step: f32, p: f32) -> Vec<(f32, f32, f32)> {
    let mut out = Vec::new();
    for w in path.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        let n = ((x1 - x0).hypot(y1 - y0) / step).round().max(1.0) as usize;
        for i in 0..n {
            let u = i as f32 / n as f32;
            out.push((x0 + (x1 - x0) * u, y0 + (y1 - y0) * u, p));
        }
    }
    if let Some(&(x, y)) = path.last() {
        out.push((x, y, p));
    }
    out
}

/// `strokes` rendered one after the other into a transparent `w` × `h` pixmap at `scale`.
fn render(strokes: &[Stroke], w: u32, h: u32, scale: f32) -> Pixmap {
    let mut p = Pixmap::new(w, h).unwrap();
    for s in strokes {
        render_stroke_scaled(&mut p, s, scale);
    }
    p
}

/// The mean over columns `x0..x1` of each column's darkest alpha (rows `y0..y1`), and the mean
/// ink per column: the measures of the retrace report.
fn darkest_and_ink(p: &Pixmap, x0: i32, x1: i32, y0: i32, y1: i32) -> (f32, f32) {
    let (mut darkest, mut ink) = (0.0, 0.0);
    for x in x0..x1 {
        darkest += (y0..y1).map(|y| alpha(p, x, y)).fold(0.0, f32::max);
        ink += probe::column_ink(p, x, y0, y1);
    }
    let n = (x1 - x0) as f32;
    (darkest / n, ink / n)
}

/// The legs of `k` passes back and forth along y = `y` from x = `a` to x = `b`.
fn legs(k: usize, a: f32, b: f32, y: f32) -> Vec<[(f32, f32); 2]> {
    (0..k)
        .map(|i| {
            if i % 2 == 0 {
                [(a, y), (b, y)]
            } else {
                [(b, y), (a, y)]
            }
        })
        .collect()
}

/// The largest difference of two pixmaps' alphas, in levels.
fn worst_alpha(a: &Pixmap, b: &Pixmap) -> u8 {
    a.data()
        .chunks(4)
        .zip(b.data().chunks(4))
        .map(|(x, y)| x[3].abs_diff(y[3]))
        .max()
        .unwrap_or(0)
}

#[test]
fn k_passes_in_one_stroke_render_like_k_separate_strokes() {
    // A 3 px pencil (the default), five sub-pixel heights so the paper's tooth is sampled
    // every way; legs from x 20 to 380, measured over x 80..320, far from the turns.
    let mut worst = (0.0f32, 0.0f32);
    for scale in [1.0f32, 2.0] {
        for p in [0.3f32, 0.6, 1.0] {
            let mut last = 0.0;
            for k in 1..=8 {
                let (mut inside, mut separate) = (Vec::new(), Vec::new());
                for (row, dy) in [0.0f32, 0.2, 0.4, 0.5, 0.75].into_iter().enumerate() {
                    let y = 20.0 + 16.0 * row as f32 + dy;
                    let legs = legs(k, 20.0, 380.0, y);
                    let mut path = vec![legs[0][0]];
                    path.extend(legs.iter().map(|l| l[1]));
                    inside.push(pencil(&walk(&path, 1.5, p), 3.0, Engine::V4));
                    separate.extend(
                        legs.iter()
                            .map(|l| pencil(&walk(l, 1.5, p), 3.0, Engine::V4)),
                    );
                }
                let (w, h) = ((400.0 * scale) as u32, (110.0 * scale) as u32);
                let (one, many) = (render(&inside, w, h, scale), render(&separate, w, h, scale));
                let (x0, x1) = ((80.0 * scale) as i32, (320.0 * scale) as i32);
                for row in 0..5 {
                    let y = ((20.0 + 16.0 * row as f32) * scale) as i32;
                    let (r0, r1) = (y - (5.0 * scale) as i32, y + (6.0 * scale) as i32);
                    let (d1, i1) = darkest_and_ink(&one, x0, x1, r0, r1);
                    let (d2, i2) = darkest_and_ink(&many, x0, x1, r0, r1);
                    let what = format!("scale {scale}, pressure {p}, {k} passes, row {row}");
                    let levels = (d1 - d2).abs() * 255.0;
                    let share = (i1 - i2).abs() / i2;
                    worst = (worst.0.max(levels), worst.1.max(share));
                    assert!(levels <= 1.0, "{what}: darkest {d1} against {d2}");
                    assert!(share <= 0.01, "{what}: ink {i1} against {i2}");
                    if row == 0 {
                        // Every pass darkens; graphite never reaches black.
                        assert!(d1 > last, "{what}: {d1} after {last}");
                        last = d1;
                        let ridge = BrushParams::of(&inside[0]).tone(p);
                        let stacked = 1.0 - (1.0 - ridge).powi(k as i32);
                        assert!(d1 <= stacked + 2.0 / 255.0, "{what}: {d1} past {stacked}");
                    }
                }
            }
        }
    }
    eprintln!(
        "k passes against separate strokes: worst darkest {:.2} levels, worst ink {:.2} %",
        worst.0,
        worst.1 * 100.0
    );
}

#[test]
fn a_pass_drawn_once_renders_as_engine_3() {
    // Strokes that never come back over themselves: lines at sub-pixel offsets, curves with
    // pressure ramps, sharp corners (90°, 120°, 70°: from 67° on a corner is one pass at full
    // pressure), an S, a closed circle (with and without the taper chip, whose start is drawn
    // again at full width) and a dot, at every scale a render uses: engine 4 has engine 3's
    // pixels, byte for byte.
    let ramp = |n: usize| -> Vec<f32> {
        (0..n)
            .map(|i| 0.1 + 0.9 * (i as f32 / n as f32 * 3.0).sin().abs())
            .collect()
    };
    let line = |x0: f32, y0: f32, x1: f32, y1: f32| -> Vec<(f32, f32, f32)> {
        walk(&[(x0, y0), (x1, y1)], 2.0, 0.6)
    };
    let wave: Vec<(f32, f32, f32)> = ramp(80)
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let t = i as f32 / 79.0;
            (15.0 + 150.0 * t, 60.0 + 25.0 * (t * 9.0).sin(), *p)
        })
        .collect();
    let arc: Vec<(f32, f32, f32)> = (0..40)
        .map(|i| {
            let a = 0.2 + 2.6 * i as f32 / 39.0;
            (90.0 + 50.0 * a.cos(), 100.0 - 60.0 * a.sin(), 0.8)
        })
        .collect();
    let circle: Vec<(f32, f32, f32)> = (0..=48)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 48.0;
            (90.0 + 40.0 * a.cos(), 60.0 + 40.0 * a.sin(), 0.7)
        })
        .collect();
    let zigzag = walk(
        &[
            (20.0, 30.0),
            (50.0, 60.0),
            (80.0, 30.0),
            (110.0, 60.0),
            (140.0, 30.0),
        ],
        1.5,
        1.0,
    );
    let obtuse = walk(&[(20.0, 80.0), (80.0, 80.0), (110.0, 28.0)], 1.5, 1.0);
    // Its sides meet at 70°.
    let acute = walk(&[(20.0, 100.0), (100.0, 100.0), (79.48, 43.62)], 1.5, 1.0);
    let ess: Vec<(f32, f32, f32)> = (0..60)
        .map(|i| {
            let t = i as f32 / 59.0 * std::f32::consts::TAU;
            (90.0 + 40.0 * t.sin(), 20.0 + 80.0 * i as f32 / 59.0, 0.5)
        })
        .collect();
    let shapes: Vec<(&str, Points)> = vec![
        ("line", line(20.0, 40.0, 170.0, 40.0)),
        ("line at 0.3", line(20.0, 40.3, 170.0, 40.3)),
        ("line at 0.5", line(20.0, 40.5, 170.0, 40.5)),
        ("diagonal", line(20.0, 20.0, 160.0, 100.0)),
        ("wave", wave),
        ("arc", arc),
        ("zigzag", zigzag),
        ("120 degrees", obtuse),
        ("70 degrees", acute),
        ("s", ess),
        ("circle", circle),
        ("dot", vec![(60.3, 60.6, 0.7)]),
    ];
    let mut compared = 0;
    for (name, points) in &shapes {
        for (tilt, taper, size) in [
            (false, false, 3.0),
            (false, false, 8.0),
            (false, true, 6.0),
            (true, false, 4.0),
        ] {
            let mut three = pencil(points, size, Engine::V3);
            three.dynamics = Some(Dynamics {
                tilt,
                taper,
                ..three.dynamics()
            });
            if tilt {
                for p in &mut three.points {
                    p.tilt = Some((0.85, 0.3));
                }
            }
            let mut four = three.clone();
            four.dynamics = Some(Dynamics {
                engine: Engine::V4,
                ..three.dynamics()
            });
            assert_eq!(BrushParams::of(&four).mode(), Mode::Graphite);
            for scale in [0.25f32, 0.5, 1.0, std::f32::consts::SQRT_2, 2.0, 4.0] {
                let (w, h) = ((190.0 * scale) as u32, (130.0 * scale) as u32);
                let (a, b) = (
                    probe::render(&three, w, h, scale),
                    probe::render(&four, w, h, scale),
                );
                assert!(
                    a.data() == b.data(),
                    "{name}, size {size}, tilt {tilt}, taper {taper}, scale {scale}: {} levels",
                    probe::max_diff(&a, &b) * 255.0
                );
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 12 * 4 * 6);
}

#[test]
fn engine_4_stamps_the_engine_3_goldens_when_nothing_comes_back() {
    // The spans of `pencil::tests::engine_3_pencil_goldens` (straight, curved and a pressure
    // ramp at 0.25, 1 and 4 render pixels a canvas pixel), stamped with engine 4 and resolved:
    // the resolved pixels of engine 3, to the byte.
    use crate::outline::{Knot, Span};
    let law =
        |engine| BrushParams::new(BrushKind::Pencil, 4.0).with_dynamics(pencil_dynamics(engine));
    let knots: [Vec<(f32, f32, f32)>; 3] = [
        (0..=10)
            .map(|i| (10.0 + 10.0 * i as f32, 20.3, 0.5))
            .collect(),
        (0..=16)
            .map(|i| {
                let a = i as f32 / 16.0 * 3.0;
                (
                    60.0 + 35.0 * a.cos(),
                    60.0 + 35.0 * a.sin(),
                    0.2 + 0.05 * i as f32,
                )
            })
            .collect(),
        (0..=20)
            .map(|i| (10.0 + 5.0 * i as f32, 90.4, 0.05 + 0.0475 * i as f32))
            .collect(),
    ];
    for knots in &knots {
        for scale in [0.25f32, 1.0, 4.0] {
            let mut states = Vec::new();
            for engine in [Engine::V3, Engine::V4] {
                let law = law(engine);
                let mut arc = 0.0f32;
                let spans: Vec<Span> = knots
                    .windows(2)
                    .enumerate()
                    .map(|(i, w)| {
                        let knot = |&(x, y, p): &(f32, f32, f32), s: f32| Knot {
                            x: x * scale,
                            y: y * scale,
                            r: law.radius(p) * scale,
                            tone: law.tone(p),
                            p,
                            soft: 0.0,
                            s,
                        };
                        let a = knot(&w[0], arc);
                        arc += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                        Span {
                            a,
                            b: knot(&w[1], arc),
                            before: (i > 0)
                                .then(|| [knots[i - 1].0 * scale, knots[i - 1].1 * scale]),
                            before_r: 0.0,
                            last: i + 2 == knots.len(),
                        }
                    })
                    .collect();
                let mut state =
                    Pixmap::new((120.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
                let grid = Grid {
                    offset: (0, 0),
                    scale,
                };
                coverage::stamp(&mut state, &spans, law, &StampCtx::open(100.0), grid);
                let mode = law.mode();
                let dst = Pixmap::new(state.width(), state.height()).unwrap();
                coverage::resolve(&mut state, mode, Rgb8::BLACK, grid, &dst, grid);
                states.push(state);
            }
            assert!(states[0].data() == states[1].data(), "scale {scale}");
        }
    }
}

#[test]
fn a_hairpin_darkens_its_legs_and_leaves_no_dot_at_its_tip() {
    // Along y 40.3 to x 200 and back, and an n and a u whose first and last legs retrace, a
    // 3 px pencil at 0.6. Within PASS_SAME / 2 widths of the turn (and on its round end) a
    // pixel is in one pass: engine 3's pixels. From PASS_NEW / 2 widths on, both legs are
    // there: two separate strokes' darkness.
    let (size, p) = (3.0f32, 0.6f32);
    let width = size + 1.0;
    let hairpin = walk(&[(20.0, 40.3), (200.0, 40.3), (20.0, 40.3)], 1.5, p);
    let three = render(&[pencil(&hairpin, size, Engine::V3)], 240, 80, 1.0);
    let four = render(&[pencil(&hairpin, size, Engine::V4)], 240, 80, 1.0);
    let legs = render(
        &[
            pencil(
                &walk(&[(20.0, 40.3), (200.0, 40.3)], 1.5, p),
                size,
                Engine::V4,
            ),
            pencil(
                &walk(&[(200.0, 40.3), (20.0, 40.3)], 1.5, p),
                size,
                Engine::V4,
            ),
        ],
        240,
        80,
        1.0,
    );
    let tip = 200.0;
    let one_pass = tip - PASS_SAME / 2.0 * width + 1.0;
    let two_passes = tip - PASS_NEW / 2.0 * width - 1.0;
    for y in 30..52 {
        for x in 0..240 {
            let cx = x as f32 + 0.5;
            let (a, b) = (alpha(&three, x, y), alpha(&four, x, y));
            if cx >= one_pass {
                assert_eq!(a, b, "the tip, pixel {x},{y}");
            }
            // Never lighter than one pass anywhere.
            assert!(b >= a - 1.0 / 255.0, "pixel {x},{y}: {b} under {a}");
        }
    }
    // No dot: the tip's darkest pixel is no darker than the one-pass line's.
    let tip_peak = probe::peak_alpha(&four, one_pass as i32, 240, 30, 52);
    let line_peak = probe::peak_alpha(&three, 60, 160, 30, 52);
    assert!(
        tip_peak <= line_peak,
        "{tip_peak} at the tip, {line_peak} on the line"
    );
    // The legs further back are two passes, as two strokes are.
    let (d4, i4) = darkest_and_ink(&four, 40, two_passes as i32 - 8, 30, 52);
    let (dl, il) = darkest_and_ink(&legs, 40, two_passes as i32 - 8, 30, 52);
    let (d3, _) = darkest_and_ink(&three, 40, two_passes as i32 - 8, 30, 52);
    assert!(
        (d4 - dl).abs() * 255.0 <= 1.0 && (i4 - il).abs() <= 0.01 * il,
        "{d4} {dl}"
    );
    assert!(
        d4 > d3 + 0.15,
        "the legs darken: {d4} against one pass {d3}"
    );
    // Between the two the second pass eases in, with no step: every pixel lies between its
    // one-pass value and two equal passes over each other, and some lie strictly between.
    let mut eased = 0;
    for y in 30..52 {
        for x in (two_passes as i32)..=(one_pass as i32) {
            let (a, b) = (
                three.data()[(y * 240 + x) as usize * 4 + 3],
                four.data()[(y * 240 + x) as usize * 4 + 3],
            );
            let full = coverage::over(a, a);
            assert!(
                b + 1 >= a && b <= full + 1,
                "pixel {x},{y}: {b} outside {a}..{full}"
            );
            eased += usize::from(b > a + 2 && b + 2 < full);
        }
    }
    assert!(eased >= 4, "{eased} pixels part of the way");
    // An n (down, back up the same line, over an arch and down) and a u (down, round the
    // bottom, up and back down): the turns of the retraced legs show no dot either.
    let arch: Vec<(f32, f32)> = (0..=24)
        .map(|i| {
            let a = std::f32::consts::PI * i as f32 / 24.0;
            (40.0 - 15.0 * a.cos(), 30.0 - 15.0 * a.sin())
        })
        .collect();
    let mut n_path = vec![(25.0, 30.0), (25.0, 100.0), (25.0, 30.0)];
    n_path.extend(arch.iter().skip(1));
    n_path.push((55.0, 100.0));
    let bowl: Vec<(f32, f32)> = (0..=24)
        .map(|i| {
            let a = std::f32::consts::PI * i as f32 / 24.0;
            (115.0 - 15.0 * a.cos(), 85.0 + 15.0 * a.sin())
        })
        .collect();
    let mut u_path = vec![(100.0, 20.0)];
    u_path.extend(bowl);
    u_path.extend([(130.0, 20.0), (130.0, 95.0)]);
    for (name, path, turn) in [("n", n_path, (25.0, 100.0)), ("u", u_path, (130.0, 20.0))] {
        let points = walk(&path, 1.5, p);
        let three = render(&[pencil(&points, size, Engine::V3)], 160, 120, 1.0);
        let four = render(&[pencil(&points, size, Engine::V4)], 160, 120, 1.0);
        let reach = PASS_SAME / 2.0 * width - 1.0;
        let mut darker = 0;
        for y in 0..120 {
            for x in 0..160 {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (a, b) = (alpha(&three, x, y), alpha(&four, x, y));
                if (cx - turn.0).abs() <= 2.0 * width && (cy - turn.1).abs() <= reach {
                    assert_eq!(a, b, "{name}: the turn, pixel {x},{y}");
                }
                assert!(b >= a - 1.0 / 255.0, "{name}: pixel {x},{y}");
                darker += usize::from(b > a + 0.1);
            }
        }
        // The retraced leg is darker over most of its length (about 60 px of it).
        assert!(darker > 60, "{name}: {darker} pixels darker");
    }
}

#[test]
fn crossings_and_scribbles_darken_as_strokes_over_strokes_do() {
    let (size, p) = (3.0f32, 0.6f32);
    // An X without lifting (down the diagonal, up the side, down the other diagonal), against
    // its two diagonals as separate strokes: the same darkness at the crossing.
    let x_path = walk(
        &[(20.0, 20.0), (100.0, 100.0), (100.0, 20.0), (20.0, 100.0)],
        1.5,
        p,
    );
    let crossing = (60, 60);
    let window = |pm: &Pixmap| {
        probe::peak_alpha(
            pm,
            crossing.0 - 2,
            crossing.0 + 3,
            crossing.1 - 2,
            crossing.1 + 3,
        )
    };
    let x3 = render(&[pencil(&x_path, size, Engine::V3)], 120, 120, 1.0);
    let x4 = render(&[pencil(&x_path, size, Engine::V4)], 120, 120, 1.0);
    let apart = render(
        &[
            pencil(
                &walk(&[(20.0, 20.0), (100.0, 100.0)], 1.5, p),
                size,
                Engine::V4,
            ),
            pencil(
                &walk(&[(100.0, 20.0), (20.0, 100.0)], 1.5, p),
                size,
                Engine::V4,
            ),
        ],
        120,
        120,
        1.0,
    );
    let (one, two, both) = (window(&x3), window(&x4), window(&apart));
    assert!(
        two > one + 0.15,
        "the crossing darkens: {two} against {one}"
    );
    assert!(
        (two - both).abs() <= 1.0 / 255.0,
        "{two} against two strokes' {both}"
    );
    // A figure-eight in one stroke, begun at the end of a loop, against its two halves as
    // separate strokes (each crosses the middle once): the same darkness where it crosses.
    let eight = |a: f32| (80.0 + 55.0 * a.sin(), 60.0 + 40.0 * a.sin() * a.cos());
    let path: Vec<(f32, f32, f32)> = (0..=232)
        .map(|i| {
            let (x, y) =
                eight(std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / 240.0);
            (x, y, p)
        })
        .collect();
    let half = |from: usize, to: usize| -> Vec<(f32, f32, f32)> { path[from..=to].to_vec() };
    let e3 = render(&[pencil(&path, size, Engine::V3)], 160, 120, 1.0);
    let e4 = render(&[pencil(&path, size, Engine::V4)], 160, 120, 1.0);
    let halves = render(
        &[
            pencil(&half(0, 120), size, Engine::V4),
            pencil(&half(120, 232), size, Engine::V4),
        ],
        160,
        120,
        1.0,
    );
    let centre = |pm: &Pixmap| probe::peak_alpha(pm, 78, 83, 58, 63);
    assert!(
        centre(&e4) > centre(&e3) + 0.15,
        "{} {}",
        centre(&e4),
        centre(&e3)
    );
    assert!(
        (centre(&e4) - centre(&halves)).abs() <= 1.0 / 255.0,
        "{} against two strokes' {}",
        centre(&e4),
        centre(&halves)
    );
    // A dense scribble (loops wandering over a patch, crossing themselves many times) and
    // hatching back and forth 1 px apart: darker where it overlaps itself, never lighter.
    let scribble: Vec<(f32, f32, f32)> = (0..1800)
        .map(|i| {
            let a = i as f32 * 0.05;
            (
                40.0 + 1.8 * a + 14.0 * (a * 2.1).cos() + 6.0 * (a * 5.3).sin(),
                60.0 + 30.0 * (a * 0.9).sin() + 14.0 * (a * 2.1).sin() + 5.0 * (a * 4.1).cos(),
                p,
            )
        })
        .collect();
    let mut hatch = Vec::new();
    for i in 0..30 {
        let y = 10.0 + i as f32;
        if i % 2 == 0 {
            hatch.extend([(240.0, y), (300.0, y + 0.5)]);
        } else {
            hatch.extend([(300.0, y), (240.0, y + 0.5)]);
        }
    }
    for (name, points) in [("scribble", scribble), ("hatching", walk(&hatch, 1.5, 0.5))] {
        let a = render(&[pencil(&points, size, Engine::V3)], 320, 120, 1.0);
        let b = render(&[pencil(&points, size, Engine::V4)], 320, 120, 1.0);
        let (mut darker, mut lighter) = (0, 0);
        for (x, y) in a.data().chunks(4).zip(b.data().chunks(4)) {
            darker += usize::from(y[3] > x[3] + 25);
            lighter += usize::from(y[3] + 1 < x[3]);
        }
        assert_eq!(lighter, 0, "{name}");
        assert!(darker > 400, "{name}: {darker} pixels darker");
    }
}

#[test]
fn a_retracing_stroke_has_the_same_pixels_however_its_spans_are_batched() {
    // The pencil's passes depend on the order of the spans, never on how they are batched:
    // all at once, one at a time, or in runs of any length, each batch continuing the state
    // the one before left. Also around a closed loop (its passes judged around it).
    let p = 0.6;
    let back_and_forth = walk(
        &[
            (20.0, 40.3),
            (150.0, 40.3),
            (20.0, 41.0),
            (150.0, 39.8),
            (60.0, 40.5),
        ],
        1.5,
        p,
    );
    let mut loops: Vec<(f32, f32, f32)> = (0..=96)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 48.0;
            (90.0 + 30.0 * a.cos(), 60.0 + 30.0 * a.sin(), p)
        })
        .collect();
    loops.push(loops[0]);
    for (name, points, closes) in [
        ("back and forth", back_and_forth, false),
        ("two laps", loops, true),
    ] {
        outline::force_closes(closes);
        for scale in [1.0f32, 2.0] {
            let stroke = pencil(&points, 3.0, Engine::V4);
            let law = BrushParams::of(&stroke);
            let spans = outline::spans(&stroke, scale);
            let ctx = crate::raster::stamp_ctx(&stroke, law.mode());
            assert_eq!(ctx.period > 0.0, closes, "{name}");
            let (w, h) = ((200.0 * scale) as u32, (120.0 * scale) as u32);
            let grid = Grid {
                offset: (0, 0),
                scale,
            };
            let mut whole = Pixmap::new(w, h).unwrap();
            coverage::stamp(&mut whole, &spans, law, &ctx, grid);
            for run in [1usize, 2, 7, 64] {
                let mut parts = Pixmap::new(w, h).unwrap();
                for chunk in spans.chunks(run) {
                    coverage::stamp(&mut parts, chunk, law, &ctx, grid);
                }
                assert!(
                    whole.data() == parts.data(),
                    "{name}, scale {scale}, runs of {run}"
                );
            }
            // It does come back over itself.
            let mut three = stroke.clone();
            three.dynamics = Some(pencil_dynamics(Engine::V3));
            let (a, b) = (
                probe::render(&three, w, h, scale),
                probe::render(&stroke, w, h, scale),
            );
            assert!(worst_alpha(&a, &b) > 40, "{name}, scale {scale}");
        }
        outline::force_closes(false);
    }
}

#[test]
fn a_retracing_stroke_drawn_segment_by_segment_is_the_committed_one() {
    // Segments drawn for good into the live state, then the rest as a provisional tail that
    // continues that state; on paper, the committed stroke's bytes. Back and forth, a
    // figure-eight, a loop that closes, and that loop with its end hooked past its start and
    // back. At every split with the segments drawn for good as the stroke's own (a loop's
    // judged round it); and, as the editor draws them, as an open stroke
    // (`Editor::draw_live_segment` cannot know yet that the stroke will close) at every split
    // it would have drawn for good (`BrushParams::settled`: the end stays out of a new pass's
    // reach round the loop; with only the 7.5 px lift-off kept out, the hooked loop's live
    // state is 14 levels off at its start).
    let paper = |w: u32, h: u32| {
        let mut p = Pixmap::new(w, h).unwrap();
        for (i, px) in p.data_mut().chunks_mut(4).enumerate() {
            let v = (i * 37 % 61) as u8;
            px.copy_from_slice(&[180 + v, 170 + v, 160 + v, 255]);
        }
        p
    };
    let retrace = walk(
        &[(15.0, 50.3), (120.0, 50.3), (15.0, 51.0), (100.0, 49.8)],
        3.0,
        0.7,
    );
    let eight: Vec<(f32, f32, f32)> = (0..=80)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 80.0;
            (
                65.0 + 45.0 * a.sin(),
                55.0 + 30.0 * a.sin() * a.cos(),
                0.3 + 0.5 * (a * 0.5).sin().abs(),
            )
        })
        .collect();
    let ring: Vec<(f32, f32, f32)> = (0..=40)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 40.0;
            (65.0 + 35.0 * a.cos(), 55.0 + 35.0 * a.sin(), 0.8)
        })
        .collect();
    // The ring with its end run on past its start by `hook` px along the start and back onto
    // it: 7.5 to 10 px before it finishes the end still covers the start's first pixels, which
    // only the margin of `BrushParams::unsettled` (`PASS_NEW` widths, past the 7.5 px
    // lift-off) keeps out of the segments drawn for good.
    let hooked = |hook: f32| -> Points {
        let mut out = ring.clone();
        out.extend(
            walk(
                &[(100.0, 55.0), (100.0, 55.0 + hook), (100.0, 55.0)],
                0.75,
                0.8,
            )
            .into_iter()
            .skip(1),
        );
        out
    };
    for (name, points, taper, closes) in [
        ("retrace", retrace, false, false),
        ("eight", eight, false, true),
        ("ring", ring.clone(), false, true),
        ("ring hooked 4 px", hooked(4.0), false, true),
        ("ring hooked 4.5 px", hooked(4.5), false, true),
        ("tapered ring", ring, true, true),
    ] {
        let mut stroke = pencil(&points, 3.0, Engine::V4);
        stroke.color = Rgb8::new(60, 40, 120);
        stroke.dynamics = Some(Dynamics {
            taper,
            ..stroke.dynamics()
        });
        let law = BrushParams::of(&stroke);
        let (w, h) = (130, 110);
        let mut committed = paper(w, h);
        crate::raster::render_stroke(&mut committed, &stroke);
        let arc = outline::arc_prefix(&stroke.points);
        let ctx = StrokeCtx {
            points: &stroke.points,
            arc: &arc,
            total: *arc.last().unwrap(),
            scale: 1.0,
            closes: outline::closes(&stroke.points, stroke.size),
        };
        assert_eq!(ctx.closes, closes, "{name}");
        let open = StrokeCtx {
            closes: false,
            ..ctx
        };
        let n = stroke.points.len();
        let settled = (0..n - 1)
            .take_while(|&i| law.settled(arc[i], arc[i + 1], ctx.total))
            .count();
        assert!(settled > n / 2, "{name}: {settled} of {n} segments settle");
        let editor = (0..=settled).map(|split| (split, open, "as the editor draws it"));
        let own = (0..n - 1).map(|split| (split, ctx, "as its own"));
        for (split, drawn, how) in own.chain(editor) {
            let mut scratch = Pixmap::new(w, h).unwrap();
            let mut walker = SpineWalker::new();
            for i in 0..split {
                draw_segment(&mut scratch, &mut walker, law, &drawn, i);
            }
            let tail = draw_tail(
                &[TailPart {
                    law,
                    ctx,
                    walker,
                    segments: split..n - 1,
                    close: ctx.closes,
                }],
                Some(&scratch),
                w,
                h,
            );
            let mut live = paper(w, h);
            composite_live(
                &mut live,
                &scratch,
                tail.as_ref(),
                PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: w as i32,
                    y1: h as i32,
                },
                LiveStyle {
                    opacity: stroke.opacity,
                    eraser: false,
                    color: stroke.color,
                    mode: law.mode(),
                },
            );
            // On opaque paper only the colour channels can differ.
            assert!(
                live.data() == committed.data(),
                "{name}, split {split}, {how}: {} levels apart in a channel",
                live.data()
                    .iter()
                    .zip(committed.data())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0)
            );
        }
    }
}

#[test]
fn a_long_closed_loop_joins_its_start_in_one_pass() {
    // The stored arc length wraps every 16,384 px; a closed stroke's arcs are stored modulo
    // its loop, so its end coming back onto its start is the same pass at any loop length up
    // to that, past the half of it (8,192 px) a wrapped gap could tell apart. A racetrack
    // drawn in one stroke back to its start (its corners are 90°, one pass): engine 4 renders
    // it byte for byte as engine 3, a dark dot at the join would not.
    for width in [3_400.0f32, 4_550.0, 7_950.0] {
        let (x0, x1, y0, y1) = (20.0, 20.0 + width, 20.0, 60.0);
        let points = walk(
            &[(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)],
            1.5,
            0.6,
        );
        let four = pencil(&points, 3.0, Engine::V4);
        assert!(outline::closes(&four.points, four.size), "{width}");
        let law = BrushParams::of(&four);
        let period = crate::raster::stamp_ctx(&four, law.mode()).period;
        assert!(
            (period - 2.0 * (width + 40.0)).abs() < 1.0,
            "{width}: a loop of {period}"
        );
        let three = pencil(&points, 3.0, Engine::V3);
        let w = (width + 40.0) as u32;
        let (a, b) = (render(&[three], w, 80, 1.0), render(&[four], w, 80, 1.0));
        assert!(
            a.data() == b.data(),
            "a loop of {period} px: {} levels apart",
            worst_alpha(&a, &b)
        );
    }
}

#[test]
fn opacity_stays_the_ceiling_of_one_stroke() {
    // The stroke opacity applies once to the whole stroke, as for every brush: at 100 % the
    // passes are separate strokes; at 50 % they build up towards 50 %, never past it, while
    // separate strokes at 50 % build up towards black.
    let legs = legs(6, 20.0, 380.0, 40.3);
    let mut path = vec![legs[0][0]];
    path.extend(legs.iter().map(|l| l[1]));
    let mut one = pencil(&walk(&path, 1.5, 1.0), 3.0, Engine::V4);
    one.opacity = 0.5;
    let mut single = pencil(
        &walk(&[(20.0, 40.3), (380.0, 40.3)], 1.5, 1.0),
        3.0,
        Engine::V4,
    );
    single.opacity = 0.5;
    let separate: Vec<Stroke> = legs
        .iter()
        .map(|l| {
            let mut s = pencil(&walk(l, 1.5, 1.0), 3.0, Engine::V4);
            s.opacity = 0.5;
            s
        })
        .collect();
    let (a, b, c) = (
        render(&[one], 400, 80, 1.0),
        render(&separate, 400, 80, 1.0),
        render(&[single], 400, 80, 1.0),
    );
    let (d_one, _) = darkest_and_ink(&a, 80, 320, 30, 52);
    let (d_apart, _) = darkest_and_ink(&b, 80, 320, 30, 52);
    let (d_single, _) = darkest_and_ink(&c, 80, 320, 30, 52);
    assert!(
        d_one > d_single + 0.1,
        "{d_one} against one pass {d_single}"
    );
    assert!(d_one <= 0.5 + 1.0 / 255.0, "{d_one}");
    assert!(d_apart > d_one + 0.1, "{d_apart} against {d_one}");
}

#[test]
fn the_pass_thresholds_scale_with_the_width_and_the_render() {
    let law = |size: f32, tilt: bool| {
        BrushParams::new(BrushKind::Pencil, size).with_dynamics(Dynamics {
            tilt,
            pressure: PressureDrives::Both,
            ..pencil_dynamics(Engine::V4)
        })
    };
    // The size and the antialiased edge (half a render pixel each side).
    assert_eq!(law(3.0, false).pass_width(1.0), 4.0);
    assert_eq!(law(3.0, false).pass_width(4.0), 3.25);
    assert!((law(3.0, true).pass_width(1.0) - 4.9).abs() < 1e-5);
    // At least the thinnest line a render draws: in a quarter-size thumbnail, 2.8 px, and
    // its edge there, 4 px.
    assert!((law(0.5, false).pass_width(0.25) - 6.8).abs() < 1e-5);
    assert!((law(0.5, false).pass_width(64.0) - 0.515_625).abs() < 1e-6);
    // A closed stroke's end stays out of the final part until a new pass can no longer reach
    // round its loop to it at canvas resolution or finer: 2.5 widths (10 px for 3 px, past
    // its 7.5 px lift-off).
    let (_, end) = law(3.0, false).unsettled(500.0);
    assert_eq!(end, PASS_NEW * 4.0);
    let (_, end) = law(3.0, true).unsettled(500.0);
    assert!((end - PASS_NEW * 4.9).abs() < 1e-4, "{end}");
    let (_, end) = law(12.0, false).unsettled(500.0);
    assert_eq!(end, 32.5, "past the lift-off (30 px), by the edge");
    let (_, end) = law(3.0, true)
        .with_dynamics(Dynamics {
            tilt: true,
            ..pencil_dynamics(Engine::V3)
        })
        .unsettled(500.0);
    assert_eq!(end, 7.5, "engine 3 keeps its lift-off");
    // The combine: one pass is its value, a new pass composites as tiny-skia does.
    assert_eq!(coverage::over(0, 137), 137);
    assert_eq!(coverage::over(255, 0), 255);
    assert_eq!(coverage::over(128, 128), 192);
}

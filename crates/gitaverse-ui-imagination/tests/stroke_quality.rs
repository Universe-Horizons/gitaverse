//! Stroke quality on a real hand's strokes: the recorded sheet `tests/fixtures/real_strokes`
//! (its README says what it holds), the scorecard's measures against the reference values an
//! independent numpy implementation gave for that sheet, and what the editor stores when the
//! sheet's strokes are drawn again (`support::scorecard`, shared with the `stroke_score`
//! example, which prints the same numbers).
//!
//! The stored points depend on the pressure curve, the stabilizer, hook removal, the minimum
//! point distance and the quantization. The tests state what holds today. Smoothing 0 is the
//! raw mode: a change that leaves it alone leaves its two tests alone.
//!
//! The default stabilizer is the averaging one (`steady`): the sheet is what its rule was
//! tuned on, so the rule is held to the prototype's output on every recorded stroke
//! (`steady-reference.json`), and the engine to the rule (what it stores is the rule of the
//! points classic smoothing stores, at every smoothing). Classic smoothing, a brush's option,
//! is the engine as it was before: it is held to that engine's output at four smoothings
//! (`classic-smoothing-*.json`), and the default is judged against it at 60 and 100, where
//! both trail the pen on the pulled string.
//!
//! The default mode also cuts the backward hooks at a stroke's tips (`hooks`, on the points
//! classic smoothing stores, before the averaging steadies them): the scorecard measures hooks
//! by the same rule (`reference-metrics.json` holds its values on the sheet), and where a test
//! compares the default with the sheet or with classic smoothing it takes the hooks the editor
//! cut off them first ([`cuts`]).
//!
//! The sheet is also the test vector of "Fit to my hand": the pressure curve fitted to the hand
//! that drew it (`PressureCurve::fitted`), and what drawing the sheet again with that curve
//! does to the ink pen's line weight and the pencil's tone range.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "test helpers outside #[test] functions, and exact comparisons of stored decimals"
)]

mod support;

use std::f64::consts::SQRT_2;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use gitaverse_ui_imagination::editor::{BrushSettings, Editor, Tool, dim};
use gitaverse_ui_imagination::feel::{HandPressures, PressureCurve, Smoother};
use gitaverse_ui_imagination::format;
use gitaverse_ui_imagination::hooks;
use gitaverse_ui_imagination::model::{
    BrushKind, COORD_DECIMALS, Drawing, Dynamics, Engine, FillRegion, Layer, Notebook, Page,
    PageId, PressureDrives, Rgb8, Stroke, StrokePoint, TaperLength,
};
use gitaverse_ui_imagination::pressure::PenSample;
use gitaverse_ui_imagination::steady::{self, Averaging};
use gitaverse_ui_imagination::transform::ViewTransform;
use serde_json::Value;

use support::scorecard::measures::{self, Offsets, StrokeShape, Track};
use support::scorecard::{
    DRAWING, Replay, Scorecard, Shape, Sheet, fixture_dir, pen_strokes, report, tracks,
};

/// `Editor`'s `MIN_POINT_DISTANCE` (private): a sample closer than this to the last stored
/// point, in view pixels, is not stored unless the stroke turns sharply there.
const MIN_POINT_DISTANCE: f32 = 0.4;
/// `Editor`'s `MIN_POINT_FLOOR` (private): the least distance between two stored points at any
/// zoom, canvas pixels.
const MIN_POINT_FLOOR: f32 = 0.05;
/// The zoom from which the minimum point distance is at its floor: every sample farther than
/// [`MIN_POINT_FLOOR`] from the last stored point is stored.
const FLOOR_ZOOM: f32 = MIN_POINT_DISTANCE / MIN_POINT_FLOOR;

/// The most of its recorded tremor each line sample may keep when the sheet is drawn again at
/// the defaults, by stroke. The averaging stabilizer leaves 0.57 of the slow outline's (27:
/// 368° per 100 px come back as 209°) and 0.42 of the light arc's (28: 112° as 46°); the
/// jitter filter alone, which classic smoothing is at this smoothing, left 0.80 and 0.74. The
/// slow outline also starts with a hook, whose turn back and forth the measure counts as
/// tremor: without it the outline keeps 0.31 (115°). The squiggle (26) is a zigzag the hand
/// meant: it keeps 0.87 of what the measure calls its tremor, and what it must keep is
/// [`SQUIGGLE_TURNING_KEPT`].
const TREMOR_KEPT_AT_DEFAULTS: [(usize, f64); 3] = [(26, 0.95), (27, 0.72), (28, 0.60)];
/// The least of its recorded turning the squiggle (stroke 26) keeps at the defaults: its
/// zigzag is drawn, not tremor, and a stabilizer must leave it. It keeps 0.885.
const SQUIGGLE_TURNING_KEPT: f64 = 0.85;
/// How far a side of a stroke's bounding box (of at least 8 px) may change when the sheet is
/// drawn again at the defaults, as a share of the recorded side (without the samples of the
/// hooks the editor cuts, which take their own extent away: on the sheet a cut takes up to
/// 7.2 % of a side). The worst is the width of
/// stroke 63, a fast and sparse letter stroke: 30.3 px comes back as 29.1 px (0.960), since
/// the jitter filter trails the pen by up to its leash at each turn, and the sheet's points
/// went through that filter once already. 7 of the 118 sides lose more than 2 %. That is the
/// jitter filter's doing, which both stabilizers share: what the averaging adds to it is
/// bounded by [`BOX_SHRUNK_BY_AVERAGING`].
const BOX_CHANGE_AT_DEFAULTS: f64 = 0.05;
/// The least of the turning classic smoothing leaves the squiggle (stroke 26) that it keeps
/// at a smoothing of 60 and 100, where the averaging steadies what the pulled string gives.
/// The string rounds the zigzag's small turns off, so they are no longer corners the
/// averaging must keep: it evens out what is left of them and keeps 0.77 of the turning at
/// 60 (350° of 456° per 100 px) and 0.79 at 100 (266° of 338°), while the large turns, the
/// zigzag's size and its ends stay as the string leaves them. (At the default, with no string,
/// it keeps 0.97 of classic smoothing's.)
const SQUIGGLE_TURNING_KEPT_ABOVE_DEFAULT: f64 = 0.75;
/// The most a side of a stroke's bounding box (of at least 8 px) may lose or gain to the
/// averaging itself: against the same strokes drawn with classic smoothing, which stores the
/// points the averaging stabilizer steadies (less the hooks cut). Letters keep their
/// size: of the sheet's box sides the one that loses most keeps 0.9989 of its length, and the
/// one that gains most has 1.0041 of it.
const BOX_SHRUNK_BY_AVERAGING: f64 = 0.01;
/// The most of the ink pen's recorded width shiver that may be left when the sheet is drawn
/// again at the defaults: of its rms, and of its largest value. The averaging stabilizer
/// steadies the pressure along the stroke: the rms goes from 0.0658 to 0.0411 px (0.62) and
/// the largest value from 0.661 to 0.385 px (0.58). With classic smoothing nothing steadies
/// it and all of it stays (0.0655 and 0.670 px).
const SHIVER_RMS_KEPT_AT_DEFAULTS: f64 = 0.75;
/// See [`SHIVER_RMS_KEPT_AT_DEFAULTS`].
const SHIVER_LARGEST_KEPT_AT_DEFAULTS: f64 = 0.70;

/// What the Rust rule may differ by from the prototype's output on the recorded sheet
/// (`steady-reference.json`), at every point: canvas pixels (the rule works in `f64` on the
/// `f32` the sheet's decimals are read into, the prototype on the decimals themselves, and
/// both round to the 0.01 px grid: they are one grid step apart where a value falls beside a
/// rounding boundary), and pressure.
const RULE_TOLERANCE: (f64, f64) = (0.02, 0.004);

/// The least the ink pen's line weight (its body width's p90 / p10: how much heavier the heavy
/// passages are than the light ones) must be when the sheet is drawn again with the pressure
/// curve fitted to it. With the linear curve it is 1.36, with the fitted one 1.78.
const FITTED_INK_WEIGHT: f64 = 1.70;
/// The least the pencil's ridge tone range (p90 − p10 over its bodies) must be when the sheet
/// is drawn again with the fitted curve. With the linear curve it is 0.039 (every line the same
/// grey), with the fitted one 0.137.
const FITTED_PENCIL_TONE_RANGE: f64 = 0.12;

/// What a measure of positions and pressures alone may differ from its reference value by, as
/// a share of the value. Both sides compute in `f64` from the same decimals: on the recorded
/// sheet they agree to 5e-16.
const REFERENCE_TOLERANCE: f64 = 1e-9;
/// The same for a measure that goes through a brush law (widths, tones, the width shiver): the
/// laws are evaluated in `f32` here, as the renderer evaluates them, and in `f64` by the
/// reference. On the recorded sheet they agree to 5e-7.
const LAW_TOLERANCE: f64 = 1e-6;

/// The recorded sheet (read once).
fn sheet() -> &'static Sheet {
    static SHEET: OnceLock<Sheet> = OnceLock::new();
    SHEET.get_or_init(|| Sheet::fixture().expect("the recorded sheet loads"))
}

/// The recorded sheet drawn again with `replay`. A replay is deterministic, and the editor
/// draws the live stroke at every sample (slow in an unoptimized test build), so each distinct
/// replay is drawn once and shared by the tests that ask for it.
fn drawn_again(replay: &Replay) -> Notebook {
    type Drawn = Arc<OnceLock<Notebook>>;
    static DRAWN: Mutex<Vec<(Replay, Drawn)>> = Mutex::new(Vec::new());
    let slot = {
        let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, slot)) = drawn.iter().find(|(known, _)| known == replay) {
            slot.clone()
        } else {
            let slot = Drawn::default();
            drawn.push((*replay, slot.clone()));
            slot
        }
    };
    slot.get_or_init(|| {
        replay
            .run(&sheet().notebook)
            .expect("the editor takes every stroke")
    })
    .clone()
}

/// Smoothing 0 and the linear curve at `zoom`: the editor stores the pen's samples raw.
fn raw(zoom: f32) -> Replay {
    Replay {
        smoothing: 0.0,
        curve: PressureCurve::default(),
        zoom,
        ..Replay::default()
    }
}

/// The app's defaults with every brush's "Classic smoothing" on, at `smoothing`: the
/// stabilizer as it was before the averaging one.
fn classic(smoothing: f32) -> Replay {
    Replay {
        smoothing,
        classic_smoothing: true,
        ..Replay::default()
    }
}

/// Which recorded sample each of `pens`' points was made from: `pens` is what classic smoothing
/// stores for the recorded stroke `input` drawn again with `replay`'s smoothing and zoom, whose
/// points are the jitter filter's (and above 20 the string's) value of one sample each, in
/// order, the first and the last the samples themselves.
fn samples_of(input: &Stroke, pens: &Stroke, replay: &Replay) -> Vec<usize> {
    let mut smoother = Smoother::new(replay.smoothing, replay.zoom);
    let dt = replay.interval.as_secs_f32();
    let stored = |(x, y): (f32, f32)| {
        let p = StrokePoint::new(x, y, 0.0).quantized();
        (p.x, p.y)
    };
    let smoothed: Vec<(f32, f32)> = input
        .points
        .iter()
        .enumerate()
        .map(|(i, p)| stored(smoother.push((p.x, p.y), if i == 0 { 0.0 } else { dt })))
        .collect();
    let last = input.points.len() - 1;
    let lifted = stored((input.points[last].x, input.points[last].y));
    let mut samples: Vec<usize> = Vec::with_capacity(pens.points.len());
    for (k, p) in pens.points.iter().enumerate() {
        let j = match samples.last() {
            None => 0,
            Some(_) if k + 1 == pens.points.len() && (p.x, p.y) == lifted => last,
            Some(before) => (before + 1..=last)
                .find(|j| smoothed[*j] == (p.x, p.y))
                .unwrap_or_else(|| panic!("point {k} of {p:?} is no sample's")),
        };
        samples.push(j);
    }
    samples
}

/// Which recorded sample the pen left each of `pens`' points at (`hooks::end`): the last before
/// the first that lies the minimum point distance from the point or farther (the jitter
/// filter's, and above 20 the string's, value of it, as the editor judges it). `samples` is
/// [`samples_of`] the same strokes.
fn left_of(input: &Stroke, pens: &Stroke, samples: &[usize], replay: &Replay) -> Vec<usize> {
    let min_step = (MIN_POINT_DISTANCE / replay.zoom.max(1e-3)).max(MIN_POINT_FLOOR);
    let mut smoother = Smoother::new(replay.smoothing, replay.zoom);
    let dt = replay.interval.as_secs_f32();
    let smoothed: Vec<(f32, f32)> = input
        .points
        .iter()
        .enumerate()
        .map(|(i, p)| smoother.push((p.x, p.y), if i == 0 { 0.0 } else { dt }))
        .collect();
    pens.points
        .iter()
        .zip(samples)
        .map(|(point, first)| {
            let away = smoothed[first + 1..]
                .iter()
                .position(|q| (q.0 - point.x).hypot(q.1 - point.y) >= min_step);
            away.map_or(smoothed.len() - 1, |k| first + k)
        })
        .collect()
}

/// What the editor cuts from one stroke of the sheet drawn again (`hooks`): how many of the
/// points classic smoothing stores for it at the start and at the end, and the first and the
/// last recorded sample the stroke keeps.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cut {
    start: usize,
    end: usize,
    first: usize,
    last: usize,
}

/// The hooks the editor cuts from each stroke of the sheet drawn again with `replay` (the
/// averaging stabilizer's): the hook rule over the whole stroke of the points classic smoothing
/// stores for it, with the times the pen gave them and left them ([`left_of`]; a sample every
/// `replay.interval`).
fn cuts(replay: &Replay) -> Vec<Cut> {
    let pens = drawn_again(&Replay {
        classic_smoothing: true,
        ..*replay
    });
    pen_strokes(&sheet().notebook)
        .iter()
        .zip(pen_strokes(&pens))
        .map(|(input, pens)| {
            let samples = samples_of(input, pens, replay);
            let at = |j: usize| replay.interval * u32::try_from(j).unwrap();
            let times: Vec<Duration> = samples.iter().map(|j| at(*j)).collect();
            let left: Vec<Duration> = left_of(input, pens, &samples, replay)
                .iter()
                .map(|j| at(*j))
                .collect();
            let lift = at(input.points.len() - 1);
            let (start, end) = hooks::cut(&pens.points, replay.zoom, &times, &left, lift);
            Cut {
                start,
                end,
                first: samples[start],
                last: samples[pens.points.len() - 1 - end],
            }
        })
        .collect()
}

/// `notebook` with each pen stroke's points replaced by `points(its number, the stroke)`.
fn with_points(
    notebook: &Notebook,
    mut points: impl FnMut(usize, &Stroke) -> Vec<StrokePoint>,
) -> Notebook {
    let mut out = notebook.clone();
    for (number, stroke) in out
        .pages
        .iter_mut()
        .flat_map(|page| &mut page.drawing.layers)
        .flat_map(|layer| &mut layer.strokes)
        .filter(|stroke| stroke.fill.is_none() && !stroke.points.is_empty())
        .enumerate()
    {
        stroke.points = points(number, stroke);
    }
    out
}

/// The recorded sheet without the samples of the hooks the editor cuts from it drawn again with
/// `replay`.
fn recorded_without_hooks(replay: &Replay) -> Notebook {
    let cut = cuts(replay);
    with_points(&sheet().notebook, |k, s| {
        s.points[cut[k].first..=cut[k].last].to_vec()
    })
}

/// What classic smoothing stores for the sheet with `replay`'s settings, without the points of
/// the hooks the editor cuts: the points the averaging stabilizer steadies.
fn classic_without_hooks(replay: &Replay) -> Notebook {
    let cut = cuts(replay);
    let pens = drawn_again(&Replay {
        classic_smoothing: true,
        ..*replay
    });
    with_points(&pens, |k, s| {
        s.points[cut[k].start..s.points.len() - cut[k].end].to_vec()
    })
}

/// A JSON file of the recorded sheet's folder.
fn fixture_json(name: &str) -> Value {
    let path = fixture_dir().join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// The bytes of the recorded sheet's drawing.
fn recorded_json() -> String {
    std::fs::read_to_string(fixture_dir().join(DRAWING)).unwrap()
}

/// `s` with the engine a stroke of its brush is drawn with today ([`Engine::current`]). The
/// sheet was recorded when every brush's engine was 3; the pencil's is 4 since (it builds up
/// where a stroke goes over itself), so a replay stores its strokes with engine 4 and nothing
/// else changes.
fn today(s: &Stroke) -> Stroke {
    let mut s = s.clone();
    if let Some(d) = s.dynamics.as_mut() {
        d.engine = Engine::current(s.brush);
    }
    s
}

/// The recorded sheet as a replay stores it today ([`today`]).
fn recorded_today() -> Notebook {
    let mut nb = sheet().notebook.clone();
    for page in &mut nb.pages {
        for layer in &mut page.drawing.layers {
            for s in &mut layer.strokes {
                *s = today(s);
            }
        }
    }
    nb
}

/// The bytes of the recorded sheet's drawing as a replay saves it today: the recorded bytes,
/// the pencil strokes' `"engine": 3` read as 4 ([`today`]).
fn recorded_json_today() -> String {
    recorded_json()
        .split_inclusive('\n')
        .map(|line| {
            if line.trim_start().starts_with("{\"brush\": \"pencil\"") {
                line.replacen("\"engine\": 3,", "\"engine\": 4,", 1)
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// The reference values of the recorded sheet.
fn reference() -> Value {
    fixture_json("reference-metrics.json")
}

/// Asserts that `actual` is the reference's `expected` within the share `tolerance` of it.
#[track_caller]
fn assert_within(tolerance: f64, actual: f64, expected: &Value, what: &str) {
    let expected = expected
        .as_f64()
        .unwrap_or_else(|| panic!("{what}: the reference has no number"));
    assert!(
        (actual - expected).abs() <= tolerance * expected.abs(),
        "{what}: {actual} here, {expected} in the reference"
    );
}

/// Asserts that `actual`, a measure of positions and pressures alone, is the reference's
/// `expected`.
#[track_caller]
fn assert_reference(actual: f64, expected: &Value, what: &str) {
    assert_within(REFERENCE_TOLERANCE, actual, expected, what);
}

/// Asserts that `actual`, a measure that goes through a brush law, is the reference's
/// `expected`.
#[track_caller]
fn assert_law_reference(actual: f64, expected: &Value, what: &str) {
    assert_within(LAW_TOLERANCE, actual, expected, what);
}

/// Asserts that the count `actual` is the reference's `expected`.
#[track_caller]
fn assert_count(actual: usize, expected: &Value, what: &str) {
    assert_eq!(Some(actual as u64), expected.as_u64(), "{what}");
}

// ------------------------------------------------------------------ the recorded sheet

#[test]
fn a_replay_with_a_taper_length_records_it_on_the_tapered_strokes_and_moves_no_point() {
    // The taper is drawn, not stored in the points: how long the replay makes the ends changes
    // what each tapered stroke records, and nothing the scorecard measures.
    let default = drawn_again(&Replay::default());
    let long = Replay {
        taper_length: TaperLength::from_sizes(6.0),
        ..Replay::default()
    };
    assert!(
        long.describe().contains(", tapers 6 sizes long,"),
        "{}",
        long.describe()
    );
    assert!(!Replay::default().describe().contains("tapers"));
    let replayed = drawn_again(&long);
    let (before, after) = (pen_strokes(&default), pen_strokes(&replayed));
    assert_eq!(before.len(), after.len());
    let mut tapered = 0;
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(a.points, b.points);
        assert_eq!(a.dynamics().taper, b.dynamics().taper);
        assert_eq!(a.dynamics().taper_length, TaperLength::DEFAULT);
        if b.dynamics().taper {
            tapered += 1;
            assert_eq!(b.dynamics().taper_length.sizes(), 6.0);
        } else {
            assert_eq!(b.dynamics().taper_length, TaperLength::DEFAULT);
        }
    }
    assert!(tapered > 0, "the sheet's ink strokes are tapered");
    // The saved sheet says so: the key is there only on the strokes that have the length.
    let json = format::to_json(&replayed);
    assert_eq!(json.matches("\"taper_length\": 6").count(), tapered);
    assert!(!format::to_json(&default).contains("taper_length"));
}

/// Engine 4's pencil builds up only where a stroke comes back over itself: drawn with it, every
/// pencil stroke of the sheet that never does has engine 3's pixels to the byte, at 1 and 2
/// render pixels a canvas pixel, and the others are darker only where they come back, never
/// lighter. A stroke comes back over itself when two places on it (its stored points joined
/// by straight lines, every quarter pixel) that lie farther apart along it than a pass can
/// last (`PASS_SAME` widths of the line and its antialiased edge, 6 px for the 3 px pencil)
/// lie closer together than that width (4 px), each with half a pixel of slack for the curve
/// between the points.
#[test]
fn the_sheets_pencil_strokes_draw_as_engine_3_where_they_never_come_back_over_themselves() {
    use gitaverse_ui_imagination::raster::render_stroke_scaled;
    use tiny_skia::Pixmap;
    const PASS_SAME: f32 = 1.5;
    let sheet = sheet();
    let (mut alike, mut darker, mut built_up) = (Vec::new(), Vec::new(), Vec::new());
    for (number, recorded) in pen_strokes(&sheet.notebook).iter().enumerate() {
        if recorded.brush != BrushKind::Pencil {
            continue;
        }
        let width = recorded.size + 1.0;
        // The path every quarter pixel, with its arc length.
        let mut path: Vec<(f32, f32, f32)> =
            vec![(recorded.points[0].x, recorded.points[0].y, 0.0)];
        for w in recorded.points.windows(2) {
            let d = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
            let s0 = path[path.len() - 1].2;
            let steps = (d * 4.0).ceil().max(1.0);
            let mut k = 1.0;
            while k <= steps {
                let u = k / steps;
                path.push((
                    w[0].x + (w[1].x - w[0].x) * u,
                    w[0].y + (w[1].y - w[0].y) * u,
                    s0 + d * u,
                ));
                k += 1.0;
            }
        }
        let comes_back = (0..path.len()).any(|i| {
            let (x, y, s) = path[i];
            path[i + 1..].iter().any(|&(u, v, t)| {
                t - s > PASS_SAME * width - 0.5 && (u - x).hypot(v - y) < width + 0.5
            })
        });
        let three = today(recorded);
        let mut four = three.clone();
        four.dynamics = Some(Dynamics {
            engine: Engine::V4,
            ..three.dynamics()
        });
        let mut three = three;
        three.dynamics = Some(Dynamics {
            engine: Engine::V3,
            ..four.dynamics()
        });
        for (scale, w, h) in [(1.0, 1180, 900), (2.0, 2360, 1800)] {
            let mut a = Pixmap::new(w, h).unwrap();
            let mut b = Pixmap::new(w, h).unwrap();
            render_stroke_scaled(&mut a, &three, scale);
            render_stroke_scaled(&mut b, &four, scale);
            if comes_back {
                for (x, y) in a.data().chunks(4).zip(b.data().chunks(4)) {
                    assert!(
                        y[3] + 1 >= x[3],
                        "stroke {number} at {scale}: lighter with engine 4"
                    );
                }
                if scale == 1.0 && a.data() != b.data() {
                    built_up.push(number);
                }
            } else {
                assert!(
                    a.data() == b.data(),
                    "stroke {number} at {scale}: never comes back, yet differs"
                );
            }
        }
        if comes_back {
            darker.push(number);
        } else {
            alike.push(number);
        }
    }
    // 12 of the 33 never come back over themselves; the sketch's strokes mostly do (it is
    // drawn with strokes that go back over their lines), and so do a few handwritten ones. Of
    // those 21, 15 build up (the others come back too briefly or too far off to the side).
    assert_eq!(alike, [4, 5, 7, 8, 11, 12, 15, 17, 18, 19, 24, 33]);
    assert_eq!(darker.len(), 21);
    assert_eq!(
        built_up,
        [0, 1, 2, 3, 9, 10, 16, 20, 21, 22, 23, 25, 30, 32, 40]
    );
}

#[test]
fn the_recorded_sheet_is_a_drawing_as_imagination_saves_it() {
    let sheet = sheet();
    let nb = &sheet.notebook;
    assert_eq!((nb.width(), nb.height()), (1180, 900));
    assert_eq!(nb.pages.len(), 1);
    assert_eq!(nb.pages[0].drawing.layers.len(), 1);
    // The file is byte for byte what the app writes for this drawing, so every value is on the
    // grid the engine stores (2 decimals for coordinates, 3 for pressure and tilt).
    assert_eq!(format::to_json(nb), recorded_json());

    let strokes = pen_strokes(nb);
    assert_eq!(strokes.len(), 65);
    assert_eq!(strokes.iter().map(|s| s.points.len()).sum::<usize>(), 6631);
    let of = |brush| strokes.iter().filter(|s| s.brush == brush).count();
    assert_eq!((of(BrushKind::Pencil), of(BrushKind::Ink)), (33, 32));
    for s in &strokes {
        // Drawn at each brush's defaults with engine 3, every brush's current engine when the
        // sheet was recorded (the pencil's is engine 4 since; the sheet stays as recorded).
        let defaults = BrushSettings::default_for(s.brush);
        assert_eq!((s.size, s.opacity), (defaults.size, defaults.opacity));
        assert_eq!(
            s.dynamics(),
            Dynamics {
                taper: defaults.taper,
                engine: Engine::V3,
                ..defaults.dynamics
            }
        );
        assert_eq!(s.dynamics().engine, Engine::V3);
        assert_eq!(s.color, Rgb8::new(0x1d, 0x1d, 0x1f));
        // No sample is a pen-up (pressure 0), so a replay never takes the lifting path.
        assert!(s.points.iter().all(|p| p.pressure > 0.0));
    }
    // 63 strokes carry the pen's tilt; two pencil strokes (24 and 25) have none.
    let tilted = strokes
        .iter()
        .filter(|s| s.points.iter().all(|p| p.tilt.is_some()))
        .count();
    let plain = strokes
        .iter()
        .filter(|s| s.points.iter().all(|p| p.tilt.is_none()))
        .count();
    assert_eq!((tilted, plain), (63, 2));

    let count = |group: &str| sheet.group(group).len();
    assert_eq!(
        (count("sketch"), count("lines"), count("letters")),
        (26, 3, 36)
    );
    assert_eq!(sheet.lines(), [26, 27, 28]);
    assert!(
        sheet
            .lines()
            .iter()
            .all(|i| strokes[*i].brush == BrushKind::Ink)
    );
}

#[test]
fn the_measures_give_the_reference_values_on_the_recorded_points() {
    let sheet = sheet();
    let reference = reference();
    let card = Scorecard::of_notebook(&sheet.notebook, &sheet.lines());

    let fixture = &reference["fixture"];
    assert_count(card.strokes, &fixture["strokes"], "strokes");
    assert_eq!(card.brushes, [33, 32, 0, 0, 0], "pencil, ink, and no other");
    assert_count(card.points, &fixture["points"], "points");
    assert_eq!(
        Some(u64::from(sheet.notebook.width())),
        fixture["width"].as_u64()
    );
    assert_eq!(
        Some(u64::from(sheet.notebook.height())),
        fixture["height"].as_u64()
    );

    let width = card.ink_width.expect("ink strokes");
    let expected = &reference["ink_body_width_px"];
    assert_law_reference(width.p10, &expected["p10"], "ink width p10");
    assert_law_reference(width.median, &expected["median"], "ink width median");
    assert_law_reference(width.p90, &expected["p90"], "ink width p90");
    assert_law_reference(width.ratio(), &expected["ratio"], "ink width p90 / p10");
    assert_count(width.n, &expected["n"], "ink width points");

    let tone = card.pencil_tone.expect("pencil strokes");
    let expected = &reference["pencil_ridge_tone"];
    assert_law_reference(tone.p10, &expected["p10"], "pencil tone p10");
    assert_law_reference(tone.median, &expected["median"], "pencil tone median");
    assert_law_reference(tone.p90, &expected["p90"], "pencil tone p90");
    assert_law_reference(tone.range(), &expected["range"], "pencil tone p90 - p10");
    assert_count(tone.n, &expected["n"], "pencil tone points");

    for (band, key) in [
        (card.pressure, "pressure_body_all"),
        (card.ink_pressure, "pressure_body_ink"),
        (card.pencil_pressure, "pressure_body_pencil"),
    ] {
        let band = band.expect(key);
        let expected = &reference[key];
        assert_reference(band.p10, &expected["p10"], key);
        assert_reference(band.p25, &expected["p25"], key);
        assert_reference(band.median, &expected["median"], key);
        assert_reference(band.p75, &expected["p75"], key);
        assert_reference(band.p90, &expected["p90"], key);
        if let Some(p99) = expected.get("p99") {
            assert_reference(band.p99, p99, key);
        }
        assert_count(band.n, &expected["n"], key);
    }

    assert_eq!(card.lines.len(), 3);
    for line in &card.lines {
        let key = format!("stroke_{}", line.stroke);
        let expected = &reference["turning_deg_per_100px"][&key];
        let turning = line.turning.expect("a line sample is long enough");
        assert_count(line.points, &expected["points"], &key);
        assert_reference(line.length, &expected["length_px"], &key);
        assert_reference(turning.absolute, &expected["absolute"], &key);
        assert_reference(turning.net, &expected["net"], &key);
        assert_reference(turning.tremor(), &expected["tremor"], &key);
    }

    let shiver = card.shiver.expect("ink strokes long enough");
    let expected = &reference["ink_width_shimmer_px"];
    assert_law_reference(shiver.rms, &expected["rms"], "width shiver rms");
    assert_law_reference(shiver.max, &expected["max"], "width shiver max");
    assert_count(shiver.n, &expected["n"], "width shiver points");

    let expected = &reference["hooks"];
    assert_count(card.hooks.judged, &expected["judged"], "hooks judged");
    assert_count(
        card.start_hooks().len(),
        &expected["with_start_hook"],
        "start hooks",
    );
    assert_count(
        card.end_hooks().len(),
        &expected["with_end_hook"],
        "end hooks",
    );
    let listed = expected["strokes"].as_array().expect("the hooks' strokes");
    assert_eq!(card.hooks.strokes.len(), listed.len());
    let strokes = pen_strokes(&sheet.notebook);
    let groups = sheet.groups.as_ref().expect("the sheet's groups");
    for ((stroke, hook), expected) in card.hooks.strokes.iter().zip(listed) {
        let what = format!("the hooks of stroke {stroke}");
        assert_count(*stroke, &expected["stroke"], &what);
        assert_eq!(
            Some(strokes[*stroke].brush.as_str()),
            expected["brush"].as_str()
        );
        assert_eq!(Some(groups[*stroke].as_str()), expected["group"].as_str());
        assert_count(hook.start_points, &expected["start_points"], &what);
        assert_count(hook.end_points, &expected["end_points"], &what);
        // A tip without a hook has a length of exactly 0 on both sides.
        for (px, key) in [(hook.start_px, "start_px"), (hook.end_px, "end_px")] {
            if expected[key].as_f64() == Some(0.0) {
                assert_eq!(px, 0.0, "{what}");
            } else {
                assert_reference(px, &expected[key], &what);
            }
        }
    }
}

// ------------------------------------------------------------------ drawn again, raw

/// Smoothing 0 stores the pen's samples raw. Where the minimum point distance is at its floor
/// (from a zoom of 8, where it is 0.05 canvas pixels, less than the 0.057 px between the
/// sheet's closest neighbours), a replay with the linear curve is therefore the identity:
/// every stroke comes back with every recorded point, bit for bit, and the drawing serializes
/// to the fixture's own bytes. The quantization changes nothing: the recorded values are
/// already on the grid the engine stores (the fixture is a drawing as the app saves it).
///
/// This is the raw mode's contract ("0 stores the pen's samples raw" in the README): the
/// stabilizer and the tip clean-up of the other modes do not touch it.
#[test]
fn smoothing_0_gives_back_every_recorded_point_where_the_spacing_allows_it() {
    let sheet = sheet();
    let closest = tracks(&sheet.notebook)
        .iter()
        .flat_map(|t| t.arc.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>())
        .fold(f64::INFINITY, f64::min);
    assert!(
        closest > f64::from(MIN_POINT_FLOOR),
        "two recorded neighbours are {closest} px apart"
    );
    let stored = drawn_again(&raw(FLOOR_ZOOM));
    // Today's engines aside (the pencil's 4, see `today`), the sheet itself, to the byte.
    assert_eq!(stored, recorded_today());
    let today = recorded_json_today();
    assert_eq!(
        today.matches("\"engine\": 4,").count(),
        33,
        "the pencil strokes"
    );
    assert_eq!(format::to_json(&stored), today);
}

/// At 100 % a replay at smoothing 0 keeps the recorded points except those the minimum point
/// distance drops (the sheet was drawn zoomed in a little, so some of its points are closer
/// than 0.4 px). Exactly:
///
/// - the stored points are a subsequence of the recorded ones, the first and the last
///   recorded point included, and nothing but the points changes;
/// - every stored point is a recorded point bit for bit (position, pressure, tilt), except
///   that the first point has the pressure of a recorded point that rested within the minimum
///   distance of it (while the pen rests on its first point, that point follows the press);
/// - a point is dropped only for being closer than the minimum distance to the last stored
///   point (exactly as far is not closer), so no recorded point is farther than that from the
///   stored path.
#[test]
fn smoothing_0_at_100_percent_drops_only_points_closer_than_the_minimum_distance() {
    let sheet = sheet();
    let min_step = f64::from(MIN_POINT_DISTANCE);
    let drawn = drawn_again(&raw(1.0));
    let (recorded, stored) = (pen_strokes(&sheet.notebook), pen_strokes(&drawn));
    assert_eq!(stored.len(), recorded.len());
    let (mut kept, mut shortened, mut pressed) = (0, 0, Vec::new());
    for (number, (input, output)) in recorded.iter().zip(&stored).enumerate() {
        let settings = |s: &Stroke| Stroke {
            points: Vec::new(),
            ..s.clone()
        };
        // Drawn today: the pencil's engine is 4 (`today`).
        assert_eq!(settings(output), settings(&today(input)), "stroke {number}");
        let (first_in, first_out) = (input.points[0], output.points[0]);
        assert_eq!(
            (first_out.x, first_out.y, first_out.tilt),
            (first_in.x, first_in.y, first_in.tilt),
            "stroke {number} starts where it was recorded"
        );
        assert_eq!(output.points.last(), input.points.last(), "stroke {number}");
        // The rest, in order, among the recorded points after the first.
        let mut rest = input.points[1..].iter();
        for p in &output.points[1..] {
            assert!(
                rest.any(|q| q == p),
                "stroke {number}: {p:?} is not a recorded point in order"
            );
        }
        if first_out.pressure != first_in.pressure {
            // The pressure of a recorded point that rested on the first.
            let resting = input.points[1..]
                .iter()
                .take_while(|q| {
                    f64::from(q.x - first_in.x).hypot(f64::from(q.y - first_in.y)) < min_step
                })
                .any(|q| q.pressure == first_out.pressure);
            assert!(resting, "stroke {number}: {first_out:?}");
            pressed.push(number);
        }
        kept += output.points.len();
        shortened += usize::from(output.points.len() < input.points.len());
    }
    // 114 of the 6,631 points go, from 15 strokes; three strokes leave with another pressure.
    assert_eq!((kept, shortened), (6517, 15));
    assert_eq!(pressed, [28, 45, 52]);
    // The comparison with the minimum distance is strict, and it is made in `f32`. Point 29 of
    // stroke 48 lies 0.32 and 0.24 px from point 28, the stored point before it: 0.4 px, which
    // in `f32` is the threshold itself. It is not closer, so it is stored.
    let (before, at) = (recorded[48].points[28], recorded[48].points[29]);
    assert_eq!((at.x - before.x).hypot(at.y - before.y), MIN_POINT_DISTANCE);
    assert!(stored[48].points.contains(&before) && stored[48].points.contains(&at));

    let shape = Shape::of_notebooks(&sheet.notebook, &drawn);
    assert_eq!(shape.stored_off_input().max, 0.0);
    assert!(
        shape.farthest_input().px < min_step,
        "{:?}",
        shape.farthest_input()
    );
    assert_eq!((shape.start_moved().px, shape.end_moved().px), (0.0, 0.0));
}

// ------------------------------------------------------------------ drawn again, at the defaults

/// Drawn again at the app's defaults (smoothing 20, the linear curve, 100 %), the strokes
/// stay within the stabilizer's bound of what was recorded, in both directions, and keep
/// their ends: what was recorded less the hooks the editor cut at the tips ([`cuts`]), which
/// are at most `hooks::REACH` long.
#[test]
fn the_default_stabilizer_keeps_every_stroke_within_its_bound_of_the_recorded_one() {
    let sheet = sheet();
    let replay = Replay::default();
    for brush in [BrushKind::Pencil, BrushKind::Ink] {
        assert_eq!(
            BrushSettings::default_for(brush).smoothing,
            replay.smoothing
        );
    }
    assert!(replay.curve.is_identity());
    let stored = drawn_again(&replay);
    let cut = cuts(&replay);
    let recorded = recorded_without_hooks(&replay);
    let (input_tracks, stored_tracks) = (tracks(&recorded), tracks(&stored));
    let shape = Shape::of(&input_tracks, &stored_tracks);
    // 18 strokes lose a hook at the start and 6 at the end, of 1 to 7 points, none longer than
    // the reach of 6 px (along the stroke as recorded).
    let numbers = |of: fn(&Cut) -> usize| -> Vec<usize> {
        (0..cut.len()).filter(|k| of(&cut[*k]) > 0).collect()
    };
    assert_eq!(
        (numbers(|c| c.start).len(), numbers(|c| c.end).len()),
        (18, 6)
    );
    assert!(cut.iter().all(|c| c.start <= 7 && c.end <= 7), "{cut:?}");
    for (number, (c, whole)) in cut.iter().zip(tracks(&sheet.notebook)).enumerate() {
        let (start, end) = (whole.arc[c.first], whole.length() - whole.arc[c.last]);
        let reach = f64::from(hooks::REACH);
        assert!(start <= reach && end <= reach, "stroke {number}: {c:?}");
    }

    // The farthest the stabilizer holds the stroke from the pen, canvas pixels: the jitter
    // filter's leash (`feel::Smoother`), and then the farthest the averaging moves a point
    // (`steady::Averaging::limit`); and half a diagonal of the grid the stored points are
    // rounded to.
    assert!(!replay.classic_smoothing);
    let jitter = Smoother::new(replay.smoothing, replay.zoom);
    let averaging = Averaging::for_smoothing(replay.smoothing).expect("the default smoothing");
    assert_eq!(
        (jitter.leash(), jitter.string(), averaging.limit()),
        (0.75, 0.0, 1.2)
    );
    let bound = f64::from((jitter.leash() + averaging.limit()) / replay.zoom);
    let grid = 10f64.powi(-i32::try_from(COORD_DECIMALS).unwrap());
    let rounding = 0.5 * grid * SQRT_2 + 1e-6;
    // Every stored point is a steadied sample (or the pen's last position), and near the path
    // as recorded, hooks and all (a cut takes stored points away).
    let strayed = Shape::of(&tracks(&sheet.notebook), &stored_tracks).farthest_stored();
    assert!(strayed.px <= bound + rounding, "{strayed:?}");
    // A sample is steadied, then stored or left out within the minimum point distance of the
    // last stored point.
    let missed = shape.farthest_input();
    let spacing = f64::from(MIN_POINT_DISTANCE / replay.zoom);
    assert!(missed.px <= bound + spacing + rounding, "{missed:?}");
    // The stroke starts on the pen's first sample and is finished to its last; where a hook
    // was cut, on the jitter filter's point of the sample it was cut at (within the leash).
    for (number, (c, s)) in cut.iter().zip(&shape.strokes).enumerate() {
        let leash = f64::from(jitter.leash() / replay.zoom) + rounding;
        let at_start = if c.start == 0 { 0.0 } else { leash };
        let at_end = if c.end == 0 {
            f64::from(MIN_POINT_FLOOR)
        } else {
            leash
        };
        assert!(s.start_moved <= at_start, "stroke {number}: {s:?}");
        assert!(s.end_moved <= at_end, "stroke {number}: {s:?}");
    }
    // A stroke gains at most the pen's last position after its last steadied sample, and no
    // shape shrinks or grows by more than the bound allows on each side (letters keep their
    // size; a hook cut takes its own samples away).
    for (number, (s, (input, output))) in shape
        .strokes
        .iter()
        .zip(input_tracks.iter().zip(&stored_tracks))
        .enumerate()
    {
        assert!(s.stored_points <= s.input_points + 1, "stroke {number}");
        let ((iw, ih), (ow, oh)) = (input.extent(), output.extent());
        for (recorded, drawn) in [(iw, ow), (ih, oh)] {
            assert!(
                drawn <= recorded + 2.0 * (bound + rounding)
                    && drawn >= recorded - 2.0 * (bound + spacing + rounding),
                "stroke {number}: a side of {recorded} px became {drawn} px"
            );
        }
    }
    let points = |of: fn(&StrokeShape) -> usize| shape.strokes.iter().map(of).sum::<usize>();
    assert!(points(|s| s.stored_points) < points(|s| s.input_points));

    // Letters keep their size; see `BOX_CHANGE_AT_DEFAULTS`.
    for (side, ratios) in [
        ("width", shape.width_ratios()),
        ("height", shape.height_ratios()),
    ] {
        let (least, most) = ratios.expect("boxes of at least 8 px");
        assert!(
            least >= 1.0 - BOX_CHANGE_AT_DEFAULTS && most <= 1.0 + BOX_CHANGE_AT_DEFAULTS,
            "a box's {side} became {least} to {most} of the recorded one"
        );
    }
}

/// What drawing the sheet again at the defaults does to the faults the scorecard exists for:
/// a slow line's tremor, the ink pen's width shiver and the backward hooks at the tips. The
/// averaging stabilizer takes four tenths of a slow line's tremor and a third of the width
/// shiver out and keeps the zigzag the hand meant, and the hooks are cut.
#[test]
fn the_tremor_shiver_and_hooks_left_at_the_defaults_stay_within_their_bounds() {
    let sheet = sheet();
    let lines = sheet.lines();
    let input = Scorecard::of_notebook(&sheet.notebook, &lines);
    let stored = Scorecard::of_notebook(&drawn_again(&Replay::default()), &lines);
    let jitter =
        Scorecard::of_notebook(&drawn_again(&classic(Replay::default().smoothing)), &lines);

    // The tremor falls; see `TREMOR_KEPT_AT_DEFAULTS`.
    assert_eq!(
        TREMOR_KEPT_AT_DEFAULTS.map(|(stroke, _)| stroke),
        [26, 27, 28],
        "a bound for each line sample"
    );
    assert_eq!(lines, [26, 27, 28]);
    for (stroke, kept) in TREMOR_KEPT_AT_DEFAULTS {
        let turning = |card: &Scorecard| {
            card.line(stroke)
                .and_then(|line| line.turning)
                .expect("a line sample is long enough")
        };
        let (before, after) = (turning(&input), turning(&stored));
        assert!(
            after.tremor() <= kept * before.tremor(),
            "stroke {stroke}: a tremor of {} became {}",
            before.tremor(),
            after.tremor()
        );
        // The jitter filter alone (classic smoothing at this smoothing) leaves more: 730°,
        // 295° and 83°.
        assert!(
            turning(&jitter).tremor() > after.tremor(),
            "stroke {stroke}: {} with the jitter filter alone, {} with the averaging",
            turning(&jitter).tremor(),
            after.tremor()
        );
        if stroke == 26 {
            // The squiggle's zigzag is the drawing: it stays.
            assert!(
                after.absolute >= SQUIGGLE_TURNING_KEPT * before.absolute,
                "the squiggle's turning of {} became {}",
                before.absolute,
                after.absolute
            );
        }
    }

    // The shiver falls; see `SHIVER_RMS_KEPT_AT_DEFAULTS`.
    let (before, after) = (
        input.shiver.expect("ink strokes long enough"),
        stored.shiver.expect("the ink strokes drawn again"),
    );
    assert!(
        after.rms <= SHIVER_RMS_KEPT_AT_DEFAULTS * before.rms
            && after.max <= SHIVER_LARGEST_KEPT_AT_DEFAULTS * before.max,
        "a shiver of {before:?} became {after:?}"
    );
    // Classic smoothing steadies no pressure: all of it stays (0.0655 px rms, 0.670 px at
    // most).
    let kept = jitter.shiver.expect("the ink strokes drawn again");
    assert!(
        kept.rms > 0.95 * before.rms && kept.max > 0.95 * before.max,
        "a shiver of {before:?} became {kept:?} with classic smoothing"
    );

    // The hooks go. The sheet as recorded has 20 strokes that start with a backward hook and
    // 8 that end with one; drawn again, classic smoothing, which cuts none, leaves 18 and 6
    // of them (its jitter filter takes two of each under the measure's 0.3 px). The editor
    // cuts 18 start hooks and 6 end hooks (`the_default_stabilizer_keeps_...`), on the raw
    // points: the measure, on the stored points, finds hooks left on 2 strokes, which is the
    // most the design allows. Each of them carried a second, smaller hook behind the one cut:
    // stroke 9 a 1.6 px one behind a 3.3 px one, stroke 13 a 1.9 px one behind a 5.0 px one
    // (both by the measure on classic smoothing's points).
    assert_eq!(
        (input.start_hooks().len(), input.end_hooks().len()),
        (20, 8)
    );
    assert_eq!(stored.hooks.judged, input.hooks.judged);
    assert_eq!(stored.start_hooks(), [9, 13]);
    assert_eq!(stored.end_hooks(), [0usize; 0]);
    let jittered = (jitter.start_hooks().len(), jitter.end_hooks().len());
    assert_eq!(jittered, (18, 6));
    // The same for every brush: the reach is the hand's, not the brush's. The sheet drawn as
    // a 24 px marker stores the very points the pens store, and so the same hooks.
    let marker = {
        let mut marker = sheet.notebook.clone();
        for s in marker
            .pages
            .iter_mut()
            .flat_map(|page| &mut page.drawing.layers)
            .flat_map(|layer| &mut layer.strokes)
        {
            s.brush = BrushKind::Marker;
            s.size = 24.0;
            s.dynamics = Some(Dynamics {
                engine: Engine::current(BrushKind::Marker),
                ..Dynamics::default_for(BrushKind::Marker)
            });
        }
        Replay::default()
            .run(&marker)
            .expect("the editor takes every stroke")
    };
    for (number, (m, p)) in pen_strokes(&marker)
        .iter()
        .zip(pen_strokes(&drawn_again(&Replay::default())))
        .enumerate()
    {
        assert_eq!((m.brush, m.size), (BrushKind::Marker, 24.0));
        assert_eq!(m.points, p.points, "stroke {number}");
    }
}

/// Lifting the pen changes nothing but an end hook: drawn again at the defaults (as
/// `Replay` draws, a sample every 5 ms at 100 %), every stroke of the sheet without one is
/// committed as the live tail showed it, to the stroke and to the pixel; the 6 with one are
/// committed as shown without the hook's last points, which lie within the reach of the
/// stroke's end. And the same when every stroke is drawn as a 24 px marker.
#[test]
fn lifting_the_pen_changes_a_recorded_stroke_only_by_its_end_hook() {
    let sheet = sheet();
    let replay = Replay::default();
    let cut = cuts(&replay);
    let hooked: Vec<usize> = (0..cut.len()).filter(|k| cut[*k].end > 0).collect();
    assert_eq!(hooked, [35, 41, 50, 57, 58, 62]);
    let (width, height) = (sheet.notebook.width(), sheet.notebook.height());
    let canvas = (dim(width), dim(height));
    for marker in [false, true] {
        let mut editor = Editor::new(Notebook::new(width, height), canvas);
        editor.view = ViewTransform {
            zoom: replay.zoom,
            rotation: 0.0,
            pan: (0.0, 0.0),
            canvas,
            view: canvas,
        };
        let t0 = Instant::now();
        for (number, recorded) in pen_strokes(&sheet.notebook).iter().enumerate() {
            let what = format!("stroke {number}, as a marker: {marker}");
            let (brush, size, dynamics) = if marker {
                (
                    BrushKind::Marker,
                    24.0,
                    Dynamics::default_for(BrushKind::Marker),
                )
            } else {
                (recorded.brush, recorded.size, recorded.dynamics())
            };
            editor.set_tool(Tool::Brush(brush));
            let mut presets = editor.brush_presets();
            presets[brush.index()] = BrushSettings {
                size,
                opacity: recorded.opacity,
                smoothing: replay.smoothing,
                dynamics,
                taper: dynamics.taper,
                classic_smoothing: false,
            };
            editor.set_brush_presets(presets);
            editor.set_rgb(recorded.color);
            let start = t0 + Duration::from_secs(u64::try_from(number).unwrap());
            for (i, p) in recorded.points.iter().enumerate() {
                let pen = PenSample {
                    pressure: p.pressure,
                    tilt: p.tilt,
                };
                let at = start + replay.interval * u32::try_from(i).unwrap();
                if i == 0 {
                    editor.begin_stroke((p.x, p.y), pen, at).unwrap();
                } else {
                    editor.extend_stroke((p.x, p.y), pen, at);
                }
            }
            let shown = editor.cache().live_strokes().to_vec();
            let frame = editor.cache().active_pixels().unwrap().clone();
            editor.end_stroke();
            let committed = editor.drawing().layers[0].strokes[number].clone();
            let shown = &shown[0];
            if !hooked.contains(&number) {
                assert_eq!(*shown, committed, "{what}");
                assert_eq!(
                    frame.data(),
                    editor.cache().active_pixels().unwrap().data(),
                    "{what}: lifting the pen changed the picture"
                );
                continue;
            }
            let kept = committed.points.len();
            assert!(kept < shown.points.len(), "{what}");
            assert_eq!(committed.points[..], shown.points[..kept], "{what}");
            let arc = Track::of(shown).arc;
            let hook = arc[arc.len() - 1] - arc[kept - 1];
            assert!(
                hook <= f64::from(hooks::REACH),
                "{what}: a hook of {hook} px"
            );
        }
    }
}

// ------------------------------------------------------------------ the two stabilizers

/// The `[x, y, pressure, ...]` rows of one stroke of a fixture file.
fn rows(stroke: &Value) -> Vec<[f64; 3]> {
    stroke["points"]
        .as_array()
        .expect("a stroke's points")
        .iter()
        .map(|p| {
            let at = |k: usize| p[k].as_f64().expect("a number");
            [at(0), at(1), at(2)]
        })
        .collect()
}

/// The averaging stabilizer's rule was written and tuned as a prototype on this sheet
/// (`steady.py` beside it). The Rust rule gives the prototype's output for every recorded
/// stroke, taken as the raw points, at the default smoothing and 100 %: every point within a
/// grid step, with the tilt as it was.
#[test]
fn the_averaging_rule_gives_the_prototypes_output_on_the_recorded_strokes() {
    let reference = fixture_json("steady-reference.json");
    let params = &reference["params"];
    let rule = Averaging::for_smoothing(Replay::default().smoothing).expect("the default");
    // The prototype ran with the lengths of the default smoothing.
    for (key, value) in [
        ("W", rule.window()),
        ("eps", rule.limit()),
        ("c_r", rule.curve_share()),
        ("WP", rule.pressure_window()),
        ("h_min", steady::MIN_WINDOW),
        ("cusp_base", steady::CUSP_BASE),
    ] {
        assert_within(1e-6, f64::from(value), &params[key], key);
    }
    assert_count(steady::NARROWINGS, &params["iters"], "iters");
    assert_eq!(params["cusp_turn"].as_f64(), Some(60.0));

    let strokes = pen_strokes(&sheet().notebook);
    let expected = reference["strokes"].as_array().expect("the strokes");
    assert_eq!(expected.len(), strokes.len());
    let (mut moved, mut pressed, mut changed, mut off_grid) = (0.0f64, 0.0f64, 0, 0);
    let (mut least_box, mut sides) = (f64::INFINITY, 0);
    for (number, (raw, want)) in strokes.iter().zip(expected).enumerate() {
        assert_count(
            number,
            &want["index"],
            "the strokes are in the sheet's order",
        );
        let got = steady::steady(&raw.points, 1.0, rule);
        let want = rows(want);
        assert_eq!(got.len(), want.len(), "stroke {number}");
        for (k, ((g, w), r)) in got.iter().zip(&want).zip(&raw.points).enumerate() {
            let position = (f64::from(g.x) - w[0])
                .abs()
                .max((f64::from(g.y) - w[1]).abs());
            let pressure = (f64::from(g.pressure) - w[2]).abs();
            assert!(
                position <= RULE_TOLERANCE.0 && pressure <= RULE_TOLERANCE.1,
                "stroke {number}, point {k}: {g:?} here, {w:?} in the prototype's output"
            );
            assert_eq!(g.tilt, r.tilt, "stroke {number}, point {k}");
            off_grid += usize::from(position > 0.0005 || pressure > 0.0005);
            moved = moved.max(f64::from(g.x - r.x).hypot(f64::from(g.y - r.y)));
            pressed = pressed.max(f64::from((g.pressure - r.pressure).abs()));
            changed += usize::from((g.x, g.y) != (r.x, r.y));
        }
        // The two ends of every stroke stay exactly in place.
        assert_eq!(got.first(), raw.points.first(), "stroke {number}");
        assert_eq!(got.last(), raw.points.last(), "stroke {number}");
        // How much of its size each stroke keeps (its sides of more than 6 px).
        let side = |points: &[StrokePoint], of: fn(&StrokePoint) -> f32| {
            let (lo, hi) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                (lo.min(of(p)), hi.max(of(p)))
            });
            f64::from(hi - lo)
        };
        for of in [|p: &StrokePoint| p.x, |p: &StrokePoint| p.y] {
            let (before, after) = (side(&raw.points, of), side(&got, of));
            if before > 6.0 {
                least_box = least_box.min(after / before);
                sides += 1;
            }
        }
    }
    // Nearly every point agrees to the last stored digit: 13 of the 6,631 are one grid step
    // off.
    assert!(off_grid <= 20, "{off_grid} points beside the grid");
    // What the prototype reported of its own output: no point moves more than 0.63 px, no
    // pressure changes by more than 0.114, and no stroke loses more than half a percent of
    // its width or height.
    let summary = &reference["summary"];
    assert!(changed > 4000, "{changed} points moved");
    assert!(
        (moved - summary["largest_move_px"].as_f64().unwrap()).abs() < 0.01,
        "{moved}"
    );
    assert!(
        (pressed - summary["largest_pressure_change"].as_f64().unwrap()).abs() < 0.001,
        "{pressed}"
    );
    assert!(moved < f64::from(rule.limit()));
    assert!(
        sides > 100 && least_box > 0.994,
        "{least_box} of {sides} sides"
    );
    assert!(
        (least_box - summary["smallest_bbox_ratio"].as_f64().unwrap()).abs() < 0.002,
        "{least_box}"
    );
}

/// With "Classic smoothing" a brush draws as the engine drew before the averaging stabilizer,
/// bit for bit: the sheet drawn again at a smoothing of 0, 20, 60 and 100 is what that engine
/// stored for the same input (`classic-smoothing-*.json`: the positions, the pressures and the
/// tilt; the files give strokes 24 and 25, which have no tilt, a tilt of 0).
#[test]
fn classic_smoothing_stores_what_the_engine_stored_before_the_averaging_stabilizer() {
    let recorded = pen_strokes(&sheet().notebook);
    let untilted: Vec<usize> = recorded
        .iter()
        .enumerate()
        .filter(|(_, s)| s.points.iter().all(|p| p.tilt.is_none()))
        .map(|(number, _)| number)
        .collect();
    assert_eq!(untilted, [24, 25]);
    for (file, smoothing, points) in [
        ("classic-smoothing-000.json", 0.0, 6517),
        ("classic-smoothing-020.json", 0.2, 6493),
        ("classic-smoothing-060.json", 0.6, 5610),
        ("classic-smoothing-100.json", 1.0, 4106),
    ] {
        let golden = fixture_json(file);
        assert_within(1e-6, f64::from(smoothing), &golden["smoothing"], file);
        let golden = golden["strokes"].as_array().expect("the strokes");
        let drawn = drawn_again(&classic(smoothing));
        let stored = pen_strokes(&drawn);
        assert_eq!((stored.len(), golden.len()), (65, 65), "{file}");
        let mut total = 0;
        for (number, (stroke, want)) in stored.iter().zip(golden).enumerate() {
            let what = format!("{file}, stroke {number}");
            assert_eq!(
                Some(stroke.brush.as_str()),
                want["brush"].as_str(),
                "{what}"
            );
            assert_within(1e-9, f64::from(stroke.size), &want["size"], &what);
            assert_within(1e-9, f64::from(stroke.opacity), &want["opacity"], &what);
            // Drawn today: the pencil's engine is 4 (`today`).
            assert_eq!(stroke.dynamics, today(recorded[number]).dynamics, "{what}");
            let want = want["points"].as_array().expect("a stroke's points");
            assert_eq!(stroke.points.len(), want.len(), "{what}");
            for (k, (p, w)) in stroke.points.iter().zip(want).enumerate() {
                // A stored value is the `f32` of its decimals, as the file's reader gives it.
                #[expect(clippy::cast_possible_truncation, reason = "stored decimals")]
                let w: Vec<f32> = (0..5)
                    .map(|c| w[c].as_f64().expect("a number") as f32)
                    .collect();
                assert_eq!([p.x, p.y, p.pressure], w[..3], "{what}, point {k}");
                // The tilt as the pen gave it, and none where the recorded stroke has none.
                let tilt = if untilted.contains(&number) {
                    assert_eq!(p.tilt, None, "{what}, point {k}");
                    (0.0, 0.0)
                } else {
                    p.tilt
                        .unwrap_or_else(|| panic!("{what}, point {k}: no tilt"))
                };
                assert_eq!([tilt.0, tilt.1], w[3..], "{what}, point {k}");
            }
            total += stroke.points.len();
        }
        assert_eq!(total, points, "{file}");
    }
    // At a smoothing of 0 the switch changes nothing: both store the pen's samples raw.
    assert_eq!(drawn_again(&classic(0.0)), drawn_again(&raw(1.0)));
}

/// The averaging stabilizer in the engine is its rule and nothing else: fed sample by sample,
/// with points settling behind the pen, it stores for every stroke of the sheet exactly the
/// rule of the points classic smoothing stores, less the hooks the editor cuts, at every
/// smoothing (the two follow the pen alike: the jitter filter, and above 20 the pulled string;
/// from 20 on the rule has the default's lengths). The start's hook is cut before the
/// averaging, the end's after it: the stored stroke is the rule of the points from the
/// start's cut on, without the end's hook points. And the averaging leaves every stroke its
/// size.
#[test]
fn the_engine_stores_the_averaging_rule_of_what_classic_smoothing_stores() {
    for (smoothing, starts, ends) in [
        (0.1, 19, 6),
        (Replay::default().smoothing, 18, 6),
        (0.6, 3, 1),
        (1.0, 0, 1),
    ] {
        let replay = Replay {
            smoothing,
            ..Replay::default()
        };
        let rule = Averaging::for_smoothing(smoothing).expect("a smoothing with a window");
        let (pens, steadied) = (drawn_again(&classic(smoothing)), drawn_again(&replay));
        let cut = cuts(&replay);
        let mut left = Vec::new();
        for (number, ((pen, stored), c)) in pen_strokes(&pens)
            .iter()
            .zip(pen_strokes(&steadied))
            .zip(&cut)
            .enumerate()
        {
            let whole = steady::steady(&pen.points[c.start..], replay.zoom, rule);
            assert_eq!(
                whole[..whole.len() - c.end],
                stored.points,
                "smoothing {smoothing}, stroke {number}"
            );
            if pen.points == stored.points {
                left.push((number, pen.points.len()));
            }
        }
        let count = |of: fn(&Cut) -> usize| cut.iter().filter(|c| of(c) > 0).count();
        assert_eq!(
            (count(|c| c.start), count(|c| c.end)),
            (starts, ends),
            "smoothing {smoothing}"
        );
        // And that is not what classic smoothing stores: every stroke is steadied, but at 100
        // five that the string leaves with 2 to 5 points, too few for a fit. (Above 20 the
        // string takes in most skids before the rule sees them, and the start's time limit
        // turns away the others, as the string reaches a point well after the pen did; it
        // rests at the end until the pen lifts, so an end hook it leaves is cut: one at 60
        // and at 100.)
        if smoothing < 1.0 {
            assert_eq!(left, [], "smoothing {smoothing}");
        } else {
            assert_eq!(left.len(), 5, "{left:?}");
            assert!(left.iter().all(|(_, points)| *points <= 5), "{left:?}");
        }
    }

    // What the averaging does at the defaults, point by point (the README's numbers): of the
    // 6,423 points classic smoothing stores that the hooks leave (of 6,493) it moves 3,965,
    // by 0.41 px at most, and changes the pressure of 4,122, by 0.116 at most.
    let (pens, steadied) = (
        classic_without_hooks(&Replay::default()),
        drawn_again(&Replay::default()),
    );
    let (mut points, mut moved, mut pressed) = (0, 0, 0);
    let (mut farthest, mut most) = (0.0f64, 0.0f64);
    for (pen, stored) in pen_strokes(&pens).iter().zip(pen_strokes(&steadied)) {
        for (p, q) in pen.points.iter().zip(&stored.points) {
            points += 1;
            moved += usize::from((p.x, p.y) != (q.x, q.y));
            pressed += usize::from(p.pressure != q.pressure);
            farthest = farthest.max(f64::from(q.x - p.x).hypot(f64::from(q.y - p.y)));
            most = most.max(f64::from((q.pressure - p.pressure).abs()));
        }
    }
    assert_eq!((points, moved, pressed), (6423, 3965, 4122));
    assert!((farthest - 0.41).abs() < 0.005, "{farthest}");
    assert!((most - 0.116).abs() < 0.0005, "{most}");

    // The size of every stroke: against classic smoothing's (less the hooks), no side of a
    // bounding box of at least 8 px loses or gains a hundredth (the one that loses most keeps
    // 0.9989 of its length, the one that gains most has 1.0041 of it: a fit rounds the top of
    // an arc a little higher than its points).
    let shape = Shape::of_notebooks(&pens, &steadied);
    for (side, ratios) in [
        ("width", shape.width_ratios()),
        ("height", shape.height_ratios()),
    ] {
        let (least, most) = ratios.expect("boxes of at least 8 px");
        assert!(
            least >= 1.0 - BOX_SHRUNK_BY_AVERAGING && most <= 1.0 + BOX_SHRUNK_BY_AVERAGING,
            "the averaging made a box's {side} {least} to {most} of classic smoothing's"
        );
    }
    // Both ends of every stroke stay where the pen put them (a hook's cut end too, on the
    // sheet: the point it is cut at is an anchor of the averaging, a sharp turn, in each of
    // the 6), and no point moves further than the averaging's limit.
    assert_eq!((shape.start_moved().px, shape.end_moved().px), (0.0, 0.0));
    let limit = f64::from(
        Averaging::for_smoothing(Replay::default().smoothing)
            .unwrap()
            .limit(),
    );
    assert!(
        shape.farthest_stored().px < limit,
        "{:?}",
        shape.farthest_stored()
    );
    // Against the recorded sheet, 20 of the sides come back longer, by 0.32 % at most.
    let recorded = Shape::of_notebooks(&sheet().notebook, &steadied);
    let longer: Vec<f64> = recorded
        .strokes
        .iter()
        .flat_map(|s| [s.width_ratio, s.height_ratio])
        .flatten()
        .filter(|ratio| *ratio > 1.0)
        .collect();
    assert_eq!(longer.len(), 20, "{longer:?}");
    assert!(longer.iter().all(|ratio| *ratio < 1.0033), "{longer:?}");
}

/// Above the default the pulled string comes first, as it always did, and the averaging
/// steadies what it gives with the default's lengths. Drawn again at 60 and 100, against
/// classic smoothing at the same smoothing (the engine before the averaging stabilizer: what
/// the goldens hold, see the test above): the slow lines keep no more tremor, the strokes keep
/// their size (`BOX_SHRUNK_BY_AVERAGING`) and both ends, the squiggle keeps most of the
/// turning the string leaves it (`SQUIGGLE_TURNING_KEPT_ABOVE_DEFAULT`), and every stored
/// point stays within the jitter filter's leash, the string and the averaging's limit of the
/// recorded path.
#[test]
fn above_the_default_the_averaging_steadies_what_the_string_gives() {
    let sheet = sheet();
    let lines = sheet.lines();
    let grid = 10f64.powi(-i32::try_from(COORD_DECIMALS).unwrap());
    let rounding = 0.5 * grid * SQRT_2 + 1e-6;
    for smoothing in [0.6, 1.0] {
        let replay = Replay {
            smoothing,
            ..Replay::default()
        };
        let (old, new) = (drawn_again(&classic(smoothing)), drawn_again(&replay));
        let (before, after) = (
            Scorecard::of_notebook(&old, &lines),
            Scorecard::of_notebook(&new, &lines),
        );
        // The string takes in most skids, and the start's time limit turns away most of the
        // others (the string reaches a point well after the pen did; by the measure 4 strokes
        // keep a start hook at 60, 3 at 100). At 60 the editor cuts 3 start hooks (strokes 13,
        // 20 and 30) and 1 end hook (stroke 31), at 100 1 end hook (stroke 51): the string
        // rests at the end until the pen lifts.
        let cut: Vec<(usize, Cut)> = cuts(&replay)
            .into_iter()
            .enumerate()
            .filter(|(_, c)| c.start + c.end > 0)
            .collect();
        let numbers: Vec<usize> = cut.iter().map(|(k, _)| *k).collect();
        let expected: &[usize] = if smoothing < 1.0 {
            &[13, 20, 30, 31]
        } else {
            &[51]
        };
        assert_eq!(numbers, expected, "smoothing {smoothing}");
        let ends: Vec<usize> = cut
            .iter()
            .filter(|(_, c)| c.end > 0)
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(ends, [if smoothing < 1.0 { 31 } else { 51 }], "{cut:?}");
        let turning = |card: &Scorecard, stroke: usize| {
            card.line(stroke)
                .and_then(|line| line.turning)
                .expect("a line sample is long enough")
        };
        // The slow outline and the light arc: 63° and 12° of tremor per 100 px at 60 (74°
        // and 17° with classic smoothing), 38° and 6.7° at 100 (40° and 7.5°).
        for stroke in [27, 28] {
            let (was, now) = (turning(&before, stroke), turning(&after, stroke));
            assert!(
                now.tremor() <= was.tremor(),
                "smoothing {smoothing}, stroke {stroke}: a tremor of {} with classic \
                 smoothing, {} with the averaging",
                was.tremor(),
                now.tremor()
            );
        }
        // The squiggle: 350° of turning at 60 (456° with classic smoothing), 266° at 100
        // (338°).
        let (was, now) = (turning(&before, 26), turning(&after, 26));
        assert!(
            now.absolute >= SQUIGGLE_TURNING_KEPT_ABOVE_DEFAULT * was.absolute,
            "smoothing {smoothing}: the squiggle's turning of {} with classic smoothing became \
             {}",
            was.absolute,
            now.absolute
        );
        // Every stroke keeps the size classic smoothing gives it (box sides 0.9989 to 1.0025
        // of it at 60, 0.9960 to 1.0069 at 100), and both its ends (less the hooks cut).
        let shape = Shape::of_notebooks(&classic_without_hooks(&replay), &new);
        for (side, ratios) in [
            ("width", shape.width_ratios()),
            ("height", shape.height_ratios()),
        ] {
            let (least, most) = ratios.expect("boxes of at least 8 px");
            assert!(
                least >= 1.0 - BOX_SHRUNK_BY_AVERAGING && most <= 1.0 + BOX_SHRUNK_BY_AVERAGING,
                "smoothing {smoothing}: the averaging made a box's {side} {least} to {most} of \
                 classic smoothing's"
            );
        }
        assert_eq!((shape.start_moved().px, shape.end_moved().px), (0.0, 0.0));
        let averaging = Averaging::for_smoothing(smoothing).expect("a window");
        assert!(
            shape.farthest_stored().px < f64::from(averaging.limit()),
            "{:?}",
            shape.farthest_stored()
        );
        // The farthest the stabilizer holds a point from the pen: the leash, the string (5.7
        // and 16 view pixels) and the averaging's limit. On the sheet the farthest stored
        // point is 4.09 px off the recorded path at 60 and 12.04 px at 100, as with classic
        // smoothing.
        let jitter = Smoother::new(smoothing, replay.zoom);
        let bound = f64::from((jitter.leash() + jitter.string() + averaging.limit()) / replay.zoom);
        let strayed = Shape::of(&tracks(&sheet.notebook), &tracks(&new)).farthest_stored();
        assert!(
            strayed.px <= bound + rounding,
            "smoothing {smoothing}: {strayed:?}, {bound} px at most"
        );
    }
}

// ------------------------------------------------------------------ the curve fitted to the sheet

/// The pressure curve "Fit to my hand" sets for the hand that drew the sheet.
fn fitted_curve() -> PressureCurve {
    PressureCurve::fitted(&measures::hand(&tracks(&sheet().notebook)), 0.0)
        .expect("the sheet has thousands of body pressures")
}

/// The sheet is the fit's test vector. Its hand presses hard: the median of its body
/// pressures is 0.706 and they reach full pressure, so the fit keeps the pen's whole range
/// and makes the curve firm enough to draw that median at half.
#[test]
fn the_curve_fitted_to_the_sheet_draws_its_usual_pressure_at_half() {
    let sheet = sheet();
    let hand = measures::hand(&tracks(&sheet.notebook));
    // The hand is counted on the body pressures the scorecard reports: its quantiles are the
    // reference's percentiles (to the `f32` a quantile is handed out in).
    let expected = &reference()["pressure_body_all"];
    assert_count(hand.len(), &expected["n"], "body pressures");
    for (q, key) in [
        (0.1, "p10"),
        (0.25, "p25"),
        (0.5, "median"),
        (0.75, "p75"),
        (0.9, "p90"),
        (0.99, "p99"),
    ] {
        let quantile = hand.quantile(q).expect("a hand with pressures");
        assert_within(1e-6, f64::from(quantile), &expected[key], key);
    }
    assert_eq!(hand.quantile(0.5), Some(0.706));
    assert_eq!(hand.quantile(0.995), Some(1.0));

    // Full pressure stays at the top of the pen's range, and the gamma is
    // ln 1/2 / ln 0.706 = 1.991, at the three decimals of firmness the settings keep.
    let fit = fitted_curve();
    assert_eq!((fit.firmness, fit.min, fit.top), (0.813, 0.0, 1.0));
    let gamma = 0.5f64.ln() / 0.706f64.ln();
    assert!(
        (f64::from(fit.gamma()) - gamma).abs() < 0.005,
        "{} for {gamma}",
        fit.gamma()
    );
    assert!((fit.apply(0.706) - 0.5).abs() < 0.002);
    assert!(!fit.is_identity());
    // The minimum width is not the fit's to change.
    let floored = PressureCurve::fitted(&hand, 0.25).unwrap();
    assert_eq!(
        (floored.firmness, floored.min, floored.top),
        (0.813, 0.25, 1.0)
    );

    // The app takes a stroke's body by its samples, not by its length (a pen's samples come
    // at an even rate, and it has no stored path yet). On the sheet's stored points that is
    // 4,586 pressures from the 64 strokes of at least 20 points, with the same median: the
    // same curve.
    let mut by_samples = HandPressures::new();
    let mut counted = 0;
    for stroke in pen_strokes(&sheet.notebook) {
        let pressures: Vec<f32> = stroke.points.iter().map(|p| p.pressure).collect();
        counted += usize::from(by_samples.add_stroke(&pressures) > 0);
    }
    assert_eq!((counted, by_samples.len()), (64, 4586));
    assert_eq!(by_samples.quantile(0.5), Some(0.706));
    assert_eq!(PressureCurve::fitted(&by_samples, 0.0), Some(fit));
}

/// Drawn again with the curve fitted to it, the sheet gets the line weight its hand could not
/// reach with the linear curve: the ink pen's heavy passages are clearly heavier than its
/// light ones, and the pencil's lines are no longer all one grey. The curve changes the
/// stored pressures and nothing else: it comes first, and the stabilizer steadies what it
/// gives.
#[test]
fn the_fitted_curve_gives_the_sheet_its_line_weight() {
    let sheet = sheet();
    let lines = sheet.lines();
    let fit = fitted_curve();
    let linear = drawn_again(&Replay::default());
    let fitted = drawn_again(&Replay {
        curve: fit,
        ..Replay::default()
    });
    let (before, after) = (
        Scorecard::of_notebook(&linear, &lines),
        Scorecard::of_notebook(&fitted, &lines),
    );

    // The ink pen's line weight: 1.36 with the linear curve, 1.78 with the fitted one.
    let weight = |card: &Scorecard| card.ink_width.expect("ink strokes").ratio();
    assert!(weight(&before) < 1.40, "{}", weight(&before));
    assert!(
        weight(&after) >= FITTED_INK_WEIGHT,
        "an ink line weight of {} became {}",
        weight(&before),
        weight(&after)
    );
    // The pencil's tone range: 0.039 with the linear curve, 0.137 with the fitted one.
    let tones = |card: &Scorecard| card.pencil_tone.expect("pencil strokes").range();
    assert!(tones(&before) < 0.045, "{}", tones(&before));
    assert!(
        tones(&after) >= FITTED_PENCIL_TONE_RANGE,
        "a pencil tone range of {} became {}",
        tones(&before),
        tones(&after)
    );
    // Where the two ends of each went (the README's numbers): the ink pen's light passages
    // thin out from 4.05 to 2.86 px while its heavy ones stay near full width (5.52 to
    // 5.09 px), and the pencil's light lines go from 0.506 to 0.400 of a ridge's darkness
    // while its firm ones stay at 0.536.
    let (width, tone) = (
        after.ink_width.expect("ink strokes"),
        after.pencil_tone.expect("pencil strokes"),
    );
    assert!(
        (width.p10 - 2.86).abs() < 0.02 && (width.p90 - 5.09).abs() < 0.05,
        "{width:?}"
    );
    assert!(
        (tone.p10 - 0.400).abs() < 0.005 && (tone.p90 - 0.536).abs() < 0.005,
        "{tone:?}"
    );
    // The usual pressure is drawn at half (the median of the stored body pressures).
    let median = after.pressure.expect("bodies").median;
    assert!((median - 0.5).abs() < 0.01, "{median}");

    // Nothing but the pressures: the same points at the same places.
    let (linear, fitted) = (pen_strokes(&linear), pen_strokes(&fitted));
    assert_eq!(linear.len(), fitted.len());
    for (number, (a, b)) in linear.iter().zip(&fitted).enumerate() {
        assert_eq!(a.points.len(), b.points.len(), "stroke {number}");
        for (p, q) in a.points.iter().zip(&b.points) {
            assert_eq!((p.x, p.y, p.tilt), (q.x, q.y, q.tilt), "stroke {number}");
        }
    }
    // The curve comes first: with classic smoothing, where nothing lies between the curve and
    // the stored pressure, each stored pressure is the curve applied to the pen's own (what
    // the linear curve stores), at the three decimals a stroke keeps.
    let pens_with = |curve: PressureCurve| {
        drawn_again(&Replay {
            curve,
            ..classic(Replay::default().smoothing)
        })
    };
    let (pens, curved) = (pens_with(PressureCurve::default()), pens_with(fit));
    let (pens, curved) = (pen_strokes(&pens), pen_strokes(&curved));
    for (number, (a, b)) in pens.iter().zip(&curved).enumerate() {
        assert_eq!(a.points.len(), b.points.len(), "stroke {number}");
        for (p, q) in a.points.iter().zip(&b.points) {
            assert_eq!((p.x, p.y, p.tilt), (q.x, q.y, q.tilt), "stroke {number}");
            let after = StrokePoint::new(p.x, p.y, fit.apply(p.pressure)).quantized();
            assert_eq!(q.pressure, after.pressure, "stroke {number}: {p:?}");
        }
    }
    // Then the stabilizer: the averaging one stores its rule of those curved points (less the
    // hooks), so a stored pressure is the curved pressures of its neighbourhood, steadied (the
    // curve of a steadied pressure would be another number: the curve is not a straight line).
    let rule = Averaging::for_smoothing(Replay::default().smoothing).expect("the default");
    let cut = cuts(&Replay {
        curve: fit,
        ..Replay::default()
    });
    let mut steadied = 0;
    for (number, ((curved, stored), c)) in curved.iter().zip(&fitted).zip(&cut).enumerate() {
        let whole = steady::steady(&curved.points[c.start..], Replay::default().zoom, rule);
        assert_eq!(
            whole[..whole.len() - c.end],
            stored.points,
            "stroke {number}"
        );
        steadied += curved.points[c.start..]
            .iter()
            .zip(&stored.points)
            .filter(|(p, q)| p.pressure != q.pressure)
            .count();
    }
    assert!(steadied > 3000, "{steadied} pressures steadied");
    // The stabilizer's work is the same with either curve: the averaging reads positions
    // only. Hook removal reads pressures too (a hook's pressure is still rising), and on the
    // sheet the fitted curve, which keeps their order, cuts the same hooks as the linear one.
    assert_eq!(cut, cuts(&Replay::default()));
    assert_eq!(
        (after.points, after.hooks.judged, after.start_hooks()),
        (before.points, before.hooks.judged, before.start_hooks())
    );
}

// ------------------------------------------------------------------ the replay and the text

fn stroke(brush: BrushKind, dynamics: Dynamics, points: &[(f32, f32, f32)]) -> Stroke {
    let defaults = BrushSettings::default_for(brush);
    let mut stroke = Stroke {
        brush,
        color: Rgb8::new(40, 90, 200),
        size: defaults.size,
        opacity: defaults.opacity,
        points: points
            .iter()
            .map(|(x, y, p)| StrokePoint::new(*x, *y, *p))
            .collect(),
        fill: None,
        dynamics: Some(dynamics),
    };
    stroke.quantize();
    stroke
}

#[test]
fn a_replay_keeps_pages_layers_and_fills_and_gives_each_stroke_its_own_brush() {
    let line = |y: f32| [(10.0, y, 0.3), (14.5, y + 2.25, 0.6), (30.0, y, 0.9)];
    let current = |brush| Dynamics {
        taper: brush == BrushKind::Ink,
        ..Dynamics::default_for(brush)
    };
    let mut first = Drawing::new(64, 48);
    first.layers[0].strokes = BrushKind::ALL
        .iter()
        .enumerate()
        .map(|(i, brush)| stroke(*brush, current(*brush), &line(8.0 + 6.0 * i as f32)))
        .collect();
    // A fill and a stroke without a point are not pen strokes: they stay as they are.
    let fill = Stroke::fill(
        FillRegion::from_mask((2, 2), (2, 1), [true, true]),
        Rgb8::new(200, 30, 30),
        0.5,
    );
    first.layers[0].strokes.insert(2, fill);
    first.layers[0]
        .strokes
        .push(stroke(BrushKind::Ink, current(BrushKind::Ink), &[]));
    // A hidden, locked layer keeps its strokes too: the replay draws on a page of its own.
    let mut hidden = Layer::new("Hidden");
    hidden.visible = false;
    hidden.locked = true;
    hidden.strokes = vec![stroke(
        BrushKind::Pencil,
        Dynamics {
            pressure: PressureDrives::Opacity,
            tilt: true,
            ..current(BrushKind::Pencil)
        },
        &line(40.0),
    )];
    first.layers.push(hidden);
    let mut second = Drawing::new(64, 48);
    second.layers[0].strokes = vec![stroke(
        BrushKind::Marker,
        current(BrushKind::Marker),
        &line(20.0),
    )];
    let mut notebook = Notebook::from_drawing(first);
    notebook.pages.push(Page {
        id: PageId(2),
        name: "Page 2".to_owned(),
        drawing: second,
    });

    let stored = raw(FLOOR_ZOOM).run(&notebook).unwrap();
    assert_eq!(stored, notebook);
    assert_eq!(pen_strokes(&stored).len(), 7);

    // A stroke of an older engine is drawn again with the current one: its points and what
    // its pressure drives stay, its laws are today's.
    let mut old = notebook.clone();
    old.pages[1].drawing.layers[0].strokes[0].dynamics = None;
    let again = raw(FLOOR_ZOOM).run(&old).unwrap();
    let (classic, again) = (
        &old.pages[1].drawing.layers[0].strokes[0],
        &again.pages[1].drawing.layers[0].strokes[0],
    );
    assert_eq!(again.points, classic.points);
    assert_eq!(
        again.dynamics,
        Some(Dynamics {
            engine: Engine::current(BrushKind::Marker),
            ..Dynamics::classic(BrushKind::Marker)
        })
    );
}

#[test]
fn the_scorecard_prints_the_input_beside_what_the_engine_stored() {
    let sheet = sheet();
    let lines = sheet.lines();
    let stored = drawn_again(&raw(1.0));
    let text = report::text(
        &Scorecard::of_notebook(&sheet.notebook, &lines),
        &Scorecard::of_notebook(&stored, &lines),
        &Shape::of_notebooks(&sheet.notebook, &stored),
    );
    // Each line with its runs of spaces as one.
    let rows: Vec<String> = text
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    for expected in [
        "input stored",
        "strokes 65 65",
        "points 6631 6517",
        "ink pen body width, px p10 3.974 4.096",
        "pencil ridge tone p10 0.5059 0.5059",
        "body pressure, every brush p10 0.549 0.553",
        "line sample, stroke 27 points 530 482",
        "of it tremor 368.3 364.2",
        "ink pen width shiver, px rms 0.0658 0.0621",
        "backward hooks strokes judged 65 65",
        "with one at the start 20 20",
        "with one at the end 8 8",
        "start hooks, input: strokes 6 9 13 14 22 23 27 31 34 39 40 45 49 50 55 57 60 62 63 64",
        "end hooks, stored: strokes 35 41 50 57 58 61 62 63",
        "the stored strokes against the input",
        "stored points off the input path, px largest 0.000 (stroke 0), rms 0.000",
        "input points off the stored path, px largest 0.198 (stroke 26), rms 0.006",
        "bounding box width, stored / input 1.000 to 1.000 (boxes at least 8 px wide)",
        "start moved, px largest 0.000 (stroke 0)",
    ] {
        assert!(
            rows.iter().any(|row| row == expected),
            "no line reads {expected:?} in:\n{text}"
        );
    }
    assert!(
        text.lines().all(|l| l == l.trim_end()),
        "no trailing spaces"
    );

    // The heading names the settings as the app shows them.
    assert_eq!(
        Replay::default().describe(),
        "smoothing 20, pressure curve linear (firmness 0.5, minimum 0), zoom 1, 5 ms between \
         samples"
    );
    let firm = Replay {
        smoothing: 0.35,
        curve: PressureCurve::new(1.0, 0.1),
        zoom: 2.0,
        ..Replay::default()
    };
    assert_eq!(
        firm.describe(),
        "smoothing 35, pressure curve gamma 3 (firmness 1, minimum 0.1), zoom 2, 5 ms between \
         samples"
    );
    // Classic smoothing is named: the default stabilizer is not.
    assert_eq!(
        classic(0.6).describe(),
        "smoothing 60 with classic smoothing, pressure curve linear (firmness 0.5, minimum 0), \
         zoom 1, 5 ms between samples"
    );
    // A top below the pen's whole range is named; a curve that only has that is not linear.
    let light = Replay {
        curve: PressureCurve::default().with_top(0.628),
        ..Replay::default()
    };
    assert_eq!(
        light.describe(),
        "smoothing 20, pressure curve gamma 1 (firmness 0.5, minimum 0, full pressure at \
         0.628), zoom 1, 5 ms between samples"
    );
    let fitted = Replay {
        curve: fitted_curve(),
        ..Replay::default()
    };
    assert_eq!(
        fitted.describe(),
        "smoothing 20, pressure curve gamma 1.989 (firmness 0.813, minimum 0), zoom 1, 5 ms \
         between samples"
    );
}

// ------------------------------------------------------------------ the measures on known shapes

fn ink(points: &[(f32, f32, f32)]) -> Track {
    Track::of(&stroke(
        BrushKind::Ink,
        Dynamics::default_for(BrushKind::Ink),
        points,
    ))
}

#[test]
fn percentiles_are_linear_between_the_two_nearest_ranks() {
    let values = [1.0, 2.0, 3.0, 4.0];
    let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
    assert!(close(measures::percentile(&values, 50.0), 2.5));
    assert!(close(measures::percentile(&values, 10.0), 1.3));
    assert!(close(measures::percentile(&values, 90.0), 3.7));
    assert_eq!(measures::percentile(&values, 0.0), 1.0);
    assert_eq!(measures::percentile(&values, 100.0), 4.0);
    assert_eq!(measures::percentile(&[7.0], 90.0), 7.0);
    assert!(measures::percentile(&[], 50.0).is_nan());
}

#[test]
fn the_body_of_a_stroke_leaves_out_both_ends_and_short_strokes() {
    // 41 points 1 px apart: arc 0 to 40, the body strictly between 6 and 34.
    let long: Vec<(f32, f32, f32)> = (0..=40u8)
        .map(|i| (10.0 + f32::from(i), 20.0, 0.5))
        .collect();
    let body: Vec<usize> = ink(&long).body().collect();
    assert_eq!(
        (body.first(), body.last(), body.len()),
        (Some(&7), Some(&33), 27)
    );
    // 20 points are too few.
    assert_eq!(ink(&long[..20]).body().count(), 0);
    assert_eq!(ink(&long[..21]).body().count(), 13);
}

#[test]
fn the_hand_counts_the_bodies_of_the_strokes_that_draw_and_not_the_erasers() {
    // The 41 points of above, drawn at half pressure with the ink pen and at full pressure
    // with the eraser: the hand is the ink stroke's body of 27. An eraser's stroke does not
    // say how the hand presses to draw, here as in the app's "Fit to my hand".
    let long: Vec<(f32, f32, f32)> = (0..=40u8)
        .map(|i| (10.0 + f32::from(i), 20.0, 0.5))
        .collect();
    let firm: Vec<(f32, f32, f32)> = long.iter().map(|(x, y, _)| (*x, *y, 1.0)).collect();
    let eraser = Track::of(&stroke(
        BrushKind::Eraser,
        Dynamics::default_for(BrushKind::Eraser),
        &firm,
    ));
    assert_eq!(eraser.body().count(), 27);
    let hand = measures::hand(&[ink(&long), eraser.clone()]);
    assert_eq!(hand.len(), 27);
    assert_eq!(
        (hand.quantile(0.0), hand.quantile(1.0)),
        (Some(0.5), Some(0.5))
    );
    assert!(measures::hand(&[eraser]).is_empty());
}

#[test]
fn turning_tells_a_shapes_own_turning_from_its_tremor() {
    // A quarter circle of radius 50 px, a point every degree, and the same arc drawn with a
    // tremor: the radius wobbles by ±0.3 px every 4°.
    let arc = |tremor: f32| -> Vec<(f32, f32, f32)> {
        (0..=90u8)
            .map(|deg| {
                let a = f32::from(deg).to_radians();
                // (Fading in and out, so both arcs leave and arrive in the same direction.)
                let fade = (f32::from(deg) * 2.0).to_radians().sin();
                let r = 50.0 + tremor * fade * (f32::from(deg) * 90.0).to_radians().sin();
                (100.0 + r * a.cos(), 100.0 + r * a.sin(), 0.5)
            })
            .collect()
    };
    // It turns 90° over 78.5 px: 114.6° per 100 px, all of it the shape's own (the measure
    // sees the 77 turns between 78 steps of 1 px: 113.1).
    let steady = measures::turning(&ink(&arc(0.0))).unwrap();
    assert!((112.0..116.0).contains(&steady.net), "{steady:?}");
    assert!(steady.tremor() < 1.0, "{steady:?}");
    // The tremor turns the line back and forth many times over, and the arc is still the arc.
    let shaky = measures::turning(&ink(&arc(0.3))).unwrap();
    assert!(shaky.tremor() > 500.0, "{shaky:?}");
    assert!(
        (shaky.net - steady.net).abs() < 10.0,
        "{shaky:?} {steady:?}"
    );
    // Under three resampled points there is no turn to measure.
    assert_eq!(
        measures::turning(&ink(&[(0.0, 0.0, 0.5), (1.5, 0.0, 0.5)])),
        None
    );
}

#[test]
fn the_width_shiver_is_the_width_less_its_smoothed_self() {
    // An ink stroke 60 px long whose pressure alternates by ±0.02 around 0.5: the 6 px ink pen
    // is 6 × (0.15 + 0.85 p) wide, so its width alternates by ±0.102 px around its mean.
    let points = |ripple: f32| -> Vec<(f32, f32, f32)> {
        (0..=60u8)
            .map(|i| {
                let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                (10.0 + f32::from(i), 20.0, 0.5 + ripple * sign)
            })
            .collect()
    };
    let rippled = measures::Shiver::of(&measures::shiver(&ink(&points(0.02)))).unwrap();
    assert!((rippled.rms - 0.102).abs() < 0.002, "{rippled:?}");
    assert!((rippled.max - 0.102).abs() < 0.002, "{rippled:?}");
    // The points more than 8 px from both ends: arc 9 to 51.
    assert_eq!(rippled.n, 43);
    let even = measures::Shiver::of(&measures::shiver(&ink(&points(0.0)))).unwrap();
    assert!(even.rms < 1e-6 && even.max < 1e-6, "{even:?}");
    // Too few points, or another brush: not measured.
    assert_eq!(
        measures::shiver(&ink(&points(0.02)[..40])),
        Vec::<f64>::new()
    );
    let pencil = Track::of(&stroke(
        BrushKind::Pencil,
        Dynamics::default_for(BrushKind::Pencil),
        &points(0.02),
    ));
    assert_eq!(measures::shiver(&pencil), Vec::<f64>::new());
}

#[test]
fn a_backward_hook_is_a_tip_that_first_runs_the_wrong_way() {
    // An ink stroke 80 px to the right: a hook is looked for within 6 px of each tip.
    let straight: Vec<(f32, f32, f32)> = (0..=80u8)
        .map(|i| (20.0 + f32::from(i), 30.0, 0.5))
        .collect();
    assert_eq!(
        measures::hook(&ink(&straight)),
        Some(measures::Hook::default())
    );
    // The pen lands, skids 1.2 px to the left in two samples as its pressure rises, then
    // draws the line.
    let landing = [(21.2, 30.0, 0.2), (20.6, 30.0, 0.35)];
    let mut hooked = landing.to_vec();
    hooked.extend(&straight);
    let found = measures::hook(&ink(&hooked)).unwrap();
    assert_eq!((found.start_points, found.end_points), (2, 0));
    assert!(
        (found.start_px - 1.2).abs() < 1e-9 && found.end_px == 0.0,
        "{found:?}"
    );
    // The same skid as the pen lifts, its pressure falling; and both, the end judged on what
    // the start leaves.
    let lifting = [(99.4, 30.0, 0.4), (98.8, 30.0, 0.2)];
    let mut lifted = straight.clone();
    lifted.extend(lifting);
    let found = measures::hook(&ink(&lifted)).unwrap();
    assert_eq!((found.start_points, found.end_points), (0, 2));
    assert!((found.end_px - 1.2).abs() < 1e-9, "{found:?}");
    let mut both = hooked.clone();
    both.extend(lifting);
    let found = measures::hook(&ink(&both)).unwrap();
    assert_eq!((found.start_points, found.end_points), (2, 2));
    // The reach is the hand's, not the brush's: a 24 px marker's skid is the pen's.
    let marker = Track::of(&stroke(
        BrushKind::Marker,
        Dynamics::default_for(BrushKind::Marker),
        &hooked,
    ));
    assert_eq!(measures::hook(&marker), measures::hook(&ink(&hooked)));
    // A tip drawn as the pen pressed: a skid back whose pressure falls at the start (more
    // than 0.02 above the line's), or rises at the end, is no hook.
    let mut pressed = vec![(21.2, 30.0, 0.7), (20.6, 30.0, 0.6)];
    pressed.extend(&straight);
    let mut pressing = straight.clone();
    pressing.extend([(99.4, 30.0, 0.6), (98.8, 30.0, 0.7)]);
    for tip in [pressed, pressing] {
        assert_eq!(measures::hook(&ink(&tip)), Some(measures::Hook::default()));
    }
    // Nor is a skid of more than 10 points: 50 ms at the sheet's 5 ms a point.
    for (points, hook) in [(10u8, 10), (11, 0)] {
        let step = 1.2 / f32::from(points);
        let mut slow: Vec<(f32, f32, f32)> = (0..points)
            .map(|i| (21.2 - step * f32::from(i), 30.0, 0.3))
            .collect();
        slow.extend(&straight);
        let found = measures::hook(&ink(&slow)).unwrap();
        assert_eq!(found.start_points, hook, "a skid of {points} points");
    }
    // A skid under 0.3 px is not a hook, and neither is a curl to the side.
    let mut slight = vec![(20.25, 30.0, 0.3)];
    slight.extend(&straight);
    assert_eq!(
        measures::hook(&ink(&slight)),
        Some(measures::Hook::default())
    );
    let mut sideways = vec![(20.0, 31.5, 0.3)];
    sideways.extend(&straight);
    assert_eq!(
        measures::hook(&ink(&sideways)),
        Some(measures::Hook::default())
    );
    // Shorter than twice the reach (12 px), or under 4 points: not judged.
    assert_eq!(measures::hook(&ink(&straight[..=11])), None);
    assert!(measures::hook(&ink(&straight[..=12])).is_some());
    let sparse: Vec<(f32, f32, f32)> = (0..3u8)
        .map(|i| (20.0 + 10.0 * f32::from(i), 30.0, 0.5))
        .collect();
    assert_eq!(measures::hook(&ink(&sparse)), None);
}

#[test]
fn the_shape_measures_tell_how_far_a_stroke_moved_and_shrank() {
    // A 40 × 20 px corner, and the same corner drawn 0.3 px lower and 10 % smaller.
    let corner = |scale: f32, dy: f32| -> Vec<(f32, f32, f32)> {
        let mut points: Vec<(f32, f32, f32)> = (0..=40u8)
            .map(|i| (10.0 + scale * f32::from(i), 10.0 + dy, 0.5))
            .collect();
        points.extend(
            (1..=20u8).map(|i| (10.0 + scale * 40.0, 10.0 + dy + scale * f32::from(i), 0.5)),
        );
        points
    };
    let (input, same) = (ink(&corner(1.0, 0.0)), ink(&corner(1.0, 0.0)));
    let unmoved = StrokeShape::of(&input, &same);
    assert_eq!(
        unmoved.stored_off_input,
        Offsets {
            max: 0.0,
            sum_sq: 0.0,
            n: 61
        }
    );
    assert_eq!(
        (unmoved.width_ratio, unmoved.height_ratio),
        (Some(1.0), Some(1.0))
    );
    assert_eq!((unmoved.start_moved, unmoved.end_moved), (0.0, 0.0));

    let lower = StrokeShape::of(&input, &ink(&corner(1.0, 0.3)));
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(
        close(lower.start_moved, 0.3) && close(lower.end_moved, 0.3),
        "{lower:?}"
    );
    assert!(close(lower.stored_off_input.max, 0.3), "{lower:?}");
    assert!(lower.stored_off_input.rms() < 0.3 && lower.stored_off_input.rms() > 0.2);
    assert!(close(lower.input_off_stored.max, 0.3), "{lower:?}");

    let smaller = StrokeShape::of(&input, &ink(&corner(0.9, 0.0)));
    assert!(close(smaller.width_ratio.unwrap(), 0.9), "{smaller:?}");
    assert!(close(smaller.height_ratio.unwrap(), 0.9), "{smaller:?}");
    assert_eq!((smaller.input_points, smaller.stored_points), (61, 61));
    assert!(close(smaller.end_moved, (4.0f64).hypot(2.0)), "{smaller:?}");
    // The input's far end is the point farthest from the smaller corner: from its own end.
    assert!(
        close(smaller.input_off_stored.max, (4.0f64).hypot(2.0)),
        "{smaller:?}"
    );

    // A side under 8 px has no ratio: a flat line's height says nothing of its shape.
    let flat = ink(&[(0.0, 0.0, 0.5), (30.0, 0.5, 0.5)]);
    let shape = StrokeShape::of(&flat, &flat);
    assert_eq!((shape.width_ratio, shape.height_ratio), (Some(1.0), None));
    // Many strokes: the worst of each and where it was found.
    let all = Shape::of(
        &[input.clone(), input.clone()],
        &[same, ink(&corner(1.0, 0.3))],
    );
    assert_eq!(all.farthest_stored().stroke, 1);
    assert!(close(all.farthest_stored().px, 0.3));
    assert_eq!(all.strokes.len(), 2);
    assert_eq!(all.width_ratios(), Some((1.0, 1.0)));
}

//! The stroke scorecard: what a set of strokes looks like in numbers, for strokes as a file
//! holds them and for the same strokes after the engine recorded them again.
//!
//! - [`Sheet`]: a `drawing.json` and, when a `groups.json` lies beside it, the group of each
//!   stroke. The recorded sheet is `tests/fixtures/real_strokes` ([`fixture_dir`]).
//! - [`Scorecard`]: the measures of [`measures`] over a sheet's strokes: the ink pen's line
//!   weight, the pencil's tone range, the pressures, the tremor of the line samples, the ink
//!   pen's width shiver and the backward hooks at the tips.
//! - [`Replay`]: every stroke fed to the [`Editor`](gitaverse_ui_imagination::Editor) again
//!   as pen input, which gives the strokes the engine stores for that input today.
//! - [`Shape`]: how far the stored strokes are from the input's.
//! - [`report::text`]: the scorecard as the `stroke_score` example prints it.
//!
//! Shared by `tests/stroke_quality.rs` and `examples/stroke_score.rs`; not part of the crate.
//! Both use all of it (so the test covers what the example prints): what only one of them
//! needs belongs in that file.

pub(crate) mod measures;
pub(crate) mod replay;
pub(crate) mod report;

use std::path::{Path, PathBuf};

use gitaverse_ui_imagination::format;
use gitaverse_ui_imagination::model::{BrushKind, Notebook, Stroke};

pub(crate) use measures::{Band, Hook, Offsets, Shiver, StrokeShape, Track, Turning};
pub(crate) use replay::Replay;

/// The recorded sheet's folder, relative to the crate.
pub(crate) const FIXTURE: &str = "tests/fixtures/real_strokes";
/// The drawing of a sheet's folder.
pub(crate) const DRAWING: &str = "drawing.json";
/// The file beside a drawing that names the group of each of its strokes: a JSON array of
/// strings, one for each pen stroke in [`pen_strokes`] order.
pub(crate) const GROUPS: &str = "groups.json";
/// The group of the line samples: single slow or light lines, whose turning is measured.
pub(crate) const LINES: &str = "lines";

/// The recorded sheet's folder.
pub(crate) fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE)
}

/// The pen strokes of `notebook` in the order the scorecard numbers them: page by page in the
/// notebook's order, layers bottom first, strokes as drawn. Fills and strokes without a point
/// are not pen strokes.
pub(crate) fn pen_strokes(notebook: &Notebook) -> Vec<&Stroke> {
    notebook
        .pages
        .iter()
        .flat_map(|page| &page.drawing.layers)
        .flat_map(|layer| &layer.strokes)
        .filter(|stroke| is_pen_stroke(stroke))
        .collect()
}

/// Whether `stroke` was drawn with a pen: not a fill, and at least one point.
pub(crate) fn is_pen_stroke(stroke: &Stroke) -> bool {
    !stroke.is_fill() && !stroke.points.is_empty()
}

/// The tracks of `notebook`'s pen strokes ([`pen_strokes`]).
pub(crate) fn tracks(notebook: &Notebook) -> Vec<Track> {
    pen_strokes(notebook).into_iter().map(Track::of).collect()
}

/// A drawing to score.
#[derive(Debug, Clone)]
pub(crate) struct Sheet {
    /// The drawing.
    pub(crate) notebook: Notebook,
    /// The group of each pen stroke, when a [`GROUPS`] file lies beside the drawing.
    pub(crate) groups: Option<Vec<String>>,
}

impl Sheet {
    /// Reads the drawing at `drawing` and the [`GROUPS`] file beside it, if there is one.
    ///
    /// # Errors
    ///
    /// A message when a file cannot be read, the drawing is not a `drawing.json`, or the
    /// groups are not one name for each pen stroke.
    pub(crate) fn load(drawing: &Path) -> Result<Self, String> {
        let json = std::fs::read(drawing)
            .map_err(|e| format!("cannot read {}: {e}", drawing.display()))?;
        let notebook =
            format::from_json(&json).map_err(|e| format!("{}: {e}", drawing.display()))?;
        let beside = drawing.with_file_name(GROUPS);
        let groups = match std::fs::read_to_string(&beside) {
            Ok(text) => {
                let groups: Vec<String> = serde_json::from_str(&text)
                    .map_err(|e| format!("{}: {e}", beside.display()))?;
                let strokes = pen_strokes(&notebook).len();
                if groups.len() != strokes {
                    return Err(format!(
                        "{} names {} strokes, the drawing has {strokes}",
                        beside.display(),
                        groups.len()
                    ));
                }
                Some(groups)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read {}: {e}", beside.display())),
        };
        Ok(Self { notebook, groups })
    }

    /// The recorded sheet ([`fixture_dir`]).
    ///
    /// # Errors
    ///
    /// As [`Sheet::load`].
    pub(crate) fn fixture() -> Result<Self, String> {
        Self::load(&fixture_dir().join(DRAWING))
    }

    /// The strokes of group `name`, by their number.
    pub(crate) fn group(&self, name: &str) -> Vec<usize> {
        self.groups
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, g)| g.as_str() == name)
            .map(|(i, _)| i)
            .collect()
    }

    /// The line samples ([`LINES`]), by their number.
    pub(crate) fn lines(&self) -> Vec<usize> {
        self.group(LINES)
    }
}

/// One line sample's turning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LineSample {
    /// The stroke's number.
    pub(crate) stroke: usize,
    /// Its points.
    pub(crate) points: usize,
    /// Its length, canvas pixels.
    pub(crate) length: f64,
    /// Its turning (`None` for a stroke under 3 px).
    pub(crate) turning: Option<Turning>,
}

/// The backward hooks of a set of strokes.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Hooks {
    /// The strokes long enough to judge.
    pub(crate) judged: usize,
    /// The strokes with a hook, by their number, with what was found.
    pub(crate) strokes: Vec<(usize, Hook)>,
}

/// The scorecard of a set of strokes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scorecard {
    /// How many strokes.
    pub(crate) strokes: usize,
    /// How many of each brush, in [`BrushKind::ALL`] order.
    pub(crate) brushes: [usize; 5],
    /// How many points.
    pub(crate) points: usize,
    /// The ink pen's width over its strokes' bodies, canvas pixels: its line weight.
    pub(crate) ink_width: Option<Band>,
    /// The pencil's ridge tone over its strokes' bodies.
    pub(crate) pencil_tone: Option<Band>,
    /// The pressure over every stroke's body.
    pub(crate) pressure: Option<Band>,
    /// The pressure over the ink strokes' bodies.
    pub(crate) ink_pressure: Option<Band>,
    /// The pressure over the pencil strokes' bodies.
    pub(crate) pencil_pressure: Option<Band>,
    /// The turning of each line sample.
    pub(crate) lines: Vec<LineSample>,
    /// The ink pen's width shiver.
    pub(crate) shiver: Option<Shiver>,
    /// The backward hooks.
    pub(crate) hooks: Hooks,
}

impl Scorecard {
    /// The scorecard of `tracks`; `lines` are the numbers of the line samples.
    pub(crate) fn of(tracks: &[Track], lines: &[usize]) -> Self {
        let over_bodies = |brush: Option<BrushKind>, value: fn(&Track) -> &[f64]| {
            Band::of(
                tracks
                    .iter()
                    .filter(|t| brush.is_none_or(|b| t.brush == b))
                    .flat_map(|t| t.body().map(move |i| value(t)[i]))
                    .collect(),
            )
        };
        let mut brushes = [0; 5];
        for t in tracks {
            brushes[t.brush.index()] += 1;
        }
        let mut hooks = Hooks::default();
        for (i, t) in tracks.iter().enumerate() {
            if let Some(hook) = measures::hook(t) {
                hooks.judged += 1;
                if hook.start_points > 0 || hook.end_points > 0 {
                    hooks.strokes.push((i, hook));
                }
            }
        }
        let shiver: Vec<f64> = tracks.iter().flat_map(measures::shiver).collect();
        Self {
            strokes: tracks.len(),
            brushes,
            points: tracks.iter().map(Track::len).sum(),
            ink_width: over_bodies(Some(BrushKind::Ink), |t| &t.width),
            pencil_tone: over_bodies(Some(BrushKind::Pencil), |t| &t.tone),
            pressure: over_bodies(None, |t| &t.pressure),
            ink_pressure: over_bodies(Some(BrushKind::Ink), |t| &t.pressure),
            pencil_pressure: over_bodies(Some(BrushKind::Pencil), |t| &t.pressure),
            lines: lines
                .iter()
                .filter_map(|&stroke| {
                    let t = tracks.get(stroke)?;
                    Some(LineSample {
                        stroke,
                        points: t.len(),
                        length: t.length(),
                        turning: measures::turning(t),
                    })
                })
                .collect(),
            shiver: Shiver::of(&shiver),
            hooks,
        }
    }

    /// The scorecard of `notebook`'s pen strokes.
    pub(crate) fn of_notebook(notebook: &Notebook, lines: &[usize]) -> Self {
        Self::of(&tracks(notebook), lines)
    }

    /// The line sample of stroke `stroke`.
    pub(crate) fn line(&self, stroke: usize) -> Option<&LineSample> {
        self.lines.iter().find(|l| l.stroke == stroke)
    }

    /// The numbers of the strokes that start with a backward hook.
    pub(crate) fn start_hooks(&self) -> Vec<usize> {
        self.hooked(|hook| hook.start_points)
    }

    /// The numbers of the strokes that end with a backward hook.
    pub(crate) fn end_hooks(&self) -> Vec<usize> {
        self.hooked(|hook| hook.end_points)
    }

    /// The numbers of the strokes whose hook has `points` at one tip.
    fn hooked(&self, points: fn(&Hook) -> usize) -> Vec<usize> {
        self.hooks
            .strokes
            .iter()
            .filter(|(_, hook)| points(hook) > 0)
            .map(|(stroke, _)| *stroke)
            .collect()
    }
}

/// A distance and the stroke it was found on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Worst {
    /// The distance, canvas pixels.
    pub(crate) px: f64,
    /// The stroke's number.
    pub(crate) stroke: usize,
}

/// The shape of a replay's stored strokes against their input, stroke by stroke.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    /// Each stroke's shape, by its number.
    pub(crate) strokes: Vec<StrokeShape>,
}

impl Shape {
    /// The shape of `stored` against `input` (the same strokes in the same order).
    pub(crate) fn of(input: &[Track], stored: &[Track]) -> Self {
        Self {
            strokes: input
                .iter()
                .zip(stored)
                .map(|(i, s)| StrokeShape::of(i, s))
                .collect(),
        }
    }

    /// The shape of `stored`'s pen strokes against `input`'s.
    pub(crate) fn of_notebooks(input: &Notebook, stored: &Notebook) -> Self {
        Self::of(&tracks(input), &tracks(stored))
    }

    /// The largest of `value` over the strokes, and its stroke (the first, at a tie).
    fn worst(&self, value: impl Fn(&StrokeShape) -> f64) -> Worst {
        let mut worst = Worst { px: 0.0, stroke: 0 };
        for (stroke, shape) in self.strokes.iter().enumerate() {
            let px = value(shape);
            if px > worst.px {
                worst = Worst { px, stroke };
            }
        }
        worst
    }

    /// The stored points' distances from their input's path, over every stroke.
    pub(crate) fn stored_off_input(&self) -> Offsets {
        self.strokes
            .iter()
            .fold(Offsets::default(), |all, s| all.with(s.stored_off_input))
    }

    /// The input's points' distances from their stored path, over every stroke.
    pub(crate) fn input_off_stored(&self) -> Offsets {
        self.strokes
            .iter()
            .fold(Offsets::default(), |all, s| all.with(s.input_off_stored))
    }

    /// The stored point farthest from its input's path.
    pub(crate) fn farthest_stored(&self) -> Worst {
        self.worst(|s| s.stored_off_input.max)
    }

    /// The input's point farthest from its stored path.
    pub(crate) fn farthest_input(&self) -> Worst {
        self.worst(|s| s.input_off_stored.max)
    }

    /// The start that moved the farthest.
    pub(crate) fn start_moved(&self) -> Worst {
        self.worst(|s| s.start_moved)
    }

    /// The end that moved the farthest.
    pub(crate) fn end_moved(&self) -> Worst {
        self.worst(|s| s.end_moved)
    }

    /// The smallest and the largest of the bounding boxes' width ratios (`None` when no stroke
    /// is wide enough to have one).
    pub(crate) fn width_ratios(&self) -> Option<(f64, f64)> {
        span(self.strokes.iter().filter_map(|s| s.width_ratio))
    }

    /// The smallest and the largest of the bounding boxes' height ratios (`None` when no
    /// stroke is tall enough to have one).
    pub(crate) fn height_ratios(&self) -> Option<(f64, f64)> {
        span(self.strokes.iter().filter_map(|s| s.height_ratio))
    }
}

/// The smallest and the largest of `values`.
fn span(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    values.fold(None, |span, v| match span {
        None => Some((v, v)),
        Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
    })
}

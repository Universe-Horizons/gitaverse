//! The scorecard as text: one column for the input and one for what the engine stored, then
//! the shape of the stored strokes against the input.

use std::fmt::Write as _;

use super::measures::MIN_EXTENT;
use super::{Band, Scorecard, Shape, Turning, Worst};

/// A value of a band.
type Part = (&'static str, fn(&Band) -> f64);

/// One row: what is measured, which part of it, and the input's and the stored value.
struct Row {
    what: String,
    part: &'static str,
    values: [String; 2],
}

/// The rows of a table, in groups parted by a blank line.
#[derive(Default)]
struct Table {
    rows: Vec<Option<Row>>,
    /// What the last row measured (it is printed once for a run of rows).
    run: String,
}

impl Table {
    /// Ends a group: a blank line before the next row.
    fn gap(&mut self) {
        self.rows.push(None);
        self.run.clear();
    }

    /// Adds a row; `what` is printed on the first row of a run that shares it.
    fn row(&mut self, what: &str, part: &'static str, values: [String; 2]) {
        let first = self.run != what;
        if first {
            what.clone_into(&mut self.run);
        }
        self.rows.push(Some(Row {
            what: if first {
                what.to_owned()
            } else {
                String::new()
            },
            part,
            values,
        }));
    }

    /// The table, under a heading over the two value columns.
    fn text(&self) -> String {
        let widest = |of: fn(&Row) -> usize, least: usize| {
            self.rows.iter().flatten().map(of).fold(least, usize::max)
        };
        let what = widest(|r| r.what.chars().count(), 0);
        let part = widest(|r| r.part.chars().count(), 0);
        let value = widest(
            |r| {
                r.values
                    .iter()
                    .map(|v| v.chars().count())
                    .max()
                    .unwrap_or(0)
            },
            "stored".len(),
        );
        let mut out = String::new();
        let mut line = |what_text: &str, part_text: &str, values: [&str; 2]| {
            let text = format!(
                "{what_text:what$}  {part_text:part$}  {:>value$}  {:>value$}",
                values[0], values[1]
            );
            out.push_str(text.trim_end());
            out.push('\n');
        };
        line("", "", ["input", "stored"]);
        for row in &self.rows {
            match row {
                Some(r) => line(&r.what, r.part, [&r.values[0], &r.values[1]]),
                None => line("", "", ["", ""]),
            }
        }
        out
    }
}

/// `v` with `decimals` places, `-` when there is none.
fn number(v: Option<f64>, decimals: usize) -> String {
    match v {
        Some(v) if v.is_finite() => format!("{v:.decimals$}"),
        _ => "-".to_owned(),
    }
}

/// A count, `-` when there is none.
fn count(n: Option<usize>) -> String {
    n.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

/// The strokes' numbers in a row, `none` when there are none.
fn numbers(strokes: &[usize]) -> String {
    if strokes.is_empty() {
        return "none".to_owned();
    }
    strokes
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Rows for `parts` of the input's and the stored band, to `decimals` places, then the number
/// of points they were taken over.
fn band_rows(
    table: &mut Table,
    what: &str,
    bands: [Option<&Band>; 2],
    parts: &[Part],
    decimals: usize,
) {
    for &(part, of) in parts {
        table.row(what, part, bands.map(|b| number(b.map(of), decimals)));
    }
    table.row(what, "points", bands.map(|b| count(b.map(|b| b.n))));
    table.gap();
}

/// The scorecard of `input` and of what the engine `stored` for it, and their `shape`.
pub(crate) fn text(input: &Scorecard, stored: &Scorecard, shape: &Shape) -> String {
    let both = [input, stored];
    let mut t = Table::default();
    t.row("strokes", "", both.map(|c| count(Some(c.strokes))));
    t.row("points", "", both.map(|c| count(Some(c.points))));
    t.gap();

    band_rows(
        &mut t,
        "ink pen body width, px",
        both.map(|c| c.ink_width.as_ref()),
        &[
            ("p10", |b| b.p10),
            ("median", |b| b.median),
            ("p90", |b| b.p90),
            ("p90 / p10", Band::ratio),
        ],
        3,
    );
    band_rows(
        &mut t,
        "pencil ridge tone",
        both.map(|c| c.pencil_tone.as_ref()),
        &[
            ("p10", |b| b.p10),
            ("median", |b| b.median),
            ("p90", |b| b.p90),
            ("p90 - p10", Band::range),
        ],
        4,
    );
    let pressure: [Part; 5] = [
        ("p10", |b| b.p10),
        ("p25", |b| b.p25),
        ("median", |b| b.median),
        ("p75", |b| b.p75),
        ("p90", |b| b.p90),
    ];
    let mut with_p99 = pressure.to_vec();
    with_p99.push(("p99", |b| b.p99));
    band_rows(
        &mut t,
        "body pressure, every brush",
        both.map(|c| c.pressure.as_ref()),
        &with_p99,
        3,
    );
    band_rows(
        &mut t,
        "body pressure, ink pen",
        both.map(|c| c.ink_pressure.as_ref()),
        &pressure,
        3,
    );
    band_rows(
        &mut t,
        "body pressure, pencil",
        both.map(|c| c.pencil_pressure.as_ref()),
        &pressure,
        3,
    );

    for line in &input.lines {
        let lines = [Some(line), stored.line(line.stroke)];
        let what = format!("line sample, stroke {}", line.stroke);
        let turning = |of: fn(&Turning) -> f64| {
            lines.map(|l| number(l.and_then(|l| l.turning.as_ref()).map(of), 1))
        };
        t.row(&what, "points", lines.map(|l| count(l.map(|l| l.points))));
        t.row(
            &what,
            "length, px",
            lines.map(|l| number(l.map(|l| l.length), 1)),
        );
        t.row(&what, "turning, deg per 100 px", turning(|x| x.absolute));
        t.row(&what, "of it the shape's own", turning(|x| x.net));
        t.row(&what, "of it tremor", turning(Turning::tremor));
        t.gap();
    }

    let shiver = both.map(|c| c.shiver.as_ref());
    let what = "ink pen width shiver, px";
    t.row(what, "rms", shiver.map(|s| number(s.map(|s| s.rms), 4)));
    t.row(what, "largest", shiver.map(|s| number(s.map(|s| s.max), 4)));
    t.row(what, "points", shiver.map(|s| count(s.map(|s| s.n))));
    t.gap();

    let what = "backward hooks";
    t.row(
        what,
        "strokes judged",
        both.map(|c| count(Some(c.hooks.judged))),
    );
    t.row(
        what,
        "with one at the start",
        both.map(|c| count(Some(c.start_hooks().len()))),
    );
    t.row(
        what,
        "with one at the end",
        both.map(|c| count(Some(c.end_hooks().len()))),
    );

    let mut out = t.text();
    out.push('\n');
    for (tip, of) in [
        (
            "start",
            Scorecard::start_hooks as fn(&Scorecard) -> Vec<usize>,
        ),
        ("end", Scorecard::end_hooks),
    ] {
        for (name, card) in [("input", input), ("stored", stored)] {
            let label = format!("{tip} hooks, {name}:");
            let _ = writeln!(out, "{label:21} strokes {}", numbers(&of(card)));
        }
    }

    let worst = |w: Worst| format!("{:.3} (stroke {})", w.px, w.stroke);
    let ratios = |r: Option<(f64, f64)>| match r {
        Some((lo, hi)) => format!("{lo:.3} to {hi:.3}"),
        None => "-".to_owned(),
    };
    out.push('\n');
    out.push_str("the stored strokes against the input\n");
    for (what, value) in [
        (
            "stored points off the input path, px",
            format!(
                "largest {}, rms {:.3}",
                worst(shape.farthest_stored()),
                shape.stored_off_input().rms()
            ),
        ),
        (
            "input points off the stored path, px",
            format!(
                "largest {}, rms {:.3}",
                worst(shape.farthest_input()),
                shape.input_off_stored().rms()
            ),
        ),
        (
            "bounding box width, stored / input",
            format!(
                "{} (boxes at least {MIN_EXTENT} px wide)",
                ratios(shape.width_ratios())
            ),
        ),
        (
            "bounding box height, stored / input",
            format!(
                "{} (boxes at least {MIN_EXTENT} px tall)",
                ratios(shape.height_ratios())
            ),
        ),
        (
            "start moved, px",
            format!("largest {}", worst(shape.start_moved())),
        ),
        (
            "end moved, px",
            format!("largest {}", worst(shape.end_moved())),
        ),
    ] {
        let _ = writeln!(out, "{what:38} {value}");
    }
    out
}

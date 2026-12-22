//! Where the marks of one row go, so that a row is as low as it can be and its marks stay
//! inside it.
//!
//! A row has three bands: ref pills and stash markers above the stars, the stars on the lane's
//! line, and labels below them. The chip of a merge with folded work takes the band below its
//! star in place of the word "merge", and the band above when the merge next to it needs the
//! one below. A chip ends where the marks of the commits beside it begin.
//!
//! Every rule here looks only at the next commits of the same row, never at a longer chain, so
//! a mark does not move while the graph scrolls.

use std::collections::BTreeMap;

use crate::plan::{Pill, StarStat};

/// Space kept free at the top and the bottom of a row.
const PAD: f64 = 1.0;
/// Between a star and the marks above it, where the row has room.
const ABOVE_GAP: f64 = 4.0;
/// Between a star and the marks below it, where the row has room.
const BELOW_GAP: f64 = 6.0;
/// A ref pill's height (`metrics::pill::HEIGHT`).
pub(crate) const PILL_HEIGHT: f64 = 15.0;
/// A label's height (the theme's `line_height::STAR_STAT`).
pub(crate) const LABEL_HEIGHT: f64 = 13.0;
/// A chip's height (`metrics::pill::CHIP_HEIGHT`).
pub(crate) const CHIP_HEIGHT: f64 = 16.0;
/// The advance of one character of a pill or a chip (9.5 px monospace).
const PILL_CHAR: f64 = 5.8;
/// The advance of one character of a star's label (10.5 px monospace).
const LABEL_CHAR: f64 = 6.4;
/// A pill around its text: padding, icon, gap and border.
const PILL_CHROME: f64 = 26.0;
/// Between two pills of a star (`metrics::pill::GAP`).
const PILL_GAP: f64 = 3.0;
/// The chip around its text: padding, merge icon, gap and border.
const CHIP_CHROME: f64 = 29.0;
/// Space between the marks of two commits.
const GAP: f64 = 6.0;
/// Half the width kept free around a star in the bands above and below it: a bit more than
/// half its click area, so a click on it never lands on a neighbour's chip.
const STAR_REACH: f64 = 14.0;
/// Half a stash marker, corner to corner.
pub(crate) const STASH_REACH: f64 = 8.0;
/// From one stash marker of a commit to the next.
const STASH_STEP: f64 = 18.0;
/// Neighbours looked at on each side of a commit: a chip never reaches past the second.
const NEIGHBOURS: usize = 2;

/// The vertical room of a row whose centre is `y` and height `lh`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    /// The y of the lane's line.
    pub(crate) y: f64,
    /// The row's height.
    pub(crate) lh: f64,
}

impl Row {
    /// The top of a mark `height` high above a star of diameter `size`.
    pub(crate) fn above(self, size: f64, height: f64) -> f64 {
        (self.y - size / 2.0 - ABOVE_GAP - height).max(self.y - self.lh / 2.0 + PAD)
    }

    /// The top of a mark `height` high below a star of diameter `size`.
    pub(crate) fn below(self, size: f64, height: f64) -> f64 {
        (self.y + size / 2.0 + BELOW_GAP).min(self.y + self.lh / 2.0 - PAD - height)
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a label of a few dozen characters"
)]
fn text_width(text: &str, advance: f64) -> f64 {
    text.chars().count() as f64 * advance
}

/// The width of a row of pills.
#[expect(clippy::cast_precision_loss, reason = "a handful of pills")]
pub(crate) fn pills_width(pills: &[Pill]) -> f64 {
    let gaps = pills.len().saturating_sub(1) as f64 * PILL_GAP;
    let widths: f64 = pills
        .iter()
        .map(|p| text_width(&p.text, PILL_CHAR) + PILL_CHROME)
        .sum();
    widths + gaps
}

/// The width a chip with the text `label` asks for.
pub(crate) fn chip_width(label: &str) -> f64 {
    text_width(label, PILL_CHAR) + CHIP_CHROME
}

/// The width of a star's label.
pub(crate) fn label_width(stat: &StarStat) -> f64 {
    match stat {
        StarStat::Merge => text_width("merge", LABEL_CHAR),
        StarStat::Churn { add, del } => {
            text_width(add, LABEL_CHAR) + LABEL_CHAR + text_width(del, LABEL_CHAR)
        }
        StarStat::Empty => 0.0,
    }
}

/// What one commit puts on its row.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    /// Its lane.
    pub(crate) lane: usize,
    /// Its column.
    pub(crate) col: u32,
    /// Its star's centre.
    pub(crate) cx: f64,
    /// The width of its pills, 0 without any.
    pub(crate) pills: f64,
    /// Its stash markers.
    pub(crate) stashes: usize,
    /// The width of its label, shown or not: a label that comes with a hover moves nothing.
    pub(crate) label: f64,
    /// The width its chip asks for.
    pub(crate) chip: Option<f64>,
}

/// Where the marks of one commit go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Place {
    /// The left edge of its pills.
    pub(crate) pills_left: f64,
    /// The left edge of its first stash marker.
    pub(crate) stash_left: f64,
    /// Its chip.
    pub(crate) chip: Option<ChipPlace>,
}

/// Where a chip goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ChipPlace {
    /// Its centre.
    pub(crate) cx: f64,
    /// Its width.
    pub(crate) width: f64,
    /// In the band above the star.
    pub(crate) above: bool,
}

impl Mark {
    /// The left edge of its pills when nothing is in the way: centred on the star.
    fn centred(&self) -> f64 {
        self.cx - self.pills / 2.0
    }

    /// The left edge of its first stash marker, right of its pills or of its star's click area.
    fn stash_left(&self, pills_left: f64) -> f64 {
        if self.pills > 0.0 {
            pills_left + self.pills + PILL_GAP
        } else {
            self.cx + STAR_REACH
        }
    }

    /// How far its pills and stash markers reach, its star's own width at least.
    #[expect(clippy::cast_precision_loss, reason = "a handful of stashes")]
    fn above(&self, pills_left: f64) -> (f64, f64) {
        let right = if self.stashes > 0 {
            self.stash_left(pills_left) + self.stashes as f64 * STASH_STEP
        } else if self.pills > 0.0 {
            pills_left + self.pills
        } else {
            self.cx
        };
        let left = if self.pills > 0.0 {
            pills_left
        } else {
            self.cx
        };
        (
            left.min(self.cx - STAR_REACH),
            right.max(self.cx + STAR_REACH),
        )
    }
}

/// The centre of stash marker `k` (0-based) of a commit whose first starts at `left`.
#[expect(clippy::cast_precision_loss, reason = "a handful of stashes")]
pub(crate) fn stash_centre(left: f64, k: usize) -> f64 {
    left + STASH_REACH + k as f64 * STASH_STEP
}

/// Places the marks of the commits on screen (`marks`, in column order; columns are `cw` wide).
/// `wip` is the lane of the working-changes node and the node's left edge.
pub(crate) fn arrange(marks: &[Mark], cw: f64, wip: Option<(usize, f64)>) -> Vec<Place> {
    let mut rows: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut out = Vec::with_capacity(marks.len());
    for (i, m) in marks.iter().enumerate() {
        rows.entry(m.lane).or_default().push(i);
        out.push(Place {
            pills_left: m.centred(),
            stash_left: m.stash_left(m.centred()),
            chip: None,
        });
    }
    for (lane, at) in &rows {
        let row: Vec<&Mark> = at.iter().map(|&i| &marks[i]).collect();
        let end = wip
            .filter(|(l, _)| l == lane)
            .map_or(f64::INFINITY, |(_, left)| left);
        for (&i, place) in at.iter().zip(arrange_row(&row, cw, end)) {
            out[i] = place;
        }
    }
    out
}

/// Places the marks of one row; `end` is where the row's room ends.
fn arrange_row(row: &[&Mark], cw: f64, end: f64) -> Vec<Place> {
    let lefts: Vec<f64> = (0..row.len()).map(|k| pills_left(row, k)).collect();
    let above: Vec<bool> = (0..row.len())
        .map(|k| chip_above(row, &lefts, k, cw, end))
        .collect();
    row.iter()
        .enumerate()
        .map(|(k, m)| Place {
            pills_left: lefts[k],
            stash_left: m.stash_left(lefts[k]),
            chip: m.chip.map(|want| {
                let (left, right) = room(row, &lefts, &above, k, end);
                let width = want.min(right - left).max(0.0);
                let cx = m.cx.max(left + width / 2.0).min(right - width / 2.0);
                ChipPlace {
                    cx,
                    width,
                    above: above[k],
                }
            }),
        })
        .collect()
}

/// The left edge of the pills of commit `k`: centred on its star, moved right as far as they
/// still touch the star's middle when the marks of the commit before are in the way.
fn pills_left(row: &[&Mark], k: usize) -> f64 {
    let m = row[k];
    let before = k.checked_sub(1).map(|j| row[j]);
    match before.filter(|b| b.pills > 0.0 || b.stashes > 0) {
        Some(b) if m.pills > 0.0 => {
            let (_, reach) = b.above(b.centred());
            m.centred()
                .max((reach + PILL_GAP).min(m.cx - PILL_HEIGHT / 2.0))
        }
        _ => m.centred(),
    }
}

/// Whether the chip of commit `k` goes above its star: every second column does when the
/// commit next to it has a chip too, unless that band has less room than half of the other.
fn chip_above(row: &[&Mark], lefts: &[f64], k: usize, cw: f64, end: f64) -> bool {
    let m = row[k];
    let beside = |j: Option<usize>| {
        j.and_then(|j| row.get(j))
            .is_some_and(|n| n.chip.is_some() && n.col.abs_diff(m.col) == 1)
    };
    let candidate = m.chip.is_some() && m.pills <= 0.0 && m.stashes == 0 && m.col % 2 == 1;
    if !candidate || !(beside(k.checked_sub(1)) || beside(Some(k + 1))) {
        return false;
    }
    let (left, right) = room_above(row, lefts, k, end);
    right - left >= cw
}

/// The free room around commit `k` in the band above the stars, chips not counted.
fn room_above(row: &[&Mark], lefts: &[f64], k: usize, end: f64) -> (f64, f64) {
    let left = (0..k)
        .rev()
        .take(NEIGHBOURS)
        .map(|j| row[j].above(lefts[j]).1 + GAP)
        .fold(f64::NEG_INFINITY, f64::max);
    let right = (k + 1..row.len())
        .take(NEIGHBOURS)
        .map(|j| row[j].above(lefts[j]).0 - GAP)
        .fold(end - GAP, f64::min);
    (left, right)
}

/// The free room for the chip of commit `k` in its band. Two chips in one band share the space
/// between their stars.
fn room(row: &[&Mark], lefts: &[f64], above: &[bool], k: usize, end: f64) -> (f64, f64) {
    let m = row[k];
    let (mut left, mut right) = if above[k] {
        room_above(row, lefts, k, end)
    } else {
        // How far the label or the star of `j` reaches to each side.
        let reach = |j: usize| {
            let label = if row[j].chip.is_some() {
                0.0
            } else {
                row[j].label
            };
            (label / 2.0).max(STAR_REACH) + GAP
        };
        (
            (0..k)
                .rev()
                .take(NEIGHBOURS)
                .map(|j| row[j].cx + reach(j))
                .fold(f64::NEG_INFINITY, f64::max),
            (k + 1..row.len())
                .take(NEIGHBOURS)
                .map(|j| row[j].cx - reach(j))
                .fold(end - GAP, f64::min),
        )
    };
    let shares = |j: &usize| row[*j].chip.is_some() && above[*j] == above[k];
    if let Some(j) = k.checked_sub(1).filter(shares) {
        left = left.max(f64::midpoint(row[j].cx, m.cx) + GAP / 2.0);
    }
    if let Some(j) = Some(k + 1).filter(|j| *j < row.len()).filter(shares) {
        right = right.min(f64::midpoint(row[j].cx, m.cx) - GAP / 2.0);
    }
    (left, right)
}

#[cfg(test)]
mod tests;

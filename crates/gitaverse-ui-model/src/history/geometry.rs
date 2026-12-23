//! Pixels: how high a row is, where the columns of text and of lanes stand in a pane, and the
//! path of a link.
//!
//! Rows follow the zoom more slowly than it changes, because the text in them keeps its size.
//! Lanes come closer together when there are many, and past that they scroll sideways: they take
//! at most [`LANES_SHARE`] of the pane, and less where the text would get too narrow to read.

use std::ops::Range;

use super::{Link, LinkKind};
use crate::demo::js_round;
use crate::graph::{PathCommand, Point};

/// Free pixels above and below the largest star.
const STAR_MARGIN: f64 = 4.0;
/// Between two lanes at 100 % zoom.
const COLUMN_GAP: f64 = 18.0;
/// The least distance between two lanes.
const MIN_COLUMN_GAP: f64 = 10.0;
/// The most of the pane the lanes take.
pub const LANES_SHARE: f64 = 0.4;
/// What they may take although the text beside them is narrower than [`READABLE_TEXT`].
const LEAST_LANES_SHARE: f64 = 0.3;
/// The room in which a usual summary shows whole beside the name of a branch.
const READABLE_TEXT: f64 = 460.0;
/// Between the first or last lane and the edge of its area, at least.
const LANES_PAD: f64 = 14.0;
const PAD_LEFT: f64 = 12.0;
const PAD_RIGHT: f64 = 16.0;
const TIME_WIDTH: f64 = 38.0;
/// With a year in it (`Dec 14 2025`).
const TIME_WIDTH_YEAR: f64 = 70.0;
const AVATAR: f64 = 18.0;
/// Between the time, the avatar and the text.
const TEXT_GAP: f64 = 8.0;
const CHANGES_WIDTH: f64 = 76.0;
/// Below this the text takes the room of the columns that can go.
const MIN_TEXT: f64 = 200.0;
/// The summary keeps the rest.
const NAMES_SHARE_OF_TEXT: f64 = 0.55;
const NAMES_SHARE_OF_PANE: f64 = 0.4;

/// The height of a row at `zoom`: 24 px at 50 %, 28 at 100 %, 40 at 200 %, 52 at 300 %.
pub fn row_height(zoom: f64) -> f64 {
    js_round((20.0 + 8.0 * zoom).max(16.0 + 12.0 * zoom))
}

/// A part of the pane's width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    /// Its left edge.
    pub x: f64,
    /// Its width.
    pub width: f64,
}

/// What [`HistoryLayout::new`] fits together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pane {
    /// Zoom level ([`crate::graph::clamp_zoom`]).
    pub zoom: f64,
    /// Width of the pane.
    pub width: f64,
    /// Columns of lanes ([`super::History::columns`]).
    pub columns: usize,
    /// Days of other years show in the Time column ([`super::History::shows_years`]).
    pub years: bool,
}

/// Where everything in a row stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryLayout {
    /// Height of a row.
    pub row: f64,
    /// Diameter of the largest star.
    pub star: f64,
    /// Between two lanes.
    pub gap: f64,
    /// The time; gone in the narrowest panes.
    pub time: Option<Cell>,
    /// The author's avatar; goes before the time.
    pub author: Option<Cell>,
    /// The summary, with the names at its right end.
    pub text: Cell,
    /// Width of the whole pane.
    pane: f64,
    /// The visible part of the lanes.
    pub lanes: Cell,
    /// The width all the lanes need; past [`lanes`](Self::lanes) they scroll sideways.
    pub lanes_width: f64,
    /// Lines added and removed; the first to go.
    pub changes: Option<Cell>,
}

impl HistoryLayout {
    /// Fits the columns into `pane`.
    pub fn new(pane: Pane) -> Self {
        let row = row_height(pane.zoom);
        let star = row - 2.0 * STAR_MARGIN;
        let pad = lanes_pad(star);
        let gaps = as_f64(pane.columns.saturating_sub(1));
        let time = if pane.years {
            TIME_WIDTH_YEAR
        } else {
            TIME_WIDTH
        };
        let beside = PAD_LEFT + time + AVATAR + 2.0 * TEXT_GAP + CHANGES_WIDTH + PAD_RIGHT;
        let room = (pane.width - beside - READABLE_TEXT)
            .min(pane.width * LANES_SHARE)
            .max(pane.width * LEAST_LANES_SHARE);
        let mut gap = js_round(COLUMN_GAP * row / row_height(1.0));
        if gaps > 0.0 {
            gap = gap.min((room - 2.0 * pad) / gaps).max(MIN_COLUMN_GAP);
        }
        let lanes_width = 2.0 * pad + gaps * gap;
        let lanes = lanes_width.min(room).max(0.0);

        let left = |show_time: bool, show_author: bool| {
            PAD_LEFT
                + if show_time { time + TEXT_GAP } else { 0.0 }
                + if show_author { AVATAR + TEXT_GAP } else { 0.0 }
        };
        let text_width = |(show_time, show_author, show_changes): (bool, bool, bool)| {
            let right = if show_changes { CHANGES_WIDTH } else { 0.0 };
            pane.width - left(show_time, show_author) - lanes - right - PAD_RIGHT
        };
        // The changes go first, then the author, then the time.
        let shown = [
            (true, true, true),
            (true, true, false),
            (true, false, false),
        ]
        .into_iter()
        .find(|shown| text_width(*shown) >= MIN_TEXT)
        .unwrap_or((false, false, false));
        let (show_time, show_author, show_changes) = shown;
        let text = Cell {
            x: left(show_time, show_author),
            width: text_width(shown).max(0.0),
        };
        let lanes = Cell {
            x: text.x + text.width,
            width: lanes,
        };
        Self {
            row,
            star,
            gap,
            time: show_time.then_some(Cell {
                x: PAD_LEFT,
                width: time,
            }),
            author: show_author.then_some(Cell {
                x: text.x - TEXT_GAP - AVATAR,
                width: AVATAR,
            }),
            text,
            pane: pane.width,
            lanes,
            lanes_width,
            changes: show_changes.then_some(Cell {
                x: lanes.x + lanes.width,
                width: CHANGES_WIDTH,
            }),
        }
    }

    /// The most the names take of the [text](Self::text) of a row with a summary of width
    /// `summary`: what a short summary does not need is theirs.
    pub fn names_max(&self, summary: f64) -> f64 {
        (self.text.width * NAMES_SHARE_OF_TEXT)
            .max(self.text.width - summary)
            .min(self.pane * NAMES_SHARE_OF_PANE)
            .min(self.text.width)
    }

    /// The x of column `column` in the pane, with the lanes scrolled `lanes_scroll` to the right.
    pub fn column_x(&self, column: usize, lanes_scroll: f64) -> f64 {
        self.lanes.x - lanes_scroll + lanes_pad(self.star) + as_f64(column) * self.gap
    }

    /// The column nearest to `x`, `None` outside the lanes. It can lie past the last column.
    pub fn column_at(&self, x: f64, lanes_scroll: f64) -> Option<usize> {
        if x < self.lanes.x || x >= self.lanes.x + self.lanes.width {
            return None;
        }
        as_index((x - self.column_x(0, lanes_scroll)) / self.gap + 0.5)
    }

    /// How far the lanes scroll sideways; 0 when they all fit.
    pub fn max_lanes_scroll(&self) -> f64 {
        self.lanes_width - self.lanes.width
    }

    /// The y of the middle of row `row` in a view scrolled down by `scroll`.
    pub fn row_y(&self, row: usize, scroll: f64) -> f64 {
        (as_f64(row) + 0.5) * self.row - scroll
    }

    /// The row at `y` in a view scrolled down by `scroll`. It can lie past the last row.
    pub fn row_at(&self, y: f64, scroll: f64) -> Option<usize> {
        as_index((y + scroll) / self.row)
    }

    /// The rows of `count` that show, also in part, in a view of `height` scrolled by `scroll`.
    pub fn rows_in(&self, scroll: f64, height: f64, count: usize) -> Range<usize> {
        let first = as_index(scroll / self.row).unwrap_or(0).min(count);
        let end = as_index(((scroll + height) / self.row).ceil()).unwrap_or(0);
        first..end.clamp(first, count)
    }

    /// How far `count` rows scroll in a view of `height`.
    pub fn max_scroll(&self, height: f64, count: usize) -> f64 {
        (as_f64(count) * self.row - height).max(0.0)
    }

    /// The path of `link` in the view, cut to the rows `shown` and one more on each side, so that
    /// a branch of 100,000 rows is as short a line as any. A merge's link stops where it meets its
    /// branch, unless `whole` asks for all of it (a highlighted link). Empty when nothing of it is
    /// near the view.
    pub fn link_path(
        &self,
        link: &Link,
        shown: &Range<usize>,
        at: Scroll,
        whole: bool,
    ) -> Vec<PathCommand> {
        let point = |column, row| Point {
            x: self.column_x(column, at.lanes),
            y: self.row_y(row, at.rows),
        };
        let (first, last) = (shown.start.saturating_sub(1), shown.end);
        let near = |row: usize| (first..=last).contains(&row);
        let (from, to) = (link.from, link.to);
        let (bends_in, bends_out) = (link.column != from.column, link.column != to.column);
        let mut path = Vec::new();
        if bends_in && near(from.row) {
            let (star, turn) = (
                point(from.column, from.row),
                point(link.column, from.row + 1),
            );
            path.push(PathCommand::MoveTo(star));
            path.push(PathCommand::CubicTo(
                Point {
                    x: turn.x + (star.x - turn.x) * 0.2,
                    y: star.y,
                },
                Point {
                    x: turn.x,
                    y: star.y + self.row * 0.2,
                },
                turn,
            ));
        }
        // The straight part.
        let top = from.row + usize::from(bends_in);
        let bottom = if bends_out {
            to.row.saturating_sub(1).max(top)
        } else if whole {
            to.row
        } else {
            link.joins
        };
        let (cut_top, cut_bottom) = (top.max(first), bottom.min(last));
        if cut_top <= cut_bottom {
            if path.is_empty() {
                path.push(PathCommand::MoveTo(point(link.column, cut_top)));
            }
            let mut end = point(link.column, cut_bottom);
            // Without its lower commit it goes on to the edge of the last row, where older
            // commits would come. The last row of one to a hidden lane is its `fade`.
            let hidden = link.kind == LinkKind::Hidden;
            let open = link.parent.is_none() && !hidden;
            if cut_bottom == bottom {
                if open {
                    end.y += self.row / 2.0;
                } else if hidden {
                    end.y -= self.row / 2.0;
                }
            }
            if cut_top < cut_bottom || open {
                path.push(PathCommand::LineTo(end));
            }
        }
        if bends_out && near(to.row) {
            let (turn, star) = (point(link.column, bottom), point(to.column, to.row));
            if path.is_empty() {
                path.push(PathCommand::MoveTo(turn));
            }
            path.push(PathCommand::CubicTo(
                Point {
                    x: turn.x,
                    y: turn.y + (star.y - turn.y) * 0.8,
                },
                Point {
                    x: turn.x + (star.x - turn.x) * 0.2,
                    y: star.y,
                },
                star,
            ));
        }
        if path.len() < 2 {
            path.clear();
        }
        path
    }

    /// The upper and lower end of the part of `link` that fades out, when it goes to a hidden lane
    /// and its last row is among those `shown`.
    pub fn fade(&self, link: &Link, shown: &Range<usize>, at: Scroll) -> Option<(Point, Point)> {
        if link.kind != LinkKind::Hidden || !shown.contains(&link.to.row) {
            return None;
        }
        let x = self.column_x(link.column, at.lanes);
        let middle = self.row_y(link.to.row, at.rows);
        let top = if link.from.row == link.to.row {
            middle
        } else {
            middle - self.row / 2.0
        };
        let bottom = middle + self.row / 2.0;
        Some((Point { x, y: top }, Point { x, y: bottom }))
    }
}

/// How far the view is scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Scroll {
    /// Down, through time.
    pub rows: f64,
    /// Sideways, over the lanes.
    pub lanes: f64,
}

fn lanes_pad(star: f64) -> f64 {
    LANES_PAD.max(star / 2.0 + STAR_MARGIN)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "rows and columns are far below 2^52"
)]
fn as_f64(n: usize) -> f64 {
    n as f64
}

/// `x` rounded down; `None` below zero.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "checked to be positive; a float past usize saturates"
)]
fn as_index(x: f64) -> Option<usize> {
    (x >= 0.0).then_some(x as usize)
}

#[cfg(test)]
mod tests;

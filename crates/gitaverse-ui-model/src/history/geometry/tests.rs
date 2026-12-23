use super::*;
use crate::history::{LinkKind, Place};

fn layout(zoom: f64, width: f64, columns: usize) -> HistoryLayout {
    HistoryLayout::new(Pane {
        zoom,
        width,
        columns,
        years: false,
    })
}

#[test]
fn rows_follow_the_zoom_slowly() {
    for (zoom, height) in [(0.5, 24.0), (1.0, 28.0), (2.0, 40.0), (3.0, 52.0)] {
        let l = layout(zoom, 900.0, 4);
        assert_eq!(row_height(zoom), height);
        assert_eq!((l.row, l.star), (height, height - 8.0));
    }
}

#[test]
fn many_lanes_come_closer_and_then_scroll() {
    let l = layout(1.0, 900.0, 10);
    assert_eq!(l.gap, 18.0);
    assert_eq!(l.max_lanes_scroll(), 0.0);
    // In a wide pane 50 lanes shrink to fit 40 % of it.
    let l = layout(1.0, 1500.0, 50);
    assert!((10.0..18.0).contains(&l.gap), "{}", l.gap);
    assert!((l.lanes.width - 600.0).abs() < 0.001);
    assert!(l.max_lanes_scroll().abs() < 0.001);
    // Where the text needs the room, they take less: 25 lanes come close together first.
    let l = layout(1.0, 900.0, 25);
    assert!((10.0..12.0).contains(&l.gap), "{}", l.gap);
    assert!((l.lanes.width - 270.0).abs() < 0.001);
    assert!(l.max_lanes_scroll().abs() < 0.001);
    let l = layout(1.0, 1_000.0, 25);
    assert!((l.text.width - 460.0).abs() < 0.001, "{l:?}");
    // 50 do not fit at the least distance: they scroll, and the text keeps its room.
    let l = layout(1.0, 900.0, 50);
    assert_eq!((l.gap, l.lanes.width), (10.0, 270.0));
    assert_eq!(l.lanes_width, 49.0 * 10.0 + 28.0);
    assert_eq!(l.max_lanes_scroll(), l.lanes_width - 270.0);
    let end = l.max_lanes_scroll();
    assert_eq!(l.column_x(49, end), l.lanes.x + l.lanes.width - 14.0);
    assert_eq!(l.column_at(l.column_x(49, end), end), Some(49));
}

#[test]
fn a_column_is_found_again_from_its_x() {
    let l = layout(1.0, 900.0, 10);
    for column in 0..10 {
        assert_eq!(
            l.column_at(l.column_x(column, 0.0) + 8.0, 0.0),
            Some(column)
        );
        assert_eq!(
            l.column_at(l.column_x(column, 0.0) - 8.0, 0.0),
            Some(column)
        );
    }
    assert_eq!(l.column_at(l.lanes.x - 1.0, 0.0), None);
    assert_eq!(l.column_at(l.lanes.x + l.lanes.width, 0.0), None);
}

/// The cells of a layout from left to right.
fn cells(l: &HistoryLayout) -> Vec<Cell> {
    [l.time, l.author, Some(l.text), Some(l.lanes), l.changes]
        .into_iter()
        .flatten()
        .collect()
}

#[test]
fn nothing_overlaps_in_any_pane() {
    for width in (360..=1600).step_by(20) {
        for columns in [0, 1, 3, 12, 50, 90] {
            for zoom in [0.5, 1.0, 2.0, 3.0] {
                for years in [false, true] {
                    let width = f64::from(width);
                    let l = HistoryLayout::new(Pane {
                        zoom,
                        width,
                        columns,
                        years,
                    });
                    let cells = cells(&l);
                    for pair in cells.windows(2) {
                        assert!(pair[0].x + pair[0].width <= pair[1].x + 0.001, "{l:?}");
                    }
                    let last = cells[cells.len() - 1];
                    assert!((last.x + last.width + PAD_RIGHT - width).abs() < 0.001);
                    assert!(l.text.width >= 170.0, "{width} {columns} {zoom}: {l:?}");
                    assert!(l.lanes.width <= width * LANES_SHARE + 0.001);
                    let most = |summary| l.names_max(summary);
                    assert!(most(2_000.0) <= width * 0.4);
                    assert!(
                        most(2_000.0) <= l.text.width * 0.55,
                        "the summary has its share"
                    );
                    // A short summary gives away only what it does not need.
                    assert!(most(40.0) >= most(2_000.0) && most(40.0) <= width * 0.4);
                    assert!(most(40.0) <= l.text.width - 40.0);
                }
            }
        }
    }
}

#[test]
fn a_small_pane_loses_the_changes_then_the_author_then_the_time() {
    let shown = |width: f64| {
        let l = layout(1.0, width, 12);
        (l.time.is_some(), l.author.is_some(), l.changes.is_some())
    };
    let mut seen = Vec::new();
    for width in (360..=1000).rev() {
        let now = shown(f64::from(width));
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    assert_eq!(
        seen,
        [
            (true, true, true),
            (true, true, false),
            (true, false, false),
            (false, false, false)
        ]
    );
}

#[test]
fn the_rows_on_screen() {
    let l = layout(1.0, 900.0, 4);
    assert_eq!(l.rows_in(0.0, 280.0, 1000), 0..10);
    assert_eq!(l.rows_in(14.0, 280.0, 1000), 0..11);
    assert_eq!(l.rows_in(2800.0, 280.0, 105), 100..105);
    assert_eq!(l.rows_in(0.0, 280.0, 0), 0..0);
    assert_eq!(l.max_scroll(280.0, 1000), 27_720.0);
    assert_eq!(l.max_scroll(280.0, 3), 0.0);
    assert_eq!(l.row_y(2, 14.0), 56.0);
    assert_eq!(
        (l.row_at(56.0, 14.0), l.row_at(-20.0, 14.0)),
        (Some(2), None)
    );
}

fn link(kind: LinkKind, from: (usize, usize), to: (usize, usize)) -> Link {
    Link {
        kind,
        lane: 0,
        child: Some(0),
        parent: Some(1),
        from: Place {
            row: from.0,
            column: from.1,
        },
        to: Place {
            row: to.0,
            column: to.1,
        },
        column: if kind == LinkKind::Merge {
            to.1
        } else {
            from.1
        },
        joins: to.0,
    }
}

/// The points a path goes through, as (column, row) in fractions.
fn stops(l: &HistoryLayout, path: &[PathCommand]) -> Vec<(f64, f64)> {
    path.iter()
        .map(|c| match c {
            PathCommand::MoveTo(p) | PathCommand::LineTo(p) | PathCommand::CubicTo(_, _, p) => (
                (p.x - l.column_x(0, 0.0)) / l.gap,
                (p.y - l.row_y(0, 0.0)) / l.row,
            ),
        })
        .collect()
}

#[test]
fn a_line_bends_only_in_its_last_or_first_row() {
    let l = layout(1.0, 900.0, 4);
    let path =
        |link: &Link, whole| stops(&l, &l.link_path(link, &(0..30), Scroll::default(), whole));
    let branch = link(LinkKind::Branch, (2, 1), (6, 1));
    assert_eq!(path(&branch, false), [(1.0, 2.0), (1.0, 6.0)]);
    let start = link(LinkKind::Start, (2, 2), (6, 0));
    assert_eq!(path(&start, false), [(2.0, 2.0), (2.0, 5.0), (0.0, 6.0)]);
    let start = link(LinkKind::Start, (5, 2), (6, 0));
    assert_eq!(path(&start, false), [(2.0, 5.0), (0.0, 6.0)]);
    let mut merge = link(LinkKind::Merge, (2, 0), (6, 2));
    assert_eq!(path(&merge, false), [(0.0, 2.0), (2.0, 3.0), (2.0, 6.0)]);
    // Where the branch's own line is there anyway, only a highlighted link repeats it.
    merge.joins = 3;
    assert_eq!(path(&merge, false), [(0.0, 2.0), (2.0, 3.0)]);
    assert_eq!(path(&merge, true), [(0.0, 2.0), (2.0, 3.0), (2.0, 6.0)]);
    // A line of its own bends at both ends.
    let mut detour = link(LinkKind::Merge, (2, 0), (6, 1));
    detour.column = 3;
    assert_eq!(
        path(&detour, false),
        [(0.0, 2.0), (3.0, 3.0), (3.0, 5.0), (1.0, 6.0)]
    );
    // A branch whose start is not loaded goes on to the edge of the last row.
    let mut open = link(LinkKind::Open, (4, 1), (6, 1));
    open.parent = None;
    assert_eq!(path(&open, false), [(1.0, 4.0), (1.0, 6.5)]);
    open.from.row = 6;
    assert_eq!(path(&open, false), [(1.0, 6.0), (1.0, 6.5)]);
    // One that started on a hidden branch fades out in its last row.
    let fade = |link: &Link, shown| {
        let ends = l.fade(link, &shown, Scroll::default());
        ends.map(|(a, b)| stops(&l, &[PathCommand::MoveTo(a), PathCommand::LineTo(b)]))
    };
    let mut hidden = link(LinkKind::Hidden, (4, 1), (6, 1));
    hidden.parent = None;
    assert_eq!(path(&hidden, false), [(1.0, 4.0), (1.0, 5.5)]);
    assert_eq!(fade(&hidden, 0..30), Some(vec![(1.0, 5.5), (1.0, 6.5)]));
    assert_eq!(fade(&hidden, 0..6), None);
    hidden.from.row = 6;
    assert_eq!(path(&hidden, false), []);
    assert_eq!(fade(&hidden, 0..30), Some(vec![(1.0, 6.0), (1.0, 6.5)]));
    assert_eq!(fade(&branch, 0..30), None);
}

#[test]
fn a_long_line_is_cut_to_the_screen() {
    let l = layout(1.0, 900.0, 4);
    let at = Scroll {
        rows: 50_000.0 * l.row,
        lanes: 0.0,
    };
    let rows = l.rows_in(at.rows, 280.0, 100_000);
    let ys = |link: &Link| -> Vec<f64> {
        l.link_path(link, &rows, at, true)
            .iter()
            .map(|c| match c {
                PathCommand::MoveTo(p) | PathCommand::LineTo(p) | PathCommand::CubicTo(_, _, p) => {
                    p.y
                }
            })
            .collect()
    };
    for kind in [LinkKind::Branch, LinkKind::Start, LinkKind::Merge] {
        let to_column = if kind == LinkKind::Branch { 1 } else { 2 };
        let points = ys(&link(kind, (3, 1), (99_000, to_column)));
        assert_eq!(points.len(), 2, "{kind:?}");
        assert!(
            points[0] <= 0.0 && points[1] >= 280.0,
            "{kind:?} {points:?}"
        );
        assert!(points.iter().all(|y| y.abs() < 400.0));
    }
    assert_eq!(
        ys(&link(LinkKind::Start, (3, 1), (40, 2))),
        Vec::<f64>::new()
    );
}

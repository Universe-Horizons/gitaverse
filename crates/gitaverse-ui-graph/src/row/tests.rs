#![allow(clippy::float_cmp, clippy::cast_precision_loss)]

use gitaverse_ui_model::{
    AppState, BranchRef, Churn, Commit, Fold, Lane, Selection, Stash, initial_state,
};
use gitaverse_ui_theme::Theme;

use super::*;
use crate::index::GraphIndex;
use crate::plan::{FramePlan, GraphMetrics, PlanInput, Viewport, plan_frame};

const LANES: usize = 8;
const COLS: usize = 24;
/// The checked-out lane, with the working-changes node.
const HEAD: usize = 3;
const ZOOMS: [f64; 7] = [0.5, 0.6, 0.8, 1.0, 1.4, 2.0, 3.0];

/// A repository denser than a real one: every row has a commit in every column, so the marks
/// of a row and of the rows beside it are as close as they can be. Rows take turns: large
/// commits; tags and remote marks; merges with folded work side by side; stashes, two on one
/// commit.
fn dense(zoom: f64) -> AppState {
    let mut s = initial_state(false);
    let id = |lane: usize, col: usize| format!("d{lane}-{col}");
    let mut commits = Vec::new();
    let mut folds = Vec::new();
    s.stashes.clear();
    s.refs.clear();
    for col in 0..COLS {
        for lane in 0..LANES {
            let mut c = Commit {
                id: id(lane, col),
                lane,
                col: u32::try_from(col).unwrap(),
                msg: "Change".to_owned(),
                churn: Some(Churn {
                    add: 12_345,
                    del: 9_876,
                    files: 40,
                }),
                ..Commit::default()
            };
            if col > 0 {
                c.parents.push(id(lane, col - 1));
            }
            match lane % 4 {
                1 if col % 3 == 0 => {
                    c.tags.push(format!("v1.{col}"));
                    s.refs.push(BranchRef {
                        name: "old".to_owned(),
                        at: c.id.clone(),
                    });
                }
                // Merges next to each other, a tag on some, then a large commit.
                2 if col % 5 != 4 => {
                    c.parents.push(format!("side{lane}-{col}"));
                    c.churn = None;
                    if col % 7 == 0 {
                        c.tags.push("v2".to_owned());
                    }
                    folds.push(Fold {
                        merge: c.id.clone(),
                        name: "feature/a-rather-long-branch-name".to_owned(),
                        named: true,
                        commits: vec![Commit {
                            id: format!("side{lane}-{col}"),
                            ..Commit::default()
                        }],
                    });
                }
                3 if col % 4 == 1 => {
                    for _ in 0..=(col % 8) / 5 {
                        s.stashes.push(Stash {
                            base: c.id.clone(),
                            msg: "WIP".to_owned(),
                            files: Vec::new(),
                        });
                    }
                }
                _ => {}
            }
            commits.push(c);
        }
    }
    s.lanes = (0..LANES)
        .map(|k| Lane {
            name: format!("b{k}"),
            color: "#56B4E9".to_owned(),
            remote: (k % 4 == 1).then(|| id(k, COLS - 1)),
            ..Lane::default()
        })
        .collect::<Vec<_>>()
        .into();
    s.commits = commits.into();
    s.folds = folds.into();
    s.head = HEAD;
    s.zoom = zoom;
    // The larger, scaled stars and the labels that only show for them.
    s.sel = Selection::Commit(id(0, 5));
    s.hover_node = Some(id(4, 5));
    s
}

fn plan_at(s: &AppState, x: f64, width: f64) -> FramePlan {
    let index = GraphIndex::with_folds(&s.commits, &s.folds);
    let height = GraphMetrics::new(s, &index).height;
    plan_frame(
        PlanInput {
            s,
            index: &index,
            related: None,
            theme: &Theme::DARK,
            now_ms: 0,
        },
        Viewport {
            x,
            y: 0.0,
            width,
            height,
        },
    )
}

fn plan(s: &AppState) -> FramePlan {
    plan_at(s, 0.0, 10_000.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Star,
    Label,
    Pills,
    Chip,
    Stash,
    WorkingChanges,
}

/// The box of one mark, in content pixels.
#[derive(Debug, Clone)]
struct Box {
    what: What,
    /// The commit it belongs to.
    of: String,
    /// The y of its row's line.
    y: f64,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Box {
    fn meets(&self, other: &Self) -> bool {
        // A hair of rounding is no overlap.
        let hair = 0.01;
        self.left + hair < other.right
            && other.left + hair < self.right
            && self.top + hair < other.bottom
            && other.top + hair < self.bottom
    }
}

/// Every mark of `p` that must stay readable.
fn boxes(p: &FramePlan) -> Vec<Box> {
    let mut out = Vec::new();
    for s in &p.stars {
        let mut push = |what, left: f64, top: f64, width: f64, height: f64| {
            out.push(Box {
                what,
                of: s.id.clone(),
                y: s.cy,
                left,
                top,
                right: left + width,
                bottom: top + height,
            });
        };
        let r = s.drawn_size() / 2.0;
        push(What::Star, s.cx - r, s.cy - r, 2.0 * r, 2.0 * r);
        if let Some(l) = &s.label {
            let w = label_width(&l.stat).min(l.width);
            push(What::Label, l.cx - w / 2.0, l.top, w, LABEL_HEIGHT);
        }
        if !s.pills.is_empty() {
            push(
                What::Pills,
                s.pills_left,
                s.pills_top,
                s.pills_width,
                PILL_HEIGHT,
            );
        }
        if let Some(c) = &s.chip {
            push(
                What::Chip,
                c.cx - c.width / 2.0,
                c.top,
                c.width,
                CHIP_HEIGHT,
            );
        }
    }
    for st in &p.stashes {
        // The diamond with half its outline.
        let r = 5.0 * std::f64::consts::SQRT_2 + 0.75;
        out.push(Box {
            what: What::Stash,
            of: format!("stash{}", st.index),
            y: st.link.from.y,
            left: st.centre.x - r,
            top: st.centre.y - r,
            right: st.centre.x + r,
            bottom: st.centre.y + r,
        });
    }
    if let Some(w) = &p.wip {
        // The node with its selection ring, and its label of two lines.
        out.push(Box {
            what: What::WorkingChanges,
            of: "wip".to_owned(),
            y: w.cy,
            left: w.cx - 18.0,
            top: w.cy - 18.0,
            right: w.cx + 160.0,
            bottom: w.cy + 18.0,
        });
    }
    out
}

/// The marks of `boxes` that leave their row or cover a mark of another row.
fn out_of_row(boxes: &[Box], lh: f64) -> Vec<String> {
    let mut out: Vec<String> = boxes
        .iter()
        .filter(|b| b.top < b.y - lh / 2.0 || b.bottom > b.y + lh / 2.0)
        .map(|b| format!("{:?} of {} leaves its row", b.what, b.of))
        .collect();
    for (i, a) in boxes.iter().enumerate() {
        for b in &boxes[i + 1..] {
            if a.y != b.y && a.meets(b) {
                out.push(format!(
                    "{:?} of {} covers {:?} of {}",
                    a.what, a.of, b.what, b.of
                ));
            }
        }
    }
    out
}

#[test]
fn nothing_of_a_row_covers_another_row_at_any_zoom() {
    for zoom in ZOOMS {
        let p = plan(&dense(zoom));
        let boxes = boxes(&p);
        for what in [What::Star, What::Pills, What::Chip, What::Stash] {
            assert!(boxes.iter().any(|b| b.what == what), "no {what:?}");
        }
        assert_eq!(out_of_row(&boxes, p.metrics.g.lh), [""; 0], "zoom {zoom}");
    }
}

/// The places of the 128 px rows (pills 19 px above the star, the label 6 px below it, a chip
/// 17 px below that on one of two lines) do not fit these rows: the test above would see it.
#[test]
fn the_places_of_the_high_rows_would_not_fit() {
    for zoom in ZOOMS {
        let mut p = plan(&dense(zoom));
        for (k, s) in p.stars.iter_mut().enumerate() {
            s.pills_top = s.cy - s.size / 2.0 - 19.0;
            let label_top = s.cy + s.size / 2.0 + 6.0;
            if let Some(l) = &mut s.label {
                l.top = label_top;
            }
            if let Some(c) = &mut s.chip {
                c.top = label_top + 17.0 + 22.0 * (k / LANES % 2) as f64;
            }
        }
        let clashes = out_of_row(&boxes(&p), p.metrics.g.lh);
        assert!(
            clashes.iter().any(|c| c.contains("covers")),
            "zoom {zoom}: {clashes:?}"
        );
    }
}

#[test]
fn a_chip_or_a_stash_covers_nothing_of_the_commits_beside_it() {
    for zoom in ZOOMS {
        let p = plan(&dense(zoom));
        let boxes = boxes(&p);
        for a in boxes
            .iter()
            .filter(|b| matches!(b.what, What::Chip | What::Stash))
        {
            for b in &boxes {
                let own = a.of == b.of || b.what == What::Star && a.what == What::Stash;
                assert!(own || !a.meets(b), "zoom {zoom}: {a:?} covers {b:?}");
            }
        }
        // Nor does a chip take the clicks of another star.
        for s in &p.stars {
            let r = s.target_size() / 2.0;
            for c in p.stars.iter().filter(|o| o.id != s.id && o.cy == s.cy) {
                if let Some(chip) = &c.chip {
                    assert!((chip.cx - s.cx).abs() >= chip.width / 2.0 + r, "{zoom}");
                }
            }
        }
    }
}

#[test]
fn a_star_is_easy_to_hit_and_keeps_to_its_row() {
    for zoom in ZOOMS {
        let p = plan(&dense(zoom));
        for s in &p.stars {
            assert!(s.target_size() >= 24.0 && s.target_size() >= s.drawn_size());
            assert!(s.target_size() <= p.metrics.g.lh, "zoom {zoom}");
        }
    }
}

/// A chip says at least what fits in a column, and more where there is room.
#[test]
fn chips_keep_room_for_a_name() {
    for zoom in ZOOMS {
        let p = plan(&dense(zoom));
        let cw = p.metrics.g.cw;
        for chip in p.stars.iter().filter_map(|s| s.chip.as_ref()) {
            assert!(chip.width >= cw - GAP - 0.01, "zoom {zoom}: {}", chip.width);
        }
    }
}

/// Every place depends on the next commits only, so scrolling never moves a mark.
#[test]
fn marks_keep_their_place_while_the_graph_scrolls() {
    for zoom in [0.5, 1.0, 3.0] {
        let s = dense(zoom);
        let all = plan(&s);
        for step in 0..12 {
            let x = f64::from(step) * 37.0;
            let part = plan_at(&s, x, 300.0);
            for star in &part.stars {
                let full = all.stars.iter().find(|o| o.id == star.id).unwrap();
                let shows = |left: f64, width: f64| left < x + 300.0 && left + width > x;
                if let Some(chip) = &full.chip
                    && shows(chip.cx - chip.width / 2.0, chip.width)
                {
                    assert_eq!(star.chip.as_ref(), Some(chip), "zoom {zoom}, x {x}");
                }
                if shows(full.pills_left, full.pills_width) {
                    assert_eq!(star.pills_left, full.pills_left, "zoom {zoom}, x {x}");
                }
            }
        }
    }
}

fn mark(col: u32) -> Mark {
    Mark {
        lane: 0,
        col,
        cx: f64::from(col) * 96.0,
        pills: 0.0,
        stashes: 0,
        label: 60.0,
        chip: None,
    }
}

#[test]
fn a_chip_alone_sits_under_its_star_with_its_whole_text() {
    let chip = Mark {
        chip: Some(150.0),
        ..mark(3)
    };
    let place = arrange(&[mark(0), chip, mark(6)], 96.0, None)[1];
    assert_eq!(
        place.chip,
        Some(ChipPlace {
            cx: chip.cx,
            width: 150.0,
            above: false
        })
    );
}

#[test]
fn a_chip_beside_a_label_moves_to_the_side_with_room() {
    let chip = Mark {
        chip: Some(150.0),
        ..mark(1)
    };
    let place = arrange(&[mark(0), chip], 96.0, None)[1].chip.unwrap();
    assert_eq!(place.width, 150.0);
    assert!(place.cx > chip.cx);
    // From the end of the label's text on.
    assert_eq!(place.cx - place.width / 2.0, 30.0 + GAP);
    // The working-changes node ends the room on its own row only.
    let node = |lane| arrange(&[mark(0), chip], 96.0, Some((lane, 192.0 - 18.0)))[1];
    let beside = node(0).chip.unwrap();
    assert_eq!(beside.cx + beside.width / 2.0, 192.0 - 18.0 - GAP);
    assert_eq!(node(1).chip, Some(place));
}

#[test]
fn a_tagged_merge_keeps_its_chip_below_and_shares_the_room() {
    let chip = |col| Mark {
        chip: Some(150.0),
        ..mark(col)
    };
    let tagged = Mark {
        pills: 40.0,
        ..chip(3)
    };
    let places = arrange(&[chip(2), tagged], 96.0, None);
    let [a, b] = [places[0].chip.unwrap(), places[1].chip.unwrap()];
    assert!(!a.above && !b.above);
    assert_eq!(b.cx - b.width / 2.0 - (a.cx + a.width / 2.0), GAP);
    // Without the tag, the odd column's chip goes above.
    assert!(
        arrange(&[chip(2), chip(3)], 96.0, None)[1]
            .chip
            .unwrap()
            .above
    );
}

#[test]
fn stash_markers_of_one_commit_stand_side_by_side_after_its_pills() {
    let m = Mark {
        pills: 60.0,
        stashes: 2,
        ..mark(2)
    };
    let place = arrange(&[m], 96.0, None)[0];
    let first = stash_centre(place.stash_left, 0);
    let second = stash_centre(place.stash_left, 1);
    assert!(first - STASH_REACH > m.cx + 30.0);
    assert!(second - first >= 2.0 * STASH_REACH);
}

#[test]
fn pills_move_aside_for_the_pills_before_them() {
    let pills = |col, pills| Mark { pills, ..mark(col) };
    // Room for both: each centred on its star.
    let apart = arrange(&[pills(1, 60.0), pills(2, 60.0)], 96.0, None);
    assert_eq!(apart[1].pills_left, 192.0 - 30.0);
    let close = arrange(&[pills(1, 120.0), pills(2, 100.0)], 96.0, None);
    assert_eq!(close[0].pills_left, 96.0 - 60.0);
    assert_eq!(close[1].pills_left, 96.0 + 60.0 + PILL_GAP);
    // But they never leave their star.
    let far = arrange(&[pills(1, 400.0), pills(2, 100.0)], 96.0, None);
    assert!(far[1].pills_left < 192.0);
}

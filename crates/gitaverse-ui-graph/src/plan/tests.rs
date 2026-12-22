// Plans are compared with the exact values the TS render computes.
#![allow(clippy::float_cmp, clippy::cast_precision_loss)]

use std::time::Instant;

use gitaverse_ui_model::graph::lineage;
use gitaverse_ui_model::{BranchRef, SizeBy, initial_state};

use super::*;
use crate::index::tests::synthetic;

fn demo() -> AppState {
    initial_state(false)
}

/// A viewport over the whole demo canvas.
fn everything(s: &AppState, index: &GraphIndex) -> Viewport {
    let m = GraphMetrics::new(s, index);
    Viewport {
        x: 0.0,
        y: 0.0,
        width: m.width,
        height: m.height,
    }
}

fn plan(s: &AppState, related: Option<&[bool]>, vp: Option<Viewport>) -> FramePlan {
    let index = GraphIndex::with_folds(&s.commits, &s.folds);
    let vp = vp.unwrap_or_else(|| everything(s, &index));
    plan_frame(
        PlanInput {
            s,
            index: &index,
            related,
            theme: &Theme::DARK,
            now_ms: 0,
        },
        vp,
    )
}

fn star<'a>(p: &'a FramePlan, id: &str) -> &'a StarPlan {
    p.stars.iter().find(|s| s.id == id).unwrap()
}

/// rust-coding-standards.md §15.5: one accessible row per commit, named by its summary,
/// author, relative date, refs and lane.
#[test]
fn a_star_is_named_by_summary_author_date_refs_and_lane() {
    assert_eq!(
        star_name(
            "Update Electron to 38",
            "Lena Fischer",
            "1 month ago",
            &["origin"],
            None,
            "main"
        ),
        "Update Electron to 38, Lena Fischer, 1 month ago, origin, lane main"
    );
    assert_eq!(
        star_name("Fix", "Ana", "2 days ago", &[], None, "develop"),
        "Fix, Ana, 2 days ago, lane develop"
    );
    assert_eq!(
        star_name(
            "Merge",
            "Ana",
            "2 days ago",
            &["v1"],
            Some("merged x, 2 commits"),
            "main"
        ),
        "Merge, Ana, 2 days ago, v1, merged x, 2 commits, lane main"
    );
    let s = demo();
    let p = plan(&s, None, None);
    let electron = star(&p, "c24");
    assert!(
        electron
            .name
            .starts_with("Update Electron to 38, Lena Fischer, ")
    );
    assert!(electron.name.ends_with(", lane main"), "{}", electron.name);
}

/// rust-coding-standards.md §15.5: each star knows its place in the whole history (its
/// accessible position in set), also when only part of a large history is planned.
#[test]
fn a_star_carries_its_place_in_the_whole_history() {
    let s = demo();
    let p = plan(&s, None, None);
    let mut ranks: Vec<usize> = p.stars.iter().map(|st| st.rank).collect();
    ranks.sort_unstable();
    assert_eq!(ranks, (0..s.commits.len()).collect::<Vec<_>>());
    let oldest = s.commits.iter().min_by_key(|c| c.col).unwrap();
    assert_eq!(star(&p, &oldest.id).rank, 0);

    let mut big = demo();
    big.commits = synthetic(20_000, 3).into();
    let index = GraphIndex::new(&big.commits);
    let m = GraphMetrics::new(&big, &index);
    let vp = Viewport {
        x: m.x(15_000.0) - 200.0,
        y: 0.0,
        width: 400.0,
        height: m.height,
    };
    let p = plan(&big, None, Some(vp));
    assert!(!p.stars.is_empty() && p.stars.len() < 100);
    for st in &p.stars {
        assert_eq!(st.rank, st.pos, "{}: one commit per column", st.id);
        assert!((14_990..15_010).contains(&st.rank));
    }
}

#[test]
fn every_visible_commit_is_a_star_sized_by_its_lines() {
    let s = demo();
    let p = plan(&s, None, None);
    assert_eq!(p.stars.len(), s.commits.len());
    for st in &p.stars {
        let c = s.commit(&st.id).unwrap();
        assert_eq!(st.size, node_size(c, None, SizeBy::Lines, p.metrics.g.star));
        assert!(st.size <= p.metrics.g.star);
        assert_eq!(st.opacity, 1.0);
        assert!(st.name.starts_with(&format!("{}, ", c.msg)), "{}", st.name);
        assert!(
            st.name
                .ends_with(&format!(", lane {}", s.lane_name(c.lane)))
        );
        assert_eq!(st.description, format!("Commit {}", short_sha(&c.id)));
    }
    // log(lines changed): the 3,550-line Electron update is bigger than a small commit.
    let big = star(&p, "c24");
    assert!(p.stars.iter().any(|st| st.size < big.size));
    // Zoom scales stars with the room a row has for them.
    let mut zoomed = s.clone();
    zoomed.zoom = 2.0;
    let pz = plan(&zoomed, None, None);
    assert!(pz.metrics.g.star > p.metrics.g.star);
    assert_eq!(
        star(&pz, "c24").size,
        node_size(
            s.commit("c24").unwrap(),
            None,
            SizeBy::Lines,
            pz.metrics.g.star
        )
    );
}

#[test]
fn hovering_a_commit_dims_everything_outside_its_lineage() {
    let mut s = demo();
    s.hover_node = Some("c24".to_owned());
    let index = GraphIndex::new(&s.commits);
    let mask = index.lineage(index.position("c24").unwrap());
    let p = plan(&s, Some(&mask), None);
    let related = lineage(&s.commits, "c24");
    for st in &p.stars {
        let expected = if related.contains(&st.id) {
            1.0
        } else {
            DIM_OPACITY
        };
        assert_eq!(st.opacity, expected, "{}", st.id);
    }
    assert!(star(&p, "c24").hovered);
    assert_eq!(star(&p, "c24").scale, 1.15);
    for e in &p.edges {
        let inside = related.contains(&e.child) && related.contains(&e.parent);
        assert_eq!(e.dim, !inside);
        assert_eq!(e.width, if inside { 2.0 } else { 1.4 });
        assert_eq!(e.glow_alpha, if inside { 0.6 } else { 0.0 });
    }
}

#[test]
fn search_dims_non_matching_stars_and_counts_matches() {
    let mut s = demo();
    s.search = "oauth".to_owned();
    let p = plan(&s, None, None);
    let search = Search::new(&s);
    assert_eq!(search.count_label(), "4 found");
    let lit = p.stars.iter().filter(|st| st.opacity == 1.0).count();
    assert_eq!(lit, 4);
    for e in &p.edges {
        let both = search.matches(s.commit(&e.child).unwrap())
            && search.matches(s.commit(&e.parent).unwrap());
        assert_eq!(e.dim, !both);
    }
    s.search = "  ".to_owned();
    assert_eq!(Search::new(&s).count_label(), "");
}

#[test]
fn hovering_a_lane_dims_other_lanes() {
    let mut s = demo();
    s.hover_lane = Some(2);
    let p = plan(&s, None, None);
    for st in &p.stars {
        let lane = s.commit(&st.id).unwrap().lane;
        assert_eq!(st.opacity, if lane == 2 { 1.0 } else { DIM_OPACITY });
    }
    for e in &p.edges {
        let (c, par) = (s.commit(&e.child).unwrap(), s.commit(&e.parent).unwrap());
        assert_eq!(e.dim, c.lane != 2 && par.lane != 2);
    }
    for st in &p.stashes {
        let lane = s.commit(&s.stashes[st.index].base).unwrap().lane;
        assert_eq!(st.alpha, if lane == 2 { 1.0 } else { 0.2 });
    }
}

#[test]
fn labels_hide_when_columns_are_too_narrow_except_for_the_selected_and_hovered_star() {
    let mut s = demo();
    // At 100 % every star has one, but for a merge whose chip says it merged.
    for st in &plan(&s, None, None).stars {
        assert_eq!(st.label.is_some(), st.chip.is_none(), "{}", st.id);
    }
    s.zoom = 0.5;
    s.sel = Selection::Commit("c24".to_owned());
    s.hover_node = Some("c17".to_owned());
    let p = plan(&s, None, None);
    for st in &p.stars {
        assert_eq!(
            st.label.is_some(),
            st.id == "c24" || st.id == "c17",
            "{}",
            st.id
        );
    }
    let label = star(&p, "c24").label.clone().unwrap();
    assert_eq!(
        label.stat,
        StarStat::Churn {
            add: "+1.9k".to_owned(),
            del: "−1.6k".to_owned()
        }
    );
    assert_eq!(label.width, p.metrics.g.cw - 8.0);
}

#[test]
fn merge_commits_are_labelled_merge_and_real_commits_still_loading_are_blank() {
    let mut s = demo();
    let merge = s
        .commits
        .iter()
        .find(|c| c.parents.len() > 1)
        .unwrap()
        .id
        .clone();
    s.commits.push(Commit {
        id: "a".repeat(40),
        lane: 1,
        col: 99,
        msg: "Loading".to_owned(),
        ..Commit::default()
    });
    let p = plan(&s, None, None);
    assert_eq!(
        star(&p, &merge).label.clone().unwrap().stat,
        StarStat::Merge
    );
    assert_eq!(
        star(&p, &"a".repeat(40)).label.clone().unwrap().stat,
        StarStat::Empty
    );
    // Its size arrives beside the history: the star and its label use it, and the commit list
    // (and so the graph index built from it) is not touched.
    let before = s.commits.clone();
    s.extras.edit(&"a".repeat(40), |e| {
        e.churn = Some(gitaverse_ui_model::Churn {
            add: 1200,
            del: 300,
            files: 4,
        });
    });
    let p = plan(&s, None, None);
    let loaded = star(&p, &"a".repeat(40));
    assert_eq!(
        loaded.label.clone().unwrap().stat,
        StarStat::Churn {
            add: "+1.2k".to_owned(),
            del: "−300".to_owned()
        }
    );
    let loading = plan(&demo(), None, None).metrics.g.star * 0.5;
    assert!(loaded.size > loading, "{} vs {loading}", loaded.size);
    assert!(gitaverse_ui_model::Shared::ptr_eq(&before, &s.commits));
}

#[test]
fn the_selected_star_grows_glows_and_gets_a_halo() {
    let mut s = demo();
    s.sel = Selection::Commit("c24".to_owned());
    let p = plan(&s, None, None);
    let st = star(&p, "c24");
    assert!(st.selected);
    assert_eq!(st.scale, 1.06);
    assert_eq!(st.glow, star_glow(st.size, true, false));
    let halo = p.halo.clone().unwrap();
    assert_eq!(halo.id, "c24");
    assert_eq!(halo.size, st.size + 12.0);
    assert_eq!((halo.cx, halo.cy), (st.cx, st.cy));
    s.sel = Selection::Wip;
    assert!(plan(&s, None, None).halo.is_none());
}

#[test]
fn glows_stay_modest_whatever_the_star_size() {
    assert_eq!(
        star_glow(32.0, false, false),
        Glow {
            blur: 14.0,
            spread: 0.0,
            alpha: f32::from(0x55_u8) / 255.0
        }
    );
    assert_eq!(star_glow(10.0, false, true).blur, 9.0);
    assert_eq!(star_glow(10.0, true, false).spread, 2.0);
}

#[test]
fn star_rings_reproduce_the_radial_gradient() {
    let lane = Rgba {
        r: 0.2,
        g: 0.6,
        b: 0.9,
        a: 1.0,
    };
    let core = Theme::DARK.core;
    let rings = star_rings(lane, core);
    assert!(rings.windows(2).all(|w| w[0].0 > w[1].0));
    assert!(rings.iter().all(|(r, _)| *r <= 0.5 && *r > 0.0));
    // The outer ring is faint, the centre is the white-hot core.
    assert!(rings[0].1.a < 0.2);
    let centre = rings.last().unwrap().1;
    assert!(centre.a > 0.99 && centre.r > lane.r);
    // Stacking the layers gives the gradient's opacity at the 42 % stop (0xAA).
    let mut composite = 0.0_f32;
    for (k, (_, c)) in rings.iter().enumerate() {
        composite = 1.0 - (1.0 - composite) * (1.0 - c.a);
        if RING_OFFSETS[k] <= 42.0 {
            assert!(composite > 0.66, "ring {k}: {composite}");
            break;
        }
    }
}

/// The light theme's core is 90 % white (`--core: rgba(255,255,255,0.9)`): the centre is still
/// painted white over the lane colour, not left out (the audit found no white core in light).
#[test]
fn the_light_theme_keeps_a_white_core() {
    let lane = Rgba {
        r: 0.34,
        g: 0.71,
        b: 0.91,
        a: 1.0,
    };
    let rings = star_rings(lane, Theme::LIGHT.core);
    let centre = rings.last().unwrap().1;
    assert!(centre.a > 0.8, "{centre:?}");
    assert!(centre.r > 0.8 && centre.g > 0.8, "{centre:?}");
}

#[test]
fn edges_take_the_child_lane_colour_unless_a_second_parent_crosses_lanes() {
    let s = demo();
    let p = plan(&s, None, None);
    let t = Theme::DARK;
    for e in &p.edges {
        let c = s.commit(&e.child).unwrap();
        let par = s.commit(&e.parent).unwrap();
        let first = c.parents.first() == Some(&par.id);
        let expected = if c.lane == par.lane || first {
            lane_color(&s, c.lane, &t)
        } else {
            lane_color(&s, par.lane, &t)
        };
        assert_eq!(e.color, expected, "{} -> {}", e.parent, e.child);
        assert_eq!((e.alpha, e.glow_alpha), (0.85, 0.26));
    }
}

#[test]
fn the_working_changes_node_sits_after_the_newest_commit_on_heads_lane() {
    let mut s = demo();
    let p = plan(&s, None, None);
    let w = p.wip.clone().unwrap();
    let m = &p.metrics;
    assert_eq!(w.cx, m.x(m.wip_col));
    assert_eq!(Some(w.cy), m.y(s.head));
    assert_eq!(w.title, "Working changes");
    let staged = s
        .wip
        .iter()
        .filter(|f| f.st != StageState::Unstaged)
        .count();
    assert_eq!(w.sub, format!("{} files · {staged} staged", s.wip.len()));
    assert!(w.selected);
    assert_eq!(w.icon(), IconName::Edit);
    let line = p.wip_line.unwrap();
    assert_eq!(line.to.x, w.cx - WIP_RADIUS);
    assert_eq!(line.dash, (2.0, 5.0));

    s.wip.clear();
    assert_eq!(plan(&s, None, None).wip.unwrap().title, "Clean");
}

/// In the narrowest graph the newest end shows the whole working-changes node, not its label
/// alone; a wider one is as before.
#[test]
fn a_narrow_view_ends_at_the_working_changes_node() {
    let m = plan(&demo(), None, None).metrics;
    let node = m.x(m.wip_col);
    for width in [150.0, 209.0, 250.0] {
        let left = node - WIP_REACH - m.max_scroll_x(width);
        assert!((10.0..=30.0).contains(&left), "{width}: {left}");
    }
    assert_eq!(m.max_scroll_x(600.0), m.width - 600.0);
}

#[test]
fn stashes_hang_above_their_base_commit() {
    let s = demo();
    let p = plan(&s, None, None);
    assert_eq!(p.stashes.len(), s.stashes.len());
    let first = &p.stashes[0];
    let base = star(&p, &s.stashes[0].base);
    // Right of the star's click area, or of its pills, and in the pills' line.
    assert!(first.centre.x > base.cx + base.target_size() / 2.0);
    if !base.pills.is_empty() {
        assert!(first.centre.x > base.pills_left + base.pills_width);
    }
    assert_eq!(first.centre.y, base.pills_top + 7.5);
    assert_eq!(first.label, format!("stash@{{0}}: {}", s.stashes[0].msg));
    assert_eq!(first.link.from.x, base.cx);
}

#[test]
fn pills_show_tags_remote_markers_and_branches_owned_by_other_lanes() {
    let mut s = demo();
    s.refs.push(BranchRef {
        name: "spike".to_owned(),
        at: "c24".to_owned(),
    });
    let p = plan(&s, None, None);
    let pills = &star(&p, "c24").pills;
    assert!(
        pills
            .iter()
            .any(|x| x.kind == PillKind::Remote && x.text == "origin")
    );
    assert!(
        pills
            .iter()
            .any(|x| x.kind == PillKind::Branch && x.text == "spike")
    );
    let tagged = s.commits.iter().find(|c| !c.tags.is_empty()).unwrap();
    assert!(
        star(&p, &tagged.id)
            .pills
            .iter()
            .any(|x| x.kind == PillKind::Tag && x.text == tagged.tags[0])
    );
    assert_eq!(PillKind::Tag.icon(), IconName::Sell);
    assert_eq!(PillKind::Remote.colors(&Theme::DARK).1, Theme::DARK.muted);
}

#[test]
fn each_chain_of_a_shared_merged_row_is_named_at_its_newest_commit() {
    let mut s = demo();
    // The lane with the most untagged commits as a row of merged history holding two chains.
    let untagged = |li: usize| -> Vec<String> {
        s.commits
            .iter()
            .filter(|c| c.lane == li && c.tags.is_empty())
            .map(|c| c.id.clone())
            .collect()
    };
    let li = (0..s.lanes.len())
        .max_by_key(|&li| untagged(li).len())
        .unwrap();
    let ids = untagged(li);
    assert!(ids.len() >= 2);
    let mut lanes = s.lanes.to_vec();
    lanes[li].kind = Some(gitaverse_ui_model::LaneKind::Merged);
    lanes[li].names = vec!["feature/login".to_owned(), "#12 fix/crash".to_owned()];
    lanes[li].tips = vec![ids[0].clone(), ids[1].clone()];
    s.lanes = lanes.into();
    let p = plan(&s, None, None);
    let merged = |id: &str| -> Vec<String> {
        star(&p, id)
            .pills
            .iter()
            .filter(|x| x.kind == PillKind::Merged)
            .map(|x| x.text.clone())
            .collect()
    };
    assert_eq!(merged(&ids[0]), ["feature/login"]);
    assert_eq!(merged(&ids[1]), ["#12 fix/crash"]);
    assert_eq!(PillKind::Merged.icon(), IconName::CallMerge);
}

#[test]
fn hidden_and_solo_lanes_leave_the_plan() {
    let mut s = demo();
    s.solo = Some(2);
    let p = plan(&s, None, None);
    assert_eq!(p.metrics.vis, vec![2]);
    assert!(p.stars.iter().all(|st| s.commit(&st.id).unwrap().lane == 2));
    s.solo = None;
    s.focus_head = true;
    let vis = plan(&s, None, None).metrics.vis;
    assert!(!vis.is_empty() && vis.iter().all(|&l| l == 1 || l == s.head));
}

#[test]
fn ticks_and_canvas_size_follow_the_geometry() {
    let s = demo();
    let p = plan(&s, None, None);
    let m = &p.metrics;
    assert_eq!(m.width, m.x(m.wip_col) + 220.0);
    assert_eq!(m.height, m.g.axis + m.vis.len() as f64 * m.g.lh + 12.0);
    assert_ne!(p.ticks.len(), 0);
    assert!(p.ticks.iter().all(|t| t.label.contains("20")));
}

/// The 100k-commit spike: a frame plans only what is on screen, so its size and cost do not
/// grow with the history.
#[test]
fn a_frame_of_a_hundred_thousand_commits_plans_only_the_viewport() {
    let mut s = demo();
    s.commits = synthetic(100_000, 8).into();
    s.stashes.clear();
    let started = Instant::now();
    let index = GraphIndex::new(&s.commits);
    let built = started.elapsed();
    let m = GraphMetrics::new(&s, &index);
    let vp = Viewport {
        x: m.max_scroll_x(1200.0),
        y: 0.0,
        width: 1200.0,
        height: m.height,
    };
    let started = Instant::now();
    let p = plan_frame(
        PlanInput {
            s: &s,
            index: &index,
            related: None,
            theme: &Theme::DARK,
            now_ms: 0,
        },
        vp,
    );
    let frame = started.elapsed();
    // About 1200 / 96 visible columns plus the margins: a few dozen stars, not 100,000.
    assert!(p.stars.len() < 40, "{} stars", p.stars.len());
    assert_ne!(p.stars.len(), 0);
    assert!(p.edges.len() < 120, "{} edges", p.edges.len());
    assert!(p.ticks.len() < 5);
    // Generous bounds for an unoptimised test build; release frames take well under 1 ms.
    assert!(frame.as_millis() < 200, "frame {frame:?}");
    assert!(built.as_secs() < 20, "index {built:?}");
}

/// The demo's c11 merged `feature/word-diff`, whose three commits are folded into it.
#[test]
fn a_merge_with_folded_work_shows_a_chip_in_place_of_its_label() {
    let s = demo();
    let p = plan(&s, None, None);
    let merge = star(&p, "c11");
    assert_eq!(merge.label, None, "the chip says it is a merge");
    let chip = merge.chip.as_ref().expect("a chip");
    assert!(chip.top > merge.cy);
    assert!(chip.width <= p.metrics.g.cw * 2.0 - 8.0);
    assert_eq!(chip.merge, "c11");
    assert!(
        chip.name == "feature/word-diff" && chip.tail.starts_with("· 3"),
        "{chip:?}"
    );
    assert_eq!(chip.title, "Show 3 commits merged from feature/word-diff");
    assert!(
        merge
            .name
            .ends_with(", merged feature/word-diff, 3 commits, lane develop"),
        "{}",
        merge.name
    );
    // Other merges keep their label; no other star has a chip.
    assert_eq!(
        star(&p, "c12").label.as_ref().map(|l| &l.stat),
        Some(&StarStat::Merge)
    );
    assert_eq!(p.stars.iter().filter(|st| st.chip.is_some()).count(), 1);
    // Folded commits have no star.
    assert!(p.stars.iter().all(|st| !st.id.starts_with('w')));
}

#[test]
fn a_selected_folded_commit_is_shown_on_its_merge() {
    let mut s = demo();
    s.sel = Selection::Commit("w2".to_owned());
    let p = plan(&s, None, None);
    assert!(star(&p, "c11").selected);
    assert_eq!(p.halo.as_ref().map(|h| h.id.as_str()), Some("c11"));
    assert_eq!(p.stars.iter().filter(|st| st.selected).count(), 1);
}

#[test]
fn search_finds_folded_commits_through_their_merge() {
    let mut s = demo();
    s.search = "tokenise".to_owned();
    let p = plan(&s, None, None);
    assert_eq!(star(&p, "c11").opacity, 1.0);
    assert_eq!(star(&p, "c12").opacity, DIM_OPACITY);
    assert_eq!(Search::new(&s).count_label(), "1 found");
}

/// Folding puts merges side by side: their chips take turns below and above the stars.
#[test]
fn chips_of_neighbouring_merges_take_turns_below_and_above_their_stars() {
    let mut s = demo();
    let mut folds = s.folds.to_vec();
    let mut commits = s.commits.to_vec();
    for id in ["c12", "c13"] {
        let c = commits.iter_mut().find(|c| c.id == id).unwrap();
        // Tags would take the room above the star.
        c.tags.clear();
        c.parents.push(format!("{id}-side"));
        c.lane = 2;
        folds.push(Fold {
            merge: id.to_owned(),
            name: "feature/a-rather-long-branch-name".to_owned(),
            named: true,
            commits: vec![Commit {
                id: format!("{id}-side"),
                ..Commit::default()
            }],
        });
    }
    for (col, id) in (10..).zip(["c11", "c12", "c13"]) {
        commits.iter_mut().find(|c| c.id == id).unwrap().col = col;
    }
    s.commits = commits.into();
    s.folds = folds.into();
    let p = plan(&s, None, None);
    let above = |id: &str| {
        let star = star(&p, id);
        star.chip.as_ref().unwrap().top < star.cy
    };
    assert_eq!(
        ["c11", "c12", "c13"].map(above),
        [false, true, false],
        "every second column goes above"
    );
}

/// A line that leaves a star downwards must not make its label hard to read.
#[test]
fn a_label_gets_a_ground_where_an_edge_goes_from_lane_to_lane() {
    let s = demo();
    let p = plan(&s, None, None);
    let mut both = [0, 0];
    for st in &p.stars {
        let Some(label) = &st.label else { continue };
        let c = s.commit(&st.id).unwrap();
        let leaves_down = s
            .commits
            .iter()
            .any(|k| k.parents.first() == Some(&c.id) && p.metrics.y(k.lane) > p.metrics.y(c.lane));
        if leaves_down {
            assert!(label.over_edge, "{}", st.id);
        }
        both[usize::from(label.over_edge)] += 1;
    }
    assert!(both[0] > 0 && both[1] > 0, "{both:?}");
}

/// Edges that pass wholly above or below the visible rows are not planned.
#[test]
fn edges_between_rows_out_of_sight_are_left_out() {
    let s = demo();
    let all = plan(&s, None, None);
    let mut vp = all.viewport;
    vp.height = all.metrics.row_top(1);
    let first_row = plan(&s, None, Some(vp));
    let on_first = all.metrics.vis[0];
    let expected = all
        .edges
        .iter()
        .filter(|e| {
            let lane = |id: &str| s.commit(id).unwrap().lane;
            lane(&e.child) == on_first || lane(&e.parent) == on_first
        })
        .count();
    assert!(expected > 0 && expected < all.edges.len());
    assert_eq!(first_row.edges.len(), expected);
}

#[test]
fn an_unnamed_fold_says_where_it_was_merged() {
    let mut s = demo();
    let mut folds = s.folds.to_vec();
    folds[0].name = "merged into develop".to_owned();
    folds[0].named = false;
    s.folds = folds.into();
    let p = plan(&s, None, None);
    let chip = star(&p, "c11").chip.as_ref().expect("a chip");
    assert_eq!(chip.title, "Show 3 commits merged into develop");
    assert_eq!(chip.name, "merged into develop");
    assert!(chip.tail.starts_with("· 3"));
}

#[test]
fn the_selected_lane_has_a_band_across_the_graph() {
    let mut s = demo();
    s.sel = Selection::Commit("c23".to_owned());
    let lane = s.commit("c23").map(|c| c.lane).unwrap();
    let p = plan(&s, None, None);
    let band = p.lane_band.expect("a band");
    assert_eq!(band.lane, lane);
    let k = p.metrics.vis.iter().position(|&li| li == lane).unwrap();
    assert_eq!(band.top, p.metrics.row_top(k));
    assert_eq!(band.height, p.metrics.g.lh);
    assert_eq!(band.color, lane_color(&s, lane, &Theme::DARK));
    // The working changes mark HEAD's lane.
    s.sel = Selection::Wip;
    assert_eq!(plan(&s, None, None).lane_band.map(|b| b.lane), Some(s.head));
    // A hidden lane has no band.
    s.sel = Selection::Commit("c23".to_owned());
    s.hidden.insert(lane, true);
    assert_eq!(plan(&s, None, None).lane_band, None);
}

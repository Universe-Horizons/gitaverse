//! `apps/desktop/src/model/model.test.ts`, `describe('graph')`.

use super::*;
use crate::demo::{self, files_for, make_commits, short_sha};

fn commits() -> Vec<Commit> {
    make_commits()
}

fn by_id(id: &str) -> Commit {
    commits()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no commit {id}"))
}

#[test]
fn computes_geometry_and_clamps_zoom() {
    let g = geometry(1.0);
    assert!((g.cw - 96.0).abs() < f64::EPSILON);
    assert!((g.lh - 46.0).abs() < f64::EPSILON);
    assert!((geometry(2.0).lh - (46.0_f64 * 1.3).round()).abs() < 1e-9);
    assert!((col_x(&g, 2.0) - (48.0 + 192.0)).abs() < f64::EPSILON);
    assert!((clamp_zoom(10.0) - 3.0).abs() < f64::EPSILON);
    assert!((clamp_zoom(0.1) - 0.5).abs() < f64::EPSILON);
}

#[test]
fn finds_lane_heads_and_lane_commits() {
    let commits = commits();
    assert_eq!(max_col(&commits), 26);
    assert_eq!(max_col(&[]), -1);
    assert_eq!(next_col(&commits), 27);
    assert_eq!(next_col(&[]), 0);
    assert_eq!(head_of(&commits, 2).map(|c| c.id.as_str()), Some("c22"));
    assert!(head_of(&commits, 99).is_none());
    assert_eq!(
        lane_commits(&commits, 5)
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["c15", "c21", "c26"]
    );
}

#[test]
fn a_row_is_low_and_grows_slower_than_the_columns() {
    let row = |zoom: f64| geometry(zoom).lh;
    assert!(row(MIN_ZOOM) < row(1.0) && row(1.0) < row(2.0) && row(2.0) < row(MAX_ZOOM));
    for zoom in [MIN_ZOOM, 0.7, 1.0, 1.6, 2.0, MAX_ZOOM] {
        let g = geometry(zoom);
        // The star leaves room above and below it, and does not reach the next column.
        assert!(
            g.star >= 10.0 && g.star <= g.lh - 26.0,
            "{zoom}: {}",
            g.star
        );
        assert!(g.star < g.cw / 2.0, "{zoom}: {}", g.star);
    }
}

#[test]
fn sizes_stars_by_the_logarithm_of_lines_or_files_up_to_the_largest() {
    let max = geometry(1.0).star;
    let size = |id: &str, by: SizeBy, max: f64| node_size(&by_id(id), None, by, max);
    // c12 is a merge: the smallest star there is.
    assert!((size("c12", SizeBy::Lines, max) - (max * 0.4).round()).abs() < f64::EPSILON);
    // c24 changes 3,550 lines: big, but not the biggest.
    let expected = (max * (0.4 + 0.6 * 3551_f64.log10() / 4.2)).round();
    assert!((size("c24", SizeBy::Lines, max) - expected).abs() < f64::EPSILON);
    assert!(size("c26", SizeBy::Lines, max) < size("c24", SizeBy::Lines, max));
    assert!((size("c3", SizeBy::Uniform, 50.0) - 29.0).abs() < f64::EPSILON);
    let files = f64::from(u32::try_from(files_for(&by_id("c3")).len()).unwrap());
    let expected = (max * (0.4 + 0.6 * (1.0 + files).log2() / 3.3)).round();
    assert!((size("c3", SizeBy::Files, max) - expected).abs() < f64::EPSILON);
    for c in commits() {
        for by in [SizeBy::Lines, SizeBy::Files, SizeBy::Uniform] {
            let n = node_size(&c, None, by, max);
            assert!(n <= max, "{} {by:?}: {n}", c.id);
            assert!(n >= 7.0, "{} {by:?}: {n}", c.id);
        }
    }
}

#[test]
fn a_big_commit_still_looks_bigger_than_a_small_one() {
    for zoom in [MIN_ZOOM, 1.0, MAX_ZOOM] {
        let size = |lines: u64| {
            let c = Commit {
                churn: Some(Churn {
                    add: lines,
                    del: 0,
                    files: 1,
                }),
                ..by_id("c3")
            };
            node_size(&c, None, SizeBy::Lines, geometry(zoom).star)
        };
        assert!(size(10_000) >= 1.5 * size(10), "zoom {zoom}");
        assert!(size(10) < size(300) && size(300) < size(10_000));
    }
}

#[test]
fn real_commits_whose_size_is_still_loading_get_a_neutral_small_star() {
    let real = Commit {
        id: "a".repeat(40),
        ..by_id("c3")
    };
    let size = |c: &Commit, loaded: Option<Churn>| node_size(c, loaded, SizeBy::Lines, 100.0);
    assert!((size(&real, None) - 49.0).abs() < f64::EPSILON);
    let churn = Churn {
        add: 1000,
        del: 0,
        files: 3,
    };
    let expected = (100.0 * (0.4 + 0.6 * 1001_f64.log10() / 4.2)).round();
    // Loaded beside the history (`AppState::extras`) or carried by the commit itself.
    assert!((size(&real, Some(churn)) - expected).abs() < f64::EPSILON);
    assert_eq!(size_class(&real, Some(churn)), "giant");
    let loaded = Commit {
        churn: Some(churn),
        ..real
    };
    assert!((size(&loaded, None) - expected).abs() < f64::EPSILON);
}

#[test]
fn classifies_stars_by_churn() {
    assert_eq!(size_class(&by_id("c12"), None), "merge");
    assert_eq!(size_class(&by_id("c24"), None), "supergiant");
    assert_eq!(size_class(&by_id("c8"), None), "giant");
    assert_eq!(size_class(&by_id("c26"), None), "main sequence");
    let loading = Commit {
        id: "b".repeat(40),
        ..by_id("c3")
    };
    assert_eq!(size_class(&loading, None), "");
}

#[test]
fn formats_thousands() {
    assert_eq!(kfmt(999), "999");
    assert_eq!(kfmt(1000), "1k");
    assert_eq!(kfmt(1650), "1.6k");
    assert_eq!(kfmt(12_345), "12k");
    assert_eq!(kfmt(12_500), "13k");
    assert_eq!(fmt_thousands(1004), "1,004");
    assert_eq!(fmt_thousands(48_213), "48,213");
    assert_eq!(fmt_thousands(999), "999");
    assert_eq!(fmt_thousands(1_234_567), "1,234,567");
}

fn named(name: &str, kind: Option<LaneKind>) -> Lane {
    Lane {
        name: name.to_owned(),
        kind,
        ..Lane::default()
    }
}

fn local(names: &[&str]) -> Vec<Lane> {
    names
        .iter()
        .map(|n| named(n, Some(LaneKind::Local)))
        .collect()
}

#[test]
fn chooses_visible_lanes() {
    let none = BTreeMap::new();
    let lanes = local(&["main", "a", "b", "c", "d", "e"]);
    let base = LaneVisibility {
        lanes: &lanes,
        hidden: &none,
        solo: None,
        focus_head: false,
        head: 2,
    };
    assert_eq!(visible_lanes(base), [0, 1, 2, 3, 4, 5]);
    let hidden: BTreeMap<usize, bool> = [(3, true)].into();
    assert_eq!(
        visible_lanes(LaneVisibility {
            hidden: &hidden,
            ..base
        }),
        [0, 1, 2, 4, 5]
    );
    assert_eq!(
        visible_lanes(LaneVisibility {
            solo: Some(4),
            ..base
        }),
        [4]
    );
    // Focus HEAD: HEAD's lane and the trunk lane (main, lane 0 in a real repository).
    assert_eq!(
        visible_lanes(LaneVisibility {
            focus_head: true,
            solo: Some(4),
            ..base
        }),
        [0, 2]
    );
    // The demo keeps its lane 1.
    let demo_lanes = demo::lanes();
    assert_eq!(
        visible_lanes(LaneVisibility {
            lanes: &demo_lanes,
            focus_head: true,
            head: 0,
            ..base
        }),
        [0, 1]
    );
}

#[test]
fn the_trunk_lane_is_the_first_main_line_branch_beside_head() {
    assert_eq!(trunk_lane(&local(&["main", "a", "b"]), 2), Some(0));
    assert_eq!(trunk_lane(&local(&["main", "develop", "b"]), 0), Some(1));
    assert_eq!(trunk_lane(&local(&["main", "a", "b"]), 0), None);
    let lanes = vec![
        named("topic", Some(LaneKind::Local)),
        named("origin/main", Some(LaneKind::Remote)),
    ];
    assert_eq!(trunk_lane(&lanes, 0), Some(1));
    // A merged row is never the trunk, whatever its name.
    let lanes = vec![
        named("topic", Some(LaneKind::Local)),
        named("main", Some(LaneKind::Merged)),
    ];
    assert_eq!(trunk_lane(&lanes, 0), None);
    assert_eq!(trunk_lane(&demo::lanes(), 0), Some(1));
    // A local branch ending in `/main` or `/dev` is not the trunk; a remote's `main` is.
    let lanes = vec![
        named("topic", Some(LaneKind::Local)),
        named("feature/main", Some(LaneKind::Local)),
        named("x/dev", Some(LaneKind::Local)),
        named("upstream/master", Some(LaneKind::Remote)),
    ];
    assert_eq!(trunk_lane(&lanes, 0), Some(3));
}

#[test]
fn the_selected_lane_follows_the_selection() {
    let mut s = crate::initial_state(false);
    s.sel = crate::state::Selection::Commit("c9".to_owned());
    let lane = s.commit("c9").map(|c| c.lane);
    assert_eq!(selected_lane(&s), lane);
    // A folded commit takes its merge's lane.
    let merge_lane = s.commit("c11").map(|c| c.lane);
    s.sel = crate::state::Selection::Commit("w1".to_owned());
    assert_eq!(selected_lane(&s), merge_lane);
    s.sel = crate::state::Selection::Wip;
    assert_eq!(selected_lane(&s), Some(s.head));
    s.sel = crate::state::Selection::Commit("nope".to_owned());
    assert_eq!(selected_lane(&s), None);
}

#[test]
fn the_second_line_says_what_a_lane_is() {
    let mut l = named("x", Some(LaneKind::Local));
    assert_eq!(ahead_behind_label(&l), "local only · ↑0");
    l.up = Some("u".to_owned());
    l.ahead = 2;
    l.behind = 1;
    assert_eq!(ahead_behind_label(&l), "↑2 ↓1");
    for (kind, label) in [
        (LaneKind::Remote, "remote only"),
        (LaneKind::Detached, "detached HEAD"),
        (LaneKind::Merged, "merged"),
        (LaneKind::Overflow, "branches without a lane"),
    ] {
        assert_eq!(ahead_behind_label(&named("x", Some(kind))), label);
    }
    l.note = Some("kept by a stash".to_owned());
    assert_eq!(ahead_behind_label(&l), "kept by a stash");
}

#[test]
fn lane_tooltips_and_descriptions_name_every_branch() {
    let mut local = named("feature/x", Some(LaneKind::Local));
    local.up = Some("u".to_owned());
    assert_eq!(
        lane_tooltip(&local),
        "feature/x\n↑0 ↓0\nClick: go to its newest commit · Double-click: checkout · \
         Drag onto another lane: merge or rebase"
    );
    assert_eq!(lane_description(&local, true), "HEAD · ↑0 ↓0");
    let merged = Lane {
        name: "a, b".to_owned(),
        names: vec!["a".to_owned(), "b".to_owned()],
        note: Some("merged · 2 branches".to_owned()),
        ..named("", Some(LaneKind::Merged))
    };
    assert_eq!(
        lane_tooltip(&merged),
        "a\nb\nmerged · 2 branches\nClick: go to the newest commit on the row · Shift+F10 or \
         right-click: go to one of them"
    );
    assert_eq!(
        lane_description(&merged, false),
        "merged · 2 branches, a, b"
    );
    let overflow = Lane {
        name: "p1, p2, p3".to_owned(),
        names: vec!["origin/p1".into(), "origin/p2".into(), "origin/p3".into()],
        note: Some("3 more remote branches".to_owned()),
        ..named("", Some(LaneKind::Overflow))
    };
    assert!(lane_tooltip(&overflow).starts_with("origin/p1\norigin/p2\norigin/p3\n3 more remote"));
    assert_eq!(
        lane_description(&overflow, false),
        "3 more remote branches, origin/p1, origin/p2, origin/p3"
    );
}

#[test]
fn collects_ancestors_and_descendants() {
    let commits = commits();
    let l = lineage(&commits, "c6");
    for id in ["c0", "c5", "c22", "c13"] {
        assert!(l.contains(id), "{id}");
    }
    // c7 (minimap) branches off c6 but is neither an ancestor nor a descendant of c9 (oauth).
    let oauth = lineage(&commits, "c9");
    assert!(oauth.contains("c25"));
    assert!(oauth.contains("c5"));
    assert!(!oauth.contains("c7"));
}

#[test]
fn draws_straight_fork_and_merge_edges() {
    let g = geometry(1.0);
    let p = |x, y| Point { x, y };
    assert_eq!(
        path_to_svg(&edge_path(&g, p(0.0, 10.0), p(96.0, 10.0), true)),
        "M0 10L96 10"
    );
    let fork = path_to_svg(&edge_path(&g, p(0.0, 10.0), p(300.0, 50.0), true));
    assert!(fork.starts_with("M0 10C"), "{fork}");
    assert!(fork.ends_with(" 96 50L300 50"), "{fork}");
    let merge = path_to_svg(&edge_path(&g, p(0.0, 10.0), p(300.0, 50.0), false));
    assert!(merge.starts_with("M0 10L204 10C"), "{merge}");
}

#[test]
fn places_one_tick_per_month() {
    let ticks = month_ticks(&geometry(1.0), &commits());
    assert_eq!(ticks[0].label, "Apr 2026");
    let labels: HashSet<&str> = ticks.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels.len(), ticks.len());
}

#[test]
fn marks_remote_tracking_commits() {
    let lanes = [
        Lane {
            name: "a".to_owned(),
            up: Some("origin/a".to_owned()),
            remote: Some("c1".to_owned()),
            upstream: Some("c1".to_owned()),
            ..Lane::default()
        },
        Lane {
            name: "b".to_owned(),
            ahead: 2,
            ..Lane::default()
        },
    ];
    assert_eq!(
        remote_markers(&lanes).get("c1").cloned(),
        Some(vec!["origin".to_owned(), "upstream".to_owned()])
    );
    assert_eq!(ahead_behind_label(&lanes[0]), "↑0 ↓0");
    assert_eq!(ahead_behind_label(&lanes[1]), "local only · ↑2");
    let with = |kind| Lane {
        kind: Some(kind),
        ..lanes[1].clone()
    };
    assert_eq!(ahead_behind_label(&with(LaneKind::Merged)), "merged");
    assert_eq!(ahead_behind_label(&with(LaneKind::Remote)), "remote only");
    assert_eq!(
        ahead_behind_label(&with(LaneKind::Detached)),
        "detached HEAD"
    );
}

#[test]
fn matches_commit_search_by_message_sha_prefix_and_author() {
    let c = by_id("c24");
    let name = |_: &str| "Lena Fischer".to_owned();
    let sha = |id: &str| short_sha(id);
    assert!(matches_search(&c, "", sha, name));
    assert!(matches_search(&c, "ELECTRON", sha, name));
    let prefix: String = short_sha("c24").chars().take(4).collect();
    assert!(matches_search(&c, &prefix, sha, name));
    assert!(matches_search(&c, "lena", sha, name));
    assert!(!matches_search(&c, "oauth", sha, name));
}

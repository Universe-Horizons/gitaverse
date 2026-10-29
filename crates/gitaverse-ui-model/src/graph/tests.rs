//! `apps/desktop/src/model/model.test.ts`, `describe('graph')`.

use super::*;
use crate::demo::{files_for, make_commits, short_sha};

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
    let g = geometry(1.0, Density::Comfortable);
    assert!((g.cw - 96.0).abs() < f64::EPSILON);
    assert!((g.lh - 128.0).abs() < f64::EPSILON);
    assert!((geometry(1.0, Density::Compact).lh - 104.0).abs() < f64::EPSILON);
    assert!((geometry(2.0, Density::Comfortable).lh - (128.0_f64 * 1.4).round()).abs() < 1e-9);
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
fn sizes_stars_by_the_logarithm_of_lines_or_files_capped_so_neighbours_never_touch() {
    let size = |id: &str, by: SizeBy, zoom: f64| node_size(&by_id(id), None, by, zoom);
    assert!((size("c12", SizeBy::Lines, 1.0) - 10.0).abs() < f64::EPSILON);
    // c24 changes 3,550 lines: big, but capped well below a 96 px column.
    let expected = (9.0 + 5.5 * 3551_f64.log10()).round();
    assert!((size("c24", SizeBy::Lines, 1.0) - expected).abs() < f64::EPSILON);
    assert!(size("c24", SizeBy::Lines, 1.0) <= MAX_STAR);
    assert!(size("c26", SizeBy::Lines, 1.0) < size("c24", SizeBy::Lines, 1.0));
    assert!((size("c3", SizeBy::Uniform, 2.0) - 32.0).abs() < f64::EPSILON);
    let files = f64::from(u32::try_from(files_for(&by_id("c3")).len()).unwrap());
    let expected = (9.0 + 7.0 * (1.0 + files).log2()).round();
    assert!((size("c3", SizeBy::Files, 1.0) - expected).abs() < f64::EPSILON);
    for c in commits() {
        for by in [SizeBy::Lines, SizeBy::Files, SizeBy::Uniform] {
            let n = node_size(&c, None, by, 1.0);
            assert!(n <= MAX_STAR, "{} {by:?}: {n}", c.id);
            assert!(n >= 9.0, "{} {by:?}: {n}", c.id);
        }
    }
}

#[test]
fn real_commits_whose_size_is_still_loading_get_a_neutral_small_star() {
    let real = Commit {
        id: "a".repeat(40),
        ..by_id("c3")
    };
    assert!((node_size(&real, None, SizeBy::Lines, 1.0) - 12.0).abs() < f64::EPSILON);
    let size = Churn {
        add: 1000,
        del: 0,
        files: 3,
    };
    let expected = (9.0 + 5.5 * 1001_f64.log10()).round();
    // Loaded beside the history (`AppState::extras`) or carried by the commit itself.
    assert!((node_size(&real, Some(size), SizeBy::Lines, 1.0) - expected).abs() < f64::EPSILON);
    assert_eq!(size_class(&real, Some(size)), "giant");
    let loaded = Commit {
        churn: Some(size),
        ..real
    };
    assert!((node_size(&loaded, None, SizeBy::Lines, 1.0) - expected).abs() < f64::EPSILON);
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

#[test]
fn chooses_visible_lanes() {
    let none = BTreeMap::new();
    let base = LaneVisibility {
        hidden: &none,
        solo: None,
        smart: false,
        head: 2,
    };
    assert_eq!(visible_lanes(6, base), [0, 1, 2, 3, 4, 5]);
    let hidden: BTreeMap<usize, bool> = [(3, true)].into();
    assert_eq!(
        visible_lanes(
            6,
            LaneVisibility {
                hidden: &hidden,
                ..base
            }
        ),
        [0, 1, 2, 4, 5]
    );
    assert_eq!(
        visible_lanes(
            6,
            LaneVisibility {
                solo: Some(4),
                ..base
            }
        ),
        [4]
    );
    assert_eq!(
        visible_lanes(
            6,
            LaneVisibility {
                smart: true,
                solo: Some(4),
                ..base
            }
        ),
        [1, 2]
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
    let g = geometry(1.0, Density::Comfortable);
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
    let ticks = month_ticks(&geometry(1.0, Density::Comfortable), &commits());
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
    assert_eq!(
        ahead_behind_label(&with(LaneKind::Merged)),
        "merged, branch deleted"
    );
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

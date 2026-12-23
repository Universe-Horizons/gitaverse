//! `apps/desktop/src/model/model.test.ts`, `describe('graph')`.

use super::*;
use crate::demo::{self, files_for, make_commits, short_sha};
use crate::history::geometry::{HistoryLayout, Pane};

fn commits() -> Vec<Commit> {
    make_commits()
}

fn by_id(id: &str) -> Commit {
    commits()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no commit {id}"))
}

/// The largest star at `zoom`.
fn largest(zoom: f64) -> f64 {
    HistoryLayout::new(Pane {
        zoom,
        width: 1000.0,
        columns: 1,
        years: false,
    })
    .star
}

#[test]
fn clamps_the_zoom() {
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
fn sizes_stars_by_the_logarithm_of_lines_or_files_up_to_the_largest() {
    let max = largest(1.0);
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
            node_size(&c, None, SizeBy::Lines, largest(zoom))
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
fn a_pill_says_how_its_branch_stands() {
    let mut l = named("x", Some(LaneKind::Local));
    assert_eq!(branch_state(&l), "local");
    l.ahead = 6;
    assert_eq!(branch_state(&l), "local ↑6");
    l.up = Some("u".to_owned());
    l.behind = 1;
    assert_eq!(branch_state(&l), "↑6 ↓1");
    l.ahead = 0;
    assert_eq!(branch_state(&l), "↓1");
    l.behind = 0;
    assert_eq!(branch_state(&l), "", "even with its upstream");
    for (kind, label) in [
        (LaneKind::Remote, "remote"),
        (LaneKind::Detached, "detached"),
        (LaneKind::Merged, "merged"),
        (LaneKind::Overflow, ""),
    ] {
        assert_eq!(branch_state(&named("x", Some(kind))), label);
    }
    l.note = Some("kept by a stash".to_owned());
    assert_eq!(branch_state(&l), "kept by a stash");
}

#[test]
fn a_branch_is_read_out_with_all_it_shows() {
    let mut l = named("feature/x", Some(LaneKind::Local));
    l.up = Some("u".to_owned());
    assert_eq!(
        branch_a11y("feature/x", &l, false),
        "feature/x, even with its upstream"
    );
    l.ahead = 2;
    l.behind = 1;
    l.pr = Some(42);
    assert_eq!(
        branch_a11y("feature/x", &l, true),
        "feature/x, HEAD, 2 ahead, 1 behind, pull request 42, checks failing"
    );
    assert_eq!(
        branch_tooltip("feature/x", &l, false),
        "feature/x, 2 ahead, 1 behind, pull request 42, checks failing\nDouble-click: checkout · \
         Drag onto another branch: merge or rebase · Right-click: more"
    );
    let local = named("notes", None);
    assert_eq!(branch_a11y("notes", &local, false), "notes, local only");
}

#[test]
fn a_shared_row_explains_itself_in_the_tooltip_only() {
    let merged = Lane {
        names: vec!["a".to_owned(), "b".to_owned()],
        note: Some("merged · 2 branches".to_owned()),
        ..named("a, b", Some(LaneKind::Merged))
    };
    assert_eq!(branch_state(&merged), "");
    assert_eq!(
        branch_tooltip("b", &merged, false),
        "b, merged · 2 branches\nRight-click: more"
    );
    let overflow = Lane {
        note: Some("3 more remote branches".to_owned()),
        ..named("p1, p2, p3", Some(LaneKind::Overflow))
    };
    assert_eq!(
        branch_a11y("origin/p2", &overflow, false),
        "origin/p2, 3 more remote branches"
    );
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

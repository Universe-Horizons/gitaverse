// Plans are compared with exact values.
#![allow(clippy::float_cmp)]

use std::time::Instant;

use gitaverse_ui_model::history::geometry::row_height;
use gitaverse_ui_model::{BranchRef, Churn, Lane, SizeBy, Stash, initial_state};

use super::*;
use crate::index::tests::synthetic;

fn demo() -> AppState {
    initial_state(false)
}

/// About as wide as the fonts of the rows.
pub(crate) fn measure(role: TextRole, text: &str) -> f64 {
    let each = match role {
        TextRole::Summary | TextRole::Folder => 6.6,
        TextRole::Title | TextRole::Name => 7.0,
        TextRole::Mono => 6.7,
        TextRole::Head => 6.0,
    };
    text.chars().map(|_| each).sum()
}

const TOP: View = View {
    scroll: Scroll {
        rows: 0.0,
        lanes: 0.0,
    },
    width: 1440.0,
    height: 4_000.0,
};

fn plan_at(s: &AppState, related: Option<&[bool]>, view: View) -> FramePlan {
    let history = History::of(s);
    let index = GraphIndex::new(&s.commits, &s.folds);
    plan_frame(
        PlanInput {
            s,
            history: &history,
            index: &index,
            related,
            theme: &Theme::DARK,
            clock: Clock {
                now_ms: DEMO_NOW,
                offset_minutes: &|_| 0,
            },
            measure: &measure,
        },
        view,
    )
}

fn plan(s: &AppState, related: Option<&[bool]>) -> FramePlan {
    plan_at(s, related, TOP)
}

fn star<'a>(p: &'a FramePlan, id: &str) -> &'a StarPlan {
    p.stars.iter().find(|s| s.id == id).unwrap()
}

fn row<'a>(p: &'a FramePlan, id: &str) -> &'a RowPlan {
    p.rows
        .iter()
        .find(|r| r.kind == RowKind::Commit(id.to_owned()))
        .unwrap()
}

fn wip_row(p: &FramePlan) -> &RowPlan {
    p.rows.iter().find(|r| r.kind == RowKind::Wip).unwrap()
}

/// What the names of a row say, the most important first.
fn names(row: &RowPlan) -> Vec<(&NameKind, &str)> {
    row.names
        .shown
        .iter()
        .map(|n| (&n.name.kind, n.name.text.as_str()))
        .collect()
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
    let p = plan(&s, None);
    let electron = &row(&p, "c24").label;
    assert!(electron.starts_with("Update Electron to 38, Lena Fischer, "));
    assert!(electron.ends_with(", lane main"), "{electron}");
}

/// One row per commit, the newest on top, below the working changes; each star stands in the
/// middle of its row.
#[test]
fn every_commit_has_a_row_and_the_newest_is_on_top() {
    let s = demo();
    let p = plan(&s, None);
    assert_eq!(p.rows[0].kind, RowKind::Wip);
    let commits: Vec<&str> = p
        .rows
        .iter()
        .filter_map(|r| match &r.kind {
            RowKind::Commit(id) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    let mut expected: Vec<&Commit> = s.commits.iter().collect();
    expected.sort_by_key(|c| std::cmp::Reverse(c.seq));
    assert_eq!(
        commits,
        expected.iter().map(|c| c.id.as_str()).collect::<Vec<_>>()
    );
    for (k, r) in p.rows.iter().enumerate() {
        assert_eq!(r.index, k);
        assert_eq!(r.top, f64::from(u32::try_from(k).unwrap()) * 28.0);
    }
    for st in &p.stars {
        let r = row(&p, &st.id);
        assert_eq!((st.row, st.cy), (r.index, r.top + 14.0));
        assert_eq!(r.description, format!("Commit {}", short_sha(&st.id)));
    }
}

#[test]
fn a_star_is_sized_by_its_lines_and_fits_its_row_at_every_zoom() {
    let mut s = demo();
    for zoom in [0.5, 1.0, 2.0, 3.0] {
        s.zoom = zoom;
        let p = plan(&s, None);
        assert_eq!(p.stars.len(), s.commits.len());
        for st in &p.stars {
            let c = s.commit(&st.id).unwrap();
            assert_eq!(st.size, node_size(c, None, SizeBy::Lines, p.layout.star));
            assert!(st.size <= row_height(zoom) - 8.0, "4 px above and below");
        }
        let big = star(&p, "c24").size;
        assert!(p.stars.iter().any(|st| st.size < big));
    }
}

/// The columns say what a person asks first: when, who, what and how much.
#[test]
fn a_row_has_the_time_the_author_the_summary_and_the_changes() {
    let s = demo();
    let p = plan(&s, None);
    let r = row(&p, "c24");
    let c = s.commit("c24").unwrap();
    assert_eq!(r.summary, "Update Electron to 38");
    assert_eq!(r.date, format_date_at(c.committed_at(), 0));
    let author = r.author.as_ref().unwrap();
    assert_eq!(
        (author.name.as_str(), author.initials.as_str()),
        ("Lena Fischer", "LF")
    );
    assert_eq!(
        r.stat,
        StarStat::Churn {
            add: "+1.9k".to_owned(),
            del: "−1.6k".to_owned()
        }
    );
    assert!(!r.muted);
    let mut by_files = s.clone();
    by_files.size_by = SizeBy::Files;
    assert!(matches!(
        &row(&plan(&by_files, None), "c24").stat,
        StarStat::Files(files) if files.ends_with(" files")
    ));
}

/// The committer's time decides, not the author's: a rebase does not move a commit back in time.
#[test]
fn the_time_is_the_one_of_the_commit() {
    let mut s = demo();
    let mut commits = s.commits.to_vec();
    let c = commits.iter_mut().find(|c| c.id == "c24").unwrap();
    c.committed = Some(DEMO_NOW - 60_000);
    let authored = c.ts;
    s.commits = commits.into();
    let r = row(&plan(&s, None), "c24").clone();
    assert_eq!(r.date, format_date_at(DEMO_NOW - 60_000, 0));
    assert!(r.label.contains(&relative_date(authored, DEMO_NOW)));
}

/// Whatever row is on top, it says its day.
#[test]
fn the_top_row_shows_its_day_wherever_the_list_stands() {
    let mut s = demo();
    s.commits = synthetic(200, 1).into();
    s.stashes.clear();
    for scroll in [
        28.0 * 40.0,
        28.0 * 40.0 + 5.0,
        28.0 * 40.0 + 20.0,
        28.0 * 47.0,
    ] {
        let view = View {
            scroll: Scroll {
                rows: scroll,
                lanes: 0.0,
            },
            height: 280.0,
            ..TOP
        };
        let p = plan_at(&s, None, view);
        // A row of which less than half shows leaves it to the next one.
        let first = p.rows.iter().find(|r| r.top >= -14.0).unwrap();
        assert!(first.time.is_day, "{scroll}: {:?}", first.time);
    }
}

#[test]
fn merges_are_muted_and_real_commits_still_loading_are_blank() {
    let mut s = demo();
    let id = "a".repeat(40);
    s.commits.push(Commit {
        id: id.clone(),
        lane: 1,
        seq: 99,
        msg: "Loading".to_owned(),
        ..Commit::default()
    });
    let p = plan(&s, None);
    assert_eq!(row(&p, "c12").stat, StarStat::Merge);
    assert!(row(&p, "c12").muted);
    assert_eq!(row(&p, &id).stat, StarStat::Empty);
    // Its size arrives beside the history: the star and its row use it, and the commit list
    // (and so the index built from it) is not touched.
    let before = s.commits.clone();
    s.extras.edit(&id, |e| {
        e.churn = Some(Churn {
            add: 1200,
            del: 300,
            files: 4,
        });
    });
    let p = plan(&s, None);
    assert_eq!(
        row(&p, &id).stat,
        StarStat::Churn {
            add: "+1.2k".to_owned(),
            del: "−300".to_owned()
        }
    );
    assert!(star(&p, &id).size > p.layout.star * 0.5);
    assert!(gitaverse_ui_model::Shared::ptr_eq(&before, &s.commits));
}

#[test]
fn hovering_a_star_dims_everything_outside_its_lineage() {
    let mut s = demo();
    s.hover_node = Some("c24".to_owned());
    let index = GraphIndex::new(&s.commits, &s.folds);
    let mask = index.lineage(index.position("c24").unwrap());
    let inside = |id: &str| mask[index.position(id).unwrap()];
    let p = plan(&s, Some(&mask));
    let (mut lit, mut dim) = (0, 0);
    for st in &p.stars {
        let (star, text) = if inside(&st.id) {
            lit += 1;
            (1.0, 1.0)
        } else {
            dim += 1;
            (DIM_OPACITY, DIM_TEXT)
        };
        assert_eq!(st.opacity, star, "{}", st.id);
        assert_eq!(row(&p, &st.id).opacity, text, "{}", st.id);
    }
    assert!(lit > 0 && dim > 0);
    assert_eq!(star(&p, "c24").scale, 1.15);
    for l in p.lines.iter().filter(|l| {
        matches!(
            l.link.kind,
            LinkKind::Branch | LinkKind::Start | LinkKind::Merge
        )
    }) {
        let on = [l.link.child, l.link.parent]
            .into_iter()
            .flatten()
            .all(|pos| mask[pos]);
        assert_eq!(l.width, if on { 2.0 } else { 1.4 });
        assert_eq!(l.glow_alpha, if on { 0.6 } else { 0.0 });
        assert_eq!(l.alpha, if on { 0.85 } else { 0.1 });
    }
}

#[test]
fn search_dims_what_does_not_match_and_counts_matches() {
    let mut s = demo();
    s.search = "oauth".to_owned();
    let p = plan(&s, None);
    assert_eq!(Search::new(&s).count_label(), "4 found");
    assert_eq!(p.stars.iter().filter(|st| st.opacity == 1.0).count(), 4);
    let texts = p.rows.iter().filter(|r| r.author.is_some());
    assert_eq!(texts.filter(|r| r.opacity == 1.0).count(), 4);
    assert_eq!(p.rows.len(), plan(&demo(), None).rows.len(), "no row goes");
    s.search = "  ".to_owned();
    assert_eq!(Search::new(&s).count_label(), "");
}

#[test]
fn pointing_at_a_branch_dims_the_other_lanes() {
    let mut s = demo();
    s.hover_lane = Some(2);
    let p = plan(&s, None);
    for st in &p.stars {
        let lane = s.commit(&st.id).unwrap().lane;
        assert_eq!(st.opacity, if lane == 2 { 1.0 } else { DIM_OPACITY });
    }
    for st in &p.stashes {
        let lane = s.commit(&s.stashes[st.index].base).unwrap().lane;
        assert_eq!(st.alpha, if lane == 2 { 1.0 } else { DIM_TEXT });
    }
}

#[test]
fn the_picked_row_has_a_band_and_its_star_a_ring() {
    let mut s = demo();
    s.sel = Selection::Commit("c24".to_owned());
    let p = plan(&s, None);
    let (r, st) = (row(&p, "c24"), star(&p, "c24"));
    assert!(r.selected);
    let band = r.band.unwrap();
    assert_eq!(
        (band.r, band.g, band.b),
        (st.color.r, st.color.g, st.color.b)
    );
    assert_eq!(p.rows.iter().filter(|r| r.band.is_some()).count(), 1);
    assert_eq!(st.scale, 1.06);
    assert_eq!(st.glow, star_glow(st.size, true, false));
    let halo = p.halo.clone().unwrap();
    assert_eq!((halo.id.as_str(), halo.cx, halo.cy), ("c24", st.cx, st.cy));
    assert!(halo.size > st.size);
    // The working changes have a band and a ring of their own.
    s.sel = Selection::Wip;
    let p = plan(&s, None);
    assert!(p.halo.is_none());
    assert!(wip_row(&p).band.is_some() && p.wip.unwrap().selected);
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

/// A branch that starts from another has its line in its own colour; a merge's line has the
/// colour of the branch that came in.
#[test]
fn a_line_has_the_colour_of_its_branch() {
    let s = demo();
    let p = plan(&s, None);
    let mut kinds = std::collections::HashSet::new();
    for l in &p.lines {
        let lane = |pos: Option<usize>| pos.map(|pos| s.commits[pos].lane);
        let expected = match l.link.kind {
            LinkKind::Branch | LinkKind::Start | LinkKind::Open | LinkKind::Hidden => {
                lane(l.link.child)
            }
            LinkKind::Merge => lane(l.link.parent),
            LinkKind::Wip | LinkKind::Stash => continue,
        };
        kinds.insert(format!("{:?}", l.link.kind));
        assert_eq!(l.color, lane_color(&s, expected.unwrap(), &Theme::DARK));
        assert_eq!((l.alpha, l.glow_alpha, l.dash), (0.85, 0.26, None));
    }
    assert_eq!(kinds.len(), 3, "the demo has all three: {kinds:?}");
}

#[test]
fn the_working_changes_are_the_first_row_in_heads_column() {
    let mut s = demo();
    let p = plan(&s, None);
    let (r, ring) = (wip_row(&p), p.wip.unwrap());
    assert_eq!((r.index, r.summary.as_str()), (0, "Working changes"));
    assert_eq!(r.time.text, "now");
    let staged = s
        .wip
        .iter()
        .filter(|f| f.st != StageState::Unstaged)
        .count();
    let note = format!("{} files · {staged} staged", s.wip.len());
    assert_eq!(r.note.as_deref(), Some(note.as_str()));
    assert_eq!(r.label, format!("Working changes, {note}"));
    assert_eq!(ring.icon(), IconName::Edit);
    // A dashed line leads straight down to HEAD's newest commit.
    let head = s.commits.iter().rfind(|c| c.lane == s.head).unwrap();
    assert_eq!(ring.cx, star(&p, &head.id).cx);
    let line = p
        .lines
        .iter()
        .find(|l| l.link.kind == LinkKind::Wip)
        .unwrap();
    assert!(line.dash.is_some());

    s.wip.truncate(1);
    let one = wip_row(&plan(&s, None)).note.clone().unwrap();
    assert!(one.starts_with("1 file · "), "{one}");
    s.wip.clear();
    assert_eq!(wip_row(&plan(&s, None)).label, "Working changes, none");
}

/// A branch that has just been made has no commit of its own: its name stands beside the working
/// changes.
#[test]
fn a_checked_out_branch_without_commits_is_named_beside_the_working_changes() {
    let mut s = demo();
    s.lanes.push(Lane {
        name: "feature/fresh".to_owned(),
        color: "#56B4E9".to_owned(),
        kind: Some(LaneKind::Local),
        ..Lane::default()
    });
    s.head = s.lanes.len() - 1;
    let p = plan(&s, None);
    let shown = names(wip_row(&p));
    assert_eq!(shown[0].1, "feature/fresh");
    assert_eq!(
        shown[0].0,
        &NameKind::Own {
            lane: s.head,
            head: true
        }
    );
}

#[test]
fn a_stash_has_the_row_above_the_commit_it_was_made_on() {
    let s = demo();
    let p = plan(&s, None);
    assert_eq!(p.stashes.len(), s.stashes.len());
    for (i, stash) in s.stashes.iter().enumerate() {
        let r = p.rows.iter().find(|r| r.kind == RowKind::Stash(i)).unwrap();
        let below = p.rows[r.index + 1..]
            .iter()
            .find(|r| matches!(r.kind, RowKind::Commit(_)))
            .unwrap();
        assert_eq!(below.kind, RowKind::Commit(stash.base.clone()));
        assert_eq!(r.summary, stash.msg);
        assert_eq!(r.label, format!("stash@{{{i}}}: {}", stash.msg));
        let mark = p.stashes.iter().find(|m| m.index == i).unwrap();
        assert_eq!(mark.cy, r.top + 14.0);
    }
    let dashed = p.lines.iter().filter(|l| l.link.kind == LinkKind::Stash);
    assert_eq!(dashed.count(), s.stashes.len());
}

/// The pill says how its branch stands, and beside it are the other names, in the order of their
/// importance.
#[test]
fn the_newest_commit_of_a_branch_has_its_pill_and_the_other_names() {
    let mut s = demo();
    let lane = s.head;
    let mut lanes = s.lanes.to_vec();
    lanes[lane].ahead = 2;
    lanes[lane].behind = 1;
    lanes[lane].up = Some("elsewhere".to_owned());
    lanes[lane].conflict = Some("main".to_owned());
    lanes[lane].pr = Some(42);
    let mut commits = s.commits.to_vec();
    let newest = commits.iter_mut().rfind(|c| c.lane == lane).unwrap();
    newest.tags = vec!["v9".to_owned()];
    let id = newest.id.clone();
    lanes[lane].remote = Some(id.clone());
    let name = lanes[lane].name.clone();
    s.lanes = lanes.into();
    s.commits = commits.into();
    s.refs.push(BranchRef {
        name: "spike".to_owned(),
        at: id.clone(),
    });
    let p = plan(&s, None);
    let r = row(&p, &id);
    assert_eq!(
        names(r),
        [
            (&NameKind::Own { lane, head: true }, name.as_str()),
            (&NameKind::Conflict { lane }, "1 conflict"),
            (&NameKind::PullRequest(42), "#42"),
            (&NameKind::State, "↑2 ↓1"),
            (&NameKind::Branch { shared: None }, "spike"),
            (&NameKind::Tag, "v9"),
            (&NameKind::Remote, "origin"),
        ]
    );
    let own = &r.names.shown[0].name;
    assert_eq!(
        own.label,
        format!("{name}, HEAD, 2 ahead, 1 behind, pull request 42, checks failing")
    );
    // Only the newest commit has the pill.
    let pills = p
        .rows
        .iter()
        .flat_map(|r| &r.names.shown)
        .filter(|n| matches!(n.name.kind, NameKind::Own { lane: l, .. } if l == lane));
    assert_eq!(pills.count(), 1);
}

/// The demo's branch of its second worktree. Its pill says where the branch is, wherever that
/// pill stands; merged work of the same name is no branch.
#[test]
fn a_branch_of_another_worktree_is_marked() {
    let mut s = demo();
    let branch = "feature/oauth-login";
    let lane = s.lanes.iter().position(|l| l.name == branch).unwrap();
    let marked = |s: &AppState| -> Vec<Name> {
        plan(s, None)
            .rows
            .into_iter()
            .flat_map(|r| r.names.shown)
            .map(|n| n.name)
            .filter(|n| n.elsewhere)
            .collect()
    };
    let pills = marked(&s);
    assert_eq!(pills.len(), 1);
    assert_eq!(pills[0].kind, NameKind::Own { lane, head: false });
    assert!(
        pills[0]
            .title
            .contains("\nChecked out in gitaverse-demo-oauth\nDrag onto")
    );
    assert!(
        pills[0]
            .label
            .ends_with(", checked out in gitaverse-demo-oauth")
    );
    s.lanes[lane].kind = Some(LaneKind::Merged);
    assert_eq!(marked(&s), Vec::new());
    // A branch at the newest commit of another one.
    let at = s.commits.iter().rfind(|c| c.lane == 0).unwrap().id.clone();
    s.refs.push(BranchRef {
        name: branch.to_owned(),
        at,
    });
    let pills = marked(&s);
    assert_eq!(pills.len(), 1);
    assert_eq!(pills[0].kind, NameKind::Branch { shared: None });
}

/// `origin` beside a branch that says it is even with it would say the same twice.
#[test]
fn a_branch_that_is_even_has_no_mark_of_its_remote() {
    let mut s = demo();
    let newest = s.commits.iter().rfind(|c| c.lane == 0).unwrap().id.clone();
    let mut lanes = s.lanes.to_vec();
    (lanes[0].ahead, lanes[0].behind) = (0, 0);
    lanes[0].up = Some(newest.clone());
    lanes[0].remote = Some(newest.clone());
    s.lanes = lanes.into();
    let remote = |s: &AppState| {
        names(row(&plan(s, None), &newest))
            .iter()
            .any(|(kind, _)| **kind == NameKind::Remote)
    };
    assert!(!remote(&s));
    s.lanes[0].ahead = 1;
    assert!(remote(&s));
}

/// `HEAD (1a2b3c4)` after the mark HEAD would say it twice.
#[test]
fn a_detached_head_is_named_by_its_commit() {
    let mut s = demo();
    let lane = s.head;
    s.lanes[lane].name = "HEAD (1a2b3c4)".to_owned();
    s.lanes[lane].kind = Some(LaneKind::Detached);
    s.lanes[lane].pr = None;
    s.lanes[lane].conflict = None;
    let newest = s.commits.iter().rfind(|c| c.lane == lane).unwrap();
    let id = newest.id.clone();
    let p = plan(&s, None);
    let shown = names(row(&p, &id));
    assert_eq!((shown[0].1, shown[1].1), ("1a2b3c4", "detached"));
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
    let mut lanes = s.lanes.to_vec();
    lanes[li].kind = Some(LaneKind::Merged);
    lanes[li].names = vec!["feature/login".to_owned(), "#12 fix/crash".to_owned()];
    lanes[li].tips = vec![ids[0].clone(), ids[1].clone()];
    s.lanes = lanes.into();
    let p = plan(&s, None);
    let own = |id: &str| names(row(&p, id)).first().map(|n| n.1.to_owned());
    assert_eq!(own(&ids[0]).as_deref(), Some("feature/login"));
    assert_eq!(own(&ids[1]).as_deref(), Some("#12 fix/crash"));
}

#[test]
fn hidden_and_solo_lanes_leave_no_gap() {
    let mut s = demo();
    s.solo = Some(2);
    let p = plan(&s, None);
    assert!(p.stars.iter().all(|st| s.commit(&st.id).unwrap().lane == 2));
    let tops: Vec<f64> = p.rows.iter().map(|r| r.top).collect();
    assert!(tops.windows(2).all(|w| w[1] - w[0] == 28.0));
    s.solo = None;
    s.focus_head = true;
    let p = plan(&s, None);
    assert!(!p.stars.is_empty() && p.stars.len() < s.commits.len());
}

/// The last row offers the older commits for as long as there are some.
#[test]
fn the_row_after_the_oldest_commit_loads_older_ones() {
    let mut s = demo();
    let p = plan(&s, None);
    assert_eq!(p.count, p.rows.len() + 1);
    assert_eq!(p.older, Some(p.rows.last().unwrap().top + 28.0));
    // Further up it is not on screen.
    let view = View {
        height: 200.0,
        ..TOP
    };
    assert_eq!(plan_at(&s, None, view).older, None);
    s.repo = Some(gitaverse_ui_model::RepoMeta {
        complete: true,
        ..repo()
    });
    let p = plan(&s, None);
    assert_eq!((p.older, p.count), (None, p.rows.len()));
}

fn repo() -> gitaverse_ui_model::RepoMeta {
    gitaverse_ui_model::RepoMeta {
        path: "/work/shop".to_owned(),
        name: "shop".to_owned(),
        head_name: "main".to_owned(),
        head_state: gitaverse_ui_model::HeadState::Branch,
        branches: Vec::new(),
        tags: Vec::new(),
        remotes: Vec::new(),
        operation: gitaverse_ui_model::RepoOperation {
            kind: gitaverse_ui_model::OperationKind::None,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: Vec::new(),
        journal: Vec::new(),
        complete: false,
    }
}

/// A lane whose newest commit has scrolled away has a mark that says whose line it is.
#[test]
fn lanes_that_come_from_above_have_a_mark_with_their_name() {
    let s = demo();
    assert_eq!(plan(&s, None).marks, [], "at the top every name shows");
    let view = View {
        scroll: Scroll {
            rows: 28.0 * 12.0,
            lanes: 0.0,
        },
        height: 280.0,
        ..TOP
    };
    let p = plan_at(&s, None, view);
    assert!(p.marks.len() > 1, "{:?}", p.marks);
    for m in &p.marks {
        let l = &s.lanes[m.lane];
        assert!(m.title.starts_with(l.name.as_str()), "{}", m.title);
        assert_eq!(m.color, lane_color(&s, m.lane, &Theme::DARK));
        let newest = s.commits.iter().rfind(|c| c.lane == m.lane).unwrap();
        assert_eq!(m.newest.as_ref(), Some(&newest.id));
        assert!((p.layout.lanes.x..p.layout.lanes.x + p.layout.lanes.width).contains(&m.x));
    }
}

/// A row of which a few pixels are left has no name to read: the mark is there already.
#[test]
fn the_mark_comes_when_more_than_half_of_the_row_is_gone() {
    let s = demo();
    let first = plan(&s, None).rows[1].clone();
    let marked = |hidden: f64| {
        let view = View {
            scroll: Scroll {
                rows: first.top + hidden,
                lanes: 0.0,
            },
            height: 280.0,
            ..TOP
        };
        let p = plan_at(&s, None, view);
        p.marks.iter().any(|m| m.lane == first.lane)
    };
    assert!(!marked(10.0));
    assert!(marked(20.0));
}

/// With many branches a star can be out of view sideways: its row says where it is.
#[test]
fn an_arrow_leads_to_a_star_that_is_out_of_view() {
    let s = crowded(60);
    let end = plan(&s, None).layout.max_lanes_scroll();
    assert!(end > 0.0);
    for lanes in [0.0, end / 2.0, end] {
        let p = plan_at(
            &s,
            None,
            View {
                scroll: Scroll { rows: 0.0, lanes },
                ..TOP
            },
        );
        let area = p.layout.lanes;
        let (left, right) = (area.x, area.x + area.width);
        let mut seen = 0;
        for st in &p.stars {
            let r = row(&p, &st.id);
            let arrow = p.arrows.iter().find(|a| a.y == st.cy);
            if (left..=right).contains(&st.cx) {
                assert_eq!(arrow, None, "{}", st.id);
                continue;
            }
            seen += 1;
            let arrow = arrow.unwrap();
            assert_eq!(arrow.right, st.cx > right);
            assert_eq!(arrow.color, r.color);
            assert!((left..=right).contains(&arrow.x));
            // The dotted line of the names ends before it.
            for l in p.leaders.iter().filter(|l| l.y == st.cy) {
                assert!(l.to < arrow.x);
            }
        }
        assert!(seen > 0, "{lanes}");
    }
}

#[test]
fn a_line_says_that_it_started_on_a_hidden_branch() {
    let mut s = demo();
    let base = |s: &AppState, pos: usize| {
        let parent = s.commits[pos].parents.first()?.clone();
        Some(s.commit(&parent)?.lane)
    };
    let (pos, hidden) = (0..s.commits.len())
        .find_map(|pos| {
            let from = base(&s, pos)?;
            (from != s.commits[pos].lane && from != s.head).then_some((pos, from))
        })
        .unwrap();
    s.hidden.insert(hidden, true);
    let history = History::of(&s);
    let place = history.place(pos).unwrap();
    let at = history.lane_at(place.column, place.row).unwrap();
    let title = line_title(&s, &at, &s.lanes[at.lane]);
    let expected = format!("\nStarted from {}, which is hidden", s.lanes[hidden].name);
    assert!(title.ends_with(&expected), "{title}");
    let p = plan(&s, None);
    assert!(
        p.lines
            .iter()
            .any(|l| l.link.child == Some(pos) && l.fade.is_some())
    );
    assert!(plan(&demo(), None).lines.iter().all(|l| l.fade.is_none()));
}

/// A repository with everything at once: long names, many lanes, big numbers.
fn crowded(lanes: usize) -> AppState {
    let mut s = demo();
    s.commits = synthetic(400, lanes)
        .into_iter()
        .map(|c| Commit {
            msg: format!(
                "{} with a summary that goes on for a while and then some",
                c.msg
            ),
            tags: if c.seq % 7 == 0 {
                vec!["v2026.12.1-rc.1".to_owned()]
            } else {
                Vec::new()
            },
            churn: Some(Churn {
                add: 1_234_567,
                del: 999_999,
                files: 1_200,
            }),
            ..c
        })
        .collect::<Vec<_>>()
        .into();
    let newest = |lane: usize| format!("s{}", (0..400).rev().find(|i| i % lanes == lane).unwrap());
    s.lanes = (0..lanes)
        .map(|k| Lane {
            name: format!("feature/a/deep/folder/a-rather-long-branch-name-number-{k}"),
            color: "#56B4E9".to_owned(),
            kind: Some(LaneKind::Local),
            ahead: 12,
            behind: 340,
            pr: (k % 3 == 0).then_some(1042),
            conflict: (k % 4 == 0).then(|| "main".to_owned()),
            remote: Some(newest(k)),
            ..Lane::default()
        })
        .collect::<Vec<_>>()
        .into();
    s.refs = vec![BranchRef {
        name: "another/branch-here".to_owned(),
        at: newest(0),
    }];
    s.folds = Vec::new().into();
    s.stashes = vec![Stash {
        base: newest(1 % lanes),
        msg: "a stash with quite a long message of its own".to_owned(),
        files: Vec::new(),
    }];
    s.head = 0;
    s
}

/// The boxes of text, names, lanes and changes never overlap: the plan gives each its room.
#[test]
fn nothing_overlaps_at_any_zoom_and_width() {
    for lanes in [1, 5, 50] {
        let mut s = crowded(lanes);
        for zoom in [0.5, 0.8, 1.0, 1.7, 2.0, 3.0] {
            s.zoom = zoom;
            for width in (360..=1512).step_by(64).map(f64::from) {
                let view = View {
                    width,
                    height: 900.0,
                    ..TOP
                };
                let p = plan_at(&s, None, view);
                let l = &p.layout;
                let at = format!("{lanes} lanes, zoom {zoom}, {width} px");
                for r in &p.rows {
                    // The summary and the names share the text's cell, with room between them.
                    let used = r.summary_width + r.names.width;
                    let gap = if r.names.shown.is_empty() {
                        0.0
                    } else {
                        NAMES_GAP
                    };
                    assert!(used + gap <= l.text.width + 0.01, "{at}: {r:?}");
                    let needs = measure(TextRole::Summary, &r.summary);
                    assert!(
                        r.summary_width >= (l.text.width * 0.45).min(needs) - 0.01
                            || r.kind == RowKind::Wip,
                        "{at}: the summary has {} of {}",
                        r.summary_width,
                        l.text.width
                    );
                    assert!(r.names.width <= width * 0.4, "{at}");
                    // Their own parts add up to the width the view gives them.
                    let n = &r.names;
                    let more = n
                        .more
                        .as_ref()
                        .map_or(0.0, |m| crate::names::more_width(&m.text, &measure));
                    let pills = n
                        .shown
                        .iter()
                        .filter(|n| {
                            !matches!(n.name.kind, NameKind::PullRequest(_) | NameKind::State)
                        })
                        .count();
                    let gaps = 5.0 * f64::from(u32::try_from(pills.saturating_sub(1)).unwrap());
                    let sum = n
                        .shown
                        .iter()
                        .map(crate::names::PlacedName::width)
                        .sum::<f64>()
                        + gaps
                        + more;
                    assert!((sum - n.width).abs() < 0.01, "{at}: {sum} in {}", n.width);
                }
                for st in &p.stars {
                    let half = st.size / 2.0;
                    let r = &p.rows[st.row];
                    assert!(st.cy - half >= r.top + 3.99, "{at}");
                    assert!(st.cy + half <= r.top + l.row - 3.99, "{at}");
                    // With all lanes in view, no star reaches into the text or the changes.
                    if l.max_lanes_scroll() <= 0.0 {
                        assert!(st.cx - half >= l.lanes.x, "{at}");
                        assert!(st.cx + half <= l.lanes.x + l.lanes.width + 0.01, "{at}");
                    }
                }
                for leader in &p.leaders {
                    assert!(leader.from >= l.text.x + l.text.width && leader.from < leader.to);
                }
            }
        }
    }
}

/// At the size of a laptop's window, the graph beside its panels shows enough of the history.
#[test]
fn a_laptop_window_shows_seventeen_commits_beside_the_open_panels() {
    let mut s = demo();
    s.commits = synthetic(300, 3).into();
    s.stashes.clear();
    let whole = |height: f64| {
        let view = View {
            width: 904.0,
            height,
            ..TOP
        };
        let p = plan_at(&s, None, view);
        p.stars
            .iter()
            .filter(|st| st.cy + p.layout.row / 2.0 <= height)
            .count()
    };
    // What `StackPane` leaves: 65 % of the 835 px under the toolbar less the line of titles, and
    // all of it less the header with the bottom pane hidden.
    assert!(whole(835.0 * 0.65 - 26.0) >= 17);
    assert!(whole(835.0 - 40.0 - 26.0) >= 26);
}

/// A frame plans only what is on screen, so its size and cost do not grow with the history.
#[test]
fn a_frame_of_a_hundred_thousand_commits_plans_only_the_viewport() {
    let mut s = demo();
    s.commits = synthetic(100_000, 8).into();
    s.stashes.clear();
    let started = Instant::now();
    let index = GraphIndex::new(&s.commits, &s.folds);
    let history = History::of(&s);
    let built = started.elapsed();
    let count = history.rows().len();
    assert!(count > 70_000, "{count} rows");
    for first in [0, count / 2, count - 30] {
        let rows = 28.0 * f64::from(u32::try_from(first).unwrap());
        let started = Instant::now();
        let p = plan_frame(
            PlanInput {
                s: &s,
                history: &history,
                index: &index,
                related: None,
                theme: &Theme::DARK,
                clock: Clock {
                    now_ms: DEMO_NOW,
                    offset_minutes: &|_| 0,
                },
                measure: &measure,
            },
            View {
                scroll: Scroll { rows, lanes: 0.0 },
                width: 1200.0,
                height: 800.0,
            },
        );
        let frame = started.elapsed();
        assert!((20..=30).contains(&p.rows.len()), "{} rows", p.rows.len());
        assert!(p.lines.len() < 120, "{} lines", p.lines.len());
        assert!(p.lines.iter().all(|l| l.path.len() < 5));
        // Generous bounds for an unoptimised test build; release frames take well under 1 ms.
        assert!(frame.as_millis() < 200, "frame {frame:?}");
    }
    assert!(built.as_secs() < 20, "index {built:?}");
}

/// The demo's c11 merged `feature/word-diff`, whose three commits are folded into it.
#[test]
fn a_merge_with_folded_work_shows_a_chip() {
    let s = demo();
    let p = plan(&s, None);
    let merge = row(&p, "c11");
    let chip = merge
        .names
        .shown
        .iter()
        .find(|n| n.name.kind == NameKind::Fold)
        .expect("a chip");
    assert_eq!(chip.name.text, "3 commits");
    assert_eq!(
        chip.name.label,
        "Show 3 commits merged from feature/word-diff"
    );
    assert!(
        merge
            .label
            .ends_with(", merged feature/word-diff, 3 commits, lane develop"),
        "{}",
        merge.label
    );
    assert_eq!(merge.stat, StarStat::Merge);
    let chips = p
        .rows
        .iter()
        .flat_map(|r| &r.names.shown)
        .filter(|n| n.name.kind == NameKind::Fold);
    assert_eq!(chips.count(), 1);
    // Folded commits have no row, and a chip alone has no line to the star.
    assert!(p.stars.iter().all(|st| !st.id.starts_with('w')));
    assert!(p.leaders.iter().all(|l| l.y != merge.top + 14.0));
}

#[test]
fn a_picked_folded_commit_is_shown_on_its_merge() {
    let mut s = demo();
    s.sel = Selection::Commit("w2".to_owned());
    let p = plan(&s, None);
    assert!(row(&p, "c11").selected);
    assert_eq!(p.halo.as_ref().map(|h| h.id.as_str()), Some("c11"));
    assert_eq!(p.rows.iter().filter(|r| r.selected).count(), 1);
}

#[test]
fn search_finds_folded_commits_through_their_merge() {
    let mut s = demo();
    s.search = "tokenise".to_owned();
    let p = plan(&s, None);
    assert_eq!(star(&p, "c11").opacity, 1.0);
    assert_eq!(star(&p, "c12").opacity, DIM_OPACITY);
    assert_eq!(Search::new(&s).count_label(), "1 found");
}

#[test]
fn an_unnamed_fold_says_where_it_was_merged() {
    let mut s = demo();
    let mut folds = s.folds.to_vec();
    folds[0].name = "merged into develop".to_owned();
    folds[0].named = false;
    s.folds = folds.into();
    let p = plan(&s, None);
    let shown = &row(&p, "c11").names.shown;
    let chip = shown.iter().find(|n| n.name.kind == NameKind::Fold);
    assert_eq!(
        chip.unwrap().name.label,
        "Show 3 commits merged into develop"
    );
}

#[test]
fn a_commit_without_a_message_says_so() {
    let mut s = demo();
    let mut commits = s.commits.to_vec();
    let at = commits.iter().position(|c| c.parents.len() == 1).unwrap();
    commits[at].msg = " ".to_owned();
    let id = commits[at].id.clone();
    s.commits = commits.into();
    let p = plan(&s, None);
    let row = row(&p, &id);
    assert_eq!((row.summary.as_str(), row.muted), ("(no message)", true));
    assert!(row.label.starts_with("(no message), "), "{}", row.label);
    let card = crate::tooltip::tip_content(&s, &id, DEMO_NOW).unwrap();
    assert_eq!(card.msg, "(no message)");
}

/// A branch that goes on after a merge: the line of the merge meets its line, where two glows on top
/// of each other would end with an edge.
#[test]
fn the_glow_of_a_line_that_meets_its_branch_fades_out() {
    let mut s = demo();
    let commit = |id: &str, lane, parents: &[&str], seq| Commit {
        id: id.to_owned(),
        lane,
        parents: parents.iter().map(|p| (*p).to_owned()).collect(),
        seq,
        ..Commit::default()
    };
    s.commits = vec![
        commit("m0", 0, &[], 0),
        commit("t1", 1, &["m0"], 1),
        commit("m3", 0, &["m0"], 2),
        commit("m4", 0, &["m3", "t1"], 3),
        commit("t2", 1, &["t1"], 4),
        commit("m5", 0, &["m4"], 5),
        commit("m6", 0, &["m5", "t2"], 6),
    ]
    .into();
    s.head = 0;
    s.stashes.clear();
    let position = |id: &str| s.commits.iter().position(|c| c.id == id);
    let merge = |p: &FramePlan, id: &str| {
        let of = |l: &&LinePlan| l.link.kind == LinkKind::Merge && l.link.child == position(id);
        p.lines
            .iter()
            .find(of)
            .cloned()
            .expect("the line of the merge")
    };
    let p = plan(&s, None);
    let (upper, lower) = (merge(&p, "m6"), merge(&p, "m4"));
    assert_eq!(upper.glow_parts(), (upper.path.clone(), Vec::new()));
    assert!(lower.link.joins < lower.link.to.row);
    let (whole, ending) = lower.glow_parts();
    assert_eq!((whole, ending), (Vec::new(), lower.path));
    // Lit down to its commit it goes on over the line of the branch.
    let lit = merge(&plan(&s, Some(&[true; 7])), "m4");
    assert_eq!(lit.glow_ends, None);

    // A longer way fades out over its last row only.
    let at = |x, y| Point { x, y };
    let long = LinePlan {
        path: vec![
            PathCommand::MoveTo(at(5.0, 0.0)),
            PathCommand::LineTo(at(5.0, 90.0)),
        ],
        glow_ends: Some(28.0),
        ..upper
    };
    assert_eq!(
        long.glow_parts(),
        (
            vec![
                PathCommand::MoveTo(at(5.0, 0.0)),
                PathCommand::LineTo(at(5.0, 62.0))
            ],
            vec![
                PathCommand::MoveTo(at(5.0, 62.0)),
                PathCommand::LineTo(at(5.0, 90.0))
            ]
        )
    );
}

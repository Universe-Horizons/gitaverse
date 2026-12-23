//! Port of `apps/desktop/electron/repo/layout.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: the assertions read as the TS ones"
)]

use std::sync::atomic::{AtomicI64, Ordering};

use gitaverse_api::{
    CommitSummaryDto, HeadStateDto, OperationStateDto, RefDto, RefsCountsDto, RefsGenerationsDto,
    RefsViewDto, RemoteRefsDto, StashDto, StatusDto, StatusEntryDto,
};
use gitaverse_domain::{
    ConflictKind, HeadKind, RefObjectType, RefTrack, Signature, StatusCode, StatusModes,
    UntrackedMode,
};
use gitaverse_ui_model::history::{History, HistoryInput};
use gitaverse_ui_model::{
    BranchRef, FileStatus, HeadState, LaneKind, LocalBranch, OperationKind, RemoteBranches,
    RepoOperation, RepoSnapshot, StageState, Stash, WipFile,
};

use super::*;

fn oid(n: u64) -> String {
    format!("{n:040x}")
}

static T: AtomicI64 = AtomicI64::new(1_700_000_000);

fn c_with(n: u64, parents: &[u64], subject: &str, email: &str) -> CommitSummaryDto {
    let t = T.fetch_add(60, Ordering::SeqCst) + 60;
    CommitSummaryDto {
        oid: oid(n),
        parents: parents.iter().map(|p| oid(*p)).collect(),
        author: Signature {
            name: if email == "ana@example.dev" {
                "Ana Ruiz"
            } else {
                "Kenji Mori"
            }
            .to_owned(),
            email: email.to_owned(),
            time: t,
            offset_minutes: 0,
        },
        committed: Some(t),
        subject: subject.to_owned(),
    }
}

fn c(n: u64, parents: &[u64]) -> CommitSummaryDto {
    c_with(n, parents, &format!("c{n}"), "ana@example.dev")
}

fn ref_(name: &str, n: u64) -> RefDto {
    RefDto {
        name: name.to_owned(),
        oid: oid(n),
        object_type: RefObjectType::Commit,
        peeled: None,
        is_head: false,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    }
}

fn head_branch(r: &str, n: u64) -> HeadStateDto {
    HeadStateDto {
        kind: HeadKind::Branch,
        ref_name: Some(r.to_owned()),
        oid: Some(oid(n)),
    }
}

fn refs_view(head: HeadStateDto) -> RefsViewDto {
    RefsViewDto {
        head,
        local: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        stashes: Vec::new(),
        counts: RefsCountsDto {
            local: 0,
            remote: 0,
            tags: 0,
            stashes: 0,
        },
        generations: RefsGenerationsDto {
            refs: 0,
            head: 0,
            stash: 0,
        },
    }
}

fn default_refs() -> RefsViewDto {
    refs_view(head_branch("refs/heads/main", 1))
}

fn clean_status() -> StatusDto {
    StatusDto {
        head: HeadStateDto {
            kind: HeadKind::Branch,
            ref_name: Some("refs/heads/main".to_owned()),
            oid: None,
        },
        upstream: None,
        entries: Vec::new(),
        stash_count: None,
        operation: OperationStateDto::None,
        untracked_mode: UntrackedMode::All,
        truncated: false,
    }
}

fn entry(path: &str, index: StatusCode, worktree: StatusCode) -> StatusEntryDto {
    StatusEntryDto {
        path: path.to_owned(),
        orig_path: None,
        index,
        worktree,
        submodule: None,
        modes: StatusModes {
            head: "100644".to_owned(),
            index: "100644".to_owned(),
            worktree: "100644".to_owned(),
        },
        conflict: None,
        path_lossy: false,
    }
}

/// Newest first, like `git log --date-order`.
fn history(cs: Vec<CommitSummaryDto>) -> Vec<CommitSummaryDto> {
    cs.into_iter().rev().collect()
}

fn build(commits: &[CommitSummaryDto], refs: &RefsViewDto, status: &StatusDto) -> RepoSnapshot {
    build_with(commits, true, refs, status, "/x")
}

/// [`build`] with "Show merged work" on.
fn build_shown(commits: &[CommitSummaryDto], refs: &RefsViewDto) -> RepoSnapshot {
    build_snapshot(LayoutInput {
        repo_id: "r1",
        path: "/x",
        commits,
        complete: true,
        refs,
        status: &clean_status(),
        journal: Vec::new(),
        show_merged: true,
    })
}

fn build_with(
    commits: &[CommitSummaryDto],
    complete: bool,
    refs: &RefsViewDto,
    status: &StatusDto,
    path: &str,
) -> RepoSnapshot {
    build_snapshot(LayoutInput {
        repo_id: "r1",
        path,
        commits,
        complete,
        refs,
        status,
        journal: Vec::new(),
        show_merged: false,
    })
}

fn lane_names(s: &RepoSnapshot) -> Vec<&str> {
    s.lanes.iter().map(|l| l.name.as_str()).collect()
}

fn lane_at(s: &RepoSnapshot, n: u64) -> Option<usize> {
    s.commits.iter().find(|x| x.id == oid(n)).map(|x| x.lane)
}

fn lane_name(s: &RepoSnapshot, n: u64) -> Option<&str> {
    lane_at(s, n)
        .and_then(|i| s.lanes.get(i))
        .map(|l| l.name.as_str())
}

// --- helpers ------------------------------------------------------------------------------------

#[test]
fn shortens_ref_names_and_builds_initials() {
    assert_eq!(short_ref("refs/heads/feature/x"), "feature/x");
    assert_eq!(short_ref("refs/remotes/origin/main"), "origin/main");
    assert_eq!(short_ref("refs/tags/v1"), "v1");
    assert_eq!(initials_of("Ana Ruiz"), "AR");
    assert_eq!(initials_of("kenji.mori"), "KM");
    assert_eq!(initials_of("priya"), "PR");
    assert_eq!(initials_of(""), "?");
}

#[test]
fn gives_trunk_branches_fixed_colours_and_others_a_stable_one() {
    assert_eq!(lane_color("main"), LANE_COLORS[0]);
    assert_eq!(lane_color("origin/master"), LANE_COLORS[0]);
    assert_eq!(lane_color("develop"), LANE_COLORS[1]);
    assert_eq!(lane_color("feature/x"), lane_color("feature/x"));
    assert!(![LANE_COLORS[0], LANE_COLORS[1]].contains(&lane_color("feature/x")));
}

#[test]
fn maps_status_entries_to_staged_unstaged_and_partial_files() {
    use StatusCode::{Added, Deleted, Ignored, Modified, Unmerged, Unmodified, Untracked};
    let mut conflict = entry("conflict.ts", Unmerged, Unmerged);
    conflict.conflict = Some(ConflictKind::BothModified);
    let status = StatusDto {
        entries: vec![
            entry("staged.ts", Modified, Unmodified),
            entry("both.ts", Modified, Modified),
            entry("work.ts", Unmodified, Modified),
            entry("new.ts", Untracked, Untracked),
            entry("added.ts", Added, Unmodified),
            entry("gone.ts", Unmodified, Deleted),
            entry("ignored.log", Ignored, Ignored),
            conflict,
        ],
        ..clean_status()
    };
    let w = |p: &str, s, st| WipFile {
        p: p.to_owned(),
        s,
        st,
    };
    assert_eq!(
        wip_files(&status),
        vec![
            w("staged.ts", FileStatus::Modified, StageState::Staged),
            w("both.ts", FileStatus::Modified, StageState::Partial),
            w("work.ts", FileStatus::Modified, StageState::Unstaged),
            w("new.ts", FileStatus::Added, StageState::Unstaged),
            w("added.ts", FileStatus::Added, StageState::Staged),
            w("gone.ts", FileStatus::Deleted, StageState::Unstaged),
            w("conflict.ts", FileStatus::Copied, StageState::Unstaged),
        ]
    );
    let x = StatusDto {
        entries: vec![entry("x", Unmerged, Unmerged)],
        ..clean_status()
    };
    assert_eq!(conflicted_paths(&x), vec!["x".to_owned()]);
}

#[test]
fn reports_the_operation_in_progress() {
    let none = |kind| RepoOperation {
        kind,
        current: None,
        total: None,
        onto: None,
    };
    assert_eq!(operation_of(&clean_status()), none(OperationKind::None));
    let rebase = StatusDto {
        operation: OperationStateDto::Rebase {
            interactive: false,
            current: Some(2),
            total: Some(3),
            onto: Some("abc".to_owned()),
            head_name: None,
        },
        ..clean_status()
    };
    assert_eq!(
        operation_of(&rebase),
        RepoOperation {
            kind: OperationKind::Rebase,
            current: Some(2),
            total: Some(3),
            onto: Some("abc".to_owned()),
        }
    );
    let merge = StatusDto {
        operation: OperationStateDto::Merge { heads: Vec::new() },
        ..clean_status()
    };
    assert_eq!(operation_of(&merge), none(OperationKind::Merge));
}

// --- buildSnapshot ------------------------------------------------------------------------------

#[test]
fn gives_each_branch_a_lane_by_first_parents_oldest_commits_first() {
    // main: 1 - 2 - 5(merge of 4)   feature: 2 - 3 - 4
    let commits = history(vec![
        c(1, &[]),
        c(2, &[1]),
        c(3, &[2]),
        c(4, &[3]),
        c_with(5, &[2, 4], "Merge feature", "ana@example.dev"),
    ]);
    let mut main = ref_("refs/heads/main", 5);
    main.is_head = true;
    let refs = RefsViewDto {
        local: vec![main, ref_("refs/heads/feature", 4)],
        ..refs_view(head_branch("refs/heads/main", 5))
    };
    let snap = build_with(
        &commits,
        true,
        &refs,
        &clean_status(),
        "/home/ana/code/demo",
    );
    assert_eq!(snap.name, "demo");
    assert_eq!(lane_names(&snap), ["main", "feature"]);
    assert_eq!(snap.head, 0);
    assert_eq!(snap.head_name, "main");
    assert_eq!(
        [1, 2, 5].map(|n| lane_at(&snap, n)),
        [Some(0), Some(0), Some(0)]
    );
    assert_eq!([3, 4].map(|n| lane_at(&snap, n)), [Some(1), Some(1)]);
    assert_eq!(
        snap.commits.iter().map(|x| x.seq).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    assert_eq!(snap.commits[0].ts, commits[4].author.time * 1000);
    let ana = &snap.authors["ana@example.dev"];
    assert_eq!(ana.name, "Ana Ruiz");
    assert_eq!(ana.initials.as_deref(), Some("AR"));
    assert!(snap.complete);
    assert_eq!(snap.loaded, 5);
}

/// main: 1 - 2 - 4 (merge of 3) - 5 - 7 (merge of 6); 3 and 6 belong to deleted branches.
fn two_merged_branches() -> (Vec<CommitSummaryDto>, RefsViewDto) {
    let commits = history(vec![
        c(1, &[]),
        c(2, &[1]),
        c(3, &[2]),
        c_with(4, &[2, 3], "Merge branch 'feature/a'", "ana@example.dev"),
        c(5, &[4]),
        c(6, &[5]),
        c_with(
            7,
            &[5, 6],
            "Merge pull request #5 from acme/fix/b",
            "ana@example.dev",
        ),
    ]);
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 7)],
        ..refs_view(head_branch("refs/heads/main", 7))
    };
    (commits, refs)
}

#[test]
fn folds_merged_and_deleted_branches_into_their_merge_commits() {
    let (commits, refs) = two_merged_branches();
    let snap = build(&commits, &refs, &clean_status());
    assert_eq!(lane_names(&snap), ["main"]);
    // The folded commits leave the graph; the columns close up.
    let drawn: Vec<(String, u32)> = snap.commits.iter().map(|x| (x.id.clone(), x.seq)).collect();
    assert_eq!(
        drawn,
        [
            (oid(1), 0),
            (oid(2), 1),
            (oid(4), 2),
            (oid(5), 3),
            (oid(7), 4)
        ]
    );
    assert_eq!(snap.loaded, 7);
    let folds: Vec<(&str, &str, Vec<&str>)> = snap
        .folds
        .iter()
        .map(|f| {
            (
                f.merge.as_str(),
                f.name.as_str(),
                f.commits.iter().map(|x| x.id.as_str()).collect(),
            )
        })
        .collect();
    let (o3, o4, o6, o7) = (oid(3), oid(4), oid(6), oid(7));
    assert_eq!(
        folds,
        [
            (o4.as_str(), "feature/a", vec![o3.as_str()]),
            (o7.as_str(), "#5 fix/b", vec![o6.as_str()]),
        ]
    );
    // A folded commit sits at its merge: a jump to it scrolls there.
    assert_eq!(
        (snap.folds[0].commits[0].seq, snap.folds[0].commits[0].lane),
        (2, 0)
    );
    assert_eq!(snap.head, 0);
    assert_eq!(snap.branches[0].lane, Some(0));
}

#[test]
fn with_merged_work_shown_deleted_branches_share_lanes_named_after_them() {
    let (commits, refs) = two_merged_branches();
    let snap = build_shown(&commits, &refs);
    assert_eq!(lane_names(&snap), ["main", "feature/a, #5 fix/b"]);
    assert_eq!(snap.lanes[1].kind, Some(LaneKind::Merged));
    assert_eq!(snap.lanes[1].names, ["feature/a", "#5 fix/b"]);
    assert_eq!(snap.lanes[1].note.as_deref(), Some("merged · 2 branches"));
    assert!(snap.folds.is_empty());
    assert_eq!(snap.commits.len(), 7);
    // Both side branches share one lane: they do not overlap in time.
    assert_eq!(lane_at(&snap, 3), Some(1));
    assert_eq!(lane_at(&snap, 6), Some(1));
}

#[test]
fn history_no_merge_reaches_keeps_a_lane_and_live_branches_stay() {
    // 3 is only tagged (no merge brought it in); topic (5) is a live branch merged by 4.
    let commits = history(vec![
        c(1, &[]),
        c(2, &[1]),
        c(3, &[2]),
        c(5, &[2]),
        c_with(4, &[2, 5], "Merge branch 'topic'", "ana@example.dev"),
    ]);
    let mut v1 = ref_("refs/tags/v1", 3);
    v1.object_type = RefObjectType::Commit;
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 4), ref_("refs/heads/topic", 5)],
        tags: vec![v1],
        ..refs_view(head_branch("refs/heads/main", 4))
    };
    let snap = build(&commits, &refs, &clean_status());
    assert!(snap.folds.is_empty());
    assert_eq!(lane_names(&snap), ["main", "topic", "tag v1"]);
    assert_eq!(lane_name(&snap, 5), Some("topic"));
    assert_eq!(lane_name(&snap, 3), Some("tag v1"));
    assert_eq!(
        snap.lanes[2].note.as_deref(),
        Some("tagged, not on a branch")
    );
}

#[test]
fn caps_merged_lanes_overlapping_chains_still_get_a_lane() {
    // MAX_MERGED_LANES + 1 side branches that all overlap: 1 is the base, each i merges at the end.
    let n = MAX_MERGED_LANES as u64 + 1;
    let base = c(1, &[]);
    let sides: Vec<CommitSummaryDto> = (0..n).map(|i| c(10 + i, &[1])).collect();
    let mut merges = Vec::new();
    let mut prev = 1;
    for i in 0..n {
        merges.push(c(100 + i, &[prev, 10 + i]));
        prev = 100 + i;
    }
    let mut all = vec![base];
    all.extend(sides);
    all.extend(merges);
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", prev)],
        ..refs_view(head_branch("refs/heads/main", prev))
    };
    let shown = build_shown(&history(all.clone()), &refs);
    assert_eq!(
        shown
            .lanes
            .iter()
            .filter(|l| l.kind == Some(LaneKind::Merged))
            .count(),
        MAX_MERGED_LANES
    );
    assert!(shown.commits.iter().all(|x| x.lane < shown.lanes.len()));
    // Folded, every side branch goes into its merge and no lane is left.
    let folded = build(&history(all), &refs, &clean_status());
    assert_eq!(folded.lanes.len(), 1);
    assert_eq!(folded.folds.len(), MAX_MERGED_LANES + 1);
    // Their messages name nothing: each is named after the lane it was merged into.
    assert!(
        folded
            .folds
            .iter()
            .all(|f| f.name == "merged into main" && !f.named)
    );
}

#[test]
fn orders_primary_branches_first_and_shows_tracked_remotes_as_markers() {
    let commits = history(vec![c(1, &[]), c(2, &[1]), c(3, &[2]), c(4, &[1])]);
    let mut topic = ref_("refs/heads/topic", 4);
    topic.is_head = true;
    let mut main = ref_("refs/heads/main", 3);
    main.upstream = Some("refs/remotes/origin/main".to_owned());
    main.track = Some(RefTrack {
        ahead: 1,
        behind: 0,
        gone: None,
    });
    let mut v1 = ref_("refs/tags/v1", 9);
    v1.object_type = RefObjectType::Tag;
    v1.peeled = Some(oid(2));
    let refs = RefsViewDto {
        local: vec![topic, main],
        remotes: vec![RemoteRefsDto {
            remote: "origin".to_owned(),
            refs: vec![
                ref_("refs/remotes/origin/main", 2),
                ref_("refs/remotes/origin/HEAD", 2),
                ref_("refs/remotes/origin/wip", 1),
            ],
        }],
        tags: vec![v1],
        ..refs_view(head_branch("refs/heads/topic", 4))
    };
    let snap = build_with(&commits, false, &refs, &clean_status(), "/x");
    assert_eq!(lane_names(&snap), ["main", "topic"]);
    assert_eq!(snap.head, 1);
    let l0 = &snap.lanes[0];
    assert_eq!(l0.up.as_deref(), Some("origin/main"));
    assert_eq!(l0.remote, Some(oid(2)));
    assert_eq!((l0.ahead, l0.behind), (1, 0));
    assert_eq!(l0.kind, Some(LaneKind::Local));
    // origin/wip points at a commit main already owns: a pill, not a lane.
    assert_eq!(
        snap.refs,
        [BranchRef {
            name: "origin/wip".to_owned(),
            at: oid(1)
        }]
    );
    assert_eq!(
        snap.commits
            .iter()
            .find(|x| x.id == oid(2))
            .map(|x| x.tags.clone()),
        Some(vec!["v1".to_owned()])
    );
    let b = |name: &str, at| BranchRef {
        name: name.to_owned(),
        at,
    };
    assert_eq!(
        snap.remotes,
        [RemoteBranches {
            remote: "origin".to_owned(),
            branches: vec![b("origin/main", oid(2)), b("origin/wip", oid(1))],
        }]
    );
    assert!(!snap.complete);
    assert_eq!(
        snap.branches,
        [
            LocalBranch {
                name: "main".to_owned(),
                at: oid(3),
                current: false,
                upstream: Some("origin/main".to_owned()),
                ahead: 1,
                behind: 0,
                lane: Some(0),
            },
            LocalBranch {
                name: "topic".to_owned(),
                at: oid(4),
                current: true,
                upstream: None,
                ahead: 0,
                behind: 0,
                lane: Some(1),
            },
        ]
    );
}

#[test]
fn a_branch_whose_tip_another_lane_owns_becomes_a_pill_the_head_branch_always_has_a_lane() {
    let commits = history(vec![c(1, &[]), c(2, &[1])]);
    let mut new = ref_("refs/heads/new", 2);
    new.is_head = true;
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 2), new, ref_("refs/heads/old", 1)],
        ..refs_view(head_branch("refs/heads/new", 2))
    };
    let snap = build(&commits, &refs, &clean_status());
    // `main` (a primary branch) owns the history; `new` is checked out, so it keeps an (empty)
    // lane for the working changes; `old` points at a commit main owns.
    assert_eq!(lane_names(&snap), ["main", "new"]);
    assert_eq!(snap.head, 1);
    assert_eq!(
        snap.refs
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["old"]
    );
}

#[test]
fn checking_out_another_branch_keeps_the_trunk_and_every_lane_colour() {
    // main: 1 - 2 - 4   feature: 2 - 3
    let commits = history(vec![c(1, &[]), c(2, &[1]), c(3, &[2]), c(4, &[2])]);
    let at = |head_ref: &str| {
        let refs = RefsViewDto {
            local: vec![ref_("refs/heads/main", 4), ref_("refs/heads/feature", 3)],
            ..refs_view(head_branch(head_ref, 3))
        };
        build(&commits, &refs, &clean_status())
    };
    let on_main = at("refs/heads/main");
    let on_feature = at("refs/heads/feature");
    for s in [&on_main, &on_feature] {
        assert_eq!(
            [1, 2, 4].map(|n| lane_name(s, n)),
            [Some("main"), Some("main"), Some("main")]
        );
        assert_eq!(lane_name(s, 3), Some("feature"));
    }
    let colors = |s: &RepoSnapshot| {
        s.lanes
            .iter()
            .map(|l| (l.name.clone(), l.color.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(colors(&on_feature), colors(&on_main));
    assert_eq!(on_feature.lanes[on_feature.head].name, "feature");
}

/// Two lines of one colour side by side can't be told apart once the names have scrolled away.
#[test]
fn branches_that_stand_beside_each_other_have_different_colours() {
    // main: 1; thirty branches with a commit each on it, the last one the newest.
    let commits = history(
        std::iter::once(c(1, &[]))
            .chain((2..32).map(|n| c(n, &[1])))
            .collect(),
    );
    let branches = |to: u64| -> Vec<RefDto> {
        std::iter::once(ref_("refs/heads/main", 1))
            .chain((2..to).map(|n| ref_(&format!("refs/heads/topic/{n}"), n)))
            .collect()
    };
    let refs = |to| RefsViewDto {
        local: branches(to),
        ..refs_view(head_branch("refs/heads/main", 1))
    };
    let snap = build(&commits, &refs(32), &clean_status());
    let color = |s: &RepoSnapshot, n: u64| s.lanes[lane_at(s, n).unwrap()].color.clone();
    let by_name = |n: u64| lane_color(&format!("topic/{n}"));
    assert!(
        (2..31).any(|n| alike(by_name(n), by_name(n + 1))),
        "the names alone would give some the same colour"
    );
    for n in 2..31 {
        for beside in (n + 1)..(n + 3).min(32) {
            let (a, b) = (color(&snap, n), color(&snap, beside));
            assert!(!alike(&a, &b), "{n} {a} and {beside} {b}");
        }
    }
    // Most branches keep the colour of their name, and older branches change nothing above them.
    let own = (2..32).filter(|&n| color(&snap, n) == by_name(n)).count();
    assert!(own > 15, "{own}");
    let newer = build(&commits[..20], &refs(32), &clean_status());
    for n in 13..32 {
        assert_eq!(color(&newer, n), color(&snap, n), "{n}");
    }
    assert_eq!(color(&snap, 1), LANE_COLORS[0]);
}

#[test]
fn detached_head_gets_its_own_lane() {
    let commits = history(vec![c(1, &[]), c(2, &[1]), c(3, &[1])]);
    let detached = HeadStateDto {
        kind: HeadKind::Detached,
        ref_name: None,
        oid: Some(oid(3)),
    };
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 2)],
        ..refs_view(detached.clone())
    };
    let status = StatusDto {
        head: detached,
        ..clean_status()
    };
    let snap = build(&commits, &refs, &status);
    assert_eq!(snap.head_state, HeadState::Detached);
    assert_eq!(snap.lanes[snap.head].kind, Some(LaneKind::Detached));
    assert_eq!(snap.head_name, oid(3)[..7]);
}

#[test]
fn an_unborn_repository_has_one_empty_lane() {
    let refs = refs_view(HeadStateDto {
        kind: HeadKind::Unborn,
        ref_name: Some("refs/heads/main".to_owned()),
        oid: None,
    });
    let status = StatusDto {
        entries: vec![entry("a.txt", StatusCode::Untracked, StatusCode::Untracked)],
        ..clean_status()
    };
    let snap = build(&[], &refs, &status);
    assert_eq!(lane_names(&snap), ["main"]);
    assert!(snap.commits.is_empty());
    assert_eq!(
        snap.wip,
        [WipFile {
            p: "a.txt".to_owned(),
            s: FileStatus::Added,
            st: StageState::Unstaged,
        }]
    );
}

#[test]
fn caps_branch_lanes_and_keeps_the_rest_as_pills() {
    let count = u64::try_from(MAX_LOCAL_LANES).unwrap() + 14;
    let tips: Vec<CommitSummaryDto> = (0..count).map(|i| c(10 + i, &[1])).collect();
    let local = (0..count)
        .map(|i| ref_(&format!("refs/heads/b{i}"), 10 + i))
        .collect();
    let mut all = vec![c(1, &[])];
    all.extend(tips);
    let refs = RefsViewDto {
        local,
        ..refs_view(head_branch("refs/heads/b0", 10))
    };
    let snap = build(&history(all), &refs, &clean_status());
    assert_eq!(
        snap.lanes
            .iter()
            .filter(|l| l.kind == Some(LaneKind::Local))
            .count(),
        MAX_LOCAL_LANES
    );
    assert!(!snap.refs.is_empty());
    assert!(snap.commits.iter().all(|x| x.lane < snap.lanes.len()));
    // The 14 branches past the budget share lanes named after them; nothing is merged or folded.
    let over: Vec<&Lane> = snap
        .lanes
        .iter()
        .filter(|l| l.kind == Some(LaneKind::Overflow))
        .collect();
    assert!(!over.is_empty() && over.len() <= MAX_OVERFLOW_LANES);
    let names: Vec<&str> = over
        .iter()
        .flat_map(|l| l.names.iter().map(String::as_str))
        .collect();
    assert_eq!(names.len(), 14);
    assert!(snap.lanes.iter().all(|l| l.kind != Some(LaneKind::Merged)));
    assert!(snap.folds.is_empty());
    assert!(snap.lanes.iter().all(|l| !l.name.contains("deleted")));
    // Their tips keep their pills, each on its own commit's row.
    for name in names {
        let pill = snap.refs.iter().find(|r| r.name == name).unwrap();
        let lane = snap.commits.iter().find(|x| x.id == pill.at).unwrap().lane;
        assert!(snap.lanes[lane].names.iter().any(|n| n == name));
    }
}

#[test]
fn remote_branches_beyond_the_budget_share_lanes_named_after_them() {
    let count = u64::try_from(MAX_REMOTE_LANES).unwrap() + 3;
    let tips: Vec<CommitSummaryDto> = (0..count).map(|i| c(10 + i, &[1])).collect();
    let remote = (0..count)
        .map(|i| ref_(&format!("refs/remotes/origin/dependabot/pkg-{i}"), 10 + i))
        .collect();
    let mut all = vec![c(1, &[])];
    all.extend(tips);
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 1)],
        remotes: vec![RemoteRefsDto {
            remote: "origin".to_owned(),
            refs: remote,
        }],
        ..default_refs()
    };
    let snap = build(&history(all), &refs, &clean_status());
    let remote_lanes = snap
        .lanes
        .iter()
        .filter(|l| l.kind == Some(LaneKind::Remote))
        .count();
    assert_eq!(remote_lanes, MAX_REMOTE_LANES);
    let over: Vec<&Lane> = snap
        .lanes
        .iter()
        .filter(|l| l.kind == Some(LaneKind::Overflow))
        .collect();
    // The three tips do not overlap in time: one lane holds them.
    assert_eq!(over.len(), 1);
    let shared = over[0];
    assert_eq!(shared.names.len(), 3);
    assert_eq!(shared.note.as_deref(), Some("3 more remote branches"));
    assert_eq!(shared.color, lane_color(&shared.names[0]));
    // Named without the folder they share, so the bar shows what tells them apart.
    assert!(
        shared
            .names
            .iter()
            .all(|n| n.starts_with("origin/dependabot/pkg-"))
    );
    let short: Vec<&str> = shared
        .names
        .iter()
        .map(|n| n.trim_start_matches("origin/dependabot/"))
        .collect();
    assert_eq!(shared.name, short.join(", "));
    assert_eq!(shared.note.as_deref(), Some("3 more remote branches"));
}

/// The size of a repository in daily use: 32 local and 18 remote branches, each with work of its
/// own. All of them have a lane, and a column in the vertical history.
#[test]
fn fifty_branches_have_fifty_lanes() {
    let local: Vec<RefDto> = std::iter::once(ref_("refs/heads/main", 100))
        .chain((1..32).map(|i| ref_(&format!("refs/heads/topic/{i}"), 200 + i)))
        .collect();
    let remote: Vec<RefDto> = (0..18)
        .map(|i| ref_(&format!("refs/remotes/origin/review/{i}"), 300 + i))
        .collect();
    let mut all = vec![c(99, &[]), c(100, &[99])];
    all.extend((1..32).map(|i| c(200 + i, &[99])));
    all.extend((0..18).map(|i| c(300 + i, &[99])));
    let refs = RefsViewDto {
        local,
        remotes: vec![RemoteRefsDto {
            remote: "origin".to_owned(),
            refs: remote,
        }],
        ..default_refs()
    };
    let snap = build(&history(all), &refs, &clean_status());
    assert_eq!(snap.lanes.len(), 50);
    assert!(snap.lanes.iter().all(|l| l.names.is_empty()));
    let visible: Vec<usize> = (0..50).collect();
    let graph = History::new(HistoryInput {
        commits: &snap.commits,
        folds: &snap.folds,
        lanes: &snap.lanes,
        visible: &visible,
        wip_lane: snap.head,
        head: None,
        stashes: &snap.stashes,
    });
    assert_eq!(graph.columns(), 50);
}

/// `develop` was left behind long ago: its newest commit only comes with "Load older". It must
/// not push aside the columns that are drawn, so it is no main line then.
#[test]
fn a_main_line_from_an_older_page_is_marked() {
    let last = u64::try_from(DEFAULT_LIMIT).unwrap() + 10;
    let mut all = vec![c(1, &[]), c(2, &[1]), c(3, &[1])];
    all.extend((4..=last).map(|n| c(n, &[if n == 4 { 2 } else { n - 1 }])));
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", last), ref_("refs/heads/develop", 3)],
        remotes: vec![RemoteRefsDto {
            remote: "origin".to_owned(),
            refs: vec![ref_("refs/remotes/origin/master", 1)],
        }],
        ..default_refs()
    };
    let snap = build(&history(all), &refs, &clean_status());
    let marked: Vec<(&str, bool)> = snap
        .lanes
        .iter()
        .map(|l| (l.name.as_str(), l.past_first_page))
        .collect();
    assert_eq!(marked, [("main", false), ("develop", true)]);
}

#[test]
fn an_overflow_lane_drops_the_folder_its_branches_share() {
    let names = |list: &[&str]| -> Vec<(String, LaneKind)> {
        list.iter()
            .map(|n| ((*n).to_owned(), LaneKind::Remote))
            .collect()
    };
    let shared = overflow_lane(&names(&[
        "origin/dependabot/npm/pkg-1",
        "origin/dependabot/npm/pkg-2",
        "origin/dependabot/npm/pkg-3",
    ]));
    assert_eq!(shared.name, "pkg-1, pkg-2, pkg-3");
    assert_eq!(shared.names.len(), 3);
    // Only whole folders are dropped; past three names the rest are counted.
    let shared = overflow_lane(&names(&[
        "origin/feat-a",
        "origin/feat-b",
        "origin/fix/c",
        "origin/fix/d",
        "origin/e",
    ]));
    assert_eq!(shared.name, "feat-a, feat-b, fix/c +2");
    assert_eq!(shared.note.as_deref(), Some("5 more remote branches"));
    // One branch keeps its full name; a mix says "branches".
    let shared = overflow_lane(&[
        ("late".to_owned(), LaneKind::Local),
        ("origin/x".to_owned(), LaneKind::Remote),
    ]);
    assert_eq!(shared.name, "late, origin/x");
    assert_eq!(shared.note.as_deref(), Some("2 more branches"));
    let shared = overflow_lane(&[("a/b".to_owned(), LaneKind::Local)]);
    assert_eq!(shared.name, "a/b");
    assert_eq!(shared.note.as_deref(), Some("1 more local branch"));
}

#[test]
fn a_merged_branch_beyond_the_budget_is_not_folded() {
    // main and the branches b… take the budget; late (30 ─ 31, the oldest tip) was merged into
    // main by 40 and still exists, past the budget.
    let others = u64::try_from(MAX_LOCAL_LANES).unwrap() - 1;
    let mut all = vec![c(1, &[]), c(30, &[1]), c(31, &[30])];
    all.extend((0..others).map(|i| c(100 + i, &[1])));
    all.push(c_with(
        40,
        &[1, 31],
        "Merge branch 'late'",
        "ana@example.dev",
    ));
    let mut local: Vec<RefDto> = vec![ref_("refs/heads/main", 40)];
    local.extend((0..others).map(|i| ref_(&format!("refs/heads/b{i}"), 100 + i)));
    local.push(ref_("refs/heads/late", 31));
    let refs = RefsViewDto {
        local,
        ..refs_view(head_branch("refs/heads/main", 40))
    };
    let snap = build(&history(all), &refs, &clean_status());
    assert!(
        snap.folds
            .iter()
            .all(|f| f.commits.iter().all(|x| x.id != oid(31) && x.id != oid(30)))
    );
    assert_eq!(lane_name(&snap, 31), Some("late"));
    assert_eq!(lane_name(&snap, 30), Some("late"));
    let li = lane_at(&snap, 31).unwrap();
    assert_eq!(snap.lanes[li].kind, Some(LaneKind::Overflow));
    assert_eq!(snap.lanes[li].note.as_deref(), Some("1 more local branch"));
}

#[test]
fn a_stash_on_a_deleted_branch_names_its_lane() {
    // 3 is the tip of a deleted branch nothing merged; a stash was made on it.
    let commits = history(vec![c(1, &[]), c(2, &[1]), c(3, &[1]), c(50, &[3])]);
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 2)],
        stashes: vec![StashDto {
            index: 0,
            oid: oid(50),
            base_oid: oid(3),
            index_oid: oid(50),
            untracked_oid: None,
            message: "WIP on feature/x: 0000003 c3".to_owned(),
            time: 1,
        }],
        ..refs_view(head_branch("refs/heads/main", 2))
    };
    let snap = build(&commits, &refs, &clean_status());
    assert_eq!(lane_name(&snap, 3), Some("feature/x"));
    let li = lane_at(&snap, 3).unwrap();
    assert_eq!(snap.lanes[li].note.as_deref(), Some("kept by a stash"));
}

#[test]
fn lanes_order_local_remote_overflow_then_merged() {
    // main with a merged deleted branch (3, merged by 4); more local and more remote-only
    // branches than there are lanes for.
    let locals = u64::try_from(MAX_LOCAL_LANES).unwrap() + 1;
    let remotes = u64::try_from(MAX_REMOTE_LANES).unwrap() + 1;
    let mut all = vec![c(1, &[]), c(2, &[1]), c(3, &[2])];
    all.push(c_with(4, &[2, 3], "Merge branch 'gone'", "ana@example.dev"));
    all.extend((0..locals).map(|i| c(100 + i, &[4])));
    all.extend((0..remotes).map(|i| c(200 + i, &[4])));
    let mut local: Vec<RefDto> = vec![ref_("refs/heads/main", 4)];
    local.extend((0..locals).map(|i| ref_(&format!("refs/heads/b{i}"), 100 + i)));
    let refs = RefsViewDto {
        local,
        remotes: vec![RemoteRefsDto {
            remote: "origin".to_owned(),
            refs: (0..remotes)
                .map(|i| ref_(&format!("refs/remotes/origin/r{i}"), 200 + i))
                .collect(),
        }],
        ..refs_view(head_branch("refs/heads/main", 4))
    };
    let snap = build_shown(&history(all), &refs);
    let class = |k: Option<LaneKind>| match k {
        Some(LaneKind::Merged) => 4,
        Some(LaneKind::Overflow) => 3,
        Some(LaneKind::Remote) => 2,
        _ => 1,
    };
    let classes: Vec<i32> = snap.lanes.iter().map(|l| class(l.kind)).collect();
    let mut sorted = classes.clone();
    sorted.sort_unstable();
    assert_eq!(classes, sorted);
    assert!(classes.contains(&3) && classes.contains(&4));
    assert_eq!(snap.lanes[0].name, "main");
    let merged = snap.lanes.last().unwrap();
    assert_eq!(merged.name, "gone");
}

#[test]
fn maps_stashes_and_leaves_their_commits_out_of_the_history() {
    // 50 is the stash commit, 51 its index commit, 52 its untracked-files commit.
    let commits = history(vec![
        c(1, &[]),
        c(51, &[1]),
        c(52, &[]),
        c(50, &[1, 51, 52]),
    ]);
    let refs = RefsViewDto {
        local: vec![ref_("refs/heads/main", 1)],
        stashes: vec![StashDto {
            index: 0,
            oid: oid(50),
            base_oid: oid(1),
            index_oid: oid(51),
            untracked_oid: Some(oid(52)),
            message: "WIP on main".to_owned(),
            time: 1,
        }],
        ..default_refs()
    };
    let snap = build(&commits, &refs, &clean_status());
    assert_eq!(
        snap.stashes,
        [Stash {
            base: oid(1),
            msg: "WIP on main".to_owned(),
            files: Vec::new(),
        }]
    );
    assert_eq!(
        snap.commits
            .iter()
            .map(|x| x.id.clone())
            .collect::<Vec<_>>(),
        [oid(1)]
    );
    assert_eq!(lane_names(&snap), ["main"]);
}

// --- Rust additions -----------------------------------------------------------------------------

#[test]
fn hashes_utf16_code_units_like_typescript() {
    // FNV-1a of "" is the offset basis; of "a" one round (values from the TS `hash`).
    assert_eq!(hash(""), 2_166_136_261);
    assert_eq!(hash("a"), 0xe40c_292c);
    // A character outside the BMP is two UTF-16 units, as `charCodeAt` saw it.
    assert_ne!(hash("\u{1F600}"), hash("\u{F600}"));
}

#[test]
fn sorts_branches_like_locale_compare() {
    assert_eq!(
        locale_compare("Main", "feature"),
        std::cmp::Ordering::Greater
    );
    assert_eq!(locale_compare("a", "A"), std::cmp::Ordering::Less);
    assert_eq!(locale_compare("app", "app-fork"), std::cmp::Ordering::Less);
    assert_eq!(base_name("C:\\code\\shop\\"), "shop");
    assert_eq!(base_name("/"), "/");
}

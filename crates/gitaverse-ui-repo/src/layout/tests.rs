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
        snap.commits.iter().map(|x| x.col).collect::<Vec<_>>(),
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
    let drawn: Vec<(String, u32)> = snap.commits.iter().map(|x| (x.id.clone(), x.col)).collect();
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
        (snap.folds[0].commits[0].col, snap.folds[0].commits[0].lane),
        (2, 0)
    );
    assert_eq!(snap.head, 0);
    assert_eq!(snap.branches[0].lane, Some(0));
}

#[test]
fn with_merged_work_shown_deleted_branches_share_rows_named_after_them() {
    let (commits, refs) = two_merged_branches();
    let snap = build_shown(&commits, &refs);
    assert_eq!(lane_names(&snap), ["main", "feature/a, #5 fix/b"]);
    assert_eq!(snap.lanes[1].kind, Some(LaneKind::Merged));
    assert!(snap.folds.is_empty());
    assert_eq!(snap.commits.len(), 7);
    // Both side branches share one row: they do not overlap in time.
    assert_eq!(lane_at(&snap, 3), Some(1));
    assert_eq!(lane_at(&snap, 6), Some(1));
}

#[test]
fn history_no_merge_reaches_keeps_a_row_and_live_branches_stay() {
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
    assert_eq!(lane_names(&snap), ["main", "topic", "deleted branch"]);
    assert_eq!(lane_name(&snap, 5), Some("topic"));
    assert_eq!(lane_name(&snap, 3), Some("deleted branch"));
}

#[test]
fn caps_merged_rows_overlapping_chains_still_get_a_row() {
    // MAX_MERGED_ROWS + 1 side branches that all overlap: 1 is the base, each i merges at the end.
    let n = MAX_MERGED_ROWS as u64 + 1;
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
        MAX_MERGED_ROWS
    );
    assert!(shown.commits.iter().all(|x| x.lane < shown.lanes.len()));
    // Folded, every side branch goes into its merge and no row is left.
    let folded = build(&history(all), &refs, &clean_status());
    assert_eq!(folded.lanes.len(), 1);
    assert_eq!(folded.folds.len(), MAX_MERGED_ROWS + 1);
    assert!(folded.folds.iter().all(|f| f.name == "merged branch"));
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
    let tips: Vec<CommitSummaryDto> = (0..30).map(|i| c(10 + i, &[1])).collect();
    let local = (0..30)
        .map(|i| ref_(&format!("refs/heads/b{i}"), 10 + i))
        .collect();
    let mut all = vec![c(1, &[])];
    all.extend(tips);
    let refs = RefsViewDto {
        local,
        ..refs_view(head_branch("refs/heads/b0", 10))
    };
    let snap = build(&history(all), &refs, &clean_status());
    assert!(
        snap.lanes
            .iter()
            .filter(|l| l.kind == Some(LaneKind::Local))
            .count()
            <= 16
    );
    assert!(!snap.refs.is_empty());
    assert!(snap.commits.iter().all(|x| x.lane < snap.lanes.len()));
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

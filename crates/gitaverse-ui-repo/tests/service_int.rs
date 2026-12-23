//! Port of `apps/desktop/electron/repo/service.int.test.ts`: the `RepoService` against the real
//! core and real git, in an isolated environment.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use std::fmt::Write as _;

use gitaverse_git_fixtures::{IsolatedGitEnv, ScenarioName};
use gitaverse_ui_model::{
    BranchRef, Churn, DiffTarget, FileStatus, LineKind, OperationKind, PathSet, RepoOp,
    RepoSnapshot, StageState, WipFile,
};
use gitaverse_ui_repo::MAX_DIFF_BYTES;
use support::{boot, eventually, o, ok, path_of, run, scenario, sleep, write};

fn lane_of(s: &RepoSnapshot, name: &str) -> Option<usize> {
    s.lanes.iter().position(|l| l.name == name)
}

fn msgs(s: &RepoSnapshot) -> Vec<&str> {
    s.commits.iter().map(|c| c.msg.as_str()).collect()
}

#[test]
fn opens_a_repository_lanes_commits_head_recents() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        assert_eq!(snap.path, path_of(&repo));
        assert_eq!(snap.head_name, "main");
        assert_eq!(msgs(&snap), ["a", "b", "c"]);
        assert_eq!(snap.lanes[snap.head].name, "main");
        // feature points at b, which main owns: it is a pill on b.
        assert_eq!(
            snap.refs,
            [BranchRef {
                name: "feature".to_owned(),
                at: repo.oid("b").to_owned(),
            }]
        );
        assert_eq!(snap.wip, []);
        let recents = ok(b.service.recents(&o()).await);
        assert!(recents.iter().any(|r| r.path == path_of(&repo)));
        b.dispose().await;
    });
}

/// An amended commit keeps the author's old time and gets a new committer's time; the graph's
/// Time column needs the second one.
#[test]
fn a_commit_carries_the_time_it_was_committed_beside_the_authors() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    repo.git(&[
        "commit",
        "--amend",
        "--no-edit",
        "--date=2001-02-03T04:05:06Z",
    ])
    .unwrap();
    let time = |format: &str| {
        let out = repo.git(&["log", "-1", format]).unwrap();
        let seconds = String::from_utf8(out.stdout).unwrap();
        seconds.trim().parse::<i64>().unwrap() * 1000
    };
    let (authored, committed) = (time("--format=%at"), time("--format=%ct"));
    assert_ne!(authored, committed);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        let newest = snap.commits.last().unwrap();
        assert_eq!(newest.ts, authored);
        assert_eq!(newest.committed_at(), committed);
        b.dispose().await;
    });
}

#[test]
fn the_working_copy_loads_alone_with_its_counters() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        // The status comes from the session's cache: the edits show once the watcher saw them.
        sleep(500).await;
        write(&repo, "README.md", "edited\n");
        write(&repo, "notes.txt", "new\n");
        let (service, id) = (&b.service, &snap.repo_id);
        eventually(|| async move { ok(service.status_snapshot(id, &o()).await).wip.len() == 2 })
            .await;
        let alone = ok(b.service.status_snapshot(&snap.repo_id, &o()).await);
        let whole = ok(b.service.snapshot(&snap.repo_id, None, &o()).await);
        assert_eq!(alone.repo_id, snap.repo_id);
        assert_eq!(alone.wip, whole.wip);
        assert_eq!(alone.wip.len(), 2);
        assert_eq!(alone.operation.kind, OperationKind::None);
        assert_eq!(alone.conflicted, Vec::<String>::new());
        assert!(alone.generations.is_some());
        b.dispose().await;
    });
}

#[test]
fn an_initial_limit_changes_how_many_commits_load_on_open_and_refresh() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let service =
            gitaverse_ui_repo::RepoService::new(b.service.client().clone()).with_initial_limit(2);
        let snap = ok(service.open(&path_of(&repo), &o()).await);
        // The two newest commits (the graph lists the oldest first).
        assert_eq!(msgs(&snap), ["b", "c"]);
        assert!(!snap.complete);
        // A refresh (the watcher's) keeps the session's limit.
        let again = ok(service.snapshot(&snap.repo_id, None, &o()).await);
        assert_eq!(msgs(&again), ["b", "c"]);
        // The default service loads the whole (short) history.
        let all = ok(b.service.open(&path_of(&repo), &o()).await);
        assert!(all.complete);
        b.dispose().await;
    });
}

#[test]
fn refuses_relative_paths_and_non_repositories() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let relative = b.service.open("relative/dir", &o()).await.unwrap_err();
        assert_eq!(relative.code, "InvalidArgument");
        assert_eq!(relative.message, "Not an absolute path: relative/dir");
        let empty = tempfile::Builder::new()
            .prefix("ga-not-a-repo-")
            .tempdir()
            .unwrap();
        let r = b.service.open(&empty.path().to_string_lossy(), &o()).await;
        assert!(r.is_err());
        b.dispose().await;
    });
}

#[test]
fn stages_commits_and_undoes_the_commit() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = &b.service;
        let repo_id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        // Let the watchers start, then change files; the core sees them through its watcher.
        sleep(300).await;
        write(&repo, "README.md", "changed\n");
        write(&repo, "new file.txt", "brand new\n");

        eventually(|| async { ok(s.snapshot(&repo_id, None, &o()).await).wip.len() == 2 }).await;
        let snap = ok(s.snapshot(&repo_id, None, &o()).await);
        assert_eq!(
            snap.wip,
            [
                WipFile {
                    p: "README.md".to_owned(),
                    s: FileStatus::Modified,
                    st: StageState::Unstaged,
                },
                WipFile {
                    p: "new file.txt".to_owned(),
                    s: FileStatus::Added,
                    st: StageState::Unstaged,
                },
            ]
        );

        // Untracked files show their content as an all-added diff.
        let untracked = ok(s
            .diff(&repo_id, &DiffTarget::Unstaged, "new file.txt", false, &o())
            .await);
        let line = &untracked.hunks[0].lines[0];
        assert_eq!(untracked.hunks[0].lines.len(), 1);
        assert_eq!(
            (line.kind, line.old, line.new, line.text.as_str()),
            (LineKind::Add, None, Some(1), "brand new")
        );
        let unstaged = ok(s
            .diff(&repo_id, &DiffTarget::Unstaged, "README.md", false, &o())
            .await);
        assert_eq!(
            unstaged.hunks[0]
                .lines
                .iter()
                .map(|l| format!("{}{}", l.kind.symbol(), l.text))
                .collect::<Vec<_>>(),
            ["-hello world", "+changed"]
        );

        let stage_all = RepoOp::Stage {
            paths: PathSet::All,
        };
        let snap = ok(s.run(&repo_id, &stage_all, &o()).await).snapshot;
        assert!(snap.wip.iter().all(|f| f.st == StageState::Staged));
        let staged = ok(s
            .diff(&repo_id, &DiffTarget::Staged, "README.md", false, &o())
            .await);
        assert_eq!(staged.hunks.len(), 1);

        let commit = RepoOp::Commit {
            message: "Update readme".to_owned(),
            amend: false,
            no_verify: false,
        };
        let out = ok(s.run(&repo_id, &commit, &o()).await);
        assert_eq!(out.snapshot.wip, []);
        assert_eq!(
            out.snapshot.commits.last().map(|c| c.msg.as_str()),
            Some("Update readme")
        );
        assert_eq!(out.snapshot.journal.last().map(|j| j.undone), Some(false));

        let undone = ok(s.run(&repo_id, &RepoOp::Undo, &o()).await).snapshot;
        assert_eq!(msgs(&undone), ["a", "b", "c"]);
        assert!(!undone.wip.is_empty());
        let redone = ok(s.run(&repo_id, &RepoOp::Redo, &o()).await).snapshot;
        assert_eq!(
            redone.commits.last().map(|c| c.msg.as_str()),
            Some("Update readme")
        );
        b.dispose().await;
    });
}

#[test]
fn file_diffs_are_cut_at_the_cap_unless_the_whole_diff_is_asked_for() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = &b.service;
        let repo_id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        // 80 000 lines of 80 bytes with every tenth one changed: one small hunk per change,
        // about 6 MiB of patch in all, over MAX_DIFF_BYTES.
        let pad = "x".repeat(69);
        let text = |changed: bool| {
            let mut out = String::new();
            for i in 0..80_000 {
                let mark = if changed && i % 10 == 0 { "new" } else { "old" };
                writeln!(out, "{i:06} {mark} {pad}").unwrap();
            }
            out
        };
        let stage_all = RepoOp::Stage {
            paths: PathSet::All,
        };
        write(&repo, "big.txt", &text(false));
        ok(s.run(&repo_id, &stage_all, &o()).await);
        let commit = RepoOp::Commit {
            message: "Add big".to_owned(),
            amend: false,
            no_verify: false,
        };
        ok(s.run(&repo_id, &commit, &o()).await);
        write(&repo, "big.txt", &text(true));
        ok(s.run(&repo_id, &stage_all, &o()).await);

        let cut = ok(s
            .diff(&repo_id, &DiffTarget::Staged, "big.txt", false, &o())
            .await);
        let whole = ok(s
            .diff(&repo_id, &DiffTarget::Staged, "big.txt", true, &o())
            .await);
        assert!(cut.truncated);
        assert_eq!(cut.note.as_deref(), Some("Diff truncated"));
        assert!(!whole.truncated);
        assert_eq!(whole.note, None);
        assert_eq!(whole.hunks.len(), 8_000);
        // The cut keeps the complete hunks before it, with the whole diff's indexes.
        assert!(!cut.hunks.is_empty() && cut.hunks.len() < whole.hunks.len());
        assert_eq!(cut.hunks[..], whole.hunks[..cut.hunks.len()]);
        let kept: usize = cut
            .hunks
            .iter()
            .flat_map(|h| &h.lines)
            .map(|l| l.text.len() + 1)
            .sum();
        assert!(kept <= usize::try_from(MAX_DIFF_BYTES).unwrap());
        b.dispose().await;
    });
}

#[test]
fn commit_details_churn_and_commit_diffs() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = &b.service;
        let repo_id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        let d = ok(s.details(&repo_id, repo.oid("a"), &o()).await);
        let mut files: Vec<&str> = d.files.iter().map(|f| f.p.as_str()).collect();
        files.sort_unstable();
        assert_eq!(files, ["README.md", "src/index.ts"]);
        assert_eq!(
            d.churn,
            Churn {
                add: 2,
                del: 0,
                files: 2
            }
        );
        let churn = ok(s
            .churn(
                &repo_id,
                &[repo.oid("a").to_owned(), repo.oid("b").to_owned()],
                &o(),
            )
            .await);
        assert_eq!(
            churn.get(repo.oid("b")),
            Some(&Churn {
                add: 1,
                del: 1,
                files: 1
            })
        );
        let diff = ok(s
            .diff(
                &repo_id,
                &DiffTarget::Commit {
                    oid: repo.oid("b").to_owned(),
                },
                "README.md",
                false,
                &o(),
            )
            .await);
        assert!(diff.hunks[0].h.starts_with("@@ -1,1 +1,1 @@"));
        b.dispose().await;
    });
}

#[test]
fn branches_create_checkout_stash_and_pop() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = &b.service;
        let repo_id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        let create = RepoOp::CreateBranch {
            name: "topic".to_owned(),
            at: repo.oid("c").to_owned(),
            checkout: true,
        };
        let snap = ok(s.run(&repo_id, &create, &o()).await).snapshot;
        assert_eq!(snap.head_name, "topic");
        sleep(300).await;
        write(&repo, "README.md", "stash me\n");
        eventually(|| async { ok(s.snapshot(&repo_id, None, &o()).await).wip.len() == 1 }).await;
        let push = RepoOp::StashPush {
            message: Some("parked".to_owned()),
        };
        let snap = ok(s.run(&repo_id, &push, &o()).await).snapshot;
        assert_eq!(snap.wip, []);
        assert!(snap.stashes[0].msg.contains("parked"));
        let checkout = RepoOp::Checkout {
            target: "feature".to_owned(),
            policy: None,
            detach: None,
        };
        let snap = ok(s.run(&repo_id, &checkout, &o()).await).snapshot;
        assert_eq!(snap.head_name, "feature");
        assert_eq!(snap.lanes[snap.head].name, "feature");
        let snap = ok(s.run(&repo_id, &RepoOp::StashPop { index: 0 }, &o()).await).snapshot;
        assert_eq!(
            snap.wip.iter().map(|f| f.p.as_str()).collect::<Vec<_>>(),
            ["README.md"]
        );
        assert_eq!(lane_of(&snap, "feature"), Some(snap.head));
        b.dispose().await;
    });
}

#[test]
fn reports_failures_as_readable_messages() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = &b.service;
        let repo_id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        let checkout = RepoOp::Checkout {
            target: "no-such-branch".to_owned(),
            policy: None,
            detach: None,
        };
        let e = s.run(&repo_id, &checkout, &o()).await.unwrap_err();
        assert!(!e.message.is_empty());
        assert!(!e.message.contains('{'), "rendered: {}", e.message);
        b.dispose().await;
    });
}

#[test]
fn merge_with_conflicts_reports_them_abort_restores_the_branch() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Conflict);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = &b.service;
        let snap = ok(s.open(&path_of(&repo), &o()).await);
        let other = snap
            .lanes
            .iter()
            .find(|l| {
                l.name != snap.head_name && l.kind == Some(gitaverse_ui_model::LaneKind::Local)
            })
            .map(|l| l.name.clone());
        assert!(other.is_some());
        let merge = RepoOp::Merge {
            source: other.unwrap_or_default(),
        };
        let merged = s.run(&snap.repo_id, &merge, &o()).await;
        // A conflicting merge either stops with conflicts or is reported as a conflict error.
        if let Ok(out) = &merged {
            assert!(out.conflicts);
            assert_eq!(out.snapshot.operation.kind, OperationKind::Merge);
        }
        let status = ok(s.snapshot(&snap.repo_id, None, &o()).await);
        // The working copy read alone matches the whole snapshot's.
        let alone = ok(s.status_snapshot(&snap.repo_id, &o()).await);
        assert_eq!(alone.wip, status.wip);
        assert_eq!(alone.operation, status.operation);
        assert_eq!(alone.conflicted, status.conflicted);
        if status.operation.kind == OperationKind::Merge {
            let aborted = ok(s.run(&snap.repo_id, &RepoOp::Abort, &o()).await).snapshot;
            assert_eq!(aborted.operation.kind, OperationKind::None);
            assert_eq!(aborted.conflicted, Vec::<String>::new());
        }
        b.dispose().await;
    });
}

#[test]
fn merged_and_deleted_branches_fold_and_show_merged_work_is_saved() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    let git = |args: &[&str]| {
        repo.git(args).unwrap();
    };
    // topic: two commits merged into main with a merge commit, then deleted.
    git(&["checkout", "-q", "-b", "topic"]);
    write(&repo, "topic.txt", "one\n");
    git(&["add", "topic.txt"]);
    git(&["commit", "-q", "-m", "topic one"]);
    write(&repo, "topic.txt", "one\ntwo\n");
    git(&["commit", "-q", "-am", "topic two"]);
    git(&["checkout", "-q", "main"]);
    git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge branch 'topic'",
        "topic",
    ]);
    git(&["branch", "-q", "-D", "topic"]);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        // Folded by default: the merge is drawn, the branch's commits are behind it.
        let names: Vec<&str> = snap.lanes.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["main"]);
        assert_eq!(msgs(&snap), ["a", "b", "c", "Merge branch 'topic'"]);
        assert_eq!(snap.folds.len(), 1);
        let fold = &snap.folds[0];
        assert_eq!(fold.name, "topic");
        let folded: Vec<&str> = fold.commits.iter().map(|c| c.msg.as_str()).collect();
        assert_eq!(folded, ["topic two", "topic one"]);
        assert_eq!(snap.loaded, 6);

        // Shown: the branch is back on a lane named after it, and the setting is saved.
        ok(b.service.set_show_merged_work(true, &o()).await);
        let shown = ok(b.service.snapshot(&snap.repo_id, None, &o()).await);
        assert!(shown.folds.is_empty());
        assert_eq!(lane_of(&shown, "topic"), Some(1));
        assert_eq!(shown.commits.len(), 6);
        let fresh = gitaverse_ui_repo::RepoService::new(b.service.client().clone());
        assert!(fresh.show_merged_work(&o()).await);
        ok(b.service.set_show_merged_work(false, &o()).await);
        let fresh = gitaverse_ui_repo::RepoService::new(b.service.client().clone());
        assert!(!fresh.show_merged_work(&o()).await);
        b.dispose().await;
    });
}

#[test]
fn imagination_settings_are_saved_checked_and_read_back() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        // Unset: the empty default object reads as nothing saved.
        assert_eq!(b.service.imagination_settings(&o()).await, None);
        let json = r#"{"brushes":{"ink":{"size":9,"taper":false}},"pressure":{"firmness":0.75,"min":0.1},"puck":false}"#;
        ok(b.service.set_imagination_settings(json, &o()).await);
        let fresh = gitaverse_ui_repo::RepoService::new(b.service.client().clone());
        let read = fresh.imagination_settings(&o()).await.expect("saved");
        let a: serde_json::Value = serde_json::from_str(&read).unwrap();
        let e: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(a, e);
        // Out of range and not JSON are refused; the saved value stays.
        assert!(
            b.service
                .set_imagination_settings(r#"{"puck":"yes"}"#, &o())
                .await
                .is_err()
        );
        assert!(b.service.set_imagination_settings("{", &o()).await.is_err());
        assert!(fresh.imagination_settings(&o()).await.is_some());
        b.dispose().await;
    });
}

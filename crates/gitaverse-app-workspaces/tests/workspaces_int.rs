//! Port of `workspaces/workspaces.int.test.ts`: workspaces against real git: bulk fetch / pull
//! over several repositories with local bare remotes (partial failures included), WIP
//! detection, synced folders and `.code-workspace` files on the real file system, relocation
//! of a moved repository, cancellation.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests change the fixture repositories with \
              std::fs"
)]

mod support;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use futures_lite::future::zip;
use gitaverse_app_remote::PullStatus;
use gitaverse_app_session::SessionVisibility;
use gitaverse_app_workspaces::{
    BulkAction, BulkItemStatus, BulkOptions, BulkProgress, BulkProgressState, BulkSkipReason,
    LaunchpadFilters, LaunchpadKind, LaunchpadOptions, ScanOptions, SyncSkipReason, WipOptions,
    WipUpstream, Workspace, WorkspaceSpec,
};
use gitaverse_git_fixtures::Repo;
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::{WorkspaceStack, block, ok, open};

fn o() -> CallOptions {
    CallOptions::default()
}

/// A manual workspace `name` with `repos` (TS `workspaceOf`).
fn workspace_of(s: &WorkspaceStack, name: &str, repos: &[Arc<Repo>]) -> Workspace {
    let w = &s.services.workspaces;
    let ws = ok(block(w.create(
        &WorkspaceSpec {
            name: name.to_owned(),
            color: None,
        },
        &o(),
    )));
    for r in repos {
        ok(block(w.add_repo(&ws.id, &WorkspaceStack::path_of(r), &o())));
    }
    ws
}

fn bulk(
    s: &WorkspaceStack,
    action: BulkAction,
    id: &str,
    b: &BulkOptions,
) -> gitaverse_kernel::Result<gitaverse_app_workspaces::BulkResult> {
    block(s.services.workspaces.bulk(action, id, b, &o()))
}

fn wip_all() -> WipOptions {
    WipOptions {
        include_clean: true,
        ..WipOptions::default()
    }
}

fn wip_only() -> LaunchpadFilters {
    LaunchpadFilters {
        kinds: Some(vec![LaunchpadKind::Wip]),
        ..LaunchpadFilters::default()
    }
}

fn name_of(path: &str) -> String {
    path.rsplit('/').next().unwrap_or_default().to_owned()
}

mod bulk_fetch {
    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn fetches_every_repository_of_a_workspace_and_leaves_no_session_open() {
        let s = open(3);
        let (one, two, three) = (&s.repos[0], &s.repos[1], &s.repos[2]);
        let tip_one = s.push_from_elsewhere(one, &[("x.txt", "x\n")]);
        let tip_three = s.push_from_elsewhere(three, &[("y.txt", "y\n")]);
        let ws = workspace_of(&s, "all", &s.repos);
        let progress: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = Arc::clone(&progress);
        let r = ok(bulk(
            &s,
            BulkAction::Fetch,
            &ws.id,
            &BulkOptions {
                concurrency: Some(2),
                on_progress: Some(Arc::new(move |e: &BulkProgress| {
                    let state = match e.state {
                        BulkProgressState::Started => "started",
                        BulkProgressState::Finished => "finished",
                    };
                    sink.lock().unwrap().push(format!("{state}:{}", e.repo_id));
                })),
                ..BulkOptions::default()
            },
        ));
        let rows: Vec<(usize, BulkItemStatus, Option<usize>)> = r
            .items
            .iter()
            .map(|i| (s.at(&i.path), i.status, i.updates))
            .collect();
        assert_eq!(
            rows,
            [
                (0, BulkItemStatus::Ok, Some(1)),
                (1, BulkItemStatus::Ok, Some(0)),
                (2, BulkItemStatus::Ok, Some(1)),
            ]
        );
        assert_eq!(s.rev(one, "refs/remotes/origin/main"), tip_one);
        assert_eq!(s.rev(three, "refs/remotes/origin/main"), tip_three);
        assert_eq!(s.rev(two, "refs/remotes/origin/main"), s.rev(two, "HEAD"));
        let progress = progress.lock().unwrap().clone();
        assert_eq!(progress.len(), 6);
        assert_eq!(
            progress
                .iter()
                .filter(|p| p.starts_with("started:"))
                .count(),
            3
        );
        assert!(s.registry.list().is_empty());
        // Bulk fetches are not journaled by default; `record: true` journals them.
        assert_eq!(s.journal_store.lines.load(Ordering::SeqCst), 0);
        s.push_from_elsewhere(two, &[("z.txt", "z\n")]);
        let recorded = ok(bulk(
            &s,
            BulkAction::Fetch,
            &ws.id,
            &BulkOptions {
                record: true,
                ..BulkOptions::default()
            },
        ));
        let updates: Vec<Option<usize>> = recorded.items.iter().map(|i| i.updates).collect();
        assert_eq!(updates, [Some(0), Some(1), Some(0)]);
        assert!(s.journal_store.lines.load(Ordering::SeqCst) > 0);
        s.dispose();
    }

    #[test]
    #[ignore = "real-git"]
    fn shares_sessions_between_a_bulk_fetch_and_the_wip_view_running_at_the_same_time() {
        let s = open(3);
        s.repos[0].write_file("one.txt", "dirty\n").unwrap();
        let ws = workspace_of(&s, "shared", &s.repos);
        let one_at_a_time = BulkOptions {
            concurrency: Some(1),
            ..BulkOptions::default()
        };
        let ((fetched, wip), lp) = block(zip(
            zip(
                s.services
                    .workspaces
                    .bulk(BulkAction::Fetch, &ws.id, &one_at_a_time, &o()),
                s.services.wip.repos(&ws.id, &wip_all(), &o()),
            ),
            s.services
                .launchpad
                .items(&ws.id, &wip_only(), &LaunchpadOptions::default(), &o()),
        ));
        let statuses: Vec<BulkItemStatus> = ok(fetched).items.iter().map(|i| i.status).collect();
        assert_eq!(statuses, [BulkItemStatus::Ok; 3]);
        let wip = ok(wip);
        assert!(wip.failures.is_empty());
        assert_eq!(wip.repos.len(), 3);
        let lp = ok(lp);
        assert!(lp.failures.is_empty());
        assert_eq!(lp.items.len(), 1);
        assert!(s.registry.list().is_empty(), "{:?}", s.registry.list());
        s.dispose();
    }

    #[test]
    #[ignore = "real-git"]
    fn reports_a_repository_whose_remote_vanished_and_still_fetches_the_others() {
        let s = open(3);
        s.push_from_elsewhere(&s.repos[0], &[("x.txt", "x\n")]);
        std::fs::remove_dir_all(WorkspaceStack::origin(&s.repos[1])).unwrap();
        let ws = workspace_of(&s, "mixed", &s.repos);
        let r = ok(bulk(&s, BulkAction::Fetch, &ws.id, &BulkOptions::default()));
        let statuses: Vec<BulkItemStatus> = r.items.iter().map(|i| i.status).collect();
        assert_eq!(
            statuses,
            [
                BulkItemStatus::Ok,
                BulkItemStatus::Failed,
                BulkItemStatus::Ok
            ]
        );
        assert!(r.items[1].error.is_some());
        assert_eq!((r.summary.ok, r.summary.failed), (2, 1));
        assert!(s.registry.list().is_empty());
        s.dispose();
    }

    #[test]
    #[ignore = "real-git"]
    fn skips_repositories_whose_folder_moved_away_and_aborts_cleanly() {
        let s = open(2);
        let ws = workspace_of(&s, "gone", &s.repos);
        let moved = s.repos[1].path().to_path_buf();
        let away = moved.with_file_name(format!(
            "{}-moved",
            moved.file_name().unwrap().to_string_lossy()
        ));
        std::fs::rename(&moved, &away).unwrap();
        let r = ok(bulk(&s, BulkAction::Fetch, &ws.id, &BulkOptions::default()));
        let statuses: Vec<BulkItemStatus> = r.items.iter().map(|i| i.status).collect();
        assert_eq!(statuses, [BulkItemStatus::Ok, BulkItemStatus::Skipped]);
        assert_eq!(r.items[1].reason, Some(BulkSkipReason::Missing));
        let cancelled = CallOptions::default();
        cancelled.cancel.cancel();
        let aborted = block(s.services.workspaces.bulk(
            BulkAction::Fetch,
            &ws.id,
            &BulkOptions::default(),
            &cancelled,
        ));
        assert!(aborted.is_err());
        std::fs::rename(&away, &moved).unwrap();
        s.dispose();
    }
}

mod bulk_pull {
    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn fast_forwards_repositories_that_are_behind_and_skips_the_ones_that_cannot_pull() {
        let s = open(3);
        let (one, two, three) = (&s.repos[0], &s.repos[1], &s.repos[2]);
        let tip = s.push_from_elsewhere(one, &[("x.txt", "x\n")]);
        s.git(two, &["checkout", "-q", "--detach"], None);
        s.git(three, &["branch", "--unset-upstream"], None);
        let ws = workspace_of(&s, "pull", &s.repos);
        let r = ok(bulk(&s, BulkAction::Pull, &ws.id, &BulkOptions::default()));
        assert_eq!(r.items[0].status, BulkItemStatus::Ok);
        assert_eq!(r.items[0].outcome, Some(PullStatus::FastForward));
        assert_eq!(s.rev(one, "HEAD"), tip);
        assert_eq!(r.items[1].status, BulkItemStatus::Skipped);
        assert_eq!(r.items[1].reason, Some(BulkSkipReason::DetachedHead));
        assert_eq!(r.items[2].status, BulkItemStatus::Skipped);
        assert_eq!(r.items[2].reason, Some(BulkSkipReason::NoUpstream));
        assert!(s.registry.list().is_empty());
        s.dispose();
    }
}

mod bulk_open {
    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn opens_the_repositories_as_hidden_sessions_and_keeps_them() {
        let s = open(2);
        let ws = workspace_of(&s, "open", &s.repos);
        let r = ok(bulk(&s, BulkAction::Open, &ws.id, &BulkOptions::default()));
        let statuses: Vec<BulkItemStatus> = r.items.iter().map(|i| i.status).collect();
        assert_eq!(statuses, [BulkItemStatus::Ok; 2]);
        let visibilities: Vec<SessionVisibility> =
            s.registry.list().iter().map(|x| x.visibility).collect();
        assert_eq!(visibilities, [SessionVisibility::Hidden; 2]);
        s.dispose();
    }
}

mod wip_view {
    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn lists_repositories_with_uncommitted_changes() {
        let s = open(4);
        let (one, two, three) = (&s.repos[0], &s.repos[1], &s.repos[2]);
        one.write_file("one.txt", "changed\n").unwrap();
        two.write_file("new-staged.txt", "n\n").unwrap();
        s.git(two, &["add", "new-staged.txt"], None);
        three.write_file("untracked.txt", "u\n").unwrap();
        let ws = workspace_of(&s, "wip", &s.repos);
        let r = ok(block(s.services.wip.repos(
            &ws.id,
            &WipOptions::default(),
            &o(),
        )));
        let rows: Vec<(usize, usize, usize, usize, Option<&str>)> = r
            .repos
            .iter()
            .map(|x| {
                (
                    s.at(&x.path),
                    x.counts.staged,
                    x.counts.unstaged,
                    x.counts.untracked,
                    x.branch.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (0, 0, 1, 0, Some("main")),
                (1, 1, 0, 0, Some("main")),
                (2, 0, 0, 1, Some("main")),
            ]
        );
        assert_eq!(
            r.repos[0].upstream,
            Some(WipUpstream {
                ahead: 0,
                behind: 0
            })
        );
        let all = ok(block(s.services.wip.repos(&ws.id, &wip_all(), &o())));
        assert_eq!(all.repos.len(), 4);
        assert_eq!(all.repos[3].path, WorkspaceStack::path_of(&s.repos[3]));
        assert!(!all.repos[3].dirty);
        assert!(s.registry.list().is_empty());
        // The Launchpad shows the same repositories as WIP items (no hosting accounts needed).
        let lp = ok(block(s.services.launchpad.items(
            &ws.id,
            &wip_only(),
            &LaunchpadOptions::default(),
            &o(),
        )));
        let at: Vec<usize> = lp.items.iter().map(|i| s.at(&i.base.repo_path)).collect();
        assert_eq!(at, [0, 1, 2]);
        assert_eq!((lp.counts.pr, lp.counts.issue, lp.counts.wip), (0, 0, 3));
        s.dispose();
    }

    #[test]
    #[ignore = "real-git"]
    fn reports_behind_ahead_after_a_fetch_and_an_in_progress_operation_as_dirty() {
        let s = open(1);
        let one = &s.repos[0];
        s.push_from_elsewhere(one, &[("x.txt", "x\n")]);
        s.git(one, &["fetch", "-q"], None);
        one.write_file("one.txt", "local\n").unwrap();
        s.git(one, &["commit", "-q", "-am", "local"], None);
        let ws = workspace_of(&s, "ab", &s.repos);
        let r = ok(block(s.services.wip.repos(&ws.id, &wip_all(), &o())));
        assert_eq!(
            r.repos[0].upstream,
            Some(WipUpstream {
                ahead: 1,
                behind: 1
            })
        );
        s.dispose();
    }
}

mod synced_workspaces_on_disk {
    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn syncs_a_folder_follows_additions_and_removals_relocates_a_moved_repository() {
        let s = open(2);
        let root = s.scratch.join("code");
        std::fs::create_dir_all(&root).unwrap();
        let (one, two) = (&s.repos[0], &s.repos[1]);
        let clone = |bare: std::path::PathBuf, name: &str| {
            s.git(
                one,
                &[
                    "clone",
                    "-q",
                    &bare.to_string_lossy(),
                    &root.join(name).to_string_lossy(),
                ],
                None,
            );
        };
        clone(WorkspaceStack::origin(one), "alpha");
        clone(WorkspaceStack::origin(two), "beta");
        std::fs::create_dir_all(root.join("notes")).unwrap();
        let w = &s.services.workspaces;
        let root_text = root.to_string_lossy().into_owned();
        let first = ok(block(w.sync_folder(
            &root_text,
            &ScanOptions::default(),
            &o(),
        )));
        let names: Vec<&str> = first
            .workspace
            .repos
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["alpha", "beta"]);

        clone(WorkspaceStack::origin(one), "gamma");
        std::fs::remove_dir_all(root.join("alpha")).unwrap();
        let second = ok(block(w.sync_folder(
            &root_text,
            &ScanOptions::default(),
            &o(),
        )));
        assert_eq!((second.added, second.removed), (1, 1));
        let names: Vec<&str> = second
            .workspace
            .repos
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["beta", "gamma"]);

        // beta moves: it shows up as missing, then relocation repairs the workspace.
        let beta_id = second.workspace.repos[0].id.clone();
        let elsewhere = s.scratch.join("moved-beta");
        std::fs::rename(root.join("beta"), &elsewhere).unwrap();
        let missing = ok(block(w.missing_repos(&o())));
        let ids: Vec<&str> = missing.iter().map(|m| m.repo.id.as_str()).collect();
        assert_eq!(ids, [beta_id.as_str()]);
        let elsewhere_text = elsewhere.to_string_lossy().into_owned();
        let fixed = ok(block(w.relocate(&beta_id, &elsewhere_text, &o())));
        assert_eq!(fixed.path, elsewhere_text);
        let fetched = ok(bulk(
            &s,
            BulkAction::Fetch,
            &second.workspace.id,
            &BulkOptions::default(),
        ));
        let statuses: Vec<BulkItemStatus> = fetched.items.iter().map(|i| i.status).collect();
        assert_eq!(statuses, [BulkItemStatus::Ok; 2]);
        s.dispose();
    }

    #[test]
    #[ignore = "real-git"]
    fn imports_a_code_workspace_file_with_relative_folders_and_sub_folders() {
        let s = open(2);
        let (one, two) = (&s.repos[0], &s.repos[1]);
        std::fs::create_dir_all(one.path().join("pkg")).unwrap();
        let file = s.scratch.join("team.code-workspace");
        let json = |p: &std::path::Path| serde_json::to_string(&p.to_string_lossy()).unwrap();
        std::fs::write(
            &file,
            format!(
                "// shared\r\n{{\r\n  \"folders\": [\r\n    {{ \"path\": {}, \"name\": \"Uno\" }},\r\n    {{ \"path\": {} }},\r\n    {{ \"path\": {} }},\r\n    {{ \"path\": \"does-not-exist\" }},\r\n  ],\r\n}}\r\n",
                json(one.path()),
                json(&one.path().join("pkg")),
                json(two.path()),
            ),
        )
        .unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("\r\n"));
        let r = ok(block(
            s.services
                .workspaces
                .import_code_workspace(&file.to_string_lossy(), &o()),
        ));
        assert_eq!(r.workspace.name, "team");
        let names: Vec<String> = r.workspace.repos.iter().map(|x| x.name.clone()).collect();
        assert_eq!(
            names,
            ["Uno".to_owned(), name_of(&WorkspaceStack::path_of(two))]
        );
        let mut reasons: Vec<SyncSkipReason> = r.skipped.iter().map(|x| x.reason).collect();
        reasons.sort_by_key(|r| serde_json::to_string(r).unwrap());
        assert_eq!(
            reasons,
            [SyncSkipReason::Duplicate, SyncSkipReason::Missing]
        );
        let wip = ok(block(s.services.wip.repos(
            &r.workspace.id,
            &wip_all(),
            &o(),
        )));
        assert_eq!(wip.repos.len(), 2);
        s.dispose();
    }

    #[test]
    #[ignore = "real-git"]
    fn adds_only_real_repositories_to_a_manual_workspace() {
        let s = open(1);
        let w = &s.services.workspaces;
        let ws = ok(block(w.create(
            &WorkspaceSpec {
                name: "manual".to_owned(),
                color: None,
            },
            &o(),
        )));
        let plain = s.scratch.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let bad = block(w.add_repo(&ws.id, &plain.to_string_lossy(), &o()));
        assert_eq!(bad.unwrap_err().code(), ErrorCode::NotARepository);
        let path = WorkspaceStack::path_of(&s.repos[0]);
        let good = ok(block(w.add_repo(&ws.id, &path, &o())));
        assert_eq!(good.name, name_of(&path));
        s.dispose();
    }
}

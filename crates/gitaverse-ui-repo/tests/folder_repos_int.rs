//! The repositories below a folder through the real core and real git (F-195): `folders.scan`
//! and `folders.repos` behind the bridge, with the fixture folder of every repository kind.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, folders on disk"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_git_fixtures::{IsolatedGitEnv, WorkspaceFolder, workspace_folder};
use gitaverse_kernel::{CallOptions, CancellationToken};
use gitaverse_ui_model::folder_repos::RepoHead;
use gitaverse_ui_model::{BridgeEvent, FolderRepoKind, GitBridge};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, o, ok, parts, run};

fn text(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

fn fixture(iso: &IsolatedGitEnv) -> WorkspaceFolder {
    workspace_folder(iso, &iso.home().join("work")).unwrap()
}

fn cancelled() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

#[test]
fn a_scan_lists_the_repositories_with_their_kinds_and_reports_progress() {
    let iso = IsolatedGitEnv::new();
    let folder = fixture(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
        let events: Arc<Mutex<Vec<BridgeEvent>>> = Arc::default();
        let into = Arc::clone(&events);
        let _sub = bridge.subscribe(Box::new(move |e| into.lock().unwrap().push(e.clone())));

        let scan = ok(bridge
            .scan_folder_repos(text(&folder.root), "scan-1".to_owned(), 0, o())
            .await);
        let mut rows: Vec<_> = scan
            .repos
            .iter()
            .map(|r| (r.rel.clone(), r.kind.clone(), r.via_symlink))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        let mut expected = vec![
            ("archive/site.git".to_owned(), FolderRepoKind::Bare, false),
            ("shop/api".to_owned(), FolderRepoKind::Repository, false),
            (
                "shop/api-hotfix".to_owned(),
                FolderRepoKind::LinkedWorktree {
                    main: rows
                        .iter()
                        .find(|r| r.0 == "shop/api-hotfix")
                        .and_then(|r| match &r.1 {
                            FolderRepoKind::LinkedWorktree { main } => main.clone(),
                            _ => None,
                        }),
                },
                false,
            ),
            ("shop/web".to_owned(), FolderRepoKind::Repository, false),
            (
                "tools/scripts".to_owned(),
                FolderRepoKind::Repository,
                false,
            ),
        ];
        if folder.tool_link.is_some() {
            expected.push(("tool-link".to_owned(), FolderRepoKind::Repository, true));
        }
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(rows, expected);
        assert!(scan.cut.is_none());
        assert!(scan.depth_limited, "deep/a/b/c/d/e/far lies past 5 levels");
        assert!(scan.directories > 0);

        // The events carry the scan id, and what they found adds up to the final list.
        eventually(|| {
            let seen = events.lock().unwrap().clone();
            let mut found: Vec<String> = Vec::new();
            for e in &seen {
                if let BridgeEvent::FolderScanProgress {
                    scan_id, found: f, ..
                } = e
                {
                    assert_eq!(scan_id, "scan-1");
                    found.extend(f.iter().map(|r| r.rel.clone()));
                }
            }
            found.sort();
            let mut all: Vec<String> = scan.repos.iter().map(|r| r.rel.clone()).collect();
            all.sort();
            async move { found == all }
        })
        .await;
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

#[test]
fn summaries_give_branch_changes_upstream_and_last_commit_and_fail_for_a_bare_one() {
    let iso = IsolatedGitEnv::new();
    let folder = fixture(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
        let asked = [
            &folder.shop_api,
            &folder.shop_web,
            &folder.tools_scripts,
            &folder.api_hotfix,
            &folder.archive_site,
        ]
        .map(|p| text(p));
        let answer = ok(bridge.folder_repo_summaries(asked.to_vec(), o()).await);
        let of = |p: &std::path::Path| {
            let path = text(p);
            answer.repos.iter().find(|s| s.path == path).unwrap()
        };

        let api = of(&folder.shop_api);
        assert_eq!(api.head, RepoHead::Branch);
        assert_eq!(api.branch.as_deref(), Some("main"));
        assert_eq!((api.changed, api.conflicted, api.dirty), (3, 0, true));
        assert_eq!(api.operation, None);
        let last = api.last_commit.as_ref().unwrap();
        assert!(!last.oid.is_empty() && !last.summary.is_empty() && !last.author.is_empty());
        assert!(last.time_ms > 0 && last.time_ms % 1000 == 0);

        let web = of(&folder.shop_web);
        assert_eq!(web.branch.as_deref(), Some("feat/cart"));
        assert_eq!((web.ahead, web.behind), (Some(2), Some(0)));
        assert_eq!((web.changed, web.dirty), (0, false));

        let scripts = of(&folder.tools_scripts);
        assert_eq!(scripts.head, RepoHead::Detached);
        assert_eq!(scripts.branch, None);
        assert_eq!(scripts.changed, 1);

        assert_eq!(of(&folder.api_hotfix).branch.as_deref(), Some("hotfix/1.2"));

        // The bare repository has no working tree: it is the one failure.
        assert_eq!(answer.repos.len(), 4);
        assert_eq!(answer.failures.len(), 1);
        let (path, message) = &answer.failures[0];
        assert_eq!(*path, text(&folder.archive_site));
        assert_ne!(message, "");
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

#[test]
fn a_cancelled_call_answers_cancelled() {
    let iso = IsolatedGitEnv::new();
    let folder = fixture(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
        let e = bridge
            .scan_folder_repos(text(&folder.root), "scan-2".to_owned(), 0, cancelled())
            .await
            .unwrap_err();
        assert_eq!(e.code, "Cancelled");
        let e = bridge
            .folder_repo_summaries(vec![text(&folder.shop_api)], cancelled())
            .await
            .unwrap_err();
        assert_eq!(e.code, "Cancelled");
        // The core still answers afterwards.
        assert!(
            bridge
                .scan_folder_repos(text(&folder.root), "scan-3".to_owned(), 0, o())
                .await
                .is_ok()
        );
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

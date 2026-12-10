//! Repositories in a folder (F-195, Rust addition): `folders.scan`, `folders.repos` and the
//! `folders.scanProgress` event over the real folder service on an in-memory file system.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, Event, Method};
use gitaverse_api_productivity::events::FoldersScanProgress;
use gitaverse_api_productivity::methods::{FoldersRepos, FoldersScan};
use gitaverse_api_productivity::{
    FolderRepoDto, FolderRepoFailureDto, FolderRepoSummariesDto, FolderRepoSummaryDto,
    FolderScanDto, FoldersReposParams, FoldersScanParams, FoldersScanProgressPayload,
    LastCommitDto, UpstreamDto,
};
use gitaverse_application::WipOperation;
use gitaverse_domain::HeadKind;
use gitaverse_kernel::ErrorCode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use support::unit_rig::{Omit, UnitRig, boot, boot_without, seed_repos};
use support::{code_of, must, named, run, settle};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn scan_params(path: &str, scan_id: Option<&str>) -> FoldersScanParams {
    FoldersScanParams {
        path: path.to_owned(),
        scan_id: scan_id.map(str::to_owned),
        max_depth: None,
        max_repos: None,
        max_directories: None,
        include_hidden: None,
    }
}

async fn scan(c: &ApiClient, p: FoldersScanParams) -> Result<FolderScanDto, ErrorDto> {
    c.call::<FoldersScan>(p, &o()).await
}

/// A tree with repositories at several depths, a linked worktree, a bare repository and a
/// skipped folder.
fn seed(rig: &UnitRig) {
    seed_repos(
        &rig.fs,
        &["/w/a", "/w/g/b", "/w/g/h/c", "/w/node_modules/x"],
    );
    rig.fs.seed([
        ("/w/wt/.git", "gitdir: /w/a/.git/worktrees/wt\n"),
        ("/w/site.git/HEAD", "ref: refs/heads/main\n"),
        ("/w/site.git/objects/x", ""),
        ("/w/site.git/refs/x", ""),
    ]);
}

#[test]
fn both_methods_are_served_under_their_names() {
    assert_eq!(FoldersScan::NAME, "folders.scan");
    assert_eq!(FoldersRepos::NAME, "folders.repos");
    assert_eq!(FoldersScanProgress::NAME, "folders.scanProgress");
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        seed(&rig);
        let r = must(scan(&rig.client, scan_params("/w", None)).await);
        assert_eq!(r.root, "/w");
        let rels: Vec<&str> = r.repos.iter().map(|x| x.rel.as_str()).collect();
        assert_eq!(rels, ["a", "site.git", "wt", "g/b", "g/h/c"]);
        let kinds: Vec<&str> = r.repos.iter().map(|x| x.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "repository",
                "bare",
                "linkedWorktree",
                "repository",
                "repository"
            ]
        );
        assert_eq!(r.repos[2].main.as_deref(), Some("/w/a"));
        assert_eq!(r.repos[4].depth, 3);
        assert_eq!(r.cut, None);
        assert!(!r.depth_limited);
        let cut = must(
            scan(
                &rig.client,
                FoldersScanParams {
                    max_repos: Some(1),
                    max_depth: Some(1),
                    ..scan_params("/w", None)
                },
            )
            .await,
        );
        assert_eq!(cut.cut.as_deref(), Some("repos"));
        assert_eq!(cut.repos.len(), 1);
        let shallow = must(
            scan(
                &rig.client,
                FoldersScanParams {
                    max_depth: Some(1),
                    ..scan_params("/w", None)
                },
            )
            .await,
        );
        assert!(shallow.depth_limited);
        rig.dispose().await;
    });
}

#[test]
fn the_service_errors_reach_the_client() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.fs.seed([("/w/file", "x")]);
        for (path, code) in [
            ("/nope", ErrorCode::NotFound),
            ("relative", ErrorCode::InvalidArgument),
            ("/w/file", ErrorCode::InvalidArgument),
        ] {
            assert_eq!(
                code_of(scan(&rig.client, scan_params(path, None)).await),
                code,
                "{path}"
            );
        }
        rig.dispose().await;
    });
}

#[test]
fn without_the_service_both_methods_answer_unsupported() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Folders]).await;
        assert_eq!(
            code_of(scan(&rig.client, scan_params("/w", Some("s"))).await),
            ErrorCode::Unsupported
        );
        let r = rig
            .client
            .call::<FoldersRepos>(
                FoldersReposParams {
                    paths: vec!["/w/a".to_owned()],
                    concurrency: None,
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(r), ErrorCode::Unsupported);
        rig.dispose().await;
    });
}

#[test]
fn a_scan_with_a_scan_id_sends_progress_that_adds_up_to_the_result_and_none_without() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        seed(&rig);
        // Enough plain folders for two reports without a repository.
        for i in 0..520 {
            rig.fs.seed_dir(&format!("/w/plain/d{i:03}"));
        }
        let r = must(scan(&rig.client, scan_params("/w", None)).await);
        settle().await;
        assert!(named::<FoldersScanProgress>(&rig.events).is_empty());

        let with_id = must(scan(&rig.client, scan_params("/w", Some("scan-7"))).await);
        assert_eq!(with_id, r);
        settle().await;
        let events = named::<FoldersScanProgress>(&rig.events);
        assert!(!events.is_empty());
        assert!(
            events
                .iter()
                .all(|e| e.scan_id == "scan-7" && e.root == "/w")
        );
        let found: Vec<FolderRepoDto> = events.iter().flat_map(|e| e.found.clone()).collect();
        assert_eq!(found, r.repos);
        // Reports every 250 folders even when they found nothing.
        assert!(
            events
                .iter()
                .any(|e| e.found.is_empty() && e.directories == 250)
        );
        let dirs: Vec<u32> = events.iter().map(|e| e.directories).collect();
        assert!(dirs.windows(2).all(|w| w[0] <= w[1]));
        // A second connection receives them too (every connection).
        let (other, other_events) = rig.connect();
        must(scan(&rig.client, scan_params("/w", Some("scan-8"))).await);
        settle().await;
        assert!(
            named::<FoldersScanProgress>(&other_events)
                .iter()
                .any(|e| e.scan_id == "scan-8")
        );
        other.dispose();
        rig.dispose().await;
    });
}

#[test]
fn repos_answers_per_path_failures_in_the_order_asked() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        seed(&rig);
        let r = must(
            rig.client
                .call::<FoldersRepos>(
                    FoldersReposParams {
                        paths: vec!["relative/x".to_owned(), "/w/gone".to_owned()],
                        concurrency: Some(2),
                    },
                    &o(),
                )
                .await,
        );
        assert!(r.repos.is_empty());
        let failures: Vec<(&str, ErrorCode)> = r
            .failures
            .iter()
            .map(|f| (f.path.as_str(), f.error.code))
            .collect();
        assert_eq!(
            failures,
            [
                ("relative/x", ErrorCode::InvalidArgument),
                ("/w/gone", ErrorCode::NotFound)
            ]
        );
        assert_eq!(
            r.failures[1].error.param("path"),
            Some(&serde_json::json!("/w/gone"))
        );
        rig.dispose().await;
    });
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let json = serde_json::to_value(value).unwrap();
    let back: T = serde_json::from_value(json).unwrap();
    assert_eq!(&back, value);
}

#[test]
fn the_dtos_survive_a_json_round_trip_in_their_wire_shape() {
    let repo = FolderRepoDto {
        path: "/w/wt".to_owned(),
        rel: "wt".to_owned(),
        kind: "linkedWorktree".to_owned(),
        main: Some("/w/a".to_owned()),
        via_symlink: true,
        depth: 1,
    };
    let scan = FolderScanDto {
        root: "/w".to_owned(),
        repos: vec![repo.clone()],
        cut: Some("directories".to_owned()),
        depth_limited: true,
        unreadable: 2,
        directories: 20_000,
    };
    let summary = FolderRepoSummaryDto {
        path: "/w/a".to_owned(),
        head: HeadKind::Branch,
        branch: Some("main".to_owned()),
        upstream: Some(UpstreamDto {
            ahead: 2,
            behind: 0,
        }),
        staged: 1,
        unstaged: 1,
        untracked: 1,
        conflicted: 0,
        changed: 3,
        dirty: true,
        operation: WipOperation::None,
        truncated: false,
        last_commit: Some(LastCommitDto {
            oid: "a".repeat(40),
            summary: "Add the orders endpoint".to_owned(),
            author: "Fixture User".to_owned(),
            time: 1_704_067_260,
        }),
    };
    let summaries = FolderRepoSummariesDto {
        repos: vec![summary.clone()],
        failures: vec![FolderRepoFailureDto {
            path: "/w/site.git".to_owned(),
            error: ErrorDto::new(ErrorCode::Unsupported, "k", "bare"),
        }],
    };
    let payload = FoldersScanProgressPayload {
        scan_id: "s".to_owned(),
        root: "/w".to_owned(),
        directories: 250,
        found: Vec::new(),
    };
    round_trip(&scan);
    round_trip(&summaries);
    round_trip(&payload);
    round_trip(&FoldersScanParams {
        max_depth: Some(8),
        ..scan_params("/w", Some("s"))
    });
    let json = serde_json::to_value(&repo).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "path": "/w/wt", "rel": "wt", "kind": "linkedWorktree", "main": "/w/a",
            "viaSymlink": true, "depth": 1
        })
    );
    let json = serde_json::to_value(&summary).unwrap();
    assert_eq!(json["lastCommit"]["summary"], "Add the orders endpoint");
    assert_eq!(json["upstream"]["ahead"], 2);
    assert_eq!(json["head"], "branch");
    assert_eq!(serde_json::to_value(&scan).unwrap()["depthLimited"], true);
    assert_eq!(
        serde_json::to_value(&payload).unwrap(),
        serde_json::json!({ "scanId": "s", "root": "/w", "directories": 250, "found": [] })
    );
}

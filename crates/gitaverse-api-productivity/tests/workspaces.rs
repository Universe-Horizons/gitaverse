//! Methods of workspaces, Launchpad and WIP over the real workspace service on an in-memory
//! file system (port of `workspaces.test.ts`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::path::Path;

use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, NoParams};
use gitaverse_api_productivity::methods::{
    LaunchpadItems, WipRepos, WorkspacesAddRepo, WorkspacesBulk, WorkspacesCreate, WorkspacesGet,
    WorkspacesImportCodeWorkspace, WorkspacesInclude, WorkspacesList, WorkspacesMissing,
    WorkspacesRefresh, WorkspacesRelocate, WorkspacesRemove, WorkspacesRemoveRepo,
    WorkspacesReorder, WorkspacesSetAlias, WorkspacesSetFavourite, WorkspacesSyncFolder,
    WorkspacesUpdate,
};
use gitaverse_api_productivity::{
    BulkResultDto, LaunchpadDetailDto, LaunchpadItemsParams, LaunchpadSkippedDto, SyncResultDto,
    WipReposParams, WipSkippedDto, WorkspaceDto, WorkspaceRepoDto, WorkspacesAddRepoParams,
    WorkspacesBulkParams, WorkspacesCreateParams, WorkspacesGetParams,
    WorkspacesImportCodeWorkspaceParams, WorkspacesListParams, WorkspacesRefreshParams,
    WorkspacesRelocateParams, WorkspacesRemoveParams, WorkspacesRemoveRepoParams,
    WorkspacesReorderParams, WorkspacesSetAliasParams, WorkspacesSetFavouriteParams,
    WorkspacesSyncFolderParams, WorkspacesUpdateParams, WorkspacesUpdatePatch,
};
use gitaverse_application::{
    BulkAction, BulkItemStatus, LaunchpadCounts, LaunchpadDetail, LaunchpadFailure, LaunchpadIssue,
    LaunchpadItem, LaunchpadItemBase, LaunchpadKind, LaunchpadPullRequest, LaunchpadResult,
    LaunchpadScope, LaunchpadSkipReason, LaunchpadSkipped, LaunchpadSource, LaunchpadWip,
    StatusCounts, WipFailure, WipOperation, WipRepo, WipReport, WipSkipReason, WipSkipped,
    WipUpstream, WorkspaceKind,
};
use gitaverse_domain::HeadKind;
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode, Message};
use gitaverse_ports::{
    FileSystemPort, HostedIssueState, HostedPrState, HostedReviewState, RemoveOptions,
};
use support::unit_rig::{Omit, UnitRig, boot, boot_without, seed_repos};
use support::{code_of, lock, must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

async fn create(c: &ApiClient, name: &str, color: Option<&str>) -> WorkspaceDto {
    must(
        c.call::<WorkspacesCreate>(
            WorkspacesCreateParams {
                name: name.to_owned(),
                color: color.map(str::to_owned),
            },
            &o(),
        )
        .await,
    )
}

async fn list(c: &ApiClient) -> Vec<WorkspaceDto> {
    must(
        c.call::<WorkspacesList>(WorkspacesListParams::default(), &o())
            .await,
    )
    .workspaces
}

async fn get(c: &ApiClient, id: &str, check_missing: bool) -> Result<WorkspaceDto, ErrorDto> {
    c.call::<WorkspacesGet>(
        WorkspacesGetParams {
            id: id.to_owned(),
            check_missing: check_missing.then_some(true),
        },
        &o(),
    )
    .await
}

async fn add_repo(
    c: &ApiClient,
    workspace_id: &str,
    path: &str,
) -> Result<WorkspaceRepoDto, ErrorDto> {
    c.call::<WorkspacesAddRepo>(
        WorkspacesAddRepoParams {
            workspace_id: workspace_id.to_owned(),
            path: path.to_owned(),
        },
        &o(),
    )
    .await
}

async fn sync_folder(
    c: &ApiClient,
    path: &str,
    max_repos: Option<u32>,
) -> Result<SyncResultDto, ErrorDto> {
    c.call::<WorkspacesSyncFolder>(
        WorkspacesSyncFolderParams {
            path: path.to_owned(),
            max_depth: None,
            max_repos,
            include_hidden: None,
            max_directories: None,
        },
        &o(),
    )
    .await
}

fn names(repos: &[WorkspaceRepoDto]) -> Vec<&str> {
    let mut n: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
    n.sort_unstable();
    n
}

async fn remove_dir(rig: &UnitRig, path: &str) {
    rig.fs
        .remove(
            Path::new(path),
            &RemoveOptions { recursive: true },
            &CallOptions::default(),
        )
        .await
        .unwrap();
}

// --- workspaces CRUD ----------------------------------------------------------------------------

#[test]
fn creates_lists_gets_updates_reorders_and_removes() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        let a = create(c, "Alpha", Some("#112233")).await;
        let b = create(c, "Beta", None).await;
        assert_eq!(a.name, "Alpha");
        assert_eq!(a.kind, WorkspaceKind::Manual);
        assert_eq!(a.color.as_deref(), Some("#112233"));
        assert!(a.repos.is_empty());
        assert!(b.color.is_none());
        let listed: Vec<String> = list(c).await.into_iter().map(|w| w.name).collect();
        assert_eq!(listed, ["Alpha", "Beta"]);
        assert_eq!(must(get(c, &a.id, false).await).id, a.id);

        let u = must(
            c.call::<WorkspacesUpdate>(
                WorkspacesUpdateParams {
                    id: a.id.clone(),
                    patch: WorkspacesUpdatePatch {
                        name: Some("Alpha 2".into()),
                        color: Some(None),
                        hidden: Some(true),
                        favourite: Some(true),
                    },
                },
                &o(),
            )
            .await,
        );
        assert_eq!(u.name, "Alpha 2");
        assert!(u.favourite && u.hidden);
        assert!(u.color.is_none());

        must(
            c.call::<WorkspacesReorder>(
                WorkspacesReorderParams {
                    ids: vec![b.id.clone(), a.id.clone()],
                },
                &o(),
            )
            .await,
        );
        let ids: Vec<String> = list(c).await.into_iter().map(|w| w.id).collect();
        assert_eq!(ids, [b.id.clone(), a.id.clone()]);
        must(
            c.call::<WorkspacesRemove>(WorkspacesRemoveParams { id: a.id.clone() }, &o())
                .await,
        );
        assert_eq!(list(c).await.len(), 1);
        rig.dispose().await;
    });
}

#[test]
fn refuses_unknown_ids_bad_names_and_duplicates_in_a_reorder() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        assert_eq!(code_of(get(c, "nope", false).await), ErrorCode::NotFound);
        assert_eq!(
            code_of(
                c.call::<WorkspacesRemove>(WorkspacesRemoveParams { id: "nope".into() }, &o())
                    .await
            ),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(
                c.call::<WorkspacesUpdate>(
                    WorkspacesUpdateParams {
                        id: "nope".into(),
                        patch: WorkspacesUpdatePatch::default()
                    },
                    &o()
                )
                .await
            ),
            ErrorCode::NotFound
        );
        let a = create(c, "A", None).await;
        let twice = c
            .call::<WorkspacesReorder>(
                WorkspacesReorderParams {
                    ids: vec![a.id.clone(), a.id.clone()],
                },
                &o(),
            )
            .await;
        assert!(twice.is_err());
        let ghost = c
            .call::<WorkspacesReorder>(
                WorkspacesReorderParams {
                    ids: vec!["ghost".into()],
                },
                &o(),
            )
            .await;
        assert!(ghost.is_err());
        rig.dispose().await;
    });
}

#[test]
fn unicode_names_round_trip() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let w = create(&rig.client, "Projekte ü 日本語 🎉", None).await;
        assert_eq!(
            must(get(&rig.client, &w.id, false).await).name,
            "Projekte ü 日本語 🎉"
        );
        rig.dispose().await;
    });
}

// --- workspace repositories ---------------------------------------------------------------------

#[test]
fn adds_a_repository_favourites_it_aliases_it_and_removes_it() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        seed_repos(&rig.fs, &["/work/app"]);
        let w = create(c, "W", None).await;
        let repo = must(add_repo(c, &w.id, "/work/app").await);
        assert_eq!(repo.path, "/work/app");
        assert_eq!(repo.name, "app");
        assert!(!repo.favourite);

        let fav = must(
            c.call::<WorkspacesSetFavourite>(
                WorkspacesSetFavouriteParams {
                    repo_id: repo.id.clone(),
                    favourite: true,
                },
                &o(),
            )
            .await,
        );
        assert!(fav.favourite);
        let alias = |alias: Option<&str>| WorkspacesSetAliasParams {
            repo_id: repo.id.clone(),
            alias: alias.map(str::to_owned),
        };
        let named = must(
            c.call::<WorkspacesSetAlias>(alias(Some("My App")), &o())
                .await,
        );
        assert_eq!(named.alias.as_deref(), Some("My App"));
        assert_eq!(named.name, "My App");
        let cleared = must(c.call::<WorkspacesSetAlias>(alias(None), &o()).await);
        assert!(cleared.alias.is_none());
        assert_eq!(cleared.name, "app");

        let got = must(get(c, &w.id, false).await);
        let ids: Vec<&str> = got.repos.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, [repo.id.as_str()]);
        must(
            c.call::<WorkspacesRemoveRepo>(
                WorkspacesRemoveRepoParams {
                    workspace_id: w.id.clone(),
                    repo_id: repo.id.clone(),
                },
                &o(),
            )
            .await,
        );
        assert!(must(get(c, &w.id, false).await).repos.is_empty());
        rig.dispose().await;
    });
}

#[test]
fn refuses_a_path_that_is_not_a_repository_and_unknown_records() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        rig.fs.seed_dir("/work/plain");
        let w = create(c, "W", None).await;
        assert!(add_repo(c, &w.id, "/work/plain").await.is_err());
        assert!(add_repo(c, &w.id, "/nowhere").await.is_err());
        assert!(add_repo(c, "ghost", "/x").await.is_err());
        let fav = c
            .call::<WorkspacesSetFavourite>(
                WorkspacesSetFavouriteParams {
                    repo_id: "ghost".into(),
                    favourite: true,
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(fav), ErrorCode::NotFound);
        let alias = c
            .call::<WorkspacesSetAlias>(
                WorkspacesSetAliasParams {
                    repo_id: "ghost".into(),
                    alias: Some("x".into()),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(alias), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn lists_missing_repositories_and_relocates_a_moved_one() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        seed_repos(&rig.fs, &["/work/old", "/work/new"]);
        let w = create(c, "W", None).await;
        let repo = must(add_repo(c, &w.id, "/work/old").await);
        let missing =
            || async { must(c.call::<WorkspacesMissing>(NoParams {}, &o()).await).missing };
        assert!(missing().await.is_empty());

        remove_dir(&rig, "/work/old").await;
        let gone = missing().await;
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].repo.id, repo.id);
        assert_eq!(gone[0].workspaces, ["W"]);
        let checked = must(get(c, &w.id, true).await);
        assert_eq!(checked.repos[0].missing, Some(true));

        let relocate = |path: &str| WorkspacesRelocateParams {
            repo_id: repo.id.clone(),
            new_path: path.to_owned(),
        };
        let moved = must(
            c.call::<WorkspacesRelocate>(relocate("/work/new"), &o())
                .await,
        );
        assert_eq!(moved.path, "/work/new");
        assert!(missing().await.is_empty());
        assert!(
            c.call::<WorkspacesRelocate>(relocate("/work/ghost"), &o())
                .await
                .is_err()
        );
        rig.dispose().await;
    });
}

// --- synced workspaces --------------------------------------------------------------------------

#[test]
fn sync_folder_scans_is_idempotent_skips_and_honours_limits() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        seed_repos(&rig.fs, &["/code/a", "/code/b", "/code/group/c"]);
        rig.fs.seed_dir("/code/plain");
        let first = must(sync_folder(c, "/code", None).await);
        assert!(first.created);
        assert_eq!((first.added, first.removed), (3, 0));
        assert!(!first.truncated);
        assert_eq!(first.workspace.kind, WorkspaceKind::Folder);
        assert_eq!(names(&first.workspace.repos), ["a", "b", "c"]);

        let again = must(sync_folder(c, "/code", None).await);
        assert!(!again.created);
        assert_eq!((again.added, again.removed), (0, 0));
        assert_eq!(again.workspace.id, first.workspace.id);

        let limited = must(sync_folder(c, "/code", Some(1)).await);
        assert!(limited.truncated);
        // A truncated scan never removes members.
        assert_eq!(limited.workspace.repos.len(), 3);
        assert_eq!(
            code_of(sync_folder(c, "relative/dir", None).await),
            ErrorCode::InvalidArgument
        );
        assert!(sync_folder(c, "/does/not/exist", None).await.is_err());
        rig.dispose().await;
    });
}

#[test]
fn removing_a_member_of_a_synced_workspace_excludes_it_until_included_again_adding_is_refused() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        seed_repos(&rig.fs, &["/code/a", "/code/b", "/other/z"]);
        let sync = must(sync_folder(c, "/code", None).await);
        let id = sync.workspace.id.clone();
        let a = sync.workspace.repos.iter().find(|r| r.name == "a").unwrap();
        must(
            c.call::<WorkspacesRemoveRepo>(
                WorkspacesRemoveRepoParams {
                    workspace_id: id.clone(),
                    repo_id: a.id.clone(),
                },
                &o(),
            )
            .await,
        );
        let refreshed = must(
            c.call::<WorkspacesRefresh>(WorkspacesRefreshParams { id: id.clone() }, &o())
                .await,
        );
        assert_eq!(names(&refreshed.workspace.repos), ["b"]);
        assert_eq!(refreshed.workspace.excluded, ["/code/a"]);
        let included = must(
            c.call::<WorkspacesInclude>(
                WorkspacesAddRepoParams {
                    workspace_id: id.clone(),
                    path: "/code/a".into(),
                },
                &o(),
            )
            .await,
        );
        assert_eq!(names(&included.workspace.repos), ["a", "b"]);
        assert_eq!(
            code_of(add_repo(c, &id, "/other/z").await),
            ErrorCode::PreconditionFailed
        );
        rig.dispose().await;
    });
}

#[test]
fn imports_a_code_workspace_file_reports_what_it_skipped_and_refreshes_on_re_import() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        seed_repos(&rig.fs, &["/proj/one", "/proj/two"]);
        rig.fs.seed([(
            "/proj/my.code-workspace",
            "{\n  // folders\n  \"folders\": [ { \"path\": \"one\" }, { \"path\": \"two\" }, { \"path\": \"missing\" } ],\n}",
        )]);
        let import = || WorkspacesImportCodeWorkspaceParams {
            path: "/proj/my.code-workspace".into(),
        };
        let r = must(
            c.call::<WorkspacesImportCodeWorkspace>(import(), &o())
                .await,
        );
        assert!(r.created);
        assert_eq!(r.workspace.kind, WorkspaceKind::CodeWorkspace);
        assert_eq!(r.workspace.name, "my");
        assert_eq!(names(&r.workspace.repos), ["one", "two"]);
        assert!(r.skipped.iter().any(|s| s.path == "/proj/missing"));
        let again = must(
            c.call::<WorkspacesImportCodeWorkspace>(import(), &o())
                .await,
        );
        assert!(!again.created);
        assert_eq!(again.workspace.id, r.workspace.id);
        rig.dispose().await;
    });
}

#[test]
fn rejects_a_malformed_code_workspace_file_and_a_relative_path() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.fs.seed([("/proj/bad.code-workspace", "{ not json")]);
        let import = |path: &str| WorkspacesImportCodeWorkspaceParams { path: path.into() };
        assert_eq!(
            code_of(
                rig.client
                    .call::<WorkspacesImportCodeWorkspace>(import("/proj/bad.code-workspace"), &o())
                    .await
            ),
            ErrorCode::ParseError
        );
        assert_eq!(
            code_of(
                rig.client
                    .call::<WorkspacesImportCodeWorkspace>(import("x.code-workspace"), &o())
                    .await
            ),
            ErrorCode::InvalidArgument
        );
        rig.dispose().await;
    });
}

// --- workspaces.bulk ----------------------------------------------------------------------------

fn bulk(action: BulkAction, workspace_id: &str) -> WorkspacesBulkParams {
    WorkspacesBulkParams {
        action,
        workspace_id: workspace_id.to_owned(),
        repo_ids: None,
        concurrency: None,
        fetch: None,
        pull: None,
        record: None,
        keep_open: None,
    }
}

async fn setup(rig: &UnitRig) -> WorkspaceDto {
    seed_repos(&rig.fs, &["/w/a", "/w/b", "/w/c"]);
    let w = create(&rig.client, "Bulk", None).await;
    for p in ["/w/a", "/w/b", "/w/c"] {
        must(add_repo(&rig.client, &w.id, p).await);
    }
    w
}

async fn run_bulk(rig: &UnitRig, p: WorkspacesBulkParams) -> BulkResultDto {
    must(rig.client.call::<WorkspacesBulk>(p, &o()).await)
}

#[test]
fn fetches_every_repository_one_item_each_with_tally_and_closes_the_sessions_it_opened() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let w = setup(&rig).await;
        let r = run_bulk(&rig, bulk(BulkAction::Fetch, &w.id)).await;
        assert_eq!(r.action, BulkAction::Fetch);
        assert_eq!(r.workspace_id, w.id);
        assert!(!r.cancelled);
        let paths: Vec<&str> = r.items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, ["/w/a", "/w/b", "/w/c"]);
        assert!(
            r.items
                .iter()
                .all(|i| i.status == BulkItemStatus::Ok && i.updates == Some(2))
        );
        assert_eq!(
            (
                r.summary.ok,
                r.summary.failed,
                r.summary.skipped,
                r.summary.cancelled,
                r.summary.conflicts
            ),
            (3, 0, 0, 0, 0)
        );
        assert_eq!(lock(&rig.fetch.log).len(), 3);
        assert_eq!(rig.workspace_sessions.closed().len(), 3);
        rig.dispose().await;
    });
}

#[test]
fn one_failing_repository_is_an_item_not_an_error_and_does_not_stop_the_others() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let w = setup(&rig).await;
        lock(&rig.fetch.fail).insert(
            "s:/w/b".to_owned(),
            AppError::new(
                ErrorCode::GitFailed,
                Message::new("net", "cannot reach https://u:hunter2@example.test/r.git"),
            ),
        );
        let r = run_bulk(&rig, bulk(BulkAction::Fetch, &w.id)).await;
        assert_eq!((r.summary.ok, r.summary.failed), (2, 1));
        let failed = r
            .items
            .iter()
            .find(|i| i.status == BulkItemStatus::Failed)
            .unwrap();
        assert_eq!(failed.path, "/w/b");
        assert_eq!(failed.error.as_ref().unwrap().code, ErrorCode::GitFailed);
        assert!(!serde_json::to_string(&r).unwrap().contains("hunter2"));
        rig.dispose().await;
    });
}

#[test]
fn restricts_to_repo_ids_and_an_unopenable_repository_is_a_failed_item() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let w = setup(&rig).await;
        let full = must(get(&rig.client, &w.id, false).await);
        let only: Vec<String> = full
            .repos
            .iter()
            .filter(|r| r.name != "c")
            .map(|r| r.id.clone())
            .collect();
        rig.workspace_sessions.fail_open(
            "/w/a",
            AppError::new(ErrorCode::Io, Message::new("io", "cannot open")),
        );
        let mut p = bulk(BulkAction::Fetch, &w.id);
        p.repo_ids = Some(only);
        p.concurrency = Some(1);
        let r = run_bulk(&rig, p).await;
        let items: Vec<(&str, BulkItemStatus)> = r
            .items
            .iter()
            .map(|i| (i.path.as_str(), i.status))
            .collect();
        assert_eq!(
            items,
            [
                ("/w/a", BulkItemStatus::Failed),
                ("/w/b", BulkItemStatus::Ok)
            ]
        );
        rig.dispose().await;
    });
}

#[test]
fn opens_sessions_for_open_and_keeps_them() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let w = setup(&rig).await;
        let r = run_bulk(&rig, bulk(BulkAction::Open, &w.id)).await;
        assert!(
            r.items
                .iter()
                .all(|i| i.status == BulkItemStatus::Ok && i.session_id.is_some())
        );
        assert!(rig.workspace_sessions.closed().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn an_unknown_workspace_is_not_found_a_host_without_bulk_services_answers_unsupported() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = rig
            .client
            .call::<WorkspacesBulk>(bulk(BulkAction::Fetch, "ghost"), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        rig.dispose().await;
        let rig = boot_without(&spawn, &[Omit::Workspaces]).await;
        assert_eq!(
            code_of(
                rig.client
                    .call::<WorkspacesList>(WorkspacesListParams::default(), &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code_of(
                rig.client
                    .call::<WorkspacesBulk>(bulk(BulkAction::Fetch, "w"), &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        rig.dispose().await;
    });
}

#[test]
fn cancelling_the_request_ends_the_run_with_cancelled_items_or_a_cancelled_error() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let w = setup(&rig).await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = rig
            .client
            .call::<WorkspacesBulk>(
                bulk(BulkAction::Fetch, &w.id),
                &ApiCallOptions {
                    cancel: Some(cancel),
                    ..ApiCallOptions::default()
                },
            )
            .await;
        match r {
            Ok(v) => assert!(v.cancelled || v.summary.cancelled > 0),
            Err(e) => assert!(matches!(e.code, ErrorCode::Cancelled | ErrorCode::Timeout)),
        }
        rig.dispose().await;
    });
}

// --- launchpad and wip --------------------------------------------------------------------------

fn base(id: &str, repo_id: &str, path: &str, name: &str, title: &str) -> LaunchpadItemBase {
    LaunchpadItemBase {
        id: id.into(),
        repo_id: repo_id.into(),
        repo_path: path.into(),
        repo_name: name.into(),
        title: title.into(),
        updated_at: None,
        web_url: None,
    }
}

fn wip_row(head: HeadKind, branch: Option<&str>) -> WipRepo {
    WipRepo {
        repo_id: "r2".into(),
        path: "/w/b".into(),
        name: "b".into(),
        head,
        branch: branch.map(str::to_owned),
        upstream: None,
        counts: StatusCounts::default(),
        truncated: false,
        stash_count: 0,
        operation: WipOperation::None,
        dirty: true,
    }
}

fn launchpad_result() -> LaunchpadResult {
    let mut pr_base = base("pr:1", "r1", "/w/a", "a", "Add 🎉");
    pr_base.updated_at = Some(5);
    pr_base.web_url = Some("https://tok:s3cr3t@example.test/a/pull/1".into());
    let mut wip = wip_row(HeadKind::Branch, Some("main"));
    wip.upstream = Some(WipUpstream {
        ahead: 1,
        behind: 2,
    });
    wip.counts = StatusCounts {
        staged: 1,
        unstaged: 2,
        untracked: 3,
        conflicted: 0,
        changed: 6,
    };
    wip.stash_count = 1;
    LaunchpadResult {
        items: vec![
            LaunchpadItem {
                base: pr_base,
                detail: LaunchpadDetail::Pr(LaunchpadPullRequest {
                    number: 1,
                    state: HostedPrState::Open,
                    draft: false,
                    author: "ada".into(),
                    head_branch: "feat".into(),
                    base_branch: "main".into(),
                    review_state: HostedReviewState::Approved,
                    mergeable: None,
                    labels: vec!["x".into()],
                }),
            },
            LaunchpadItem {
                base: base("issue:2", "r1", "/w/a", "a", "Bug"),
                detail: LaunchpadDetail::Issue(LaunchpadIssue {
                    number: 2,
                    key: "A-2".into(),
                    state: HostedIssueState::Closed,
                    author: "bob".into(),
                    labels: Vec::new(),
                    assignees: vec!["ada".into()],
                }),
            },
            LaunchpadItem {
                base: base("wip:r2", "r2", "/w/b", "b", "WIP on main"),
                detail: LaunchpadDetail::Wip(LaunchpadWip { wip }),
            },
        ],
        skipped: vec![LaunchpadSkipped {
            repo_id: "r3".into(),
            path: "/w/c".into(),
            source: LaunchpadSource::Pr,
            reason: LaunchpadSkipReason::NotHosted,
        }],
        failures: vec![LaunchpadFailure {
            repo_id: "r4".into(),
            path: "/w/d".into(),
            source: LaunchpadSource::Issue,
            error: AppError::new(
                ErrorCode::GitFailed,
                Message::new("n", "failed with Authorization: Bearer abc.def.ghi"),
            ),
        }],
        counts: LaunchpadCounts {
            pr: 1,
            issue: 1,
            wip: 1,
        },
        truncated: true,
    }
}

fn launchpad_params(workspace_id: &str) -> LaunchpadItemsParams {
    LaunchpadItemsParams {
        workspace_id: workspace_id.to_owned(),
        kinds: None,
        scope: None,
        repo_ids: None,
        text: None,
        state: None,
        drafts: None,
        limit: None,
        concurrency: None,
        max_pages: None,
        per_page: None,
    }
}

fn wip_params(workspace_id: &str) -> WipReposParams {
    WipReposParams {
        workspace_id: workspace_id.to_owned(),
        include_clean: None,
        concurrency: None,
        repo_ids: None,
    }
}

#[test]
fn launchpad_maps_all_item_kinds_redacts_urls_and_errors_and_passes_filters_through() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.launchpad.result) = launchpad_result();
        let mut p = launchpad_params("w1");
        p.kinds = Some(vec![LaunchpadKind::Pr, LaunchpadKind::Wip]);
        p.scope = Some(LaunchpadScope::Mine);
        p.text = Some("add".into());
        p.limit = Some(10);
        p.concurrency = Some(2);
        p.per_page = Some(20);
        let r = must(rig.client.call::<LaunchpadItems>(p, &o()).await);
        let kinds: Vec<&str> = r
            .items
            .iter()
            .map(|i| match i.detail {
                LaunchpadDetailDto::Pr(_) => "pr",
                LaunchpadDetailDto::Issue(_) => "issue",
                LaunchpadDetailDto::Wip(_) => "wip",
            })
            .collect();
        assert_eq!(kinds, ["pr", "issue", "wip"]);
        assert_eq!((r.counts.pr, r.counts.issue, r.counts.wip), (1, 1, 1));
        assert!(r.truncated);
        assert_eq!(
            r.skipped,
            [LaunchpadSkippedDto {
                repo_id: "r3".into(),
                path: "/w/c".into(),
                source: LaunchpadSource::Pr,
                reason: "notHosted".into()
            }]
        );
        assert_eq!(r.failures[0].error.code, ErrorCode::GitFailed);
        let text = serde_json::to_string(&r).unwrap();
        assert!(!text.contains("s3cr3t"));
        assert!(!text.contains("abc.def.ghi"));
        let LaunchpadDetailDto::Wip(w) = &r.items[2].detail else {
            panic!("not a wip item");
        };
        let up = w.wip.upstream.unwrap();
        assert_eq!((up.ahead, up.behind), (1, 2));
        assert!(w.wip.dirty);
        let calls = lock(&rig.launchpad.calls).clone();
        assert_eq!(calls[0].workspace_id, "w1");
        assert_eq!(
            calls[0].filters.kinds,
            Some(vec![LaunchpadKind::Pr, LaunchpadKind::Wip])
        );
        assert_eq!(calls[0].filters.scope, Some(LaunchpadScope::Mine));
        assert_eq!(calls[0].filters.text.as_deref(), Some("add"));
        assert_eq!(calls[0].filters.limit, Some(10));
        assert_eq!(calls[0].options.concurrency, Some(2));
        assert_eq!(calls[0].options.per_page, Some(20));
        assert!(calls[0].filters.state.is_none());
        rig.dispose().await;
    });
}

#[test]
fn service_errors_and_a_missing_service() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let no_workspace = || AppError::new(ErrorCode::NotFound, Message::new("x", "no workspace"));
        *lock(&rig.launchpad.failure) = Some(no_workspace());
        *lock(&rig.wip.failure) = Some(no_workspace());
        assert_eq!(
            code_of(
                rig.client
                    .call::<LaunchpadItems>(launchpad_params("w"), &o())
                    .await
            ),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(rig.client.call::<WipRepos>(wip_params("w"), &o()).await),
            ErrorCode::NotFound
        );
        rig.dispose().await;
        let rig = boot_without(&spawn, &[Omit::Launchpad, Omit::Wip]).await;
        assert_eq!(
            code_of(
                rig.client
                    .call::<LaunchpadItems>(launchpad_params("w"), &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code_of(rig.client.call::<WipRepos>(wip_params("w"), &o()).await),
            ErrorCode::Unsupported
        );
        rig.dispose().await;
    });
}

#[test]
fn wip_maps_the_report_and_passes_options_through() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut row = wip_row(HeadKind::Detached, None);
        row.counts = StatusCounts {
            staged: 0,
            unstaged: 1,
            untracked: 0,
            conflicted: 1,
            changed: 1,
        };
        row.truncated = true;
        row.operation = WipOperation::Rebase;
        *lock(&rig.wip.report) = WipReport {
            repos: vec![row],
            skipped: vec![WipSkipped {
                repo_id: "r5".into(),
                path: "/w/e".into(),
                reason: WipSkipReason::Missing,
            }],
            failures: vec![WipFailure {
                repo_id: "r6".into(),
                path: "/w/f".into(),
                error: AppError::new(ErrorCode::Io, Message::new("i", "broken")),
            }],
            examined: 3,
        };
        let mut p = wip_params("w1");
        p.include_clean = Some(true);
        p.repo_ids = Some(vec!["r2".into()]);
        p.concurrency = Some(4);
        let r = must(rig.client.call::<WipRepos>(p, &o()).await);
        assert_eq!(r.examined, 3);
        let repo = &r.repos[0];
        assert_eq!(repo.head, HeadKind::Detached);
        assert!(repo.branch.is_none());
        assert_eq!(repo.operation, WipOperation::Rebase);
        assert!(repo.truncated);
        assert!(repo.upstream.is_none());
        assert_eq!(
            r.skipped,
            [WipSkippedDto {
                repo_id: "r5".into(),
                path: "/w/e".into(),
                reason: "missing".into()
            }]
        );
        assert_eq!(r.failures[0].error.code, ErrorCode::Io);
        let calls = lock(&rig.wip.calls).clone();
        assert_eq!(calls[0].0, "w1");
        assert!(calls[0].1.include_clean);
        assert_eq!(calls[0].1.repo_ids, Some(vec!["r2".to_owned()]));
        assert_eq!(calls[0].1.concurrency, Some(4));
        rig.dispose().await;
    });
}

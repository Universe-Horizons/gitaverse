//! Port of `workspaces/workspace-service.test.ts`.

use std::sync::Mutex;

use gitaverse_kernel::Message;
use gitaverse_testing::{DocumentStoreOp, FileSystemOp, RecordingLogger};
use serde_json::json;

use super::*;
use crate::pool::lock;
use crate::test_support::{
    Harness, cancelled, code, harness, harness_with, o, remove_dir, run, seed_repos,
};

fn ready_with(extra: impl FnOnce(&mut WorkspaceServiceDeps)) -> Harness {
    let h = harness_with(extra);
    run(h.service.load(&o())).unwrap();
    h
}

fn ready() -> Harness {
    ready_with(|_| {})
}

fn spec(name: &str) -> WorkspaceSpec {
    WorkspaceSpec {
        name: name.to_owned(),
        color: None,
    }
}

fn create(h: &Harness, name: &str) -> Result<Workspace> {
    run(h.service.create(&spec(name), &o()))
}

fn list(h: &Harness) -> Vec<Workspace> {
    run(h.service.list(&ListOptions::default(), &o())).unwrap()
}

fn get(h: &Harness, id: &str) -> Result<Workspace> {
    run(h.service.get(id, &ListOptions::default(), &o()))
}

fn add(h: &Harness, ws: &str, path: &str) -> Result<WorkspaceRepo> {
    run(h.service.add_repo(ws, path, &o()))
}

fn ids(ws: &Workspace) -> Vec<&str> {
    ws.repos.iter().map(|r| r.id.as_str()).collect()
}

fn sync(h: &Harness, path: &str) -> Result<SyncResult> {
    run(h.service.sync_folder(path, &ScanOptions::default(), &o()))
}

fn import(h: &Harness, path: &str) -> Result<SyncResult> {
    run(h.service.import_code_workspace(path, &o()))
}

/// Records the reasons of `workspaces.changed`.
fn reasons(
    h: &Harness,
) -> (
    Arc<Mutex<Vec<WorkspaceChangeReason>>>,
    gitaverse_kernel::Release,
) {
    let seen: Arc<Mutex<Vec<WorkspaceChangeReason>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let release = h.service.events().on(move |e| {
        if let WorkspaceEvent::Changed { reason, .. } = e {
            lock(&sink).push(*reason);
        }
    });
    (seen, release)
}

mod manual_workspaces {
    use super::*;

    #[test]
    fn creates_lists_updates_orders_and_removes() {
        let h = ready();
        let (changes, _keep) = reasons(&h);
        let a = run(h.service.create(
            &WorkspaceSpec {
                name: " Work ".to_owned(),
                color: Some("#aabbcc".to_owned()),
            },
            &o(),
        ))
        .unwrap();
        let b = create(&h, "Home").unwrap();
        assert_eq!(a.id, "work");
        assert_eq!(a.name, "Work");
        assert_eq!(a.kind, WorkspaceKind::Manual);
        assert_eq!(a.color.as_deref(), Some("#aabbcc"));
        assert_eq!(a.order, 0);
        assert!(a.repos.is_empty());
        assert_eq!(b.order, 1);
        run(h
            .service
            .reorder(&["home".to_owned(), "work".to_owned()], &o()))
        .unwrap();
        let order: Vec<String> = list(&h).into_iter().map(|w| w.id).collect();
        assert_eq!(order, ["home", "work"]);
        let u = run(h.service.update(
            "work",
            &WorkspacePatch {
                name: Some("Job".to_owned()),
                hidden: Some(true),
                favourite: Some(true),
                color: Some(None),
            },
            &o(),
        ))
        .unwrap();
        assert_eq!(u.name, "Job");
        assert!(u.hidden);
        assert!(u.favourite);
        assert_eq!(u.color, None);
        run(h.service.remove("home", &o())).unwrap();
        assert_eq!(list(&h).len(), 1);
        assert_eq!(
            *lock(&changes),
            [
                WorkspaceChangeReason::Created,
                WorkspaceChangeReason::Created,
                WorkspaceChangeReason::Reordered,
                WorkspaceChangeReason::Updated,
                WorkspaceChangeReason::Removed
            ]
        );
    }

    #[test]
    fn validates_names_colours_and_uniqueness() {
        let h = ready();
        create(&h, "Work").unwrap();
        assert_eq!(code(create(&h, "  ")), ErrorCode::InvalidArgument);
        assert_eq!(code(create(&h, "a\nb")), ErrorCode::InvalidArgument);
        assert_eq!(
            code(create(&h, &"x".repeat(129))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(run(h.service.create(
                &WorkspaceSpec {
                    name: "x".to_owned(),
                    color: Some("red".to_owned())
                },
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(code(create(&h, "WORK")), ErrorCode::PreconditionFailed);
        create(&h, "Other").unwrap();
        let rename = |id: &str, name: &str| {
            run(h.service.update(
                id,
                &WorkspacePatch {
                    name: Some(name.to_owned()),
                    ..WorkspacePatch::default()
                },
                &o(),
            ))
        };
        assert_eq!(code(rename("other", "work")), ErrorCode::PreconditionFailed);
        assert_eq!(
            code(run(h.service.update(
                "nope",
                &WorkspacePatch {
                    hidden: Some(true),
                    ..WorkspacePatch::default()
                },
                &o()
            ))),
            ErrorCode::NotFound
        );
        assert_eq!(
            code(run(h.service.remove("nope", &o()))),
            ErrorCode::NotFound
        );
        assert_eq!(code(get(&h, "nope")), ErrorCode::NotFound);
        assert_eq!(
            code(run(h.service.reorder(&["work".to_owned()], &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(run(h
                .service
                .reorder(&["work".to_owned(), "work".to_owned()], &o()))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn adds_and_removes_repositories_idempotently() {
        let h = ready();
        seed_repos(&h.fs, &["/p/app", "/p/lib"]);
        h.fs.seed_dir("/p/plain");
        create(&h, "W").unwrap();
        let r = add(&h, "w", "/p/app/").unwrap();
        assert_eq!(r.id, "app");
        assert_eq!(r.path, "/p/app");
        assert_eq!(r.name, "app");
        assert!(!r.favourite);
        assert_eq!(add(&h, "w", "/p/app").unwrap().id, "app");
        add(&h, "w", "/p/lib").unwrap();
        assert_eq!(ids(&get(&h, "w").unwrap()), ["app", "lib"]);
        assert_eq!(code(add(&h, "w", "rel")), ErrorCode::InvalidArgument);
        assert_eq!(code(add(&h, "w", "/p/gone")), ErrorCode::NotFound);
        assert_eq!(code(add(&h, "w", "/p/plain")), ErrorCode::NotARepository);
        assert_eq!(code(add(&h, "zz", "/p/app")), ErrorCode::NotFound);
        run(h.service.remove_repo("w", "app", &o())).unwrap();
        assert_eq!(
            code(run(h.service.remove_repo("w", "app", &o()))),
            ErrorCode::NotFound
        );
        assert_eq!(ids(&get(&h, "w").unwrap()), ["lib"]);
    }

    #[test]
    fn shares_repository_records_between_workspaces_and_drops_unused_ones() {
        let h = ready();
        seed_repos(&h.fs, &["/p/app"]);
        create(&h, "A").unwrap();
        create(&h, "B").unwrap();
        add(&h, "a", "/p/app").unwrap();
        add(&h, "b", "/p/app").unwrap();
        run(h.service.remove("a", &o())).unwrap();
        assert_eq!(get(&h, "b").unwrap().repos.len(), 1);
        run(h.service.remove_repo("b", "app", &o())).unwrap();
        let stored = run(h.store.read(WORKSPACES_DOCUMENT_NAME, &o()))
            .unwrap()
            .unwrap();
        assert_eq!(stored.doc["repos"], json!([]));
    }

    #[test]
    fn keeps_favourite_repositories_and_sets_aliases() {
        let h = ready();
        seed_repos(&h.fs, &["/p/app"]);
        create(&h, "A").unwrap();
        add(&h, "a", "/p/app").unwrap();
        assert!(
            run(h.service.set_favourite("app", true, &o()))
                .unwrap()
                .favourite
        );
        assert_eq!(
            run(h.service.set_alias("app", Some("My App"), &o()))
                .unwrap()
                .name,
            "My App"
        );
        assert_eq!(
            run(h.service.set_alias("app", None, &o())).unwrap().name,
            "app"
        );
        assert_eq!(
            code(run(h.service.set_alias("app", Some(""), &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(run(h.service.set_favourite("zz", true, &o()))),
            ErrorCode::NotFound
        );
        run(h.service.remove_repo("a", "app", &o())).unwrap();
        assert_eq!(
            run(h.service.set_favourite("app", false, &o())).unwrap().id,
            "app"
        );
    }
}

mod synced_workspaces {
    use super::*;

    #[test]
    fn syncs_a_folder_picks_up_changes_and_honours_manual_removals() {
        let h = ready();
        seed_repos(&h.fs, &["/code/a", "/code/b"]);
        let first = sync(&h, "/code/").unwrap();
        assert!(first.created);
        assert_eq!((first.added, first.removed), (2, 0));
        assert!(!first.truncated);
        assert_eq!(first.workspace.name, "code");
        assert_eq!(first.workspace.kind, WorkspaceKind::Folder);
        assert_eq!(first.workspace.source.as_deref(), Some("/code"));
        seed_repos(&h.fs, &["/code/c"]);
        remove_dir(&h.fs, "/code/a");
        let second = sync(&h, "/code").unwrap();
        assert!(!second.created);
        assert_eq!((second.added, second.removed), (1, 1));
        run(h.service.remove_repo("code", "b", &o())).unwrap();
        let third = run(h.service.refresh("code", &o())).unwrap();
        assert_eq!(ids(&third.workspace), ["c"]);
        assert_eq!(
            third.skipped,
            [SyncSkipped {
                path: "/code/b".to_owned(),
                reason: SyncSkipReason::Excluded
            }]
        );
        let back = run(h.service.include("code", "/code/b", &o())).unwrap();
        let mut back_ids = ids(&back.workspace);
        back_ids.sort_unstable();
        assert_eq!(back_ids, ["b", "c"]);
    }

    #[test]
    fn never_removes_members_after_a_truncated_scan() {
        let h = ready();
        seed_repos(&h.fs, &["/code/a", "/code/b", "/code/c"]);
        sync(&h, "/code").unwrap();
        run(h.service.set_alias("c", Some("Charlie"), &o())).unwrap();
        let partial = run(h.service.sync_folder(
            "/code",
            &ScanOptions {
                max_repos: Some(1),
                ..ScanOptions::default()
            },
            &o(),
        ))
        .unwrap();
        assert!(partial.truncated);
        assert_eq!((partial.removed, partial.added), (0, 0));
        assert_eq!(ids(&partial.workspace), ["a", "b", "c"]);
        assert_eq!(partial.workspace.repos[2].alias.as_deref(), Some("Charlie"));
        let full = sync(&h, "/code").unwrap();
        assert!(!full.truncated);
        assert_eq!(full.removed, 0);
    }

    #[test]
    fn refuses_manual_edits_of_synced_workspaces() {
        let h = ready();
        seed_repos(&h.fs, &["/code/a", "/x/y"]);
        sync(&h, "/code").unwrap();
        let e = add(&h, "code", "/x/y").unwrap_err();
        assert_eq!(e.code(), ErrorCode::PreconditionFailed);
        assert_eq!(crate::errors::reason_of(&e), Some("syncedWorkspace"));
    }

    #[test]
    fn errors_on_bad_folders_and_manual_refresh() {
        let h = ready();
        create(&h, "M").unwrap();
        assert_eq!(code(sync(&h, "rel")), ErrorCode::InvalidArgument);
        assert_eq!(code(sync(&h, "/nope")), ErrorCode::NotFound);
        assert_eq!(
            code(run(h.service.refresh("m", &o()))),
            ErrorCode::PreconditionFailed
        );
        assert_eq!(
            code(run(h.service.refresh("zz", &o()))),
            ErrorCode::NotFound
        );
    }

    #[test]
    fn imports_a_code_workspace_file_mapping_sub_folders_to_their_repository() {
        let h = ready();
        seed_repos(&h.fs, &["/w/a", "/w/b"]);
        h.fs.seed_dir("/w/a/pkg");
        h.fs.seed_dir("/w/plain");
        h.fs.seed([(
            "/w/team.code-workspace",
            "{ // x\n \"folders\": [{\"path\":\"a\",\"name\":\"Alpha\"},{\"path\":\"a/pkg\"},{\"path\":\"b\"},{\"path\":\"plain\"},{\"path\":\"gone\"},{\"uri\":\"vscode-remote://x/y\"}],}",
        )]);
        let r = import(&h, "/w/team.code-workspace").unwrap();
        assert_eq!(r.workspace.name, "team");
        assert_eq!(r.workspace.kind, WorkspaceKind::CodeWorkspace);
        assert_eq!(
            r.workspace.source.as_deref(),
            Some("/w/team.code-workspace")
        );
        let names: Vec<(&str, &str)> = r
            .workspace
            .repos
            .iter()
            .map(|x| (x.id.as_str(), x.name.as_str()))
            .collect();
        assert_eq!(names, [("a", "Alpha"), ("b", "b")]);
        let mut skipped: Vec<SyncSkipReason> = r.skipped.iter().map(|s| s.reason).collect();
        skipped.sort_by_key(|r| serde_json::to_string(r).unwrap());
        assert_eq!(
            skipped,
            [
                SyncSkipReason::Duplicate,
                SyncSkipReason::Missing,
                SyncSkipReason::NotARepository,
                SyncSkipReason::Remote
            ]
        );
        // Importing again refreshes the same workspace.
        h.fs.seed([("/w/team.code-workspace", r#"{"folders":[{"path":"b"}]}"#)]);
        let again = import(&h, "/w/team.code-workspace").unwrap();
        assert!(!again.created);
        assert_eq!((again.added, again.removed), (0, 1));
        assert_eq!(list(&h).len(), 1);
        assert_eq!(
            run(h.service.refresh("team", &o()))
                .unwrap()
                .workspace
                .repos
                .len(),
            1
        );
    }

    #[test]
    fn rejects_bad_workspace_files() {
        let h = ready();
        h.fs.seed([("/w/bad.code-workspace", "{oops")]);
        h.fs.seed_dir("/w/dir");
        assert_eq!(
            code(import(&h, "/w/bad.code-workspace")),
            ErrorCode::ParseError
        );
        assert_eq!(
            code(import(&h, "/w/none.code-workspace")),
            ErrorCode::NotFound
        );
        assert_eq!(code(import(&h, "/w/dir")), ErrorCode::InvalidArgument);
        assert_eq!(code(import(&h, "rel")), ErrorCode::InvalidArgument);
    }

    #[test]
    fn aborts_an_import() {
        let h = ready();
        seed_repos(&h.fs, &["/w/a"]);
        h.fs.seed([("/w/t.code-workspace", r#"{"folders":[{"path":"a"}]}"#)]);
        // TS checks the signal after the file was read; the Rust file system port checks the
        // token itself, so the error comes from the first port call.
        assert_eq!(
            code(run(h
                .service
                .import_code_workspace("/w/t.code-workspace", &cancelled()))),
            ErrorCode::Cancelled
        );
    }
}

mod relocate_and_missing_repositories {
    use super::*;

    fn checked() -> ListOptions {
        ListOptions {
            check_missing: true,
        }
    }

    #[test]
    fn detects_missing_folders_and_relocates_for_every_workspace() {
        let h = ready();
        seed_repos(&h.fs, &["/p/app", "/q/moved"]);
        create(&h, "A").unwrap();
        create(&h, "B").unwrap();
        add(&h, "a", "/p/app").unwrap();
        add(&h, "b", "/p/app").unwrap();
        let listed = run(h.service.list(&checked(), &o())).unwrap();
        assert_eq!(listed[0].repos[0].missing, Some(false));
        remove_dir(&h.fs, "/p/app");
        let missing = run(h.service.missing_repos(&o())).unwrap();
        assert_eq!(missing.len(), 1);
        let mut names = missing[0].workspaces.clone();
        names.sort();
        assert_eq!(names, ["A", "B"]);
        assert_eq!(missing[0].repo.missing, Some(true));
        assert_eq!(
            run(h.service.get("a", &checked(), &o())).unwrap().repos[0].missing,
            Some(true)
        );
        let r = run(h.service.relocate("app", "/q/moved", &o())).unwrap();
        assert_eq!(r.path, "/q/moved");
        assert_eq!(get(&h, "b").unwrap().repos[0].path, "/q/moved");
        assert!(run(h.service.missing_repos(&o())).unwrap().is_empty());
    }

    #[test]
    fn validates_relocation_targets() {
        let h = ready();
        seed_repos(&h.fs, &["/p/a", "/p/b"]);
        h.fs.seed_dir("/p/plain");
        create(&h, "W").unwrap();
        add(&h, "w", "/p/a").unwrap();
        add(&h, "w", "/p/b").unwrap();
        let relocate = |id: &str, path: &str| run(h.service.relocate(id, path, &o()));
        assert_eq!(code(relocate("zz", "/p/a")), ErrorCode::NotFound);
        assert_eq!(code(relocate("a", "rel")), ErrorCode::InvalidArgument);
        assert_eq!(code(relocate("a", "/p/gone")), ErrorCode::NotFound);
        assert_eq!(code(relocate("a", "/p/plain")), ErrorCode::NotARepository);
        assert_eq!(code(relocate("a", "/p/b")), ErrorCode::PreconditionFailed);
        assert_eq!(relocate("a", "/p/a").unwrap().path, "/p/a");
    }

    #[test]
    fn treats_unreadable_folders_as_not_missing_and_aborts_the_check() {
        let h = ready();
        seed_repos(&h.fs, &["/p/a"]);
        create(&h, "W").unwrap();
        add(&h, "w", "/p/a").unwrap();
        h.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
        let listed = run(h.service.list(&checked(), &o())).unwrap();
        assert_eq!(listed[0].repos[0].missing, Some(false));
        assert_eq!(
            code(run(h.service.list(&checked(), &cancelled()))),
            ErrorCode::Cancelled
        );
    }
}

mod persistence {
    use super::*;

    #[test]
    fn survives_a_restart() {
        let h = ready();
        create(&h, "Keep").unwrap();
        let again = WorkspaceService::new(h.deps());
        run(again.load(&o())).unwrap();
        let names: Vec<String> = run(again.list(&ListOptions::default(), &o()))
            .unwrap()
            .into_iter()
            .map(|w| w.name)
            .collect();
        assert_eq!(names, ["Keep"]);
        again.dispose();
    }

    #[test]
    fn reloads_on_external_changes_and_emits_an_event() {
        let h = ready();
        let other = WorkspaceService::new(h.deps());
        run(other.load(&o())).unwrap();
        let (seen, _keep) = reasons(&h);
        run(other.create(&spec("FromOther"), &o())).unwrap();
        run(h.service.reload_pending());
        assert!(lock(&seen).contains(&WorkspaceChangeReason::Reloaded));
        let names: Vec<String> = list(&h).into_iter().map(|w| w.name).collect();
        assert_eq!(names, ["FromOther"]);
        // Both can keep writing: stale writes retry on the fresh version.
        create(&h, "Mine").unwrap();
        run(other.create(&spec("Theirs"), &o())).unwrap();
        assert_eq!(
            run(other.list(&ListOptions::default(), &o()))
                .unwrap()
                .len(),
            3
        );
        other.dispose();
    }

    #[test]
    fn quarantines_a_corrupt_document_and_reports_parse_error_on_load() {
        let h = harness();
        run(h.store.write(
            WORKSPACES_DOCUMENT_NAME,
            &json!({
                "schemaVersion": 1,
                "repos": [],
                "workspaces": [{
                    "id": "x", "name": "x", "kind": "manual", "hidden": false,
                    "favourite": false, "order": 0, "repoIds": ["ghost"], "excluded": [],
                    "createdAt": 0
                }]
            }),
            None,
            &o(),
        ))
        .unwrap();
        let logger = RecordingLogger::new();
        let loaded = logger.with_default(|| run(h.service.load(&o())));
        assert_eq!(code(loaded), ErrorCode::ParseError);
        assert!(list(&h).is_empty());
        let backups: Vec<String> = h
            .store
            .writes()
            .into_iter()
            .map(|w| w.name)
            .filter(|n| n.starts_with(&format!("{WORKSPACES_DOCUMENT_NAME}.corrupt-")))
            .collect();
        assert_eq!(backups.len(), 1);
        let backup = run(h.store.read(&backups[0], &o())).unwrap().unwrap();
        assert_eq!(backup.doc["workspaces"][0]["id"], "x");
        assert_eq!(backup.doc["workspaces"][0]["repoIds"], json!(["ghost"]));
        create(&h, "Fresh").unwrap();
        assert!(
            logger
                .records()
                .iter()
                .any(|r| r.level == gitaverse_kernel::LogLevel::Warn)
        );
    }

    #[test]
    fn never_overwrites_a_document_the_store_cannot_parse() {
        let h = harness();
        h.store.seed_raw(WORKSPACES_DOCUMENT_NAME, "{ not json", 1);
        assert_eq!(code(run(h.service.load(&o()))), ErrorCode::ParseError);
        assert_eq!(code(create(&h, "x")), ErrorCode::ParseError);
        assert!(
            h.store
                .writes()
                .iter()
                .all(|w| w.name != WORKSPACES_DOCUMENT_NAME)
        );
    }

    #[test]
    fn refuses_to_overwrite_a_newer_document() {
        let h = harness();
        run(h.store.write(
            WORKSPACES_DOCUMENT_NAME,
            &json!({"schemaVersion": 99}),
            None,
            &o(),
        ))
        .unwrap();
        assert_eq!(code(run(h.service.load(&o()))), ErrorCode::Unsupported);
        assert_eq!(code(create(&h, "x")), ErrorCode::Unsupported);
    }

    #[test]
    fn propagates_store_failures_and_works_before_load() {
        let h = harness();
        assert!(create(&h, "Early").is_ok());
        h.store.fail_next(
            DocumentStoreOp::Write,
            AppError::new(ErrorCode::Io, Message::new("k", "disk")),
        );
        assert_eq!(code(create(&h, "Second")), ErrorCode::Io);
        assert_eq!(list(&h).len(), 1);
    }

    #[test]
    fn rust_only_run_reloads_until_cancelled_and_dispose_ends_it() {
        let h = ready();
        let other = WorkspaceService::new(h.deps());
        let (seen, _keep) = reasons(&h);
        let cancel = CancellationToken::new();
        run(futures_lite::future::zip(
            h.service.run(cancel.clone()),
            async {
                other.create(&spec("Elsewhere"), &o()).await.unwrap();
                for _ in 0..10 {
                    futures_lite::future::yield_now().await;
                }
                cancel.cancel();
            },
        ));
        assert!(lock(&seen).contains(&WorkspaceChangeReason::Reloaded));
        h.service.dispose();
        // A disposed service's `run` ends at once.
        run(h.service.run(CancellationToken::new()));
        assert!(format!("{:?}", h.service).contains("WorkspaceService"));
        assert_eq!(
            WorkspaceEvent::Bulk(BulkProgress {
                action: BulkAction::Fetch,
                workspace_id: "w".to_owned(),
                repo_id: "r".to_owned(),
                path: "/r".to_owned(),
                state: crate::BulkProgressState::Started,
                status: None,
                done: 0,
                total: 1,
            })
            .name(),
            "workspaces.bulk"
        );
        assert_eq!(
            WorkspaceEvent::Changed {
                reason: WorkspaceChangeReason::Synced,
                workspace_id: None,
                repo_id: None
            }
            .name(),
            "workspaces.changed"
        );
    }
}

mod bulk_guard {
    use super::*;

    #[test]
    fn needs_sessions_and_a_known_workspace() {
        let no_sessions = ready_with(|d| d.sessions = None);
        let none = BulkOptions::default();
        assert_eq!(
            code(run(no_sessions.service.bulk(
                BulkAction::Open,
                "w",
                &none,
                &o()
            ))),
            ErrorCode::Unsupported
        );
        let h = ready();
        assert_eq!(
            code(run(h.service.bulk(BulkAction::Open, "zz", &none, &o()))),
            ErrorCode::NotFound
        );
    }

    #[test]
    fn rust_only_bulk_emits_progress_events_and_calls_the_listener() {
        let h = ready();
        seed_repos(&h.fs, &["/p/a"]);
        create(&h, "W").unwrap();
        add(&h, "w", "/p/a").unwrap();
        let events: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let sink = Arc::clone(&events);
        let _keep = h.service.events().on(move |e| lock(&sink).push(e.name()));
        let calls: Arc<Mutex<usize>> = Arc::default();
        let counter = Arc::clone(&calls);
        let r = run(h.service.bulk(
            BulkAction::Open,
            "w",
            &BulkOptions {
                on_progress: Some(Arc::new(move |_: &BulkProgress| *lock(&counter) += 1)),
                ..BulkOptions::default()
            },
            &o(),
        ))
        .unwrap();
        assert_eq!(r.summary.ok, 1);
        assert_eq!(*lock(&calls), 2);
        assert_eq!(
            lock(&events)
                .iter()
                .filter(|n| **n == "workspaces.bulk")
                .count(),
            2
        );
        assert_eq!(h.sessions.open_count(), 1);
        assert!(format!("{:?}", h.deps()).contains("WorkspaceServiceDeps"));
    }
}

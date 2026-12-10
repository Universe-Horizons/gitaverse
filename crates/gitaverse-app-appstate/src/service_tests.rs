//! Port of `appstate/service.test.ts`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_lite::future::{block_on, zip};
use gitaverse_domain::RefName;
use gitaverse_graph::GraphFilters;
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore, RecordingLogger};
use serde_json::{Value, json};

use crate::test_support::{cancelled, harness, harness_on, o, settle, stored, track};
use crate::{
    AppStateKey, DEFAULT_INITIAL_COMMIT_LIMIT, FAVOURITES_CAP, GraphColumn, GraphColumnId, OpenTab,
    OpenTabKind, PerRepoUiStatePatch, RECENTS_CAP, REPO_UI_CAP, TABS_CAP,
};

const RECENTS: &str = "appstate/recents";
const FAVOURITES: &str = "appstate/favourites";
const TABS: &str = "appstate/tabs";
const REPO_UI: &str = "appstate/repo-ui";

fn tab(repo_path: &str, order: u64) -> OpenTab {
    OpenTab {
        repo_path: repo_path.into(),
        alias: None,
        worktree_group: None,
        order,
        kind: OpenTabKind::Repo,
        view: None,
    }
}

fn paths<T>(items: &[T], f: impl Fn(&T) -> &str) -> Vec<String> {
    items.iter().map(|t| f(t).to_owned()).collect()
}

fn code<T: std::fmt::Debug>(r: gitaverse_kernel::Result<T>) -> ErrorCode {
    r.unwrap_err().code()
}

fn now_ms(clock: &gitaverse_testing::FakeClock) -> u64 {
    use gitaverse_kernel::TimerSource;
    u64::try_from(clock.now().as_millis()).unwrap()
}

fn items_len(doc: Option<Value>, field: &str) -> usize {
    doc.unwrap()[field].as_array().unwrap().len()
}

fn ext(store: &InMemoryDocumentStore, name: &str, doc: Value) {
    store.simulate_external_change(name, Some(&doc));
}

fn patch_limit(n: u32) -> PerRepoUiStatePatch {
    PerRepoUiStatePatch {
        initial_commit_limit: Some(n),
        ..PerRepoUiStatePatch::default()
    }
}

mod load {
    use super::*;

    #[test]
    fn starts_with_defaults_when_nothing_is_stored_and_emits_nothing() {
        let h = harness();
        let seen = track(&h.service);
        assert!(block_on(h.service.load(&o())).is_ok());
        assert!(h.service.recents().list().is_empty());
        assert!(h.service.favourites().list().is_empty());
        assert!(h.service.tabs().list().is_empty());
        assert_eq!(h.service.repo_ui().get("x").initial_commit_limit, 2000);
        assert!(seen.seen().is_empty());
    }

    #[test]
    fn is_cancellable_before_reading() {
        let h = harness();
        assert_eq!(
            code(block_on(h.service.load(&cancelled()))),
            ErrorCode::Cancelled
        );
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn is_cancellable_between_documents() {
        let h = harness();
        let opts = CallOptions::default();
        let token = opts.cancel.clone();
        h.hooks.set_after_read(move |_| token.cancel());
        assert_eq!(code(block_on(h.service.load(&opts))), ErrorCode::Cancelled);
    }

    #[test]
    fn propagates_io_errors() {
        let h = harness();
        h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::Io);
    }

    #[test]
    fn restores_state_written_by_a_previous_service_and_emits_for_loaded_keys() {
        let a = harness();
        block_on(a.service.recents().touch("/repo/a", None, &o())).unwrap();
        block_on(a.service.favourites().add("/repo/a", &o())).unwrap();
        let b = harness_on(Arc::clone(&a.store), Arc::clone(&a.clock));
        let seen = track(&b.service);
        assert!(block_on(b.service.load(&o())).is_ok());
        assert_eq!(paths(&b.service.recents().list(), |r| &r.path), ["/repo/a"]);
        assert_eq!(
            paths(&b.service.favourites().list(), |r| &r.path),
            ["/repo/a"]
        );
        assert_eq!(
            seen.seen(),
            [vec![AppStateKey::Recents, AppStateKey::Favourites]]
        );
        b.service.dispose();
        a.service.dispose();
    }

    #[test]
    fn loading_twice_does_not_re_emit_when_nothing_changed() {
        let a = harness();
        block_on(a.service.recents().touch("/r", None, &o())).unwrap();
        let b = harness_on(Arc::clone(&a.store), Arc::clone(&a.clock));
        block_on(b.service.load(&o())).unwrap();
        let seen = track(&b.service);
        block_on(b.service.load(&o())).unwrap();
        assert!(seen.seen().is_empty());
    }
}

mod recents {
    use super::*;

    #[test]
    fn orders_most_recent_first_and_moves_a_touched_repo_to_the_front() {
        let h = harness();
        let r = h.service.recents();
        block_on(r.touch("/a", None, &o())).unwrap();
        h.clock.advance_ms(10);
        block_on(r.touch("/b", None, &o())).unwrap();
        h.clock.advance_ms(10);
        block_on(r.touch("/a", None, &o())).unwrap();
        assert_eq!(paths(&r.list(), |r| &r.path), ["/a", "/b"]);
        assert_eq!(r.list()[0].last_opened_at, now_ms(&h.clock));
    }

    #[test]
    fn caps_the_list_at_recents_cap_dropping_the_oldest() {
        let h = harness();
        for i in 0..RECENTS_CAP + 5 {
            block_on(h.service.recents().touch(&format!("/repo/{i}"), None, &o())).unwrap();
        }
        let list = h.service.recents().list();
        assert_eq!(list.len(), RECENTS_CAP);
        assert_eq!(list[0].path, format!("/repo/{}", RECENTS_CAP + 4));
        assert_eq!(list.last().unwrap().path, "/repo/5");
    }

    #[test]
    fn keeps_the_alias_unless_a_new_one_is_given_empty_string_clears_it() {
        let h = harness();
        let r = h.service.recents();
        block_on(r.touch("/a", Some("Alpha"), &o())).unwrap();
        block_on(r.touch("/a", None, &o())).unwrap();
        assert_eq!(r.list()[0].alias.as_deref(), Some("Alpha"));
        block_on(r.touch("/a", Some("Beta"), &o())).unwrap();
        assert_eq!(r.list()[0].alias.as_deref(), Some("Beta"));
        block_on(r.touch("/a", Some(""), &o())).unwrap();
        assert_eq!(r.list()[0].alias, None);
        let json = serde_json::to_value(&r.list()[0]).unwrap();
        assert!(json.get("alias").is_none());
    }

    #[test]
    fn treats_trailing_separators_and_windows_case_differences_as_the_same_repository() {
        let h = harness();
        let r = h.service.recents();
        for p in [
            "/home/me/repo/",
            "/home/me/repo",
            "C:\\Work\\Repo",
            "c:/work/repo/",
        ] {
            block_on(r.touch(p, None, &o())).unwrap();
        }
        assert_eq!(
            paths(&r.list(), |r| &r.path),
            ["c:/work/repo", "/home/me/repo"]
        );
    }

    #[test]
    fn supports_paths_with_spaces_and_unicode() {
        let h = harness();
        block_on(
            h.service
                .recents()
                .touch("/tmp/my repo/日本語 ✓", None, &o()),
        )
        .unwrap();
        assert_eq!(h.service.recents().list()[0].path, "/tmp/my repo/日本語 ✓");
    }

    #[test]
    fn rejects_an_empty_or_blank_path_without_writing() {
        let h = harness();
        for p in ["", "   "] {
            assert_eq!(
                code(block_on(h.service.recents().touch(p, None, &o()))),
                ErrorCode::InvalidArgument
            );
        }
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn rejects_an_invalid_alias_empty_after_touch_is_clear_too_long_is_invalid() {
        let h = harness();
        let long = "x".repeat(300);
        assert_eq!(
            code(block_on(h.service.recents().touch("/a", Some(&long), &o()))),
            ErrorCode::InvalidArgument
        );
        assert!(h.service.recents().list().is_empty());
    }

    #[test]
    fn mark_missing_flags_a_repository_and_touch_clears_the_flag() {
        let h = harness();
        let r = h.service.recents();
        block_on(r.touch("/a", None, &o())).unwrap();
        block_on(r.mark_missing("/a/", &o())).unwrap();
        assert!(r.list()[0].missing);
        block_on(r.touch("/a", None, &o())).unwrap();
        assert!(!r.list()[0].missing);
    }

    #[test]
    fn mark_missing_and_remove_of_an_unknown_path_succeed_without_writing() {
        let h = harness();
        assert!(block_on(h.service.recents().mark_missing("/nope", &o())).is_ok());
        assert!(block_on(h.service.recents().remove("/nope", &o())).is_ok());
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn remove_deletes_the_entry() {
        let h = harness();
        let r = h.service.recents();
        block_on(r.touch("/a", None, &o())).unwrap();
        block_on(r.touch("/b", None, &o())).unwrap();
        block_on(r.remove("/a", &o())).unwrap();
        assert_eq!(paths(&r.list(), |r| &r.path), ["/b"]);
    }
}

mod favourites {
    use super::*;

    #[test]
    fn adds_in_order_ignores_duplicates_and_removes() {
        let h = harness();
        let f = h.service.favourites();
        block_on(f.add("/a", &o())).unwrap();
        block_on(f.add("/b", &o())).unwrap();
        let writes = h.store.writes().len();
        block_on(f.add("/a/", &o())).unwrap();
        assert_eq!(h.store.writes().len(), writes);
        assert_eq!(paths(&f.list(), |f| &f.path), ["/a", "/b"]);
        block_on(f.remove("/a", &o())).unwrap();
        assert_eq!(paths(&f.list(), |f| &f.path), ["/b"]);
    }

    #[test]
    fn rejects_an_empty_path_and_enforces_the_cap() {
        let h = harness();
        assert_eq!(
            code(block_on(h.service.favourites().add("", &o()))),
            ErrorCode::InvalidArgument
        );
        let many: Vec<Value> = (0..FAVOURITES_CAP)
            .map(|i| json!({ "path": format!("/f/{i}"), "addedAt": 1 }))
            .collect();
        let h2 = harness();
        ext(
            &h2.store,
            FAVOURITES,
            json!({ "schemaVersion": 1, "items": many }),
        );
        block_on(h2.service.load(&o())).unwrap();
        assert_eq!(
            code(block_on(h2.service.favourites().add("/one-too-many", &o()))),
            ErrorCode::InvalidArgument
        );
    }
}

mod tabs {
    use super::*;

    #[test]
    fn stores_tabs_sorted_by_order_and_renumbered() {
        let h = harness();
        let a = OpenTab {
            alias: Some("A".into()),
            ..tab("/a", 2)
        };
        block_on(h.service.tabs().set(&[tab("/c", 9), a, tab("/b", 2)], &o())).unwrap();
        assert_eq!(
            h.service.tabs().list(),
            [
                OpenTab {
                    alias: Some("A".into()),
                    ..tab("/a", 0)
                },
                tab("/b", 1),
                tab("/c", 2),
            ]
        );
    }

    #[test]
    fn keeps_worktree_groups() {
        let h = harness();
        let grouped = |p: &str, order| OpenTab {
            worktree_group: Some("/main".into()),
            ..tab(p, order)
        };
        block_on(
            h.service
                .tabs()
                .set(&[grouped("/main", 0), grouped("/main-wt", 1)], &o()),
        )
        .unwrap();
        let groups: Vec<Option<String>> = h
            .service
            .tabs()
            .list()
            .into_iter()
            .map(|t| t.worktree_group)
            .collect();
        assert_eq!(groups, [Some("/main".into()), Some("/main".into())]);
    }

    #[test]
    fn rejects_duplicates_also_across_spellings_empty_paths_and_too_many_tabs() {
        let h = harness();
        let t = h.service.tabs();
        let set = |tabs: &[OpenTab]| code(block_on(t.set(tabs, &o())));
        assert_eq!(
            set(&[tab("/a", 0), tab("/a/", 1)]),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            set(&[tab("C:\\A", 0), tab("c:/a", 1)]),
            ErrorCode::InvalidArgument
        );
        assert_eq!(set(&[tab("", 0)]), ErrorCode::InvalidArgument);
        let many: Vec<OpenTab> = (0..=TABS_CAP)
            .map(|i| tab(&format!("/t{i}"), i as u64))
            .collect();
        assert_eq!(set(&many), ErrorCode::InvalidArgument);
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn keeps_the_in_memory_tabs_identical_to_what_a_reload_yields_no_undefined_keys() {
        let a = harness();
        let b_tab = OpenTab {
            alias: Some("B".into()),
            ..tab("/b", 1)
        };
        block_on(a.service.tabs().set(&[tab("/a", 0), b_tab], &o())).unwrap();
        let first = serde_json::to_value(&a.service.tabs().list()[0]).unwrap();
        assert_eq!(first, json!({ "repoPath": "/a", "order": 0 }));
        let b = harness_on(Arc::clone(&a.store), Arc::clone(&a.clock));
        block_on(b.service.load(&o())).unwrap();
        assert_eq!(b.service.tabs().list(), a.service.tabs().list());
    }

    #[test]
    fn can_clear_all_tabs_and_set_the_same_tabs_twice_without_a_second_write() {
        let h = harness();
        block_on(h.service.tabs().set(&[tab("/a", 0)], &o())).unwrap();
        let n = h.store.writes().len();
        block_on(h.service.tabs().set(&[tab("/a", 5)], &o())).unwrap();
        assert_eq!(h.store.writes().len(), n);
        block_on(h.service.tabs().set(&[], &o())).unwrap();
        assert!(h.service.tabs().list().is_empty());
    }
}

mod repo_ui {
    use super::*;

    #[test]
    fn loads_focus_head_saved_under_its_old_name_smart_and_saves_it_as_focus_head() {
        // A repo-ui document as earlier builds wrote it: the Focus HEAD filter was `smart`.
        let h = harness();
        h.store.seed_raw(
            REPO_UI,
            r#"{"schemaVersion":1,"repos":[{"key":"/r","state":{"filters":{"hidden":[],"soloed":[],"smart":true}}}]}"#,
            1,
        );
        block_on(h.service.load(&o())).unwrap();
        assert!(h.service.repo_ui().get("/r").filters.focus_head);

        block_on(h.service.repo_ui().update("/r", &patch_limit(900), &o())).unwrap();
        let doc = stored(&h.store, REPO_UI).unwrap();
        let filters = &doc["repos"][0]["state"]["filters"];
        assert_eq!(filters["focusHead"], json!(true));
        assert!(filters.get("smart").is_none());
        assert!(h.service.repo_ui().get("/r").filters.focus_head);
    }

    #[test]
    fn returns_defaults_for_an_unknown_repository() {
        let h = harness();
        let s = h.service.repo_ui().get("/unknown");
        assert!(s.hidden_refs.is_empty());
        assert_eq!(s.filters, GraphFilters::default());
        assert_eq!(s.graph_columns.iter().filter(|c| c.visible).count(), 3);
    }

    #[test]
    fn merges_patches_and_keeps_other_repositories_separate() {
        let h = harness();
        let ui = h.service.repo_ui();
        let hidden = PerRepoUiStatePatch {
            hidden_refs: Some(vec!["refs/heads/x".into()]),
            ..PerRepoUiStatePatch::default()
        };
        block_on(ui.update("/r1", &hidden, &o())).unwrap();
        block_on(ui.update("/r1", &patch_limit(800), &o())).unwrap();
        let soloed = PerRepoUiStatePatch {
            soloed_refs: Some(vec!["refs/heads/y".into()]),
            ..PerRepoUiStatePatch::default()
        };
        block_on(ui.update("/r2", &soloed, &o())).unwrap();
        let r1 = ui.get("/r1");
        assert_eq!(r1.hidden_refs, ["refs/heads/x"]);
        assert_eq!(r1.initial_commit_limit, 800);
        assert!(r1.soloed_refs.is_empty());
        assert_eq!(ui.get("/r2").soloed_refs, ["refs/heads/y"]);
    }

    #[test]
    fn ignores_undefined_patch_values() {
        let h = harness();
        let ui = h.service.repo_ui();
        block_on(ui.update("/r", &patch_limit(900), &o())).unwrap();
        let patch = PerRepoUiStatePatch {
            initial_commit_limit: None,
            hidden_refs: Some(vec!["a".into()]),
            ..PerRepoUiStatePatch::default()
        };
        assert!(block_on(ui.update("/r", &patch, &o())).is_ok());
        assert_eq!(ui.get("/r").initial_commit_limit, 900);
    }

    #[test]
    fn stores_graph_columns_and_filters() {
        let h = harness();
        let sha = GraphColumn {
            id: GraphColumnId::Sha,
            visible: true,
            width: Some(80),
        };
        let patch = PerRepoUiStatePatch {
            graph_columns: Some(vec![
                sha,
                GraphColumn {
                    id: GraphColumnId::Message,
                    visible: true,
                    width: None,
                },
            ]),
            filters: Some(GraphFilters {
                hidden: vec![RefName::parse("refs/heads/x").unwrap()],
                hide_tags: true,
                ..GraphFilters::default()
            }),
            ..PerRepoUiStatePatch::default()
        };
        assert!(block_on(h.service.repo_ui().update("/r", &patch, &o())).is_ok());
        let s = h.service.repo_ui().get("/r");
        assert_eq!(s.graph_columns[0], sha);
        assert!(s.filters.hide_tags);
    }

    #[test]
    fn rejects_out_of_range_values_and_an_empty_key_and_leaves_state_unchanged() {
        let h = harness();
        let ui = h.service.repo_ui();
        assert_eq!(
            code(block_on(ui.update("/r", &patch_limit(10), &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(block_on(ui.update(
                "",
                &PerRepoUiStatePatch::default(),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(ui.get("/r").initial_commit_limit, 2000);
    }

    /// TS passed an invalid ref name through an untyped patch; in Rust a `GraphFilters` cannot
    /// hold one, so the check happens where untyped input becomes a patch.
    #[test]
    fn rejects_invalid_ref_names_in_filters() {
        let bad = serde_json::from_value::<PerRepoUiStatePatch>(
            json!({ "filters": { "hidden": ["bad ref"], "soloed": [] } }),
        );
        assert!(bad.is_err());
        assert!(RefName::parse("bad ref").is_err());
    }

    #[test]
    fn bounds_the_number_of_remembered_repositories_dropping_the_oldest() {
        let h = harness();
        let repos: Vec<Value> = (0..REPO_UI_CAP)
            .map(
                |i| json!({ "key": format!("/r{i}"), "state": { "initialCommitLimit": 1000 + i } }),
            )
            .collect();
        ext(
            &h.store,
            REPO_UI,
            json!({ "schemaVersion": 1, "repos": repos }),
        );
        block_on(h.service.load(&o())).unwrap();
        block_on(h.service.repo_ui().update("/new", &patch_limit(700), &o())).unwrap();
        let ui = h.service.repo_ui();
        assert_eq!(ui.get("/new").initial_commit_limit, 700);
        // The oldest entry was dropped (defaults again); the next one survived.
        assert_eq!(
            ui.get("/r0").initial_commit_limit,
            DEFAULT_INITIAL_COMMIT_LIMIT
        );
        assert_eq!(ui.get("/r1").initial_commit_limit, 1001);
        assert_eq!(items_len(stored(&h.store, REPO_UI), "repos"), REPO_UI_CAP);
    }

    #[test]
    fn works_for_a_repository_key_that_is_proto() {
        let h = harness();
        let ui = h.service.repo_ui();
        block_on(ui.update("__proto__", &patch_limit(600), &o())).unwrap();
        assert_eq!(ui.get("__proto__").initial_commit_limit, 600);
        assert_eq!(ui.get("other").initial_commit_limit, 2000);
    }
}

mod change_events {
    use super::*;

    #[test]
    fn emits_appstate_changed_with_the_key_after_a_local_change_once() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        block_on(h.service.recents().touch("/a", None, &o())).unwrap();
        settle(&h.service);
        assert_eq!(seen.seen(), [vec![AppStateKey::Recents]]);
    }

    #[test]
    fn does_not_emit_for_a_no_op_write_or_a_failed_write() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        block_on(h.service.recents().remove("/nothing", &o())).unwrap();
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        assert_eq!(
            code(block_on(h.service.recents().touch("/a", None, &o()))),
            ErrorCode::Io
        );
        assert!(h.service.recents().list().is_empty());
        assert!(seen.seen().is_empty());
    }

    /// TS caught and logged a throwing listener. The kernel `EventBus` propagates a listener
    /// panic (a defect, rust-coding-standards.md §5.6); the change is persisted and visible
    /// before the event is emitted, so persistence is unaffected.
    #[test]
    fn a_throwing_listener_does_not_break_persistence() {
        let h = harness();
        let sub = h.service.events().on(|_| panic!("boom"));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            block_on(h.service.recents().touch("/a", None, &o()))
        }));
        assert!(r.is_err());
        assert_eq!(h.service.recents().list().len(), 1);
        assert_eq!(items_len(stored(&h.store, RECENTS), "items"), 1);
        // The service keeps working (the serialisation lock was released).
        drop(sub);
        assert!(block_on(h.service.recents().touch("/b", None, &o())).is_ok());
    }

    #[test]
    fn reloads_on_an_external_change_and_emits_appstate_changed() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        ext(
            &h.store,
            RECENTS,
            json!({ "schemaVersion": 1, "items": [{ "path": "/ext", "lastOpenedAt": 5, "missing": false }] }),
        );
        settle(&h.service);
        assert_eq!(paths(&h.service.recents().list(), |r| &r.path), ["/ext"]);
        assert_eq!(seen.seen(), [vec![AppStateKey::Recents]]);
    }

    #[test]
    fn reloads_when_another_document_key_changes_independently() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        ext(
            &h.store,
            TABS,
            json!({ "schemaVersion": 1, "items": [{ "repoPath": "/t", "order": 0 }] }),
        );
        settle(&h.service);
        assert_eq!(h.service.tabs().list().len(), 1);
        assert!(h.service.recents().list().is_empty());
    }

    #[test]
    fn resets_to_defaults_when_the_document_is_deleted_externally() {
        let h = harness();
        block_on(h.service.recents().touch("/a", None, &o())).unwrap();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        h.store.simulate_external_change(RECENTS, None);
        settle(&h.service);
        assert!(h.service.recents().list().is_empty());
        assert_eq!(seen.seen(), [vec![AppStateKey::Recents]]);
    }

    #[test]
    fn an_external_change_to_an_invalid_document_keeps_working_with_defaults_and_reports() {
        let logger = RecordingLogger::new();
        let _guard = logger.install();
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        block_on(h.service.recents().touch("/a", None, &o())).unwrap();
        let seen = track(&h.service);
        ext(&h.store, RECENTS, json!({ "nonsense": true }));
        settle(&h.service);
        assert!(h.service.recents().list().is_empty());
        assert_eq!(seen.seen(), [vec![AppStateKey::Recents]]);
        assert!(!logger.find("appstate reload failed").is_empty());
    }

    #[test]
    fn stops_reacting_after_dispose() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        h.service.dispose();
        h.service.dispose();
        ext(
            &h.store,
            RECENTS,
            json!({ "schemaVersion": 1, "items": [] }),
        );
        settle(&h.service);
        assert!(seen.seen().is_empty());
    }

    #[test]
    fn does_not_duplicate_watchers_when_load_is_called_twice() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        ext(
            &h.store,
            TABS,
            json!({ "schemaVersion": 1, "items": [{ "repoPath": "/t", "order": 0 }] }),
        );
        settle(&h.service);
        assert_eq!(seen.seen(), [vec![AppStateKey::Tabs]]);
    }
}

mod concurrency_stale_writes {
    use super::*;

    #[test]
    fn a_stale_write_is_rejected_by_the_store_re_read_and_retried() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        block_on(h.service.recents().touch("/mine", None, &o())).unwrap();
        // Another process wins the race.
        ext(
            &h.store,
            RECENTS,
            json!({ "schemaVersion": 1, "items": [{ "path": "/theirs", "lastOpenedAt": 1, "missing": false }] }),
        );
        assert!(block_on(h.service.recents().touch("/mine2", None, &o())).is_ok());
        assert_eq!(
            paths(&h.service.recents().list(), |r| &r.path),
            ["/mine2", "/theirs"]
        );
        assert_eq!(items_len(stored(&h.store, RECENTS), "items"), 2);
    }

    #[test]
    fn gives_up_with_stale_after_repeated_races() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let n = Arc::new(AtomicUsize::new(0));
        let (store, count) = (Arc::clone(&h.store), Arc::clone(&n));
        h.hooks.set_before_write(move |name| {
            // Someone else always writes first.
            let i = count.fetch_add(1, Ordering::SeqCst);
            store.simulate_external_change(
                name,
                Some(&json!({ "schemaVersion": 1, "items": [], "n": i })),
            );
        });
        let e = block_on(h.service.recents().touch("/a", None, &o())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Stale);
        assert_eq!(e.message().key, "error.appstate.stale");
        assert_eq!(n.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn two_instances_on_one_store_converge_through_retries() {
        let a = harness();
        let b = harness_on(Arc::clone(&a.store), Arc::clone(&a.clock));
        block_on(a.service.load(&o())).unwrap();
        block_on(b.service.load(&o())).unwrap();
        let opts = o();
        let ((r1, r2), (r3, r4)) = block_on(zip(
            zip(
                a.service.recents().touch("/a", None, &opts),
                b.service.recents().touch("/b", None, &opts),
            ),
            zip(
                a.service.favourites().add("/fa", &opts),
                b.service.favourites().add("/fb", &opts),
            ),
        ));
        for r in [r1, r2, r3, r4] {
            r.unwrap();
        }
        settle(&a.service);
        settle(&b.service);
        for s in [&a.service, &b.service] {
            let mut recents = paths(&s.recents().list(), |r| &r.path);
            recents.sort();
            assert_eq!(recents, ["/a", "/b"]);
            let mut favs = paths(&s.favourites().list(), |r| &r.path);
            favs.sort();
            assert_eq!(favs, ["/fa", "/fb"]);
        }
    }

    #[test]
    fn serialises_concurrent_mutations_of_one_service_no_lost_updates() {
        let h = harness();
        let paths: Vec<String> = (0..20).map(|i| format!("/r{i}")).collect();
        let opts = o();
        let ex = smol::LocalExecutor::new();
        let tasks: Vec<_> = paths
            .iter()
            .map(|p| ex.spawn(h.service.recents().touch(p, None, &opts)))
            .collect();
        block_on(ex.run(async {
            for t in tasks {
                t.await.unwrap();
            }
        }));
        assert_eq!(h.service.recents().list().len(), 20);
    }

    #[test]
    fn non_stale_write_errors_are_returned_and_state_stays_unchanged() {
        let h = harness();
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        assert_eq!(
            code(block_on(h.service.tabs().set(&[tab("/a", 0)], &o()))),
            ErrorCode::Io
        );
        assert!(h.service.tabs().list().is_empty());
        assert!(block_on(h.service.tabs().set(&[tab("/a", 0)], &o())).is_ok());
    }

    #[test]
    fn a_mutation_honours_cancellation() {
        let h = harness();
        assert_eq!(
            code(block_on(h.service.recents().touch(
                "/a",
                None,
                &cancelled()
            ))),
            ErrorCode::Cancelled
        );
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn a_read_error_during_stale_recovery_is_returned() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        ext(
            &h.store,
            RECENTS,
            json!({ "schemaVersion": 1, "items": [] }),
        );
        h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        assert_eq!(
            code(block_on(h.service.recents().touch("/a", None, &o()))),
            ErrorCode::Io
        );
    }
}

mod corrupt_and_future_documents {
    use super::*;

    #[test]
    fn invalid_document_parse_error_corrupt_backup_defaults_and_the_key_stays_writable() {
        let logger = RecordingLogger::new();
        let _guard = logger.install();
        let h = harness();
        let bad = json!({ "schemaVersion": 1, "items": [{ "path": 5 }] });
        ext(&h.store, RECENTS, bad.clone());
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::ParseError);
        let backup_name = format!("{RECENTS}.corrupt-{}", now_ms(&h.clock));
        assert_eq!(stored(&h.store, &backup_name), Some(bad));
        assert!(h.service.recents().list().is_empty());
        // The log names the backup and the concrete validation issue, not a message template.
        let warned = logger.find("appstate document corrupt; using defaults");
        let fields = &warned[0].fields;
        let field = |k: &str| fields.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        assert_eq!(field("backup"), Some(backup_name));
        assert_eq!(field("code").as_deref(), Some("ParseError"));
        let reason = field("reason").unwrap();
        assert!(reason.to_lowercase().contains("string"), "{reason}");
        assert!(!reason.contains("{reason}"));
        // Other keys loaded fine and the corrupt one can be replaced.
        assert!(block_on(h.service.recents().touch("/fresh", None, &o())).is_ok());
        assert_eq!(items_len(stored(&h.store, RECENTS), "items"), 1);
    }

    #[test]
    fn an_unmigratable_v0_document_is_quarantined_too() {
        let h = harness();
        ext(&h.store, TABS, json!("a string"));
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::ParseError);
        let backup = format!("{TABS}.corrupt-{}", now_ms(&h.clock));
        assert_eq!(h.store.version(&backup), Some(1));
    }

    #[test]
    fn only_the_corrupt_key_is_reset_the_other_keys_load() {
        let h = harness();
        ext(
            &h.store,
            FAVOURITES,
            json!({ "schemaVersion": 1, "items": "x" }),
        );
        ext(
            &h.store,
            TABS,
            json!({ "schemaVersion": 1, "items": [{ "repoPath": "/ok", "order": 0 }] }),
        );
        assert!(block_on(h.service.load(&o())).is_err());
        assert_eq!(h.service.tabs().list().len(), 1);
        assert!(h.service.favourites().list().is_empty());
    }

    #[test]
    fn a_store_level_parse_error_not_json_is_reported_and_blocks_writes_to_that_key() {
        let h = harness();
        h.store.seed_raw(RECENTS, "{not json", 1);
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::ParseError);
        assert_eq!(
            code(block_on(h.service.recents().touch("/a", None, &o()))),
            ErrorCode::ParseError
        );
        assert!(block_on(h.service.favourites().add("/a", &o())).is_ok());
    }

    #[test]
    fn a_block_is_lifted_when_the_document_becomes_valid_again() {
        let h = harness();
        h.store.seed_raw(RECENTS, "{not json", 1);
        block_on(h.service.load(&o())).unwrap_err();
        ext(
            &h.store,
            RECENTS,
            json!({ "schemaVersion": 1, "items": [] }),
        );
        settle(&h.service);
        assert!(block_on(h.service.recents().touch("/a", None, &o())).is_ok());
    }

    #[test]
    fn a_block_is_lifted_when_the_document_is_deleted() {
        let h = harness();
        h.store.seed_raw(RECENTS, "{not json", 1);
        block_on(h.service.load(&o())).unwrap_err();
        h.store.simulate_external_change(RECENTS, None);
        settle(&h.service);
        assert!(block_on(h.service.recents().touch("/a", None, &o())).is_ok());
    }

    #[test]
    fn a_document_from_a_newer_build_is_unsupported_untouched_and_never_overwritten() {
        let h = harness();
        let future = json!({ "schemaVersion": 7, "items": [{ "whatever": true }] });
        ext(&h.store, TABS, future.clone());
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::Unsupported);
        assert_eq!(
            code(block_on(h.service.tabs().set(&[tab("/a", 0)], &o()))),
            ErrorCode::Unsupported
        );
        assert_eq!(stored(&h.store, TABS), Some(future));
    }

    #[test]
    fn a_failing_backup_write_is_logged_and_does_not_stop_loading() {
        let logger = RecordingLogger::new();
        let _guard = logger.install();
        let h = harness();
        ext(&h.store, RECENTS, json!({ "schemaVersion": 1, "items": 3 }));
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::ParseError);
        let warned = logger.find("appstate document corrupt; using defaults");
        assert_eq!(
            warned[0]
                .fields
                .get("backupFailed")
                .and_then(|v| v.as_str()),
            Some("Io")
        );
    }
}

mod migration_on_load {
    use super::*;

    #[test]
    fn upgrades_a_v0_document_keeps_a_backup_and_persists_the_upgrade() {
        let h = harness();
        let original = json!(["/old/a", { "path": "/old/b", "lastOpened": 9 }]);
        ext(&h.store, RECENTS, original.clone());
        ext(&h.store, TABS, json!(["/t1", "/t2"]));
        assert!(block_on(h.service.load(&o())).is_ok());
        assert_eq!(
            paths(&h.service.recents().list(), |r| &r.path),
            ["/old/a", "/old/b"]
        );
        let orders: Vec<u64> = h.service.tabs().list().iter().map(|t| t.order).collect();
        assert_eq!(orders, [0, 1]);
        assert_eq!(
            stored(&h.store, RECENTS).unwrap()["schemaVersion"],
            json!(1)
        );
        assert_eq!(
            stored(&h.store, &format!("{RECENTS}.v0.bak")),
            Some(original)
        );
        // Subsequent writes use the upgraded version without a stale round trip.
        assert!(block_on(h.service.recents().touch("/new", None, &o())).is_ok());
        assert_eq!(h.service.recents().list()[0].path, "/new");
    }

    #[test]
    fn a_failing_upgrade_write_is_logged_and_the_migrated_state_is_still_used() {
        let logger = RecordingLogger::new();
        let _guard = logger.install();
        let h = harness();
        ext(&h.store, FAVOURITES, json!(["/f"]));
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io); // the backup
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io); // the upgrade
        assert!(block_on(h.service.load(&o())).is_ok());
        assert_eq!(paths(&h.service.favourites().list(), |f| &f.path), ["/f"]);
        assert_eq!(logger.find("appstate migration not persisted").len(), 1);
        assert_eq!(logger.find("appstate pre-migration backup failed").len(), 1);
        // Writing later still works: the write carries the v0 document's version, so it
        // replaces the un-upgraded document with the migrated and modified one.
        assert!(block_on(h.service.favourites().add("/g", &o())).is_ok());
        assert_eq!(
            paths(&h.service.favourites().list(), |f| &f.path),
            ["/f", "/g"]
        );
    }

    #[test]
    fn migrates_a_v0_repo_ui_document() {
        let h = harness();
        ext(
            &h.store,
            REPO_UI,
            json!({ "/my repo": { "columns": ["graph", "message"], "hidden": ["refs/heads/x"], "commitLimit": 1500 } }),
        );
        block_on(h.service.load(&o())).unwrap();
        let s = h.service.repo_ui().get("/my repo");
        assert_eq!(s.initial_commit_limit, 1500);
        assert_eq!(s.hidden_refs, ["refs/heads/x"]);
        let author = s
            .graph_columns
            .iter()
            .find(|c| c.id == GraphColumnId::Author)
            .unwrap();
        assert!(!author.visible);
    }
}

mod before_load {
    use super::*;

    #[test]
    fn mutations_before_load_reconcile_with_stored_state_through_the_stale_retry() {
        let a = harness();
        block_on(a.service.recents().touch("/stored", None, &o())).unwrap();
        let b = harness_on(Arc::clone(&a.store), Arc::clone(&a.clock));
        assert!(block_on(b.service.recents().touch("/second", None, &o())).is_ok());
        assert_eq!(
            paths(&b.service.recents().list(), |r| &r.path),
            ["/second", "/stored"]
        );
    }
}

mod store_contract {
    use super::*;

    #[test]
    fn uses_the_documented_document_names() {
        assert_eq!(AppStateKey::Recents.document_name(), RECENTS);
        assert_eq!(AppStateKey::Favourites.document_name(), FAVOURITES);
        assert_eq!(AppStateKey::Tabs.document_name(), TABS);
        assert_eq!(AppStateKey::RepoUi.document_name(), REPO_UI);
    }

    #[test]
    fn writes_json_serialisable_documents_with_a_schema_version() {
        let h = harness();
        block_on(h.service.tabs().set(&[tab("/a", 0)], &o())).unwrap();
        assert_eq!(
            stored(&h.store, TABS),
            Some(json!({ "schemaVersion": 2, "items": [{ "repoPath": "/a", "order": 0 }] }))
        );
    }
}

/// Rust additions: the host-driven reload loop that replaces the TS watch-callback reload, and
/// the `Send` futures rule.
mod rust_only {
    use super::*;

    #[test]
    fn run_reloads_external_changes_until_cancelled() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let seen = track(&h.service);
        let cancel = gitaverse_kernel::CancellationToken::new();
        let ex = smol::LocalExecutor::new();
        let task = ex.spawn(h.service.run(cancel.clone()));
        for _ in 0..10 {
            ex.try_tick();
        }
        ext(
            &h.store,
            TABS,
            json!({ "schemaVersion": 1, "items": [{ "repoPath": "/t", "order": 0 }] }),
        );
        while ex.try_tick() {}
        assert_eq!(h.service.tabs().list().len(), 1);
        assert_eq!(seen.seen(), [vec![AppStateKey::Tabs]]);
        cancel.cancel();
        while ex.try_tick() {}
        assert!(task.is_finished());
    }

    #[test]
    fn run_ends_on_dispose() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        let ex = smol::LocalExecutor::new();
        let task = ex.spawn(h.service.run(gitaverse_kernel::CancellationToken::new()));
        while ex.try_tick() {}
        assert!(!task.is_finished());
        h.service.dispose();
        while ex.try_tick() {}
        assert!(task.is_finished());
        // A disposed service ignores later store changes and `run` returns at once.
        ext(
            &h.store,
            RECENTS,
            json!({ "schemaVersion": 1, "items": [] }),
        );
        block_on(h.service.run(gitaverse_kernel::CancellationToken::new()));
    }

    #[test]
    fn the_event_carries_the_ts_name() {
        let e = crate::AppStateEvent::Changed {
            keys: vec![AppStateKey::Recents],
        };
        assert_eq!(e.name(), "appstate.changed");
        let h = harness();
        assert!(format!("{:?}", h.service).contains("AppStateService"));
        assert!(h.service.snapshot().recents.items.is_empty());
    }

    #[test]
    fn the_service_is_send_and_sync() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<crate::AppStateService>();
        send_sync::<crate::Recents<'static>>();
        send_sync::<crate::RepoUi<'static>>();
    }

    #[test]
    fn public_futures_are_send() {
        fn send<T: Send>(_: &T) {}
        let h = harness();
        let opts = o();
        let patch = PerRepoUiStatePatch::default();
        send(&h.service.load(&opts));
        send(&h.service.run(gitaverse_kernel::CancellationToken::new()));
        send(&h.service.reload_pending());
        send(&h.service.recents().touch("/a", None, &opts));
        send(&h.service.recents().remove("/a", &opts));
        send(&h.service.recents().mark_missing("/a", &opts));
        send(&h.service.favourites().add("/a", &opts));
        send(&h.service.favourites().remove("/a", &opts));
        send(&h.service.tabs().set(&[], &opts));
        send(&h.service.repo_ui().update("/r", &patch, &opts));
    }

    #[test]
    fn a_blocked_key_stays_blocked_across_loads() {
        // The store's ParseError for a non-JSON document blocks the key until the document is
        // readable again; while blocked, an unchanged version is re-read (not skipped).
        let h = harness();
        h.store.seed_raw(RECENTS, "{not json", 1);
        block_on(h.service.load(&o())).unwrap_err();
        block_on(h.service.load(&o())).unwrap_err();
        h.clock.advance(Duration::from_millis(1));
        assert_eq!(
            code(block_on(h.service.recents().remove("/a", &o()))),
            ErrorCode::ParseError
        );
    }
}

/// Rust additions of the session restore (F-020): every tab kind, the active tab and the
/// window document.
mod session {
    use super::*;
    use crate::{ImaginationTabView, TabView, WindowGeometry, WindowLayout, WindowMode};

    const WINDOW: &str = "appstate/window";

    fn of(kind: OpenTabKind, path: &str) -> OpenTab {
        OpenTab {
            kind,
            ..tab(path, 0)
        }
    }

    fn geometry() -> WindowGeometry {
        WindowGeometry {
            x: 10,
            y: 20,
            width: 1200,
            height: 800,
            mode: WindowMode::Windowed,
            display: Some("display-1".into()),
        }
    }

    #[test]
    fn set_with_active_keeps_order_and_the_active_index() {
        let h = harness();
        let tabs = [
            OpenTab {
                order: 9,
                ..of(OpenTabKind::Folder, "/home/ana/notes/")
            },
            OpenTab {
                order: 3,
                ..of(OpenTabKind::Start, "")
            },
            of(OpenTabKind::Repo, "/home/ana/shop"),
        ];
        block_on(h.service.tabs().set_with_active(&tabs, Some(1), &o())).unwrap();
        let list = h.service.tabs().list();
        let kinds: Vec<_> = list.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            [OpenTabKind::Folder, OpenTabKind::Start, OpenTabKind::Repo]
        );
        let orders: Vec<u64> = list.iter().map(|t| t.order).collect();
        assert_eq!(orders, [0, 1, 2]);
        assert_eq!(list[0].repo_path, "/home/ana/notes");
        assert_eq!(h.service.tabs().active(), Some(1));
        let b = harness_on(Arc::clone(&h.store), Arc::clone(&h.clock));
        block_on(b.service.load(&o())).unwrap();
        assert_eq!(b.service.tabs().list(), list);
        assert_eq!(b.service.tabs().active(), Some(1));
        assert_eq!(
            code(block_on(h.service.tabs().set_with_active(
                &tabs,
                Some(3),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_repository_and_its_imagination_tab_may_share_a_path() {
        let h = harness();
        let sketch = OpenTab {
            view: Some(TabView {
                repo: None,
                imagination: Some(ImaginationTabView {
                    page: 1,
                    ..ImaginationTabView::default()
                }),
            }),
            ..of(OpenTabKind::Imagination, "/home/ana/shop")
        };
        let tabs = [of(OpenTabKind::Repo, "/home/ana/shop"), sketch];
        block_on(h.service.tabs().set_with_active(&tabs, Some(0), &o())).unwrap();
        assert_eq!(h.service.tabs().list().len(), 2);
    }

    #[test]
    fn two_repo_tabs_of_one_path_are_refused() {
        let h = harness();
        let tabs = [
            of(OpenTabKind::Repo, "/home/ana/shop"),
            of(OpenTabKind::Repo, "/home/ana/shop/"),
        ];
        let e = block_on(h.service.tabs().set_with_active(&tabs, None, &o())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().fallback, "The tab for {path} appears twice.");
        // Start tabs have no path, so several are fine; a start tab with a path is not.
        let starts = [of(OpenTabKind::Start, ""), of(OpenTabKind::Start, "")];
        assert!(block_on(h.service.tabs().set_with_active(&starts, None, &o())).is_ok());
        let bad = [of(OpenTabKind::Start, "/home/ana/shop")];
        assert_eq!(
            code(block_on(h.service.tabs().set_with_active(&bad, None, &o()))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn set_clears_the_active_tab() {
        let h = harness();
        let tabs = [tab("/home/ana/a", 0), tab("/home/ana/b", 1)];
        block_on(h.service.tabs().set_with_active(&tabs, Some(1), &o())).unwrap();
        assert_eq!(h.service.tabs().active(), Some(1));
        block_on(h.service.tabs().set(&tabs, &o())).unwrap();
        assert_eq!(h.service.tabs().active(), None);
        assert!(stored(&h.store, TABS).unwrap().get("active").is_none());
    }

    #[test]
    fn the_window_document_round_trips() {
        let h = harness();
        assert_eq!(h.service.window().get(), (None, WindowLayout::default()));
        let layout = WindowLayout {
            left_open: false,
            graph_zoom_milli: 1500,
            ..WindowLayout::default()
        };
        block_on(h.service.window().set(Some(&geometry()), &layout, &o())).unwrap();
        assert_eq!(stored(&h.store, WINDOW).unwrap()["schemaVersion"], json!(1));
        let b = harness_on(Arc::clone(&h.store), Arc::clone(&h.clock));
        block_on(b.service.load(&o())).unwrap();
        assert_eq!(b.service.window().get(), (Some(geometry()), layout));
        let bad = WindowGeometry {
            width: 0,
            ..geometry()
        };
        assert_eq!(
            code(block_on(h.service.window().set(
                Some(&bad),
                &WindowLayout::default(),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_newer_window_document_blocks_writes_to_it_only() {
        let h = harness();
        let future = json!({ "schemaVersion": 2, "layout": {} });
        ext(&h.store, WINDOW, future.clone());
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::Unsupported);
        assert_eq!(
            code(block_on(h.service.window().set(
                Some(&geometry()),
                &WindowLayout::default(),
                &o()
            ))),
            ErrorCode::Unsupported
        );
        assert_eq!(stored(&h.store, WINDOW), Some(future));
        assert!(block_on(h.service.tabs().set(&[tab("/home/ana/a", 0)], &o())).is_ok());
    }

    #[test]
    fn a_v1_tabs_document_is_upgraded_with_a_backup() {
        let h = harness();
        let v1 =
            json!({ "schemaVersion": 1, "items": [{ "repoPath": "/home/ana/a", "order": 0 }] });
        ext(&h.store, TABS, v1.clone());
        block_on(h.service.load(&o())).unwrap();
        assert_eq!(h.service.tabs().list(), [tab("/home/ana/a", 0)]);
        assert_eq!(stored(&h.store, &format!("{TABS}.v1.bak")), Some(v1));
        assert_eq!(
            stored(&h.store, TABS),
            Some(
                json!({ "schemaVersion": 2, "items": [{ "repoPath": "/home/ana/a", "order": 0 }] })
            )
        );
    }
}

mod whats_new_record {
    use super::*;
    use crate::{SeenEntry, WhatsNewSeen};

    const WHATS_NEW: &str = "appstate/whats-new";

    fn seen() -> WhatsNewSeen {
        WhatsNewSeen {
            build: "0.0.0+0123456789ab".into(),
            recorded_at: 1_700_000_000_000,
            entries: vec![SeenEntry {
                id: "00000000000000ff".into(),
                content: "0123456789abcdef".into(),
            }],
            last_shown: vec!["00000000000000ff".into()],
        }
    }

    #[test]
    fn whats_new_is_none_until_recorded() {
        let h = harness();
        block_on(h.service.load(&o())).unwrap();
        assert_eq!(h.service.whats_new().get().unwrap(), None);
        assert_eq!(stored(&h.store, WHATS_NEW), None);
    }

    #[test]
    fn a_record_round_trips_through_the_store() {
        let h = harness();
        block_on(h.service.whats_new().record(&seen(), &o())).unwrap();
        let on_disk = stored(&h.store, WHATS_NEW).unwrap();
        assert_eq!(on_disk["schemaVersion"], json!(1));
        assert_eq!(
            on_disk["seen"]["entries"][0]["id"],
            json!("00000000000000ff")
        );
        let b = harness_on(Arc::clone(&h.store), Arc::clone(&h.clock));
        block_on(b.service.load(&o())).unwrap();
        assert_eq!(b.service.whats_new().get().unwrap(), Some(seen()));
        let bad = WhatsNewSeen {
            last_shown: vec!["FF".into()],
            ..seen()
        };
        assert_eq!(
            code(block_on(h.service.whats_new().record(&bad, &o()))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_newer_whats_new_document_blocks_writes_to_it_only() {
        let h = harness();
        let future = json!({ "schemaVersion": 2, "seen": "elsewhere" });
        ext(&h.store, WHATS_NEW, future.clone());
        assert_eq!(code(block_on(h.service.load(&o()))), ErrorCode::Unsupported);
        // Reading it fails too: "nothing recorded" would be wrong.
        assert_eq!(code(h.service.whats_new().get()), ErrorCode::Unsupported);
        assert_eq!(
            code(block_on(h.service.whats_new().record(&seen(), &o()))),
            ErrorCode::Unsupported
        );
        assert_eq!(stored(&h.store, WHATS_NEW), Some(future));
        assert!(block_on(h.service.tabs().set(&[tab("/home/ana/a", 0)], &o())).is_ok());
    }
}

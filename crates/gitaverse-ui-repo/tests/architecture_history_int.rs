//! The architecture over time through the real core: baselines, the model at a commit, the ages
//! of the young parts, the excerpt of a removed part and the folder summaries, over the polyglot
//! shop as a real repository with three commits (v1, v2 and v3; tags `v1` and `v2`); and the
//! export of what changed since "30 days ago", pinned to its commit, by a store over the bridge.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-core integration tests: assertions, folders on disk"
)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_os::{OsFileSystem, SystemClock};
use gitaverse_api::ReposOpenParams;
use gitaverse_api::methods::ReposOpen;
use gitaverse_api_architecture::ArchitectureDiscoverAtParams;
use gitaverse_api_architecture::methods::ArchitectureDiscoverAt;
use gitaverse_application::architecture::model::{Status, diff, summary};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::{
    ArchHistory, polyglot_history, polyglot_history_at, polyglot_repo,
};
use gitaverse_ui_model::architecture::{
    ArchDocument, ArchExportPlan, ArchSource, ArchView, BaselineState, ExportChange,
    ExportChangesChoice, ExportDialog, Since, day_text,
};
use gitaverse_ui_model::{AppStore, GitBridge, StoreDeps};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, o, ok, parts, run};

fn bridge_over(rc: &gitaverse_host::test_support::RealCore, iso: &IsolatedGitEnv) -> RepoBridge {
    let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
    bridge.set_worktree_files(Arc::new(OsFileSystem::new()));
    bridge.set_home_dir(iso.home().to_string_lossy().into_owned());
    bridge
}

/// The shop's history under the isolated home: its path and its commits.
fn history(iso: &IsolatedGitEnv) -> (String, ArchHistory) {
    let root = iso.root().join("shop");
    let commits = polyglot_history(iso, &root).unwrap();
    (root.to_string_lossy().into_owned(), commits)
}

#[test]
fn baselines_list_both_tags_and_head() {
    let iso = IsolatedGitEnv::new();
    let (text, commits) = history(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let b = ok(bridge.architecture_baselines(text, o()).await);
        let head = b.head.expect("HEAD");
        assert_eq!(head.oid, commits.commits[2]);
        let tags: Vec<(&str, &str)> = b
            .tags
            .iter()
            .map(|t| (t.name.as_str(), t.commit.oid.as_str()))
            .collect();
        assert_eq!(
            tags,
            [
                ("v2", commits.commits[1].as_str()),
                ("v1", commits.commits[0].as_str())
            ]
        );
        assert!(b.tags.iter().all(|t| t.commit.time_ms % 1000 == 0));
        assert!(head.time_ms >= b.tags[0].commit.time_ms);
        rc.core.dispose().await;
    });
}

#[test]
fn the_model_at_a_tag_compared_with_the_working_folder_names_what_is_new_changed_and_removed() {
    let iso = IsolatedGitEnv::new();
    let (text, commits) = history(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let at = ok(bridge
            .architecture_at(text.clone(), "v1".to_owned(), o())
            .await);
        assert_eq!(at.oid, commits.commits[0]);
        let before: Vec<&str> = at.model.containers.iter().map(|c| &*c.name).collect();
        assert!(before.contains(&"mailer"), "{before:?}");
        assert!(!before.contains(&"worker"), "{before:?}");

        let now = ok(bridge
            .architecture_discover(text.clone(), None, false, o())
            .await);
        let d = diff(&at.model, &now.model);
        let status_of = |name: &str| {
            d.changes
                .values()
                .find(|c| &*c.name == name)
                .map(|c| c.status)
        };
        for new in ["worker", "redis", "SendGrid", "Stripe"] {
            assert_eq!(status_of(new), Some(Status::New), "{new}");
        }
        assert_eq!(status_of("db"), Some(Status::Changed));
        assert_eq!(status_of("mailer"), Some(Status::Removed));
        rc.core.dispose().await;
    });
}

#[test]
fn the_excerpt_of_a_removed_part_reads_its_file_from_the_old_commit() {
    let iso = IsolatedGitEnv::new();
    let (text, _commits) = history(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let e = ok(bridge
            .architecture_excerpt_at(
                text.clone(),
                "v1".to_owned(),
                "services/mailer/Dockerfile".to_owned(),
                1,
                2,
                o(),
            )
            .await);
        assert_eq!(e.path, "services/mailer/Dockerfile");
        assert_eq!(e.cited_start, 1);
        assert_eq!(e.cited_lines, 2);
        assert_eq!(
            e.lines.first().map(String::as_str),
            Some("FROM node:22-alpine")
        );
        // The file is gone from the working folder: only the old commit has it.
        assert!(
            bridge
                .architecture_excerpt_at(
                    text,
                    "HEAD".to_owned(),
                    "services/mailer/Dockerfile".to_owned(),
                    1,
                    2,
                    o(),
                )
                .await
                .is_err()
        );
        rc.core.dispose().await;
    });
}

#[test]
fn the_worker_is_dated_by_the_second_commit_exactly_in_milliseconds() {
    let iso = IsolatedGitEnv::new();
    let (text, commits) = history(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let head = ok(bridge
            .architecture_at(text.clone(), "HEAD".to_owned(), o())
            .await);
        let worker = head
            .model
            .containers
            .iter()
            .find(|c| &*c.name == "worker")
            .expect("the worker");
        let ages = ok(bridge.architecture_ages(text.clone(), o()).await);
        assert_eq!(ages.head, commits.commits[2]);
        let seen = ages.parts.get(&worker.id).expect("the worker has an age");
        let baselines = ok(bridge.architecture_baselines(text, o()).await);
        let v2 = baselines.tags.iter().find(|t| t.name == "v2").unwrap();
        let v1 = baselines.tags.iter().find(|t| t.name == "v1").unwrap();
        assert_eq!(seen.by_oid, commits.commits[1]);
        assert_eq!(seen.by_ms, v2.commit.time_ms);
        assert_eq!(seen.after_oid.as_deref(), Some(commits.commits[0].as_str()));
        assert_eq!(seen.after_ms, Some(v1.commit.time_ms));
        assert!(seen.exact);
        rc.core.dispose().await;
    });
}

#[test]
fn the_mailer_of_v1_is_removed_by_v3_with_its_first_line() {
    let iso = IsolatedGitEnv::new();
    let (text, commits) = history(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let v1 = ok(bridge
            .architecture_at(text.clone(), "v1".to_owned(), o())
            .await);
        let id_of = |name: &str| {
            v1.model
                .containers
                .iter()
                .find(|c| &*c.name == name)
                .map_or_else(|| panic!("no {name}"), |c| c.id.clone())
        };
        let (mailer, api) = (id_of("mailer"), id_of("api"));
        let removals = ok(bridge
            .architecture_removals(
                text.clone(),
                v1.oid.clone(),
                vec![mailer.clone(), api.clone()],
                o(),
            )
            .await);
        assert_eq!(removals.base, commits.commits[0]);
        assert_eq!(removals.parts.keys().collect::<Vec<_>>(), [&mailer]);
        let gone = &removals.parts[&mailer];
        assert_eq!(gone.by_oid, commits.commits[2]);
        assert_eq!(gone.by_summary, "Shop v3");
        assert_eq!(gone.last_oid, commits.commits[1]);
        assert!(gone.exact);
        // A baseline that does not resolve is the core's error.
        assert!(
            bridge
                .architecture_removals(text, "no-such-tag".to_owned(), vec![mailer], o())
                .await
                .is_err()
        );
        rc.core.dispose().await;
    });
}

#[test]
fn summaries_of_a_saved_and_an_unsaved_folder_say_where_they_come_from() {
    let iso = IsolatedGitEnv::new();
    let (shop, _commits) = history(&iso);
    let saved_root = iso.root().join("saved-shop");
    polyglot_repo(&iso, &saved_root, "v3").unwrap();
    let saved = saved_root.to_string_lossy().into_owned();
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let found = ok(bridge
            .architecture_discover(saved.clone(), None, false, o())
            .await);
        ok(bridge
            .architecture_save(
                saved.clone(),
                ArchDocument::new((*found.model).clone()),
                o(),
            )
            .await);

        let out = ok(bridge
            .architecture_summaries(vec![saved.clone(), shop.clone()], o())
            .await);
        assert_eq!(out.len(), 2);
        let (a, b) = (&out[0], &out[1]);
        assert_eq!(
            (a.root.as_str(), a.source),
            (saved.as_str(), ArchSource::Saved)
        );
        assert_eq!(a.counts, summary(&found.model));
        assert_eq!(
            (b.root.as_str(), b.source),
            (shop.as_str(), ArchSource::Quick)
        );
        assert_eq!(b.data_stores, ["PostgreSQL", "Redis"]);
        assert!(!b.caches_only);
        assert!(b.services.iter().any(|s| s == "worker"));
        assert!(b.counts.services > 0);
        rc.core.dispose().await;
    });
}

#[test]
fn clearing_the_analysis_cache_empties_the_architecture_cache_too() {
    let iso = IsolatedGitEnv::new();
    let (text, _commits) = history(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        ok(bridge
            .architecture_at(text.clone(), "v1".to_owned(), o())
            .await);

        // The core itself says whether the model of v1 is cached: `cached` is true when it was.
        let client = rc.core.client.clone();
        let opened = client
            .call::<ReposOpen>(
                ReposOpenParams {
                    path: text.clone(),
                    visibility: None,
                },
                &gitaverse_api::ApiCallOptions::default(),
            )
            .await
            .unwrap();
        let ask = || {
            let client = client.clone();
            let repo_id = opened.repo_id.clone();
            async move {
                client
                    .call::<ArchitectureDiscoverAt>(
                        ArchitectureDiscoverAtParams {
                            repo_id,
                            rev: "v1".to_owned(),
                        },
                        &gitaverse_api::ApiCallOptions::default(),
                    )
                    .await
                    .unwrap()
                    .cached
            }
        };
        assert!(
            ask().await,
            "the model of v1 is cached after the bridge's call"
        );

        ok(bridge.analysis_clear_cache(o()).await);
        assert!(!ask().await, "the architecture cache was emptied");
        rc.core.dispose().await;
    });
}

/// The view of the store's active tab.
fn view_of(store: &AppStore) -> ArchView {
    store
        .state()
        .active_architecture()
        .cloned()
        .expect("a view")
}

/// Waits until the Export dialog of `store` holds a plan and answers it with the choice of
/// "What changed".
async fn ready_plan(store: &AppStore) -> (Arc<ArchExportPlan>, ExportChangesChoice) {
    eventually(|| {
        let ready = matches!(view_of(store).export, Some((_, ExportDialog::Ready(_))));
        async move { ready }
    })
    .await;
    let v = view_of(store);
    let Some((_, ExportDialog::Ready(plan))) = v.export else {
        unreachable!("waited for it")
    };
    (plan, v.export_changes.expect("the dialog's choice"))
}

#[test]
fn what_changed_since_30_days_ago_is_exported_pinned_and_written_again_unchanged() {
    const DAY_S: i64 = 86_400;
    // Now, by the clock the store's "30 days ago" reads, and the commits 40, 10 and 2 days
    // before it: 30 days ago always falls between the first two, whatever the day.
    let moment = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let iso = IsolatedGitEnv::new();
    let root = iso.root().join("shop");
    let dates = [moment - 40 * DAY_S, moment - 10 * DAY_S, moment - 2 * DAY_S];
    let commits = polyglot_history_at(&iso, &root, dates).unwrap();
    let text = root.to_string_lossy().into_owned();
    let v1 = commits.commits[0].clone();
    let label = format!("{}, {}", &v1[..7], day_text(dates[0] * 1000));
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(SystemClock::new()),
            bridge: Some(Arc::new(bridge.clone()) as Arc<dyn GitBridge>),
            spawn: Arc::clone(&spawn),
        });
        store.start().await;
        assert!(store.open_repository(text.clone()).await);
        store.show_architecture();
        eventually(|| {
            let v = view_of(&store);
            let ready = v.since == Since::DaysAgo(30)
                && matches!(&v.baseline, BaselineState::Ready { oid: Some(o), .. } if *o == v1);
            async move { ready }
        })
        .await;

        // Open the dialog, turn the section on, export.
        store.open_arch_export();
        let (_, choice) = ready_plan(&store).await;
        assert_eq!(
            choice.pinned.as_ref().map(|p| p.label.as_str()),
            Some(label.as_str())
        );
        assert!(!choice.on);
        store.toggle_arch_export_changes(true);
        let (plan, choice) = ready_plan(&store).await;
        assert!(choice.on);
        assert!(
            plan.preview
                .contains(&format!("### What changed since {label}\n")),
            "{}",
            plan.preview
        );
        store.confirm_arch_export();
        eventually(|| {
            let done = view_of(&store).export.is_none();
            async move { done }
        })
        .await;
        let v = view_of(&store);
        assert_eq!(v.export_prefs.changes_since.as_deref(), Some(v1.as_str()));
        assert!(
            std::fs::read_to_string(root.join("README.md"))
                .unwrap()
                .contains(&format!("### What changed since {label}\n"))
        );

        // Opened again as things are, and after Since was set to Nothing (the base is then
        // read for the dialog alone): on, the same label, and nothing to write.
        for since in [None, Some(Since::Nothing)] {
            if let Some(since) = since {
                store.set_arch_since(since);
            }
            store.open_arch_export();
            let (plan, choice) = ready_plan(&store).await;
            assert!(choice.on);
            assert_eq!(
                choice.pinned.as_ref().map(|p| p.label.as_str()),
                Some(label.as_str())
            );
            assert!(
                plan.files
                    .iter()
                    .all(|f| f.change == ExportChange::Unchanged),
                "{:?}",
                plan.files
            );
            store.cancel_arch_export();
        }
        assert_eq!(view_of(&store).since, Since::Nothing);
        store.dispose();
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

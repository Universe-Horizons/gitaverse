//! The architecture over time through the real core: baselines, the model at a commit, the ages
//! of the young parts, the excerpt of a removed part and the folder summaries, over the polyglot
//! shop as a real repository with three commits (v1, v2 and v3; tags `v1` and `v2`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-core integration tests: assertions, folders on disk"
)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_api::ReposOpenParams;
use gitaverse_api::methods::ReposOpen;
use gitaverse_api_architecture::ArchitectureDiscoverAtParams;
use gitaverse_api_architecture::methods::ArchitectureDiscoverAt;
use gitaverse_application::architecture::model::{Status, diff, summary};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::{ArchHistory, polyglot_history, polyglot_repo};
use gitaverse_ui_model::GitBridge;
use gitaverse_ui_model::architecture::{ArchDocument, ArchSource};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{o, ok, parts, run};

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

        let now = ok(bridge.architecture_discover(text.clone(), None, o()).await);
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
        let found = ok(bridge.architecture_discover(saved.clone(), None, o()).await);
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

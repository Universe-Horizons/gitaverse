//! Architecture through the real core: the `architecture` method group behind the bridge, over a
//! temporary copy of the polyglot shop (version 3) of the fixtures.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-core integration tests: assertions, folders on disk"
)]

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::polyglot_repo;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ui_model::architecture::{
    ArchDocument, ArchExportRequest, ArchPhase, ExportChange, ExportChoice, SavedFile,
};
use gitaverse_ui_model::{BridgeEvent, GitBridge};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, o, ok, parts, run};

/// The shop v3 as a repository under the isolated home.
fn shop(iso: &IsolatedGitEnv) -> (PathBuf, String) {
    let root = iso.root().join("shop");
    polyglot_repo(iso, &root, "v3").unwrap();
    let text = root.to_string_lossy().into_owned();
    (root, text)
}

fn bridge_over(rc: &gitaverse_host::test_support::RealCore, iso: &IsolatedGitEnv) -> RepoBridge {
    let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
    bridge.set_worktree_files(Arc::new(OsFileSystem::new()));
    bridge.set_home_dir(iso.home().to_string_lossy().into_owned());
    bridge
}

#[test]
fn discover_finds_the_shops_services_stores_and_externals_and_reports_progress() {
    let iso = IsolatedGitEnv::new();
    let (_root, text) = shop(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let events: Arc<Mutex<Vec<BridgeEvent>>> = Arc::default();
        let into = Arc::clone(&events);
        let _sub = bridge.subscribe(Box::new(move |e| into.lock().unwrap().push(e.clone())));

        let found = ok(bridge
            .architecture_discover(text.clone(), None, false, o())
            .await);
        assert_eq!(found.saved, SavedFile::Missing);
        assert!(found.saved_document.is_none());
        let names: Vec<&str> = found.model.containers.iter().map(|c| &*c.name).collect();
        for expected in ["api", "worker", "db", "redis"] {
            assert!(names.contains(&expected), "{names:?}");
        }
        let externals: Vec<&str> = found.model.externals.iter().map(|e| &*e.name).collect();
        for expected in ["Stripe", "SendGrid"] {
            assert!(externals.contains(&expected), "{externals:?}");
        }

        eventually(|| {
            let events = Arc::clone(&events);
            let text = text.clone();
            async move {
                let seen = events.lock().unwrap();
                let phases: Vec<ArchPhase> = seen
                    .iter()
                    .filter_map(|e| match e {
                        BridgeEvent::ArchitectureProgress { root, phase, .. } if *root == text => {
                            Some(*phase)
                        }
                        _ => None,
                    })
                    .collect();
                phases.contains(&ArchPhase::Listing) && phases.contains(&ArchPhase::Assembling)
            }
        })
        .await;
        rc.core.dispose().await;
    });
}

#[test]
fn a_saved_document_is_found_by_the_next_discovery() {
    let iso = IsolatedGitEnv::new();
    let (root, text) = shop(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let first = ok(bridge
            .architecture_discover(text.clone(), None, false, o())
            .await);
        assert!(!root.join(".gitaverse/architecture.json").exists());

        ok(bridge
            .architecture_save(text.clone(), ArchDocument::new((*first.model).clone()), o())
            .await);
        assert!(root.join(".gitaverse/architecture.json").is_file());

        let again = ok(bridge
            .architecture_discover(text.clone(), None, false, o())
            .await);
        assert_eq!(again.saved, SavedFile::Present);
        let document = again.saved_document.expect("the saved document");
        assert_eq!(
            document.model.containers.len(),
            first.model.containers.len()
        );
        rc.core.dispose().await;
    });
}

#[test]
fn the_default_export_lists_the_readme_and_the_docs_export_adds_a_file_and_one_line() {
    let iso = IsolatedGitEnv::new();
    let (root, text) = shop(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let found = ok(bridge
            .architecture_discover(text.clone(), None, false, o())
            .await);

        let plan = ok(bridge
            .architecture_export_preview(
                text.clone(),
                Arc::clone(&found.model),
                ArchExportRequest::default(),
                o(),
            )
            .await);
        let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["README.md"]);
        assert_eq!(plan.recommended, ExportChoice::Readme);
        assert!(!plan.preview.is_empty());
        assert!(!root.join("docs/architecture.md").exists());

        let docs = ArchExportRequest {
            choice: Some(ExportChoice::Docs),
            ..ArchExportRequest::default()
        };
        let plan = ok(bridge
            .architecture_export_preview(text.clone(), Arc::clone(&found.model), docs.clone(), o())
            .await);
        let files: Vec<(&str, ExportChange, u32)> = plan
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.change, f.region_lines))
            .collect();
        assert_eq!(
            files,
            [
                ("docs/architecture.md", ExportChange::NewFile, files[0].2),
                ("README.md", ExportChange::LinkAdded, 1)
            ]
        );
        assert!(!root.join("docs/architecture.md").exists());

        let readme_before = std::fs::read_to_string(root.join("README.md")).unwrap();
        let written = ok(bridge
            .architecture_export_write(text.clone(), Arc::clone(&found.model), docs, o())
            .await);
        assert_eq!(written, ["docs/architecture.md", "README.md"]);
        assert!(root.join("docs/architecture.md").is_file());
        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        assert_eq!(
            readme
                .lines()
                .filter(|l| l.contains("docs/architecture.md"))
                .count(),
            1
        );
        assert!(
            readme.starts_with(&readme_before),
            "the README's own text is kept"
        );
        rc.core.dispose().await;
    });
}

#[test]
fn an_excerpt_returns_the_cited_lines_and_masks_an_env_file() {
    let iso = IsolatedGitEnv::new();
    let (_root, text) = shop(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let found = ok(bridge
            .architecture_discover(text.clone(), None, false, o())
            .await);

        let api = found
            .model
            .containers
            .iter()
            .find(|c| &*c.name == "api")
            .unwrap();
        let (evidence, span) = api
            .evidence
            .iter()
            .find_map(|e| e.lines.map(|l| (e, l)))
            .expect("an evidence with lines");
        let excerpt = ok(bridge
            .architecture_excerpt(
                text.clone(),
                evidence.path.to_string(),
                span.start,
                span.lines,
                o(),
            )
            .await);
        assert_eq!(excerpt.path, *evidence.path);
        assert_eq!(excerpt.cited_start, span.start);
        assert_eq!(excerpt.cited_lines, span.lines);
        assert!(excerpt.first_line <= excerpt.cited_start);
        assert!(excerpt.lines.len() >= span.lines as usize);

        let env = ok(bridge
            .architecture_excerpt(text.clone(), ".env.example".to_owned(), 1, 3, o())
            .await);
        assert!(env.masked);
        assert!(env.lines.iter().any(|l| l.starts_with("DATABASE_URL")));
        assert!(
            !env.lines.iter().any(|l| l.contains("placeholder-value")),
            "{:?}",
            env.lines
        );
        rc.core.dispose().await;
    });
}

#[test]
fn a_cancelled_discovery_answers_cancelled() {
    let iso = IsolatedGitEnv::new();
    let (_root, text) = shop(&iso);
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, &iso);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = bridge
            .architecture_discover(text, None, false, CallOptions::with_cancel(cancel))
            .await
            .expect_err("a cancelled discovery fails");
        assert_eq!(err.code, ErrorCode::Cancelled.as_str());
        rc.core.dispose().await;
    });
}

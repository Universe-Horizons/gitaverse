//! The architecture of a folder through `create_core`'s own client: discover, save the document,
//! read it back, preview and write an export into `docs/architecture.md`, and read an excerpt,
//! on a temporary copy of the polyglot v3 fixture, with real files and the test options of
//! `tests/support`. Nothing is written until the call that writes. And the history of the
//! polyglot shop as a real repository (v1, v2 and v3, tags `v1` and `v2`): the model at a
//! commit, the baselines, the ages and the summaries of folders.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-file tests: assertions"
)]

mod support;

use std::path::Path;

use gitaverse_application::architecture::model::{ArchDocument, ArchModel, ExportSections};
use gitaverse_git_fixtures::arch::polyglot_history;
use gitaverse_host::methods::{
    ArchitectureAges, ArchitectureBaselines, ArchitectureDiscover, ArchitectureDiscoverAt,
    ArchitectureExcerpt, ArchitectureExportPreview, ArchitectureExportWrite, ArchitectureSavedRead,
    ArchitectureSavedWrite, ArchitectureSummary, ReposOpen,
};
use gitaverse_host::test_support::{boot_real_core, temp_dir};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::{Value, json};
use support::features::parts;
use support::{call, code_of, ok, run};

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A temporary copy of the polyglot v3 fixture of `gitaverse-arch-detect`.
fn polyglot() -> std::path::PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../gitaverse-arch-detect/tests/fixtures/polyglot/v3");
    let root = temp_dir("ga-arch-polyglot-").join("shop");
    copy_tree(&source, &root);
    root
}

#[test]
fn discover_save_export_and_excerpt_through_the_core() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let rc = boot_real_core(parts(&iso), spawn, |_| {}).await;
        let client = rc.core.client.clone();
        let dir = polyglot();
        let root = dir.to_string_lossy().into_owned();

        // Discovery reads and writes nothing.
        let found = ok(call::<ArchitectureDiscover>(&client, json!({ "root": root })).await);
        assert_eq!(found["saved"], "missing");
        assert_eq!(found["savedDocument"], Value::Null);
        let model: ArchModel = serde_json::from_value(found["model"].clone()).unwrap();
        assert!(!model.containers.is_empty(), "the fixture has containers");
        assert!(!dir.join(".gitaverse").exists());

        // Save, then read back.
        assert_eq!(
            ok(call::<ArchitectureSavedRead>(&client, json!({ "root": root })).await),
            Value::Null
        );
        let document = ArchDocument::new(model.clone());
        ok(
            call::<ArchitectureSavedWrite>(&client, json!({ "root": root, "document": document }))
                .await,
        );
        assert!(dir.join(".gitaverse/architecture.json").is_file());
        let read = ok(call::<ArchitectureSavedRead>(&client, json!({ "root": root })).await);
        let back: ArchDocument = serde_json::from_value(read).unwrap();
        assert_eq!(back, document);
        let again = ok(call::<ArchitectureDiscover>(&client, json!({ "root": root })).await);
        assert_eq!(again["saved"], "present");

        // Preview, then write, the export into docs/architecture.md.
        let export = json!({
            "root": root,
            "model": model,
            "choice": { "kind": "docs" },
            "sections": ExportSections::default(),
        });
        let plan = ok(call::<ArchitectureExportPreview>(&client, export.clone()).await);
        assert_eq!(plan["files"][0]["path"], "docs/architecture.md");
        assert_eq!(plan["files"][0]["change"], "newFile");
        assert_eq!(plan["files"][1]["path"], "README.md");
        assert_eq!(plan["files"][1]["change"], "linkAdded");
        assert!(!dir.join("docs/architecture.md").exists());
        let readme_before = std::fs::read_to_string(dir.join("README.md")).unwrap();

        let written = ok(call::<ArchitectureExportWrite>(&client, export.clone()).await);
        assert_eq!(
            written,
            json!({ "written": ["docs/architecture.md", "README.md"] })
        );
        let doc = std::fs::read_to_string(dir.join("docs/architecture.md")).unwrap();
        assert!(doc.contains("```mermaid"));
        assert!(doc.contains("gitaverse:architecture:start"));
        assert!(doc.contains("gitaverse:architecture:end"));
        let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
        assert!(readme.contains("docs/architecture.md"));
        assert!(readme.starts_with(readme_before.lines().next().unwrap()));
        let second = ok(call::<ArchitectureExportWrite>(&client, export).await);
        assert_eq!(second, json!({ "written": [] }));

        // An excerpt of a cited file.
        let excerpt = ok(call::<ArchitectureExcerpt>(
            &client,
            json!({ "root": root, "path": "services/api/src/server.ts", "start": 1, "lines": 2 }),
        )
        .await);
        assert_eq!(excerpt["path"], "services/api/src/server.ts");
        assert_eq!(excerpt["citedStart"], 1);
        assert!(excerpt["lines"].as_array().unwrap().len() >= 2);

        // Errors keep their codes.
        let missing = call::<ArchitectureExcerpt>(
            &client,
            json!({ "root": root, "path": "nope.ts", "start": 1, "lines": 1 }),
        )
        .await;
        assert_eq!(code_of(&missing), gitaverse_kernel::ErrorCode::NotFound);

        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

#[test]
fn the_history_of_a_repository_through_the_core() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = iso.root().join("shop");
        let history = polyglot_history(&iso, &repo).unwrap();
        let [c1, c2, c3] = &history.commits;
        let rc = boot_real_core(parts(&iso), spawn, |_| {}).await;
        let client = rc.core.client.clone();
        let opened =
            ok(call::<ReposOpen>(&client, json!({ "path": repo.to_string_lossy() })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();

        // The model at a tag, then from the cache.
        let at = ok(call::<ArchitectureDiscoverAt>(
            &client,
            json!({ "repoId": repo_id, "rev": "v1" }),
        )
        .await);
        assert_eq!(at["oid"], c1.as_str());
        assert_eq!(at["cached"], false);
        let model: ArchModel = serde_json::from_value(at["model"].clone()).unwrap();
        assert!(model.containers.iter().any(|c| &*c.name == "mailer"));
        let again = ok(call::<ArchitectureDiscoverAt>(
            &client,
            json!({ "repoId": repo_id, "rev": c1 }),
        )
        .await);
        assert_eq!(again["cached"], true);
        assert_eq!(again["time"], at["time"]);

        // The revisions the Since control offers.
        let baselines =
            ok(call::<ArchitectureBaselines>(&client, json!({ "repoId": repo_id })).await);
        assert_eq!(baselines["head"]["oid"], c3.as_str());
        assert_eq!(baselines["tags"][0]["name"], "v2");
        assert_eq!(baselines["tags"][0]["oid"], c2.as_str());
        assert_eq!(baselines["tags"][1]["name"], "v1");
        assert_eq!(baselines["commitsAgo"], json!([]));

        // The ages: the worker came with v2, exactly.
        let ages = ok(call::<ArchitectureAges>(&client, json!({ "repoId": repo_id })).await);
        assert_eq!(ages["head"], c3.as_str());
        assert_eq!(ages["windowDays"], 90);
        let head: ArchModel = serde_json::from_value(
            ok(call::<ArchitectureDiscoverAt>(
                &client,
                json!({ "repoId": repo_id, "rev": "HEAD" }),
            )
            .await)["model"]
                .clone(),
        )
        .unwrap();
        let worker = head
            .containers
            .iter()
            .find(|c| &*c.name == "worker")
            .unwrap();
        let seen = &ages["parts"][worker.id.as_str()];
        assert_eq!(seen["by"]["oid"], c2.as_str());
        assert_eq!(seen["after"]["oid"], c1.as_str());
        assert_eq!(seen["exact"], true);

        // A summary of the working folder and of one that does not exist.
        let root = repo.to_string_lossy().into_owned();
        let summary = ok(call::<ArchitectureSummary>(
            &client,
            json!({ "roots": [root, "/nowhere/at/all"] }),
        )
        .await);
        let first = &summary["summaries"][0];
        assert_eq!(first["source"], "quick");
        assert_eq!(first["dataStores"], json!(["PostgreSQL", "Redis"]));
        assert!(
            first["services"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == "worker")
        );
        assert_eq!(summary["summaries"][1]["source"], "nothing");

        // Errors keep their codes.
        let unknown = call::<ArchitectureDiscoverAt>(
            &client,
            json!({ "repoId": repo_id, "rev": "no-such-tag" }),
        )
        .await;
        assert_eq!(
            code_of(&unknown),
            gitaverse_kernel::ErrorCode::UnknownRevision
        );

        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

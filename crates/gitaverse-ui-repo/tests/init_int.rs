//! Folders without git through the real core and real git (F-028), in the isolated environment:
//! the template catalogue, a folder's summary, `init.create` with the dialog's choices and its
//! errors, and the whole flow through the store (a folder tab that becomes the repository's tab
//! with a first commit).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, folders on disk"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_adapter_os::{OsFileSystem, SystemClock};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_ui_model::{AppStore, GitBridge, InitField, InitRequest, Modal, StoreDeps, TabKind};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, o, ok, parts, run};

/// A folder outside any repository, under the isolated home.
fn folder(iso: &IsolatedGitEnv, name: &str) -> PathBuf {
    let dir = iso.home().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Puts a drawing at `.imagination/<rel>/drawing.json`.
fn drawing(dir: &Path, rel: &str) {
    let d = dir.join(".imagination").join(rel);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("drawing.json"), "{}\n").unwrap();
}

fn bridge_over(rc: &gitaverse_host::test_support::RealCore, home: &Path) -> RepoBridge {
    let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
    bridge.set_worktree_files(Arc::new(OsFileSystem::new()));
    bridge.set_home_dir(text(home));
    bridge
}

fn git(iso: &IsolatedGitEnv, dir: &Path, args: &[&str]) -> String {
    iso.run_ok(dir, args).stdout_text()
}

#[test]
fn the_catalogue_lists_gitignore_sets_and_licences() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, iso.home());
        let t = ok(bridge.init_templates(o()).await);
        assert!(t.gitignore.len() > 3);
        assert!(t.licences.contains(&"MIT".to_owned()));
        rc.core.dispose().await;
    });
}

#[test]
fn a_folder_summary_counts_files_and_drawings_and_knows_the_home_folder() {
    let iso = IsolatedGitEnv::new();
    let art = folder(&iso, "art");
    std::fs::write(art.join("notes.txt"), "x").unwrap();
    std::fs::write(art.join("todo.md"), "x").unwrap();
    std::fs::create_dir_all(art.join("refs")).unwrap();
    drawing(&art, "Moon");
    drawing(&art, "Space ideas/Rocket");
    std::fs::create_dir_all(art.join(".imagination/.tmp-x")).unwrap();
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, iso.home());
        // Not a repository: the open fails with the code the store turns into a folder tab.
        let e = bridge.open(text(&art), o()).await.unwrap_err();
        assert_eq!(e.code, "NotARepository");
        let s = ok(bridge.folder_summary(text(&art), o()).await);
        assert_eq!(s.files, 2);
        assert_eq!(s.folders, 1);
        assert_eq!(s.drawings, 2);
        assert!(s.last_edited_ms.is_some());
        assert_eq!(s.recent.len(), 2);
        assert!(
            s.recent
                .contains(&".imagination/Moon/drawing.json".to_owned())
        );
        assert!(
            s.recent
                .contains(&".imagination/Space ideas/Rocket/drawing.json".to_owned())
        );
        assert!(!s.has_git);
        assert!(!s.home);
        let home = ok(bridge.folder_summary(text(iso.home()), o()).await);
        assert!(home.home);
        let missing = bridge
            .folder_summary(text(&art.join("nope")), o())
            .await
            .unwrap_err();
        assert_eq!(missing.code, "NotFound");
        let file = bridge
            .folder_summary(text(&art.join("notes.txt")), o())
            .await
            .unwrap_err();
        assert_eq!(file.code, "NotADirectory");
        rc.core.dispose().await;
    });
}

#[test]
fn init_creates_the_repository_with_the_chosen_templates() {
    let iso = IsolatedGitEnv::new();
    let art = folder(&iso, "art");
    std::fs::write(art.join("README.md"), "mine\n").unwrap();
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, iso.home());
        let gitignore = ok(bridge.init_templates(o()).await).gitignore[0].clone();
        let done = bridge
            .init_repository(
                InitRequest {
                    path: text(&art),
                    initial_branch: Some("trunk".to_owned()),
                    gitignore: vec![gitignore],
                    licence: Some("MIT".to_owned()),
                    readme: true,
                },
                o(),
            )
            .await
            .unwrap();
        assert_eq!(done.created, [".gitignore", "LICENSE"]);
        // An existing README is left as it is.
        assert_eq!(done.skipped, ["README.md"]);
        assert_eq!(
            std::fs::read_to_string(art.join("README.md")).unwrap(),
            "mine\n"
        );
        assert!(art.join(".git").is_dir());
        assert_eq!(
            git(&iso, &art, &["symbolic-ref", "--short", "HEAD"]).trim(),
            "trunk"
        );
        assert!(ok(bridge.folder_summary(text(&art), o()).await).has_git);
        let snap = ok(bridge.open(text(&art), o()).await);
        assert_eq!(snap.head_name, "trunk");
        rc.core.dispose().await;
    });
}

#[test]
fn init_errors_name_their_field() {
    let iso = IsolatedGitEnv::new();
    let art = folder(&iso, "art");
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, iso.home());
        let request = |r: InitRequest| InitRequest {
            path: text(&art),
            ..r
        };
        let e = bridge
            .init_repository(
                request(InitRequest {
                    gitignore: vec!["NoSuchTemplate".to_owned()],
                    ..InitRequest::default()
                }),
                o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.field, Some(InitField::Gitignore), "{}", e.message);
        let e = bridge
            .init_repository(
                request(InitRequest {
                    licence: Some("NoSuchLicence".to_owned()),
                    ..InitRequest::default()
                }),
                o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.field, Some(InitField::Licence), "{}", e.message);
        // Nothing was created by the refused calls.
        assert!(!art.join(".git").exists());
        // git refuses the branch name (the dialog checks it first; this is the backstop).
        let e = bridge
            .init_repository(
                request(InitRequest {
                    initial_branch: Some("bad..name".to_owned()),
                    ..InitRequest::default()
                }),
                o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.field, Some(InitField::Branch), "{}", e.message);
        let e = bridge
            .init_repository(
                InitRequest {
                    path: "relative/art".to_owned(),
                    ..InitRequest::default()
                },
                o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.field, None);
        rc.core.dispose().await;
    });
}

#[test]
fn the_store_turns_a_folder_tab_into_a_repository_with_a_first_commit() {
    let iso = IsolatedGitEnv::new();
    let art = folder(&iso, "art");
    drawing(&art, "Moon");
    run(|spawn| async move {
        let rc =
            gitaverse_host::test_support::boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {})
                .await;
        let bridge = bridge_over(&rc, iso.home());
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(SystemClock::new()),
            bridge: Some(Arc::new(bridge.clone()) as Arc<dyn GitBridge>),
            spawn: Arc::clone(&spawn),
        });
        store.start().await;
        assert!(store.open_repository(text(&art)).await);
        let s = store.state();
        assert_eq!(s.active_tab().unwrap().kind, TabKind::Folder);
        assert_eq!(
            s.folder_homes
                .get(&text(&art))
                .and_then(|h| h.summary.as_ref())
                .map(|s| s.drawings),
            Some(1)
        );
        // The folder is remembered among the recents.
        eventually(|| {
            let listed = store
                .state()
                .recents
                .as_ref()
                .is_some_and(|r| r.iter().any(|r| r.path == text(&art)));
            async move { listed }
        })
        .await;

        store.open_init(text(&art));
        eventually(|| {
            let loaded = store.state().init.templates.is_some();
            async move { loaded }
        })
        .await;
        assert_eq!(store.state().modal, Some(Modal::Init));
        store.submit_init();
        eventually(|| {
            let s = store.state();
            let done = s.tabs.len() == 1
                && s.tabs[0].kind == TabKind::Repo
                && s.commits.iter().any(|c| c.msg == "Initial commit");
            async move { done }
        })
        .await;
        let s = store.state();
        assert_eq!(s.modal, None);
        assert!(s.no_git.is_empty());
        assert_eq!(
            git(&iso, &art, &["log", "-1", "--format=%s"]).trim(),
            "Initial commit"
        );
        // The drawing and the README are in the first commit.
        let files = git(&iso, &art, &["ls-files"]);
        assert!(files.contains("README.md"), "{files}");
        assert!(files.contains(".imagination/Moon/drawing.json"), "{files}");
        store.dispose();
        rc.core.dispose().await;
    });
}

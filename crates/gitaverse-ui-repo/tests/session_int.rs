//! The saved session through the real core (Rust addition, F-020): saving then loading gives the
//! same session, a version 1 tabs file written by an older build loads as repository tabs, and
//! the desktop's read before the core starts sees what was saved.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: assertions, files on disk"
)]

mod support;

use std::sync::Arc;

use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_host::test_support::{boot_real_core, temp_dir};
use gitaverse_ui_model::{
    Board, ImaginationTabState, RepoTabState, SessionLayout, SessionState, SessionTab,
    SessionTabKind, ThemeKind, WindowGeometry, WindowMode,
};
use gitaverse_ui_repo::{RepoService, peek_session_window};
use support::{boot, o, ok, parts, run};

fn saved() -> SessionState {
    let mut repo = SessionTab::new(SessionTabKind::Repo, Some("/home/ana/shop"));
    repo.repo = Some(RepoTabState {
        selection: None,
        file: None,
        board: Board::Impact,
        summary: "Fix the cart".to_owned(),
        description: String::new(),
        amend: false,
        search: String::new(),
    });
    let mut sketch = SessionTab::new(SessionTabKind::Imagination, Some("/home/ana/shop"));
    sketch.imagination = Some(ImaginationTabState {
        drawing: Some(".imagination/moon/drawing.json".to_owned()),
        page: 1,
        zoom: Some(2.0),
        rotation: 0.0,
        pan: (10.0, 20.0),
    });
    SessionState {
        tabs: vec![
            repo,
            sketch,
            SessionTab::new(SessionTabKind::Folder, Some("/home/ana/notes")),
            SessionTab::new(SessionTabKind::Start, None),
        ],
        active: Some(1),
        layout: SessionLayout {
            theme: ThemeKind::Light,
            left_open: false,
            ..SessionLayout::default()
        },
        window: Some(WindowGeometry {
            x: 40.0,
            y: 30.0,
            width: 1280.0,
            height: 820.0,
            mode: WindowMode::Maximized,
            display: None,
        }),
    }
}

#[test]
fn save_then_load_returns_the_same_session_and_peek_sees_the_window() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        assert_eq!(ok(b.service.load_session(&o()).await), None);
        let s = saved();
        ok(b.service.save_session(&s, None, &o()).await);
        assert_eq!(ok(b.service.load_session(&o()).await), Some(s.clone()));
        let mut options = gitaverse_host::CoreOptions::new(Arc::clone(&spawn));
        options.app_data_dir = Some(b.rc.app_data_dir.clone());
        let (geometry, layout) = peek_session_window(&options).await.unwrap();
        assert_eq!(geometry, s.window);
        assert_eq!(layout.theme, ThemeKind::Light);
        assert!(!layout.left_open);
        b.dispose().await;
    });
}

#[test]
fn a_hand_written_v1_tabs_file_loads_as_repository_tabs() {
    let iso = IsolatedGitEnv::new();
    let app_data = temp_dir("ga-session-");
    let docs = app_data.join("state").join("appstate");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(
        docs.join("tabs.json"),
        serde_json::json!({ "version": 1, "doc": { "schemaVersion": 1, "items": [
            { "repoPath": "/home/ana/shop", "order": 0 },
            { "repoPath": "/home/ana/notes", "order": 1 }
        ] } })
        .to_string(),
    )
    .unwrap();
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |o| {
            o.app_data_dir = Some(app_data.clone());
        })
        .await;
        let service = RepoService::new(rc.core.client.clone());
        let s = ok(service.load_session(&o()).await).unwrap();
        let tabs: Vec<(SessionTabKind, Option<&str>)> =
            s.tabs.iter().map(|t| (t.kind, t.path.as_deref())).collect();
        assert_eq!(
            tabs,
            [
                (SessionTabKind::Repo, Some("/home/ana/shop")),
                (SessionTabKind::Repo, Some("/home/ana/notes"))
            ]
        );
        assert_eq!(s.active, None);
        assert!(docs.join("tabs.v1.bak.json").exists());
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&app_data);
    });
}

#[test]
fn a_tabs_file_from_a_newer_build_does_not_stop_the_window_from_being_saved() {
    let iso = IsolatedGitEnv::new();
    let app_data = temp_dir("ga-session-");
    let docs = app_data.join("state").join("appstate");
    std::fs::create_dir_all(&docs).unwrap();
    let newer = serde_json::json!({ "version": 1, "doc": { "schemaVersion": 99, "items": [] } })
        .to_string();
    std::fs::write(docs.join("tabs.json"), &newer).unwrap();
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |o| {
            o.app_data_dir = Some(app_data.clone());
        })
        .await;
        let service = RepoService::new(rc.core.client.clone());
        let s = saved();
        // The tabs are refused (the newer file is left alone); the window is still written.
        assert!(service.save_session(&s, None, &o()).await.is_err());
        assert_eq!(
            std::fs::read_to_string(docs.join("tabs.json")).unwrap(),
            newer
        );
        let mut options = gitaverse_host::CoreOptions::new(Arc::clone(&spawn));
        options.app_data_dir = Some(app_data.clone());
        let (geometry, layout) = peek_session_window(&options).await.unwrap();
        assert_eq!(geometry, s.window);
        assert_eq!(layout.theme, ThemeKind::Light);
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&app_data);
    });
}

/// "What's new" (F-148): the record is absent until written, then reads back through the core
/// and lies in `appstate/whats-new.json` with its hashes as hex.
#[test]
fn the_whats_new_record_is_written_and_read_back() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        assert_eq!(ok(b.service.whats_new_seen(&o()).await), None);
        let seen = gitaverse_ui_model::SeenNotes {
            build: "0.0.0+0123456789ab".to_owned(),
            recorded_at_ms: 1_700_000_000_000,
            entries: [(gitaverse_ui_model::EntryId(0xabc), 0x0123_4567_89ab_cdef)]
                .into_iter()
                .collect(),
            last_shown: vec![gitaverse_ui_model::EntryId(0xabc)],
        };
        ok(b.service.record_whats_new(&seen, &o()).await);
        assert_eq!(ok(b.service.whats_new_seen(&o()).await), Some(seen));
        let file =
            b.rc.app_data_dir
                .join("state")
                .join("appstate")
                .join("whats-new.json");
        let text = std::fs::read_to_string(file).unwrap();
        assert!(text.contains("\"0000000000000abc\""), "{text}");
        b.dispose().await;
    });
}

/// A "What's new" record written by a newer build is left alone, and reading it fails (so the
/// dialog shows nothing instead of treating it as a first update).
#[test]
fn a_whats_new_record_from_a_newer_build_cannot_be_read() {
    let iso = IsolatedGitEnv::new();
    let app_data = temp_dir("ga-whats-new-");
    let docs = app_data.join("state").join("appstate");
    std::fs::create_dir_all(&docs).unwrap();
    let newer = serde_json::json!({ "version": 1, "doc": { "schemaVersion": 7 } }).to_string();
    std::fs::write(docs.join("whats-new.json"), &newer).unwrap();
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |o| {
            o.app_data_dir = Some(app_data.clone());
        })
        .await;
        let service = RepoService::new(rc.core.client.clone());
        let e = service.whats_new_seen(&o()).await.unwrap_err();
        assert_eq!(e.code, "Unsupported");
        assert_eq!(
            std::fs::read_to_string(docs.join("whats-new.json")).unwrap(),
            newer
        );
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&app_data);
    });
}

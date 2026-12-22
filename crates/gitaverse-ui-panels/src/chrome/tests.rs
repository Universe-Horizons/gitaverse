use gitaverse_ui_model::demo::lane;
use gitaverse_ui_model::{HistoryEntry, Operation, RepoOperation, RepoSnapshot};

use super::*;
use crate::test_util::{Fixture, demo, shop, shop_snapshot};

fn operation(kind: OperationKind, current: Option<u32>, total: Option<u32>) -> RepoOperation {
    RepoOperation {
        kind,
        current,
        total,
        onto: None,
    }
}

fn in_progress(op: RepoOperation, conflicted: &[&str]) -> RepoSnapshot {
    RepoSnapshot {
        operation: op,
        conflicted: conflicted.iter().map(|p| (*p).to_owned()).collect(),
        ..shop_snapshot()
    }
}

#[test]
fn tabs_show_their_path_their_shortcut_and_a_close_label() {
    let s = demo();
    assert_eq!(tab_title(&s.tabs[0]), "~/code/gitaverse-demo");
    assert_eq!(tab_title(&s.tabs[1]), "linux");
    let mut tab = s.tabs[0].clone();
    tab.path = Some("/code/shop-login".to_owned());
    assert_eq!(
        worktree_tab_title(&tab, "shop"),
        "/code/shop-login\nworktree of shop"
    );
    assert_eq!(tab_key(0), "Ctrl 1");
    assert_eq!(tab_key(8), "Ctrl 9");
    assert_eq!(tab_key(9), "");
    assert_eq!(close_tab_label(&s.tabs[1]), "Close linux");
}

#[test]
fn undo_and_redo_name_the_last_entry_or_say_there_is_nothing() {
    let mut s = demo();
    assert_eq!(undo_title(&s), ("Nothing to undo".to_owned(), true));
    assert_eq!(redo_title(&s), ("Nothing to redo".to_owned(), true));
    s.hist.push(HistoryEntry {
        label: "stage lanes.ts".to_owned(),
        snap: None,
    });
    s.fut.push(HistoryEntry {
        label: "commit".to_owned(),
        snap: None,
    });
    assert_eq!(
        undo_title(&s),
        ("Undo: stage lanes.ts (Ctrl+Z)".to_owned(), false)
    );
    assert_eq!(
        redo_title(&s),
        ("Redo: commit (Ctrl+Shift+Z)".to_owned(), false)
    );
}

#[test]
fn pull_and_push_count_the_head_lane_against_its_upstream() {
    let mut s = demo();
    // `develop` is one ahead and one behind.
    assert_eq!(pull_count(&s), "↓1");
    assert_eq!(push_count(&s), "↑1");
    s.head = lane::MAIN;
    assert_eq!(pull_count(&s), "");
    assert_eq!(push_count(&s), "");
    s.head = 99;
    assert_eq!(pull_count(&s), "");
}

#[test]
fn the_pull_button_describes_the_default_mode() {
    assert_eq!(pull_title(PullMode::Ff), "Pull · fast-forward if possible");
    assert_eq!(pull_title(PullMode::FfOnly), "Pull · fast-forward only");
    assert_eq!(pull_title(PullMode::Rebase), "Pull · rebase with autostash");
    assert_eq!(
        PULL_MODES.map(|(m, label, _)| (m, label)),
        [
            (PullMode::Ff, "Fast-forward if possible"),
            (PullMode::FfOnly, "Fast-forward only"),
            (PullMode::Rebase, "Rebase"),
        ]
    );
}

#[test]
fn the_demo_status_bar_shows_the_lane_the_notes_and_the_theme() {
    let mut s = demo();
    let m = status_model(&s);
    assert_eq!(m.branch, "develop");
    assert_eq!(m.ahead_behind.as_deref(), Some("↑1 ↓1"));
    assert_eq!(m.operation, NO_OPERATION);
    assert!(!m.busy);
    assert_eq!(m.progress, None);
    assert_eq!(m.path, None);
    assert_eq!(m.last_fetch, None);
    assert_eq!(
        m.demo_notes,
        Some((
            format!("Auto-fetch every 5 min · last {}", s.last_fetch),
            "LFS · 3 objects"
        ))
    );
    assert_eq!(m.theme, "Dark");
    s.theme = ThemeKind::HighContrast;
    s.op = Some(Operation {
        label: "Fetching origin, upstream".to_owned(),
        pct: 40,
    });
    let m = status_model(&s);
    assert_eq!(m.theme, "High contrast");
    assert_eq!(
        m.progress,
        Some(OperationProgress {
            label: "Fetching origin, upstream".to_owned(),
            pct: Some(40),
            cancellable: true,
        })
    );
    s.op = Some(Operation {
        label: "Pushing".to_owned(),
        pct: -1,
    });
    assert_eq!(status_model(&s).progress.and_then(|p| p.pct), None);
}

#[test]
fn the_demo_rebase_is_busy_in_the_status_bar_and_shows_its_banner() {
    let f = Fixture::new(None);
    assert_eq!(banner_model(&f.state()), BannerModel::Hidden);
    f.store.rebase_onto(lane::CRLF, lane::MAIN);
    f.advance(1000);
    let s = f.state();
    let m = status_model(&s);
    assert_eq!(m.operation, "Rebase in progress");
    assert!(m.busy);
    assert_eq!(banner_model(&s), BannerModel::Demo { resolved: false });
    assert_eq!(
        demo_banner_detail(false),
        "Stopped at \"Handle mixed line endings in one file\" · 1 conflicted file: src/diff/eol.ts"
    );
    assert_eq!(
        demo_banner_detail(true),
        "All conflicts resolved — continue to finish"
    );
    assert_eq!(demo_continue_title(false), "Resolve all conflicts first");
    assert_eq!(demo_continue_title(true), "Continue rebase");
}

#[test]
fn the_demo_banner_needs_a_repository_tab() {
    let f = Fixture::new(None);
    f.store.rebase_onto(lane::CRLF, lane::MAIN);
    f.advance(1000);
    f.store.update(|s| {
        s.active = 1;
        true
    });
    assert_eq!(banner_model(&f.state()), BannerModel::Hidden);
}

#[test]
fn a_real_repository_shows_its_head_path_and_last_fetch() {
    let f = shop(None);
    let s = f.state();
    let m = status_model(&s);
    assert_eq!(m.branch, "main");
    // `main` tracks origin/main and is one ahead.
    assert_eq!(m.ahead_behind.as_deref(), Some("↑1 ↓0"));
    assert_eq!(m.path.as_deref(), Some("/home/ana/code/shop"));
    assert_eq!(m.demo_notes, None);
    assert_eq!(m.last_fetch, Some(format!("Last fetch · {}", s.last_fetch)));
    assert_eq!(m.operation, NO_OPERATION);
    assert_eq!(banner_model(&s), BannerModel::Hidden);
}

#[test]
fn degraded_live_updates_of_the_active_repository_show_a_note() {
    let f = shop(None);
    assert_eq!(status_model(&f.state()).live_note, None);
    let repo_id = f.state().active_tab().unwrap().repo_id.clone().unwrap();
    f.store.update(|s| {
        s.degraded
            .insert(repo_id.clone(), vec!["worktreeWatchUnavailable".to_owned()]);
        true
    });
    let (text, tip) = status_model(&f.state()).live_note.unwrap();
    assert_eq!(text, "Live updates limited");
    assert!(tip.contains("every 5 s"), "{tip}");
    f.store.update(|s| {
        s.degraded.insert(
            repo_id.clone(),
            vec!["untrackedFilesOverThreshold".to_owned()],
        );
        true
    });
    let m = status_model(&f.state());
    assert_eq!(m.live_note.map(|n| n.0), Some("Untracked files hidden"));
    // Another repository's state is not the active tab's.
    f.store.update(|s| {
        s.degraded.clear();
        s.degraded
            .insert("other".to_owned(), vec!["watchUnavailable".to_owned()]);
        true
    });
    assert_eq!(status_model(&f.state()).live_note, None);
}

#[test]
fn real_operations_are_not_cancellable_from_the_status_bar() {
    let f = shop(None);
    f.store.update(|s| {
        s.op = Some(Operation {
            label: "Fetching".to_owned(),
            pct: 10,
        });
        true
    });
    assert_eq!(
        status_model(&f.state()).progress.map(|p| p.cancellable),
        Some(false)
    );
}

#[test]
fn a_real_merge_with_a_conflict_blocks_continue() {
    let f = shop(Some(in_progress(
        operation(OperationKind::Merge, None, None),
        &["src/cart.ts"],
    )));
    let s = f.state();
    let m = status_model(&s);
    assert_eq!(m.operation, "Merge in progress");
    assert!(m.busy);
    let BannerModel::Operation(op) = banner_model(&s) else {
        panic!("no operation banner");
    };
    assert_eq!(op.verb(), "Merging");
    assert_eq!(op.head_name, "main");
    assert_eq!(op.step, "");
    assert!(!op.ready());
    assert!(op.is_merge());
    assert!(!op.can_skip());
    assert_eq!(
        op.detail(),
        "1 conflicted file: resolve in your editor, then stage it"
    );
    assert_eq!(op.continue_title(), CONTINUE_BLOCKED);
}

#[test]
fn a_real_rebase_shows_its_step_and_offers_skip() {
    let f = shop(Some(in_progress(
        operation(OperationKind::Rebase, Some(2), Some(5)),
        &["a.ts", "b.ts"],
    )));
    let BannerModel::Operation(op) = banner_model(&f.state()) else {
        panic!("no operation banner");
    };
    assert_eq!(op.verb(), "Rebasing");
    assert_eq!(op.step, " — 2 of 5");
    assert!(op.can_skip());
    assert!(!op.is_merge());
    assert_eq!(
        op.detail(),
        "2 conflicted files: resolve in your editor, then stage them"
    );
    let f = shop(Some(in_progress(
        operation(OperationKind::CherryPick, None, Some(3)),
        &[],
    )));
    let BannerModel::Operation(op) = banner_model(&f.state()) else {
        panic!("no operation banner");
    };
    assert!(op.ready());
    assert_eq!(op.step, "");
    assert_eq!(op.detail(), "No conflicts left — continue to finish");
    assert_eq!(op.continue_title(), "Continue");
    assert!(op.can_skip());
}

#[test]
fn every_operation_has_its_texts() {
    for (kind, text, verb) in [
        (OperationKind::Merge, "Merge in progress", "Merging"),
        (OperationKind::Rebase, "Rebase in progress", "Rebasing"),
        (
            OperationKind::CherryPick,
            "Cherry-pick in progress",
            "Cherry-picking",
        ),
        (OperationKind::Revert, "Revert in progress", "Reverting"),
        (OperationKind::Bisect, "Bisect in progress", "Bisecting"),
        (OperationKind::None, NO_OPERATION, ""),
    ] {
        assert_eq!(operation_text(kind), text);
        assert_eq!(operation_verb(kind), verb);
    }
    assert_eq!(theme_label(ThemeKind::Light), "Light");
}

// ------------------------------------------------------------------ profile button

/// A fictional profile (never a real identity).
fn profile_view(name: Option<&str>, email: Option<&str>) -> gitaverse_ui_model::ProfileView {
    gitaverse_ui_model::ProfileView {
        id: "default".to_owned(),
        display_name: "Alex Example".to_owned(),
        initials: "AE".to_owned(),
        color: "#3fb950".to_owned(),
        identity: gitaverse_ui_model::GitIdentity {
            name: name.map(str::to_owned),
            email: email.map(str::to_owned),
            signing_key: None,
        },
        gitconfig_sync: true,
        global: gitaverse_ui_model::GitIdentity::default(),
        ..gitaverse_ui_model::ProfileView::default()
    }
}

fn profile_outputs(s: &AppState) -> Vec<String> {
    vec![
        profile_name(s),
        profile_initials(s),
        profile_label(s),
        profile_title(s).to_owned(),
    ]
}

#[test]
fn without_a_profile_the_button_says_profile() {
    let s = demo();
    assert_eq!(profile_name(&s), "Profile");
    assert_eq!(profile_initials(&s), "?");
    assert_eq!(profile_label(&s), "Profile, edit profile");
    assert_eq!(profile_title(&s), "Edit profile and git identity");
    assert!(!profile_incomplete(&s));
    let t = Theme::DARK;
    assert_eq!(profile_color(&s, &t), t.muted);
    for text in profile_outputs(&s) {
        assert!(!text.contains("Ana"), "{text}");
    }
}

#[test]
fn the_button_shows_the_active_profile() {
    let mut s = demo();
    s.profile.view = Some(profile_view(Some("Alex Example"), Some("alex@example.com")));
    assert_eq!(profile_name(&s), "Alex Example");
    assert_eq!(profile_initials(&s), "AE");
    assert_eq!(profile_label(&s), "Alex Example, edit profile");
    assert_eq!(profile_title(&s), "Edit profile and git identity");
    let t = Theme::DARK;
    assert_eq!(profile_color(&s, &t), css_color("#3fb950", &t).unwrap());
    for text in profile_outputs(&s) {
        assert!(!text.contains("Ana"), "{text}");
    }
}

#[test]
fn a_missing_git_name_or_email_is_flagged() {
    let mut s = demo();
    s.profile.view = Some(profile_view(Some("Alex Example"), None));
    assert!(profile_incomplete(&s));
    assert_eq!(
        profile_label(&s),
        "Alex Example, git name and email not set, edit profile"
    );
    assert_eq!(profile_title(&s), "Set your git name and email");
    s.profile.view = Some(profile_view(None, Some("alex@example.com")));
    assert!(profile_incomplete(&s));
}

#[test]
fn an_unreadable_profile_colour_falls_back_to_muted() {
    let mut s = demo();
    let mut view = profile_view(Some("Alex Example"), Some("alex@example.com"));
    view.color = "not a colour".to_owned();
    s.profile.view = Some(view);
    let t = Theme::LIGHT;
    assert_eq!(profile_color(&s, &t), t.muted);
}

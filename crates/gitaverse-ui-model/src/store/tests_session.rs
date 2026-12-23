//! Reopening where you left off in the store (Rust addition, F-020): restoring every tab kind,
//! folders that are gone or changed kind, command-line folders, the throttled save, and what a
//! restore writes back.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, RepoSnapshot};
use crate::demo::DEMO_NOW;
use crate::init::FolderSummary;
use crate::panels::Panel;
use crate::session::{
    ImaginationTabState, RepoTabState, SessionLayout, SessionOptions, SessionState, SessionTab,
    SessionTabKind, WindowGeometry, WindowMode,
};
use crate::state::{
    AppState, Board, FileArea, FileSource, SelectedFile, Selection, TabKind, ThemeKind, Toast,
};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, FakeState, ManualExecutor, bridge_error, oid, snapshot};
use crate::types::FileStatus;
use crate::worktrees::Worktree;

const SHOP: &str = "/home/ana/code/shop";
const NOTES: &str = "/home/ana/code/notes";
const ART: &str = "/home/ana/art";
const GONE: &str = "/home/ana/old";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn snap_of(path: &str, repo_id: &str) -> RepoSnapshot {
    RepoSnapshot {
        path: path.to_owned(),
        repo_id: repo_id.to_owned(),
        name: crate::state::folder_name(path).to_owned(),
        ..snapshot()
    }
}

fn summary(has_git: bool, home: bool) -> FolderSummary {
    FolderSummary {
        files: 2,
        has_git,
        home,
        ..FolderSummary::default()
    }
}

fn tab(kind: SessionTabKind, path: Option<&str>) -> SessionTab {
    SessionTab::new(kind, path)
}

fn session(tabs: Vec<SessionTab>, active: usize) -> SessionState {
    SessionState {
        tabs,
        active: Some(active),
        layout: SessionLayout::default(),
        window: None,
    }
}

/// A store over a bridge holding `saved` (and set up by `f`), not started.
fn build(saved: Option<SessionState>, f: impl FnOnce(&mut FakeState)) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.session = saved;
        b.open_by_path
            .insert(SHOP.to_owned(), Ok(snap_of(SHOP, "r1")));
        b.open_by_path
            .insert(NOTES.to_owned(), Ok(snap_of(NOTES, "r2")));
        b.open_by_path.insert(
            ART.to_owned(),
            Err(bridge_error("NotARepository", "Not a git repository")),
        );
        b.open_by_path.insert(
            GONE.to_owned(),
            Err(bridge_error("NotFound", "Path not found")),
        );
        b.init
            .summaries
            .insert(ART.to_owned(), Ok(summary(false, false)));
        b.init.summaries.insert(
            GONE.to_owned(),
            Err(bridge_error("NotFound", "Path not found")),
        );
        f(&mut b);
    }
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

/// [`build`], started and settled.
fn world(saved: Option<SessionState>, f: impl FnOnce(&mut FakeState)) -> World {
    let w = build(saved, f);
    w.ex.run(w.store.start());
    w.ex.settle();
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn names(&self) -> Vec<String> {
        self.st().tabs.iter().map(|t| t.name.clone()).collect()
    }

    fn kinds(&self) -> Vec<TabKind> {
        self.st().tabs.iter().map(|t| t.kind).collect()
    }

    fn saves(&self) -> usize {
        self.bridge.lock().session_saves.len()
    }

    fn advance(&self, ms: u64) {
        self.clock.advance_ms(ms);
        self.ex.settle();
    }

    fn warnings(&self) -> Vec<Toast> {
        self.st()
            .toasts
            .iter()
            .filter(|t| t.icon.as_deref() == Some("warning"))
            .cloned()
            .collect()
    }
}

#[test]
fn restores_tabs_of_every_kind_in_order_with_the_active_tab() {
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Imagination, Some(SHOP)),
                tab(SessionTabKind::Folder, Some(ART)),
                tab(SessionTabKind::Start, None),
                tab(SessionTabKind::Demo, None),
            ],
            2,
        )),
        |_| {},
    );
    let s = w.st();
    assert_eq!(
        w.kinds(),
        [
            TabKind::Repo,
            TabKind::Imagination,
            TabKind::Folder,
            TabKind::Start,
            TabKind::Repo
        ]
    );
    assert_eq!(
        w.names(),
        [
            "shop",
            "shop · Imagination",
            "art",
            "New tab",
            "gitaverse-demo"
        ]
    );
    let ids: Vec<&str> = s.tabs.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids[0], "repo:r1");
    assert_eq!(ids[1], "imagination:/home/ana/code/shop");
    assert_eq!(ids[2], "folder:/home/ana/art");
    assert!(ids[3].starts_with("start:"));
    assert_eq!(ids[4], "demo");
    assert_eq!(s.active, 2);
    assert!(s.no_git.contains(ART));
    assert!(!s.no_git.contains(SHOP));
    assert!(s.folder_homes.contains_key(ART));
    // A restored folder is not remembered again, and nothing was asked.
    assert!(w.bridge.lock().init.remembered.is_empty());
    assert!(s.confirm.is_none());
    assert!(w.warnings().is_empty());
    assert!(!w.store.session_restoring());
}

#[test]
fn the_tab_strip_is_complete_before_the_repositories_load() {
    let w = build(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Imagination, Some(SHOP)),
                tab(SessionTabKind::Repo, Some(NOTES)),
            ],
            2,
        )),
        |b| b.hold = true,
    );
    w.store.spawn(w.store.start());
    w.ex.settle();
    assert_eq!(w.kinds(), [TabKind::Loading; 3]);
    assert_eq!(w.names(), ["shop", "shop · Imagination", "notes"]);
    assert_eq!(w.st().active, 2);
    assert!(w.store.session_restoring());
    // The active tab's folder opens first.
    assert_eq!(w.bridge.lock().opened, [NOTES.to_owned()]);
    w.bridge.release(0);
    w.ex.settle();
    assert_eq!(w.st().tabs[2].kind, TabKind::Repo);
    assert_eq!(w.st().active, 2);
    w.bridge.release(1);
    w.ex.settle();
    assert_eq!(
        w.kinds(),
        [TabKind::Repo, TabKind::Imagination, TabKind::Repo]
    );
    assert_eq!(w.st().active, 2);
    assert!(!w.store.session_restoring());
}

#[test]
fn a_missing_folder_is_skipped_and_one_notice_names_every_missing_tab() {
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Repo, Some(GONE)),
                tab(SessionTabKind::Imagination, Some(GONE)),
                tab(SessionTabKind::Folder, Some(ART)),
            ],
            1,
        )),
        |_| {},
    );
    assert_eq!(w.names(), ["shop", "art"]);
    // The active tab was the missing one: the next tab is active.
    assert_eq!(w.st().active_tab().unwrap().name, "art");
    let warnings = w.warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        warnings[0].msg,
        "2 tabs were not reopened: old and old · Imagination. Their folders no longer exist."
    );
}

#[test]
fn a_saved_repository_that_lost_its_git_opens_as_a_folder_tab_without_asking() {
    let home = "/home/ana";
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Repo, Some(home)),
            ],
            0,
        )),
        |b| {
            b.open_by_path.insert(
                SHOP.to_owned(),
                Err(bridge_error("NotARepository", "Not a git repository")),
            );
            b.open_by_path.insert(
                home.to_owned(),
                Err(bridge_error("NotARepository", "Not a git repository")),
            );
            b.init
                .summaries
                .insert(SHOP.to_owned(), Ok(summary(false, false)));
            b.init
                .summaries
                .insert(home.to_owned(), Ok(summary(false, true)));
        },
    );
    assert_eq!(w.kinds(), [TabKind::Folder, TabKind::Folder]);
    assert_eq!(w.names(), ["shop", "ana"]);
    assert!(w.st().confirm.is_none());
    assert!(w.st().no_git.contains(SHOP));
    assert!(w.st().no_git.contains(home));
}

#[test]
fn a_saved_folder_that_became_a_repository_opens_as_a_repository_tab() {
    let w = world(
        Some(session(vec![tab(SessionTabKind::Folder, Some(NOTES))], 0)),
        |_| {},
    );
    assert_eq!(w.kinds(), [TabKind::Repo]);
    assert_eq!(w.st().tabs[0].repo_id.as_deref(), Some("r2"));
    assert!(!w.st().no_git.contains(NOTES));
}

#[test]
fn an_imagination_tab_without_its_repository_tab_learns_whether_the_folder_has_git() {
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Imagination, Some(ART)),
                tab(SessionTabKind::Imagination, Some(SHOP)),
            ],
            0,
        )),
        |b| {
            b.init
                .summaries
                .insert(SHOP.to_owned(), Ok(summary(true, false)));
        },
    );
    assert_eq!(w.kinds(), [TabKind::Imagination, TabKind::Imagination]);
    assert_eq!(w.names(), ["art · Imagination", "shop · Imagination"]);
    assert!(w.st().no_git.contains(ART));
    assert!(!w.st().no_git.contains(SHOP));
    // Nothing was opened as a repository.
    assert!(w.bridge.lock().opened.is_empty());
}

fn repo_view(selection: Option<String>, file: Option<SelectedFile>) -> RepoTabState {
    RepoTabState {
        selection,
        file,
        board: Board::Ledger,
        summary: "Fix the cart".to_owned(),
        description: "Totals were off".to_owned(),
        amend: true,
        search: "cart".to_owned(),
    }
}

#[test]
fn the_saved_selection_file_board_and_draft_come_back() {
    let commit_file = SelectedFile {
        p: "src/cart.ts".to_owned(),
        s: FileStatus::Added,
        src: FileSource::Commit,
        area: None,
    };
    let wip_file = SelectedFile {
        p: "README.md".to_owned(),
        s: FileStatus::Modified,
        src: FileSource::Wip,
        area: Some(FileArea::Staged),
    };
    let mut shop = tab(SessionTabKind::Repo, Some(SHOP));
    shop.repo = Some(repo_view(Some(oid(2)), Some(commit_file)));
    let mut notes = tab(SessionTabKind::Repo, Some(NOTES));
    notes.repo = Some(repo_view(None, Some(wip_file.clone())));
    let w = world(Some(session(vec![shop, notes], 0)), |_| {});
    let s = w.st();
    assert_eq!(s.sel, Selection::Commit(oid(2)));
    let f = s.sel_file.clone().unwrap();
    assert_eq!((f.p.as_str(), f.src), ("src/cart.ts", FileSource::Commit));
    // The details gave the file's real status.
    assert_eq!(f.s, FileStatus::Modified);
    assert_eq!(s.analysis.board, Board::Ledger);
    assert_eq!(s.summary, "Fix the cart");
    assert_eq!(s.desc, "Totals were off");
    assert!(s.amend);
    assert_eq!(s.search, "cart");
    assert!(
        w.bridge
            .lock()
            .details_calls
            .contains(&("r1".to_owned(), oid(2)))
    );
    // The background tab keeps its view and loads its diff when first shown.
    let diffs = w.bridge.lock().diff_calls.len();
    w.store.activate_tab(1);
    w.ex.settle();
    let s = w.st();
    assert_eq!(s.sel, Selection::Wip);
    assert_eq!(s.sel_file, Some(wip_file));
    assert_eq!(s.summary, "Fix the cart");
    assert!(w.bridge.lock().diff_calls.len() > diffs);
    // The capture gives back what was restored.
    let captured = w.store.capture_session();
    assert_eq!(
        captured.tabs[0].repo.as_ref().unwrap().selection,
        Some(oid(2))
    );
    assert_eq!(captured.active, Some(1));
}

#[test]
fn a_commit_that_is_gone_selects_the_working_changes() {
    let mut shop = tab(SessionTabKind::Repo, Some(SHOP));
    shop.repo = Some(repo_view(Some(oid(99)), None));
    let w = world(Some(session(vec![shop], 0)), |_| {});
    let s = w.st();
    assert_eq!(s.sel, Selection::Wip);
    // The first working-copy file, as a refresh would.
    assert_eq!(s.sel_file.as_ref().unwrap().p, "src/cart.ts");
    assert_eq!(s.summary, "Fix the cart");
}

#[test]
fn a_launch_path_opens_in_addition_and_becomes_active() {
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Folder, Some(ART)),
            ],
            0,
        )),
        |b| b.launch = vec![NOTES.to_owned()],
    );
    assert_eq!(w.names(), ["shop", "art", "notes"]);
    assert_eq!(w.st().active, 2);
    // The active saved tab first, then the command line, then the rest.
    assert_eq!(
        w.bridge.lock().opened,
        [SHOP.to_owned(), NOTES.to_owned(), ART.to_owned()]
    );
}

#[test]
fn a_launch_path_of_a_restored_tab_activates_it_instead_of_a_duplicate() {
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Repo, Some(NOTES)),
            ],
            0,
        )),
        |b| b.launch = vec![SHOP.to_owned()],
    );
    assert_eq!(w.names(), ["shop", "notes"]);
    assert_eq!(w.st().active, 0);
    // While its placeholder still loads.
    let w = build(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Repo, Some(NOTES)),
            ],
            0,
        )),
        |b| {
            b.launch = vec![NOTES.to_owned()];
            b.hold = true;
        },
    );
    w.store.spawn(w.store.start());
    w.ex.settle();
    w.bridge.release(0);
    w.ex.settle();
    // The launch path matched the loading `notes` tab: it is active, nothing was opened twice.
    assert_eq!(w.st().active, 1);
    assert_eq!(w.st().tabs[1].kind, TabKind::Loading);
    w.bridge.release(1);
    w.ex.settle();
    assert_eq!(w.names(), ["shop", "notes"]);
    assert_eq!(w.kinds(), [TabKind::Repo, TabKind::Repo]);
    assert_eq!(w.st().active, 1);
    assert_eq!(w.bridge.lock().opened, [SHOP.to_owned(), NOTES.to_owned()]);
}

#[test]
fn closing_a_tab_while_it_restores_drops_its_late_result() {
    let w = build(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Repo, Some(NOTES)),
            ],
            0,
        )),
        |b| b.hold = true,
    );
    w.store.spawn(w.store.start());
    w.ex.settle();
    w.store.close_tab(0);
    w.bridge.release(0);
    w.ex.settle();
    assert!(w.bridge.lock().closed.contains(&"r1".to_owned()));
    w.bridge.release(1);
    w.ex.settle();
    assert_eq!(w.names(), ["notes"]);
}

#[test]
fn nothing_is_saved_while_restoring() {
    let w = build(
        Some(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0)),
        |b| b.hold = true,
    );
    w.store.spawn(w.store.start());
    w.ex.settle();
    w.store.cycle_theme();
    w.ex.run(w.store.flush_session());
    w.advance(1000);
    assert_eq!(w.saves(), 0);
}

/// The session a restore of `saved` captures once it settled: restoring it again changes
/// nothing.
fn steady(saved: SessionState) -> SessionState {
    world(Some(saved), |_| {}).store.capture_session()
}

#[test]
fn a_restore_that_changes_nothing_writes_nothing() {
    let saved = steady(session(
        vec![
            tab(SessionTabKind::Repo, Some(SHOP)),
            tab(SessionTabKind::Folder, Some(ART)),
            tab(SessionTabKind::Imagination, Some(ART)),
            tab(SessionTabKind::Start, None),
        ],
        1,
    ));
    let w = world(Some(saved.clone()), |_| {});
    assert_eq!(w.store.capture_session(), saved);
    w.advance(2000);
    assert_eq!(w.saves(), 0);
}

#[test]
fn a_restored_tab_in_the_background_says_that_it_is_a_worktree() {
    let main = Worktree {
        path: "/home/ana/code/orchard".to_owned(),
        is_main: true,
        ..Worktree::default()
    };
    let own = Worktree {
        path: SHOP.to_owned(),
        is_current: true,
        ..Worktree::default()
    };
    let saved = session(
        vec![
            tab(SessionTabKind::Repo, Some(SHOP)),
            tab(SessionTabKind::Folder, Some(ART)),
        ],
        1,
    );
    let w = world(Some(saved), |b| {
        b.worktrees
            .lists
            .insert("r1".to_owned(), Ok(vec![main, own]));
    });
    assert_eq!(w.st().worktree_tab_of(0), Some("orchard"));
    // Its folders are counted only when it is shown.
    assert!(w.bridge.lock().worktrees.changes_calls.is_empty());
    w.store.activate_tab(0);
    w.ex.settle();
    assert_eq!(
        w.bridge.lock().worktrees.changes_calls,
        [["/home/ana/code/orchard"]]
    );
}

#[test]
fn a_launch_path_opened_while_restoring_is_saved_after_the_restore() {
    let saved = steady(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0));
    let w = world(Some(saved.clone()), |b| b.launch = vec![NOTES.to_owned()]);
    w.advance(499);
    assert_eq!(w.saves(), 0);
    w.advance(1);
    assert_eq!(w.saves(), 1);
    let (written, previous) = w.bridge.lock().session_saves[0].clone();
    let paths: Vec<Option<&str>> = written.tabs.iter().map(|t| t.path.as_deref()).collect();
    assert_eq!(paths, [Some(SHOP), Some(NOTES)]);
    assert_eq!(written.active, Some(1));
    // Compared with what was read.
    assert_eq!(previous, Some(saved));
    // A launch path that only switches to a restored tab is saved too.
    let saved = steady(session(
        vec![
            tab(SessionTabKind::Repo, Some(SHOP)),
            tab(SessionTabKind::Repo, Some(NOTES)),
        ],
        1,
    ));
    let w = world(Some(saved), |b| b.launch = vec![SHOP.to_owned()]);
    w.advance(500);
    assert_eq!(w.saves(), 1);
    assert_eq!(w.bridge.lock().session_saves[0].0.active, Some(0));
}

#[test]
fn a_tab_that_changed_kind_or_was_not_reopened_is_saved_after_the_restore() {
    let saved = steady(session(
        vec![
            tab(SessionTabKind::Folder, Some(ART)),
            tab(SessionTabKind::Folder, Some(GONE)),
        ],
        0,
    ));
    // The folder became a repository; the other folder is gone.
    let w = world(Some(saved), |b| {
        b.open_by_path
            .insert(ART.to_owned(), Ok(snap_of(ART, "r3")));
    });
    w.advance(500);
    assert_eq!(w.saves(), 1);
    let (written, _) = w.bridge.lock().session_saves[0].clone();
    assert_eq!(written.tabs.len(), 1);
    assert_eq!(written.tabs[0].kind, SessionTabKind::Repo);
    assert_eq!(written.tabs[0].path.as_deref(), Some(ART));
}

#[test]
fn closing_the_active_tab_onto_a_restored_background_tab_loads_its_view() {
    let w = world(
        Some(session(
            vec![
                tab(SessionTabKind::Repo, Some(SHOP)),
                tab(SessionTabKind::Folder, Some(ART)),
            ],
            1,
        )),
        |_| {},
    );
    let diffs = w.bridge.lock().diff_calls.len();
    let stats = w.bridge.lock().wip_stats_calls.len();
    w.store.close_tab(1);
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().name, "shop");
    assert!(w.bridge.lock().diff_calls.len() > diffs);
    assert!(w.bridge.lock().wip_stats_calls.len() > stats);
}

#[test]
fn a_restored_imagination_tab_closed_unseen_forgets_its_view() {
    let mut sketch = tab(SessionTabKind::Imagination, Some(ART));
    sketch.imagination = Some(ImaginationTabState {
        drawing: Some(".imagination/moon/drawing.json".to_owned()),
        page: 1,
        ..ImaginationTabState::default()
    });
    let w = world(
        Some(session(
            vec![tab(SessionTabKind::Folder, Some(ART)), sketch],
            0,
        )),
        |_| {},
    );
    let id = "imagination:/home/ana/art";
    assert!(w.store.tab_view(id).is_some());
    w.store.close_tab(1);
    assert_eq!(w.store.tab_view(id), None);
}

#[test]
fn changes_are_saved_after_half_a_second_once() {
    let w = world(
        Some(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0)),
        |_| {},
    );
    w.store.cycle_theme();
    w.store.toggle_amend();
    w.advance(499);
    assert_eq!(w.saves(), 0);
    w.advance(1);
    assert_eq!(w.saves(), 1);
    let (saved, previous) = w.bridge.lock().session_saves[0].clone();
    assert_eq!(saved.layout.theme, ThemeKind::Light);
    assert!(saved.tabs[0].repo.as_ref().unwrap().amend);
    // The previous session is what was restored.
    assert_eq!(previous.unwrap().layout.theme, ThemeKind::Dark);
    // Hovering changes nothing that is saved.
    w.store.update(|s| {
        s.hover_node = Some(oid(2));
        true
    });
    w.advance(1000);
    assert_eq!(w.saves(), 1);
    // Several changes in a row save once more.
    w.store.update(|s| {
        s.summary = "Draft".to_owned();
        true
    });
    w.store.update(|s| {
        s.summary = "Draft message".to_owned();
        true
    });
    w.advance(500);
    assert_eq!(w.saves(), 2);
    let (saved, _) = w.bridge.lock().session_saves[1].clone();
    assert_eq!(
        saved.tabs[0].repo.as_ref().unwrap().summary,
        "Draft message"
    );
}

#[test]
fn flush_saves_a_pending_change_at_once() {
    let w = world(
        Some(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0)),
        |_| {},
    );
    w.store.cycle_theme();
    w.ex.run(w.store.flush_session());
    assert_eq!(w.saves(), 1);
    // The armed timer was cancelled.
    w.advance(1000);
    assert_eq!(w.saves(), 1);
}

#[test]
fn flush_without_changes_saves_nothing() {
    let saved = steady(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0));
    let w = world(Some(saved), |_| {});
    w.ex.run(w.store.flush_session());
    assert_eq!(w.saves(), 0);
}

#[test]
fn the_window_geometry_and_imagination_views_are_saved_without_re_rendering() {
    let w = world(
        Some(session(
            vec![tab(SessionTabKind::Imagination, Some(ART))],
            0,
        )),
        |_| {},
    );
    let renders = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&renders);
    let _sub = w.store.subscribe(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let geometry = WindowGeometry {
        x: 10.0,
        y: 20.0,
        width: 1200.0,
        height: 800.0,
        mode: WindowMode::Maximized,
        display: Some("screen-1".to_owned()),
    };
    w.store.set_window_geometry(geometry.clone());
    let view = ImaginationTabState {
        drawing: Some(".imagination/moon/drawing.json".to_owned()),
        page: 2,
        zoom: Some(1.5),
        rotation: 0.25,
        pan: (4.0, -8.0),
    };
    w.store
        .note_tab_view("imagination:/home/ana/art", view.clone());
    assert_eq!(renders.load(std::sync::atomic::Ordering::SeqCst), 0);
    w.advance(500);
    assert_eq!(w.saves(), 1);
    let (saved, _) = w.bridge.lock().session_saves[0].clone();
    assert_eq!(saved.window, Some(geometry));
    assert_eq!(saved.tabs[0].imagination, Some(view.clone()));
    assert_eq!(w.store.tab_view("imagination:/home/ana/art"), Some(view));
}

#[test]
fn a_restored_imagination_view_is_handed_to_the_window() {
    let view = ImaginationTabState {
        drawing: Some(".imagination/moon/drawing.json".to_owned()),
        page: 1,
        zoom: None,
        rotation: 0.0,
        pan: (0.0, 0.0),
    };
    let mut sketch = tab(SessionTabKind::Imagination, Some(ART));
    sketch.imagination = Some(view.clone());
    let w = world(Some(session(vec![sketch], 0)), |_| {});
    assert_eq!(w.store.tab_view("imagination:/home/ana/art"), Some(view));
}

#[test]
fn a_preloaded_layout_wins_over_the_loaded_one() {
    let mut saved = session(vec![tab(SessionTabKind::Start, None)], 0);
    saved.layout.theme = ThemeKind::HighContrast;
    saved.layout.left_open = false;
    let w = build(Some(saved), |_| {});
    let preloaded = SessionLayout {
        theme: ThemeKind::Light,
        ..SessionLayout::default()
    };
    w.store.preload_layout(&preloaded);
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.st().theme, ThemeKind::Light);
    assert!(w.st().left_open);
    // Without a preload the loaded layout applies.
    let mut saved = session(vec![tab(SessionTabKind::Start, None)], 0);
    saved.layout.theme = ThemeKind::HighContrast;
    saved.layout.left_open = false;
    let w = world(Some(saved), |_| {});
    assert_eq!(w.st().theme, ThemeKind::HighContrast);
    assert!(!w.st().left_open);
}

#[test]
fn the_panels_come_back_as_they_were() {
    let w = world(
        Some(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0)),
        |_| {},
    );
    w.store.toggle_panel(Panel::Bottom);
    w.store.toggle_panel(Panel::Right);
    w.store.set_panel_size(Panel::Left, Some(312.0));
    w.store.set_panel_size(Panel::Right, Some(420.0));
    w.store.set_panel_size(Panel::Bottom, Some(260.0));
    w.advance(500);
    assert_eq!(w.saves(), 1);
    let (saved, _) = w.bridge.lock().session_saves[0].clone();
    let again = world(Some(saved), |_| {});
    let s = again.st();
    assert_eq!(
        (s.left_open, s.bottom_open, s.right_open),
        (true, false, false)
    );
    assert_eq!(s.panel_size(Panel::Left), Some(312.0));
    assert_eq!(s.panel_size(Panel::Right), Some(420.0));
    assert_eq!(s.panel_size(Panel::Bottom), Some(260.0));
    // Choosing the size it has saves nothing.
    again.store.set_panel_size(Panel::Left, Some(312.0));
    again.advance(500);
    assert_eq!(again.saves(), 0);
}

#[test]
fn a_disabled_session_neither_loads_nor_saves() {
    let w = build(
        Some(session(vec![tab(SessionTabKind::Repo, Some(SHOP))], 0)),
        |_| {},
    );
    w.store.set_session_options(SessionOptions {
        restore: false,
        save: false,
    });
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.kinds(), [TabKind::Start]);
    assert!(w.bridge.lock().tokens_of("load_session").is_empty());
    w.store.cycle_theme();
    w.advance(1000);
    w.ex.run(w.store.flush_session());
    assert_eq!(w.saves(), 0);
}

#[test]
fn the_demo_window_has_no_session() {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: None,
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    store.cycle_theme();
    clock.advance_ms(1000);
    ex.settle();
    assert_eq!(ex.run(store.flush_session()), Some(()));
    assert!(!store.session_restoring());
    assert_eq!(store.state().tabs[0].id, "demo");
}

#[test]
fn a_failed_load_starts_with_a_start_tab_and_saves_later_changes() {
    let w = world(None, |b| {
        b.session_load_error = Some(bridge_error("Unsupported", "written by a newer version"));
    });
    assert_eq!(w.kinds(), [TabKind::Start]);
    // Nothing was read, so the session is written once (a document the core refuses stays as
    // it is), then after each change.
    w.advance(1000);
    assert_eq!(w.saves(), 1);
    assert_eq!(w.bridge.lock().session_saves[0].1, None);
    w.store.cycle_theme();
    w.advance(500);
    assert_eq!(w.saves(), 2);
}

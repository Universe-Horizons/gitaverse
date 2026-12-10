//! The repositories below a folder tab's folder in the store (Rust addition, F-195): the scan
//! and its progress, the home folder and disk roots, the summaries, Stop, Scan deeper and Try
//! again, the filter, cursor and selection, opening one or many, the refresh rules, and the
//! entry's life with the folder tab (restored, closed, initialised).

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, RepoSnapshot};
use crate::demo::DEMO_NOW;
use crate::folder_repos::{
    ALL_OPEN_ALREADY, ASK_DISK, ASK_HOME, BARE_NO_WORKING_FOLDER, FolderRepo, FolderRepoKind,
    FolderRepos, FolderScan, ListMove, ScanStatus, SummaryState, header_text, open_button,
    row_aria, status_bar_suffix, visible_rows,
};
use crate::init::FolderSummary;
use crate::session::{SESSION_TABS_MAX, SessionLayout, SessionState, SessionTab, SessionTabKind};
use crate::state::{AppState, Tab, TabKind, Toast};
use crate::store::{AppStore, StoreDeps, ViewHooks, initial_state};
use crate::test_support::{FakeBridge, FakeState, ManualExecutor, bridge_error, snapshot};

const ART: &str = "/home/ana/art";
const SKETCHES: &str = "/home/ana/sketches";
const HOME: &str = "/home/ana";
const SHOP: &str = "/home/ana/code/shop";
const OLD: &str = "/home/ana/old";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

/// The path of the repository `rel` below [`ART`].
fn under(rel: &str) -> String {
    format!("{ART}/{rel}")
}

fn repo(rel: &str) -> FolderRepo {
    FolderRepo {
        path: under(rel),
        rel: rel.to_owned(),
        kind: FolderRepoKind::Repository,
        via_symlink: false,
        depth: 1,
    }
}

fn bare(rel: &str) -> FolderRepo {
    FolderRepo {
        kind: FolderRepoKind::Bare,
        ..repo(rel)
    }
}

fn scan_of(repos: Vec<FolderRepo>) -> FolderScan {
    FolderScan {
        root: ART.to_owned(),
        repos,
        ..FolderScan::default()
    }
}

/// `n` repositories `r000`, `r001`, ... below [`ART`].
fn many(n: usize) -> Vec<FolderRepo> {
    (0..n).map(|i| repo(&format!("r{i:03}"))).collect()
}

fn snap_of(path: &str, repo_id: &str) -> RepoSnapshot {
    RepoSnapshot {
        path: path.to_owned(),
        repo_id: repo_id.to_owned(),
        name: crate::state::folder_name(path).to_owned(),
        ..snapshot()
    }
}

/// Scripts `repos` as [`ART`]'s scan, the `i`-th opening as repository `rid<i>`.
fn script(b: &mut FakeState, repos: &[FolderRepo]) {
    for (i, r) in repos.iter().enumerate() {
        b.open_by_path
            .insert(r.path.clone(), Ok(snap_of(&r.path, &format!("rid{i}"))));
    }
    b.folder_repos
        .scans
        .insert(ART.to_owned(), Ok(scan_of(repos.to_vec())));
}

fn folder_summary(folders: usize, home: bool) -> FolderSummary {
    FolderSummary {
        files: 2,
        folders,
        home,
        ..FolderSummary::default()
    }
}

/// A store over a bridge holding `saved` (and set up by `f`), not started. Every folder that
/// has no scripted open is not a repository.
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
        b.open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
        b.open_by_path
            .insert(SHOP.to_owned(), Ok(snap_of(SHOP, "shop")));
        b.init
            .summaries
            .insert(ART.to_owned(), Ok(folder_summary(1, false)));
        b.init
            .summaries
            .insert(HOME.to_owned(), Ok(folder_summary(9, true)));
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

/// [`build`] without a saved session, started.
fn world(f: impl FnOnce(&mut FakeState)) -> World {
    let w = build(None, f);
    w.ex.run(w.store.start());
    w.ex.settle();
    w
}

/// [`world`] with [`ART`] open in a folder tab.
fn art(f: impl FnOnce(&mut FakeState)) -> World {
    let w = world(f);
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    w
}

fn session(tabs: Vec<SessionTab>, active: usize) -> SessionState {
    SessionState {
        tabs,
        active: Some(active),
        layout: SessionLayout::default(),
        window: None,
    }
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn repos(&self) -> FolderRepos {
        self.repos_of(ART)
    }

    fn repos_of(&self, path: &str) -> FolderRepos {
        self.st()
            .folder_repos
            .get(path)
            .cloned()
            .expect("the folder's repositories")
    }

    /// The header's open button, with the tabs open now.
    fn open_button(&self) -> (String, String) {
        open_button(&self.repos(), &self.st().open_repo_paths())
    }

    fn rels(&self) -> Vec<String> {
        self.repos()
            .rows
            .iter()
            .map(|r| r.repo.rel.clone())
            .collect()
    }

    fn scan_calls(&self) -> Vec<(String, String, u8)> {
        self.bridge.lock().folder_repos.scan_calls.clone()
    }

    fn summary_calls(&self) -> Vec<Vec<String>> {
        self.bridge.lock().folder_repos.summary_calls.clone()
    }

    fn scan_id(&self, path: &str) -> String {
        self.bridge.scan_id_of(path).expect("a scan")
    }

    fn toasts(&self) -> Vec<Toast> {
        self.st().toasts.clone()
    }

    fn last_toast(&self) -> Toast {
        self.toasts().last().cloned().expect("a toast")
    }

    fn names(&self) -> Vec<String> {
        self.st().tabs.iter().map(|t| t.name.clone()).collect()
    }

    fn header(&self) -> String {
        header_text(&self.repos(), ART).text
    }

    fn refresh(&self) {
        self.ex.run(self.store.refresh_folder_home());
        self.ex.settle();
    }

    fn palette(&self, label: &str) {
        let item = self
            .store
            .palette_items()
            .into_iter()
            .find(|i| i.label == label)
            .expect("the palette item");
        item.run.run();
        self.ex.settle();
    }
}

// ------------------------------------------------------------------ scanning

#[test]
fn opening_a_folder_scans_it_and_lists_what_it_finds() {
    let w = art(|b| script(b, &[repo("shop/api"), repo("notes")]));
    let calls = w.scan_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, ART);
    assert_eq!(calls[0].2, 0);
    let r = w.repos();
    assert_eq!(r.status, ScanStatus::Done);
    // In the order of their paths, not the scan's.
    assert_eq!(w.rels(), vec!["notes", "shop/api"]);
    assert_eq!(r.scanned_at_ms, Some(DEMO_NOW));
    assert_eq!(w.header(), "2 found");
    assert_eq!(status_bar_suffix(&r).as_deref(), Some("2 repositories"));
    assert_eq!(w.st().active_folder_repos(), Some(&r));
}

#[test]
fn progress_adds_rows_before_the_scan_ends_and_the_final_list_replaces_them() {
    let w = art(|b| {
        script(b, &[repo("a"), repo("b"), repo("c")]);
        b.folder_repos.hold_scans = true;
    });
    assert_eq!(w.repos().status, ScanStatus::Scanning { directories: 0 });
    assert_eq!(w.header(), "Looking for repositories…");
    let id = w.scan_id(ART);
    w.bridge
        .emit_folder_scan_progress(&id, 120, vec![repo("c")]);
    assert_eq!(w.rels(), vec!["c"]);
    assert_eq!(w.repos().status, ScanStatus::Scanning { directories: 120 });
    // An event without repositories still moves the count.
    w.bridge.emit_folder_scan_progress(&id, 250, Vec::new());
    assert_eq!(w.repos().status, ScanStatus::Scanning { directories: 250 });
    assert_eq!(w.header(), "Looking for repositories… 250 folders read");
    assert_eq!(w.rels(), vec!["c"]);
    w.bridge
        .emit_folder_scan_progress(&id, 300, vec![repo("a"), repo("c")]);
    // A row found later goes where its path puts it.
    assert_eq!(w.rels(), vec!["a", "c"]);
    // Nothing is read while the scan runs.
    assert!(w.summary_calls().is_empty());
    w.bridge.release_scan(0);
    w.ex.settle();
    assert_eq!(w.rels(), vec!["a", "b", "c"]);
    assert_eq!(w.repos().status, ScanStatus::Done);
    assert_eq!(
        w.summary_calls(),
        vec![vec![under("a"), under("b"), under("c")]]
    );
}

#[test]
fn a_stale_scans_events_and_answer_are_dropped() {
    let w = art(|b| {
        script(b, &[repo("old")]);
        b.folder_repos.hold_scans = true;
    });
    let first = w.scan_id(ART);
    w.bridge.lock().folder_repos.scans.insert(
        ART.to_owned(),
        Ok(scan_of(vec![repo("new"), repo("newer")])),
    );
    w.store.rescan_folder_repos();
    let second = w.scan_id(ART);
    assert_ne!(first, second);
    let tokens = w.bridge.lock().tokens_of("scan_folder_repos");
    assert!(tokens[0].is_cancelled());
    assert!(!tokens[1].is_cancelled());
    w.bridge
        .emit_folder_scan_progress(&first, 99, vec![repo("old")]);
    assert!(w.rels().is_empty());
    assert_eq!(w.repos().status, ScanStatus::Scanning { directories: 0 });
    w.bridge.release_scan(0);
    w.ex.settle();
    assert!(w.rels().is_empty());
    assert!(w.repos().scanning());
    w.bridge
        .emit_folder_scan_progress(&second, 5, vec![repo("newer")]);
    assert_eq!(w.rels(), vec!["newer"]);
    w.bridge.release_scan(1);
    w.ex.settle();
    assert_eq!(w.rels(), vec!["new", "newer"]);
    assert_eq!(w.repos().status, ScanStatus::Done);
}

#[test]
fn scanning_a_second_folder_does_not_cancel_the_first() {
    let w = art(|b| {
        script(b, &[repo("a")]);
        b.folder_repos.scans.insert(
            SKETCHES.to_owned(),
            Ok(FolderScan {
                root: SKETCHES.to_owned(),
                repos: vec![FolderRepo {
                    path: format!("{SKETCHES}/moon"),
                    rel: "moon".to_owned(),
                    ..FolderRepo::default()
                }],
                ..FolderScan::default()
            }),
        );
        b.folder_repos.hold_scans = true;
    });
    assert_eq!(w.ex.run(w.store.open_repository(SKETCHES)), Some(true));
    w.ex.settle();
    let tokens = w.bridge.lock().tokens_of("scan_folder_repos");
    assert_eq!(tokens.len(), 2);
    assert!(!tokens[0].is_cancelled());
    assert!(!tokens[1].is_cancelled());
    w.bridge.release_scan(0);
    w.bridge.release_scan(1);
    w.ex.settle();
    assert_eq!(w.rels(), vec!["a"]);
    assert_eq!(w.repos_of(SKETCHES).rows.len(), 1);
    assert_eq!(w.repos_of(SKETCHES).status, ScanStatus::Done);
}

#[test]
fn the_home_folder_is_not_scanned_until_asked() {
    let w = world(|_| {});
    assert_eq!(w.ex.run(w.store.open_repository(HOME)), Some(false));
    w.store.run_confirm();
    w.ex.settle();
    assert_eq!(w.st().active_folder(), Some(HOME));
    let r = w.repos_of(HOME);
    assert_eq!(r.status, ScanStatus::Ask);
    assert_eq!(header_text(&r, HOME).text, ASK_HOME);
    assert!(header_text(&r, HOME).ask);
    assert!(w.scan_calls().is_empty());
    // Showing it again does not scan it either.
    w.refresh();
    assert!(w.scan_calls().is_empty());
    w.palette("Scan for repositories");
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.scan_calls()[0].0, HOME);
    assert_eq!(w.repos_of(HOME).status, ScanStatus::Done);
}

#[test]
fn a_disk_root_is_not_scanned_until_asked() {
    let w = world(|_| {});
    assert_eq!(w.ex.run(w.store.open_repository("/")), Some(false));
    w.store.run_confirm();
    w.ex.settle();
    let r = w.repos_of("/");
    assert_eq!(r.status, ScanStatus::Ask);
    assert_eq!(header_text(&r, "/").text, ASK_DISK);
    assert!(w.scan_calls().is_empty());
    w.store.rescan_folder_repos();
    w.ex.settle();
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.scan_calls()[0].0, "/");
}

// ------------------------------------------------------------------ summaries

#[test]
fn summaries_load_sixteen_at_a_time_one_batch_after_the_other() {
    let w = art(|b| {
        script(b, &many(40));
        b.folder_repos.hold_summaries = true;
    });
    let calls = w.summary_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0],
        (0..16)
            .map(|i| under(&format!("r{i:03}")))
            .collect::<Vec<_>>()
    );
    let r = w.repos();
    assert!(
        r.rows[..16]
            .iter()
            .all(|row| row.summary == SummaryState::Loading)
    );
    assert!(
        r.rows[16..]
            .iter()
            .all(|row| row.summary == SummaryState::Pending)
    );
    w.bridge.release_summaries(0);
    w.ex.settle();
    assert_eq!(w.summary_calls().len(), 2);
    let r = w.repos();
    assert!(matches!(r.rows[0].summary, SummaryState::Ready(_)));
    assert_eq!(r.rows[16].summary, SummaryState::Loading);
    w.bridge.release_summaries(1);
    w.ex.settle();
    w.bridge.release_summaries(2);
    w.ex.settle();
    let calls = w.summary_calls();
    assert_eq!(
        calls.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![16, 16, 8]
    );
    assert!(
        w.repos()
            .rows
            .iter()
            .all(|row| matches!(row.summary, SummaryState::Ready(_)))
    );
}

#[test]
fn only_the_first_two_hundred_load_until_the_list_scrolls_and_bare_ones_never() {
    let mut repos = many(230);
    repos[3] = bare("r003");
    repos[210] = bare("r210");
    let w = art(|b| script(b, &repos));
    let asked: Vec<String> = w.summary_calls().concat();
    // The first 200 rows that are not bare: r000 to r200 without r003.
    assert_eq!(asked.len(), 200);
    assert_eq!(w.summary_calls().len(), 13);
    assert!(!asked.contains(&under("r003")));
    assert!(asked.contains(&under("r200")));
    assert!(!asked.contains(&under("r201")));
    let r = w.repos();
    assert_eq!(r.rows[201].summary, SummaryState::Pending);
    assert_eq!(r.rows[3].summary, SummaryState::Pending);
    // Scrolling to row 205 reads the rows up to it.
    w.store.note_folder_rows_shown(205);
    w.ex.settle();
    let more: Vec<String> = w.summary_calls()[13..].concat();
    assert_eq!(
        more,
        (201..=205)
            .map(|i| under(&format!("r{i:03}")))
            .collect::<Vec<_>>()
    );
    w.store.note_folder_rows_shown(1000);
    w.ex.settle();
    let all: Vec<String> = w.summary_calls().concat();
    assert_eq!(all.len(), 228);
    assert!(!all.contains(&under("r003")));
    assert!(!all.contains(&under("r210")));
    let r = w.repos();
    assert_eq!(r.rows[210].summary, SummaryState::Pending);
    assert!(
        r.rows
            .iter()
            .filter(|row| !row.is_bare())
            .all(|row| matches!(row.summary, SummaryState::Ready(_)))
    );
}

#[test]
fn a_filter_reads_the_rows_it_shows_beyond_the_first_two_hundred() {
    let w = art(|b| script(b, &many(260)));
    let asked: Vec<String> = w.summary_calls().concat();
    assert_eq!(
        asked,
        (0..200)
            .map(|i| under(&format!("r{i:03}")))
            .collect::<Vec<_>>()
    );
    // "r25" shows r025 (read already) and r250 to r259: a short list that never scrolls.
    w.store.set_folder_repo_filter("r25");
    w.ex.settle();
    let all: Vec<String> = w.summary_calls().concat();
    let wanted: Vec<String> = (250..260).map(|i| under(&format!("r{i:03}"))).collect();
    assert_eq!(all[200..].to_vec(), wanted);
    for p in &wanted {
        assert_eq!(all.iter().filter(|a| *a == p).count(), 1);
    }
    assert_eq!(all.iter().filter(|a| **a == under("r025")).count(), 1);
    let r = w.repos();
    for p in &wanted {
        let row = r.row(p).expect("the row");
        assert!(matches!(row.summary, SummaryState::Ready(_)), "{p}");
    }
}

#[test]
fn a_filter_typed_while_the_scan_runs_is_read_when_the_scan_ends() {
    let w = art(|b| {
        script(b, &many(260));
        b.folder_repos.hold_scans = true;
    });
    assert!(w.repos().scanning());
    w.store.set_folder_repo_filter("r25");
    w.ex.settle();
    assert!(w.summary_calls().is_empty());
    w.bridge.release_scan(0);
    w.ex.settle();
    assert_eq!(w.repos().status, ScanStatus::Done);
    let all: Vec<String> = w.summary_calls().concat();
    let mut wanted: Vec<String> = (0..200).map(|i| under(&format!("r{i:03}"))).collect();
    wanted.extend((250..260).map(|i| under(&format!("r{i:03}"))));
    assert_eq!(all, wanted);
    let r = w.repos();
    for i in visible_rows(&r) {
        assert!(matches!(r.rows[i].summary, SummaryState::Ready(_)));
    }
}

#[test]
fn a_failure_marks_only_its_row() {
    let w = art(|b| {
        script(b, &[repo("a"), repo("b"), repo("c")]);
        b.folder_repos
            .summaries
            .insert(under("b"), Err("Permission denied".to_owned()));
    });
    let r = w.repos();
    assert!(matches!(r.rows[0].summary, SummaryState::Ready(_)));
    assert_eq!(
        r.rows[1].summary,
        SummaryState::Failed("Permission denied".to_owned())
    );
    assert!(matches!(r.rows[2].summary, SummaryState::Ready(_)));
    assert_eq!(
        row_aria(&r.rows[1], false, false, DEMO_NOW),
        "b, could not be read: Permission denied"
    );
    // A whole batch that fails marks its rows with the reason.
    w.bridge.lock().folder_repos.summaries_error = Some(bridge_error("Io", "Disk error"));
    w.store.rescan_folder_repos();
    w.ex.settle();
    assert!(
        w.repos()
            .rows
            .iter()
            .all(|row| row.summary == SummaryState::Failed("Disk error".to_owned()))
    );
}

// ------------------------------------------------------------------ stop, deeper, try again

#[test]
fn stop_keeps_the_rows_found_and_says_so() {
    let w = art(|b| {
        script(b, &many(5));
        b.folder_repos.hold_scans = true;
    });
    let id = w.scan_id(ART);
    w.bridge
        .emit_folder_scan_progress(&id, 40, vec![repo("x"), repo("y")]);
    w.store.stop_folder_scan();
    w.ex.settle();
    let r = w.repos();
    assert_eq!(r.status, ScanStatus::Stopped);
    assert_eq!(w.rels(), vec!["x", "y"]);
    assert_eq!(w.header(), "2 found · scan stopped");
    assert!(w.bridge.lock().tokens_of("scan_folder_repos")[0].is_cancelled());
    // The rows found are read.
    assert_eq!(w.summary_calls(), vec![vec![under("x"), under("y")]]);
    // The stopped scan's late answer changes nothing.
    w.bridge.release_scan(0);
    w.ex.settle();
    assert_eq!(w.rels(), vec!["x", "y"]);
    assert_eq!(w.repos().status, ScanStatus::Stopped);
}

#[test]
fn scan_deeper_asks_for_one_more_step() {
    let w = art(|b| {
        let mut scan = scan_of(vec![repo("a")]);
        scan.depth_limited = true;
        b.folder_repos.scans.insert(ART.to_owned(), Ok(scan));
    });
    assert_eq!(w.header(), "1 found · searched 5 levels");
    assert!(header_text(&w.repos(), ART).scan_deeper);
    w.store.scan_folder_deeper();
    w.ex.settle();
    assert_eq!(w.repos().deeper, 1);
    assert_eq!(w.scan_calls().last().map(|c| c.2), Some(1));
    assert_eq!(w.header(), "1 found · searched 8 levels");
}

#[test]
fn a_failed_scan_says_why_and_try_again_scans_again() {
    let w = art(|b| {
        b.folder_repos
            .scans
            .insert(ART.to_owned(), Err(bridge_error("Io", "Permission denied")));
    });
    let r = w.repos();
    assert_eq!(r.status, ScanStatus::Failed("Permission denied".to_owned()));
    let h = header_text(&r, ART);
    assert_eq!(h.text, "Could not look for repositories: Permission denied");
    assert!(h.alert && h.try_again);
    w.bridge
        .lock()
        .folder_repos
        .scans
        .insert(ART.to_owned(), Ok(scan_of(vec![repo("a")])));
    w.store.rescan_folder_repos();
    w.ex.settle();
    assert_eq!(w.repos().status, ScanStatus::Done);
    assert_eq!(w.rels(), vec!["a"]);
}

#[test]
fn a_scan_the_backend_cancels_ends_as_stopped_with_its_rows() {
    // The backend answers Cancelled although the store never cancelled the scan.
    let w = art(|b| {
        b.folder_repos.scans.insert(
            ART.to_owned(),
            Err(bridge_error("Cancelled", "The operation was cancelled.")),
        );
        b.folder_repos.hold_scans = true;
    });
    let id = w.scan_id(ART);
    w.bridge.emit_folder_scan_progress(&id, 12, vec![repo("x")]);
    w.ex.settle();
    w.bridge.release_scan(0);
    w.ex.settle();
    assert!(!w.bridge.lock().tokens_of("scan_folder_repos")[0].is_cancelled());
    // Not left "Looking for repositories…" for ever: stopped, with the rows found.
    assert_eq!(w.repos().status, ScanStatus::Stopped);
    assert_eq!(w.rels(), vec!["x"]);
    assert_eq!(w.header(), "1 found · scan stopped");
    assert_eq!(w.summary_calls(), vec![vec![under("x")]]);
}

// ------------------------------------------------------------------ filter, cursor, selection

#[test]
fn the_filter_cursor_and_selection_work_on_the_visible_rows() {
    let w = art(|b| script(b, &many(12)));
    let path = |i: usize| under(&format!("r{i:03}"));
    w.store.move_folder_repo_cursor(ListMove::Home, 5);
    assert_eq!(w.repos().cursor, Some(path(0)));
    w.store.move_folder_repo_cursor(ListMove::PageDown, 5);
    assert_eq!(w.repos().cursor, Some(path(5)));
    w.store.move_folder_repo_cursor(ListMove::Down, 5);
    assert_eq!(w.repos().cursor, Some(path(6)));
    w.store.move_folder_repo_cursor(ListMove::PageUp, 5);
    assert_eq!(w.repos().cursor, Some(path(1)));
    w.store.move_folder_repo_cursor(ListMove::Up, 5);
    assert_eq!(w.repos().cursor, Some(path(0)));
    w.store.move_folder_repo_cursor(ListMove::End, 5);
    assert_eq!(w.repos().cursor, Some(path(11)));

    w.store.toggle_folder_repo(&path(2));
    w.store.toggle_folder_repo(&path(4));
    assert_eq!(w.open_button().0, "Open selected (2)");
    w.store.toggle_folder_repo(&path(4));
    assert_eq!(w.repos().selected.len(), 1);
    // A path that is not a row is not selected.
    w.store.toggle_folder_repo("/elsewhere");
    assert_eq!(w.repos().selected.len(), 1);

    w.store.set_folder_repo_filter("R01");
    assert_eq!(visible_rows(&w.repos()), vec![10, 11]);
    // r011 is visible: the cursor moves within the visible rows.
    w.store.move_folder_repo_cursor(ListMove::Down, 5);
    assert_eq!(w.repos().cursor, Some(path(11)));
    w.store.move_folder_repo_cursor(ListMove::Home, 5);
    assert_eq!(w.repos().cursor, Some(path(10)));
    w.store.select_all_folder_repos();
    assert_eq!(
        w.repos().selected.into_iter().collect::<Vec<_>>(),
        vec![path(10), path(11)]
    );
    // Escape.
    w.store.clear_folder_repo_selection();
    assert!(w.repos().selected.is_empty());
    assert_eq!(w.open_button().1, "Open all 2 repositories");
}

// ------------------------------------------------------------------ opening

#[test]
fn a_tab_shows_a_repository_when_it_is_a_repository_tab_or_a_placeholder_opening_one() {
    let tab = |id: &str, kind: TabKind, path: &str| Tab {
        id: id.to_owned(),
        name: crate::state::folder_name(path).to_owned(),
        kind,
        path: Some(path.to_owned()),
        repo_id: None,
    };
    let mut s = initial_state(true);
    s.tabs = vec![
        tab("repo:shop", TabKind::Repo, SHOP),
        // A bulk open's (or the session restore's) placeholder.
        tab("restore:repo:7", TabKind::Loading, &under("notes")),
        // An Imagination tab being restored for a folder: it shows no repository.
        tab("restore:imagination:8", TabKind::Loading, &under("sketch")),
        tab("folder:/home/ana/art", TabKind::Folder, ART),
    ];
    let open = s.open_repo_paths();
    assert_eq!(
        open.into_iter().collect::<Vec<_>>(),
        vec![under("notes"), SHOP.to_owned()]
    );
    assert!(s.repo_open(SHOP));
    assert!(s.repo_open(&under("notes")));
    assert!(!s.repo_open(&under("sketch")));
    assert!(!s.repo_open(ART));
}

#[test]
fn opening_one_repository_shows_it_in_a_new_tab() {
    let w = art(|b| script(b, &[repo("a"), bare("site.git")]));
    w.store.open_folder_repo(&under("a"));
    w.ex.settle();
    let s = w.st();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Repo);
    assert_eq!(tab.path.as_deref(), Some(under("a").as_str()));
    assert!(s.repo_open(&under("a")));
    // A bare repository only says why it cannot be shown.
    let tabs = s.tabs.len();
    w.store.open_folder_repo(&under("site.git"));
    w.ex.settle();
    assert_eq!(w.st().tabs.len(), tabs);
    assert_eq!(w.last_toast().msg, BARE_NO_WORKING_FOLDER);
}

#[test]
fn opening_many_adds_placeholders_keeps_the_folder_tab_and_opens_them_in_order() {
    let repos = vec![repo("a"), repo("b"), bare("c.git"), repo("d")];
    let w = art(|b| script(b, &repos));
    w.bridge.lock().hold = true;
    let opened_before = w.bridge.lock().opened.len();
    w.store.open_folder_repos();
    // The placeholders appear at once, after the folder tab, which stays active.
    assert_eq!(w.names(), vec!["art", "a", "b", "d"]);
    assert_eq!(
        w.st().tabs.iter().map(|t| t.kind).collect::<Vec<_>>(),
        vec![
            TabKind::Folder,
            TabKind::Loading,
            TabKind::Loading,
            TabKind::Loading
        ]
    );
    assert_eq!(w.st().active_folder(), Some(ART));
    w.ex.settle();
    // One folder at a time, in order.
    assert_eq!(w.bridge.lock().opened.len(), opened_before + 1);
    w.bridge.release(0);
    w.ex.settle();
    assert_eq!(w.bridge.lock().opened.len(), opened_before + 2);
    w.bridge.release(1);
    w.ex.settle();
    w.bridge.release(2);
    w.ex.settle();
    let opened = w.bridge.lock().opened.clone();
    assert_eq!(
        opened[opened_before..].to_vec(),
        vec![under("a"), under("b"), under("d")]
    );
    let s = w.st();
    assert_eq!(s.active_folder(), Some(ART));
    assert_eq!(
        s.tabs.iter().map(|t| t.kind).collect::<Vec<_>>(),
        vec![TabKind::Folder, TabKind::Repo, TabKind::Repo, TabKind::Repo]
    );
    let t = w.last_toast();
    assert_eq!(t.msg, "Opened 3 repositories");
    assert_eq!(t.fix, None);
    // The rows are marked open now.
    assert!(s.repo_open(&under("d")));
    // Opening them all again finds them open.
    w.store.open_folder_repos();
    assert_eq!(w.last_toast().msg, ALL_OPEN_ALREADY);
    assert_eq!(w.st().tabs.len(), 4);
}

#[test]
fn a_background_tab_filled_by_a_bulk_open_loads_its_view_when_first_shown() {
    let w = art(|b| script(b, &[repo("a")]));
    w.store.open_folder_repos();
    w.ex.settle();
    let diffs = w.bridge.lock().diff_calls.len();
    let stats = w.bridge.lock().wip_stats_calls.len();
    w.store.activate_tab(1);
    w.ex.settle();
    assert_eq!(
        w.st().active_tab().unwrap().repo_id.as_deref(),
        Some("rid0")
    );
    assert!(w.bridge.lock().diff_calls.len() > diffs);
    assert!(w.bridge.lock().wip_stats_calls.len() > stats);
}

#[test]
fn opening_the_selected_rows_opens_only_those() {
    let w = art(|b| script(b, &many(5)));
    w.store.toggle_folder_repo(&under("r003"));
    w.store.toggle_folder_repo(&under("r001"));
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.names(), vec!["art", "r001", "r003"]);
    assert_eq!(w.last_toast().msg, "Opened 2 repositories");
}

#[test]
fn the_rows_opened_are_unselected_when_the_bulk_open_ends() {
    let w = art(|b| {
        script(b, &many(4));
        b.open_by_path
            .insert(under("r002"), Err(bridge_error("Io", "Permission denied")));
    });
    for rel in ["r000", "r001", "r002"] {
        w.store.toggle_folder_repo(&under(rel));
    }
    assert_eq!(w.open_button().0, "Open selected (3)");
    w.bridge.lock().hold = true;
    w.store.open_folder_repos();
    w.ex.settle();
    // While it runs, the selection stays.
    assert_eq!(w.repos().selected.len(), 3);
    w.bridge.release(0);
    w.ex.settle();
    w.bridge.release(1);
    w.ex.settle();
    w.bridge.release(2);
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 2 repositories, 1 left out");
    // The one that failed stays selected, to try again.
    let selected: Vec<String> = w.repos().selected.into_iter().collect();
    assert_eq!(selected, vec![under("r002")]);
    assert_eq!(w.open_button().0, "Open selected (1)");
}

#[test]
fn opening_the_selected_rows_unselects_them_and_the_button_says_open_all_again() {
    let w = art(|b| script(b, &many(5)));
    for rel in ["r000", "r002", "r004"] {
        w.store.toggle_folder_repo(&under(rel));
    }
    assert_eq!(w.open_button().0, "Open selected (3)");
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 3 repositories");
    assert!(w.repos().selected.is_empty());
    assert_eq!(w.open_button().0, "Open all");

    // A row that has a tab cannot be ticked: only r001 is selected, and only it opens.
    w.store.toggle_folder_repo(&under("r000"));
    w.store.toggle_folder_repo(&under("r001"));
    assert_eq!(w.open_button().0, "Open selected (1)");
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 1 repository");
    assert!(w.repos().selected.is_empty());

    // Every visible row has a tab but r003: "Open all" opens it, then says none is left.
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 1 repository");
    w.store.open_folder_repos();
    assert_eq!(w.last_toast().msg, ALL_OPEN_ALREADY);
    assert!(w.repos().selected.is_empty());
}

#[test]
fn bare_rows_and_rows_a_tab_shows_are_never_ticked() {
    let mut repos = many(4);
    repos[1].kind = FolderRepoKind::Bare;
    let w = art(|b| script(b, &repos));
    // r002 opens in a tab.
    w.store.toggle_folder_repo(&under("r002"));
    w.store.open_folder_repos();
    w.ex.settle();
    assert!(w.st().open_repo_paths().contains(&under("r002")));

    // Space on a bare row or an open one does nothing.
    w.store.toggle_folder_repo(&under("r001"));
    w.store.toggle_folder_repo(&under("r002"));
    assert!(w.repos().selected.is_empty());
    assert_eq!(w.open_button().0, "Open all");
    // Ctrl+A leaves them out: the count is what opens.
    w.store.select_all_folder_repos();
    let selected: Vec<String> = w.repos().selected.into_iter().collect();
    assert_eq!(selected, vec![under("r000"), under("r003")]);
    assert_eq!(w.open_button().0, "Open selected (2)");

    // A ticked row that a tab shows since no longer counts, and Space unticks it.
    w.store.open_folder_repo(&under("r003"));
    w.ex.settle();
    w.store.activate_tab(0);
    w.ex.settle();
    assert!(w.repos().selected.contains(&under("r003")));
    assert_eq!(w.open_button().0, "Open selected (1)");
    w.store.toggle_folder_repo(&under("r003"));
    assert!(!w.repos().selected.contains(&under("r003")));
    w.store.toggle_folder_repo(&under("r003"));
    assert!(!w.repos().selected.contains(&under("r003")));
    // "Open selected" opens r000 alone.
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 1 repository");
    assert!(w.st().open_repo_paths().contains(&under("r000")));
}

#[test]
fn rows_left_out_by_the_tab_limit_stay_selected() {
    let w = art(|b| script(b, &many(4)));
    while w.st().tabs.len() < SESSION_TABS_MAX - 2 {
        w.store.new_tab();
    }
    w.ex.settle();
    w.store.activate_tab(0);
    w.ex.settle();
    w.store.select_all_folder_repos();
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 2 repositories, 2 left out");
    let selected: Vec<String> = w.repos().selected.into_iter().collect();
    assert_eq!(selected, vec![under("r002"), under("r003")]);
}

#[test]
fn tooltips_wait_while_a_menu_or_an_overlay_is_open() {
    let base = initial_state(true);
    assert!(!base.menu_or_overlay_open());
    let opened: [fn(&mut AppState); 5] = [
        |s| s.palette = true,
        |s| s.pull_menu = true,
        |s| s.modal = Some(crate::state::Modal::ForcePush),
        |s| {
            s.ctx = Some(crate::state::ContextMenu {
                x: 1.0,
                y: 2.0,
                id: None,
                lane: Some(0),
            });
        },
        |s| {
            s.drop = Some(crate::state::DropMenu {
                src: 0,
                dst: 1,
                x: 1.0,
                y: 2.0,
            });
        },
    ];
    for open in opened {
        let mut s = base.clone();
        open(&mut s);
        assert!(s.menu_or_overlay_open());
    }
}

#[test]
fn opening_more_than_eight_asks_first() {
    let w = art(|b| script(b, &many(9)));
    let tabs = w.st().tabs.len();
    w.palette("Open all repositories in this folder");
    let c = w.st().confirm.clone().expect("a confirmation");
    assert_eq!(c.title, "Open 9 repositories in tabs?");
    assert_eq!(c.label, "Open");
    assert!(!c.danger);
    assert_eq!(w.st().tabs.len(), tabs);
    w.store.run_confirm();
    w.ex.settle();
    assert_eq!(w.st().tabs.len(), tabs + 9);
    assert_eq!(w.last_toast().msg, "Opened 9 repositories");

    // Eight open without asking.
    let w = art(|b| script(b, &many(8)));
    w.store.open_folder_repos();
    assert_eq!(w.st().confirm, None);
    w.ex.settle();
    assert_eq!(w.last_toast().msg, "Opened 8 repositories");
}

#[test]
fn opening_many_stops_at_the_tab_limit() {
    let w = art(|b| script(b, &many(10)));
    while w.st().tabs.len() < SESSION_TABS_MAX - 5 {
        w.store.new_tab();
    }
    w.ex.settle();
    w.store.activate_tab(0);
    w.ex.settle();
    w.store.open_folder_repos();
    w.store.run_confirm();
    w.ex.settle();
    assert_eq!(w.st().tabs.len(), SESSION_TABS_MAX);
    let t = w.last_toast();
    assert_eq!(t.msg, "Opened 5 repositories, 5 left out");
    assert_eq!(
        t.fix.as_deref(),
        Some("5 more would go past the limit of 100 tabs.")
    );
    assert_eq!(w.st().active_folder(), Some(ART));
}

#[test]
fn failures_are_reported_in_one_toast() {
    let w = art(|b| {
        script(b, &[repo("a"), repo("gone"), repo("locked"), repo("d")]);
        b.open_by_path.insert(
            under("gone"),
            Err(bridge_error("NotARepository", "Not a git repository")),
        );
        b.open_by_path.insert(
            under("locked"),
            Err(bridge_error("Io", "Permission denied")),
        );
    });
    let before = w.toasts().len();
    let recents = w.bridge.lock().recents_calls;
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.toasts().len(), before + 1);
    let t = w.last_toast();
    assert_eq!(t.msg, "Opened 2 repositories, 2 left out");
    assert_eq!(
        t.fix.as_deref(),
        Some("Not opened: gone (not a git repository any more) and locked (Permission denied).")
    );
    assert_eq!(w.names(), vec!["art", "a", "d"]);
    // The recent list is loaded once, at the end.
    assert_eq!(w.bridge.lock().recents_calls, recents + 1);
}

#[test]
fn a_placeholder_closed_before_its_turn_is_not_opened() {
    let w = art(|b| script(b, &[repo("a"), repo("b"), repo("c")]));
    w.bridge.lock().hold = true;
    w.store.open_folder_repos();
    w.ex.settle();
    let i = w.names().iter().position(|n| n == "c").unwrap();
    w.store.close_tab(i);
    w.bridge.release(0);
    w.ex.settle();
    w.bridge.release(1);
    w.ex.settle();
    let opened = w.bridge.lock().opened.clone();
    assert!(!opened.contains(&under("c")));
    assert_eq!(w.names(), vec!["art", "a", "b"]);
    assert_eq!(w.last_toast().msg, "Opened 2 repositories");
}

#[test]
fn a_placeholder_closed_while_it_opens_closes_its_late_session() {
    let w = art(|b| script(b, &[repo("a")]));
    w.bridge.lock().hold = true;
    w.store.open_folder_repos();
    w.ex.settle();
    w.store.close_tab(1);
    w.bridge.release(0);
    w.ex.settle();
    assert_eq!(w.names(), vec!["art"]);
    assert_eq!(w.bridge.lock().closed, vec!["rid0".to_owned()]);
    assert_eq!(w.last_toast().msg, "No repositories were opened");
}

#[test]
fn a_bulk_open_leaves_a_running_restore_alone() {
    let saved = session(
        vec![
            SessionTab::new(SessionTabKind::Folder, Some(ART)),
            SessionTab::new(SessionTabKind::Repo, Some(SHOP)),
            SessionTab::new(SessionTabKind::Repo, Some(OLD)),
        ],
        0,
    );
    let w = build(Some(saved), |b| {
        script(b, &[repo("a"), repo("b")]);
        b.open_by_path
            .insert(under("b"), Err(bridge_error("NotFound", "Path not found")));
        b.open_by_path.insert(
            OLD.to_owned(),
            Err(bridge_error("NotFound", "Path not found")),
        );
        b.init.summaries.insert(
            OLD.to_owned(),
            Err(bridge_error("NotFound", "Path not found")),
        );
        b.hold = true;
    });
    w.store.spawn(w.store.start());
    w.ex.settle();
    assert!(w.store.session_restoring());
    // The active folder tab opens first and is scanned at once.
    w.bridge.release(0);
    w.ex.settle();
    assert_eq!(w.st().active_folder(), Some(ART));
    assert_eq!(w.rels(), vec!["a", "b"]);
    assert_eq!(w.bridge.lock().held.len(), 2);
    // The restore now waits on shop; a bulk open starts meanwhile.
    w.store.open_folder_repos();
    w.ex.settle();
    assert_eq!(w.names(), vec!["art", "shop", "old", "a", "b"]);
    assert_eq!(w.bridge.lock().held.len(), 3);
    w.bridge.release(2);
    w.ex.settle();
    w.bridge.release(3);
    w.ex.settle();
    let t = w.last_toast();
    assert_eq!(t.msg, "Opened 1 repository, 1 left out");
    assert_eq!(t.fix.as_deref(), Some("Not opened: b (folder not found)."));
    assert!(w.store.session_restoring());
    assert_eq!(w.names(), vec!["art", "shop", "old", "a"]);
    // The restore goes on with its own tabs, and its notice names only them.
    w.bridge.release(1);
    w.ex.settle();
    w.bridge.release(4);
    w.ex.settle();
    assert!(!w.store.session_restoring());
    assert_eq!(w.names(), vec!["art", "shop", "a"]);
    assert_eq!(w.st().active_folder(), Some(ART));
    assert_eq!(
        w.last_toast().msg,
        "1 tab was not reopened: old. Its folder no longer exists."
    );
}

#[test]
fn a_rows_menu_opens_a_terminal_and_copies_the_path() {
    let w = art(|b| script(b, &[repo("a")]));
    let copied = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&copied);
    let _hooks = w.store.register_view(ViewHooks {
        copy_text: Some(Arc::new(move |t: &str| {
            sink.lock().unwrap().push(t.to_owned());
        })),
        ..ViewHooks::default()
    });
    w.store.copy_folder_repo_path(&under("a"));
    assert_eq!(*copied.lock().unwrap(), vec![under("a")]);
    assert_eq!(w.last_toast().msg, format!("Copied {}", under("a")));
    w.store.open_folder_repo_terminal(&under("a"));
    w.ex.settle();
    assert_eq!(w.bridge.lock().terminals, vec![under("a")]);
}

#[test]
fn the_palette_offers_the_folder_commands_only_on_a_folder_tab() {
    let w = art(|b| script(b, &[repo("a")]));
    let labels = |w: &World| -> Vec<String> {
        w.store
            .palette_items()
            .into_iter()
            .map(|i| i.label)
            .collect()
    };
    assert!(labels(&w).contains(&"Scan for repositories".to_owned()));
    assert!(labels(&w).contains(&"Open all repositories in this folder".to_owned()));
    w.store.new_tab();
    assert!(!labels(&w).contains(&"Scan for repositories".to_owned()));
    assert!(!labels(&w).contains(&"Open all repositories in this folder".to_owned()));
}

// ------------------------------------------------------------------ refreshing

#[test]
fn showing_the_tab_again_reloads_after_five_seconds_and_rescans_after_a_minute() {
    let w = art(|b| script(b, &[repo("a"), repo("b")]));
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.summary_calls().len(), 1);
    w.clock.advance_ms(4_000);
    w.refresh();
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.summary_calls().len(), 1);
    w.clock.advance_ms(1_001);
    w.refresh();
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.summary_calls().len(), 2);
    w.clock.advance_ms(55_000);
    w.refresh();
    assert_eq!(w.scan_calls().len(), 2);
    assert_eq!(w.summary_calls().len(), 3);
    // The entry stays across refreshes.
    assert_eq!(w.rels(), vec!["a", "b"]);
    // A new top-level folder scans again at once.
    w.bridge
        .lock()
        .init
        .summaries
        .insert(ART.to_owned(), Ok(folder_summary(2, false)));
    w.refresh();
    assert_eq!(w.scan_calls().len(), 3);
    w.refresh();
    assert_eq!(w.scan_calls().len(), 3);
}

#[test]
fn a_stopped_scan_is_not_restarted_by_itself() {
    let w = art(|b| {
        script(b, &[repo("a")]);
        b.folder_repos.hold_scans = true;
    });
    w.store.stop_folder_scan();
    w.clock.advance_ms(120_000);
    w.refresh();
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.repos().status, ScanStatus::Stopped);
}

#[test]
fn a_change_of_an_open_repository_reloads_its_row() {
    let w = art(|b| script(b, &[repo("a"), repo("b")]));
    w.store.open_folder_repo(&under("a"));
    w.ex.settle();
    let calls = w.summary_calls().len();
    w.bridge.emit_changed("rid0");
    w.ex.settle();
    let after = w.summary_calls();
    assert_eq!(after.len(), calls + 1);
    assert_eq!(after.last(), Some(&vec![under("a")]));
    // A repository no tab shows reloads nothing.
    w.bridge.emit_changed("rid1");
    w.ex.settle();
    assert_eq!(w.summary_calls().len(), calls + 1);
}

// ------------------------------------------------------------------ the entry's life

#[test]
fn closing_the_folder_tab_forgets_its_repositories_and_cancels_the_scan() {
    let w = art(|b| {
        script(b, &[repo("a")]);
        b.folder_repos.hold_scans = true;
    });
    w.store.new_tab();
    w.store.close_tab(0);
    w.ex.settle();
    assert!(w.st().folder_repos.is_empty());
    assert!(w.bridge.lock().tokens_of("scan_folder_repos")[0].is_cancelled());
    // Its late answer is dropped.
    w.bridge.release_scan(0);
    w.ex.settle();
    assert!(w.st().folder_repos.is_empty());
}

#[test]
fn closing_the_last_tab_forgets_its_repositories() {
    let w = art(|b| script(b, &[repo("a")]));
    w.store.close_tab(0);
    assert!(w.st().folder_repos.is_empty());
}

#[test]
fn a_folder_that_became_a_repository_drops_its_repositories() {
    let w = art(|b| script(b, &[repo("a")]));
    {
        let mut b = w.bridge.lock();
        b.init.summaries.insert(
            ART.to_owned(),
            Ok(FolderSummary {
                has_git: true,
                ..folder_summary(1, false)
            }),
        );
        b.open_by_path
            .insert(ART.to_owned(), Ok(snap_of(ART, "art")));
    }
    w.refresh();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Repo);
    assert!(w.st().folder_repos.is_empty());
}

#[test]
fn a_restored_active_folder_tab_is_scanned_at_once() {
    let saved = session(vec![SessionTab::new(SessionTabKind::Folder, Some(ART))], 0);
    let w = build(Some(saved), |b| script(b, &[repo("a")]));
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.st().active_folder(), Some(ART));
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.rels(), vec!["a"]);
}

#[test]
fn a_restored_background_folder_tab_is_scanned_when_first_shown() {
    let saved = session(
        vec![
            SessionTab::new(SessionTabKind::Repo, Some(SHOP)),
            SessionTab::new(SessionTabKind::Folder, Some(ART)),
        ],
        0,
    );
    let w = build(Some(saved.clone()), |b| script(b, &[repo("a")]));
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.repos().status, ScanStatus::Idle);
    assert!(w.scan_calls().is_empty());
    w.store.activate_tab(1);
    w.ex.settle();
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.rels(), vec!["a"]);

    // Closing the active tab makes it the visible one: scanned then.
    let w = build(Some(saved), |b| script(b, &[repo("a")]));
    w.ex.run(w.store.start());
    w.ex.settle();
    assert!(w.scan_calls().is_empty());
    w.store.close_tab(0);
    w.ex.settle();
    assert_eq!(w.st().active_folder(), Some(ART));
    assert_eq!(w.scan_calls().len(), 1);
    assert_eq!(w.repos().status, ScanStatus::Done);
}

#[test]
fn a_restored_home_folder_waits_to_be_asked() {
    let saved = session(vec![SessionTab::new(SessionTabKind::Folder, Some(HOME))], 0);
    let w = build(Some(saved), |_| {});
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.st().active_folder(), Some(HOME));
    assert_eq!(w.repos_of(HOME).status, ScanStatus::Ask);
    assert!(w.scan_calls().is_empty());
    w.refresh();
    assert!(w.scan_calls().is_empty());
}

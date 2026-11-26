//! "What's new in Gitaverse" in the store (Rust addition, F-148): when it shows after an update,
//! how it waits for the restored tabs and for open dialogs, how closing records it, and the
//! palette entry.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, RecentRepository};
use crate::demo::DEMO_NOW;
use crate::init::FolderSummary;
use crate::session::{SessionLayout, SessionOptions, SessionState, SessionTab, SessionTabKind};
use crate::state::{AppState, Modal, TabKind};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, FakeState, ManualExecutor, bridge_error, snapshot};
use crate::whats_new::{
    BuildInfo, EntryId, ReleaseNotes, SeenNotes, ShowMe, WhatsNewMode, parse_release_notes, record,
};

const NOTES: &str = "# What's new in Gitaverse

## November 2026

### New: Open any folder, even without git
<!-- id: folders-without-git -->
A folder that is not a git repository opens in its own tab.

### New: Pages turn with the arrow keys
<!-- id: page-keys; show: imagination -->
In Imagination, the arrow keys turn the pages.

### Fixed: The diff keeps its place
<!-- id: diff-scroll; show: shortcuts -->
The diff pane keeps its scroll position.
";

const SHOP: &str = "/home/ana/code/shop";

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn notes() -> Arc<ReleaseNotes> {
    Arc::new(parse_release_notes(NOTES))
}

fn build() -> BuildInfo {
    BuildInfo::new("0.0.0", Some("0123456789ab"), NOTES)
}

fn ids() -> Vec<EntryId> {
    notes().notes().map(|n| n.id).collect()
}

/// The record of having seen every entry of [`NOTES`] in an older build.
fn seen_all() -> SeenNotes {
    let mut r = record(&notes(), &build(), &[], 1);
    "0.0.0+111111111111".clone_into(&mut r.build);
    r
}

fn recent() -> RecentRepository {
    RecentRepository {
        path: SHOP.to_owned(),
        name: "shop".to_owned(),
        last_opened_at: 1,
        missing: false,
        favourite: false,
    }
}

/// A store over a fake bridge set up by `f`, with release notes, not started.
fn build_world(f: impl FnOnce(&mut FakeState)) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    f(&mut bridge.lock());
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    store.set_release_notes(notes(), build());
    World { ex, store, bridge }
}

/// [`build_world`], started and settled.
fn world(f: impl FnOnce(&mut FakeState)) -> World {
    let w = build_world(f);
    w.ex.run(w.store.start());
    w.ex.settle();
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn records(&self) -> Vec<SeenNotes> {
        self.bridge.lock().whats_new_records.clone()
    }

    fn showing(&self) -> Option<WhatsNewMode> {
        let s = self.st();
        (s.modal == Some(Modal::WhatsNew))
            .then(|| s.whats_new.view.as_ref().map(|v| v.mode))
            .flatten()
    }

    fn shown_ids(&self) -> Vec<EntryId> {
        self.st()
            .whats_new
            .view
            .as_ref()
            .map(|v| v.ids())
            .unwrap_or_default()
    }
}

#[test]
fn the_very_first_launch_records_silently() {
    let w = world(|b| b.recent_list.clear());
    assert_eq!(w.st().modal, None);
    let records = w.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].entries.len(), 3);
    assert!(records[0].last_shown.is_empty());
    assert_eq!(records[0].build, "0.0.0+0123456789ab");
    assert_eq!(records[0].recorded_at_ms, DEMO_NOW);
}

#[test]
fn the_first_update_with_the_feature_shows_the_latest_entries() {
    let w = world(|b| b.recent_list = vec![recent()]);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    assert_eq!(w.shown_ids(), ids());
    // Nothing is written until it is closed.
    assert!(w.records().is_empty());
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.st().whats_new.view, None);
    let records = w.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].last_shown, ids());
}

#[test]
fn saved_tabs_also_count_as_earlier_use() {
    let w = world(|b| {
        b.recent_list.clear();
        b.session = Some(SessionState {
            tabs: vec![SessionTab::new(SessionTabKind::Start, None)],
            active: Some(0),
            layout: SessionLayout::default(),
            window: None,
        });
    });
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
}

#[test]
fn new_entries_since_the_record_open_the_dialog_after_the_tabs_restore() {
    let mut seen = seen_all();
    let fresh = ids()[1];
    seen.entries.remove(&fresh);
    let w = build_world(|b| {
        b.whats_new_seen = Ok(Some(seen));
        b.hold = true;
        b.session = Some(SessionState {
            tabs: vec![SessionTab::new(SessionTabKind::Repo, Some(SHOP))],
            active: Some(0),
            layout: SessionLayout::default(),
            window: None,
        });
        b.open_by_path.insert(
            SHOP.to_owned(),
            Ok(crate::bridge::RepoSnapshot {
                path: SHOP.to_owned(),
                ..snapshot()
            }),
        );
    });
    w.store.spawn(w.store.start());
    w.ex.settle();
    // The placeholder is still loading: no dialog yet.
    assert_eq!(w.st().tabs[0].kind, TabKind::Loading);
    assert_eq!(w.st().modal, None);
    w.bridge.release(0);
    w.ex.settle();
    assert_eq!(w.st().tabs[0].kind, TabKind::Repo);
    assert_eq!(w.showing(), Some(WhatsNewMode::New));
    assert_eq!(w.shown_ids(), [fresh]);
}

#[test]
fn updated_entries_are_marked() {
    let mut seen = seen_all();
    let changed = ids()[2];
    seen.entries.insert(changed, 12345);
    let w = world(|b| b.whats_new_seen = Ok(Some(seen)));
    let s = w.st();
    let view = s.whats_new.view.as_ref().expect("a view");
    assert_eq!(view.groups.len(), 1);
    assert_eq!(view.groups[0].heading, "Fixed");
    assert!(view.groups[0].entries[0].updated);
    assert_eq!(view.groups[0].entries[0].note.id, changed);
}

#[test]
fn nothing_new_opens_nothing_and_writes_only_a_changed_record() {
    // The record of an older build: rewritten for this one, nothing shown.
    let w = world(|b| b.whats_new_seen = Ok(Some(seen_all())));
    assert_eq!(w.st().modal, None);
    let records = w.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].build, build().id);
    // The record of this very build: nothing to write.
    let mut current = seen_all();
    current.build = build().id;
    let w = world(|b| b.whats_new_seen = Ok(Some(current)));
    assert_eq!(w.st().modal, None);
    assert!(w.records().is_empty());
}

#[test]
fn it_waits_for_an_open_confirmation() {
    let w = world(|b| {
        b.recent_list = vec![recent()];
        b.launch = vec!["/home/ana".to_owned()];
        b.open_by_path.insert(
            "/home/ana".to_owned(),
            Err(bridge_error("NotARepository", "Not a git repository")),
        );
        b.init.summaries.insert(
            "/home/ana".to_owned(),
            Ok(FolderSummary {
                home: true,
                ..FolderSummary::default()
            }),
        );
    });
    assert_eq!(
        w.st().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Open your whole home folder?")
    );
    assert_eq!(w.st().modal, None);
    w.store.run_confirm();
    w.ex.settle();
    assert_eq!(w.st().confirm, None);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
}

#[test]
fn it_waits_for_the_palette_and_a_dialog() {
    let w = build_world(|b| b.recent_list = vec![recent()]);
    w.store.open_shortcuts();
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Keys));
    w.store.close_modal();
    w.store.set(|s| s.palette = true);
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    w.store.set(|s| s.palette = false);
    w.ex.settle();
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
}

#[test]
fn closing_records_by_every_route() {
    let close_button = |w: &World| w.store.close_whats_new();
    let close_modal = |w: &World| w.store.close_modal();
    let escape = |w: &World| {
        crate::keyboard::handle_key(&w.store, &crate::keyboard::KeyInput::new("Escape"));
    };
    let routes: [&dyn Fn(&World); 3] = [&close_button, &close_modal, &escape];
    for close in routes {
        let w = world(|b| b.recent_list = vec![recent()]);
        assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
        close(&w);
        w.ex.settle();
        assert_eq!(w.st().modal, None);
        let records = w.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].last_shown, ids());
        // Closing again writes nothing more.
        w.store.close_whats_new();
        w.ex.settle();
        assert_eq!(w.records().len(), 1);
    }
}

#[test]
fn the_palette_opens_the_last_shown_entries_without_recording() {
    let mut seen = seen_all();
    seen.build = build().id;
    seen.last_shown = vec![ids()[2], EntryId(99)];
    let w = world(|b| b.whats_new_seen = Ok(Some(seen)));
    assert_eq!(w.st().modal, None);
    let item = w
        .store
        .palette_items()
        .into_iter()
        .find(|i| i.label == "What's new")
        .expect("a palette entry");
    assert_eq!(item.section, "Commands");
    w.store.set(|s| s.palette = true);
    item.run.run();
    assert!(!w.st().palette);
    assert_eq!(w.showing(), Some(WhatsNewMode::LastShown));
    assert_eq!(w.shown_ids(), [ids()[2]]);
    w.store.close_modal();
    w.ex.settle();
    assert!(w.records().is_empty());
}

#[test]
fn the_palette_opens_the_latest_entries_without_a_record() {
    let w = world(|b| b.whats_new_seen = Err(bridge_error("Internal", "unreadable")));
    w.store.open_whats_new();
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    assert!(!w.st().whats_new.empty_notes);
    w.store.close_whats_new();
    w.ex.settle();
    assert!(w.records().is_empty());
}

#[test]
fn an_unreadable_record_shows_nothing() {
    let w = world(|b| {
        b.recent_list = vec![recent()];
        b.whats_new_seen = Err(bridge_error("Unsupported", "written by a newer version"));
    });
    assert_eq!(w.st().modal, None);
    assert!(w.records().is_empty());
}

#[test]
fn a_disabled_session_never_opens_or_records_it() {
    let w = build_world(|b| b.recent_list = vec![recent()]);
    w.store.set_session_options(SessionOptions {
        restore: false,
        save: false,
    });
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert!(w.records().is_empty());
    assert!(
        !w.bridge
            .lock()
            .tokens
            .iter()
            .any(|(name, _)| *name == "whats_new_seen")
    );
    // The palette still opens it, and closing writes nothing.
    w.store.open_whats_new();
    w.store.close_modal();
    w.ex.settle();
    assert!(w.records().is_empty());
}

#[test]
fn the_demo_window_never_opens_it_by_itself() {
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(FakeClock::new()),
        bridge: None,
        spawn: ex.spawner(),
    });
    store.set_release_notes(notes(), build());
    ex.run(store.start());
    ex.settle();
    assert_eq!(store.state().modal, None);
    store.open_whats_new();
    assert_eq!(store.state().modal, Some(Modal::WhatsNew));
    assert_eq!(
        store.state().whats_new.view.as_ref().map(|v| v.mode),
        Some(WhatsNewMode::Latest)
    );
    store.close_modal();
    assert_eq!(store.state().modal, None);
}

#[test]
fn a_build_without_release_notes_says_so_in_the_palette() {
    let w = world(|b| b.recent_list.clear());
    w.store
        .set_release_notes(Arc::new(ReleaseNotes::default()), build());
    w.store.open_whats_new();
    assert!(w.st().whats_new.empty_notes);
    assert!(w.st().whats_new.view.as_ref().unwrap().is_empty());
}

#[test]
fn a_dialog_opened_over_it_sends_it_back_to_waiting() {
    let w = world(|b| b.recent_list = vec![recent()]);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    // Ctrl+/ over the dialog: the shortcut sheet takes its place.
    crate::keyboard::handle_key(
        &w.store,
        &crate::keyboard::KeyInput {
            ctrl_key: true,
            ..crate::keyboard::KeyInput::new("/")
        },
    );
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert_eq!(w.st().whats_new.view, None);
    assert!(w.records().is_empty());
    // Closing the sheet brings it back; closing it then records it.
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.records().len(), 1);
    assert_eq!(w.records()[0].last_shown, ids());
}

#[test]
fn a_credential_prompt_over_it_sends_it_back_to_waiting() {
    let w = world(|b| b.recent_list = vec![recent()]);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    w.bridge.emit_credential(crate::bridge::CredentialPrompt {
        request_id: "q1".to_owned(),
        kind: crate::bridge::CredentialKind::Password,
        prompt: "Password".to_owned(),
        host: None,
        username: None,
    });
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Credential));
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().credential, None);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
}

#[test]
fn the_palette_keeps_the_open_dialog_of_an_update() {
    let w = world(|b| b.recent_list = vec![recent()]);
    let before = w.shown_ids();
    w.store.set(|s| s.palette = true);
    w.store.open_whats_new();
    assert!(!w.st().palette);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    assert_eq!(w.shown_ids(), before);
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.records().len(), 1);
}

#[test]
fn a_dialog_opened_over_the_palette_one_drops_it() {
    let w = world(|b| b.whats_new_seen = Err(bridge_error("Internal", "unreadable")));
    w.store.open_whats_new();
    w.store.open_shortcuts();
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert_eq!(w.st().whats_new.view, None);
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert!(w.records().is_empty());
}

#[test]
fn show_me_closes_records_and_opens_the_shortcuts() {
    let w = world(|b| b.recent_list = vec![recent()]);
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    w.store.whats_new_show_me(ShowMe::Shortcuts);
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert_eq!(w.st().whats_new.view, None);
    let records = w.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].last_shown, ids());
    // Closing the sheet does not bring What's new back.
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.records().len(), 1);
}

#[test]
fn show_me_from_the_palette_records_nothing() {
    let w = world(|b| b.whats_new_seen = Err(bridge_error("Internal", "unreadable")));
    w.store.open_whats_new();
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    w.store.whats_new_show_me(ShowMe::Shortcuts);
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Keys));
    assert!(w.records().is_empty());
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().modal, None);
}

#[test]
fn show_me_imagination_opens_the_tab() {
    let w = world(|b| {
        b.recent_list = vec![recent()];
        b.session = Some(SessionState {
            tabs: vec![SessionTab::new(SessionTabKind::Repo, Some(SHOP))],
            active: Some(0),
            layout: SessionLayout::default(),
            window: None,
        });
        b.open_by_path.insert(
            SHOP.to_owned(),
            Ok(crate::bridge::RepoSnapshot {
                path: SHOP.to_owned(),
                ..snapshot()
            }),
        );
    });
    assert_eq!(w.showing(), Some(WhatsNewMode::Latest));
    assert_eq!(w.st().active_tab().map(|t| t.kind), Some(TabKind::Repo));
    assert!(ShowMe::Imagination.available(&w.st()));
    assert!(!ShowMe::InitGit.available(&w.st()));
    w.store.whats_new_show_me(ShowMe::Imagination);
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(
        w.st().active_tab().map(|t| t.kind),
        Some(TabKind::Imagination)
    );
    assert_eq!(w.records().len(), 1);
}

#[test]
fn an_old_changelog_record_shows_every_note_once() {
    // A record written by a build that showed the changelog: its hashes name no note.
    let old = SeenNotes {
        build: "0.0.0+111111111111".to_owned(),
        recorded_at_ms: 1,
        entries: [(EntryId(7), 1), (EntryId(8), 2)].into_iter().collect(),
        last_shown: vec![EntryId(7)],
    };
    let w = world(|b| b.whats_new_seen = Ok(Some(old)));
    assert_eq!(w.showing(), Some(WhatsNewMode::New));
    assert_eq!(w.shown_ids(), ids());
    let s = w.st();
    let view = s.whats_new.view.as_ref().expect("a view");
    assert!(
        view.groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .all(|e| !e.updated)
    );
    w.store.close_modal();
    w.ex.settle();
    let records = w.records();
    assert_eq!(records.len(), 1);
    let mut expected = ids();
    expected.sort();
    assert_eq!(
        records[0].entries.keys().copied().collect::<Vec<_>>(),
        expected,
        "only note ids remain"
    );
    // The next launch shows nothing.
    let next = records[0].clone();
    let w = world(|b| b.whats_new_seen = Ok(Some(next)));
    assert_eq!(w.st().modal, None);
}

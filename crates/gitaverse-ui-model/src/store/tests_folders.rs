//! Folders without git in the store (Rust addition, F-028): the folder tab, the home-folder
//! guard, the folder home, Imagination without history, the init dialog and what follows it.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::{GitBridge, PathSet, RepoOp};
use crate::demo::DEMO_NOW;
use crate::imagination::ImaginationGitState;
use crate::init::{FIRST_COMMIT_MESSAGE, FolderSummary, InitError, InitField, InitRequest};
use crate::profile::GitIdentity;
use crate::state::{AppState, Modal, TabKind, Toast, ToastKind};
use crate::store::folders::{INIT_IN_DEMO, WHOLE_FOLDER_BODY};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, bridge_error, fake_profile};

const ART: &str = "/home/ana/art";
const SHOP: &str = "/home/ana/code/shop";

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

/// A started store whose bridge says [`ART`] is a folder without git.
fn world() -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    bridge.lock().init.summaries.insert(
        ART.to_owned(),
        Ok(FolderSummary {
            files: 3,
            folders: 1,
            drawings: 2,
            last_edited_ms: Some(DEMO_NOW - 60_000),
            recent: vec![".imagination/Moon/drawing.json".to_owned()],
            has_git: false,
            home: false,
        }),
    );
    World { ex, store, bridge }
}

/// [`world`] with [`ART`] open in a folder tab.
fn art() -> World {
    let w = world();
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn last_toast(&self) -> Toast {
        self.st().toasts.last().cloned().expect("a toast")
    }

    fn kinds(&self) -> Vec<TabKind> {
        self.st().tabs.iter().map(|t| t.kind).collect()
    }
}

#[test]
fn a_folder_that_is_not_a_repository_opens_in_a_folder_tab() {
    let w = art();
    let s = w.st();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Folder);
    assert_eq!(tab.id, "folder:/home/ana/art");
    assert_eq!(tab.name, "art");
    assert_eq!(tab.path.as_deref(), Some(ART));
    assert_eq!(tab.repo_id, None);
    // The start tab was replaced, no error was shown, and no repository action can target it.
    assert_eq!(s.tabs.len(), 1);
    assert!(s.toasts.iter().all(|t| t.kind != Some(ToastKind::Error)));
    assert_eq!(w.store.real(), None);
    assert_eq!(s.active_folder(), Some(ART));
    // Its home.
    let home = s.folder_homes.get(ART).unwrap();
    assert_eq!(home.summary.as_ref().unwrap().drawings, 2);
    assert_eq!(home.summary.as_ref().unwrap().files, 3);
    assert!(s.no_git.contains(ART));
    // Remembered among the recents.
    assert_eq!(w.bridge.lock().init.remembered, vec![ART.to_owned()]);
}

#[test]
fn reopening_a_folder_switches_to_its_tab() {
    let w = art();
    w.store.new_tab();
    assert_eq!(w.st().active, 1);
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(true));
    w.ex.settle();
    assert_eq!(w.st().tabs.len(), 2);
    assert_eq!(w.st().active, 0);
}

#[test]
fn a_missing_path_keeps_the_error_toast() {
    let w = world();
    w.bridge.lock().init.summaries.insert(
        "/gone".to_owned(),
        Err(bridge_error("NotFound", "Path not found")),
    );
    assert_eq!(w.ex.run(w.store.open_repository("/gone")), Some(false));
    let t = w.last_toast();
    assert_eq!(t.kind, Some(ToastKind::Error));
    assert_eq!(t.msg, "Could not open /gone");
    assert_eq!(w.kinds(), vec![TabKind::Start]);
}

#[test]
fn other_open_errors_are_toasted_as_before() {
    let w = world();
    w.bridge.lock().open_result = Some(Err(bridge_error("Io", "Permission denied")));
    assert_eq!(w.ex.run(w.store.open_repository(ART)), Some(false));
    assert_eq!(w.last_toast().fix.as_deref(), Some("Permission denied"));
    assert_eq!(w.kinds(), vec![TabKind::Start]);
    assert!(w.bridge.lock().init.summary_calls.is_empty());
}

#[test]
fn the_home_folder_asks_first() {
    let w = world();
    w.bridge.lock().init.summaries.insert(
        "/home/ana".to_owned(),
        Ok(FolderSummary {
            home: true,
            ..FolderSummary::default()
        }),
    );
    assert_eq!(w.ex.run(w.store.open_repository("/home/ana")), Some(false));
    let c = w.st().confirm.clone().expect("a confirmation");
    assert_eq!(c.title, "Open your whole home folder?");
    assert_eq!(c.body, WHOLE_FOLDER_BODY);
    assert_eq!(w.kinds(), vec![TabKind::Start]);
    w.store.run_confirm();
    w.ex.settle();
    assert_eq!(w.kinds(), vec![TabKind::Folder]);
    assert_eq!(w.st().active_folder(), Some("/home/ana"));
}

#[test]
fn a_file_system_root_asks_first_and_cancel_opens_nothing() {
    let w = world();
    assert_eq!(w.ex.run(w.store.open_repository("/")), Some(false));
    assert_eq!(
        w.st().confirm.as_ref().map(|c| c.title.as_str()),
        Some("Open the whole disk?")
    );
    w.store.close_modal();
    assert_eq!(w.st().confirm, None);
    assert_eq!(w.kinds(), vec![TabKind::Start]);
}

#[test]
fn a_folder_tab_opens_its_imagination_without_history() {
    let w = art();
    let folder_tab = w.st().active_tab().cloned().unwrap();
    assert_eq!(
        w.st().imagination_git(&folder_tab),
        ImaginationGitState::NoGit {
            folder: ART.to_owned()
        }
    );
    w.store.open_imagination();
    let s = w.st();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Imagination);
    assert_eq!(tab.id, "imagination:/home/ana/art");
    assert_eq!(tab.name, "art · Imagination");
    assert!(!s.imagination_git(tab).has_git());
    // The palette offers to initialise it from there.
    let items = w.store.palette_items();
    assert!(items.iter().any(|i| i.label == "Initialize git repository"));
    w.store.init_active();
    assert_eq!(w.st().modal, Some(Modal::Init));
    assert_eq!(w.st().init.folder, ART);
}

#[test]
fn the_palette_offers_init_only_where_it_applies() {
    let w = art();
    let has = |w: &World| {
        w.store
            .palette_items()
            .iter()
            .any(|i| i.label == "Initialize git repository")
    };
    assert!(has(&w));
    w.bridge.lock().open_result = None;
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Repo);
    assert!(!has(&w));
}

#[test]
fn the_init_dialog_opens_with_defaults_and_loads_the_templates() {
    let w = art();
    w.store.init_active();
    w.ex.settle();
    let s = w.st();
    assert_eq!(s.modal, Some(Modal::Init));
    let f = &s.init;
    assert_eq!(f.folder, ART);
    assert_eq!(f.branch, "main");
    assert!(f.gitignore.is_empty());
    assert!(f.readme);
    assert!(!f.licence);
    assert_eq!(f.licence_id, "MIT");
    assert!(f.first_commit);
    assert_eq!(
        f.templates.as_ref().map(|t| t.gitignore.clone()),
        Some(vec!["Node".to_owned(), "Rust".to_owned()])
    );
    assert_eq!(s.init_commit_as().as_deref(), Some("Alex Example"));
}

#[test]
fn init_new_asks_for_a_folder_then_opens_the_dialog() {
    let w = world();
    w.bridge.lock().folder = Some(ART.to_owned());
    w.ex.run(w.store.init_new());
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::Init));
    assert_eq!(w.st().init.folder, ART);
    // A cancelled picker opens nothing.
    w.store.cancel_init();
    w.bridge.lock().folder = None;
    w.ex.run(w.store.init_new());
    assert_eq!(w.st().modal, None);
}

#[test]
fn the_demo_only_toasts() {
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(FakeClock::starting_at(Duration::ZERO, Duration::ZERO)),
        bridge: None,
        spawn: ex.spawner(),
    });
    ex.run(store.init_new());
    assert_eq!(store.state().toasts.last().unwrap().msg, INIT_IN_DEMO);
    store.open_init(ART);
    assert_eq!(store.state().modal, None);
}

#[test]
fn initialising_replaces_the_folder_tab_in_place_and_makes_the_first_commit() {
    let w = art();
    // Another tab before and after the folder tab.
    w.store.new_tab();
    w.store.activate_tab(0);
    w.store.open_imagination();
    w.store.activate_tab(0);
    assert_eq!(
        w.kinds(),
        vec![TabKind::Folder, TabKind::Start, TabKind::Imagination]
    );
    w.store.init_active();
    w.ex.settle();
    w.store.set_init_branch("trunk");
    w.store.set_init_gitignore(Some("Rust".to_owned()));
    w.store.set_init_licence(true);
    w.store.set_init_licence_id("Apache-2.0");
    w.store.submit_init();
    w.ex.settle();
    assert_eq!(
        w.bridge.lock().init.inits,
        vec![InitRequest {
            path: ART.to_owned(),
            initial_branch: Some("trunk".to_owned()),
            gitignore: vec!["Rust".to_owned()],
            licence: Some("Apache-2.0".to_owned()),
            readme: true,
        }]
    );
    let s = w.st();
    assert_eq!(s.modal, None);
    assert!(!s.init.running);
    // The same place in the tab strip, now the repository, and shown.
    assert_eq!(
        w.kinds(),
        vec![TabKind::Repo, TabKind::Start, TabKind::Imagination]
    );
    assert_eq!(s.active, 0);
    assert_eq!(s.tabs[0].path.as_deref(), Some(ART));
    assert_eq!(s.tabs[0].repo_id.as_deref(), Some("r1"));
    assert!(w.store.real().is_some());
    // Imagination has a history from now on.
    assert!(!s.no_git.contains(ART));
    assert!(s.imagination_git(&s.tabs[2]).has_git());
    assert!(!s.folder_homes.contains_key(ART));
    // Everything staged, then the first commit.
    let ops = w.bridge.ops();
    assert_eq!(
        ops,
        vec![
            RepoOp::Stage {
                paths: PathSet::All
            },
            RepoOp::Commit {
                message: FIRST_COMMIT_MESSAGE.to_owned(),
                amend: false,
                no_verify: false,
            },
        ]
    );
    assert!(
        s.toasts
            .iter()
            .any(|t| t.msg == "Initialized a git repository in art")
    );
    assert_eq!(w.last_toast().msg, "Committed \"Initial commit\"");
}

#[test]
fn without_a_first_commit_nothing_is_staged() {
    let w = art();
    w.store.open_init(ART);
    w.store.set_init_first_commit(false);
    w.store.submit_init();
    w.ex.settle();
    assert_eq!(w.kinds(), vec![TabKind::Repo]);
    assert!(w.bridge.ops().is_empty());
}

#[test]
fn the_first_commit_is_skipped_without_an_identity() {
    let w = art();
    let mut view = fake_profile();
    view.global = GitIdentity::default();
    w.bridge.lock().profile.view = Ok(view);
    w.ex.run(w.store.load_profile());
    w.store.open_init(ART);
    w.store.submit_init();
    w.ex.settle();
    assert_eq!(w.kinds(), vec![TabKind::Repo]);
    assert!(w.bridge.ops().is_empty());
    let t = w.last_toast();
    assert!(t.msg.starts_with("Skipped the first commit"), "{}", t.msg);
    assert!(t.fix.unwrap().contains("Profile and git identity"));
    assert_eq!(t.actions.len(), 1);
    t.actions[0].run.run();
    assert_eq!(w.st().modal, Some(Modal::Profile));
}

#[test]
fn an_init_error_stays_in_the_dialog_and_the_tab_stays_a_folder() {
    let w = art();
    w.store.open_init(ART);
    w.bridge.lock().init.next_init = Some(Err(InitError::general("Permission denied")));
    w.store.submit_init();
    w.ex.settle();
    let s = w.st();
    assert_eq!(s.modal, Some(Modal::Init));
    assert!(!s.init.running);
    assert_eq!(s.init.general_error(), Some("Permission denied"));
    assert_eq!(w.kinds(), vec![TabKind::Folder]);
    assert!(s.no_git.contains(ART));
    // A field's error shows at its field and is cleared by editing it.
    w.bridge.lock().init.next_init = Some(Err(InitError::at(
        InitField::Branch,
        "Invalid initial branch name",
    )));
    w.store.submit_init();
    w.ex.settle();
    assert_eq!(
        w.st().init.error_at(InitField::Branch),
        Some("Invalid initial branch name")
    );
    w.store.set_init_branch("main2");
    assert_eq!(w.st().init.error, None);
}

#[test]
fn the_client_side_check_sends_nothing() {
    let w = art();
    w.store.open_init(ART);
    w.store.set_init_branch("two words");
    w.store.submit_init();
    assert_eq!(
        w.st().init.error.as_ref().and_then(|e| e.field),
        Some(InitField::Branch)
    );
    assert!(w.bridge.lock().init.inits.is_empty());
    assert_eq!(w.st().modal, Some(Modal::Init));
}

#[test]
fn cancel_and_escape_close_the_dialog() {
    let w = art();
    w.store.open_init(ART);
    w.store.cancel_init();
    assert_eq!(w.st().modal, None);
    w.store.open_init(ART);
    assert!(w.store.close_all_overlays());
    assert_eq!(w.st().modal, None);
    assert_eq!(w.kinds(), vec![TabKind::Folder]);
}

#[test]
fn a_folder_that_became_a_repository_turns_into_its_tab_on_activation() {
    let w = art();
    w.store.new_tab();
    // `git init` in a terminal meanwhile.
    {
        let mut b = w.bridge.lock();
        b.init.summaries.insert(
            ART.to_owned(),
            Ok(FolderSummary {
                has_git: true,
                ..FolderSummary::default()
            }),
        );
        b.open_result = None;
    }
    w.store.activate_tab(0);
    w.ex.settle();
    assert_eq!(w.kinds(), vec![TabKind::Repo, TabKind::Start]);
    assert_eq!(w.st().active, 0);
    assert!(!w.st().no_git.contains(ART));
    assert!(w.bridge.ops().is_empty());
}

#[test]
fn activating_a_folder_tab_reads_its_home_again() {
    let w = art();
    w.store.new_tab();
    w.bridge.lock().init.summaries.insert(
        ART.to_owned(),
        Ok(FolderSummary {
            drawings: 5,
            ..FolderSummary::default()
        }),
    );
    w.store.activate_tab(0);
    w.ex.settle();
    let s = w.st();
    assert_eq!(
        s.folder_homes
            .get(ART)
            .and_then(|h| h.summary.as_ref())
            .map(|s| s.drawings),
        Some(5)
    );
}

#[test]
fn a_folder_tab_opens_its_terminal_and_ignores_the_repository_keys() {
    let w = art();
    w.store.open_terminal();
    w.ex.settle();
    assert_eq!(w.bridge.lock().terminals, vec![ART.to_owned()]);
    assert_eq!(w.last_toast().msg, format!("Opened {ART} in your terminal"));
    // Ctrl+B (new branch), Ctrl+Z (undo) and Ctrl+Enter (commit) have no repository to act on.
    for k in ["b", "z", "Enter"] {
        let key = crate::keyboard::KeyInput::new(k).ctrl();
        let outcome = crate::keyboard::handle_key(&w.store, &key);
        assert!(!outcome.prevent_default, "{k}");
    }
    assert_eq!(w.st().modal, None);
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
}

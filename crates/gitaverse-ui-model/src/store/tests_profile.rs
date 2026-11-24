//! The active profile in the store (Rust addition, F-141): loading it at startup and on
//! `profile.changed`, the editor, saving with the client-side check, and the demo without a
//! backend. Fixtures are fictional ("Alex Example").

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty call list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::bridge::GitBridge;
use crate::demo::DEMO_NOW;
use crate::profile::{
    NEEDED_FOR_SYNC, ProfileEdit, ProfileField, ProfileSaveError, RepoIdentityOverride,
};
use crate::state::{AppState, Modal};
use crate::store::profile::{NO_PROFILE_IN_DEMO, SAVED, SAVED_OVERRIDDEN, SAVED_SYNCED};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, bridge_error, fake_profile};

const SHOP: &str = "/home/ana/code/shop";

struct World {
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Option<Arc<FakeBridge>>,
}

fn world(bridge: Option<Arc<FakeBridge>>) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: bridge.as_ref().map(|b| Arc::clone(b) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    World { ex, store, bridge }
}

fn started() -> World {
    let w = world(Some(FakeBridge::new()));
    w.ex.run(w.store.start());
    w.ex.settle();
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn bridge(&self) -> &FakeBridge {
        self.bridge.as_deref().expect("a bridge")
    }

    fn toasts(&self) -> Vec<String> {
        self.st().toasts.iter().map(|t| t.msg.clone()).collect()
    }

    fn open(&self) {
        self.store.open_profile_editor();
        self.ex.settle();
    }

    fn save(&self, edit: ProfileEdit) {
        self.store.save_profile(edit);
        self.ex.settle();
    }
}

fn draft(name: &str, git_name: &str, email: &str, sync: bool) -> ProfileEdit {
    ProfileEdit {
        display_name: name.to_owned(),
        git_name: git_name.to_owned(),
        git_email: email.to_owned(),
        signing_key: String::new(),
        gitconfig_sync: sync,
    }
}

#[test]
fn start_loads_the_profile() {
    let w = started();
    assert_eq!(w.bridge().lock().profile.calls, 1);
    assert_eq!(w.st().profile.view, Some(fake_profile()));
    assert_eq!(w.st().profile.load_error, None);
}

#[test]
fn a_failed_load_keeps_the_error_for_the_editor() {
    let bridge = FakeBridge::new();
    bridge.lock().profile.view = Err(bridge_error("Io", "The profiles could not be read."));
    let w = world(Some(bridge));
    w.ex.run(w.store.start());
    w.ex.settle();
    assert_eq!(w.st().profile.view, None);
    assert_eq!(
        w.st().profile.load_error.as_deref(),
        Some("The profiles could not be read.")
    );
}

#[test]
fn profile_changed_reloads_it() {
    let w = started();
    let mut renamed = fake_profile();
    renamed.display_name = "Alex at Work".to_owned();
    w.bridge().lock().profile.view = Ok(renamed.clone());
    w.bridge().emit_profile_changed();
    w.ex.settle();
    assert_eq!(w.bridge().lock().profile.calls, 2);
    assert_eq!(w.st().profile.view, Some(renamed));
}

#[test]
fn without_a_bridge_the_profile_button_only_toasts() {
    let w = world(None);
    w.open();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.toasts(), [NO_PROFILE_IN_DEMO]);
    assert_eq!(w.st().profile.view, None);
}

#[test]
fn opening_the_editor_reloads_the_profile_and_clears_an_old_error() {
    let w = started();
    w.store.update(|s| {
        s.profile.error = Some(ProfileSaveError {
            field: None,
            message: "old".to_owned(),
        });
        true
    });
    w.open();
    assert_eq!(w.st().modal, Some(Modal::Profile));
    assert_eq!(w.st().profile.error, None);
    assert_eq!(w.bridge().lock().profile.calls, 2);
    // The start tab is not a repository: its own config is not read.
    assert!(w.bridge().lock().profile.override_calls.is_empty());
    assert_eq!(w.st().profile.repo_override, None);
}

#[test]
fn in_a_real_repository_the_editor_reads_its_own_identity() {
    let w = started();
    let found = RepoIdentityOverride {
        name: None,
        email: Some("alex@work.example".to_owned()),
    };
    w.bridge().lock().profile.repo_override = Some(found.clone());
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    w.open();
    assert_eq!(w.bridge().lock().profile.override_calls, ["r1"]);
    assert_eq!(w.st().profile.repo_override, Some(found));
}

#[test]
fn a_successful_save_closes_the_editor_updates_the_view_and_toasts() {
    let w = started();
    w.open();
    w.save(draft(
        "  Alex at Home ",
        "Alex Example",
        "alex@example.com",
        false,
    ));
    let s = w.st();
    assert_eq!(s.modal, None);
    assert!(!s.profile.saving);
    assert_eq!(s.profile.error, None);
    let view = s.profile.view.clone().unwrap();
    assert_eq!(view.display_name, "Alex at Home");
    assert_eq!(view.initials, "AH");
    assert!(!view.gitconfig_sync);
    assert_eq!(w.toasts(), [SAVED]);
    let saves = w.bridge().lock().profile.saves.clone();
    assert_eq!(saves.len(), 1);
    assert_eq!(saves[0].0, "default");
}

#[test]
fn a_synced_save_says_that_the_global_config_was_written() {
    let w = started();
    w.open();
    w.save(draft("Alex", "Alex Example", "alex@example.com", true));
    assert_eq!(w.toasts(), [SAVED_SYNCED]);
    // Nothing to undo: a profile is not repository state.
    assert!(w.st().toasts.iter().all(|t| !t.undo));
}

#[test]
fn a_save_error_keeps_the_editor_open_with_the_field() {
    let w = started();
    w.open();
    let error = ProfileSaveError {
        field: Some(ProfileField::GitEmail),
        message: "The profile identity is not valid: email: not an email address".to_owned(),
    };
    w.bridge().lock().profile.next_save = Some(Err(error.clone()));
    w.save(draft("Alex", "Alex Example", "alex@example.com", true));
    let s = w.st();
    assert_eq!(s.modal, Some(Modal::Profile));
    assert!(!s.profile.saving);
    assert_eq!(s.profile.error, Some(error));
    assert_eq!(s.profile.view, Some(fake_profile()));
    assert!(w.toasts().is_empty());
}

#[test]
fn the_client_check_blocks_the_bridge_call() {
    let w = started();
    w.open();
    w.save(draft("Alex", "", "alex@example.com", true));
    let s = w.st();
    assert_eq!(
        s.profile.error,
        Some(ProfileSaveError::at(ProfileField::GitName, NEEDED_FOR_SYNC))
    );
    assert_eq!(s.modal, Some(Modal::Profile));
    assert!(!s.profile.saving);
    assert!(w.bridge().lock().profile.saves.is_empty());
}

#[test]
fn saving_before_the_profile_loaded_reports_it() {
    let bridge = FakeBridge::new();
    bridge.lock().profile.view = Err(bridge_error("Io", "unreadable"));
    let w = world(Some(bridge));
    w.ex.run(w.store.start());
    w.ex.settle();
    w.open();
    w.save(draft("Alex", "", "", false));
    let error = w.st().profile.error.clone().unwrap();
    assert_eq!(error.field, None);
    assert!(w.bridge().lock().profile.saves.is_empty());
}

#[test]
fn closing_the_editor_discards_the_error() {
    let w = started();
    w.open();
    w.save(draft("", "", "", false));
    assert!(w.st().profile.error.is_some());
    w.store.close_profile_editor();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.st().profile.error, None);
}

#[test]
fn escape_discards_the_error_like_cancel() {
    let w = started();
    w.open();
    w.save(draft("", "", "", false));
    assert!(w.st().profile.error.is_some());
    // Escape in a field of the editor (the window's keyboard map).
    let mut key = crate::keyboard::KeyInput::new("Escape");
    key.typing = true;
    crate::keyboard::handle_key(&w.store, &key);
    assert_eq!(w.st().modal, None);
    assert_eq!(w.st().profile.error, None);

    // The generic dialog close does the same.
    w.open();
    w.save(draft("", "", "", false));
    assert!(w.st().profile.error.is_some());
    w.store.close_modal();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.st().profile.error, None);
}

#[test]
fn a_load_that_answers_after_a_save_does_not_bring_back_the_old_profile() {
    let w = started();
    w.bridge().lock().profile.hold_load = true;
    // Opening the editor starts a load; it read the profile before the save below.
    w.open();
    assert_eq!(w.bridge().lock().profile.held.len(), 1);
    w.save(draft(
        "Alex at Home",
        "Alex Example",
        "alex@example.com",
        true,
    ));
    assert_eq!(
        w.st()
            .profile
            .view
            .as_ref()
            .map(|v| v.display_name.as_str()),
        Some("Alex at Home")
    );
    w.bridge().release_profile(0);
    w.ex.settle();
    assert_eq!(
        w.st()
            .profile
            .view
            .as_ref()
            .map(|v| v.display_name.as_str()),
        Some("Alex at Home"),
        "the stale load must be dropped"
    );

    // A load that starts after the save applies again.
    let mut renamed = w.st().profile.view.clone().unwrap();
    renamed.display_name = "Alex at Work".to_owned();
    {
        let mut b = w.bridge().lock();
        b.profile.hold_load = false;
        b.profile.view = Ok(renamed.clone());
    }
    w.bridge().emit_profile_changed();
    w.ex.settle();
    assert_eq!(w.st().profile.view, Some(renamed));
}

#[test]
fn a_synced_save_that_an_included_file_overrides_says_so() {
    let w = started();
    w.open();
    // What the bridge reads back: the global config still ends with an included identity.
    let mut saved = crate::test_support::apply_profile_edit(
        &fake_profile(),
        &draft("Alex", "Alex Example", "alex@example.com", true),
    );
    saved.global.email = Some("alex@included.example".to_owned());
    w.bridge().lock().profile.next_save = Some(Ok(saved));
    w.save(draft("Alex", "Alex Example", "alex@example.com", true));
    assert_eq!(w.st().modal, None);
    assert_eq!(w.toasts(), [SAVED_OVERRIDDEN]);
}

#[test]
fn an_unreadable_global_config_after_a_save_is_not_called_an_override() {
    let w = started();
    w.open();
    let mut saved = crate::test_support::apply_profile_edit(
        &fake_profile(),
        &draft("Alex", "Alex Example", "alex@example.com", true),
    );
    saved.global = crate::profile::GitIdentity::default();
    w.bridge().lock().profile.next_save = Some(Ok(saved));
    w.save(draft("Alex", "Alex Example", "alex@example.com", true));
    assert_eq!(w.toasts(), [SAVED_SYNCED]);
}

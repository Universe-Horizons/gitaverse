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
        gitconfig_sync: sync,
        ..ProfileEdit::default()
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

// --- The SSH key pair (separate halves, the key list, Browse…, the file checks) ---

mod ssh {
    use super::*;
    use crate::profile::{
        GPG_SIGNING_NEEDS_KEY, NOT_THE_SAME_KEY, PRIVATE_IS_PUBLIC, SigningChoice, SshFieldNote,
        SshKeyFileKind, SshKeyRole,
    };
    use crate::test_support::{FAKE_HOME, fake_ssh_keys};

    fn key(name: &str) -> String {
        format!("{FAKE_HOME}/.ssh/{name}")
    }

    fn ssh(w: &World) -> crate::profile::ProfileSshState {
        w.st().profile.ssh.clone()
    }

    fn opened() -> World {
        let w = started();
        w.open();
        w
    }

    /// A draft with the store's SSH fields, as the dialog assembles it.
    fn draft_now(w: &World) -> ProfileEdit {
        let d = ssh(w).draft;
        ProfileEdit {
            ssh_private_key: d.private_key,
            ssh_public_key: d.public_key,
            signing: d.signing,
            ..draft("Alex", "Alex Example", "alex@example.com", true)
        }
    }

    fn pick(w: &World, role: SshKeyRole, answer: crate::bridge::BridgeResult<Option<String>>) {
        w.bridge().lock().profile.picked_file.push_back(answer);
        w.store.browse_ssh_key(role);
        w.ex.settle();
    }

    #[test]
    fn the_editor_loads_the_key_list() {
        let w = opened();
        assert_eq!(ssh(&w).keys, Some(fake_ssh_keys()));
        assert_eq!(ssh(&w).keys_error, None);
    }

    #[test]
    fn a_failed_key_list_shows_its_message() {
        let w = started();
        w.bridge().lock().profile.ssh_keys = Err(bridge_error("Io", "Permission denied"));
        w.open();
        assert_eq!(ssh(&w).keys_error.as_deref(), Some("Permission denied"));
        assert_eq!(ssh(&w).keys, Some(Vec::new()));
    }

    #[test]
    fn choosing_a_key_fills_both_halves_and_checks_them() {
        let w = opened();
        w.store.choose_ssh_key(Some(0));
        w.ex.settle();
        let st = ssh(&w);
        assert_eq!(st.draft.private_key, key("id_ed25519"));
        assert_eq!(st.draft.public_key, key("id_ed25519.pub"));
        assert!(st.draft.touched);
        assert_eq!(
            st.public_note,
            Some(SshFieldNote::status(
                "id_ed25519.pub · ssh-ed25519 · alex@example.com"
            ))
        );
        assert_eq!(
            st.private_note,
            Some(SshFieldNote::status("Private key found: id_ed25519."))
        );
        w.store.choose_ssh_key(None);
        w.ex.settle();
        assert_eq!(ssh(&w).draft.private_key, "");
        assert_eq!(ssh(&w).draft.public_key, "");
    }

    #[test]
    fn choosing_a_public_only_key_clears_the_private_half() {
        let w = opened();
        w.store.choose_ssh_key(Some(0));
        w.store.choose_ssh_key(Some(1));
        w.ex.settle();
        assert_eq!(ssh(&w).draft.private_key, "");
        assert_eq!(ssh(&w).draft.public_key, key("work.pub"));
    }

    #[test]
    fn browse_private_fills_the_public_half_from_the_file_next_to_it() {
        let w = opened();
        pick(&w, SshKeyRole::Private, Ok(Some(key("id_ed25519"))));
        let st = ssh(&w);
        assert_eq!(st.draft.private_key, key("id_ed25519"));
        assert_eq!(st.draft.public_key, key("id_ed25519.pub"));
        assert_eq!(st.draft.auto_filled, Some(SshKeyRole::Public));
        assert_eq!(
            st.public_note,
            Some(SshFieldNote::status(
                "Filled the public key from the file next to it."
            ))
        );
        assert_eq!(st.browsing, None);
        let calls = w.bridge().lock().profile.pick_file_calls.clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].title, "Choose your SSH private key");
        assert_eq!(calls[0].accept, "Choose");
        assert_eq!(calls[0].near, None);
    }

    #[test]
    fn browse_public_fills_the_private_half_and_starts_near_the_field() {
        let w = opened();
        w.store
            .edit_ssh_key_path(SshKeyRole::Public, key("old.pub"));
        pick(&w, SshKeyRole::Public, Ok(Some(key("id_ed25519.pub"))));
        // The public field held a typed value, but the private one was empty: it is filled.
        assert_eq!(ssh(&w).draft.private_key, key("id_ed25519"));
        let calls = w.bridge().lock().profile.pick_file_calls.clone();
        assert_eq!(calls[0].title, "Choose your SSH public key (.pub)");
        assert_eq!(calls[0].near, Some(key("old.pub")));
    }

    #[test]
    fn a_filled_half_follows_the_next_pick_but_a_typed_one_is_kept() {
        let w = opened();
        let other = key("other");
        {
            let mut b = w.bridge().lock();
            b.profile.add_ssh_file(&other, SshKeyFileKind::PrivateKey);
            b.profile
                .add_ssh_file(&format!("{other}.pub"), SshKeyFileKind::PublicKey);
            b.profile.add_siblings(&other, &format!("{other}.pub"));
        }
        pick(&w, SshKeyRole::Private, Ok(Some(key("id_ed25519"))));
        pick(&w, SshKeyRole::Private, Ok(Some(other.clone())));
        assert_eq!(ssh(&w).draft.public_key, format!("{other}.pub"));
        // Typed by the user: the next pick leaves it alone.
        w.store
            .edit_ssh_key_path(SshKeyRole::Public, "/typed/by/me.pub".to_owned());
        pick(&w, SshKeyRole::Private, Ok(Some(key("id_ed25519"))));
        assert_eq!(ssh(&w).draft.public_key, "/typed/by/me.pub");
        assert_eq!(ssh(&w).draft.auto_filled, None);
    }

    #[test]
    fn cancelling_the_picker_changes_nothing() {
        let w = opened();
        let before = ssh(&w).draft;
        pick(&w, SshKeyRole::Private, Ok(None));
        assert_eq!(ssh(&w).draft, before);
        assert_eq!(ssh(&w).browsing, None);
        assert!(w.bridge().lock().profile.inspect_calls.is_empty());
    }

    #[test]
    fn a_picker_that_cannot_open_leaves_a_note() {
        let w = opened();
        pick(
            &w,
            SshKeyRole::Public,
            Err(bridge_error("Unavailable", "no file chooser portal")),
        );
        let note = ssh(&w).public_note.unwrap();
        assert!(note.problem);
        // A plain sentence: the reason stays out of the window.
        assert_eq!(note.message, crate::store::profile::NO_PICKER_NOTE);
        assert!(!note.message.contains("portal"));
    }

    #[test]
    fn the_public_picker_offers_pub_files_first_and_the_private_one_every_file() {
        let w = opened();
        pick(&w, SshKeyRole::Public, Ok(None));
        pick(&w, SshKeyRole::Private, Ok(None));
        let calls = w.bridge().lock().profile.pick_file_calls.clone();
        let public: Vec<_> = calls[0]
            .filters
            .iter()
            .map(|f| f.patterns.clone())
            .collect();
        assert_eq!(public, [vec!["*.pub".to_owned()], vec!["*".to_owned()]]);
        assert_eq!(calls[1].filters, []);
    }

    #[test]
    fn a_pick_beside_a_chosen_half_of_another_key_warns_at_once() {
        let w = opened();
        let work = key("work_key");
        {
            let mut b = w.bridge().lock();
            b.profile.add_ssh_file(&work, SshKeyFileKind::PrivateKey);
            b.profile
                .mismatched
                .push((work.clone(), key("id_ed25519.pub")));
        }
        w.store.choose_ssh_key(Some(0));
        w.ex.settle();
        pick(&w, SshKeyRole::Private, Ok(Some(work.clone())));
        let st = ssh(&w);
        // The chosen public half stays, and the mismatch shows before Save.
        assert_eq!(st.draft.public_key, key("id_ed25519.pub"));
        assert_eq!(
            st.public_note,
            Some(SshFieldNote::problem(NOT_THE_SAME_KEY))
        );
        let last = w.bridge().lock().profile.inspect_calls.last().cloned();
        assert_eq!(last, Some((Some(work), Some(key("id_ed25519.pub")))));
    }

    #[test]
    fn browse_without_a_bridge_toasts() {
        let w = world(None);
        w.store.browse_ssh_key(SshKeyRole::Private);
        assert_eq!(w.toasts(), [crate::store::profile::NO_FILE_PICKER]);
    }

    #[test]
    fn a_second_browse_waits_for_the_first() {
        let w = opened();
        w.store.update(|s| {
            s.profile.ssh.browsing = Some(SshKeyRole::Private);
            true
        });
        w.store.browse_ssh_key(SshKeyRole::Public);
        w.ex.settle();
        assert!(w.bridge().lock().profile.pick_file_calls.is_empty());
    }

    #[test]
    fn a_profile_with_only_the_pub_gets_its_private_key_filled_on_open() {
        let w = started();
        let mut view = fake_profile();
        view.ssh_public_key = Some(key("id_ed25519.pub"));
        view.signing = SigningChoice::SshKey;
        w.bridge().lock().profile.view = Ok(view);
        w.ex.run(w.store.load_profile());
        w.open();
        let st = ssh(&w);
        assert_eq!(st.draft.private_key, key("id_ed25519"));
        assert_eq!(st.draft.auto_filled, Some(SshKeyRole::Private));
        assert_eq!(st.draft.signing, SigningChoice::SshKey);
    }

    #[test]
    fn a_saved_tilde_path_becomes_the_full_path_on_open_and_matches_the_list() {
        let w = started();
        let mut view = fake_profile();
        view.ssh_public_key = Some("~/.ssh/id_ed25519.pub".to_owned());
        view.signing = SigningChoice::SshKey;
        w.bridge().lock().profile.view = Ok(view);
        w.ex.run(w.store.load_profile());
        w.open();
        let st = ssh(&w);
        assert_eq!(st.draft.public_key, key("id_ed25519.pub"));
        assert_eq!(st.draft.private_key, key("id_ed25519"));
        assert_eq!(crate::profile::selected_ssh_key(&st), Some(0));
        // The line under "Signing key" names what Save writes: the .pub next to the key.
        assert_eq!(
            crate::profile::ssh_signing_value(&st.draft.private_key, &st.draft.public_key),
            Some(key("id_ed25519.pub"))
        );
    }

    #[test]
    fn a_saved_pair_is_checked_on_open() {
        let w = started();
        let mut view = fake_profile();
        view.ssh_private_key = Some("~/.ssh/gone".to_owned());
        view.ssh_public_key = Some(key("id_ed25519.pub"));
        view.signing = SigningChoice::SshKey;
        w.bridge().lock().profile.view = Ok(view);
        w.ex.run(w.store.load_profile());
        w.open();
        let st = ssh(&w);
        assert_eq!(
            st.private_note,
            Some(SshFieldNote::problem("No file at this path."))
        );
        // A missing file keeps its full path, so the note names where Gitaverse looked.
        assert_eq!(st.draft.private_key, key("gone"));
        assert!(!st.draft.touched);
    }

    #[test]
    fn a_pub_in_the_private_field_never_reaches_the_bridge() {
        let w = opened();
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, key("id_ed25519.pub"));
        w.save(draft_now(&w));
        assert_eq!(
            w.st().profile.error,
            Some(ProfileSaveError::at(
                ProfileField::SshPrivateKey,
                PRIVATE_IS_PUBLIC
            ))
        );
        assert!(w.bridge().lock().profile.inspect_calls.is_empty());
        assert!(w.bridge().lock().profile.saves.is_empty());
    }

    #[test]
    fn a_missing_file_blocks_the_save_at_its_field() {
        let w = opened();
        w.store.edit_ssh_key_path(SshKeyRole::Private, key("gone"));
        w.store.set_signing(SigningChoice::SshKey);
        w.save(draft_now(&w));
        let s = w.st();
        assert_eq!(
            s.profile.error,
            Some(ProfileSaveError::at(
                ProfileField::SshPrivateKey,
                "No file at this path."
            ))
        );
        assert!(!s.profile.saving);
        assert_eq!(s.modal, Some(Modal::Profile));
        assert!(w.bridge().lock().profile.saves.is_empty());
    }

    #[test]
    fn a_missing_file_does_not_block_a_save_that_signs_with_nothing() {
        let w = opened();
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, "~/.ssh/gone".to_owned());
        w.save(draft_now(&w));
        let saves = w.bridge().lock().profile.saves.clone();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].1.ssh_private_key, key("gone"));
        assert_eq!(saves[0].1.signing, SigningChoice::None);
        assert_eq!(w.st().profile.error, None);
    }

    #[test]
    fn halves_of_two_keys_block_the_save_at_the_public_field() {
        let w = opened();
        w.bridge()
            .lock()
            .profile
            .mismatched
            .push((key("id_ed25519"), key("work.pub")));
        w.bridge()
            .lock()
            .profile
            .add_ssh_file(&key("work.pub"), SshKeyFileKind::PublicKey);
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, key("id_ed25519"));
        w.store
            .edit_ssh_key_path(SshKeyRole::Public, key("work.pub"));
        w.store.set_signing(SigningChoice::SshKey);
        w.save(draft_now(&w));
        assert_eq!(
            w.st().profile.error,
            Some(ProfileSaveError::at(
                ProfileField::SshPublicKey,
                NOT_THE_SAME_KEY
            ))
        );
        assert!(w.bridge().lock().profile.saves.is_empty());
    }

    #[test]
    fn a_save_sends_the_resolved_absolute_paths() {
        let w = opened();
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, "~/.ssh/id_ed25519".to_owned());
        w.store
            .edit_ssh_key_path(SshKeyRole::Public, "~/.ssh/id_ed25519.pub".to_owned());
        w.store.set_signing(SigningChoice::SshKey);
        w.save(draft_now(&w));
        let saves = w.bridge().lock().profile.saves.clone();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].1.ssh_private_key, key("id_ed25519"));
        assert_eq!(saves[0].1.ssh_public_key, key("id_ed25519.pub"));
        assert_eq!(saves[0].1.signing, SigningChoice::SshKey);
        assert_eq!(w.st().modal, None);
    }

    #[test]
    fn a_failing_check_does_not_block_the_save() {
        let w = opened();
        w.bridge().lock().profile.inspect_error = Some(bridge_error("Unsupported", "no core"));
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, key("anything"));
        w.save(draft_now(&w));
        let saves = w.bridge().lock().profile.saves.clone();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].1.ssh_private_key, key("anything"));
    }

    #[test]
    fn set_signing_clears_a_signing_error() {
        let w = opened();
        w.store.set_signing(SigningChoice::GpgKey);
        w.save(draft_now(&w));
        assert_eq!(
            w.st().profile.error,
            Some(ProfileSaveError::at(
                ProfileField::SigningKey,
                GPG_SIGNING_NEEDS_KEY
            ))
        );
        w.store.set_signing(SigningChoice::None);
        assert_eq!(w.st().profile.error, None);
        assert_eq!(ssh(&w).draft.signing, SigningChoice::None);
    }

    #[test]
    fn typing_clears_the_fields_note_and_its_save_error() {
        let w = opened();
        w.store.edit_ssh_key_path(SshKeyRole::Private, key("gone"));
        w.store.set_signing(SigningChoice::SshKey);
        w.save(draft_now(&w));
        assert!(w.st().profile.error.is_some());
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, key("id_ed25519"));
        assert_eq!(w.st().profile.error, None);
        assert_eq!(ssh(&w).private_note, None);
    }

    #[test]
    fn an_answer_to_an_older_check_is_dropped() {
        let w = opened();
        w.store.edit_ssh_key_path(SshKeyRole::Private, key("gone"));
        w.store.check_ssh_files();
        // The user types again before the answer is handled.
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, key("id_ed25519"));
        w.ex.settle();
        assert_eq!(ssh(&w).private_note, None);
    }

    #[test]
    fn a_reload_of_the_profile_leaves_changed_fields_alone() {
        let w = opened();
        w.store
            .edit_ssh_key_path(SshKeyRole::Private, key("id_ed25519"));
        let mut view = fake_profile();
        view.display_name = "Renamed".to_owned();
        w.bridge().lock().profile.view = Ok(view);
        w.ex.run(w.store.load_profile());
        assert_eq!(ssh(&w).draft.private_key, key("id_ed25519"));
    }

    #[test]
    fn closing_the_editor_clears_the_notes() {
        let w = opened();
        w.store.choose_ssh_key(Some(0));
        w.ex.settle();
        w.store.close_profile_editor();
        assert_eq!(ssh(&w).public_note, None);
        assert_eq!(ssh(&w).browsing, None);
    }
}

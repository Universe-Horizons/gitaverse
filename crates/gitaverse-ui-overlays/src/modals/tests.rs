//! Which dialog shows, its title (the accessible name), and the dialogs' data (TS
//! `Modals.tsx`).

use gitaverse_ui_model::demo::{lane, short_sha};
use gitaverse_ui_model::{
    Callback, Confirm, CredentialKind, CredentialPrompt, Modal, RebaseAction, ResetMode,
    initial_state,
};
use gitaverse_ui_theme::Theme;

use super::*;

fn confirm(title: &str) -> Confirm {
    Confirm {
        title: title.to_owned(),
        body: String::new(),
        lost: Vec::new(),
        label: "OK".to_owned(),
        danger: false,
        undoable: true,
        run: Callback::new(|| {}),
        alternative: None,
    }
}

#[test]
fn the_confirmation_comes_first() {
    let mut s = initial_state(false);
    assert_eq!(Dialog::of(&s), None);
    assert_eq!(dialog_title(&s), None);
    s.modal = Some(Modal::Keys);
    assert_eq!(Dialog::of(&s), Some(Dialog::Modal(Modal::Keys)));
    s.confirm = Some(confirm("Discard changes to lanes.ts?"));
    assert_eq!(Dialog::of(&s), Some(Dialog::Confirm));
    assert_eq!(
        dialog_title(&s).as_deref(),
        Some("Discard changes to lanes.ts?")
    );
    assert_eq!(Dialog::Confirm.name(), "confirm");
}

#[test]
fn every_dialog_is_named_by_its_title() {
    let mut s = initial_state(false);
    let title = |s: &AppState, m: Modal| {
        let mut s = s.clone();
        s.modal = Some(m);
        dialog_title(&s).unwrap_or_default()
    };
    s.ir_lane = lane::MINIMAP;
    s.ir_onto = lane::DEVELOP;
    assert_eq!(
        title(&s, Modal::InteractiveRebase),
        "Interactive rebase feature/graph-minimap onto develop"
    );
    assert_eq!(
        title(&s, Modal::ForcePush),
        "Force push develop with lease?"
    );
    assert_eq!(
        title(&s, Modal::PushUpstream),
        "Push to a new remote branch"
    );
    assert_eq!(title(&s, Modal::Reset), "Reset develop to");
    s.co_target = Some(lane::MAIN);
    assert_eq!(title(&s, Modal::Checkout), "Checkout main");
    let id = s.commits[0].id.clone();
    s.branch_at = Some(id.clone());
    assert_eq!(
        title(&s, Modal::Branch),
        format!("Create branch at {}", short_sha(&id))
    );
    assert_eq!(title(&s, Modal::Keys), "Keyboard shortcuts");
    assert_eq!(title(&s, Modal::Clone), "Clone a repository");
    assert_eq!(title(&s, Modal::PullRequest), "Create pull request");

    // The credential dialog shows only with a prompt.
    assert_eq!(title(&s, Modal::Credential), "");
    s.credential = Some(CredentialPrompt {
        request_id: "q1".to_owned(),
        kind: CredentialKind::Password,
        prompt: "Password".to_owned(),
        host: None,
        username: None,
    });
    assert_eq!(title(&s, Modal::Credential), "Sign in");
    if let Some(p) = &mut s.credential {
        p.host = Some("git.example.com".to_owned());
    }
    assert_eq!(title(&s, Modal::Credential), "Sign in to git.example.com");
    if let Some(p) = &mut s.credential {
        p.kind = CredentialKind::HostKey;
    }
    assert_eq!(title(&s, Modal::Credential), "Trust this host?");
}

#[test]
fn dialog_names_are_stable() {
    let names: Vec<&str> = [
        Modal::InteractiveRebase,
        Modal::ForcePush,
        Modal::PushUpstream,
        Modal::Reset,
        Modal::Checkout,
        Modal::Branch,
        Modal::Keys,
        Modal::Clone,
        Modal::PullRequest,
        Modal::Credential,
    ]
    .into_iter()
    .map(|m| Dialog::Modal(m).name())
    .collect();
    assert_eq!(
        names,
        [
            "ir",
            "force",
            "push-upstream",
            "reset",
            "checkout",
            "branch",
            "keys",
            "clone",
            "pr",
            "credential"
        ]
    );
}

#[test]
fn reset_modes_explain_what_is_lost() {
    let modes = reset_modes(2, 3);
    assert_eq!(modes[0].0, ResetMode::Soft);
    assert_eq!(modes[1].1, "Mixed");
    assert_eq!(
        modes[2].2,
        "Moves the branch and discards 5 sets of changes (3 commits, 2 working files)."
    );
}

#[test]
fn the_shortcut_sheet_lists_every_group() {
    let titles: Vec<&str> = KEY_GROUPS.iter().map(|g| g.0).collect();
    assert_eq!(
        titles,
        [
            "Navigate",
            "Stage & commit",
            "Branches",
            "Interactive rebase",
            "Layout",
            "Imagination"
        ]
    );
    assert_eq!(KEY_GROUPS.iter().map(|g| g.1.len()).sum::<usize>(), 48);
    assert_eq!(KEY_GROUPS[4].1[2], ("Ctrl L", "Toggle bottom pane"));
    assert_eq!(KEY_GROUPS[4].1[4], ("Ctrl /", "This sheet"));
    // Rust addition (F-197): Architecture, with the side-panel keys.
    assert_eq!(KEY_GROUPS[4].1[3], ("Ctrl Shift A", "Architecture"));
    // Rust additions: moving between branches.
    assert!(KEY_GROUPS[0].1.contains(&("Ctrl G", "Go to branch")));
    assert_eq!(
        KEY_GROUPS[0].1[..5],
        [
            ("J / K", "Next older / newer commit"),
            ("Shift J / K", "The same on its branch"),
            ("H / L", "Lane on the left / right"),
            ("Home / End", "Branch's newest / oldest commit"),
            ("Ctrl Home / End", "Newest / oldest commit"),
        ]
    );
    assert!(
        KEY_GROUPS[0]
            .1
            .contains(&("Wheel / Shift wheel", "Time / branches"))
    );
    assert!(
        KEY_GROUPS[2]
            .1
            .contains(&("Click branch", "Go to its newest commit"))
    );
    // Rust addition: Imagination's canvas keys, from the view model's map.
    assert_eq!(KEY_GROUPS[5].1[0], ("Ctrl Shift D", "Open Imagination"));
}

#[test]
fn rebase_actions_are_coloured() {
    let t = Theme::DARK;
    assert_eq!(action_color(RebaseAction::Pick, &t), t.text);
    assert_eq!(action_color(RebaseAction::Reword, &t), t.accent);
    assert_eq!(action_color(RebaseAction::Squash, &t), t.warn);
    assert_eq!(action_color(RebaseAction::Fixup, &t), t.warn);
    assert_eq!(action_color(RebaseAction::Drop, &t), t.del);
    assert_eq!(
        action_color(RebaseAction::Edit, &t),
        gitaverse_ui_theme::palette::LANE_COLORS[0]
    );
}

// ------------------------------------------------------------------ profile editor

#[test]
fn the_profile_dialog_is_named_and_titled() {
    let mut s = initial_state(false);
    s.modal = Some(Modal::Profile);
    assert_eq!(Dialog::of(&s), Some(Dialog::Modal(Modal::Profile)));
    assert_eq!(
        dialog_title(&s).as_deref(),
        Some("Profile and git identity")
    );
    assert_eq!(Dialog::Modal(Modal::Profile).name(), "profile");
}

#[test]
fn the_profile_fields_have_their_names() {
    use gitaverse_ui_model::ProfileField as F;
    assert_eq!(profile_field_label(F::DisplayName), "Display name");
    assert_eq!(profile_field_label(F::GitName), "Name (user.name)");
    assert_eq!(profile_field_label(F::GitEmail), "Email (user.email)");
    assert_eq!(
        profile_field_label(F::SigningKey),
        "GPG key id (user.signingkey)"
    );
    assert_eq!(
        profile_field_label(F::Sync),
        "Use this identity for git (writes your global git config)"
    );
    // The SSH key fields: a short label under the "SSH key" heading, a name that stands alone.
    for (f, label, name) in [
        (F::SshKey, "Key in ~/.ssh", "SSH key in ~/.ssh"),
        (F::SshPrivateKey, "Private key", "SSH private key"),
        (
            F::SshPublicKey,
            "Public key (.pub)",
            "SSH public key (.pub)",
        ),
        (F::Signing, "Signing key", "Signing key"),
        (
            F::SigningKey,
            "GPG key id (user.signingkey)",
            "GPG key id (user.signingkey)",
        ),
    ] {
        assert_eq!(profile_field_label(f), label);
        assert_eq!(profile_field_name(f), name);
    }
}

#[test]
fn the_profile_dialog_key_follows_the_load_state() {
    let mut s = initial_state(false);
    s.modal = Some(Modal::Profile);
    assert_eq!(dialog_key(&s).as_deref(), Some("profile:loading"));
    s.profile.view = Some(gitaverse_ui_model::test_support::fake_profile());
    assert_eq!(dialog_key(&s).as_deref(), Some("profile:default"));
}

#[test]
fn the_sync_explanation_says_what_git_uses() {
    use gitaverse_ui_model::GitIdentity;
    let global = GitIdentity {
        name: Some("Alex Example".to_owned()),
        email: Some("alex@example.com".to_owned()),
        signing_key: None,
    };
    let on = profile_sync_text(true, &global);
    assert_eq!(on, SYNC_ON_TEXT);
    assert!(on.starts_with(
        "Gitaverse writes user.name, user.email, user.signingkey and, for an SSH key, gpg.format"
    ));
    assert!(on.ends_with("A signing key of None removes user.signingkey."));
    assert_eq!(
        profile_sync_text(false, &global),
        "Your global git config is left as it is. Commits use: Alex Example <alex@example.com>"
    );
    let refuse = "not set. git will refuse to commit until a name and email are set.";
    let none = profile_sync_text(false, &GitIdentity::default());
    assert_eq!(
        none,
        format!("Your global git config is left as it is. Commits use: {refuse}")
    );
    let name_only = GitIdentity {
        email: None,
        ..global.clone()
    };
    assert!(profile_sync_text(false, &name_only).ends_with(&format!("email {refuse}")));
    let email_only = GitIdentity {
        name: None,
        ..global
    };
    assert!(profile_sync_text(false, &email_only).ends_with(&format!("name {refuse}")));
}

#[test]
fn a_changed_global_identity_is_called_out_while_the_sync_is_on() {
    use gitaverse_ui_model::GitIdentity;
    let id = |name: Option<&str>, email: Option<&str>| GitIdentity {
        name: name.map(str::to_owned),
        email: email.map(str::to_owned),
        signing_key: None,
    };
    let draft = id(Some("Alex Example"), Some("alex@example.com"));
    let changed = id(Some("Alex Example"), Some("alex@new.example"));
    assert_eq!(
        profile_replace_text(true, &draft, &changed).as_deref(),
        Some(
            "Your global git config now uses Alex Example <alex@new.example>. Saving replaces \
             it with the identity above."
        )
    );
    // Off: nothing is written, the OFF text already says what git uses.
    assert_eq!(profile_replace_text(false, &draft, &changed), None);
    // The same name and email (a different signing key does not count).
    let same = GitIdentity {
        signing_key: Some("ABC".to_owned()),
        ..draft.clone()
    };
    assert_eq!(profile_replace_text(true, &draft, &same), None);
    // Nothing set globally: nothing is replaced.
    assert_eq!(
        profile_replace_text(true, &draft, &GitIdentity::default()),
        None
    );
    assert_eq!(
        profile_replace_text(true, &draft, &id(None, Some("alex@new.example"))).as_deref(),
        Some(
            "Your global git config now uses <alex@new.example>, with no name. Saving replaces \
             it with the identity above."
        )
    );
}

#[test]
fn a_repository_identity_is_called_out() {
    use gitaverse_ui_model::RepoIdentityOverride;
    let both = RepoIdentityOverride {
        name: Some("Alex Work".to_owned()),
        email: Some("alex@work.example".to_owned()),
    };
    assert_eq!(
        profile_repo_text("shop", &both).as_deref(),
        Some(
            "In shop, commits use Alex Work <alex@work.example> from the repository's own config."
        )
    );
    let email = RepoIdentityOverride {
        name: None,
        email: Some("alex@work.example".to_owned()),
    };
    assert_eq!(
        profile_repo_text("shop", &email).as_deref(),
        Some("In shop, commits use the email alex@work.example from the repository's own config.")
    );
    let neither = RepoIdentityOverride {
        name: None,
        email: None,
    };
    assert_eq!(profile_repo_text("shop", &neither), None);
}

#[test]
fn errors_without_a_field_go_under_the_check_box() {
    use gitaverse_ui_model::{ProfileField, ProfileSaveError};
    let e = ProfileSaveError {
        field: None,
        message: "Could not write the git config.".to_owned(),
    };
    assert_eq!(profile_error_slot(&e), ProfileField::Sync);
    let e = ProfileSaveError {
        field: Some(ProfileField::GitEmail),
        message: String::new(),
    };
    assert_eq!(profile_error_slot(&e), ProfileField::GitEmail);
}

/// The profile editor on GPUI's headless test platform: the modal layer alone over a store
/// with the fake bridge (its profile is the fictional "Alex Example").
mod profile_views {
    use std::sync::Arc;
    use std::time::Duration;

    use gitaverse_testing::FakeClock;
    use gitaverse_ui_model::demo::DEMO_NOW;
    use gitaverse_ui_model::test_support::FakeBridge;
    use gitaverse_ui_model::{
        AppStore, GitBridge, Modal, ProfileEdit, ProfileField, ProfileSaveError, SigningChoice,
        SshKeyRole, StoreDeps, ThemeKind,
    };
    use gitaverse_ui_theme::StoreHandle;
    use gpui::{
        AppContext as _, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke,
        Modifiers, ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext,
        Window, div, px, size,
    };
    use gpui_component::input::InputState;

    use super::super::Modals;

    struct Root {
        modals: Entity<Modals>,
    }

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
            div().relative().size_full().child(self.modals.clone())
        }
    }

    struct Win<'a> {
        store: Arc<AppStore>,
        bridge: Arc<FakeBridge>,
        modals: Entity<Modals>,
        window: &'a mut VisualTestContext,
    }

    fn open(cx: &mut TestAppContext) -> Win<'_> {
        let bridge = FakeBridge::new();
        let clock = FakeClock::starting_at(
            Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
            Duration::ZERO,
        );
        let ex = cx.executor();
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(clock),
            bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
            spawn: Arc::new(move |f| ex.spawn(f).detach()),
        });
        cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
        let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
        let (root, window) = cx.add_window_view(move |_, cx| Root {
            modals: cx.new(|cx| Modals::new(handle, cx)),
        });
        window.simulate_resize(size(px(1440.0), px(900.0)));
        let modals = root.read_with(window, |r, _| r.modals.clone());
        let mut w = Win {
            store,
            bridge,
            modals,
            window,
        };
        w.settle();
        w
    }

    fn leak(s: &str) -> &'static str {
        Box::leak(s.to_owned().into_boxed_str())
    }

    impl Win<'_> {
        fn settle(&mut self) {
            for _ in 0..3 {
                self.window.run_until_parked();
            }
        }

        fn has(&mut self, selector: &str) -> bool {
            self.window.debug_bounds(leak(selector)).is_some()
        }

        fn click(&mut self, selector: &str) {
            let b = self
                .window
                .debug_bounds(leak(selector))
                .unwrap_or_else(|| panic!("no element {selector}"));
            self.window.simulate_click(b.center(), Modifiers::none());
            self.settle();
        }

        fn field(&mut self, name: &str) -> Entity<InputState> {
            self.modals
                .read_with(self.window, |m, _| m.text_field(name))
                .unwrap_or_else(|| panic!("no field {name}"))
        }

        fn value(&mut self, name: &str) -> String {
            let input = self.field(name);
            input.read_with(self.window, |i, _| i.value().to_string())
        }

        fn is_focused(&mut self, name: &str) -> bool {
            let input = self.field(name);
            self.window.update(|window, cx| {
                gpui::Focusable::focus_handle(input.read(cx), cx).contains_focused(window, cx)
            })
        }

        /// Replaces the text of field `name` with `text`, typed.
        fn type_into(&mut self, name: &str, text: &str) {
            let input = self.field(name);
            self.window.update(|window, cx| {
                input.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.select_all(window, cx);
                });
            });
            self.settle();
            self.window.simulate_input(text);
            self.settle();
        }

        fn press(&mut self, key: &str) {
            let keystroke = Keystroke::parse(key).unwrap();
            self.window.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            self.window.simulate_event(KeyUpEvent { keystroke });
            self.settle();
        }

        fn draft(&mut self) -> Option<ProfileEdit> {
            let modals = self.modals.clone();
            self.window
                .update(|_, cx| modals.read(cx).profile_draft(cx))
        }

        fn editor(&mut self) {
            self.store.open_profile_editor();
            self.settle();
            assert!(self.has("dialog-profile"));
        }
    }

    #[gpui::test]
    fn the_fields_start_from_the_profile_and_the_name_has_focus(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert_eq!(w.value("profile-name"), "Alex Example");
        assert_eq!(w.value("profile-git-name"), "Alex Example");
        assert_eq!(w.value("profile-git-email"), "alex@example.com");
        assert_eq!(w.value("profile-signing-key"), "");
        assert!(w.is_focused("profile-name"));
        assert!(w.has("check-profile-sync"));
        assert!(w.has("profile-sync-text-on"));
        // The avatar preview follows the display name as it is typed.
        assert!(w.has("profile-avatar-AE"));
        w.type_into("profile-name", "Sam Sample");
        assert!(w.has("profile-avatar-SS"));
    }

    #[gpui::test]
    fn save_sends_the_draft_closes_and_confirms(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.type_into("profile-name", "Alex Q. Example");
        w.store.set_signing(SigningChoice::GpgKey);
        w.settle();
        w.type_into("profile-signing-key", "ABCDEF12");
        let want = ProfileEdit {
            display_name: "Alex Q. Example".to_owned(),
            git_name: "Alex Example".to_owned(),
            git_email: "alex@example.com".to_owned(),
            signing_key: "ABCDEF12".to_owned(),
            signing: SigningChoice::GpgKey,
            gitconfig_sync: true,
            ..ProfileEdit::default()
        };
        assert_eq!(w.draft(), Some(want.clone()));
        w.click("button-profile-save");
        assert_eq!(
            w.bridge.lock().profile.saves,
            [("default".to_owned(), want)]
        );
        let s = w.store.state();
        assert_eq!(s.modal, None);
        assert_eq!(
            s.profile.view.as_ref().map(|v| v.display_name.as_str()),
            Some("Alex Q. Example")
        );
        assert!(
            s.toasts
                .iter()
                .any(|t| t.msg == "Profile saved and written to your global git config"),
            "{:?}",
            s.toasts
        );
        assert!(!w.has("dialog-profile"));
    }

    #[gpui::test]
    fn enter_in_a_field_saves(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.type_into("profile-git-email", "alex@work.example");
        w.press("enter");
        let saves = w.bridge.lock().profile.saves.clone();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].1.git_email, "alex@work.example");
        assert_eq!(w.store.state().modal, None);
    }

    #[gpui::test]
    fn a_global_identity_changed_outside_gitaverse_is_shown_before_saving(cx: &mut TestAppContext) {
        let mut w = open(cx);
        // `git config --global user.email …` ran since the profile was saved.
        let mut changed = gitaverse_ui_model::test_support::fake_profile();
        changed.global.email = Some("alex@new.example".to_owned());
        w.bridge.lock().profile.view = Ok(changed);
        w.editor();
        assert!(w.has("profile-global-replaced"));
        // Off: nothing is replaced.
        w.click("check-profile-sync");
        assert!(!w.has("profile-global-replaced"));
        w.click("check-profile-sync");
        assert!(w.has("profile-global-replaced"));
        // Typing the global email makes the draft match: nothing to call out.
        w.type_into("profile-git-email", "alex@new.example");
        assert!(!w.has("profile-global-replaced"));
    }

    #[gpui::test]
    fn the_matching_global_identity_needs_no_note(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert!(w.has("profile-sync-text-on"));
        assert!(!w.has("profile-global-replaced"));
    }

    #[gpui::test]
    fn turning_the_sync_off_explains_what_git_uses(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert!(w.has("profile-sync-text-on"));
        w.click("check-profile-sync");
        assert!(w.has("profile-sync-text-off"));
        assert!(!w.has("profile-sync-text-on"));
        assert_eq!(w.draft().map(|d| d.gitconfig_sync), Some(false));
        w.click("button-profile-save");
        let s = w.store.state();
        assert!(
            s.toasts.iter().any(|t| t.msg == "Profile saved"),
            "{:?}",
            s.toasts
        );
    }

    #[gpui::test]
    fn a_save_error_shows_under_its_field_and_takes_the_focus(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.bridge.lock().profile.next_save = Some(Err(ProfileSaveError {
            field: Some(ProfileField::GitEmail),
            message: "Enter a valid email address.".to_owned(),
        }));
        w.click("button-profile-save");
        assert_eq!(w.store.state().modal, Some(Modal::Profile));
        assert!(w.has("profile-error-git-email"));
        assert!(!w.has("profile-error-display-name"));
        assert!(w.is_focused("profile-git-email"));
        // The client-side check: a blank display name never reaches the bridge.
        w.type_into("profile-name", "   ");
        w.click("button-profile-save");
        assert_eq!(w.bridge.lock().profile.saves.len(), 1);
        assert!(w.has("profile-error-display-name"));
        assert!(!w.has("profile-error-git-email"));
        assert!(w.is_focused("profile-name"));
    }

    #[gpui::test]
    fn an_error_without_a_field_shows_under_the_check_box(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.store.update(|s| {
            s.profile.error = Some(ProfileSaveError {
                field: Some(ProfileField::Sync),
                message: "Gitaverse could not write your global git config.".to_owned(),
            });
            true
        });
        w.settle();
        assert!(w.has("profile-error-sync"));
    }

    #[gpui::test]
    fn the_dialog_waits_for_the_profile(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.store.update(|s| {
            s.profile.view = None;
            s.modal = Some(Modal::Profile);
            true
        });
        w.settle();
        assert!(w.has("dialog-profile"));
        assert!(w.has("profile-loading"));
        assert!(w.has("button-profile-save"));
        assert!(
            w.modals
                .read_with(w.window, |m, _| m.text_field("profile-name"))
                .is_none()
        );
        // Save is disabled: a click does nothing.
        w.click("button-profile-save");
        assert_eq!(w.bridge.lock().profile.saves.len(), 0);
        w.store.update(|s| {
            s.profile.load_error = Some("Profiles are not available here.".to_owned());
            true
        });
        w.settle();
        assert!(w.has("profile-load-error"));
        // The profile arrives: the fields are built and the name takes the focus.
        w.store.update(|s| {
            s.profile.load_error = None;
            s.profile.view = Some(gitaverse_ui_model::test_support::fake_profile());
            true
        });
        w.settle();
        assert_eq!(w.value("profile-name"), "Alex Example");
        assert!(w.is_focused("profile-name"));
        w.click("button-profile-cancel");
        assert_eq!(w.store.state().modal, None);
    }

    #[gpui::test]
    fn escape_and_the_backdrop_discard_the_draft(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.type_into("profile-name", "Draft name");
        w.press("escape");
        assert_eq!(w.store.state().modal, None);
        w.editor();
        assert_eq!(w.value("profile-name"), "Alex Example");
        w.window
            .simulate_click(gpui::point(px(5.0), px(5.0)), Modifiers::none());
        w.settle();
        assert_eq!(w.store.state().modal, None);
        assert_eq!(w.bridge.lock().profile.saves.len(), 0);
    }

    #[gpui::test]
    fn the_ssh_key_section_has_its_named_controls(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        for selector in [
            "select-profile-ssh-key",
            "button-profile-browse-private",
            "button-profile-browse-public",
            "select-profile-signing",
            "profile-signing-preview",
            "profile-field-display-name",
        ] {
            assert!(w.has(selector), "{selector}");
        }
        assert_eq!(
            super::super::profile_field_name(ProfileField::SshPrivateKey),
            "SSH private key"
        );
        assert_eq!(
            super::super::profile_field_label(ProfileField::SshPublicKey),
            "Public key (.pub)"
        );
        assert_eq!(
            super::super::browse_name(SshKeyRole::Public),
            "Browse for the SSH public key"
        );
        // The key list was loaded: no status line once keys are listed.
        assert!(!w.has("profile-ssh-keys-status"));
    }

    #[gpui::test]
    fn the_ssh_fields_show_the_stores_draft_and_typing_reaches_it(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert_eq!(w.value("profile-ssh-private"), "");
        w.store.choose_ssh_key(Some(0));
        w.settle();
        assert_eq!(w.value("profile-ssh-private"), "/home/alex/.ssh/id_ed25519");
        assert_eq!(
            w.value("profile-ssh-public"),
            "/home/alex/.ssh/id_ed25519.pub"
        );
        assert!(w.has("profile-note-ssh-public-key"));
        w.type_into("profile-ssh-public", "/home/alex/.ssh/other.pub");
        assert_eq!(
            w.store.state().profile.ssh.draft.public_key,
            "/home/alex/.ssh/other.pub"
        );
        assert_eq!(
            w.draft().map(|d| d.ssh_public_key),
            Some("/home/alex/.ssh/other.pub".to_owned())
        );
    }

    #[gpui::test]
    fn browse_opens_the_file_picker_and_fills_both_halves(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.bridge
            .lock()
            .profile
            .picked_file
            .push_back(Ok(Some("/home/alex/.ssh/id_ed25519".to_owned())));
        w.click("button-profile-browse-private");
        let calls = w.bridge.lock().profile.pick_file_calls.clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].title, "Choose your SSH private key");
        assert_eq!(calls[0].near, None);
        assert_eq!(w.value("profile-ssh-private"), "/home/alex/.ssh/id_ed25519");
        assert_eq!(
            w.value("profile-ssh-public"),
            "/home/alex/.ssh/id_ed25519.pub"
        );
        // The public half's Browse starts near the files already chosen.
        w.click("button-profile-browse-public");
        let calls = w.bridge.lock().profile.pick_file_calls.clone();
        assert_eq!(calls[1].title, "Choose your SSH public key (.pub)");
        assert_eq!(
            calls[1].near.as_deref(),
            Some("/home/alex/.ssh/id_ed25519.pub")
        );
    }

    #[gpui::test]
    fn the_gpg_field_shows_only_for_a_gpg_key(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert!(!w.has("profile-field-signing-key"));
        w.store.set_signing(SigningChoice::GpgKey);
        w.settle();
        assert!(w.has("profile-field-signing-key"));
        w.store.set_signing(SigningChoice::SshKey);
        w.settle();
        assert!(!w.has("profile-field-signing-key"));
        assert!(w.has("profile-signing-preview"));
    }

    #[gpui::test]
    fn an_ssh_key_error_is_an_alert_under_its_field_with_the_focus(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        w.store.update(|s| {
            s.profile.error = Some(ProfileSaveError::at(
                ProfileField::SshPublicKey,
                "This public key does not belong to the private key above.",
            ));
            true
        });
        w.settle();
        assert!(w.has("profile-error-ssh-public-key"));
        assert!(w.is_focused("profile-ssh-public"));
        // A save with a .pub in the private field never reaches the bridge.
        w.type_into("profile-ssh-private", "/home/alex/.ssh/id_ed25519.pub");
        w.click("button-profile-save");
        assert!(w.has("profile-error-ssh-private-key"));
        assert!(w.is_focused("profile-ssh-private"));
        assert_eq!(w.bridge.lock().profile.saves.len(), 0);
    }

    #[gpui::test]
    fn tab_goes_through_the_ssh_fields_in_document_order(cx: &mut TestAppContext) {
        cx.update(crate::focus::bind_keys);
        let mut w = open(cx);
        w.editor();
        let email = w.field("profile-git-email");
        w.window.update(|window, cx| {
            email.update(cx, |state, cx| state.focus(window, cx));
        });
        w.settle();
        // Email, the key list, the private key.
        w.press("tab");
        w.press("tab");
        assert!(w.is_focused("profile-ssh-private"));
        // Its Browse… button, then the public key.
        w.press("tab");
        w.press("tab");
        assert!(w.is_focused("profile-ssh-public"));
    }

    #[gpui::test]
    fn in_a_short_window_the_fields_scroll_and_the_buttons_stay(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.window.simulate_resize(size(px(1000.0), px(600.0)));
        w.editor();
        let save = w
            .window
            .debug_bounds("button-profile-save")
            .expect("the Save button");
        assert!(save.bottom() <= px(600.0), "{save:?}");
        let body = w.window.debug_bounds("profile-body").expect("the body");
        assert!(body.bottom() <= save.top(), "{body:?} {save:?}");
        // The error of a field further down scrolls it into view.
        w.store.update(|s| {
            s.profile.error = Some(ProfileSaveError::at(ProfileField::Sync, "Failed."));
            true
        });
        w.settle();
        let offset = w
            .modals
            .read_with(w.window, |m, _| m.profile_scroll().offset());
        assert!(offset.y < px(0.0), "{offset:?}");
    }

    /// The bounds of `selector` lie inside the scrolling body.
    fn inside_the_body(w: &mut Win<'_>, selector: &str) {
        let body = w.window.debug_bounds("profile-body").expect("the body");
        let it = w.window.debug_bounds(leak(selector)).expect(selector);
        assert!(
            it.top() >= body.top() && it.bottom() <= body.bottom(),
            "{selector}: {it:?} outside {body:?}"
        );
    }

    #[gpui::test]
    fn tab_to_the_check_box_scrolls_it_into_view(cx: &mut TestAppContext) {
        cx.update(crate::focus::bind_keys);
        let mut w = open(cx);
        w.window.simulate_resize(size(px(1000.0), px(600.0)));
        w.editor();
        let email = w.field("profile-git-email");
        w.window.update(|window, cx| {
            email.update(cx, |state, cx| state.focus(window, cx));
        });
        w.settle();
        // The key list, the private key and its Browse…, the public key and its Browse…,
        // "Signing key", the check box.
        for _ in 0..7 {
            w.press("tab");
        }
        inside_the_body(&mut w, "check-profile-sync");
        // Shift+Tab back to "Signing key" keeps it in view too.
        w.press("shift-tab");
        inside_the_body(&mut w, "select-profile-signing");
    }

    #[gpui::test]
    fn choosing_a_gpg_key_scrolls_its_field_into_view(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.window.simulate_resize(size(px(1000.0), px(600.0)));
        w.editor();
        w.store.set_signing(SigningChoice::GpgKey);
        w.settle();
        w.settle();
        inside_the_body(&mut w, "profile-field-signing-key");
    }

    #[gpui::test]
    fn the_signing_note_names_commit_gpgsign_or_an_unused_key(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert!(!w.has("profile-gpgsign") && !w.has("profile-ssh-unused"));
        w.store.choose_ssh_key(Some(0));
        w.settle();
        // Signing is None: the chosen key is saved but used for nothing, and the dialog says so.
        assert!(w.has("profile-ssh-unused"));
        w.store.set_signing(SigningChoice::SshKey);
        w.settle();
        assert!(w.has("profile-gpgsign"));
        assert!(!w.has("profile-ssh-unused"));
    }

    #[gpui::test]
    fn a_repository_identity_is_shown(cx: &mut TestAppContext) {
        let mut w = open(cx);
        w.editor();
        assert!(!w.has("profile-repo-override"));
        w.store.update(|s| {
            s.profile.repo_override = Some(gitaverse_ui_model::RepoIdentityOverride {
                name: None,
                email: Some("alex@work.example".to_owned()),
            });
            true
        });
        w.settle();
        assert!(w.has("profile-repo-override"));
    }
}

#[test]
fn the_init_dialog_is_named_and_lists_the_templates() {
    let mut s = initial_state(false);
    s.modal = Some(Modal::Init);
    assert_eq!(Dialog::of(&s).map(Dialog::name), Some("init"));
    assert_eq!(
        dialog_title(&s).as_deref(),
        Some("Initialize git repository")
    );
    s.init = gitaverse_ui_model::InitForm::for_folder("/home/ana/art");
    assert_eq!(dialog_key(&s).as_deref(), Some("init:/home/ana/art"));

    // Before the catalogue: no .gitignore, and the default licence.
    let names = |o: &[SharedString]| o.iter().map(ToString::to_string).collect::<Vec<_>>();
    let (options, selected) = gitignore_options(&s);
    assert_eq!((names(&options), selected), (vec!["None".to_owned()], 0));
    let (options, selected) = licence_options(&s);
    assert_eq!((names(&options), selected), (vec!["MIT".to_owned()], 0));

    s.init.templates = Some(gitaverse_ui_model::InitTemplates {
        gitignore: vec!["Node".to_owned(), "Rust".to_owned()],
        licences: vec!["Apache-2.0".to_owned(), "MIT".to_owned()],
    });
    s.init.gitignore = vec!["Rust".to_owned()];
    let (options, selected) = gitignore_options(&s);
    assert_eq!(names(&options), ["None", "Node", "Rust"]);
    assert_eq!(selected, 2);
    let (options, selected) = licence_options(&s);
    assert_eq!(names(&options), ["Apache-2.0", "MIT"]);
    assert_eq!(selected, 1);

    // Before the profile is read: no name.
    assert_eq!(first_commit_label(&s), "Make a first commit");
    let identity = gitaverse_ui_model::GitIdentity {
        name: Some("Alex Example".to_owned()),
        email: Some("alex@example.com".to_owned()),
        signing_key: None,
    };
    s.profile.view = Some(gitaverse_ui_model::ProfileView {
        id: "default".to_owned(),
        display_name: "Alex".to_owned(),
        initials: "AE".to_owned(),
        color: "#56B4E9".to_owned(),
        identity: identity.clone(),
        gitconfig_sync: true,
        global: identity,
        ..gitaverse_ui_model::ProfileView::default()
    });
    assert_eq!(
        first_commit_label(&s),
        "Make a first commit (as Alex Example)"
    );
    // Without a git email the commit would be skipped: the label says what is missing.
    if let Some(v) = s.profile.view.as_mut() {
        v.global.email = None;
    }
    assert_eq!(
        first_commit_label(&s),
        "Make a first commit (needs your git name and email)"
    );
}

#[test]
fn whats_new_shows_only_with_a_view_and_is_named_by_its_title() {
    use gitaverse_ui_model::{WhatsNewMode, WhatsNewView};
    let mut s = initial_state(false);
    s.modal = Some(Modal::WhatsNew);
    assert_eq!(Dialog::of(&s), None);
    assert_eq!(dialog_title(&s), None);
    s.whats_new.view = Some(Arc::new(WhatsNewView {
        mode: WhatsNewMode::Latest,
        groups: Vec::new(),
    }));
    assert_eq!(Dialog::of(&s), Some(Dialog::Modal(Modal::WhatsNew)));
    assert_eq!(dialog_title(&s).as_deref(), Some("What's new in Gitaverse"));
    assert_eq!(Dialog::Modal(Modal::WhatsNew).name(), "whats-new");
    assert_eq!(dialog_key(&s).as_deref(), Some("whats-new:Some(Latest):0"));
    assert_eq!(
        whats_new_subtitle(WhatsNewMode::New),
        "Since you last opened Gitaverse"
    );
}

#[test]
fn whats_new_names_its_notes_and_their_show_me() {
    use gitaverse_ui_model::whats_new::{latest, parse_release_notes};
    use gitaverse_ui_model::{NoteKind, ShowMe};
    let notes = parse_release_notes(
        "## November 2026
### Fixed: The shortcuts sheet is readable
<!-- id: sheet; show: shortcuts -->
Long descriptions wrap. Press **Ctrl+/** to see them.
### New: Ready?
<!-- id: ready -->
Yes.
### Improved: Quicker
<!-- id: quicker -->
It opens in a **moment**.
",
    );
    let view = latest(&notes, 5);
    // Grouped by kind, New first, whatever the file order.
    let shape: Vec<(NoteKind, &str, usize)> = view
        .groups
        .iter()
        .map(|g| (g.kind, g.heading, g.entries.len()))
        .collect();
    assert_eq!(
        shape,
        [
            (NoteKind::New, "New", 1),
            (NoteKind::Improved, "Improved", 1),
            (NoteKind::Fixed, "Fixed", 1)
        ]
    );
    let ready = &view.groups[0].entries[0];
    assert_eq!(whats_new_item_name(ready), "Ready? Yes.");
    let mut quicker = view.groups[1].entries[0].clone();
    assert_eq!(
        whats_new_item_name(&quicker),
        "Quicker. It opens in a moment."
    );
    quicker.updated = true;
    assert_eq!(
        whats_new_item_name(&quicker),
        "Updated: Quicker. It opens in a moment."
    );
    let sheet = &view.groups[2].entries[0].note;
    assert_eq!(sheet.show, Some(ShowMe::Shortcuts));
    // The button says where it goes, and its name adds the note it belongs to.
    assert_eq!(
        show_me_name(ShowMe::Shortcuts, sheet),
        "See all shortcuts: The shortcuts sheet is readable"
    );
}

/// On a Mac a bold shortcut in a note reads as Command keys, in the text and in its styled
/// run; other bold words and other platforms keep the text as written.
#[test]
fn whats_new_writes_shortcuts_for_the_platform() {
    use gitaverse_ui_model::{InlineStyle, inline_runs};
    let text = "Press **Ctrl+Shift+D** or **Ctrl+/**, then **Export PNG** and **Tab**.";
    let (plain, runs) = note_runs_for(text, false);
    assert_eq!(
        plain,
        "Press Ctrl+Shift+D or Ctrl+/, then Export PNG and Tab."
    );
    assert_eq!((plain, runs), inline_runs(text));
    let (mac, runs) = note_runs_for(text, true);
    assert_eq!(mac, "Press ⇧⌘D or ⌘/, then Export PNG and Tab.");
    let bold: Vec<&str> = runs
        .iter()
        .map(|(r, style)| {
            assert_eq!(*style, InlineStyle::Strong);
            mac.get(r.clone()).unwrap_or_default()
        })
        .collect();
    assert_eq!(bold, ["⇧⌘D", "⌘/", "Export PNG", "Tab"]);
}

#[test]
fn whats_new_icon_tiles_follow_the_kind() {
    use gitaverse_ui_model::NoteKind;
    let t = Theme::DARK;
    assert_eq!(
        whats_new::kind_tone(NoteKind::New, &t),
        (t.accent, t.accent_soft)
    );
    assert_eq!(
        whats_new::kind_tone(NoteKind::Improved, &t),
        (t.add, t.add_bg)
    );
    assert_eq!(
        whats_new::kind_tone(NoteKind::Fixed, &t),
        (t.muted, t.surface)
    );
}

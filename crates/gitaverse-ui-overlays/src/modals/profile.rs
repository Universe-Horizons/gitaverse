//! "Profile and git identity" (Rust addition, F-141): the editor of the active profile, opened
//! from the title bar's profile button.
//!
//! - An avatar preview (initials of the display name as typed, the profile's colour).
//! - "Display name" (required).
//! - "Git identity": "Name (user.name)", "Email (user.email)".
//! - "SSH key": "Key in ~/.ssh" (a list of the keys found there, which fills both halves),
//!   "Private key" and "Public key (.pub)", each with its own "Browse…" button that opens the
//!   system file picker, and a note on what each half is for.
//! - "Signing": "Signing key" (None, This SSH key, A GPG key), "GPG key id
//!   (user.signingkey)" for a GPG key, a line saying exactly what saving writes to git, and a
//!   note that git signs only with `commit.gpgsign` on (or that a filled-in SSH key is unused).
//! - "Use this identity for git (writes your global git config)" with what it means: on,
//!   Gitaverse writes the identity to `~/.gitconfig`; off, the global config is left as it is
//!   and the dialog says what git uses instead. When the active repository's own config sets a
//!   name or email, the dialog says that it wins there.
//! - Cancel and Save; Enter in a field saves, Escape or a click on the backdrop discards.
//!
//! The title and the buttons stay in place; the fields between them scroll when the window is
//! short, and whatever takes the focus (a field, a select, a Browse… button, the check box)
//! scrolls into view, as does the GPG key id when it appears. The name, email and GPG key id live in this dialog's fields (as the credential and
//! pull request dialogs keep theirs), filled from the profile when the dialog opens or when the
//! profile arrives. The SSH key fields mirror the store's draft
//! ([`ProfileSshState`](gitaverse_ui_model::ProfileSshState)), because Browse… and the key list
//! fill them while the dialog waits. A save error is shown under its field as an announced
//! alert and that field takes the focus. Identity values are never logged.

use std::sync::Arc;

use gitaverse_ui_model::profile::{
    initials_of, signing_note, signing_preview, ssh_key_options, ssh_keys_status,
};
use gitaverse_ui_model::{
    AppState, AppStore, GitIdentity, ProfileEdit, ProfileField, ProfileSaveError, ProfileView,
    RepoIdentityOverride, SigningChoice, SshFieldNote, SshKeyDraft, SshKeyRole,
};
use gitaverse_ui_theme::metrics::{font, overlay, space};
use gitaverse_ui_theme::widgets::{Button, announced, field, heading, labelled};
use gitaverse_ui_theme::{Avatar, Theme, css_color, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;

use super::dialogs::modal_body;
use super::{Modals, sync_input};
use crate::metrics::dialog;
use crate::widgets::{CheckBox, Select, SelectMsg, modal_actions, modal_text, modal_title};

/// The dialog's title, also its accessible name.
pub const PROFILE_TITLE: &str = "Profile and git identity";
/// The dialog's width.
const WIDTH: Pixels = px(560.0);
/// The avatar preview's diameter.
const AVATAR: Pixels = px(40.0);
/// The avatar preview's initials.
const AVATAR_FONT: Pixels = px(15.0);

/// The visible name of a field (the label above it).
pub fn profile_field_label(f: ProfileField) -> &'static str {
    match f {
        ProfileField::DisplayName => "Display name",
        ProfileField::GitName => "Name (user.name)",
        ProfileField::GitEmail => "Email (user.email)",
        ProfileField::SigningKey => "GPG key id (user.signingkey)",
        ProfileField::SshKey => "Key in ~/.ssh",
        ProfileField::SshPrivateKey => "Private key",
        ProfileField::SshPublicKey => "Public key (.pub)",
        ProfileField::Signing => "Signing key",
        ProfileField::Sync => SYNC_LABEL,
    }
}

/// The accessible name of a field: its label, or, for the SSH key fields (whose label sits
/// under the "SSH key" heading), a name that stands alone.
pub fn profile_field_name(f: ProfileField) -> &'static str {
    match f {
        ProfileField::SshKey => "SSH key in ~/.ssh",
        ProfileField::SshPrivateKey => "SSH private key",
        ProfileField::SshPublicKey => "SSH public key (.pub)",
        other => profile_field_label(other),
    }
}

/// The accessible name of the Browse… button of the half `role`.
pub fn browse_name(role: SshKeyRole) -> &'static str {
    match role {
        SshKeyRole::Private => "Browse for the SSH private key",
        SshKeyRole::Public => "Browse for the SSH public key",
    }
}

/// What each half of the key is for, under the two fields.
pub const SSH_HELP_TEXT: &str = "The private key stays on this computer; git signs with it. The \
public key (.pub) is the one you add to GitHub, GitLab or your server. Push and fetch over SSH \
still log in through your SSH agent and ~/.ssh/config.";

/// The check box's label.
pub const SYNC_LABEL: &str = "Use this identity for git (writes your global git config)";

/// What the sync means while it is on.
pub const SYNC_ON_TEXT: &str = "Gitaverse writes user.name, user.email, user.signingkey and, for \
an SSH key, gpg.format to your global git config (~/.gitconfig). Commits from Gitaverse and from \
the command line then use this identity. A repository with its own user.name or user.email keeps \
using those. A signing key of None removes user.signingkey.";

/// The place of each field's block among the dialog's scrolling fields (to scroll an error's
/// field into view).
fn section_of(f: ProfileField) -> usize {
    match f {
        ProfileField::DisplayName => 0,
        ProfileField::GitName => 2,
        ProfileField::GitEmail => 3,
        ProfileField::SshKey => 5,
        ProfileField::SshPrivateKey => 6,
        ProfileField::SshPublicKey => 7,
        ProfileField::Signing | ProfileField::SigningKey => 10,
        ProfileField::Sync => 11,
    }
}

/// The explanation under the check box: what writing the global config does, or (off) what git
/// uses now, from the global config's identity.
pub fn profile_sync_text(sync: bool, global: &GitIdentity) -> String {
    if sync {
        return SYNC_ON_TEXT.to_owned();
    }
    let lead = "Your global git config is left as it is. Commits use: ";
    match (&global.name, &global.email) {
        (Some(name), Some(email)) => format!("{lead}{name} <{email}>"),
        (Some(name), None) => format!(
            "{lead}{name}, email not set. git will refuse to commit until a name and email are set."
        ),
        (None, Some(email)) => format!(
            "{lead}<{email}>, name not set. git will refuse to commit until a name and email are set."
        ),
        (None, None) => {
            format!("{lead}not set. git will refuse to commit until a name and email are set.")
        }
    }
}

/// The note under the check box while the sync is on and the global git config now holds
/// another name or email than `draft` (the identity the dialog would write): it was changed
/// outside Gitaverse, or the profile's identity is being edited, and saving replaces it. `None`
/// with the sync off, when the global config has no name and no email, or when they match.
pub fn profile_replace_text(
    sync: bool,
    draft: &GitIdentity,
    global: &GitIdentity,
) -> Option<String> {
    if !sync || (draft.name == global.name && draft.email == global.email) {
        return None;
    }
    let who = match (&global.name, &global.email) {
        (Some(name), Some(email)) => format!("{name} <{email}>"),
        (Some(name), None) => format!("{name}, with no email"),
        (None, Some(email)) => format!("<{email}>, with no name"),
        (None, None) => return None,
    };
    Some(format!(
        "Your global git config now uses {who}. Saving replaces it with the identity above."
    ))
}

/// The note about a repository whose own config sets the identity: `None` when it sets none.
pub fn profile_repo_text(repo: &str, o: &RepoIdentityOverride) -> Option<String> {
    let what = match (&o.name, &o.email) {
        (Some(name), Some(email)) => format!("{name} <{email}>"),
        (None, Some(email)) => format!("the email {email}"),
        (Some(name), None) => format!("the name {name}"),
        (None, None) => return None,
    };
    Some(format!(
        "In {repo}, commits use {what} from the repository's own config."
    ))
}

/// Where an error is shown: under its field, or under the check box (`Sync`, or no field).
pub fn profile_error_slot(e: &ProfileSaveError) -> ProfileField {
    e.field.unwrap_or(ProfileField::Sync)
}

/// The focus handles of the profile dialog's controls that are not text fields.
struct ProfileControls {
    key_list: FocusHandle,
    browse_private: FocusHandle,
    browse_public: FocusHandle,
    signing: FocusHandle,
    sync: FocusHandle,
}

impl ProfileControls {
    fn new(cx: &App) -> Self {
        let stop = || cx.focus_handle().tab_index(0).tab_stop(true);
        Self {
            key_list: stop(),
            browse_private: stop(),
            browse_public: stop(),
            signing: stop(),
            sync: stop(),
        }
    }

    /// The Browse… button of the half `role`.
    fn browse(&self, role: SshKeyRole) -> &FocusHandle {
        match role {
            SshKeyRole::Private => &self.browse_private,
            SshKeyRole::Public => &self.browse_public,
        }
    }

    /// Each control with the field whose block it sits in.
    fn all(&self) -> [(ProfileField, &FocusHandle); 5] {
        [
            (ProfileField::SshKey, &self.key_list),
            (ProfileField::SshPrivateKey, &self.browse_private),
            (ProfileField::SshPublicKey, &self.browse_public),
            (ProfileField::Signing, &self.signing),
            (ProfileField::Sync, &self.sync),
        ]
    }
}

/// The fields of the open profile dialog.
pub(super) struct ProfileForm {
    pub(super) display_name: Entity<InputState>,
    pub(super) git_name: Entity<InputState>,
    pub(super) git_email: Entity<InputState>,
    /// The GPG key id.
    pub(super) signing_key: Entity<InputState>,
    /// The SSH private key's path (mirrors the store's draft).
    pub(super) ssh_private: Entity<InputState>,
    /// The SSH public key's path (mirrors the store's draft).
    pub(super) ssh_public: Entity<InputState>,
    /// The draft of the check box.
    pub(super) sync: bool,
    /// The focus handles of the controls that are not text fields: "Key in ~/.ssh", the two
    /// Browse… buttons, "Signing key" and the check box (so they scroll into view on Tab).
    controls: ProfileControls,
    /// The signing choice at the last frame (the GPG key id scrolls into view when it appears).
    shown_signing: Option<SigningChoice>,
    /// The colour of the avatar preview (the profile's, until saved).
    color: String,
    /// The error last shown, so focus moves to its field once per error.
    shown_error: Option<ProfileSaveError>,
    /// The text field that had the focus at the last frame (a newly focused one scrolls into
    /// view).
    focused: Option<ProfileField>,
}

impl ProfileForm {
    /// The fields prefilled from `v`.
    pub(super) fn new(v: &ProfileView, window: &mut Window, cx: &mut Context<'_, Modals>) -> Self {
        let draft = ProfileEdit::from_view(v);
        let input = |value: String,
                     placeholder: Option<&'static str>,
                     window: &mut Window,
                     cx: &mut Context<'_, Modals>| {
            cx.new(|cx| {
                let state = InputState::new(window, cx).default_value(value);
                match placeholder {
                    Some(p) => state.placeholder(p),
                    None => state,
                }
            })
        };
        Self {
            display_name: input(draft.display_name, None, window, cx),
            git_name: input(draft.git_name, None, window, cx),
            git_email: input(draft.git_email, Some("name@example.com"), window, cx),
            signing_key: input(
                draft.signing_key,
                Some("Key id, for example 3AA5C34371567BD2"),
                window,
                cx,
            ),
            // Descriptions, not example paths: an empty field must not look filled in.
            ssh_private: input(
                draft.ssh_private_key,
                Some("No private key chosen"),
                window,
                cx,
            ),
            ssh_public: input(
                draft.ssh_public_key,
                Some("No public key chosen"),
                window,
                cx,
            ),
            sync: draft.gitconfig_sync,
            controls: ProfileControls::new(cx),
            shown_signing: None,
            color: v.color.clone(),
            shown_error: None,
            focused: None,
        }
    }

    /// The text fields, in order.
    pub(super) fn inputs(&self) -> [&Entity<InputState>; 6] {
        [
            &self.display_name,
            &self.git_name,
            &self.git_email,
            &self.ssh_private,
            &self.ssh_public,
            &self.signing_key,
        ]
    }

    /// The text field of `f` (`Sync` has none). The errors of the selects ("Key in ~/.ssh",
    /// "Signing key") focus the private key field, which they are about.
    fn input(&self, f: ProfileField) -> Option<&Entity<InputState>> {
        match f {
            ProfileField::DisplayName => Some(&self.display_name),
            ProfileField::GitName => Some(&self.git_name),
            ProfileField::GitEmail => Some(&self.git_email),
            ProfileField::SigningKey => Some(&self.signing_key),
            ProfileField::SshKey | ProfileField::SshPrivateKey | ProfileField::Signing => {
                Some(&self.ssh_private)
            }
            ProfileField::SshPublicKey => Some(&self.ssh_public),
            ProfileField::Sync => None,
        }
    }

    /// The SSH field of `role`.
    fn ssh_input(&self, role: SshKeyRole) -> &Entity<InputState> {
        match role {
            SshKeyRole::Private => &self.ssh_private,
            SshKeyRole::Public => &self.ssh_public,
        }
    }

    /// The draft's git name and email, trimmed, blanks unset (as the profile stores them).
    fn draft_identity(&self, cx: &App) -> GitIdentity {
        let read = |i: &Entity<InputState>| {
            let v = i.read(cx).value();
            let t = v.trim();
            (!t.is_empty()).then(|| t.to_owned())
        };
        GitIdentity {
            name: read(&self.git_name),
            email: read(&self.git_email),
            signing_key: read(&self.signing_key),
        }
    }

    /// The draft as typed, with the store's SSH key draft.
    pub(super) fn edit(&self, cx: &App, ssh: &SshKeyDraft) -> ProfileEdit {
        let read = |i: &Entity<InputState>| i.read(cx).value().to_string();
        ProfileEdit {
            display_name: read(&self.display_name),
            git_name: read(&self.git_name),
            git_email: read(&self.git_email),
            signing_key: read(&self.signing_key),
            ssh_private_key: ssh.private_key.clone(),
            ssh_public_key: ssh.public_key.clone(),
            signing: ssh.signing,
            gitconfig_sync: self.sync,
        }
    }

    /// The control that has the focus, as the editor field whose block it sits in (a Browse…
    /// button counts as its key field).
    fn focused_field(&self, window: &Window, cx: &App) -> Option<ProfileField> {
        [
            (ProfileField::DisplayName, &self.display_name),
            (ProfileField::GitName, &self.git_name),
            (ProfileField::GitEmail, &self.git_email),
            (ProfileField::SshPrivateKey, &self.ssh_private),
            (ProfileField::SshPublicKey, &self.ssh_public),
            (ProfileField::SigningKey, &self.signing_key),
        ]
        .into_iter()
        .find(|(_, i)| i.read(cx).focus_handle(cx).is_focused(window))
        .map(|(f, _)| f)
        .or_else(|| {
            self.controls
                .all()
                .into_iter()
                .find(|(_, h)| h.is_focused(window))
                .map(|(f, _)| f)
        })
    }
}

/// The visible label above a field (the field carries the same accessible name).
fn field_label(text: &'static str, t: &Theme) -> Div {
    div().text_size(font::SMALL).text_color(t.muted).child(text)
}

/// The error under a field: drawn in the danger colour, an alert a screen reader announces.
fn error_text(slot: ProfileField, message: &str, t: &Theme) -> AnyElement {
    let id = SharedString::from(format!("profile-error-{}", slot_name(slot)));
    let debug = format!("profile-error-{}", slot_name(slot));
    announced(
        labelled(id, message.to_owned())
            .role(Role::Alert)
            .debug_selector(move || debug)
            .text_size(font::SMALL)
            .text_color(t.del)
            .whitespace_normal()
            .child(message.to_owned()),
        true,
    )
    .into_any_element()
}

/// A stable name of an error slot (element ids, test selectors).
fn slot_name(f: ProfileField) -> &'static str {
    match f {
        ProfileField::DisplayName => "display-name",
        ProfileField::GitName => "git-name",
        ProfileField::GitEmail => "git-email",
        ProfileField::SigningKey => "signing-key",
        ProfileField::SshKey => "ssh-key",
        ProfileField::SshPrivateKey => "ssh-private-key",
        ProfileField::SshPublicKey => "ssh-public-key",
        ProfileField::Signing => "signing",
        ProfileField::Sync => "sync",
    }
}

/// A note under an SSH key field: a problem like an error (an announced alert), a status muted
/// and announced politely.
fn note_text(slot: ProfileField, note: &SshFieldNote, t: &Theme) -> AnyElement {
    if note.problem {
        return error_text(slot, &note.message, t);
    }
    let id = format!("profile-note-{}", slot_name(slot));
    let debug = id.clone();
    announced(
        modal_text(SharedString::from(id), note.message.clone(), t)
            .role(Role::Status)
            .debug_selector(move || debug)
            .text_size(font::SMALL)
            .child(note.message.clone()),
        false,
    )
    .into_any_element()
}

/// The section heading style of the dialog ("Git identity", "SSH key", "Signing").
fn section_heading(id: &'static str, text: &'static str) -> AnyElement {
    heading(id, text, 2)
        .pt(space::PX4)
        .text_size(font::BODY)
        .font_weight(font::SEMIBOLD)
        .child(text)
        .into_any_element()
}

impl Modals {
    /// The profile fields for the dialog that just opened (none until the profile is loaded).
    pub(super) fn profile_form(
        &mut self,
        s: &AppState,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(view) = &s.profile.view else {
            return;
        };
        let form = ProfileForm::new(view, window, cx);
        for input in form.inputs() {
            // Enter in any field saves (a form's submit); typing the name redraws the preview.
            let subscription = cx.subscribe(input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_profile(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
            self.forms.subscriptions.push(subscription);
        }
        // The SSH fields' typing goes to the store's draft (Browse… and the list fill it too).
        for role in [SshKeyRole::Private, SshKeyRole::Public] {
            let store = self.store.clone();
            let subscription = cx.subscribe(
                form.ssh_input(role),
                move |_, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().to_string();
                        store.read(cx).store().edit_ssh_key_path(role, value);
                    }
                },
            );
            self.forms.subscriptions.push(subscription);
        }
        self.forms.profile = Some(form);
    }

    /// Save: the draft goes to the store, which checks it, saves it and closes the dialog.
    pub(super) fn submit_profile(&self, cx: &App) {
        let Some(form) = &self.forms.profile else {
            return;
        };
        let store = Arc::clone(self.store.read(cx).store());
        let s = store.state();
        if s.profile.saving {
            return;
        }
        store.save_profile(form.edit(cx, &s.profile.ssh.draft));
    }

    /// The draft the profile dialog would save now (tests).
    pub fn profile_draft(&self, cx: &App) -> Option<ProfileEdit> {
        let s = self.store.read(cx).state();
        self.forms
            .profile
            .as_ref()
            .map(|f| f.edit(cx, &s.profile.ssh.draft))
    }

    /// The profile dialog's scroll position (tests read it).
    pub fn profile_scroll(&self) -> gpui::ScrollHandle {
        self.profile_scroll.clone()
    }

    /// A select of the profile dialog: its open state is the view's; a pick reports the
    /// option's index.
    fn profile_select(
        &self,
        id: &'static str,
        label: &'static str,
        (options, selected): (Vec<SharedString>, usize),
        cx: &mut Context<'_, Self>,
        pick: impl Fn(usize) + 'static,
    ) -> Select {
        let select_id: SharedString = id.into();
        let open = self.open_select.as_ref() == Some(&select_id);
        let view = cx.entity().downgrade();
        Select::new(select_id.clone(), label, options, selected, open)
            .field()
            .on_msg(move |msg, _, cx| {
                if let SelectMsg::Pick(i) = msg {
                    pick(i);
                }
                let id = select_id.clone();
                view.update(cx, |this, cx| {
                    this.open_select = (msg == SelectMsg::Open).then_some(id);
                    cx.notify();
                })
                .ok();
            })
    }

    /// The first field of the profile dialog (it takes the focus when the dialog opens).
    pub(super) fn profile_autofocus(&self, cx: &App) -> Option<FocusHandle> {
        self.forms
            .profile
            .as_ref()
            .map(|f| f.display_name.read(cx).focus_handle(cx))
    }

    /// Moves the focus to the field of a new save error, once per error.
    fn focus_profile_error(
        &mut self,
        error: Option<&ProfileSaveError>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(form) = &mut self.forms.profile else {
            return;
        };
        if form.shown_error.as_ref() == error {
            return;
        }
        form.shown_error = error.cloned();
        let field = error.map(profile_error_slot);
        if let Some(f) = field {
            // The field may be scrolled out of view in a short window.
            self.profile_scroll.scroll_to_item(section_of(f));
        }
        let target = error
            .and_then(|e| e.field)
            .and_then(|f| form.input(f))
            .map(|i| i.read(cx).focus_handle(cx));
        if let Some(target) = target {
            window.defer(cx, move |window, cx| window.focus(&target, cx));
        }
    }

    /// Scrolls a control that just took the focus (Tab) into view, and the GPG key id when
    /// "Signing key" just turned to "A GPG key".
    fn reveal_focused_profile_field(&mut self, signing: SigningChoice, window: &Window, cx: &App) {
        let Some(form) = &mut self.forms.profile else {
            return;
        };
        let focused = form.focused_field(window, cx);
        if focused != form.focused {
            form.focused = focused;
            if let Some(f) = focused {
                self.profile_scroll.scroll_to_item(section_of(f));
            }
        }
        let was = form.shown_signing.replace(signing);
        if was.is_some_and(|w| w != signing) && signing == SigningChoice::GpgKey {
            self.profile_scroll
                .scroll_to_item(section_of(ProfileField::SigningKey));
        }
    }

    /// "Profile and git identity".
    pub(super) fn profile_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let p = &s.profile;
        let cancel = {
            let store = Arc::clone(store);
            Button::new("profile-cancel", "Cancel")
                .medium()
                .ghost()
                .on_click(move |_, _, _| store.close_profile_editor())
        };
        let save_label = if p.saving { "Saving…" } else { "Save" };
        let (Some(view), true) = (&p.view, self.forms.profile.is_some()) else {
            let note = match &p.load_error {
                Some(e) => modal_text("profile-load-error", e.clone(), &t)
                    .debug_selector(|| "profile-load-error".to_owned())
                    .role(Role::Alert)
                    .text_color(t.del)
                    .child(e.clone()),
                None => modal_text("profile-loading", "Loading your profile…", &t)
                    .debug_selector(|| "profile-loading".to_owned())
                    .role(Role::Status)
                    .child("Loading your profile…"),
            };
            return modal_body(WIDTH)
                .child(modal_title(PROFILE_TITLE))
                .child(announced(note, p.load_error.is_some()))
                .child(
                    modal_actions().child(cancel).child(
                        Button::new("profile-save", save_label)
                            .medium()
                            .primary()
                            .disabled(true),
                    ),
                )
                .into_any_element();
        };
        self.focus_profile_error(p.error.as_ref(), window, cx);
        self.reveal_focused_profile_field(p.ssh.draft.signing, window, cx);
        let Some(form) = &self.forms.profile else {
            return div().into_any_element();
        };
        let ssh = &p.ssh;
        sync_input(&form.ssh_private, &ssh.draft.private_key, window, cx);
        sync_input(&form.ssh_public, &ssh.draft.public_key, window, cx);
        let Some(form) = &self.forms.profile else {
            return div().into_any_element();
        };
        let error_at = |slot: ProfileField| {
            p.error
                .as_ref()
                .filter(|e| profile_error_slot(e) == slot)
                .map(|e| error_text(slot, &e.message, &t))
        };
        let labelled_field = |f: ProfileField| {
            let label = profile_field_label(f);
            let input = form.input(f).cloned();
            let selector = format!("profile-field-{}", slot_name(f));
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_col()
                .gap(space::PX4)
                .child(field_label(label, &t))
                .children(input.map(|i| field(&i, profile_field_name(f), &t)))
                .children(error_at(f))
        };
        let name = form.display_name.read(cx).value().to_string();
        let initials = initials_of(&name);
        let color = css_color(&form.color, &t).unwrap_or(t.muted);
        let preview = Avatar::new(initials.clone(), color)
            .id("profile-avatar")
            .title(format!("Avatar preview: {initials}"))
            .size(AVATAR)
            .font_size(AVATAR_FONT);
        let sync = form.sync;
        let gpg_id = form.signing_key.read(cx).value().to_string();
        let ssh_private = form.ssh_private.clone();
        let ssh_public = form.ssh_public.clone();
        let focus_key_list = form.controls.key_list.clone();
        let focus_browse = [
            form.controls.browse(SshKeyRole::Private).clone(),
            form.controls.browse(SshKeyRole::Public).clone(),
        ];
        let focus_signing = form.controls.signing.clone();
        let toggle = cx.entity().downgrade();
        let check = CheckBox::new("profile-sync", SYNC_LABEL, sync)
            .track_focus(&form.controls.sync)
            .on_toggle(move |_, cx| {
                toggle
                    .update(cx, |this, cx| {
                        if let Some(form) = &mut this.forms.profile {
                            form.sync = !form.sync;
                        }
                        cx.notify();
                    })
                    .ok();
            });
        let sync_text = profile_sync_text(sync, &view.global);
        let replace = profile_replace_text(sync, &form.draft_identity(cx), &view.global);
        let gpg_field = (ssh.draft.signing == SigningChoice::GpgKey)
            .then(|| labelled_field(ProfileField::SigningKey));
        let identity_fields = [
            labelled_field(ProfileField::GitName),
            labelled_field(ProfileField::GitEmail),
        ];
        let display_name = labelled_field(ProfileField::DisplayName);
        let repo = p.repo_override.as_ref().and_then(|o| {
            let name = s
                .active_tab()
                .map_or("this repository", |t| t.name.as_str());
            profile_repo_text(name, o)
        });
        let busy = ssh.browsing.is_some() || p.saving;

        // "Key in ~/.ssh": picking a key fills both halves.
        let key_count = ssh.keys.as_ref().map_or(0, Vec::len);
        let (options, selected) = ssh_key_options(ssh);
        let key_select = {
            let pick = Arc::clone(store);
            self.profile_select(
                "profile-ssh-key",
                profile_field_name(ProfileField::SshKey),
                (
                    options.into_iter().map(SharedString::from).collect(),
                    selected,
                ),
                cx,
                move |i| match i {
                    0 => pick.choose_ssh_key(None),
                    i if i <= key_count => pick.choose_ssh_key(Some(i - 1)),
                    // "Other files": the fields already hold them.
                    _ => {}
                },
            )
            .track_focus(&focus_key_list)
        };
        let keys_status = ssh_keys_status(ssh).map(|text| {
            announced(
                modal_text("profile-ssh-keys-status", text.clone(), &t)
                    .role(Role::Status)
                    .debug_selector(|| "profile-ssh-keys-status".to_owned())
                    .text_size(font::SMALL)
                    .child(text),
                false,
            )
        });
        let key_list = div()
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(field_label(profile_field_label(ProfileField::SshKey), &t))
            .child(key_select)
            .children(keys_status)
            .children(error_at(ProfileField::SshKey));

        // "Private key" / "Public key (.pub)", each with its Browse… button.
        let path_row = |role: SshKeyRole, input: &Entity<InputState>| {
            let f = role.field();
            let browse = {
                let store = Arc::clone(store);
                let (id, focus) = match role {
                    SshKeyRole::Private => ("profile-browse-private", &focus_browse[0]),
                    SshKeyRole::Public => ("profile-browse-public", &focus_browse[1]),
                };
                Button::new(id, "Browse…")
                    .medium()
                    .aria_label(browse_name(role))
                    .track_focus(focus)
                    .disabled(busy)
                    .on_click(move |_, _, _| store.browse_ssh_key(role))
            };
            let below = error_at(f).or_else(|| ssh.note(role).map(|n| note_text(f, n, &t)));
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .child(field_label(profile_field_label(f), &t))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::PX8)
                        .child(div().flex_1().min_w_0().child(field(
                            input,
                            profile_field_name(f),
                            &t,
                        )))
                        .child(browse),
                )
                .children(below)
        };

        // "Signing key" and what saving writes.
        let signing_select = {
            let pick = Arc::clone(store);
            let selected = SigningChoice::ALL
                .iter()
                .position(|c| *c == ssh.draft.signing)
                .unwrap_or(0);
            self.profile_select(
                "profile-signing",
                profile_field_name(ProfileField::Signing),
                (
                    SigningChoice::ALL
                        .iter()
                        .map(|c| SharedString::from(c.label()))
                        .collect(),
                    selected,
                ),
                cx,
                move |i| {
                    if let Some(choice) = SigningChoice::ALL.get(i) {
                        pick.set_signing(*choice);
                    }
                },
            )
            .track_focus(&focus_signing)
        };
        let preview_text = signing_preview(&ssh.draft, &gpg_id, sync);
        let note = signing_note(&ssh.draft).map(|text| {
            let id = if ssh.draft.signing == SigningChoice::None {
                "profile-ssh-unused"
            } else {
                "profile-gpgsign"
            };
            modal_text(id, text, &t)
                .debug_selector(move || id.to_owned())
                .text_size(font::SMALL)
                .child(text)
        });
        let signing = div()
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(field_label(profile_field_label(ProfileField::Signing), &t))
            .child(signing_select)
            .children(error_at(ProfileField::Signing))
            .child(
                modal_text("profile-signing-preview", preview_text.clone(), &t)
                    .debug_selector(|| "profile-signing-preview".to_owned())
                    .text_size(font::SMALL)
                    .child(preview_text),
            )
            .children(note)
            .children(gpg_field);

        let save = {
            let view = cx.entity().downgrade();
            Button::new("profile-save", save_label)
                .medium()
                .primary()
                .disabled(p.saving)
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.submit_profile(cx)).ok();
                })
        };
        let [git_name, git_email] = identity_fields;
        // The blocks between the title and the buttons, in the order `section_of` counts.
        let body = div()
            .id("profile-body")
            .debug_selector(|| "profile-body".to_owned())
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.profile_scroll)
            .flex()
            .flex_col()
            .gap(dialog::GAP)
            .pr(space::PX8)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(space::PX12)
                    .child({
                        let selector = format!("profile-avatar-{initials}");
                        div().debug_selector(move || selector).child(preview)
                    })
                    .child(display_name.flex_1()),
            )
            .child(section_heading("profile-git-heading", "Git identity"))
            .child(git_name)
            .child(git_email)
            .child(section_heading("profile-ssh-heading", "SSH key"))
            .child(key_list)
            .child(path_row(SshKeyRole::Private, &ssh_private))
            .child(path_row(SshKeyRole::Public, &ssh_public))
            .child(
                modal_text("profile-ssh-help", SSH_HELP_TEXT, &t)
                    .text_size(font::SMALL)
                    .child(SSH_HELP_TEXT),
            )
            .child(section_heading("profile-signing-heading", "Signing"))
            .child(signing)
            // Room for the focus ring when the check box is scrolled to the edge.
            .child(div().py(space::PX4).text_size(font::UI).child(check))
            .child(
                modal_text("profile-sync-text", sync_text.clone(), &t)
                    .debug_selector(move || {
                        format!("profile-sync-text-{}", if sync { "on" } else { "off" })
                    })
                    .child(sync_text),
            )
            .children(replace.map(|text| {
                modal_text("profile-global-replaced", text.clone(), &t)
                    .debug_selector(|| "profile-global-replaced".to_owned())
                    .text_color(t.warn)
                    .child(text)
            }))
            .children(error_at(ProfileField::Sync))
            .children(repo.map(|text| {
                modal_text("profile-repo-override", text.clone(), &t)
                    .debug_selector(|| "profile-repo-override".to_owned())
                    .text_color(t.warn)
                    .child(text)
            }));
        // The scrollbar is drawn over the body's right edge, from its scroll handle.
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(body)
            .vertical_scrollbar(&self.profile_scroll);
        let height = window.viewport_size().height - overlay::MODAL_MARGIN * 2.0;
        modal_body(WIDTH)
            .max_h(height)
            .child(modal_title(PROFILE_TITLE).flex_none())
            .child(body)
            .child(modal_actions().flex_none().child(cancel).child(save))
            .into_any_element()
    }
}

//! "Profile and git identity" (Rust addition, F-141): the editor of the active profile, opened
//! from the title bar's profile button.
//!
//! - An avatar preview (initials of the display name as typed, the profile's colour).
//! - "Display name" (required).
//! - "Git identity": "Name (user.name)", "Email (user.email)", "Signing key (user.signingkey)"
//!   (optional), and "Use this identity for git (writes your global git config)" with what it
//!   means: on, Gitaverse writes the identity to `~/.gitconfig`; off, the global config is left
//!   as it is and the dialog says what git uses instead. When the active repository's own
//!   config sets a name or email, the dialog says that it wins there.
//! - Cancel and Save; Enter in a field saves, Escape or a click on the backdrop discards.
//!
//! The draft lives in this dialog's fields (as the credential and pull request dialogs keep
//! theirs), filled from the profile when the dialog opens or when the profile arrives. A save
//! error is shown under its field as an announced alert and that field takes the focus.
//! Identity values are never logged.

use std::sync::Arc;

use gitaverse_ui_model::profile::initials_of;
use gitaverse_ui_model::{
    AppState, AppStore, GitIdentity, ProfileEdit, ProfileField, ProfileSaveError, ProfileView,
    RepoIdentityOverride,
};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{Button, announced, field, heading, labelled};
use gitaverse_ui_theme::{Avatar, Theme, css_color, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState};

use super::Modals;
use super::dialogs::modal_body;
use crate::widgets::{CheckBox, modal_actions, modal_text, modal_title};

/// The dialog's title, also its accessible name.
pub const PROFILE_TITLE: &str = "Profile and git identity";
/// The dialog's width.
const WIDTH: Pixels = px(560.0);
/// The avatar preview's diameter.
const AVATAR: Pixels = px(40.0);
/// The avatar preview's initials.
const AVATAR_FONT: Pixels = px(15.0);

/// The visible name and accessible name of a field.
pub fn profile_field_label(f: ProfileField) -> &'static str {
    match f {
        ProfileField::DisplayName => "Display name",
        ProfileField::GitName => "Name (user.name)",
        ProfileField::GitEmail => "Email (user.email)",
        ProfileField::SigningKey => "Signing key (user.signingkey)",
        ProfileField::Sync => SYNC_LABEL,
    }
}

/// The check box's label.
pub const SYNC_LABEL: &str = "Use this identity for git (writes your global git config)";

/// What the sync means while it is on.
pub const SYNC_ON_TEXT: &str = "Gitaverse writes user.name, user.email and user.signingkey to \
your global git config (~/.gitconfig). Commits from Gitaverse and from the command line then \
use this identity. A repository with its own user.name or user.email keeps using those. \
Leaving the signing key empty removes user.signingkey.";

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

/// The fields of the open profile dialog.
pub(super) struct ProfileForm {
    pub(super) display_name: Entity<InputState>,
    pub(super) git_name: Entity<InputState>,
    pub(super) git_email: Entity<InputState>,
    pub(super) signing_key: Entity<InputState>,
    /// The draft of the check box.
    pub(super) sync: bool,
    /// The colour of the avatar preview (the profile's, until saved).
    color: String,
    /// The error last shown, so focus moves to its field once per error.
    shown_error: Option<ProfileSaveError>,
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
                Some("Optional: GPG key id or SSH key path"),
                window,
                cx,
            ),
            sync: draft.gitconfig_sync,
            color: v.color.clone(),
            shown_error: None,
        }
    }

    /// The text fields, in order.
    pub(super) fn inputs(&self) -> [&Entity<InputState>; 4] {
        [
            &self.display_name,
            &self.git_name,
            &self.git_email,
            &self.signing_key,
        ]
    }

    /// The field of `f` (`Sync` has none).
    fn input(&self, f: ProfileField) -> Option<&Entity<InputState>> {
        match f {
            ProfileField::DisplayName => Some(&self.display_name),
            ProfileField::GitName => Some(&self.git_name),
            ProfileField::GitEmail => Some(&self.git_email),
            ProfileField::SigningKey => Some(&self.signing_key),
            ProfileField::Sync => None,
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

    /// The draft as typed.
    pub(super) fn edit(&self, cx: &App) -> ProfileEdit {
        let read = |i: &Entity<InputState>| i.read(cx).value().to_string();
        ProfileEdit {
            display_name: read(&self.display_name),
            git_name: read(&self.git_name),
            git_email: read(&self.git_email),
            signing_key: read(&self.signing_key),
            gitconfig_sync: self.sync,
        }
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
        ProfileField::Sync => "sync",
    }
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
        self.forms.profile = Some(form);
    }

    /// Save: the draft goes to the store, which checks it, saves it and closes the dialog.
    pub(super) fn submit_profile(&self, cx: &App) {
        let Some(form) = &self.forms.profile else {
            return;
        };
        let store = Arc::clone(self.store.read(cx).store());
        if store.state().profile.saving {
            return;
        }
        store.save_profile(form.edit(cx));
    }

    /// The draft the profile dialog would save now (tests).
    pub fn profile_draft(&self, cx: &App) -> Option<ProfileEdit> {
        self.forms.profile.as_ref().map(|f| f.edit(cx))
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
        let target = error
            .and_then(|e| e.field)
            .and_then(|f| form.input(f))
            .map(|i| i.read(cx).focus_handle(cx));
        if let Some(target) = target {
            window.defer(cx, move |window, cx| window.focus(&target, cx));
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
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .child(field_label(label, &t))
                .children(input.map(|i| field(&i, label, &t)))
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
        let toggle = cx.entity().downgrade();
        let check = CheckBox::new("profile-sync", SYNC_LABEL, sync).on_toggle(move |_, cx| {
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
        let repo = p.repo_override.as_ref().and_then(|o| {
            let name = s
                .active_tab()
                .map_or("this repository", |t| t.name.as_str());
            profile_repo_text(name, o)
        });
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
        modal_body(WIDTH)
            .child(modal_title(PROFILE_TITLE))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(space::PX12)
                    .child({
                        let selector = format!("profile-avatar-{initials}");
                        div().debug_selector(move || selector).child(preview)
                    })
                    .child(labelled_field(ProfileField::DisplayName).flex_1()),
            )
            .child(
                heading("profile-git-heading", "Git identity", 2)
                    .pt(space::PX4)
                    .text_size(font::BODY)
                    .font_weight(font::SEMIBOLD)
                    .child("Git identity"),
            )
            .child(labelled_field(ProfileField::GitName))
            .child(labelled_field(ProfileField::GitEmail))
            .child(labelled_field(ProfileField::SigningKey))
            .child(div().text_size(font::UI).child(check))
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
            }))
            .child(modal_actions().child(cancel).child(save))
            .into_any_element()
    }
}

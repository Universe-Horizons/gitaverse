//! The modal layer (TS `components/modals/Modals.tsx`): one dialog at a time, the confirmation
//! first; then interactive rebase, force push, push to a new upstream, reset, checkout with
//! local changes, create branch, the keyboard shortcut sheet, clone, create pull request, the
//! credential prompt, the analysis dialogs (one consent dialog for "Analyse with Claude" and
//! flows), the profile editor, "Initialize git repository",
//! "What's new in Gitaverse", "Export architecture diagrams", "New worktree" and the question
//! before a worktree is removed.
//!
//! A dialog is announced as a dialog named by its title, takes focus when it opens (its first
//! field, else the dialog; Cancel when its other button can't be undone), keeps Tab inside itself, closes on Escape (the window's keyboard
//! map, which declines a credential prompt) or a click on the backdrop, and gives focus back
//! when it closes. Fields bound to the store write through on every change (the TS controlled
//! inputs); what TS kept in component state (the credential fields, the PR description) and the
//! profile editor's draft live in the view while the dialog is open.

mod analysis;
mod architecture;
mod clone;
mod credential;
mod dialogs;
mod init;
mod profile;
mod pull_request;
mod rebase;
mod reset;
mod whats_new;
mod worktrees;

use std::collections::HashMap;
use std::sync::Arc;

use gitaverse_ui_model::consent::ConsentPurpose;
use gitaverse_ui_model::demo::short_sha;
use gitaverse_ui_model::worktrees::NEW_WORKTREE_TITLE;
use gitaverse_ui_model::{AppState, CredentialKind, Modal, RemoveStage};
use gitaverse_ui_theme::metrics::overlay;
use gitaverse_ui_theme::metrics::radius;
use gitaverse_ui_theme::{StoreHandle, fonts, palette as colors, theme};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, point, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};

pub use self::analysis::{
    CONSENT_TITLE, FLOWS_CONSENT_TITLE, SETTINGS_TITLE, bytes_text, consent_facts,
};
pub use self::architecture::{
    CHANGES_ID, EXPORT_SECTIONS, EXPORT_WRITING_TEXT, FILES_HEADING, OTHER_FILE_DEFAULT,
    OTHER_FILE_LABEL, VIEW_CHOICE_ID, chosen_target, section_on, target_name, tone_key,
    with_section, writes_nothing,
};
pub use self::clone::{CLONE_OPTIONS, CLONE_PROVIDERS, CLONE_URL_HINT, clone_progress};
pub use self::credential::{CredentialFields, credential_answer, credential_fields};
pub use self::dialogs::KEY_GROUPS;
pub use self::init::{
    BRANCH_LABEL, GITIGNORE_LABEL, INIT_RUNNING_TEXT, LICENCE_LABEL, LICENCE_PICKER_LABEL,
    NO_GITIGNORE, README_LABEL, first_commit_label, gitignore_options, licence_options,
};
pub use self::profile::{
    PROFILE_TITLE, SSH_HELP_TEXT, SYNC_LABEL, SYNC_ON_TEXT, browse_name, profile_error_slot,
    profile_field_label, profile_field_name, profile_replace_text, profile_repo_text,
    profile_sync_text,
};
pub use self::pull_request::{PR_BODY, default_pr_title, pr_targets};
pub use self::rebase::{TodoDrag, action_color};
pub use self::reset::reset_modes;
pub use self::whats_new::{
    NO_NOTES_TEXT, WHATS_NEW_LIST, note_runs_for, show_me_name, whats_new_item_name,
    whats_new_subtitle,
};
pub use self::worktrees::{
    BRANCH_FILTER_LABEL, BRANCHES_LABEL, CREATE_LABEL, CREATING_TEXT, FOLDER_LABEL, NAME_LABEL,
    START_LABEL,
};

use crate::focus::{FocusKeeper, trap_tab};
use crate::keys::dispatch_key;

/// Which dialog shows (TS `Modals`: the confirmation takes precedence over `modal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    /// The confirmation dialog.
    Confirm,
    /// A modal dialog.
    Modal(Modal),
}

impl Dialog {
    /// The dialog showing for `s`, if any. A credential dialog without a prompt shows nothing.
    pub fn of(s: &AppState) -> Option<Self> {
        if s.confirm.is_some() {
            return Some(Self::Confirm);
        }
        match s.modal? {
            Modal::Credential if s.credential.is_none() => None,
            Modal::WhatsNew if s.whats_new.view.is_none() => None,
            Modal::NewWorktree if s.new_worktree.is_none() => None,
            Modal::RemoveWorktree if s.remove_worktree.is_none() => None,
            modal => Some(Self::Modal(modal)),
        }
    }

    /// A stable name (element ids, test selectors: `dialog-reset`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Modal(m) => match m {
                Modal::InteractiveRebase => "ir",
                Modal::ForcePush => "force",
                Modal::PushUpstream => "push-upstream",
                Modal::Reset => "reset",
                Modal::Checkout => "checkout",
                Modal::Branch => "branch",
                Modal::Keys => "keys",
                Modal::Clone => "clone",
                Modal::PullRequest => "pr",
                Modal::Credential => "credential",
                Modal::AnalysisConsent => "analysis-consent",
                Modal::AnalysisSettings => "analysis-settings",
                Modal::Profile => "profile",
                Modal::Init => "init",
                Modal::WhatsNew => "whats-new",
                Modal::ArchExport => "arch-export",
                Modal::FlowsConsent => "flows-consent",
                Modal::NewWorktree => "new-worktree",
                Modal::RemoveWorktree => "remove-worktree",
            },
        }
    }
}

/// The title of the dialog showing for `s`, which is also its accessible name (TS
/// `aria-labelledby="modal-title"`).
pub fn dialog_title(s: &AppState) -> Option<String> {
    let head = s.lane_name(s.head);
    Some(match Dialog::of(s)? {
        Dialog::Confirm => s.confirm.as_ref()?.title.clone(),
        Dialog::Modal(m) => match m {
            Modal::InteractiveRebase => format!(
                "Interactive rebase {} onto {}",
                s.lane_name(s.ir_lane),
                s.lane_name(s.ir_onto)
            ),
            Modal::ForcePush => format!("Force push {head} with lease?"),
            Modal::PushUpstream => "Push to a new remote branch".to_owned(),
            Modal::Reset => format!("Reset {head} to"),
            Modal::Checkout => format!("Checkout {}", s.co_target.map_or("", |i| s.lane_name(i))),
            Modal::Branch => format!(
                "Create branch at {}",
                s.branch_at.as_deref().map(short_sha).unwrap_or_default()
            ),
            Modal::Keys => "Keyboard shortcuts".to_owned(),
            Modal::Clone => "Clone a repository".to_owned(),
            Modal::PullRequest => "Create pull request".to_owned(),
            Modal::AnalysisConsent => CONSENT_TITLE.to_owned(),
            Modal::AnalysisSettings => SETTINGS_TITLE.to_owned(),
            Modal::Profile => PROFILE_TITLE.to_owned(),
            Modal::Init => gitaverse_ui_model::init::INIT_DIALOG_TITLE.to_owned(),
            Modal::WhatsNew => gitaverse_ui_model::WHATS_NEW_TITLE.to_owned(),
            Modal::ArchExport => gitaverse_ui_model::architecture::EXPORT_TITLE.to_owned(),
            Modal::FlowsConsent => FLOWS_CONSENT_TITLE.to_owned(),
            Modal::NewWorktree => NEW_WORKTREE_TITLE.to_owned(),
            Modal::RemoveWorktree => s.remove_worktree.as_ref()?.title(),
            Modal::Credential => {
                let p = s.credential.as_ref()?;
                if p.kind == CredentialKind::HostKey {
                    "Trust this host?".to_owned()
                } else {
                    match p.host.as_deref() {
                        Some(host) if !host.is_empty() => format!("Sign in to {host}"),
                        _ => "Sign in".to_owned(),
                    }
                }
            }
        },
    })
}

/// What identifies one opening of a dialog: a new key builds fresh fields and moves focus in.
fn dialog_key(s: &AppState) -> Option<String> {
    let dialog = Dialog::of(s)?;
    Some(match dialog {
        Dialog::Confirm => format!(
            "confirm:{}",
            s.confirm.as_ref().map_or("", |c| c.title.as_str())
        ),
        Dialog::Modal(Modal::Credential) => format!(
            "credential:{}",
            s.credential.as_ref().map_or("", |p| p.request_id.as_str())
        ),
        // A new folder builds a new form.
        Dialog::Modal(Modal::Init) => format!("init:{}", s.init.folder),
        // A different list (the palette's after an update's) moves focus in again.
        Dialog::Modal(Modal::WhatsNew) => {
            let (mode, count) = s
                .whats_new
                .view
                .as_ref()
                .map_or((None, 0), |v| (Some(v.mode), v.len()));
            format!("whats-new:{mode:?}:{count}")
        }
        // The fields are built from the profile, so they are built again when it arrives.
        Dialog::Modal(Modal::Profile) => format!(
            "profile:{}",
            s.profile.view.as_ref().map_or("loading", |v| v.id.as_str())
        ),
        // Asked again after a yes, it moves the focus back to Cancel.
        Dialog::Modal(Modal::RemoveWorktree) => {
            let busy = s
                .remove_worktree
                .as_ref()
                .is_some_and(|q| q.stage == RemoveStage::Removing);
            format!("remove-worktree:{busy}")
        }
        other @ Dialog::Modal(_) => other.name().to_owned(),
    })
}

/// The fields of the open dialog (Kit inputs) and their subscriptions; dropped when it closes.
#[derive(Default)]
struct Forms {
    credential: Option<credential::CredentialForm>,
    branch: Option<Entity<InputState>>,
    push_branch: Option<Entity<InputState>>,
    clone_url: Option<Entity<InputState>>,
    clone_dest: Option<Entity<InputState>>,
    pr_title: Option<Entity<InputState>>,
    pr_body: Option<Entity<TextareaState>>,
    reword: HashMap<String, Entity<InputState>>,
    analysis: analysis::AnalysisForm,
    profile: Option<profile::ProfileForm>,
    init: Option<init::InitInputs>,
    arch_export: architecture::ArchExportForm,
    worktree: Option<worktrees::WorktreeInputs>,
    subscriptions: Vec<Subscription>,
}

impl Forms {
    /// The focus handles of every text field, to tell when the user is typing.
    fn text_fields(&self, cx: &App) -> Vec<FocusHandle> {
        let mut inputs: Vec<&Entity<InputState>> = Vec::new();
        if let Some(c) = &self.credential {
            inputs.extend(c.username.iter());
            inputs.extend(c.secret.iter());
        }
        inputs.extend(self.branch.iter());
        inputs.extend(self.push_branch.iter());
        inputs.extend(self.clone_url.iter());
        inputs.extend(self.clone_dest.iter());
        inputs.extend(self.pr_title.iter());
        inputs.extend(self.reword.values());
        inputs.extend(self.analysis.key.iter());
        inputs.extend(self.analysis.model.iter());
        inputs.extend(self.analysis.threshold.iter());
        if let Some(p) = &self.profile {
            inputs.extend(p.inputs());
        }
        if let Some(i) = &self.init {
            inputs.push(&i.branch);
        }
        inputs.extend(self.arch_export.path.iter());
        inputs.extend(
            self.worktree
                .iter()
                .flat_map(worktrees::WorktreeInputs::inputs),
        );
        let mut handles: Vec<FocusHandle> = inputs
            .into_iter()
            .map(|i| i.read(cx).focus_handle(cx))
            .collect();
        handles.extend(self.pr_body.iter().map(|b| b.read(cx).focus_handle(cx)));
        handles
    }
}

/// The modal layer over the store: the backdrop and the open dialog.
pub struct Modals {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    /// Cancel of a dialog whose other button can't be undone.
    cancel_focus: FocusHandle,
    keeper: FocusKeeper,
    forms: Forms,
    forms_key: Option<String>,
    open_select: Option<SharedString>,
    /// The "What's new" list's scroll position (its keys move it).
    whats_new_scroll: ScrollHandle,
    /// The keyboard shortcut sheet's list (its title and close button stay put).
    shortcuts_scroll: ScrollHandle,
    /// The profile editor's fields' scroll position.
    profile_scroll: ScrollHandle,
    /// The focus handles of its "Show me" buttons, in list order (grown as needed).
    whats_new_show_focus: Vec<FocusHandle>,
    /// Which of them had the focus at the last frame (a new one scrolls into view).
    whats_new_focused: Option<usize>,
    /// Its rows' bounds per group, from the last frame.
    whats_new_entry_bounds: whats_new::EntryBounds,
}

impl Modals {
    /// The layer over the store; it shows while `AppState::modal` or `AppState::confirm` is set.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            keeper: FocusKeeper::new(),
            forms: Forms::default(),
            forms_key: None,
            open_select: None,
            whats_new_scroll: ScrollHandle::new(),
            shortcuts_scroll: ScrollHandle::new(),
            profile_scroll: ScrollHandle::new(),
            whats_new_show_focus: Vec::new(),
            whats_new_focused: None,
            whats_new_entry_bounds: std::rc::Rc::default(),
        }
    }

    /// The handle of Cancel in a dialog whose other button can't be undone (tests check that it
    /// has the focus).
    pub fn cancel_handle(&self) -> FocusHandle {
        self.cancel_focus.clone()
    }

    /// The open dialog's text field named by `name` (tests type into it): `user`, `secret`,
    /// `branch`, `push-branch`, `clone-url`, `clone-dest`, `pr-title`, `reword:<commit id>`, or
    /// the profile editor's `profile-name`, `profile-git-name`, `profile-git-email`,
    /// `profile-signing-key` (the GPG key id), `profile-ssh-private` and `profile-ssh-public`,
    /// or the init dialog's `init-branch`, or the Export dialog's `arch-path`, or the new
    /// worktree's `worktree-name`, `worktree-filter` and `worktree-folder`.
    pub fn text_field(&self, name: &str) -> Option<Entity<InputState>> {
        let f = &self.forms;
        match name {
            "user" => f.credential.as_ref().and_then(|c| c.username.clone()),
            "secret" => f.credential.as_ref().and_then(|c| c.secret.clone()),
            "branch" => f.branch.clone(),
            "push-branch" => f.push_branch.clone(),
            "clone-url" => f.clone_url.clone(),
            "clone-dest" => f.clone_dest.clone(),
            "pr-title" => f.pr_title.clone(),
            "profile-name" => f.profile.as_ref().map(|p| p.display_name.clone()),
            "profile-git-name" => f.profile.as_ref().map(|p| p.git_name.clone()),
            "profile-git-email" => f.profile.as_ref().map(|p| p.git_email.clone()),
            "profile-signing-key" => f.profile.as_ref().map(|p| p.signing_key.clone()),
            "profile-ssh-private" => f.profile.as_ref().map(|p| p.ssh_private.clone()),
            "profile-ssh-public" => f.profile.as_ref().map(|p| p.ssh_public.clone()),
            "init-branch" => f.init.as_ref().map(|i| i.branch.clone()),
            "arch-path" => f.arch_export.path.clone(),
            "worktree-name" => f.worktree.as_ref().map(|w| w.name.clone()),
            "worktree-filter" => f.worktree.as_ref().map(|w| w.filter.clone()),
            "worktree-folder" => f.worktree.as_ref().map(|w| w.folder.clone()),
            other => other
                .strip_prefix("reword:")
                .and_then(|id| f.reword.get(id).cloned()),
        }
    }

    /// The PR dialog's description field.
    pub fn pr_description(&self) -> Option<Entity<TextareaState>> {
        self.forms.pr_body.clone()
    }

    /// Builds the fields of the dialog that just opened (or drops them when it closed).
    fn open_forms(&mut self, s: &AppState, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.forms = Forms::default();
        self.open_select = None;
        match Dialog::of(s) {
            Some(Dialog::Modal(Modal::Credential)) => {
                if let Some(p) = &s.credential {
                    self.forms.credential = Some(credential::CredentialForm::new(p, window, cx));
                }
            }
            Some(Dialog::Modal(Modal::Branch)) => {
                let input = self.bound_input(window, cx, Some("feature/my-branch"), |s, v| {
                    replace(&mut s.new_branch, v)
                });
                let store = self.store.clone();
                let enter = cx.subscribe_in(&input, window, move |_, _, event, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        store.read(cx).store().create_branch();
                    }
                });
                self.forms.subscriptions.push(enter);
                self.forms.branch = Some(input);
            }
            Some(Dialog::Modal(Modal::PushUpstream)) => {
                self.forms.push_branch =
                    Some(self.bound_input(window, cx, None, |s, v| replace(&mut s.new_branch, v)));
            }
            Some(Dialog::Modal(Modal::Clone)) => {
                self.forms.clone_url =
                    Some(self.bound_input(window, cx, Some(CLONE_URL_HINT), |s, v| {
                        replace(&mut s.clone.url, v)
                    }));
                self.forms.clone_dest =
                    Some(self.bound_input(window, cx, None, |s, v| replace(&mut s.clone.dest, v)));
            }
            Some(Dialog::Modal(Modal::AnalysisSettings)) => {
                self.analysis_settings_form(s, window, cx);
            }
            Some(Dialog::Modal(Modal::Profile)) => self.profile_form(s, window, cx),
            Some(Dialog::Modal(Modal::Init)) => self.init_form(s, window, cx),
            Some(Dialog::Modal(Modal::ArchExport)) => self.arch_export_form(s, window, cx),
            Some(Dialog::Modal(Modal::NewWorktree)) => self.worktree_form(window, cx),
            Some(Dialog::Modal(Modal::PullRequest)) => {
                self.forms.pr_title = Some(
                    self.bound_input(window, cx, None, |s, v| replace(&mut s.pr_form.title, v)),
                );
                self.forms.pr_body =
                    Some(cx.new(|cx| TextareaState::new(window, cx).default_value(PR_BODY)));
            }
            _ => {}
        }
    }

    /// A single-line field whose every change is written into the state by `write`.
    fn bound_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        placeholder: Option<&'static str>,
        write: impl Fn(&mut AppState, String) -> bool + 'static,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            let state = InputState::new(window, cx);
            match placeholder {
                Some(p) => state.placeholder(p),
                None => state,
            }
        });
        let store = self.store.clone();
        let subscription = cx.subscribe_in(&input, window, move |_, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                store.read(cx).store().update(|s| write(s, value));
            }
        });
        self.forms.subscriptions.push(subscription);
        input
    }

    /// The reword field of todo item `id`, created on first use.
    fn reword_input(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Entity<InputState> {
        if let Some(input) = self.forms.reword.get(id) {
            return input.clone();
        }
        let target = id.to_owned();
        let input = self.bound_input(window, cx, None, move |s, v| {
            match s.ir.iter_mut().find(|x| x.id == target) {
                Some(item) if item.msg != v => {
                    item.msg = v;
                    true
                }
                _ => false,
            }
        });
        self.forms.reword.insert(id.to_owned(), input.clone());
        input
    }

    /// The handle that takes focus when the dialog opens: its first field (TS `autoFocus`),
    /// Cancel when the other button can't be undone, else the dialog itself.
    fn autofocus(&self, s: &AppState, cx: &App) -> FocusHandle {
        let cancel = match Dialog::of(s) {
            Some(Dialog::Confirm) => s.confirm.as_ref().is_some_and(|c| !c.undoable),
            Some(Dialog::Modal(Modal::RemoveWorktree)) => s
                .remove_worktree
                .as_ref()
                .is_some_and(|q| q.stage != RemoveStage::Removing),
            _ => false,
        };
        if cancel {
            return self.cancel_focus.clone();
        }
        let first = self
            .forms
            .credential
            .as_ref()
            .and_then(|c| c.username.clone().or_else(|| c.secret.clone()))
            .or_else(|| self.forms.branch.clone());
        first
            .map(|i| i.read(cx).focus_handle(cx))
            .or_else(|| self.profile_autofocus(cx))
            .or_else(|| self.init_autofocus(cx))
            .or_else(|| self.worktree_autofocus(s, cx))
            .unwrap_or_else(|| self.focus.clone())
    }
}

/// Writes a field's value; reports whether it changed.
fn replace(slot: &mut String, value: String) -> bool {
    if *slot == value {
        return false;
    }
    *slot = value;
    true
}

/// Shows `value` in `input` unless it already does (the store changed it, or the dialog just
/// opened); typing goes the other way through the input's subscription.
fn sync_input(input: &Entity<InputState>, value: &str, window: &mut Window, cx: &mut App) {
    if input.read(cx).value().as_ref() != value {
        let value = value.to_owned();
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

/// [`sync_input`] for a folder's field, which then shows the end of a long path: the folder's
/// name is there.
fn sync_folder_input(input: &Entity<InputState>, value: &str, window: &mut Window, cx: &mut App) {
    if input.read(cx).value().as_ref() != value {
        sync_input(input, value, window, cx);
        // The field keeps the offset inside its text.
        input.update(cx, |state, cx| {
            state.set_scroll_offset(point(px(f32::MIN), px(0.0)), cx);
        });
    }
}

impl Focusable for Modals {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Modals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let store = Arc::clone(self.store.read(cx).store());
        let key = dialog_key(&s);
        if key != self.forms_key {
            self.open_forms(&s, window, cx);
            // Each opening of "What's new" starts at the top of its list.
            self.whats_new_scroll.set_offset(point(px(0.0), px(0.0)));
            self.shortcuts_scroll.set_offset(point(px(0.0), px(0.0)));
            self.profile_scroll.set_offset(point(px(0.0), px(0.0)));
            self.whats_new_show_focus.clear();
            self.whats_new_focused = None;
            self.whats_new_entry_bounds.borrow_mut().clear();
            self.forms_key.clone_from(&key);
        }
        let target = self.autofocus(&s, cx);
        self.keeper.sync(key.as_deref(), &target, window, cx);
        let (Some(dialog), Some(title)) = (Dialog::of(&s), dialog_title(&s)) else {
            return div().into_any_element();
        };
        let content = match dialog {
            Dialog::Confirm => self.confirm_dialog(&s, &store, cx),
            Dialog::Modal(m) => match m {
                Modal::InteractiveRebase => self.interactive_rebase_dialog(&s, &store, window, cx),
                Modal::ForcePush => Self::force_push_dialog(&s, &store, cx),
                Modal::PushUpstream => self.push_upstream_dialog(&s, &store, window, cx),
                Modal::Reset => Self::reset_dialog(&s, &store, cx),
                Modal::Checkout => Self::checkout_dialog(&s, &store, cx),
                Modal::Branch => self.branch_dialog(&s, &store, window, cx),
                Modal::Keys => self.shortcuts_dialog(&store, window, cx),
                Modal::Clone => self.clone_dialog(&s, &store, window, cx),
                Modal::PullRequest => self.pull_request_dialog(&s, &store, window, cx),
                Modal::Credential => self.credential_dialog(&s, &store, cx),
                Modal::AnalysisConsent => {
                    self.consent_dialog(&s, &store, ConsentPurpose::Change, window, cx)
                }
                Modal::FlowsConsent => {
                    self.consent_dialog(&s, &store, ConsentPurpose::Flows, window, cx)
                }
                Modal::AnalysisSettings => self.analysis_settings_dialog(&s, &store, cx),
                Modal::Profile => self.profile_dialog(&s, &store, window, cx),
                Modal::Init => self.init_dialog(&s, &store, window, cx),
                Modal::WhatsNew => self.whats_new_dialog(&s, &store, window, cx),
                Modal::ArchExport => self.arch_export_dialog(&s, &store, cx),
                Modal::NewWorktree => self.new_worktree_dialog(&s, &store, window, cx),
                Modal::RemoveWorktree => self.remove_worktree_dialog(&s, &store, cx),
            },
        };
        let t = *theme(cx);
        let viewport = window.viewport_size();
        let name = dialog.name();
        let fields = self.forms.text_fields(cx);
        let focus = self.focus.clone();
        let keys = Arc::clone(&store);
        let backdrop = Arc::clone(&store);
        // The dialogs whose list scrolls with the arrow, page, Home and End keys.
        let notes_scroll = match dialog {
            Dialog::Modal(Modal::WhatsNew) => Some(self.whats_new_scroll.clone()),
            Dialog::Modal(Modal::Keys) => Some(self.shortcuts_scroll.clone()),
            _ => None,
        };
        deferred(
            anchored().position(point(px(0.0), px(0.0))).child(
                div()
                    .id("modal-backdrop")
                    .debug_selector(|| "modal-backdrop".to_owned())
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(overlay::MODAL_MARGIN)
                    .bg(colors::MODAL_BACKDROP)
                    .occlude()
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        if dialog == Dialog::Modal(Modal::Profile) {
                            backdrop.close_profile_editor();
                        } else {
                            backdrop.close_modal();
                        }
                    })
                    .child(trap_tab(
                        div()
                            .id(SharedString::from(format!("dialog-{name}")))
                            .debug_selector(move || format!("dialog-{name}"))
                            .role(Role::Dialog)
                            .aria_label(title)
                            .track_focus(&self.focus)
                            .max_w_full()
                            .max_h_full()
                            .overflow_y_scroll()
                            .bg(t.raised)
                            .border_1()
                            .border_color(t.line2)
                            .rounded(radius::DIALOG)
                            .shadow(t.shadow())
                            .text_color(t.text)
                            .font_family(fonts::SANS)
                            .occlude()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                                if let Some(scroll) = &notes_scroll
                                    && whats_new::whats_new_key(
                                        scroll, &focus, &keys, event, window,
                                    )
                                {
                                    cx.stop_propagation();
                                    return;
                                }
                                let typing = fields.iter().any(|f| f.contains_focused(window, cx));
                                dispatch_key(&keys, event, typing, window, cx);
                            })
                            .child(content),
                        &self.focus,
                    )),
            ),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests;

//! "Initialize git repository" (Rust addition, F-028): turns a folder without git into a
//! repository, from a folder tab, its Imagination, the palette or the start screen's "Init new".
//!
//! - "Folder": the path, read-only.
//! - "Default branch": a text field (`main`); Enter in it initialises.
//! - ".gitignore": none, or one of the core's `.gitignore` sets.
//! - "Add a README.md" (on), "Add a licence" (off) with its licence picker (MIT), and
//!   "Make a first commit (as <name>)" (on).
//! - Cancel and Initialize, both disabled while the repository is being created; Escape or a
//!   click on the backdrop cancels (not while it is being created).
//!
//! The form lives in the store ([`AppState::init`](gitaverse_ui_model::AppState::init)); the
//! branch field writes through on every change. An error of a field is shown under it as an
//! announced alert (the branch field then takes the focus); an error of no field (git missing,
//! permission denied) is shown above the buttons.

use std::sync::Arc;

use gitaverse_ui_model::init::{INIT_DIALOG_TITLE, InitField};
use gitaverse_ui_model::{AppState, AppStore, InitError};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{Button, announced, field, labelled};
use gitaverse_ui_theme::{Theme, fonts, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState};

use super::Modals;
use super::dialogs::modal_body;
use super::sync_input;
use crate::widgets::{CheckBox, Select, SelectMsg, modal_actions, modal_text, modal_title};

/// The dialog's width.
const WIDTH: Pixels = px(480.0);
/// The licence picker's width.
const LICENCE_WIDTH: Pixels = px(150.0);

/// The branch field's visible and accessible name.
pub const BRANCH_LABEL: &str = "Default branch";
/// The `.gitignore` picker's visible and accessible name.
pub const GITIGNORE_LABEL: &str = ".gitignore";
/// The `.gitignore` picker's first option.
pub const NO_GITIGNORE: &str = "None";
/// The README check box.
pub const README_LABEL: &str = "Add a README.md";
/// The licence check box.
pub const LICENCE_LABEL: &str = "Add a licence";
/// The licence picker's accessible name.
pub const LICENCE_PICKER_LABEL: &str = "Licence";
/// What the status line says while the repository is being created.
pub const INIT_RUNNING_TEXT: &str = "Creating the repository…";

/// The label of the first-commit check box: `Make a first commit (as <name>)`, without a name
/// while the profile is unknown, or what is missing when git has no name and email yet (the
/// commit is then skipped).
pub fn first_commit_label(s: &AppState) -> String {
    let missing = s
        .profile
        .view
        .as_ref()
        .is_some_and(|v| !v.global.complete());
    if missing {
        return "Make a first commit (needs your git name and email)".to_owned();
    }
    match s.init_commit_as() {
        Some(name) => format!("Make a first commit (as {name})"),
        None => "Make a first commit".to_owned(),
    }
}

/// The `.gitignore` picker's options (`None` first) and the one chosen.
pub fn gitignore_options(s: &AppState) -> (Vec<SharedString>, usize) {
    let mut options: Vec<SharedString> = vec![NO_GITIGNORE.into()];
    if let Some(t) = &s.init.templates {
        options.extend(t.gitignore.iter().map(|n| SharedString::from(n.clone())));
    }
    let selected = s
        .init
        .gitignore
        .first()
        .and_then(|g| options.iter().position(|o| o.as_ref() == g.as_str()))
        .unwrap_or(0);
    (options, selected)
}

/// The licence picker's options and the one chosen (the form's licence even before the
/// catalogue arrives).
pub fn licence_options(s: &AppState) -> (Vec<SharedString>, usize) {
    let mut options: Vec<SharedString> = s
        .init
        .templates
        .as_ref()
        .map(|t| t.licences.iter().map(|l| l.clone().into()).collect())
        .unwrap_or_default();
    let id = s.init.licence_id.as_str();
    let selected = match options.iter().position(|o| o.as_ref() == id) {
        Some(i) => i,
        None if !id.is_empty() => {
            options.push(id.to_owned().into());
            options.len() - 1
        }
        None => 0,
    };
    (options, selected)
}

/// A stable name of a field's error (element ids, test selectors).
fn field_name(f: InitField) -> &'static str {
    match f {
        InitField::Branch => "branch",
        InitField::Gitignore => "gitignore",
        InitField::Licence => "licence",
    }
}

/// The visible label above a field.
fn field_label(text: &'static str, t: &Theme) -> Div {
    div().text_size(font::SMALL).text_color(t.muted).child(text)
}

/// An error, drawn in the danger colour, an alert a screen reader announces.
fn error_text(slot: &'static str, message: &str, t: &Theme) -> AnyElement {
    let id = SharedString::from(format!("init-error-{slot}"));
    let debug = format!("init-error-{slot}");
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

/// The fields of the open init dialog.
pub(super) struct InitInputs {
    pub(super) branch: Entity<InputState>,
    /// The error last shown, so focus moves to its field once per error.
    shown_error: Option<InitError>,
}

impl Modals {
    /// The branch field for the dialog that just opened, bound to the store.
    pub(super) fn init_form(
        &mut self,
        s: &AppState,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let value = s.init.branch.clone();
        let branch = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .placeholder("main")
        });
        let store = self.store.clone();
        let subscription = cx.subscribe_in(&branch, window, move |_, input, event, _, cx| {
            let store = store.read(cx).store();
            match event {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    if store.state().init.branch != value {
                        store.set_init_branch(value);
                    }
                }
                InputEvent::PressEnter { .. } => store.submit_init(),
                _ => {}
            }
        });
        self.forms.subscriptions.push(subscription);
        self.forms.init = Some(InitInputs {
            branch,
            shown_error: None,
        });
    }

    /// The branch field (it takes the focus when the dialog opens).
    pub(super) fn init_autofocus(&self, cx: &App) -> Option<FocusHandle> {
        self.forms
            .init
            .as_ref()
            .map(|f| f.branch.read(cx).focus_handle(cx))
    }

    /// Moves the focus to the branch field when a new error is shown there, once per error.
    fn focus_init_error(
        &mut self,
        error: Option<&InitError>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(form) = &mut self.forms.init else {
            return;
        };
        if form.shown_error.as_ref() == error {
            return;
        }
        form.shown_error = error.cloned();
        if error.is_some_and(|e| e.field == Some(InitField::Branch)) {
            let target = form.branch.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&target, cx));
        }
    }

    /// A select of this dialog: its open state is the view's.
    fn init_select(
        &self,
        id: &'static str,
        label: &'static str,
        (options, selected): (Vec<SharedString>, usize),
        cx: &mut Context<'_, Self>,
        pick: impl Fn(&str) + 'static,
    ) -> Select {
        let select_id: SharedString = id.into();
        let open = self.open_select.as_ref() == Some(&select_id);
        let view = cx.entity().downgrade();
        let names = options.clone();
        Select::new(select_id.clone(), label, options, selected, open)
            .field()
            .on_msg(move |msg, _, cx| {
                if let SelectMsg::Pick(i) = msg
                    && let Some(name) = names.get(i)
                {
                    pick(name);
                }
                let id = select_id.clone();
                view.update(cx, |this, cx| {
                    this.open_select = (msg == SelectMsg::Open).then_some(id);
                    cx.notify();
                })
                .ok();
            })
    }

    /// "Initialize git repository".
    pub(super) fn init_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let f = &s.init;
        self.focus_init_error(f.error.as_ref(), window, cx);
        let Some(branch) = self.forms.init.as_ref().map(|i| i.branch.clone()) else {
            return div().into_any_element();
        };
        sync_input(&branch, &f.branch, window, cx);
        let running = f.running;

        let folder = div()
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(field_label("Folder", &t))
            .child(
                labelled("init-folder", format!("Folder {}", f.folder))
                    .debug_selector({
                        let folder = f.folder.clone();
                        move || format!("init-folder:{folder}")
                    })
                    .px(space::PX8)
                    .py(space::PX6)
                    .rounded(gitaverse_ui_theme::metrics::radius::FIELD)
                    .border_1()
                    .border_color(t.line)
                    .bg(t.panel)
                    .font_family(fonts::MONO)
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .truncate()
                    .child(f.folder.clone()),
            );

        let branch_field = div()
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(field_label(BRANCH_LABEL, &t))
            .child(field(&branch, BRANCH_LABEL, &t).font_family(fonts::MONO))
            .children(
                f.error_at(InitField::Branch)
                    .map(|m| error_text(field_name(InitField::Branch), m, &t)),
            );

        let gitignore = {
            let pick = Arc::clone(store);
            let select = self.init_select(
                "init-gitignore",
                GITIGNORE_LABEL,
                gitignore_options(s),
                cx,
                move |name| {
                    pick.set_init_gitignore((name != NO_GITIGNORE).then(|| name.to_owned()));
                },
            );
            let note = match (&f.templates, &f.templates_error) {
                (_, Some(e)) => Some(format!("The templates could not be loaded: {e}")),
                (None, None) => Some("Loading the templates…".to_owned()),
                (Some(_), None) => None,
            };
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .child(field_label(GITIGNORE_LABEL, &t))
                .child(select)
                .children(note.map(|n| {
                    modal_text("init-templates-note", n.clone(), &t)
                        .text_size(font::SMALL)
                        .child(n)
                }))
                .children(
                    f.error_at(InitField::Gitignore)
                        .map(|m| error_text(field_name(InitField::Gitignore), m, &t)),
                )
        };

        let readme = {
            let toggle = Arc::clone(store);
            let on = f.readme;
            CheckBox::new("init-readme", README_LABEL, on)
                .on_toggle(move |_, _| toggle.set_init_readme(!on))
        };
        let licence = {
            let toggle = Arc::clone(store);
            let on = f.licence;
            let check = CheckBox::new("init-licence", LICENCE_LABEL, on)
                .on_toggle(move |_, _| toggle.set_init_licence(!on));
            let pick = Arc::clone(store);
            let select = self
                .init_select(
                    "init-licence-id",
                    LICENCE_PICKER_LABEL,
                    licence_options(s),
                    cx,
                    move |id| {
                        pick.set_init_licence_id(id);
                        // Choosing a licence asks for one.
                        pick.set_init_licence(true);
                    },
                )
                .width(LICENCE_WIDTH);
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::PX12)
                        .child(check)
                        .child(select),
                )
                .children(
                    f.error_at(InitField::Licence)
                        .map(|m| error_text(field_name(InitField::Licence), m, &t)),
                )
        };
        let first_commit = {
            let toggle = Arc::clone(store);
            let on = f.first_commit;
            CheckBox::new("init-first-commit", first_commit_label(s), on)
                .on_toggle(move |_, _| toggle.set_init_first_commit(!on))
        };

        let status = running.then(|| {
            announced(
                modal_text("init-running", INIT_RUNNING_TEXT, &t)
                    .role(Role::Status)
                    .debug_selector(|| "init-running".to_owned())
                    .child(INIT_RUNNING_TEXT),
                false,
            )
        });
        let general = f.general_error().map(|m| error_text("general", m, &t));

        let cancel = {
            let store = Arc::clone(store);
            Button::new("init-cancel", "Cancel")
                .medium()
                .ghost()
                .disabled(running)
                .on_click(move |_, _, _| store.cancel_init())
        };
        let submit = {
            let store = Arc::clone(store);
            Button::new("init-submit", "Initialize")
                .medium()
                .primary()
                .disabled(running)
                .on_click(move |_, _, _| store.submit_init())
        };
        modal_body(WIDTH)
            .child(modal_title(INIT_DIALOG_TITLE))
            .child(folder)
            .child(branch_field)
            .child(gitignore)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::PX10)
                    .text_size(font::UI)
                    .child(readme)
                    .child(licence)
                    .child(first_commit),
            )
            .children(status)
            .children(general)
            .child(modal_actions().child(cancel).child(submit))
            .into_any_element()
    }
}

//! The two worktree dialogs (Rust addition, F-066): "New worktree" and the question before one
//! is removed.
//!
//! "New worktree" makes a second folder with another branch: a new branch (its name and where it
//! starts) or an existing one (a filter over the local and remote branches; Up and Down in the
//! filter move the choice, and a branch that another worktree has is off and says which), and
//! the folder, suggested until it is typed or picked. Enter in a field creates it. What is wrong
//! stands under each field as an announced alert and the first such field takes the focus.
//!
//! The question names the folder and what is lost with it, as the store read it. Cancel has the
//! focus, and the other button is red only when something is lost for good.
//!
//! Both forms live in the store ([`AppState::new_worktree`], [`AppState::remove_worktree`]).
//!
//! [`AppState::new_worktree`]: gitaverse_ui_model::AppState::new_worktree
//! [`AppState::remove_worktree`]: gitaverse_ui_model::AppState::remove_worktree

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_ui_model::worktrees::{NEW_WORKTREE_LEAD, NEW_WORKTREE_TITLE, matching_branches};
use gitaverse_ui_model::{
    AppState, AppStore, BranchChoice, NewWorktree, RemoveStage, RemoveWorktree, WorktreeField,
};
use gitaverse_ui_theme::metrics::{font, icon, overlay, radius, row, space};
use gitaverse_ui_theme::widgets::{
    Button, Seg, SegButton, announced, bare_input, field, filter_box, labelled, static_text,
    tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts, theme};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Rgba, Role, ScrollStrategy,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use gpui_component::input::{InputEvent, InputState, MoveDown, MoveUp};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

use super::Modals;
use super::dialogs::{cancel_button, cancel_button_named, modal_body};
use super::{sync_folder_input, sync_input};
use crate::widgets::{CheckBox, Select, SelectMsg, modal_actions, modal_text, modal_title};

/// The "New worktree" dialog's width.
const NEW_WIDTH: Pixels = px(520.0);
/// The question's width.
const REMOVE_WIDTH: Pixels = px(480.0);
/// The branches shown at once.
const BRANCHES_SHOWN: usize = 7;
/// The dot before a line of what is lost.
const LOST_DOT: Pixels = px(5.0);
/// Above that dot, to the middle of the line's first row.
const LOST_DOT_TOP: Pixels = px(8.0);

/// The new branch's field.
pub const NAME_LABEL: &str = "Branch name";
/// Where the new branch starts.
pub const START_LABEL: &str = "Starts at";
/// The existing branches.
pub const BRANCHES_LABEL: &str = "Branch";
/// The filter of the existing branches.
pub const BRANCH_FILTER_LABEL: &str = "Filter branches";
/// The folder's field.
pub const FOLDER_LABEL: &str = "Folder";
/// The button that makes the worktree.
pub const CREATE_LABEL: &str = "Create worktree";
/// What the status line says while the worktree is being made.
pub const CREATING_TEXT: &str = "Creating the worktree. Checking out its files can take a while.";

/// A stable name of a field (element ids, test selectors).
fn field_name(f: WorktreeField) -> &'static str {
    match f {
        WorktreeField::Name => "name",
        WorktreeField::Start => "start",
        WorktreeField::Branch => "branch",
        WorktreeField::Folder => "folder",
    }
}

/// What a row of the existing branches says after the branch: who uses it, or that it is only
/// on a remote.
fn branch_row_note(c: &BranchChoice) -> Option<String> {
    c.used_by
        .clone()
        .or_else(|| c.remote.then(|| "remote".to_owned()))
}

/// What a row of the existing branches says to screen readers.
fn branch_row_name(c: &BranchChoice) -> String {
    match branch_row_note(c) {
        Some(note) => format!("{}, {note}", c.name),
        None => c.name.clone(),
    }
}

/// An error in the danger colour, an alert a screen reader announces.
fn error_text(slot: &'static str, message: &str, t: &Theme) -> AnyElement {
    let id = SharedString::from(format!("worktree-error-{slot}"));
    let debug = id.to_string();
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

/// The fields of the open "New worktree" dialog.
pub(super) struct WorktreeInputs {
    pub(super) name: Entity<InputState>,
    pub(super) filter: Entity<InputState>,
    pub(super) folder: Entity<InputState>,
    scroll: UniformListScrollHandle,
    /// The branch last scrolled to.
    shown_branch: String,
    /// The errors last shown, so the focus moves to a field once per error.
    shown_errors: BTreeMap<WorktreeField, String>,
}

impl WorktreeInputs {
    pub(super) fn inputs(&self) -> [&Entity<InputState>; 3] {
        [&self.name, &self.filter, &self.folder]
    }
}

impl Modals {
    /// The fields of the dialog that just opened, bound to the store.
    pub(super) fn worktree_form(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        type Write = fn(&AppStore, String);
        let mut bound = |placeholder: &'static str, write: Write| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let store = self.store.clone();
            let subscription = cx.subscribe_in(&input, window, move |_, input, event, _, cx| {
                let store = store.read(cx).store();
                match event {
                    InputEvent::Change => write(store, input.read(cx).value().to_string()),
                    InputEvent::PressEnter { .. } => store.submit_new_worktree(),
                    _ => {}
                }
            });
            self.forms.subscriptions.push(subscription);
            input
        };
        let name = bound("feature/my-branch", |store, value| {
            if form_differs(store, |f| f.name != value) {
                store.set_worktree_name(value);
            }
        });
        let filter = bound(BRANCH_FILTER_LABEL, |store, value| {
            if form_differs(store, |f| f.filter != value) {
                store.set_worktree_filter(value);
            }
        });
        let folder = bound("", |store, value| {
            if form_differs(store, |f| f.folder != value) {
                store.set_worktree_folder(value);
            }
        });
        self.forms.worktree = Some(WorktreeInputs {
            name,
            filter,
            folder,
            scroll: UniformListScrollHandle::new(),
            shown_branch: String::new(),
            shown_errors: BTreeMap::new(),
        });
    }

    /// The field that takes the focus when the dialog opens: the branch's.
    pub(super) fn worktree_autofocus(&self, s: &AppState, cx: &App) -> Option<FocusHandle> {
        let inputs = self.forms.worktree.as_ref()?;
        let first = if s.new_worktree.as_ref()?.new_branch {
            &inputs.name
        } else {
            &inputs.filter
        };
        Some(first.read(cx).focus_handle(cx))
    }

    /// Moves the focus to the first field that has an error it did not have before.
    fn focus_worktree_error(
        &mut self,
        form: &NewWorktree,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(inputs) = &mut self.forms.worktree else {
            return;
        };
        let new = form
            .errors
            .iter()
            .find(|(field, why)| inputs.shown_errors.get(*field) != Some(*why))
            .map(|(field, _)| *field);
        inputs.shown_errors.clone_from(&form.errors);
        let input = match new {
            Some(WorktreeField::Name) => &inputs.name,
            Some(WorktreeField::Branch) => &inputs.filter,
            Some(WorktreeField::Folder) => &inputs.folder,
            // The list of starts has the reason under it; no field to type in.
            Some(WorktreeField::Start) | None => return,
        };
        let target = input.read(cx).focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&target, cx));
    }

    /// "New worktree".
    pub(super) fn new_worktree_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let Some(f) = &s.new_worktree else {
            return div().into_any_element();
        };
        self.focus_worktree_error(f, window, cx);
        let Some(inputs) = &self.forms.worktree else {
            return div().into_any_element();
        };
        let (name, filter, folder) = (
            inputs.name.clone(),
            inputs.filter.clone(),
            inputs.folder.clone(),
        );
        sync_input(&name, &f.name, window, cx);
        sync_input(&filter, &f.filter, window, cx);
        sync_folder_input(&folder, &f.folder, window, cx);

        let kind = Seg::new("worktree-kind", "What it checks out").children(
            [
                ("worktree-new", "New branch", true),
                ("worktree-existing", "Existing branch", false),
            ]
            .map(|(id, label, new)| {
                let pick = Arc::clone(store);
                SegButton::new(id, label)
                    .on(f.new_branch == new)
                    .on_click(move |_, _, _| pick.set_worktree_new_branch(new))
            }),
        );
        let branch = if f.new_branch {
            let start = self.start_select(s, f, store, cx);
            vec![
                labelled_field(
                    NAME_LABEL,
                    field(&name, NAME_LABEL, &t).font_family(fonts::MONO),
                    f,
                    WorktreeField::Name,
                    &t,
                ),
                labelled_field(START_LABEL, start, f, WorktreeField::Start, &t),
            ]
        } else {
            let list = self.branch_list(s, f, store, &filter, window, cx);
            vec![labelled_field(
                BRANCHES_LABEL,
                list,
                f,
                WorktreeField::Branch,
                &t,
            )]
        };
        let place = {
            let choose = Arc::clone(store);
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(
                    div().flex_1().min_w_0().child(
                        field(&folder, FOLDER_LABEL, &t)
                            .font_family(fonts::MONO)
                            .text_size(font::SMALL),
                    ),
                )
                .child(
                    Button::new("worktree-choose", "Choose…")
                        .medium()
                        .disabled(f.running)
                        .aria_label("Choose the folder")
                        .on_click(move |_, _, _| choose.pick_worktree_folder()),
                )
        };
        let submit = {
            let store = Arc::clone(store);
            Button::new("worktree-create", CREATE_LABEL)
                .medium()
                .primary()
                .disabled(f.running)
                .on_click(move |_, _, _| store.submit_new_worktree())
        };
        modal_body(NEW_WIDTH)
            .child(modal_title(NEW_WORKTREE_TITLE))
            .child(modal_text("worktree-lead", NEW_WORKTREE_LEAD, &t).child(NEW_WORKTREE_LEAD))
            .child(div().flex().child(kind))
            .children(branch)
            .child(labelled_field(
                FOLDER_LABEL,
                place,
                f,
                WorktreeField::Folder,
                &t,
            ))
            .children(
                f.running
                    .then(|| status("worktree-creating", CREATING_TEXT, &t)),
            )
            .children(f.error.as_deref().map(|m| error_text("general", m, &t)))
            .child(
                modal_actions()
                    .child(cancel_button(store).disabled(f.running))
                    .child(submit),
            )
            .into_any_element()
    }

    /// Where the new branch starts.
    fn start_select(
        &self,
        s: &AppState,
        f: &NewWorktree,
        store: &Arc<AppStore>,
        cx: &mut Context<'_, Self>,
    ) -> Select {
        let choices = s.worktree_start_choices();
        let selected = choices.iter().position(|c| c.value == f.start);
        let labels: Vec<SharedString> = choices.iter().map(|c| c.label.clone().into()).collect();
        let id: SharedString = "worktree-start".into();
        let open = self.open_select.as_ref() == Some(&id);
        let view = cx.entity().downgrade();
        let pick = Arc::clone(store);
        Select::new(id.clone(), START_LABEL, labels, selected.unwrap_or(0), open)
            .field()
            .width(NEW_WIDTH - overlay::MODAL_PADDING * 2.0)
            .on_msg(move |msg, _, cx| {
                if let SelectMsg::Pick(i) = msg
                    && let Some(choice) = choices.get(i)
                {
                    pick.set_worktree_start(choice.value.clone());
                }
                let id = id.clone();
                view.update(cx, |this, cx| {
                    this.open_select = (msg == SelectMsg::Open).then_some(id);
                    cx.notify();
                })
                .ok();
            })
    }

    /// The filter over the existing branches and the branches it leaves.
    fn branch_list(
        &mut self,
        s: &AppState,
        f: &NewWorktree,
        store: &Arc<AppStore>,
        filter: &Entity<InputState>,
        window: &Window,
        cx: &Context<'_, Self>,
    ) -> Div {
        let t = *theme(cx);
        let choices = s.worktree_branch_choices();
        let shown: Arc<[BranchChoice]> = matching_branches(&choices, &f.filter)
            .into_iter()
            .cloned()
            .collect();
        let chosen: SharedString = f.branch.clone().into();
        if let Some(inputs) = &mut self.forms.worktree
            && inputs.shown_branch != f.branch
        {
            inputs.shown_branch.clone_from(&f.branch);
            if let Some(ix) = shown.iter().position(|c| c.name == f.branch) {
                inputs.scroll.scroll_to_item(ix, ScrollStrategy::Center);
            }
        }
        let scroll = self.forms.worktree.as_ref().map(|i| i.scroll.clone());
        let (up, down) = (Arc::clone(store), Arc::clone(store));
        let find = filter_box(IconName::FilterList, &t)
            .id("worktree-filter")
            .debug_selector(|| "worktree-filter".to_owned())
            .role(Role::ComboBox)
            .aria_label(BRANCH_FILTER_LABEL)
            .aria_expanded(true)
            .when(!chosen.is_empty(), |d| d.aria_value(chosen.clone()))
            .capture_action(move |_: &MoveUp, _, cx| {
                up.step_worktree_branch(false);
                cx.stop_propagation();
            })
            .capture_action(move |_: &MoveDown, _, cx| {
                down.step_worktree_branch(true);
                cx.stop_propagation();
            })
            .child(bare_input(filter, BRANCH_FILTER_LABEL, &t, window, cx));
        let count = shown.len();
        let list = if count == 0 {
            let text = if choices.is_empty() {
                "This repository has no branches yet"
            } else {
                "No branch has this in its name"
            };
            static_text("worktree-no-branch", text)
                .debug_selector(|| "worktree-no-branch".to_owned())
                .p(space::PX10)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .into_any_element()
        } else {
            let pick = Arc::clone(store);
            let rows = uniform_list("worktree-branches", count, move |range, _, cx| {
                let t = *theme(cx);
                range
                    .filter_map(|ix| shown.get(ix))
                    .map(|c| branch_row(c, c.name == chosen.as_ref(), &pick, &t))
                    .collect()
            })
            .h(row::MENU_ITEM * height_of(count));
            match scroll {
                // Always shown, so that the list doesn't look complete when it is not.
                Some(handle) if count > BRANCHES_SHOWN => div()
                    .relative()
                    .child(rows.track_scroll(&handle).pr(space::PX10))
                    .child(Scrollbar::vertical(&handle).mode(ScrollbarMode::Always))
                    .into_any_element(),
                Some(handle) => rows.track_scroll(&handle).into_any_element(),
                None => rows.into_any_element(),
            }
        };
        div().flex().flex_col().gap(space::PX6).child(find).child(
            div()
                .id("worktree-branch-list")
                .role(Role::ListBox)
                .aria_label(BRANCHES_LABEL)
                .p(space::PX4)
                .rounded(radius::FIELD)
                .border_1()
                .border_color(t.line)
                .bg(t.panel)
                .child(list),
        )
    }

    /// "Remove the worktree x?".
    pub(super) fn remove_worktree_dialog(
        &self,
        s: &AppState,
        store: &Arc<AppStore>,
        cx: &App,
    ) -> AnyElement {
        let t = *theme(cx);
        let Some(q) = &s.remove_worktree else {
            return div().into_any_element();
        };
        let busy = q.stage == RemoveStage::Removing;
        let answered = q.can_remove() || busy;
        let lead = q.lead();
        let cancel = cancel_button_named(store, q.close_button())
            .disabled(busy)
            .track_focus(&self.cancel_focus);
        let unreadable = matches!(q.stage, RemoveStage::Unreadable(_));
        modal_body(REMOVE_WIDTH)
            .child(modal_title(q.title()))
            .when(q.again && answered, |d| d.child(asked_again(&t)))
            .child(match q.stage {
                RemoveStage::Reading => status("remove-reading", &format!("{lead}…"), &t),
                _ => modal_text("remove-lead", lead.clone(), &t)
                    .debug_selector(|| "remove-lead".to_owned())
                    .child(lead)
                    .into_any_element(),
            })
            .when(answered, |d| {
                d.children(lost_lines(q, &t))
                    .children(made_again_line(q, &t))
            })
            .children(q.undo_note().map(|note| {
                modal_text("remove-undo", note, &t)
                    .text_size(font::UI)
                    .child(note)
            }))
            .when(answered, |d| d.children(branch_check(q, store, &t)))
            .when(busy, |d| {
                d.child(status("remove-running", "Removing the worktree…", &t))
            })
            .child(
                modal_actions()
                    .child(cancel)
                    // What can't be read is not removed, so there is nothing to press.
                    .when(!unreadable, |d| d.child(remove_button(q, store))),
            )
            .into_any_element()
    }
}

/// The open form is not what `differs` says it should be.
fn form_differs(store: &AppStore, differs: impl FnOnce(&NewWorktree) -> bool) -> bool {
    store.state().new_worktree.as_ref().is_some_and(differs)
}

/// How many rows high the list of `count` branches is.
fn height_of(count: usize) -> f32 {
    u16::try_from(count.min(BRANCHES_SHOWN)).map_or(1.0, f32::from)
}

/// A control under its visible name, with what is wrong under it.
fn labelled_field(
    label: &'static str,
    control: impl IntoElement,
    f: &NewWorktree,
    at: WorktreeField,
    t: &Theme,
) -> Div {
    let why = f.errors.get(&at);
    div()
        .flex()
        .flex_col()
        .gap(space::PX4)
        .child(
            div()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(label),
        )
        .child(control)
        .children(why.map(|m| error_text(field_name(at), m, t)))
}

/// A line that says what is going on.
fn status(id: &'static str, text: &str, t: &Theme) -> AnyElement {
    announced(
        modal_text(id, text.to_owned(), t)
            .role(Role::Status)
            .debug_selector(move || id.to_owned())
            .child(text.to_owned()),
        false,
    )
    .into_any_element()
}

/// A branch of the list: a click chooses it. One that another worktree has is off.
fn branch_row(c: &BranchChoice, chosen: bool, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
    let id = format!("worktree-branch-{}", c.name);
    let debug = if chosen {
        format!("{id}-chosen")
    } else {
        id.clone()
    };
    let glyph = match (chosen, c.remote) {
        (true, _) => IconName::Check,
        (false, true) => IconName::Cloud,
        (false, false) => IconName::ForkRight,
    };
    let off = c.used_by.is_some();
    let pick = Arc::clone(store);
    let name = c.name.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(Role::ListBoxOption)
        .aria_label(branch_row_name(c))
        .aria_selected(chosen)
        .w_full()
        .flex()
        .items_center()
        .gap(space::PX8)
        .h(row::MENU_ITEM)
        .px(space::PX8)
        .rounded(radius::ROW)
        .text_size(font::UI)
        .text_color(if off { t.faint } else { t.text })
        .when(chosen, |d| d.aria_active_descendant().bg(t.accent_soft))
        .child(
            Icon::new(glyph)
                .size(icon::SMALL)
                .color(match (chosen, off) {
                    (true, _) => t.accent,
                    (false, true) => t.faint,
                    (false, false) => t.muted,
                }),
        )
        .child(div().min_w_0().flex_1().truncate().child(c.name.clone()))
        .children(branch_row_note(c).map(|note| {
            div()
                .min_w_0()
                .truncate()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(note)
        }))
        .tooltip(tooltip(branch_row_name(c)))
        .when(!off, |d| {
            d.cursor_pointer()
                .when(!chosen, |d| d.hover(|s| s.bg(t.surface)))
                .on_click(move |_, _, _| pick.set_worktree_branch(name.clone()))
        })
        .into_any_element()
}

/// The question was answered, but it did not name everything that would be lost.
fn asked_again(t: &Theme) -> AnyElement {
    let text = gitaverse_ui_model::worktrees::CHANGED_MEANWHILE;
    announced(
        labelled("remove-again", text)
            .role(Role::Alert)
            .debug_selector(|| "remove-again".to_owned())
            .flex()
            .items_start()
            .gap(space::PX8)
            .px(space::PX10)
            .py(space::PX8)
            .rounded(radius::FIELD)
            .bg(t.warn_bg)
            .text_size(font::UI)
            .child(Icon::new(IconName::Warning).color(t.warn))
            .child(div().min_w_0().whitespace_normal().child(text)),
        true,
    )
    .into_any_element()
}

/// What is lost, a line each; that nothing is, when every file is committed.
fn lost_lines(q: &RemoveWorktree, t: &Theme) -> Option<Div> {
    let lost = q.lost();
    if lost.is_empty() {
        return (!q.loss.missing).then(|| {
            let text = "Every file in it is committed.";
            div().child(
                modal_text("remove-clean", text, t)
                    .debug_selector(|| "remove-clean".to_owned())
                    .child(text),
            )
        });
    }
    Some(lost_box("remove-lost", lost, t))
}

/// The box "This is lost:" with a red dot before each line; `id` names its parts.
pub(super) fn lost_box(id: &str, lost: Vec<String>, t: &Theme) -> Div {
    let lines = lost
        .into_iter()
        .enumerate()
        .map(|(i, line)| dotted_line(format!("{id}-{i}"), line, t.del));
    div()
        .flex()
        .flex_col()
        .gap(space::PX6)
        .px(space::PX12)
        .py(space::PX10)
        .rounded(radius::FIELD)
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .child(
            static_text(SharedString::from(format!("{id}-head")), "This is lost:")
                .text_size(font::SMALL)
                .text_color(t.muted),
        )
        .children(lines)
}

/// A line of the question after its dot.
fn dotted_line(id: String, line: String, dot: Rgba) -> Stateful<Div> {
    let debug = id.clone();
    labelled(SharedString::from(id), line.clone())
        .debug_selector(move || debug)
        .flex()
        .items_start()
        .gap(space::PX8)
        .text_size(font::UI)
        .child(
            div()
                .flex_none()
                .mt(LOST_DOT_TOP)
                .size(LOST_DOT)
                .rounded_full()
                .bg(dot),
        )
        .child(div().min_w_0().flex_1().whitespace_normal().child(line))
}

/// Build output goes too, but nothing is lost with it: its dot is not red.
fn made_again_line(q: &RemoveWorktree, t: &Theme) -> Option<Stateful<Div>> {
    let line = q.made_again()?;
    Some(
        dotted_line(
            "remove-build".to_owned(),
            format!("{line}. It can be made again."),
            t.muted,
        )
        .px(space::PX12)
        .text_color(t.muted),
    )
}

/// "Also delete the branch x", off until ticked, and what is only on it.
fn branch_check(q: &RemoveWorktree, store: &Arc<AppStore>, t: &Theme) -> Option<Div> {
    let branch = q.branch()?;
    let toggle = Arc::clone(store);
    let on = q.delete_branch;
    let label = format!("Also delete the branch {branch}");
    let stays = q.branch_stays();
    let note = q.branch_note();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(space::PX4)
            .text_size(font::UI)
            .child(
                CheckBox::new("remove-branch", label, on)
                    .on_toggle(move |_, _| toggle.set_worktree_delete_branch(!on)),
            )
            .children(stays.map(|stays| {
                modal_text("remove-branch-stays", stays.clone(), t)
                    .debug_selector(|| "remove-branch-stays".to_owned())
                    .pl(space::PX20)
                    .text_size(font::SMALL)
                    .child(stays)
            }))
            .children(note.map(|note| {
                modal_text("remove-branch-note", note.clone(), t)
                    .debug_selector(|| "remove-branch-note".to_owned())
                    .pl(space::PX20)
                    .text_size(font::SMALL)
                    .when(on, |d| d.text_color(t.del))
                    .child(note)
            })),
    )
}

/// The button that removes it: red only when something is lost for good.
fn remove_button(q: &RemoveWorktree, store: &Arc<AppStore>) -> Button {
    let store = Arc::clone(store);
    let button = Button::new("remove-run", q.button())
        .medium()
        .disabled(!q.can_remove())
        .on_click(move |_, _, _| store.confirm_remove_worktree());
    let button = if q.stage == RemoveStage::Reading {
        button.title("Reading what is lost first")
    } else {
        button
    };
    if q.loses() {
        button.danger()
    } else {
        button.primary()
    }
}

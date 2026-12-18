//! "Export architecture diagrams" (Rust addition, F-198; ui-spec.md section 9): writes the
//! Architecture's diagrams into the repository, between the Gitaverse markers.
//!
//! - **Write to**: three radio choices, `docs/architecture.md` linked from the README, the
//!   README as a section, or another file (with its path field; Enter in it previews again).
//!   The README's size recommends one, and the recommended choice says why.
//! - **Include**: a check box per section and, under them, "What changed since …" (disabled,
//!   with its tooltip, when there is nothing to pin) with the link "Use the view's: …" when the
//!   view's baseline differs from the pinned one. The store decides the request's section of
//!   what changed (`toggle_arch_export_changes`, `use_view_baseline_for_export`); every other
//!   choice passes the open request's `changes` on as it is.
//! - **Colours**: one static chip per kind of part the model holds, in the colour the exported
//!   diagram gives it, with the kind's icon and words, and the sentence that says the file is
//!   written in colour. It has no control: it tells the person exporting that the file will
//!   not be black and white.
//! - **Files that will change**: each file of the plan and what happens to it.
//! - The read-only, virtualised preview of the generated text, and the sentence about the
//!   markers.
//! - Cancel and Export.
//!
//! Its states are the store's ([`ExportDialog`]): Preparing (the preview says so), Ready,
//! Ready with nothing to write (Export disabled), Failed (the reason above the buttons, the
//! dialog stays open) and Writing (both buttons disabled). Choosing a target or a section asks
//! the store for the plan again (`set_arch_export`); Cancel calls `cancel_arch_export`; Escape
//! and a click outside go through the store's `close_modal` like every dialog, which cancels
//! the export; Export calls `confirm_arch_export`. Every sentence comes from the view model
//! (`gitaverse_ui_model::architecture`).

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::architecture::{
    ArchExportPlan, ArchExportRequest, EXPORT_COLOURS_TEXT, EXPORT_MARKERS_TEXT,
    EXPORT_NO_README_TEXT, EXPORT_NOTHING_TEXT, EXPORT_PREPARING, EXPORT_TITLE, ExportChange,
    ExportChangesChoice, ExportChoice, ExportDialog, ExportSections, Tone, export_changes_text,
    export_choice_label, export_file_text, export_kinds, export_no_markers_text,
    export_recommended_text, export_view_choice_text, tone_icon,
};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, announced, field, labelled, static_text};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts, theme};
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled, Window,
    div, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_virtual_list;

use super::Modals;
use super::dialogs::modal_body;
use crate::metrics::dialog;
use crate::widgets::{CheckBox, Choice, modal_actions, modal_text, modal_title};

/// The dialog's width.
const WIDTH: Pixels = px(640.0);
/// The height of a preview line.
const PREVIEW_ROW: Pixels = px(18.0);
/// The height of the preview.
const PREVIEW_HEIGHT: Pixels = px(200.0);
/// The width of the labels in the first column ("Write to", "Include", "Colours").
const LABEL_WIDTH: Pixels = px(72.0);

/// The id of the check box "What changed since …" (its test selector is `check-` and this).
pub const CHANGES_ID: &str = "arch-section-changes";
/// The id of the link "Use the view's: …" (its test selector is `button-` and this).
pub const VIEW_CHOICE_ID: &str = "arch-changes-view";

/// The path "Another file…" starts with.
pub const OTHER_FILE_DEFAULT: &str = "docs/architecture.md";
/// The accessible name of the path field of "Another file…".
pub const OTHER_FILE_LABEL: &str = "Path of the other file";
/// What the preview says while the files are written.
pub const EXPORT_WRITING_TEXT: &str = "Writing…";
/// The heading of the plan's files.
pub const FILES_HEADING: &str = "Files that will change";

/// The sections of an export, in the order of the dialog: an id (element ids, test selectors)
/// and the check box's label.
pub const EXPORT_SECTIONS: [(&str, &str); 7] = [
    ("context", "System context"),
    ("containers", "Containers"),
    ("components", "Components"),
    ("data", "Data model"),
    ("flows", "Key flows"),
    ("pipelines", "CI/CD"),
    ("evidence", "Evidence tables"),
];

/// Whether the section `id` of [`EXPORT_SECTIONS`] is on in `sections` (`false` for an
/// unknown id).
pub fn section_on(sections: &ExportSections, id: &str) -> bool {
    match id {
        "context" => sections.context,
        "containers" => sections.containers,
        "components" => sections.components,
        "data" => sections.data,
        "flows" => sections.flows,
        "pipelines" => sections.pipelines,
        "evidence" => sections.evidence,
        _ => false,
    }
}

/// `sections` with the section `id` switched to `on` (unchanged for an unknown id).
pub fn with_section(sections: ExportSections, id: &str, on: bool) -> ExportSections {
    let mut s = sections;
    match id {
        "context" => s.context = on,
        "containers" => s.containers = on,
        "components" => s.components = on,
        "data" => s.data = on,
        "flows" => s.flows = on,
        "pipelines" => s.pipelines = on,
        "evidence" => s.evidence = on,
        _ => {}
    }
    s
}

/// A stable word for a target (element ids, test selectors: `arch-target-docs`).
pub fn target_name(choice: &ExportChoice) -> &'static str {
    match choice {
        ExportChoice::Docs => "docs",
        ExportChoice::Readme => "readme",
        ExportChoice::Other(_) => "other",
    }
}

/// The target the dialog shows as chosen: the request's, else the one the plan recommends.
pub fn chosen_target(
    request: &ArchExportRequest,
    plan: Option<&ArchExportPlan>,
) -> Option<ExportChoice> {
    request
        .choice
        .clone()
        .or_else(|| plan.map(|p| p.recommended.clone()))
}

/// Whether the plan writes nothing (every file already holds exactly this).
pub fn writes_nothing(plan: &ArchExportPlan) -> bool {
    plan.files
        .iter()
        .all(|f| f.change == ExportChange::Unchanged)
}

/// The Export dialog's own field while it is open: the path of "Another file…", and the
/// preview's lines, split once per plan.
#[derive(Default)]
pub(super) struct ArchExportForm {
    pub(super) path: Option<Entity<InputState>>,
    preview: Option<(Arc<str>, Rc<Vec<SharedString>>)>,
}

/// The visible label of a row of the dialog.
fn row_label(text: &'static str, t: &Theme) -> Div {
    div()
        .w(LABEL_WIDTH)
        .flex_none()
        .pt(space::PX2)
        .text_size(font::SMALL)
        .text_color(t.muted)
        .child(text)
}

/// A stable lower-case word for a kind (element ids, test selectors: `arch-colour-service`).
pub fn tone_key(tone: Tone) -> String {
    format!("{tone:?}").to_lowercase()
}

/// The icon of a kind (the view model names it; the kinds use existing glyphs only).
fn kind_icon(tone: Tone) -> IconName {
    IconName::from_name(tone_icon(None, tone)).unwrap_or(IconName::Widgets)
}

/// The open dialog's request and state, when the active tab's Architecture has an export open.
fn open_export(s: &AppState) -> Option<(ArchExportRequest, ExportDialog)> {
    s.active_architecture()?.export.clone()
}

impl Modals {
    /// The path field for the dialog that just opened: the request's other file, else
    /// [`OTHER_FILE_DEFAULT`]; Enter previews that file again.
    pub(super) fn arch_export_form(
        &mut self,
        s: &AppState,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let value = match open_export(s).and_then(|(r, _)| r.choice) {
            Some(ExportChoice::Other(path)) => path,
            _ => OTHER_FILE_DEFAULT.to_owned(),
        };
        let path = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .placeholder(OTHER_FILE_DEFAULT)
        });
        let subscription = cx.subscribe(&path, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let value = input.read(cx).value().trim().to_owned();
                let store = Arc::clone(this.store.read(cx).store());
                preview_other(&store, value);
            }
        });
        self.forms.subscriptions.push(subscription);
        self.forms.arch_export = ArchExportForm {
            path: Some(path),
            preview: None,
        };
    }

    fn arch_preview_lines(&mut self, text: &Arc<str>) -> Rc<Vec<SharedString>> {
        if let Some((t, lines)) = &self.forms.arch_export.preview
            && Arc::ptr_eq(t, text)
        {
            return Rc::clone(lines);
        }
        let lines: Rc<Vec<SharedString>> = Rc::new(
            text.lines()
                .map(|l| SharedString::from(l.to_owned()))
                .collect(),
        );
        self.forms.arch_export.preview = Some((Arc::clone(text), Rc::clone(&lines)));
        lines
    }

    fn render_arch_preview(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let Some((_, lines)) = &self.forms.arch_export.preview else {
            return Vec::new();
        };
        let lines = Rc::clone(lines);
        range
            .filter_map(|i| {
                Some(
                    div()
                        .h(PREVIEW_ROW)
                        .whitespace_nowrap()
                        .text_color(t.text)
                        .child(lines.get(i)?.clone())
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// The radio choices of "Write to", the recommended one saying why, and the path field
    /// under "Another file…" while it is chosen.
    fn arch_targets(
        &self,
        request: &ArchExportRequest,
        plan: Option<&ArchExportPlan>,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &Context<'_, Self>,
    ) -> Div {
        let chosen = chosen_target(request, plan);
        let path = self.forms.arch_export.path.clone();
        let typed = path
            .as_ref()
            .map(|p| p.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let other = ExportChoice::Other(if typed.is_empty() {
            OTHER_FILE_DEFAULT.to_owned()
        } else {
            typed
        });
        let recommended = plan.and_then(|p| {
            export_recommended_text(p).map(|text| (target_name(&p.recommended), text))
        });
        let choices = [ExportChoice::Docs, ExportChoice::Readme, other].map(|choice| {
            let name = target_name(&choice);
            let on = chosen.as_ref().is_some_and(|c| target_name(c) == name);
            let sub = recommended
                .as_ref()
                .filter(|(r, _)| *r == name)
                .map(|(_, text)| text.clone())
                .unwrap_or_default();
            let pick = Arc::clone(store);
            let sections = request.sections;
            let changes = request.changes.clone();
            let current = request.choice.clone();
            let label = export_choice_label(&choice);
            let choice = Some(choice);
            Choice::new(
                SharedString::from(format!("arch-target-{name}")),
                label,
                sub,
                on,
            )
            .on_pick(move |_, _| {
                if current != choice {
                    pick.set_arch_export(ArchExportRequest {
                        choice: choice.clone(),
                        sections,
                        changes: changes.clone(),
                    });
                }
            })
        });
        let other_chosen = matches!(chosen, Some(ExportChoice::Other(_)));
        div()
            .flex()
            .items_start()
            .gap(space::PX8)
            .child(row_label("Write to", t))
            .child(
                div()
                    .id("arch-targets")
                    .role(Role::RadioGroup)
                    .aria_label("Write to")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(space::PX6)
                    .children(choices)
                    .children(path.filter(|_| other_chosen).map(|input| {
                        div()
                            .debug_selector(|| "arch-path-field".to_owned())
                            .child(field(&input, OTHER_FILE_LABEL, t).font_family(fonts::MONO))
                    })),
            )
    }

    /// The check box "What changed since …" under the sections (disabled with its tooltip
    /// when there is nothing to pin), and the link "Use the view's: …" when the view's own
    /// baseline differs from the pinned one.
    fn arch_changes(choice: &ExportChangesChoice, store: &Arc<AppStore>) -> Div {
        let check = CheckBox::new(CHANGES_ID, export_changes_text(choice), choice.on);
        let check = if let Some(reason) = &choice.disabled {
            let debug = format!("arch-changes-disabled:{reason}");
            div()
                .debug_selector(move || debug)
                .child(check.disabled_because(reason.clone()))
                .into_any_element()
        } else {
            let toggle = Arc::clone(store);
            let on = choice.on;
            check
                .on_toggle(move |_, _| toggle.toggle_arch_export_changes(!on))
                .into_any_element()
        };
        let link = choice.view_choice.as_ref().map(|pin| {
            let switch = Arc::clone(store);
            Button::new(VIEW_CHOICE_ID, export_view_choice_text(pin))
                .small()
                .link()
                .on_click(move |_, _, _| switch.use_view_baseline_for_export())
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(space::PX12)
            .gap_y(space::PX4)
            .child(check)
            .children(link)
    }

    /// The check boxes of "Include".
    fn arch_sections(request: &ArchExportRequest, store: &Arc<AppStore>, t: &Theme) -> Div {
        let boxes = EXPORT_SECTIONS.map(|(id, label)| {
            let on = section_on(&request.sections, id);
            let toggle = Arc::clone(store);
            let request = request.clone();
            CheckBox::new(SharedString::from(format!("arch-section-{id}")), label, on).on_toggle(
                move |_, _| {
                    toggle.set_arch_export(ArchExportRequest {
                        choice: request.choice.clone(),
                        sections: with_section(request.sections, id, !on),
                        changes: request.changes.clone(),
                    });
                },
            )
        });
        div()
            .flex()
            .items_start()
            .gap(space::PX8)
            .child(row_label("Include", t))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .flex_1()
                    .min_w_0()
                    .gap_x(space::PX14)
                    .gap_y(space::PX6)
                    .text_size(font::UI)
                    .children(boxes),
            )
    }

    /// "Include": the section check boxes and, under them, "What changed since …".
    fn arch_include(
        request: &ArchExportRequest,
        changes: Option<&ExportChangesChoice>,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(space::PX6)
            .child(Self::arch_sections(request, store, t))
            .children(changes.map(|c| {
                div()
                    .flex()
                    .gap(space::PX8)
                    .text_size(font::UI)
                    .child(div().w(LABEL_WIDTH).flex_none())
                    .child(Self::arch_changes(c, store))
            }))
    }

    /// "Colours": a static chip per kind of the model, in the kind's colour with its icon and
    /// words, and the sentence under it.
    fn arch_colours(kinds: &[Tone], t: &Theme) -> Div {
        let chips = kinds.iter().map(|tone| {
            let label = tone.label();
            let key = tone_key(*tone);
            let debug = format!("arch-colour-{key}");
            labelled(SharedString::from(format!("arch-colour-{key}")), label)
                .debug_selector(move || debug)
                .flex()
                .items_center()
                .gap(space::PX6)
                .text_size(font::SMALL)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(dialog::ARCH_KIND_CHIP)
                        .rounded(radius::SM)
                        .bg(t.arch_color(*tone))
                        .child(
                            Icon::new(kind_icon(*tone))
                                .size(dialog::ARCH_KIND_ICON)
                                .color(t.ink),
                        ),
                )
                .child(label)
        });
        div()
            .flex()
            .items_start()
            .gap(space::PX8)
            .child(row_label("Colours", t))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(space::PX6)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x(space::PX12)
                            .gap_y(space::PX6)
                            .children(chips),
                    )
                    .child(
                        modal_text("arch-colours-text", EXPORT_COLOURS_TEXT, t)
                            .text_size(font::SMALL)
                            .child(EXPORT_COLOURS_TEXT),
                    ),
            )
    }

    /// "Files that will change", the notes of the plan, and the preview with the sentence about
    /// the markers.
    fn arch_plan(&mut self, plan: &ArchExportPlan, t: &Theme, cx: &mut Context<'_, Self>) -> Div {
        let files = plan.files.iter().map(|f| {
            let text = export_file_text(f);
            let name = format!("{}: {text}", f.path);
            let debug = format!("arch-file-{}:{text}", f.path);
            labelled(SharedString::from(format!("arch-file-{}", f.path)), name)
                .debug_selector(move || debug)
                .flex()
                .gap(space::PX12)
                .text_size(font::UI)
                .child(
                    div()
                        .min_w_0()
                        .flex_none()
                        .font_family(fonts::MONO)
                        .text_size(font::CODE)
                        .child(f.path.clone()),
                )
                .child(div().min_w_0().text_color(t.muted).child(text))
        });
        let mut notes: Vec<String> = plan
            .files
            .iter()
            .filter_map(export_no_markers_text)
            .collect();
        if plan.readme_lines.is_none() {
            notes.push(EXPORT_NO_README_TEXT.to_owned());
        }
        let notes = notes.into_iter().enumerate().map(|(i, n)| {
            modal_text(
                SharedString::from(format!("arch-export-note-{i}")),
                n.clone(),
                t,
            )
            .text_size(font::SMALL)
            .child(n)
        });
        let nothing = writes_nothing(plan).then(|| {
            announced(
                modal_text("arch-export-nothing", EXPORT_NOTHING_TEXT, t)
                    .role(Role::Status)
                    .debug_selector(|| "arch-export-nothing".to_owned())
                    .text_color(t.text)
                    .child(EXPORT_NOTHING_TEXT),
                false,
            )
        });
        let lines = self.arch_preview_lines(&plan.preview);
        let count = lines.len();
        let sizes = Rc::new(vec![size(WIDTH, PREVIEW_ROW); count]);
        let preview = div()
            .id("arch-export-preview")
            .debug_selector(|| "arch-export-preview".to_owned())
            .role(Role::Document)
            .aria_label(format!("Preview, read-only, {count} lines"))
            .h(PREVIEW_HEIGHT)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.line)
            .bg(t.code)
            .px(space::PX8)
            .font_family(fonts::MONO)
            .text_size(font::LABEL)
            .child(
                v_virtual_list(
                    cx.entity(),
                    "arch-export-preview-rows",
                    sizes,
                    |this: &mut Self, range, window, cx| {
                        this.render_arch_preview(range, window, cx)
                    },
                )
                .size_full(),
            );
        div()
            .flex()
            .flex_col()
            .gap(space::PX6)
            .child(static_text("arch-export-files-heading", FILES_HEADING).text_size(font::UI))
            .child(
                div()
                    .id("arch-export-files")
                    .role(Role::List)
                    .aria_label(FILES_HEADING)
                    .flex()
                    .flex_col()
                    .gap(space::PX4)
                    .pl(space::PX8)
                    .children(files),
            )
            .children(notes)
            .children(nothing)
            .child(preview)
            .child(
                modal_text("arch-export-markers", EXPORT_MARKERS_TEXT, t)
                    .text_size(font::SMALL)
                    .child(EXPORT_MARKERS_TEXT),
            )
    }

    /// The preview area while there is no plan: "Preparing…" or "Writing…".
    fn arch_waiting(text: &'static str, t: &Theme) -> AnyElement {
        let debug = format!("arch-export-waiting:{text}");
        announced(
            labelled("arch-export-waiting", text)
                .role(Role::Status)
                .debug_selector(move || debug)
                .flex()
                .items_center()
                .justify_center()
                .h(PREVIEW_HEIGHT)
                .rounded(radius::FIELD)
                .border_1()
                .border_color(t.line)
                .bg(t.code)
                .text_size(font::UI)
                .text_color(t.muted)
                .child(text),
            false,
        )
        .into_any_element()
    }

    /// "Export architecture diagrams".
    pub(super) fn arch_export_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let Some((request, state)) = open_export(s) else {
            return div().into_any_element();
        };
        let changes = s
            .active_architecture()
            .and_then(|v| v.export_changes.clone());
        let kinds = s
            .active_architecture()
            .and_then(|v| v.model.as_deref())
            .map(export_kinds)
            .unwrap_or_default();
        let plan = match &state {
            ExportDialog::Ready(plan) => Some(Arc::clone(plan)),
            _ => None,
        };
        let writing = state == ExportDialog::Writing;
        let body = match &state {
            ExportDialog::Ready(plan) => Some(self.arch_plan(plan, &t, cx).into_any_element()),
            ExportDialog::Writing => Some(Self::arch_waiting(EXPORT_WRITING_TEXT, &t)),
            ExportDialog::Preparing => Some(Self::arch_waiting(EXPORT_PREPARING, &t)),
            ExportDialog::Failed(_) => None,
        };
        let failed = match &state {
            ExportDialog::Failed(reason) => Some(reason.clone()),
            _ => None,
        };
        let error = failed.map(|reason| {
            announced(
                labelled("arch-export-error", reason.clone())
                    .role(Role::Alert)
                    .debug_selector({
                        let reason = reason.clone();
                        move || format!("arch-export-error:{reason}")
                    })
                    .text_size(font::UI)
                    .text_color(t.del)
                    .whitespace_normal()
                    .child(reason),
                true,
            )
        });
        let can_export = plan.as_deref().is_some_and(|p| !writes_nothing(p));
        let cancel = {
            let store = Arc::clone(store);
            Button::new("arch-export-cancel", "Cancel")
                .medium()
                .ghost()
                .disabled(writing)
                .on_click(move |_, _, _| store.cancel_arch_export())
        };
        let export = {
            let store = Arc::clone(store);
            Button::new("arch-export-confirm", "Export")
                .medium()
                .primary()
                .icon(IconName::Download)
                .disabled(!can_export)
                .on_click(move |_, _, _| store.confirm_arch_export())
        };
        modal_body(WIDTH)
            .child(modal_title(EXPORT_TITLE))
            .child(self.arch_targets(&request, plan.as_deref(), store, &t, cx))
            .child(Self::arch_include(&request, changes.as_ref(), store, &t))
            .child(Self::arch_colours(&kinds, &t))
            .children(body)
            .children(error)
            .child(modal_actions().child(cancel).child(export))
            .into_any_element()
    }
}

/// Previews the export into the other file at `path` (Enter in the path field), keeping the
/// sections; nothing for an empty path.
fn preview_other(store: &AppStore, path: String) {
    if path.is_empty() {
        return;
    }
    let s = store.state();
    let Some((request, _)) = open_export(&s) else {
        return;
    };
    drop(s);
    store.set_arch_export(ArchExportRequest {
        choice: Some(ExportChoice::Other(path)),
        sections: request.sections,
        changes: request.changes,
    });
}

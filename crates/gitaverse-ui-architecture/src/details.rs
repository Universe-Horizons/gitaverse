//! [`ArchDetails`]: the right panel of Architecture (ui-spec.md section 7): the selected
//! part's header, attributes, the evidence that proves it (each row expands to the cited lines,
//! read through the store), its relations and notes; with a baseline its age line ("Fairly new:
//! added 3 days ago, in 9f1c2ab."), its "Changes since …" section, and for a removed part the
//! note that its evidence is read from the baseline commit; at its end the button "Back to the
//! changes" ("Clear the selection" without a comparison), as Escape. Without a selection, the
//! list of changes since the baseline (each row selects its part), then the hint.
//!
//! Every text is `gitaverse_ui_model::architecture::arch_details`; this view lays it out and calls
//! the store: an evidence row loads its excerpt, Copy copies "path:line", a relation row
//! selects the other part, its label the relation itself, and Open file asks the system to open
//! the file.
//!
//! On the Flows tab a selected message shows instead: its number, its text, its two ends and its
//! evidence (`step_details`, [`step`]).
//!
//! Curation (ui-spec.md section 11): a `MoreHoriz` menu on the header offers what
//! `curation_menu` allows: **Rename…** puts a field in place of the name, **Add a note…** a field
//! under the header (Enter applies, Escape cancels), **Hide (not part of the architecture)** and
//! **Undo my changes to this part** call the store at once. The field is this view's own while it
//! is open; what it applies is the store's.

mod step;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchMenu, ArchModel, CurationAction, DETAILS_HINT, DetailEvidence, DetailRelation, Details,
    Diagram, EDIT_HINT, ElementId, ElementKind, Excerpt, ExcerptState, ICON_NOTE, NOTE_FIELD,
    PART_MENU_NAME, RENAME_FIELD, Status, arch_details, changes_list, curation_menu, curation_name,
    curation_note, details_back_label, element_name, step_details,
};
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_theme::metrics::{control, font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, IconButton, MenuItem, bare_input, eyebrow_heading, filter_box, heading,
    hide_panel_button, labelled, menu, pane_head, static_text,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, deferred, div,
    prelude::FluentBuilder as _,
};
use gpui_component::input::{InputEvent, InputState};

use crate::changes::change_rows;
use crate::labels::{
    ATTRIBUTES, COPY_PATH_LINE, DETAILS, EVIDENCE, NAMES_ONLY, NOTES, OPEN_FILE, READING_EXCERPT,
    RELATIONS,
};
use crate::paint::{badge, chip, chip_shape, icon_of};
use crate::sizes::{CHIP, DETAILS_KEY, EXCERPT_GUTTER, MENU_WIDTH, SMALL_CHIP, SMALL_CHIP_ICON};

/// Which curation field is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    /// The rename field, in place of the name.
    Rename,
    /// The note field, under the header.
    Note,
}

/// A curation field while it is open: the part, the field and its subscription.
struct Editing {
    id: ElementId,
    kind: EditKind,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// What the header's curation menu offers for the shown part, and whether it is open.
struct Curation {
    items: Vec<CurationAction>,
    open: bool,
}

/// The details of the active tab's selection.
pub struct ArchDetails {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    /// The diagram's canvas, which "Back to the changes" gives the keyboard to.
    canvas_focus: Option<FocusHandle>,
    /// The evidence rows shown open, for `open_for`.
    open: BTreeSet<usize>,
    open_for: Option<ElementId>,
    /// The open curation field.
    editing: Option<Editing>,
    renders: usize,
    _subscriptions: Vec<Subscription>,
}

impl ArchDetails {
    /// The details over `store`.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        Self {
            _subscriptions: vec![cx.observe(&store, |_, _, cx| cx.notify())],
            store,
            focus: cx.focus_handle().tab_stop(true),
            canvas_focus: None,
            open: BTreeSet::new(),
            open_for: None,
            editing: None,
            renders: 0,
        }
    }

    /// How many times this view rendered.
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The panel's focus handle (a second Enter on the canvas moves the focus here).
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The diagram's canvas: the button at the end of a part's Details gives it the keyboard.
    pub(crate) fn set_canvas_focus(&mut self, handle: FocusHandle) {
        self.canvas_focus = Some(handle);
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// The button at the end of a selected part's Details (the owner's decision D8 of
    /// 2026-12-17): "Back to the changes" while a comparison is shown, else "Clear the
    /// selection". It clears the selection, as Escape does, and gives the keyboard to the
    /// diagram's canvas.
    fn back_button(&self, label: &'static str, store: &Arc<AppStore>) -> AnyElement {
        let store = Arc::clone(store);
        let canvas = self.canvas_focus.clone();
        div()
            .flex()
            .mt(space::PX10)
            .child(
                Button::new("arch-details-back", label)
                    .ghost()
                    .small()
                    .on_click(move |_, window, cx| {
                        store.select_arch_element(None);
                        if let Some(canvas) = &canvas {
                            window.focus(canvas, cx);
                        }
                    }),
            )
            .into_any_element()
    }

    /// Whether a curation field is open (tests).
    pub fn editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Opens the rename or the note field of `id`, holding the shown name or the user's note,
    /// and gives it the keyboard; the menu closes.
    fn start_edit(
        &mut self,
        id: ElementId,
        kind: EditKind,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let store = self.app_store(cx);
        let initial = {
            let s = store.state();
            let Some(v) = s.active_architecture() else {
                return;
            };
            match kind {
                EditKind::Rename => curation_name(v, &id),
                EditKind::Note => curation_note(v, &id),
            }
        };
        store.close_arch_menu();
        let label = match kind {
            EditKind::Rename => RENAME_FIELD,
            EditKind::Note => NOTE_FIELD,
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(label)
                .default_value(initial)
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let value = input.read(cx).value().to_string();
                    this.finish_edit(&value, window, cx);
                }
            },
        );
        input.update(cx, |i, cx| i.focus(window, cx));
        self.editing = Some(Editing {
            id,
            kind,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Enter: the store applies what the field holds; the panel keeps the keyboard.
    fn finish_edit(&mut self, value: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(e) = self.editing.take() else {
            return;
        };
        let store = self.app_store(cx);
        match e.kind {
            EditKind::Rename => store.rename_arch_element(&e.id, value),
            EditKind::Note => store.note_arch_element(&e.id, value),
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Escape: the field closes and nothing changes.
    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.editing.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The open field of `kind` for `id`: a bare input in a box, Escape closing it, and the line
    /// that says how it applies.
    fn edit_field(
        &self,
        id: &ElementId,
        kind: EditKind,
        t: &Theme,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let e = self
            .editing
            .as_ref()
            .filter(|e| &e.id == id && e.kind == kind)?;
        let (name, label) = match kind {
            EditKind::Rename => ("rename", RENAME_FIELD),
            EditKind::Note => ("note", NOTE_FIELD),
        };
        let field = filter_box(
            match kind {
                EditKind::Rename => IconName::Edit,
                EditKind::Note => icon_of(ICON_NOTE),
            },
            t,
        )
        .debug_selector(move || format!("arch-{name}-field"))
        .child(bare_input(&e.input, label, t, window, cx));
        Some(
            div()
                .id(SharedString::from(format!("arch-{name}-edit")))
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(space::PX2)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        this.cancel_edit(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(field)
                .child(
                    static_text(SharedString::from(format!("arch-{name}-hint")), EDIT_HINT)
                        .text_size(font::CAPTION)
                        .text_color(t.faint),
                )
                .into_any_element(),
        )
    }

    /// The header's `MoreHoriz` button and, while it is open, its menu.
    fn curation_control(
        id: &ElementId,
        c: &Curation,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        if c.items.is_empty() {
            return None;
        }
        let open = c.open;
        let toggle = Arc::clone(store);
        let button = IconButton::new("arch-part-more", IconName::MoreHoriz, PART_MENU_NAME)
            .title(PART_MENU_NAME)
            .on_click(move |_, _, _| {
                if open {
                    toggle.close_arch_menu();
                } else {
                    toggle.open_arch_menu(ArchMenu::Part);
                }
            });
        let list = open.then(|| {
            let close = Arc::clone(store);
            let items: Vec<AnyElement> = c
                .items
                .iter()
                .map(|a| {
                    let action = *a;
                    let entry = MenuItem::new(
                        SharedString::from(format!("arch-part-{}", action.name())),
                        action.label(),
                    );
                    let id = id.clone();
                    let entry = match action {
                        CurationAction::Rename | CurationAction::Note => {
                            let kind = if action == CurationAction::Rename {
                                EditKind::Rename
                            } else {
                                EditKind::Note
                            };
                            entry.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.start_edit(id.clone(), kind, window, cx);
                            }))
                        }
                        CurationAction::Hide => {
                            let store = Arc::clone(store);
                            entry.on_click(move |_, _, _| store.hide_arch_element(&id))
                        }
                        CurationAction::Undo => {
                            let store = Arc::clone(store);
                            entry.on_click(move |_, _, _| store.reset_arch_override(&id))
                        }
                    };
                    entry.into_any_element()
                })
                .collect();
            deferred(
                div()
                    .absolute()
                    .top(control::BUTTON_HEIGHT)
                    .right_0()
                    .child(
                        menu("arch-part-menu", PART_MENU_NAME, t)
                            .debug_selector(|| "arch-part-menu".to_owned())
                            .w(MENU_WIDTH)
                            .on_mouse_down_out(move |_, _, _| close.close_arch_menu())
                            .children(items),
                    ),
            )
            .with_priority(1)
        });
        Some(
            div()
                .relative()
                .flex_none()
                .child(button)
                .children(list)
                .into_any_element(),
        )
    }

    /// Opens or closes the evidence row `index`; opening it reads its excerpt.
    fn toggle_evidence(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if !self.open.remove(&index) {
            self.open.insert(index);
            self.app_store(cx).load_arch_excerpt(index);
        }
        cx.notify();
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "an evidence row: the row, its excerpt and note, the folder, the store and the theme"
    )]
    fn evidence_row(
        &self,
        e: &DetailEvidence,
        excerpt: Option<&ExcerptState>,
        note: Option<&'static str>,
        root: Option<&str>,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let index = e.index;
        let open = self.open.contains(&index);
        let debug = format!("arch-evidence-{index}");
        let name = format!("{}, {}, {}", e.place, e.matched, e.confidence_word);
        // Two lines, so that a long place stays in a narrow panel: the place (folders faint) and
        // the confidence word, then what matched under the place.
        let first = div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .min_w_0()
            .child(
                Icon::new(if open {
                    IconName::ExpandMore
                } else {
                    IconName::ChevronRight
                })
                .size(icon::SMALL)
                .color(t.faint),
            )
            .child(
                div()
                    .debug_selector(move || format!("arch-evidence-{index}-place"))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .font_family(fonts::MONO)
                    .text_size(font::LABEL)
                    // The folders give way with an ellipsis; the file and its lines stay whole.
                    .child(
                        div()
                            .debug_selector(move || format!("arch-evidence-{index}-dir"))
                            // Shrinks, never grows: the file name follows the folders.
                            .flex_initial()
                            .min_w_0()
                            .truncate()
                            .text_color(t.faint)
                            .child(e.place_dir.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("arch-evidence-{index}-file"))
                            .flex_none()
                            .whitespace_nowrap()
                            .child(e.place_file.clone()),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("arch-evidence-{index}-confidence"))
                    .flex_none()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child(e.confidence_word),
            );
        let matched = div()
            .debug_selector(move || format!("arch-evidence-{index}-matched"))
            .min_w_0()
            .pl(icon::SMALL + space::PX6)
            .truncate()
            .text_size(font::SMALL)
            .text_color(t.muted)
            .child(e.matched.clone());
        // A removed part's evidence is read from the baseline commit, and its row says so.
        let note_el = note.map(|n| {
            div()
                .debug_selector(move || format!("arch-evidence-{index}-note:{n}"))
                .min_w_0()
                .pl(icon::SMALL + space::PX6)
                .text_size(font::CAPTION)
                .text_color(t.muted)
                .child(n)
        });
        let row = div()
            .id(SharedString::from(format!("arch-evidence-{index}")))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(name)
            .aria_expanded(open)
            .tab_index(0)
            .focus_ring(t)
            .flex()
            .flex_col()
            .gap(space::PX2)
            .min_w_0()
            .px(space::PX6)
            .py(space::PX4)
            .rounded(radius::ROW)
            .cursor_pointer()
            .hover(|s| s.bg(t.surface))
            .child(first)
            .child(matched)
            .children(note_el)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_evidence(index, cx);
            }));
        let body = open.then(|| {
            let state: AnyElement = match excerpt {
                None | Some(ExcerptState::Loading) => static_text(
                    SharedString::from(format!("arch-excerpt-loading-{index}")),
                    READING_EXCERPT,
                )
                .debug_selector(move || format!("arch-excerpt-loading-{index}"))
                .px(space::PX10)
                .py(space::PX6)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .into_any_element(),
                Some(ExcerptState::Failed(reason)) => {
                    let r = reason.clone();
                    static_text(
                        SharedString::from(format!("arch-excerpt-failed-{index}")),
                        reason.clone(),
                    )
                    .debug_selector(move || format!("arch-excerpt-failed-{index}:{r}"))
                    .px(space::PX10)
                    .py(space::PX6)
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .into_any_element()
                }
                Some(ExcerptState::Ready(x)) => excerpt_lines(index, x, t),
            };
            let copy = {
                let store = Arc::clone(store);
                Button::new(
                    SharedString::from(format!("arch-copy-{index}")),
                    COPY_PATH_LINE,
                )
                .small()
                .icon(IconName::ContentCopy)
                .on_click(move |_, _, _| store.copy_arch_evidence(index))
            };
            let file = root
                .filter(|r| Path::new(r).is_absolute())
                .map(|r| Path::new(r).join(&e.path));
            let open_file = file.map(|path| {
                Button::new(SharedString::from(format!("arch-open-{index}")), OPEN_FILE)
                    .small()
                    .icon(IconName::OpenInNew)
                    .on_click(move |_, _, cx| cx.open_with_system(&path))
            });
            let masked = matches!(excerpt, Some(ExcerptState::Ready(x)) if x.masked);
            div()
                .id(SharedString::from(format!("arch-excerpt-{index}")))
                .debug_selector(move || format!("arch-excerpt-{index}"))
                .mt(space::PX2)
                .mb(space::PX8)
                .rounded(radius::FIELD)
                .border_1()
                .border_color(t.line)
                .bg(t.bg)
                .overflow_hidden()
                .child(state)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(space::PX8)
                        .px(space::PX8)
                        .py(space::PX4)
                        .border_t_1()
                        .border_color(t.line)
                        .children(open_file)
                        .child(copy)
                        .when(masked, |d| {
                            d.child(
                                div()
                                    .debug_selector(move || format!("arch-excerpt-masked-{index}"))
                                    .text_size(font::CAPTION)
                                    .text_color(t.warn)
                                    .child(NAMES_ONLY),
                            )
                        }),
                )
        });
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(body)
            .into_any_element()
    }
}

/// The lines of an excerpt: mono, with their numbers, the cited lines on `accent_soft`.
fn excerpt_lines(index: usize, x: &Excerpt, t: &Theme) -> AnyElement {
    let cited = x.cited_start..x.cited_start.saturating_add(x.cited_lines);
    div()
        .id(SharedString::from(format!("arch-excerpt-lines-{index}")))
        .debug_selector(move || format!("arch-excerpt-lines-{index}"))
        .py(space::PX6)
        .overflow_x_scroll()
        .font_family(fonts::MONO)
        .text_size(font::LABEL)
        .children(x.lines.iter().enumerate().map(|(i, line)| {
            let n = x
                .first_line
                .saturating_add(u32::try_from(i).unwrap_or(u32::MAX));
            let on = cited.contains(&n);
            let debug = format!(
                "arch-excerpt-line-{index}-{n}{}",
                if on { "-cited" } else { "" }
            );
            div()
                .debug_selector(move || debug)
                .flex()
                .whitespace_nowrap()
                .when(on, |d| d.bg(t.accent_soft))
                .child(
                    div()
                        .flex_none()
                        .w(EXCERPT_GUTTER)
                        .pr(space::PX8)
                        .text_right()
                        .text_color(t.faint)
                        .child(n.to_string()),
                )
                .child(div().pr(space::PX10).child(line.clone()))
        }))
        .into_any_element()
}

fn relation_row(r: &DetailRelation, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
    let other = r.other.clone();
    let rel = r.id.clone();
    let hover_id = r.id.clone();
    let (pick, label_pick, hover) = (Arc::clone(store), Arc::clone(store), Arc::clone(store));
    let debug = format!("arch-relation-{}", r.id);
    let label_debug = format!("arch-relation-label-{}", r.id);
    div()
        .id(SharedString::from(format!("arch-relation-{}", r.id)))
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(r.name.clone())
        .tab_index(0)
        .focus_ring(t)
        .flex()
        .items_center()
        .gap(space::PX6)
        .px(space::PX6)
        .py(space::PX4)
        .rounded(radius::ROW)
        .cursor_pointer()
        .hover(|s| s.bg(t.surface))
        .child(
            div()
                .flex_none()
                .text_color(t.muted)
                .child(if r.outgoing { "→" } else { "←" }),
        )
        .child({
            let round = r.other.kind() == ElementKind::Actor;
            let debug = format!("arch-relation-{}-chip-{}", r.id, chip_shape(round));
            chip(
                t.arch_color(r.other_tone),
                r.other_icon,
                SMALL_CHIP,
                SMALL_CHIP_ICON,
                round,
                t,
            )
            .debug_selector(move || debug)
        })
        .child(
            div()
                .flex_none()
                .text_size(font::SMALL)
                .font_weight(font::SEMIBOLD)
                .child(r.other_name.clone()),
        )
        .child(
            div()
                .id(SharedString::from(format!("arch-relation-label-{}", r.id)))
                .debug_selector(move || label_debug)
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .hover(|s| s.text_color(t.text))
                .child(r.text.clone())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    label_pick.select_arch_element(Some(rel.clone()));
                }),
        )
        .children(badge(r.status, 1.0, true, t))
        .on_hover(move |hovered: &bool, _, _| {
            if *hovered {
                hover.set_arch_hover(Some(hover_id.clone()));
            } else {
                let still = hover
                    .state()
                    .active_architecture()
                    .is_some_and(|v| v.hover.as_ref() == Some(&hover_id));
                if still {
                    hover.set_arch_hover(None);
                }
            }
        })
        .on_click(move |_, _, _| pick.select_arch_element(Some(other.clone())))
        .into_any_element()
}

fn section(id: &str, title: &str, count: Option<usize>, t: &Theme) -> AnyElement {
    let text = match count {
        Some(n) => format!("{title}  {n}"),
        None => title.to_owned(),
    };
    div()
        .mt(space::PX14)
        .mb(space::PX4)
        .child(eyebrow_heading(SharedString::from(id.to_owned()), &text, t))
        .into_any_element()
}

impl ArchDetails {
    #[expect(
        clippy::too_many_arguments,
        reason = "the selection's details, its model and excerpts, the folder, the store and the theme"
    )]
    fn body(
        &self,
        d: &Details,
        model: &ArchModel,
        excerpts: &std::collections::BTreeMap<usize, ExcerptState>,
        curation: &Curation,
        root: Option<&str>,
        store: &Arc<AppStore>,
        t: &Theme,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let h = &d.header;
        let mut out = Vec::new();
        let round = d.id.kind() == ElementKind::Actor;
        let title: AnyElement = self
            .edit_field(&d.id, EditKind::Rename, t, window, cx)
            .unwrap_or_else(|| {
                heading("arch-details-name", h.name.clone(), 2)
                    .debug_selector({
                        let n = h.name.clone();
                        move || format!("arch-details-name:{n}")
                    })
                    .flex_1()
                    .min_w_0()
                    .text_size(font::BODY)
                    .font_weight(font::SEMIBOLD)
                    .child(h.name.clone())
                    .into_any_element()
            });
        let more = Self::curation_control(&d.id, curation, store, t, cx);
        out.push(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(chip(
                    if h.status == Some(Status::Removed) {
                        t.faint
                    } else {
                        t.arch_color(h.tone)
                    },
                    h.icon,
                    CHIP,
                    icon::SMALL,
                    round,
                    t,
                ))
                .child(title)
                .children(badge(h.status, 1.0, true, t).map(|b| {
                    let word = h
                        .status
                        .map(gitaverse_ui_model::architecture::status_word)
                        .unwrap_or_default();
                    b.debug_selector(move || format!("arch-details-badge-{word}"))
                }))
                .children(more)
                .into_any_element(),
        );
        out.push(
            static_text("arch-details-kind", h.kind_line.clone())
                .mt(space::PX2)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .into_any_element(),
        );
        if let Some(p) = &h.path {
            out.push(
                static_text("arch-details-path", p.clone())
                    .font_family(fonts::MONO)
                    .text_size(font::LABEL)
                    .text_color(t.muted)
                    .into_any_element(),
            );
        }
        if let Some(age) = &d.age {
            let text = age.clone();
            out.push(
                static_text("arch-details-age", age.clone())
                    .debug_selector(move || format!("arch-details-age:{text}"))
                    .mt(space::PX4)
                    .text_size(font::SMALL)
                    .text_color(t.text)
                    .into_any_element(),
            );
        }
        if let Some(c) = h.confidence_text {
            out.push(
                static_text("arch-details-confidence", c)
                    .mt(space::PX4)
                    .text_size(font::SMALL)
                    .text_color(t.warn)
                    .into_any_element(),
            );
        }
        if let Some(field) = self.edit_field(&d.id, EditKind::Note, t, window, cx) {
            out.push(div().mt(space::PX8).child(field).into_any_element());
        }
        if let Some(ch) = &d.changes {
            out.push(section("arch-details-changes", &ch.heading, None, t));
            out.extend(ch.lines.iter().enumerate().map(|(i, line)| {
                let text = line.clone();
                labelled(
                    SharedString::from(format!("arch-details-change-{i}")),
                    line.clone(),
                )
                .debug_selector(move || format!("arch-details-change:{text}"))
                .text_size(font::SMALL)
                .child(line.clone())
                .into_any_element()
            }));
        }
        if !d.attributes.is_empty() {
            out.push(section("arch-details-attributes", ATTRIBUTES, None, t));
            for (i, a) in d.attributes.iter().enumerate() {
                let value: AnyElement = if a.refs.is_empty() {
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(a.value.clone())
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_1()
                        .flex_wrap()
                        .min_w_0()
                        .gap(space::PX4)
                        .children(a.refs.iter().map(|r| {
                            let pick = Arc::clone(store);
                            let id = r.clone();
                            let name = element_name(model, r);
                            Button::new(
                                SharedString::from(format!("arch-attr-ref-{r}")),
                                name.clone(),
                            )
                            .title(name)
                            .link()
                            .small()
                            .on_click(move |_, _, _| pick.select_arch_element(Some(id.clone())))
                        }))
                        .into_any_element()
                };
                out.push(
                    labelled(
                        SharedString::from(format!("arch-attr-{i}")),
                        format!("{}: {}", a.label, a.value),
                    )
                    .flex()
                    .gap(space::PX8)
                    .text_size(font::SMALL)
                    .child(
                        div()
                            .flex_none()
                            .w(DETAILS_KEY)
                            .text_color(t.muted)
                            .child(a.label),
                    )
                    .child(value)
                    .into_any_element(),
                );
            }
        }
        out.push(section(
            "arch-details-evidence",
            EVIDENCE,
            Some(d.evidence.len()),
            t,
        ));
        for e in &d.evidence {
            out.push(self.evidence_row(
                e,
                excerpts.get(&e.index),
                d.evidence_note,
                root,
                store,
                t,
                cx,
            ));
        }
        if !d.relations.is_empty() {
            out.push(section(
                "arch-details-relations",
                RELATIONS,
                Some(d.relations.len()),
                t,
            ));
            out.extend(d.relations.iter().map(|r| relation_row(r, store, t)));
        }
        if !d.notes.is_empty() {
            out.push(section("arch-details-notes", NOTES, Some(d.notes.len()), t));
            out.extend(d.notes.iter().enumerate().map(|(i, n)| {
                labelled(
                    SharedString::from(format!("arch-details-note-{i}")),
                    n.clone(),
                )
                .flex()
                .gap(space::PX6)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(
                    Icon::new(icon_of(ICON_NOTE))
                        .size(icon::SMALL)
                        .color(t.warn),
                )
                .child(div().flex_1().min_w_0().child(n.clone()))
                .into_any_element()
            }));
        }
        out
    }
}

/// Details without a selection: with a baseline, what changed since it (each row selecting its
/// part, or the sentence that nothing did), then the hint.
fn unselected(
    v: Option<&gitaverse_ui_model::architecture::ArchView>,
    now: i64,
    store: &Arc<AppStore>,
    t: &Theme,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some(list) = v.and_then(|v| changes_list(v, now)) {
        out.push(section("arch-details-changes-list", &list.heading, None, t));
        out.extend(change_rows(&list, "arch-details-change", None, store, t));
        if let Some(e) = list.empty {
            let text = e.clone();
            out.push(
                static_text("arch-details-nothing-changed", e)
                    .debug_selector(move || format!("arch-details-nothing:{text}"))
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .into_any_element(),
            );
        }
    }
    out.push(
        static_text("arch-details-hint", DETAILS_HINT)
            .debug_selector(|| "arch-details-hint".to_owned())
            .mt(space::PX8)
            .text_size(font::SMALL)
            .text_color(t.muted)
            .into_any_element(),
    );
    out
}

impl Render for ArchDetails {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.renders += 1;
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let store = self.app_store(cx);
        let root = s.architecture_key();
        let v = s.active_architecture().filter(|v| v.shown);
        let selection = v.and_then(|v| v.selection.clone());
        if self.open_for != selection {
            self.open.clear();
            // A new selection starts with its first evidence row open (the store reads it).
            if selection.is_some() {
                self.open.insert(0);
            }
            self.open_for.clone_from(&selection);
        }
        // A field belongs to the part it was opened for.
        if self
            .editing
            .as_ref()
            .is_some_and(|e| selection.as_ref() != Some(&e.id))
        {
            self.editing = None;
        }
        let now = store.now_ms();
        let shown = v.and_then(|v| {
            let model = v.merged.clone().or_else(|| v.model.clone())?;
            let id = v.selection.as_ref()?;
            let curation = Curation {
                items: curation_menu(v, id),
                open: v.menu == Some(ArchMenu::Part),
            };
            arch_details(v, id, now).map(|d| (d, model, v, curation))
        });
        // On the Flows tab a selected message shows its own details.
        let message = v.filter(|v| v.diagram == Diagram::Flows).and_then(|v| {
            let layout = v.flows.layout.as_ref()?;
            let row = v.flows.step?;
            step_details(v, layout, row).map(|d| (d, layout, row))
        });
        let content: Vec<AnyElement> = if let Some((d, layout, row)) = message {
            step::body(&d, layout, row, &t)
        } else if let Some((d, model, v, curation)) = shown {
            let mut body = self.body(
                &d,
                &model,
                &v.excerpts,
                &curation,
                root.as_deref(),
                &store,
                &t,
                window,
                cx,
            );
            body.push(self.back_button(details_back_label(v), &store));
            body
        } else {
            unselected(v, now, &store, &t)
        };
        // The head stays in place while the content scrolls under it.
        let head = pane_head(&t)
            .debug_selector(|| "arch-details-head".to_owned())
            .child(eyebrow_heading("arch-details-heading", DETAILS, &t))
            .child(div().flex_1())
            .child(hide_panel_button(&store, Panel::Right, &t));
        div()
            .id("arch-details")
            .debug_selector(|| "arch-details".to_owned())
            .role(Role::Region)
            .aria_label(DETAILS)
            .track_focus(&self.focus)
            .focus_ring(&t)
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(head)
            .child(
                div()
                    .id("arch-details-content")
                    .debug_selector(|| "arch-details-content".to_owned())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(space::PX12)
                    .overflow_y_scroll()
                    .children(content),
            )
    }
}

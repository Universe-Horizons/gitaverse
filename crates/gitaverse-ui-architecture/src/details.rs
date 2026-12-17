//! [`ArchDetails`]: the right panel of Architecture (ui-spec.md section 7): the selected
//! part's header, attributes, the evidence that proves it (each row expands to the cited lines,
//! read through the store), its relations and notes; with a baseline its age line ("Fairly new:
//! added 3 days ago, in 9f1c2ab."), its "Changes since …" section, and for a removed part the
//! note that its evidence is read from the baseline commit. Without a selection, the list of
//! changes since the baseline (each row selects its part), then the hint.
//!
//! Every text is `gitaverse_ui_model::architecture::arch_details`; this view lays it out and calls
//! the store: an evidence row loads its excerpt, Copy copies "path:line", a relation row
//! selects the other part, its label the relation itself, and Open file asks the system to open
//! the file.
//!
//! On the Flows tab a selected message shows instead: its number, its text, its two ends and its
//! evidence (`step_details`, [`step`]).

mod step;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchModel, DETAILS_HINT, DetailEvidence, DetailRelation, Details, Diagram, ElementId,
    ElementKind, Excerpt, ExcerptState, ICON_NOTE, Status, arch_details, changes_list,
    element_name, step_details,
};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, eyebrow_heading, heading, labelled, pane_head, static_text,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder as _,
};

use crate::changes::change_rows;
use crate::labels::{
    ATTRIBUTES, COPY_PATH_LINE, DETAILS, EVIDENCE, NAMES_ONLY, NOTES, OPEN_FILE, READING_EXCERPT,
    RELATIONS,
};
use crate::paint::{badge, chip, chip_shape, icon_of};
use crate::sizes::{CHIP, DETAILS_KEY, EXCERPT_GUTTER, SMALL_CHIP, SMALL_CHIP_ICON};

/// The details of the active tab's selection.
pub struct ArchDetails {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    /// The evidence rows shown open, for `open_for`.
    open: BTreeSet<usize>,
    open_for: Option<ElementId>,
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
            open: BTreeSet::new(),
            open_for: None,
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

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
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
        root: Option<&str>,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let h = &d.header;
        let mut out = Vec::new();
        let round = d.id.kind() == ElementKind::Actor;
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
                .child(
                    heading("arch-details-name", h.name.clone(), 2)
                        .debug_selector({
                            let n = h.name.clone();
                            move || format!("arch-details-name:{n}")
                        })
                        .flex_1()
                        .min_w_0()
                        .text_size(font::BODY)
                        .font_weight(font::SEMIBOLD)
                        .child(h.name.clone()),
                )
                .children(badge(h.status, 1.0, true, t).map(|b| {
                    let word = h
                        .status
                        .map(gitaverse_ui_model::architecture::status_word)
                        .unwrap_or_default();
                    b.debug_selector(move || format!("arch-details-badge-{word}"))
                }))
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
                            Button::new(
                                SharedString::from(format!("arch-attr-ref-{r}")),
                                element_name(model, r),
                            )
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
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
        let now = store.now_ms();
        let shown = v.and_then(|v| {
            let model = v.merged.clone().or_else(|| v.model.clone())?;
            let id = v.selection.as_ref()?;
            arch_details(v, id, now).map(|d| (d, model, v))
        });
        // On the Flows tab a selected message shows its own details.
        let message = v.filter(|v| v.diagram == Diagram::Flows).and_then(|v| {
            let layout = v.flows.layout.as_ref()?;
            let row = v.flows.step?;
            step_details(v, layout, row).map(|d| (d, layout, row))
        });
        let content: Vec<AnyElement> = if let Some((d, layout, row)) = message {
            step::body(&d, layout, row, &t)
        } else if let Some((d, model, v)) = shown {
            self.body(&d, &model, &v.excerpts, root.as_deref(), &store, &t, cx)
        } else {
            unselected(v, now, &store, &t)
        };
        // The head stays in place while the content scrolls under it.
        let head = pane_head(&t)
            .debug_selector(|| "arch-details-head".to_owned())
            .child(eyebrow_heading("arch-details-heading", DETAILS, &t));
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

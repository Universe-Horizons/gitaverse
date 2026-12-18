//! The Overview tab (ui-spec.md section 4): the summary of the services as a scrolling column
//! of cards. Every row starts with the part's icon chip in its kind's colour and is a button
//! that selects the part; a second activation of the selected row opens the diagram that
//! draws it. With a baseline the first card is "Changes since …" (its three groups, each row
//! selecting its part), and every row shows its status badge and its age. The rows, the counts
//! and the texts are `gitaverse_ui_model::architecture::arch_overview`.

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchView, ElementKind, OverviewRow, Tone, arch_overview, confidence_chip, status_sentence,
};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, card, eyebrow_heading, heading, labelled};
use gitaverse_ui_theme::{IconName, Theme};
use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _,
};

use crate::changes::change_rows;
use crate::labels::{COVERAGE, NOTES};
use crate::paint::{age_mark, badge, chip, chip_shape};
use crate::sizes::{OVERVIEW_CARD, SMALL_CHIP, SMALL_CHIP_ICON};

fn row(
    card_name: &str,
    r: &OverviewRow,
    since: Option<&str>,
    selected: bool,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let id = r.id.clone();
    let store = Arc::clone(store);
    let debug = format!("arch-overview-row-{}", r.id);
    // Its accessible name says what the row shows: name, detail, the status and the age
    // sentences of the view model, the confidence word (section 15.9).
    let name = [
        Some(r.name.clone()),
        Some(r.detail.clone()).filter(|d| !d.is_empty()),
        r.status
            .zip(since)
            .map(|(s, l)| status_sentence(s, l))
            .filter(|s| !s.is_empty()),
        r.age.as_ref().map(|a| a.sentence.clone()),
        confidence_chip(r.confidence).map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    let age_debug = r
        .age
        .as_ref()
        .map(|a| format!("arch-overview-row-{}-age:{}", r.id, a.chip));
    div()
        .id(SharedString::from(format!(
            "arch-overview-{card_name}-{}",
            r.id
        )))
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(name)
        .aria_selected(selected)
        .tab_index(0)
        .focus_ring(t)
        .flex()
        .items_center()
        .gap(space::PX8)
        .px(space::PX6)
        .py(space::PX4)
        .rounded(radius::ROW)
        .min_w_0()
        .cursor_pointer()
        .when(selected, |d| d.bg(t.accent_soft))
        .when(!selected, |d| d.hover(|s| s.bg(t.surface)))
        .child({
            let round = r.id.kind() == ElementKind::Actor;
            let debug = format!("arch-overview-row-{}-chip-{}", r.id, chip_shape(round));
            chip(
                t.arch_color(r.tone),
                r.icon,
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
                .text_size(font::UI)
                .font_weight(font::SEMIBOLD)
                .child(r.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(r.detail.clone()),
        )
        .children(confidence_chip(r.confidence).map(|c| {
            div()
                .flex_none()
                .text_size(font::CAPTION)
                .font_weight(font::SEMIBOLD)
                .text_color(t.warn)
                .child(c)
        }))
        .children(badge(r.status, 1.0, true, t))
        .children(
            r.age
                .as_ref()
                .zip(age_debug)
                .map(|(a, debug)| age_mark(a, 1.0, t).debug_selector(move || debug)),
        )
        .on_click(move |_, _, _| {
            let again = store
                .state()
                .active_architecture()
                .is_some_and(|v| v.selection.as_ref() == Some(&id));
            if again {
                store.open_arch_element(id.clone());
            } else {
                store.select_arch_element(Some(id.clone()));
            }
        })
        .into_any_element()
}

/// The Overview of `view` at `now_ms`.
pub(super) fn overview_tab(
    view: &ArchView,
    now_ms: i64,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let Some(o) = arch_overview(view, now_ms) else {
        return div().id("arch-overview").into_any_element();
    };
    let since = view.diff.as_ref().and(view.diff_label.as_deref());
    // The first card with a baseline: what changed since it (section 4).
    let changes = o.changes.as_ref().map(|c| {
        let counts = c.counts.clone();
        card(t)
            .id("arch-overview-changes")
            .debug_selector(|| "arch-overview-changes".to_owned())
            .w_full()
            .gap(space::PX4)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::PX10)
                    .child(eyebrow_heading("arch-overview-head-changes", &c.heading, t))
                    .child(
                        labelled("arch-overview-changes-counts", counts.clone())
                            .debug_selector(move || {
                                format!("arch-overview-changes-counts:{counts}")
                            })
                            .text_size(font::SMALL)
                            .text_color(t.muted)
                            .child(c.counts.clone()),
                    ),
            )
            .children(c.empty.clone().map(|e| {
                labelled("arch-overview-changes-empty", e.clone())
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .child(e)
            }))
            .children(change_rows(
                c,
                "arch-overview-change",
                view.selection.as_ref(),
                store,
                t,
            ))
    });
    let headline = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::PX10)
        .text_size(font::SMALL)
        .text_color(t.muted)
        .children(o.headline.iter().enumerate().map(|(i, h)| {
            labelled(
                SharedString::from(format!("arch-overview-count-{i}")),
                h.text.clone(),
            )
            .flex()
            .items_center()
            .gap(space::PX4)
            .child(chip(
                t.arch_color(h.tone),
                h.icon,
                SMALL_CHIP,
                SMALL_CHIP_ICON,
                h.tone == Tone::Actor,
                t,
            ))
            .child(h.text.clone())
        }));
    let cards = o.cards.iter().map(|c| {
        let name = c.title.to_lowercase().replace(' ', "-");
        card(t)
            .flex_1()
            .min_w(OVERVIEW_CARD)
            .gap(space::PX4)
            .child(eyebrow_heading(
                SharedString::from(format!("arch-overview-head-{name}")),
                c.title,
                t,
            ))
            .children(c.rows.iter().map(|r| {
                let selected = view.selection.as_ref() == Some(&r.id);
                row(&name, r, since, selected, store, t)
            }))
    });
    let notes = card(t)
        .flex_1()
        .min_w(OVERVIEW_CARD)
        .gap(space::PX4)
        .child(eyebrow_heading("arch-overview-head-notes", NOTES, t))
        .children(o.notes.iter().enumerate().map(|(i, n)| {
            labelled(
                SharedString::from(format!("arch-overview-note-{i}")),
                n.clone(),
            )
            .flex()
            .gap(space::PX6)
            .text_size(font::SMALL)
            .text_color(t.muted)
            .child(
                gitaverse_ui_theme::Icon::new(IconName::Warning)
                    .size(icon::SMALL)
                    .color(t.warn),
            )
            .child(div().flex_1().min_w_0().child(n.clone()))
        }));
    let coverage = card(t)
        .id("arch-overview-coverage")
        .debug_selector(|| "arch-overview-coverage".to_owned())
        .flex_1()
        .min_w(OVERVIEW_CARD)
        .gap(space::PX4)
        .child(eyebrow_heading("arch-overview-head-coverage", COVERAGE, t))
        .children(o.coverage.iter().enumerate().map(|(i, line)| {
            labelled(
                SharedString::from(format!("arch-overview-coverage-{i}")),
                line.clone(),
            )
            .text_size(font::SMALL)
            .text_color(t.muted)
            .child(line.clone())
        }));
    div()
        .id("arch-overview")
        .debug_selector(|| "arch-overview".to_owned())
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::PX12)
                .p(space::PX16)
                .child(
                    heading("arch-overview-title", o.title.clone(), 2)
                        .text_size(font::TITLE)
                        .font_weight(font::SEMIBOLD)
                        .child(o.title.clone()),
                )
                .child(headline)
                .children(changes)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(space::PX12)
                        .children(cards)
                        .child(notes)
                        .child(coverage),
                ),
        )
        .into_any_element()
}

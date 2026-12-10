//! The Flows tab in this wave (ui-spec.md section 10, without Claude): each deploy flow as a
//! numbered list of steps and the entry points in their groups, as
//! `gitaverse_ui_model::architecture::flows_tab` gives them, and the sentence that flows put in
//! order with Claude come later.

use gitaverse_ui_model::architecture::{ArchModel, flows_tab};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{card, eyebrow_heading, labelled, static_text};
use gitaverse_ui_theme::{Theme, fonts};
use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div,
};

use crate::labels::{DEPLOY, ENTRY_POINTS, FLOWS_LATER};

/// The Flows tab of `model`.
pub(super) fn flows(model: &ArchModel, t: &Theme) -> AnyElement {
    let tab = flows_tab(model);
    let deploy = tab.deploy.iter().map(|f| {
        card(t)
            .gap(space::PX4)
            .child(eyebrow_heading(
                SharedString::from(format!("arch-flow-head-{}", f.id)),
                &format!("{DEPLOY} · {}", f.title),
                t,
            ))
            .children(f.steps.iter().map(|s| {
                let text = format!("{}. {} → {}: {}", s.number, s.from_name, s.to_name, s.text);
                let debug = format!("arch-flow-step-{}-{}", f.id, s.number);
                labelled(
                    SharedString::from(format!("arch-flow-{}-{}", f.id, s.number)),
                    text.clone(),
                )
                .debug_selector(move || debug)
                .text_size(font::SMALL)
                .child(text)
            }))
    });
    let groups = tab.groups.iter().map(|g| {
        card(t)
            .gap(space::PX4)
            .child(eyebrow_heading(
                SharedString::from(format!("arch-entry-head-{}", g.title)),
                g.title,
                t,
            ))
            .children(g.rows.iter().enumerate().map(|(i, r)| {
                let text = format!("{} · {} · {}", r.text, r.container_name, r.place);
                let debug = format!("arch-entry-{}-{i}", g.title);
                labelled(
                    SharedString::from(format!("arch-entry-{}-{i}", g.title)),
                    text,
                )
                .debug_selector(move || debug)
                .flex()
                .gap(space::PX8)
                .text_size(font::SMALL)
                .child(div().font_family(fonts::MONO).child(r.text.clone()))
                .child(div().text_color(t.muted).child(r.container_name.clone()))
                .child(
                    div()
                        .font_family(fonts::MONO)
                        .text_color(t.faint)
                        .child(r.place.clone()),
                )
            }))
    });
    div()
        .id("arch-flows")
        .debug_selector(|| "arch-flows".to_owned())
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::PX12)
                .p(space::PX16)
                .child(
                    static_text("arch-flows-later", FLOWS_LATER)
                        .text_size(font::SMALL)
                        .text_color(t.muted),
                )
                .children(deploy)
                .child(eyebrow_heading("arch-entry-points", ENTRY_POINTS, t))
                .children(groups),
        )
        .into_any_element()
}

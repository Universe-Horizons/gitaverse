//! The Flows tab in this wave (ui-spec.md section 10, without Claude): each deploy flow as a
//! numbered list of steps and the entry points in their groups, as
//! `gitaverse_ui_model::architecture::flows_tab` gives them, and the sentence that flows put in
//! order with Claude come later.
//!
//! An architecture is coloured by kind wherever it is shown: until the flows are drawn as
//! sequence diagrams, a step names its sender and its receiver with their icon chips, and an
//! entry point its container's.

use gitaverse_ui_model::architecture::{
    ArchModel, ElementId, ElementKind, flows_tab, tone_and_icon,
};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{card, eyebrow_heading, labelled, static_text};
use gitaverse_ui_theme::{Theme, fonts};
use gpui::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div,
};

use crate::labels::{DEPLOY, ENTRY_POINTS, FLOWS_LATER};
use crate::paint::{chip, chip_shape};
use crate::sizes::{SMALL_CHIP, SMALL_CHIP_ICON};

/// The icon chip of the element `id` in its kind's colour (round for an actor); its marker
/// `<selector>-tone-<tone>-<shape>` carries the tone, as a card's markers do.
fn part_chip(model: &ArchModel, id: &ElementId, selector: &str, t: &Theme) -> Div {
    let (tone, icon) = tone_and_icon(model, id);
    let round = id.kind() == ElementKind::Actor;
    let debug = format!("{selector}-tone-{}-{}", tone.name(), chip_shape(round));
    chip(
        t.arch_color(tone),
        icon,
        SMALL_CHIP,
        SMALL_CHIP_ICON,
        round,
        t,
    )
    .debug_selector(move || debug)
}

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
                    text,
                )
                .debug_selector({
                    let debug = debug.clone();
                    move || debug
                })
                .flex()
                .items_center()
                .gap(space::PX6)
                .min_w_0()
                .text_size(font::SMALL)
                .child(
                    div()
                        .flex_none()
                        .text_color(t.muted)
                        .child(format!("{}.", s.number)),
                )
                .child(part_chip(model, &s.from, &format!("{debug}-from"), t))
                .child(div().flex_none().child(s.from_name.clone()))
                .child(div().flex_none().text_color(t.muted).child("→"))
                .child(part_chip(model, &s.to, &format!("{debug}-to"), t))
                .child(div().flex_none().child(format!("{}:", s.to_name)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .child(s.text.clone()),
                )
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
                .debug_selector({
                    let debug = debug.clone();
                    move || debug
                })
                .flex()
                .items_center()
                .gap(space::PX8)
                .text_size(font::SMALL)
                .child(part_chip(model, &r.container, &format!("{debug}-chip"), t))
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

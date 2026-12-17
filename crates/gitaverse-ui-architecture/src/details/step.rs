//! Details of a selected message of the Flows tab's sequence (ui-spec.md section 10): its number
//! and text, what it does, its sender and its receiver with the chips of their kinds, and its
//! evidence, each row drawn as a part's evidence row is (the place, its folders faint, the
//! confidence word, what matched). The texts are `step_details`'.

use gitaverse_ui_model::architecture::{DetailEvidence, FlowLayout, StepDetails};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{heading, labelled, static_text};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts};
use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement, SharedString, Styled, div,
};

use super::section;
use crate::labels::{EVIDENCE, TO};
use crate::paint::{chip, chip_shape};
use crate::sizes::{SMALL_CHIP, SMALL_CHIP_ICON};

/// An evidence row of a message: the look of a part's evidence row, as static text.
fn evidence_row(e: &DetailEvidence, t: &Theme) -> AnyElement {
    let index = e.index;
    let name = format!("{}, {}, {}", e.place, e.matched, e.confidence_word);
    labelled(
        SharedString::from(format!("arch-step-evidence-{index}")),
        name,
    )
    .debug_selector(move || format!("arch-step-evidence-{index}"))
    .flex()
    .flex_col()
    .gap(space::PX2)
    .min_w_0()
    .px(space::PX6)
    .py(space::PX4)
    .rounded(radius::ROW)
    .child(
        div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .min_w_0()
            .child(
                Icon::new(IconName::Description)
                    .size(icon::SMALL)
                    .color(t.faint),
            )
            .child({
                let place = e.place.clone();
                div()
                    .debug_selector(move || format!("arch-step-evidence-{index}-place:{place}"))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .font_family(fonts::MONO)
                    .text_size(font::LABEL)
                    .child(
                        div()
                            .flex_initial()
                            .min_w_0()
                            .truncate()
                            .text_color(t.faint)
                            .child(e.place_dir.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .child(e.place_file.clone()),
                    )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child(e.confidence_word),
            ),
    )
    .child(
        div()
            .min_w_0()
            .pl(icon::SMALL + space::PX6)
            .truncate()
            .text_size(font::SMALL)
            .text_color(t.muted)
            .child(e.matched.clone()),
    )
    .into_any_element()
}

/// The chip and the name of the participant `p` of `layout`.
fn end(layout: &FlowLayout, p: usize, name: &str, side: &str, t: &Theme) -> AnyElement {
    let chip_el = layout.participants.get(p).map(|x| {
        let round = x.id.kind() == gitaverse_ui_model::architecture::ElementKind::Actor;
        let debug = format!(
            "arch-step-{side}-tone-{}-{}",
            x.tone.name(),
            chip_shape(round)
        );
        chip(
            t.arch_color(x.tone),
            x.icon,
            SMALL_CHIP,
            SMALL_CHIP_ICON,
            round,
            t,
        )
        .debug_selector(move || debug)
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX4)
        .children(chip_el)
        .child(
            div()
                .text_size(font::SMALL)
                .font_weight(font::SEMIBOLD)
                .child(name.to_owned()),
        )
        .into_any_element()
}

/// The Details of the message `d`, row `row` of `layout`.
pub(super) fn body(d: &StepDetails, layout: &FlowLayout, row: usize, t: &Theme) -> Vec<AnyElement> {
    let (from, to) = layout
        .rows
        .get(row)
        .and_then(gitaverse_ui_model::architecture::FlowRow::ends)
        .unwrap_or((usize::MAX, usize::MAX));
    let number = d.number;
    let text = d.text.clone();
    let mut out = vec![
        div()
            .debug_selector(move || format!("arch-step-details-{number}"))
            .flex()
            .items_center()
            .gap(space::PX8)
            .child(
                div()
                    .flex_none()
                    .px(space::PX6)
                    .rounded(radius::PILL)
                    .border_1()
                    .border_color(t.line2)
                    .font_family(fonts::MONO)
                    .text_size(font::SMALL)
                    .font_weight(font::SEMIBOLD)
                    .child(number.to_string()),
            )
            .child(
                heading("arch-step-text", format!("{number}. {text}"), 2)
                    .debug_selector(move || format!("arch-step-text:{text}"))
                    .flex_1()
                    .min_w_0()
                    .text_size(font::BODY)
                    .font_weight(font::SEMIBOLD)
                    .child(d.text.clone()),
            )
            .into_any_element(),
        static_text("arch-step-kind", d.kind_word)
            .mt(space::PX2)
            .text_size(font::SMALL)
            .text_color(t.muted)
            .into_any_element(),
        labelled("arch-step-ends", format!("{} {TO} {}", d.from, d.to))
            .debug_selector(|| "arch-step-ends".to_owned())
            .mt(space::PX6)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::PX6)
            .child(end(layout, from, &d.from, "from", t))
            .child(
                Icon::new(IconName::ArrowForward)
                    .size(icon::SMALL)
                    .color(t.muted),
            )
            .child(end(layout, to, &d.to, "to", t))
            .into_any_element(),
        section("arch-step-evidence", EVIDENCE, Some(d.evidence.len()), t),
    ];
    out.extend(d.evidence.iter().map(|e| evidence_row(e, t)));
    out
}

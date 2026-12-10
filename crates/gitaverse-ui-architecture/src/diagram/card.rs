//! A part's card on the canvas (ui-spec.md sections 5.1, 15.3 and 15.6): the `raised` fill
//! tinted with its kind, the band and the icon chip in its kind's colour, the name, the kind
//! line, the path and the confidence chip; a solid border for exact, a dashed one for inferred;
//! the status badge on the top edge; the selected style; what the zoom shows.
//!
//! The card is one element whose id is derived from the part's key and from nothing else, in
//! every state: hover, a fade, a transition or a glide only change its place, its sizes and its
//! opacity. It is never wrapped in a toolkit animation (section 15.12).

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchNode, CARD_LINE, CARD_NAME_ROW, Confidence, Lod, Shape, Status, Strength, confidence_chip,
};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{TOOLTIP_DELAY, focus_ring_shadows, tooltip};
use gitaverse_ui_theme::{Theme, fonts};
use gpui::{
    AnyElement, App, ClickEvent, Div, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, pattern_slash,
    prelude::FluentBuilder as _, px,
};

use crate::labels::color_tag;
use crate::paint::{alpha, badge, card_tint, chip, mix, status_color};
use crate::sizes::{
    BADGE_HEIGHT, BADGE_INSET, BAND, BORDER, CHIP, HATCH_INTERVAL, HATCH_WIDTH, REMOVED_ALPHA,
    SELECTED_BORDER, STATUS_BORDER, scaled, zoomed,
};

/// What a card is drawn with at one moment.
pub(super) struct CardSpec<'a> {
    /// The part.
    pub(super) node: &'a ArchNode,
    /// Its place on the canvas, in pixels from the canvas's top left corner.
    pub(super) x: f32,
    /// Its top.
    pub(super) y: f32,
    /// Its width.
    pub(super) w: f32,
    /// Its height.
    pub(super) h: f32,
    /// The zoom it is drawn at.
    pub(super) zoom: f64,
    /// Its opacity (the transition's frame times the highlight's fade).
    pub(super) opacity: f32,
    /// How strongly the highlight draws it.
    pub(super) strength: Strength,
    /// It is the selection.
    pub(super) selected: bool,
    /// It is the keyboard's part while the canvas has the focus: the active descendant.
    pub(super) active: bool,
    /// Its focus ring is drawn: it is the active part and the last input was the keyboard.
    pub(super) ring: bool,
    /// How much of it the zoom shows.
    pub(super) lod: Lod,
}

/// The element id of a part's card: `arch-card-<key>`.
pub(super) fn card_id(key: &str) -> SharedString {
    SharedString::from(format!("arch-card-{key}"))
}

fn strength_word(s: Strength) -> &'static str {
    match s {
        Strength::Lit => "lit",
        Strength::Normal => "normal",
        Strength::Stepped => "stepped",
    }
}

fn lod_word(l: Lod) -> &'static str {
    match l {
        Lod::Full => "full",
        Lod::Names => "names",
        Lod::Marks => "marks",
    }
}

/// A zero-size marker a test finds by its selector (the test platform records no accessibility
/// tree and reads no pixels back): what a card was painted with.
fn marker(selector: String) -> Div {
    div().absolute().size_0().debug_selector(move || selector)
}

/// The card of `spec`; a click runs `on_click` (the diagram decides whether it selects, opens a
/// group, or was the end of a drag).
pub(super) fn card(
    spec: &CardSpec<'_>,
    t: &Theme,
    store: &Arc<AppStore>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let n = spec.node;
    let z = spec.zoom;
    let removed = n.status == Some(Status::Removed);
    let kind_color = if removed {
        t.faint
    } else {
        t.arch_color(n.tone)
    };
    let mut fill = if removed {
        t.raised
    } else {
        mix(t.raised, t.arch_color(n.tone), card_tint(t))
    };
    if spec.selected {
        let wash = gpui::Rgba {
            a: 1.0,
            ..t.accent_soft
        };
        fill = mix(fill, wash, t.accent_soft.a);
    }
    let status = status_color(t, n.status);
    let (border_color, border_width) = if spec.selected {
        (alpha(t.accent, 1.0), SELECTED_BORDER)
    } else if let Some(c) = status {
        let a = if removed { REMOVED_ALPHA } else { 1.0 };
        (alpha(c, a), STATUS_BORDER)
    } else {
        (alpha(t.line2, 1.0), BORDER)
    };
    let corner = match n.shape {
        Shape::External => radius::DIALOG,
        _ => radius::FIELD,
    };
    let inferred = n.confidence != Confidence::Exact;
    let round_chip = n.shape == Shape::Actor;
    let key = n.key.clone();
    let id = card_id(&key);
    let debug = format!("arch-card-{key}");
    let hover_id = n.id.clone();
    let hover_store = Arc::clone(store);
    let tip = n.tooltip();
    let plain_border = status.is_none() && !spec.selected;
    let muted_color = t.muted;

    let chip_el = chip(
        kind_color,
        n.icon,
        zoomed(CHIP, z),
        zoomed(icon::SMALL, z),
        round_chip,
        t,
    );
    let name_size = match spec.lod {
        Lod::Names => font::TITLE,
        Lod::Full | Lod::Marks => font::UI,
    };
    // The rows stand on the view model's measures times the zoom: the name row as high as the
    // chip, every further line one line high, none of them shrinking, the block centred.
    let name_row = scaled(CARD_NAME_ROW, z);
    let line = scaled(CARD_LINE, z);
    let name = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-title")
        })
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(zoomed(name_size, z))
        .line_height(name_row)
        .font_weight(font::SEMIBOLD)
        .text_color(if removed { t.muted } else { t.text })
        .when(removed, Styled::line_through)
        .child(n.title.clone());
    let head = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-name")
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(zoomed(space::PX6, z))
        .h(name_row)
        .min_w_0()
        .child(chip_el)
        .when(spec.lod != Lod::Marks, |d| d.child(name));
    // The kind line starts under the name, not under the chip.
    let kind_line = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-kind")
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(zoomed(space::PX6, z))
        .h(line)
        .min_w_0()
        .pl(zoomed(CHIP + space::PX6, z))
        .text_size(zoomed(font::CAPTION, z))
        .line_height(line)
        .text_color(t.muted)
        .child(
            div()
                .debug_selector({
                    let key = key.clone();
                    move || format!("arch-card-{key}-kind-text")
                })
                .flex_1()
                .min_w_0()
                .truncate()
                .child(n.kind_line.clone()),
        )
        .when_some(confidence_chip(n.confidence), |d, c| {
            d.child(
                div()
                    .flex_none()
                    .font_weight(font::SEMIBOLD)
                    .text_color(t.warn)
                    .child(c),
            )
        });
    let lines = n
        .card_lines()
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let key = key.clone();
            div()
                .debug_selector(move || format!("arch-card-{key}-line-{i}"))
                .flex_none()
                .h(line)
                .min_w_0()
                .truncate()
                .font_family(fonts::MONO)
                .text_size(zoomed(font::CAPTION, z))
                .line_height(line)
                .text_color(t.muted)
                .child(text.to_owned())
        })
        .collect::<Vec<_>>();
    let body = div()
        .flex()
        .flex_col()
        .justify_center()
        .size_full()
        .min_w_0()
        .pl(zoomed(BAND + space::PX8, z))
        .pr(zoomed(space::PX8, z))
        .when(spec.lod == Lod::Marks, |d| d.items_center().px_0())
        .child(head)
        .when(spec.lod == Lod::Full, |d| {
            d.child(kind_line).children(lines)
        });
    // The band: GPUI clips nothing to a rounded outline and caps a corner at half an element's
    // shorter side, so a narrow band with rounded corners would stick out of the card's
    // corners. Instead a layer in the kind's colour fills the whole inside of the card with
    // its inner radius, and a layer in the card's fill covers it from the band's width on: the
    // band's outer edge is the card's own outline.
    let inner = zoomed(corner - border_width, z).max(px(0.0));
    let band = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-band")
        })
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(inner)
        .bg(kind_color);
    let cover = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-fill")
        })
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .left(zoomed(BAND, z))
        .rounded_tr(inner)
        .rounded_br(inner)
        .bg(fill);
    let hatch = removed.then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(inner)
            .bg(pattern_slash(
                t.arch_removed_hatch(),
                HATCH_WIDTH * crate::sizes::f32_of(z),
                HATCH_INTERVAL * crate::sizes::f32_of(z),
            ))
    });
    let badge_el = badge(n.status, z, spec.lod != Lod::Marks, t).map(|b| {
        div()
            .absolute()
            .top(-zoomed(BADGE_HEIGHT, z) / 2.0)
            .right(zoomed(BADGE_INSET, z))
            .child(b)
    });
    let markers = [
        format!("arch-card-{key}-tone-{}", n.tone.name()),
        format!("arch-card-{key}-{}", strength_word(spec.strength)),
        format!("arch-card-{key}-opacity-{:.2}", spec.opacity),
        format!("arch-card-{key}-chip-{}", color_tag(kind_color)),
        format!("arch-card-{key}-lod-{}", lod_word(spec.lod)),
    ];
    div()
        .id(id)
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(n.name.clone())
        .aria_description(n.description.clone())
        .aria_selected(spec.selected)
        .when(
            spec.active,
            StatefulInteractiveElement::aria_active_descendant,
        )
        .absolute()
        .left(px(spec.x))
        .top(px(spec.y))
        .w(px(spec.w))
        .h(px(spec.h))
        .opacity(spec.opacity)
        .rounded(zoomed(corner, z))
        .bg(fill)
        .border(zoomed(border_width, z))
        .border_color(border_color)
        .when(inferred, Styled::border_dashed)
        .when(plain_border, |d| {
            d.hover(move |s| s.border_color(muted_color))
        })
        .when(spec.ring, |d| {
            d.shadow(focus_ring_shadows(t))
                .child(marker(format!("arch-card-{}-ring", n.key)))
        })
        .cursor_pointer()
        .child(band)
        .child(cover)
        .children(hatch)
        .child(body)
        .children(badge_el)
        .children(markers.into_iter().map(marker))
        .when(spec.selected, |d| {
            d.child(marker(format!("arch-card-{}-selected", n.key)))
        })
        .when_some(hover_id, move |d, id| {
            d.on_hover(move |hovered: &bool, _, _| {
                if *hovered {
                    hover_store.set_arch_hover(Some(id.clone()));
                } else {
                    let still = hover_store
                        .state()
                        .active_architecture()
                        .is_some_and(|v| v.hover.as_ref() == Some(&id));
                    if still {
                        hover_store.set_arch_hover(None);
                    }
                }
            })
        })
        .tooltip(tooltip(tip))
        .tooltip_show_delay(TOOLTIP_DELAY)
        .on_click(on_click)
        .into_any_element()
}

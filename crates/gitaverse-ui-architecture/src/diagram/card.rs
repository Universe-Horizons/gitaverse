//! A part's card on the canvas (ui-spec.md sections 5.1, 15.3 and 15.6): the `raised` fill
//! tinted with its kind, the band and the icon chip in its kind's colour, the name, the kind
//! line, the path and the confidence chip; a solid border for exact, a dashed outline for inferred;
//! the status badge on the top edge and the border in the status colour; a removed part
//! greyed and hatched; the glow and the age of a fairly new part; the selected style; what the
//! zoom shows (the name at every zoom, never under 9 px).
//!
//! The card is one element whose id is derived from the part's key and from nothing else, in
//! every state: hover, a fade, a transition or a glide only change its place, its sizes and its
//! opacity. It is never wrapped in a toolkit animation (section 15.12).
//!
//! The card is a frame with a face. GPUI multiplies an element's opacity into each quad and
//! path by itself instead of blending the element as one picture, so a card that steps back
//! must have no layer under its fill that would show through it: the face carries one fill,
//! its border and its shadows, and the band is the left edge of a shape with the card's own
//! corners, clipped to the band's width. GPUI paints an element's border after its children,
//! so the badges are children of the frame, not of the bordered face: they lie on the border.

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchNode, CARD_LINE, CARD_NAME_ROW, Confidence, ElementKind, Lod, NAME_MIN_FONT, Shape, Status,
    Strength, confidence_chip, status_word,
};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{TOOLTIP_DELAY, focus_ring_shadows, tooltip};
use gitaverse_ui_theme::{Theme, fonts};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, Hsla, InteractiveElement, IntoElement, ParentElement,
    PathBuilder, Pixels, Role, SharedString, StatefulInteractiveElement, Styled, Window, canvas,
    div, pattern_slash, point, prelude::FluentBuilder as _, px,
};

use crate::labels::color_tag;
use crate::paint::{
    age_mark, alpha, card_tint, chip, faded_badge, glow_shadow, mix, no_blur, status_color,
};
use crate::sizes::{
    BADGE_HEIGHT, BADGE_INSET, BADGE_MARK_MIN_SCALE, BADGE_MIN_SCALE, BAND, BORDER, CHIP, DASH,
    DASH_MIN_ZOOM, GLOW_MIN_OPACITY, HATCH_INTERVAL, HATCH_WIDTH, NAME_LINE, REMOVED_ALPHA,
    SELECTED_BORDER, STATUS_BORDER, border_at, f32_of, scaled, zoomed,
};

/// What a card is drawn with at one moment.
#[expect(
    clippy::struct_excessive_bools,
    reason = "selected, active, hovered and ring are independent facts of one moment, each \
              read where the card is painted"
)]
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
    /// It is the part under the pointer (`ArchView::hover`), however the hover came: the
    /// pointer on the card, an outline row or the store.
    pub(super) hovered: bool,
    /// Its focus ring is drawn: it is the active part and the last input was the keyboard.
    pub(super) ring: bool,
    /// How much of it the zoom shows.
    pub(super) lod: Lod,
    /// The strength of its glow: its age step's, or a pulse's at this moment (0.0 for none).
    pub(super) glow: f32,
    /// The badges it wears and their strengths: its status at 1.0, or while a change of Since
    /// cross-fades them, the old one and the new one.
    pub(super) badges: Vec<(Status, f32)>,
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
    let (border_rgba, border_width) = if spec.selected {
        (t.accent, SELECTED_BORDER)
    } else if let Some(c) = status {
        // A removed part's border is 1 px in `del` at 75 %; a new or changed one's 1.5 px.
        if removed {
            (
                gpui::Rgba {
                    a: c.a * REMOVED_ALPHA,
                    ..c
                },
                BORDER,
            )
        } else {
            (c, STATUS_BORDER)
        }
    } else if spec.hovered || spec.active {
        // Hover or keyboard focus turns a plain border `muted` (section 5.1), from the state, so
        // a hover that comes through the store shows as one under the pointer does.
        (t.muted, BORDER)
    } else {
        (t.line2, BORDER)
    };
    let border_color = alpha(border_rgba, 1.0);
    // A border keeps its width below 100 %: it is never thinner than a device pixel's worth.
    let painted = border_at(border_width, z);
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
    // A removed part is greyed, never made transparent: its text is `muted` at full strength
    // (section 15.3), so it keeps 4.5:1 on its card.
    let name_color = if removed { t.muted } else { t.text };
    // The high-contrast theme blurs nothing: no glow, and nothing in its place. A card that
    // steps back has none either: GPUI applies its opacity to each layer by itself, so the glow
    // would show through its fill.
    let glow =
        (!no_blur(t) && spec.glow > 0.0 && spec.opacity >= GLOW_MIN_OPACITY).then_some(spec.glow);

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
    // The name is drawn at every level of detail, never under NAME_MIN_FONT, the floor of the
    // links' labels (the owner's decision D7 of 2026-12-17), so that a fitted overview reads.
    let name_font = zoomed(name_size, z).max(px(f32_of(NAME_MIN_FONT)));
    // The rows stand on the view model's measures times the zoom: the name row as high as the
    // chip (and at least one line of the name), every further line one line high, none of them
    // shrinking, the block centred.
    let name_row = scaled(CARD_NAME_ROW, z).max(name_font * NAME_LINE);
    let line = scaled(CARD_LINE, z);
    // The card draws its card title: in Components the name without the prefix the
    // repository's components share. A component's name is cut in the middle, where the names
    // of one repository differ least ("adapter…claude"); any other name at its end.
    let component = n.kind == Some(ElementKind::Component);
    let name = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-title")
        })
        .flex_1()
        .min_w_0()
        .map(|d| {
            if component {
                d.overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
            } else {
                d.truncate()
            }
        })
        .text_size(name_font)
        .line_height(name_row)
        .font_weight(font::SEMIBOLD)
        .text_color(name_color)
        .when(removed, Styled::line_through)
        .child(n.card_title.clone());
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
        .child(name);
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
    let card_lines = n.card_lines();
    let last = card_lines.len().checked_sub(1);
    // The age stands at the right of the card's last line (section 15.4): its last mono line,
    // or the kind line when it has none.
    let age_el = |at: &str| {
        n.age.as_ref().map(|a| {
            let key = key.clone();
            let at = at.to_owned();
            age_mark(a, z, t).debug_selector(move || format!("arch-card-{key}-age-{at}"))
        })
    };
    let kind_line = kind_line.when(last.is_none(), |d| d.children(age_el("kind")));
    let lines = card_lines
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let key = key.clone();
            div()
                .debug_selector({
                    let key = key.clone();
                    move || format!("arch-card-{key}-line-{i}")
                })
                .flex()
                .flex_none()
                .items_center()
                .gap(zoomed(space::PX6, z))
                .h(line)
                .min_w_0()
                .font_family(fonts::MONO)
                .text_size(zoomed(font::CAPTION, z))
                .line_height(line)
                .text_color(t.muted)
                .child(div().flex_1().min_w_0().truncate().child(text.to_owned()))
                .when(last == Some(i), |d| d.children(age_el("line")))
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
        .child(head)
        .when(spec.lod == Lod::Full, |d| {
            d.child(kind_line).children(lines)
        });
    // The band: the first BAND points of a shape with the face's inner corners in the kind's
    // colour, clipped by a box of the band's width. GPUI clips a child to its parent's rectangle
    // and caps a corner at half an element's shorter side, so a narrow band with rounded
    // corners would stick out of the card's corners; a clipped shape of the card's own size
    // follows its outline at any radius, and nothing in the kind's colour lies under the fill.
    let corner_z = zoomed(corner, z);
    let inner = (corner_z - painted).max(px(0.0));
    let inner_w = (px(spec.w) - painted * 2.0).max(px(0.0));
    let inner_h = (px(spec.h) - painted * 2.0).max(px(0.0));
    let band = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-band")
        })
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(zoomed(BAND, z))
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(inner_w)
                .h(inner_h)
                .rounded(inner)
                .bg(kind_color),
        );
    let hatch = removed.then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(inner)
            .bg(pattern_slash(
                t.arch_removed_hatch(),
                HATCH_WIDTH * f32_of(z),
                HATCH_INTERVAL * f32_of(z),
            ))
    });
    let word = spec.lod != Lod::Marks;
    // A badge is never smaller than readable: it is drawn at the larger of the zoom and its
    // least scale. What it gains goes above the card: the part inside the card stays half the
    // zoomed badge, so it covers no more of the name row.
    let badge_scale = z.max(if word {
        BADGE_MIN_SCALE
    } else {
        BADGE_MARK_MIN_SCALE
    });
    // The badges are the frame's children, which has no border: the top is measured from the
    // card's outer top edge.
    let badge_top = zoomed(BADGE_HEIGHT, z) / 2.0 - zoomed(BADGE_HEIGHT, badge_scale);
    let badge_els = spec.badges.iter().filter_map(|&(status, strength)| {
        let key = key.clone();
        faded_badge(status, badge_scale, word, strength, t).map(|b| {
            div()
                .debug_selector(move || {
                    format!(
                        "arch-card-{key}-badge-{}-{strength:.2}",
                        status_word(status)
                    )
                })
                .absolute()
                .top(badge_top)
                .right(zoomed(BADGE_INSET, z))
                .child(b)
        })
    });
    let mut shadows = Vec::new();
    if let Some(g) = glow {
        shadows.push(glow_shadow(t, g, z));
    }
    if spec.ring {
        shadows.extend(focus_ring_shadows(t));
    }
    let markers = [
        format!("arch-card-{key}-tone-{}", n.tone.name()),
        format!("arch-card-{key}-{}", strength_word(spec.strength)),
        format!("arch-card-{key}-opacity-{:.2}", spec.opacity),
        format!("arch-card-{key}-chip-{}", color_tag(kind_color)),
        format!("arch-card-{key}-lod-{}", lod_word(spec.lod)),
        format!("arch-card-{key}-name-font-{:.2}", f32::from(name_font)),
        format!("arch-card-{key}-shows:{}", n.card_title),
        format!(
            "arch-card-{key}-border-{}-{:.2}",
            color_tag(border_rgba),
            border_rgba.a
        ),
        format!(
            "arch-card-{key}-border-width-{:.2}",
            f32::from(border_width)
        ),
        format!("arch-card-{key}-border-painted-{:.2}", f32::from(painted)),
        format!(
            "arch-card-{key}-text-{}-{:.2}",
            color_tag(name_color),
            name_color.a
        ),
    ];
    let extra = [
        n.status
            .map(|s| format!("arch-card-{key}-status-{}", status_word(s).to_lowercase())),
        (!spec.badges.is_empty()).then(|| format!("arch-card-{key}-badge-scale-{badge_scale:.2}")),
        removed.then(|| format!("arch-card-{key}-hatch")),
        inferred.then(|| format!("arch-card-{key}-outline-dashed")),
        removed.then(|| format!("arch-card-{key}-struck")),
        glow.map(|g| format!("arch-card-{key}-glow-{g:.2}")),
        n.age
            .as_ref()
            .and_then(|a| a.step)
            .map(|s| format!("arch-card-{key}-step-{}", s.word())),
        n.age
            .as_ref()
            .map(|a| format!("arch-card-{key}-age:{}", a.chip)),
        n.age.as_ref().and_then(|a| a.step).map(|s| {
            let dot = if no_blur(t) { 1.0 } else { s.dot() };
            format!("arch-card-{key}-age-dot-{dot:.2}")
        }),
        n.age.as_ref().map(|_| {
            let c = if no_blur(t) { t.text } else { t.muted };
            format!("arch-card-{key}-age-text-{}", color_tag(c))
        }),
    ];
    // The face: the card's whole size with its corners, its one fill, its border and its
    // shadows (the glow and the focus ring are both box shadows: one list, or one replaces the
    // other). An inferred part's border is transparent there (its width stays, so nothing
    // moves) and its dashed outline is painted over the face.
    let face = div()
        .debug_selector({
            let key = key.clone();
            move || format!("arch-card-{key}-face")
        })
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(corner_z)
        .bg(fill)
        .border(painted)
        .border_color(if inferred {
            Hsla::transparent_black()
        } else {
            border_color
        })
        .when(!shadows.is_empty(), |d| d.shadow(shadows))
        .child(band)
        .children(hatch)
        .child(body);
    let outline = inferred.then(|| dashed_outline(corner_z, painted, z, border_color));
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
        .cursor_pointer()
        .child(face)
        .children(outline)
        .children(badge_els)
        .when(spec.ring, |d| {
            d.child(marker(format!("arch-card-{}-ring", n.key)))
        })
        .children(markers.into_iter().map(marker))
        .children(extra.into_iter().flatten().map(marker))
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

/// An inferred part's outline (section 5.1), dashed as an approximate link is (the mock's
/// `stroke-dasharray: 4 3`): GPUI's dashed border has a pattern of about twice its width, which
/// reads as dots at a small zoom. One closed rounded rectangle on the border's centre line,
/// stroked `painted` wide in `color`; it is built at paint and fills the frame's box, so the
/// frame's opacity applies to it by itself.
fn dashed_outline(corner: Pixels, painted: Pixels, zoom: f64, color: Hsla) -> impl IntoElement {
    let dash = f32_of(zoom.max(DASH_MIN_ZOOM));
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let half = painted / 2.0;
            let (x0, y0) = (bounds.origin.x + half, bounds.origin.y + half);
            let (x1, y1) = (
                bounds.origin.x + bounds.size.width - half,
                bounds.origin.y + bounds.size.height - half,
            );
            let r = (corner - half)
                .max(px(0.0))
                .min((x1 - x0) / 2.0)
                .min((y1 - y0) / 2.0);
            let radii = point(r, r);
            let mut b =
                PathBuilder::stroke(painted).dash_array(&[px(DASH.0 * dash), px(DASH.1 * dash)]);
            b.move_to(point(x0 + r, y0));
            b.line_to(point(x1 - r, y0));
            b.arc_to(radii, px(0.0), false, true, point(x1, y0 + r));
            b.line_to(point(x1, y1 - r));
            b.arc_to(radii, px(0.0), false, true, point(x1 - r, y1));
            b.line_to(point(x0 + r, y1));
            b.arc_to(radii, px(0.0), false, true, point(x0, y1 - r));
            b.line_to(point(x0, y0 + r));
            b.arc_to(radii, px(0.0), false, true, point(x0 + r, y0));
            b.close();
            if let Ok(p) = b.build() {
                window.paint_path(p, color);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

//! A flow drawn as a sequence diagram (ui-spec.md sections 10 and 15.6), at the places
//! `gitaverse_ui_model::architecture::flow_layout` gives in layout units, which are pixels at
//! 100 %: the sequence does not zoom.
//!
//! Each participant is a column head drawn with the card of the other diagrams without its path
//! line (its band and icon chip in its kind's colour, its status badge, its age), with a 2 px
//! lifeline under it in its kind's colour at 40 %. Each message is a horizontal arrow on one
//! canvas under the heads, dashed for a response or an asynchronous message, with its number and
//! text above it in a button that selects it. A failure or retry block is a frame in `warn` with
//! its title. Hover, focus and selection only change strengths, from
//! `sequence_row_strength` and `sequence_participant_strength`: the shapes of the lines are built
//! once per laid-out sequence ([`SequenceGeometry`], memoised on the `Arc` of the layout by
//! `ArchDiagram`).
//!
//! The canvas records where it was painted ([`SequencePlace`]), so that the dots over the
//! diagram paint `sequence_marks` in the sequence's own coordinates.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ARROW_LEN, ARROW_WIDTH, ArchNode, ArchView, Confidence, EDGE_LIT_WIDTH, EDGE_STEPPED,
    EDGE_WIDTH, ElementKind, FlowLayout, FlowParticipant, FlowRowKind, Lod, NODE_STEPPED, Origin,
    Rect, SEQUENCE_HEAD_H, SEQUENCE_MARGIN, SEQUENCE_ROW_H, SequenceHighlight, Shape, Strength,
    sequence_participant_strength, sequence_row_strength,
};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{focus_ring_shadows, static_text};
use gitaverse_ui_theme::{Theme, fonts};
use gpui::{
    Bounds, ClickEvent, Div, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder,
    Pixels, Point, Role, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    fill, point, prelude::FluentBuilder as _, px, size,
};

use super::card::{CardSpec, card};
use crate::labels::{TO, color_tag};
use crate::paint::alpha;
use crate::sizes::{
    BLOCK_PAD, DASH, LIFELINE_ALPHA, LIFELINE_W, LINK_ALPHA, LINK_LIT_ALPHA, MESSAGE_BELOW,
    PARTICIPANT_H, PARTICIPANT_W, SELF_LOOP_H, SELF_LOOP_W, f32_of,
};

/// Where the sequence's canvas was last painted: its bounds in the window (the sequence's
/// (0, 0) is their origin) and the part of them that is on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SequencePlace {
    /// The canvas's bounds.
    pub(crate) bounds: Bounds<Pixels>,
    /// What of it is visible (the scrolled panes clip it).
    pub(crate) visible: Bounds<Pixels>,
}

/// The cell the canvas writes its place into, shared with the dots.
pub(crate) type PlaceCell = Rc<Cell<Option<SequencePlace>>>;

/// What a click on a message (with its row) or a head (with its index) does.
pub(super) type OnPick = Rc<dyn Fn(usize, &mut Window, &mut gpui::App)>;

/// A participant's lifeline, in layout units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Lifeline {
    participant: usize,
    x: f32,
    top: f32,
    bottom: f32,
}

/// A message's arrow, in layout units: its line, its arrowhead, and whether it is dashed.
#[derive(Debug, Clone, PartialEq)]
struct Arrow {
    row: usize,
    line: Vec<(f32, f32)>,
    head: [(f32, f32); 3],
    dashed: bool,
}

/// The shapes of a sequence's lines, built once per laid-out sequence.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SequenceGeometry {
    lifelines: Vec<Lifeline>,
    arrows: Vec<Arrow>,
}

/// The top of a participant's head.
fn head_top() -> f32 {
    f32_of(SEQUENCE_MARGIN) + (f32_of(SEQUENCE_HEAD_H) - PARTICIPANT_H) / 2.0
}

impl SequenceGeometry {
    /// The lines of `layout`: a lifeline under each head down to the last row, and each message
    /// from its sender's lifeline to its receiver's, its arrowhead at the receiver (a message to
    /// its own sender loops out to the right and back).
    pub(super) fn of(layout: &FlowLayout) -> Self {
        let top = head_top() + PARTICIPANT_H;
        let bottom = f32_of(layout.height - SEQUENCE_MARGIN);
        let lifelines = layout
            .participants
            .iter()
            .enumerate()
            .map(|(i, p)| Lifeline {
                participant: i,
                x: f32_of(p.x),
                top,
                bottom,
            })
            .collect();
        let (len, half) = (f32_of(ARROW_LEN), f32_of(ARROW_WIDTH) / 2.0);
        let arrows = layout
            .rows
            .iter()
            .enumerate()
            .filter_map(|(row, r)| {
                let FlowRowKind::Message {
                    from, to, dashed, ..
                } = r.kind
                else {
                    return None;
                };
                let (x0, x1, y) = (f32_of(r.from_x), f32_of(r.to_x), f32_of(r.y));
                if from == to {
                    let (y0, y1) = (y - SELF_LOOP_H / 2.0, y + SELF_LOOP_H / 2.0);
                    let tip = (x0 + LIFELINE_W / 2.0, y1);
                    return Some(Arrow {
                        row,
                        line: vec![
                            (x0, y0),
                            (x0 + SELF_LOOP_W, y0),
                            (x0 + SELF_LOOP_W, y1),
                            (tip.0 + len, y1),
                        ],
                        head: [tip, (tip.0 + len, y1 - half), (tip.0 + len, y1 + half)],
                        dashed,
                    });
                }
                let d = if x1 >= x0 { 1.0 } else { -1.0 };
                let tip = x1 - d * LIFELINE_W / 2.0;
                let base = tip - d * len;
                Some(Arrow {
                    row,
                    line: vec![(x0, y), (base, y)],
                    head: [(tip, y), (base, y - half), (base, y + half)],
                    dashed,
                })
            })
            .collect();
        Self { lifelines, arrows }
    }
}

/// The opacity a strength gives a line: a line that steps back is at `EDGE_STEPPED`.
fn line_strength(s: Strength) -> f32 {
    if s == Strength::Stepped {
        EDGE_STEPPED
    } else {
        1.0
    }
}

/// The opacity a strength gives a head or a text: what steps back is at `NODE_STEPPED`.
fn node_opacity(s: Strength) -> f32 {
    if s == Strength::Stepped {
        NODE_STEPPED
    } else {
        1.0
    }
}

/// A strength in a test marker's words.
fn strength_word(s: Strength) -> &'static str {
    match s {
        Strength::Lit => "lit",
        Strength::Normal => "normal",
        Strength::Stepped => "stepped",
    }
}

/// A zero-size marker a test finds by its selector.
fn marker(selector: String) -> Div {
    div().absolute().size_0().debug_selector(move || selector)
}

/// The card a participant's head is drawn with: the participant as a part's card of the other
/// diagrams, without the path line.
fn participant_node(p: &FlowParticipant) -> ArchNode {
    let kind = p.id.kind();
    // An actor's chip is round and an external part's corners are softer, as on every card.
    let shape = match kind {
        ElementKind::Actor => Shape::Actor,
        ElementKind::External => Shape::External,
        _ => Shape::Part,
    };
    let x = p.x - f64::from(PARTICIPANT_W) / 2.0;
    ArchNode {
        id: Some(p.id.clone()),
        key: p.id.to_string(),
        kind: Some(kind),
        tone: p.tone,
        icon: p.icon,
        shape,
        title: p.title.clone(),
        card_title: p.title.clone(),
        kind_line: p.subtitle.clone(),
        path: None,
        extra: Vec::new(),
        status: p.status,
        age: p.age.clone(),
        confidence: Confidence::Exact,
        origin: Origin::Detected,
        dimmed: false,
        holds: 0,
        lane: 0,
        rect: Rect {
            x,
            y: f64::from(head_top()),
            w: f64::from(PARTICIPANT_W),
            h: f64::from(PARTICIPANT_H),
        },
        name: p.name.clone(),
        description: p.subtitle.clone(),
    }
}

/// What the sequence is drawn with at one moment.
pub(super) struct SequenceSpec<'a> {
    pub(super) view: &'a ArchView,
    pub(super) layout: &'a Arc<FlowLayout>,
    pub(super) geometry: Rc<SequenceGeometry>,
    pub(super) highlight: Option<&'a SequenceHighlight>,
    /// The canvas has the keyboard focus.
    pub(super) focused: bool,
    /// ... and the last input was the keyboard: the focus marks show.
    pub(super) focus_visible: bool,
    pub(super) place: PlaceCell,
}

/// The sequence of `spec`: the lines, the block frames, the message buttons and the heads, in
/// paint order, in a box of the layout's size. A click on a message runs `on_message` with its
/// row, a click on a head `on_participant` with its index.
pub(super) fn sequence(
    spec: &SequenceSpec<'_>,
    t: &Theme,
    store: &Arc<AppStore>,
    on_message: &OnPick,
    on_participant: &OnPick,
) -> Div {
    let layout = spec.layout;
    let v = spec.view;
    let hl = spec.highlight;
    let row_strength = |i: usize| sequence_row_strength(layout, hl, i);
    let part_strength = |i: usize| sequence_participant_strength(layout, hl, i);

    // The lines, on one canvas under everything else.
    let lifelines: Vec<(Lifeline, Hsla)> = spec
        .geometry
        .lifelines
        .iter()
        .map(|l| {
            let tone = layout
                .participants
                .get(l.participant)
                .map(|p| t.arch_color(p.tone));
            let s = node_opacity(part_strength(l.participant));
            (*l, alpha(tone.unwrap_or(t.muted), LIFELINE_ALPHA * s))
        })
        .collect();
    let arrows: Vec<(Arrow, f32, Hsla)> = spec
        .geometry
        .arrows
        .iter()
        .map(|a| {
            let s = row_strength(a.row);
            let (width, color, strength) = match s {
                Strength::Lit => (EDGE_LIT_WIDTH, t.text, LINK_LIT_ALPHA),
                _ => (EDGE_WIDTH, t.muted, LINK_ALPHA),
            };
            (a.clone(), width, alpha(color, strength * line_strength(s)))
        })
        .collect();
    let place = Rc::clone(&spec.place);
    let lines = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            place.set(Some(SequencePlace {
                bounds,
                visible: window.content_mask().bounds,
            }));
            let at = |(x, y): (f32, f32)| -> Point<Pixels> {
                point(bounds.origin.x + px(x), bounds.origin.y + px(y))
            };
            for (l, color) in &lifelines {
                let top = at((l.x - LIFELINE_W / 2.0, l.top));
                window.paint_quad(fill(
                    Bounds::new(top, size(px(LIFELINE_W), px((l.bottom - l.top).max(0.0)))),
                    *color,
                ));
            }
            for (a, width, color) in &arrows {
                let mut b = PathBuilder::stroke(px(*width));
                if a.dashed {
                    b = b.dash_array(&[px(DASH.0), px(DASH.1)]);
                }
                for (k, p) in a.line.iter().enumerate() {
                    if k == 0 {
                        b.move_to(at(*p));
                    } else {
                        b.line_to(at(*p));
                    }
                }
                if let Ok(p) = b.build() {
                    window.paint_path(p, *color);
                }
                let mut head = PathBuilder::fill();
                let corners: Vec<Point<Pixels>> = a.head.iter().map(|p| at(*p)).collect();
                head.add_polygon(&corners, true);
                if let Ok(p) = head.build() {
                    window.paint_path(p, *color);
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let line_markers = spec
        .geometry
        .lifelines
        .iter()
        .filter_map(|l| {
            let p = layout.participants.get(l.participant)?;
            Some(marker(format!(
                "arch-flow-lifeline-{}-{}",
                l.participant,
                color_tag(t.arch_color(p.tone))
            )))
        })
        .collect::<Vec<_>>();

    // The failure and retry blocks: a frame in `warn` from the start row to the end row, as wide
    // as its messages' lifelines and a little more, its title in its corner.
    let frames = layout
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r.kind, FlowRowKind::BlockStart(_)))
        .filter_map(|(i, r)| {
            let end =
                layout.rows.iter().enumerate().skip(i + 1).find(|(_, e)| {
                    matches!(e.kind, FlowRowKind::BlockEnd(_)) && e.block == Some(i)
                })?;
            let (left, right) = (f32_of(r.from_x) - BLOCK_PAD, f32_of(r.to_x) + BLOCK_PAD);
            if r.to_x < r.from_x || right <= left {
                return None;
            }
            let row_h = f32_of(SEQUENCE_ROW_H);
            let top = f32_of(r.y) - row_h / 2.0 + 2.0;
            let bottom = f32_of(end.1.y);
            let s = row_strength(i);
            let op = node_opacity(s);
            let title = r.text.clone();
            let debug = format!("arch-flow-block-{i}");
            Some(
                div()
                    .debug_selector(move || debug)
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(right - left))
                    .h(px((bottom - top).max(0.0)))
                    .rounded(radius::FIELD)
                    .border_1()
                    .border_color(alpha(t.warn, op))
                    .child(
                        static_text(
                            SharedString::from(format!("arch-flow-block-{i}-title")),
                            title.clone(),
                        )
                        .debug_selector(move || format!("arch-flow-block-{i}-title:{title}"))
                        .absolute()
                        .top_0()
                        .left_0()
                        .px(space::PX6)
                        .py(space::PX2)
                        .rounded_br(radius::SM)
                        .border_r_1()
                        .border_b_1()
                        .border_color(alpha(t.warn, op))
                        .text_size(font::CAPTION)
                        .font_weight(font::SEMIBOLD)
                        .text_color(alpha(t.warn, op)),
                    )
                    .child(marker(format!("arch-flow-block-{i}-{}", strength_word(s))))
                    .into_any_element(),
            )
        })
        .collect::<Vec<_>>();

    // The messages: a button over each arrow, its number and text above the line.
    let messages = layout
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let FlowRowKind::Message {
                number,
                from,
                to,
                dashed,
                ..
            } = r.kind
            else {
                return None;
            };
            let s = row_strength(i);
            let (x0, x1) = (f32_of(r.from_x), f32_of(r.to_x));
            let (left, right) = if from == to {
                (x0, x0 + SELF_LOOP_W + f32::from(space::PX8))
            } else {
                (x0.min(x1), x0.max(x1))
            };
            let row_h = f32_of(SEQUENCE_ROW_H);
            let top = f32_of(r.y) - row_h / 2.0;
            let name_of = |k: usize| {
                layout
                    .participants
                    .get(k)
                    .map_or_else(String::new, |p| p.title.clone())
            };
            let name = format!(
                "{number}. {} {TO} {}: {}",
                name_of(from),
                name_of(to),
                r.text
            );
            let selected = v.flows.step == Some(i);
            let active = spec.focused && v.flows.step_cursor == Some(i);
            let ring = active && spec.focus_visible;
            let op = node_opacity(s);
            let text_color = if s == Strength::Lit { t.text } else { t.muted };
            let click = Rc::clone(on_message);
            let markers = [
                Some(format!("arch-flow-msg-{i}-{}", strength_word(s))),
                Some(format!("arch-flow-msg-{i}-number-{number}")),
                Some(format!(
                    "arch-flow-msg-{i}-width-{:.2}",
                    if s == Strength::Lit {
                        EDGE_LIT_WIDTH
                    } else {
                        EDGE_WIDTH
                    }
                )),
                dashed.then(|| format!("arch-flow-msg-{i}-dashed")),
                selected.then(|| format!("arch-flow-msg-{i}-selected")),
                active.then(|| format!("arch-flow-msg-{i}-active")),
                ring.then(|| format!("arch-flow-msg-{i}-ring")),
            ];
            let debug = format!("arch-flow-msg-{i}");
            Some(
                div()
                    .id(SharedString::from(format!("arch-flow-msg-{i}")))
                    .debug_selector(move || debug)
                    .role(Role::Button)
                    .aria_label(name)
                    .aria_selected(selected)
                    .when(active, StatefulInteractiveElement::aria_active_descendant)
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px((right - left).max(1.0)))
                    .h(px(row_h / 2.0 + MESSAGE_BELOW))
                    .flex()
                    .items_start()
                    .justify_center()
                    .rounded(radius::ROW)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(t.accent_soft))
                    .when(ring, |d| d.shadow(focus_ring_shadows(t)))
                    .hover(|st| st.bg(t.surface))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::PX4)
                            .max_w_full()
                            .px(space::PX4)
                            .text_size(font::CAPTION)
                            .text_color(alpha(text_color, op))
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(fonts::MONO)
                                    .font_weight(font::SEMIBOLD)
                                    .child(number.to_string()),
                            )
                            .child(div().min_w_0().truncate().child(r.text.clone())),
                    )
                    .children(markers.into_iter().flatten().map(marker))
                    .on_click(move |_: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        click(i, window, cx);
                    })
                    .into_any_element(),
            )
        })
        .collect::<Vec<_>>();

    // The heads: the cards of the other diagrams, at full size.
    let heads = layout
        .participants
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let node = participant_node(p);
            let s = part_strength(i);
            let hovered = v.hover.as_ref() == Some(&p.id);
            let active = spec.focused && v.cursor.as_ref() == Some(&p.id);
            let glow = p
                .age
                .as_ref()
                .and_then(|a| a.step)
                .map_or(0.0, gitaverse_ui_model::architecture::AgeStep::glow);
            let card_spec = CardSpec {
                node: &node,
                x: f32_of(node.rect.x),
                y: f32_of(node.rect.y),
                w: PARTICIPANT_W,
                h: PARTICIPANT_H,
                zoom: 1.0,
                opacity: node_opacity(s),
                strength: s,
                selected: v.selection.as_ref() == Some(&p.id),
                active,
                hovered,
                ring: active && spec.focus_visible,
                lod: Lod::Full,
                glow,
                badges: p.status.map(|st| (st, 1.0)).into_iter().collect(),
            };
            let click = Rc::clone(on_participant);
            card(&card_spec, t, store, move |_: &ClickEvent, window, cx| {
                cx.stop_propagation();
                click(i, window, cx);
            })
        })
        .collect::<Vec<_>>();

    div()
        .debug_selector(|| "arch-flow-drawing".to_owned())
        .relative()
        .flex_none()
        .w(px(f32_of(layout.width)))
        .h(px(f32_of(layout.height)))
        .child(lines)
        .children(line_markers)
        .children(frames)
        .children(messages)
        .children(heads)
}

#[cfg(test)]
#[path = "sequence_tests.rs"]
mod tests;

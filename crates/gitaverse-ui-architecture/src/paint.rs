//! What the views share for painting: colours from the theme's tokens with a strength, the
//! icon chip in a kind's colour, the status badge, and a link's path in canvas coordinates.
//!
//! Every colour is a token of `gitaverse_ui_theme::Theme`; the kinds' through
//! `Theme::arch_color`. Nothing here decides anything: tones, statuses and routes are the view
//! model's.

use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_model::architecture::{Route, Status, Tone};
use gitaverse_ui_model::graph::{PathCommand, Point as ModelPoint};
use gitaverse_ui_theme::metrics::{font, radius};
use gitaverse_ui_theme::{Icon, IconName, Theme};
use gpui::{
    Bounds, Div, Hsla, ParentElement, PathBuilder, Pixels, Point, Rgba, Styled, Window, div, point,
    prelude::FluentBuilder as _, px,
};

use crate::labels::status_word;
use crate::sizes::{
    BADGE_HEIGHT, BADGE_ICON, DASH, LAYER_TINT, MIN_LINK_WIDTH, TINT_DARK, TINT_LIGHT, f32_of,
    zoomed,
};

/// `color` with its opacity multiplied by `strength`.
pub(crate) fn alpha(color: Rgba, strength: f32) -> Hsla {
    Hsla::from(Rgba {
        a: color.a * strength.clamp(0.0, 1.0),
        ..color
    })
}

/// `base` with `share` of `tint` mixed in (the card's fill: `raised` tinted with its kind).
pub(crate) fn mix(base: Rgba, tint: Rgba, share: f32) -> Rgba {
    let s = share.clamp(0.0, 1.0);
    let m = |a: f32, b: f32| a + (b - a) * s;
    Rgba {
        r: m(base.r, tint.r),
        g: m(base.g, tint.g),
        b: m(base.b, tint.b),
        a: base.a,
    }
}

/// How much of its kind's colour a card's fill takes: 9 % dark, 7 % light, none in high
/// contrast (ui-spec.md section 5.1).
pub(crate) fn card_tint(t: &Theme) -> f32 {
    match t.kind {
        ThemeKind::Dark => TINT_DARK,
        ThemeKind::Light => TINT_LIGHT,
        ThemeKind::HighContrast => 0.0,
    }
}

/// A layer's background in Components: its colour at 7 % (section 15.2).
pub(crate) fn layer_fill(t: &Theme, tone: Tone) -> Hsla {
    alpha(t.arch_color(tone), LAYER_TINT)
}

/// The colour of a status (section 15.3): `add`, `warn`, `del`; none for an unchanged part.
pub(crate) fn status_color(t: &Theme, status: Option<Status>) -> Option<Rgba> {
    match status? {
        Status::New => Some(t.add),
        Status::Changed => Some(t.warn),
        Status::Removed => Some(t.del),
        Status::Unchanged => None,
    }
}

/// The icon of a status badge.
pub(crate) const fn status_icon(status: Status) -> IconName {
    match status {
        Status::New | Status::Unchanged => IconName::Add,
        Status::Changed => IconName::Difference,
        Status::Removed => IconName::Remove,
    }
}

/// The icon the view model names (a Material Symbols name); the kinds use existing glyphs only
/// (ui-spec.md section 0), so a name always resolves, and `Widgets` stands in if one did not.
pub(crate) fn icon_of(name: &str) -> IconName {
    IconName::from_name(name).unwrap_or(IconName::Widgets)
}

/// An icon chip: `size` square (round for an actor), in `fill`, the icon in `ink`.
pub(crate) fn chip(
    fill: Rgba,
    icon: &str,
    size: Pixels,
    icon_size: Pixels,
    round: bool,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .map(|d| {
            if round {
                d.rounded_full()
            } else {
                d.rounded(radius::SM * (f32::from(size) / 20.0))
            }
        })
        .bg(fill)
        .child(Icon::new(icon_of(icon)).size(icon_size).color(t.ink))
}

/// The word a chip's test marker carries for its shape: an actor's chip is round wherever it
/// is drawn (ui-spec.md section 5.1).
pub(crate) const fn chip_shape(round: bool) -> &'static str {
    if round { "round" } else { "square" }
}

/// A solid status badge (section 15.3): the status colour, its icon and its word in `ink`,
/// `font::BADGE` semibold, 16 px high at 100 %; with `word` false only the icon (a card below
/// 40 % zoom). `None` for an unchanged part.
pub(crate) fn badge(status: Option<Status>, zoom: f64, word: bool, t: &Theme) -> Option<Div> {
    let s = status?;
    let text = status_word(s)?;
    let color = status_color(t, Some(s))?;
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(zoomed(px(3.0), zoom))
            .h(zoomed(BADGE_HEIGHT, zoom))
            .px(zoomed(px(5.0), zoom))
            .rounded(zoomed(radius::XS, zoom))
            .bg(color)
            .text_color(t.ink)
            .text_size(zoomed(font::BADGE, zoom))
            .font_weight(font::SEMIBOLD)
            .child(
                Icon::new(status_icon(s))
                    .size(zoomed(BADGE_ICON, zoom))
                    .color(t.ink),
            )
            .when(word, |d| d.child(text)),
    )
}

// ------------------------------------------------------------------ links

/// A path command in canvas coordinates at 100 % (`f32`, ready to be zoomed and moved).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cmd {
    Move(f32, f32),
    Line(f32, f32),
    Cubic((f32, f32), (f32, f32), (f32, f32)),
}

/// A link's shape, built once per layout from its route (the memo of `ArchDiagram`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EdgePath {
    /// The path.
    pub(crate) cmds: Vec<Cmd>,
    /// The arrowhead: its tip and the two corners of its base.
    pub(crate) arrow: [(f32, f32); 3],
    /// Where its label goes.
    pub(crate) mid: (f32, f32),
}

fn pt(p: ModelPoint) -> (f32, f32) {
    (f32_of(p.x), f32_of(p.y))
}

impl EdgePath {
    /// The shape of `route`.
    pub(crate) fn of(route: &Route) -> Self {
        Self {
            cmds: route
                .path
                .iter()
                .map(|c| match *c {
                    PathCommand::MoveTo(p) => {
                        let (x, y) = pt(p);
                        Cmd::Move(x, y)
                    }
                    PathCommand::LineTo(p) => {
                        let (x, y) = pt(p);
                        Cmd::Line(x, y)
                    }
                    PathCommand::CubicTo(a, b, to) => Cmd::Cubic(pt(a), pt(b), pt(to)),
                })
                .collect(),
            arrow: [pt(route.arrow[0]), pt(route.arrow[1]), pt(route.arrow[2])],
            mid: pt(route.mid),
        }
    }
}

/// Where canvas coordinates land in the window: `origin` is the window position of the
/// picture's (0, 0) (the canvas's origin plus the pan offset), `zoom` its scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mapping {
    pub(crate) origin: Point<Pixels>,
    pub(crate) zoom: f32,
}

impl Mapping {
    /// The mapping of a canvas at `bounds` showing the picture at offset `(x, y)` and `zoom`.
    pub(crate) fn new(bounds: Bounds<Pixels>, x: f32, y: f32, zoom: f64) -> Self {
        Self {
            origin: point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
            zoom: f32_of(zoom),
        }
    }

    pub(crate) fn at(self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.zoom),
            self.origin.y + px(y * self.zoom),
        )
    }
}

/// How a link is stroked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stroke {
    /// The width at 100 %.
    pub(crate) width: f32,
    /// Its colour, strength included.
    pub(crate) color: Hsla,
    /// Dashed (approximate).
    pub(crate) dashed: bool,
}

/// Strokes `path` and fills its arrowhead.
pub(crate) fn paint_edge(window: &mut Window, map: Mapping, path: &EdgePath, stroke: Stroke) {
    let width = (stroke.width * map.zoom).max(MIN_LINK_WIDTH);
    let mut b = PathBuilder::stroke(px(width));
    if stroke.dashed {
        b = b.dash_array(&[px(DASH.0 * map.zoom), px(DASH.1 * map.zoom)]);
    }
    for c in &path.cmds {
        match *c {
            Cmd::Move(x, y) => b.move_to(map.at((x, y))),
            Cmd::Line(x, y) => b.line_to(map.at((x, y))),
            Cmd::Cubic(a, c2, to) => b.cubic_bezier_to(map.at(to), map.at(a), map.at(c2)),
        }
    }
    if let Ok(p) = b.build() {
        window.paint_path(p, stroke.color);
    }
    let mut head = PathBuilder::fill();
    let corners: Vec<Point<Pixels>> = path.arrow.iter().map(|p| map.at(*p)).collect();
    head.add_polygon(&corners, true);
    if let Ok(p) = head.build() {
        window.paint_path(p, stroke.color);
    }
}

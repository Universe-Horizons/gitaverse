//! What the views share for painting: colours from the theme's tokens with a strength, the
//! icon chip in a kind's colour, the status badge, the glow of a fairly new part and its age,
//! the round status mark of a link, and a link's path in canvas coordinates.
//!
//! Every colour is a token of `gitaverse_ui_theme::Theme`; the kinds' through
//! `Theme::arch_color`. Nothing here decides anything: tones, statuses and routes are the view
//! model's.

use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_model::architecture::{AgeView, Route, Status, Tone, status_icon, status_word};
use gitaverse_ui_model::graph::{PathCommand, Point as ModelPoint};
use gitaverse_ui_theme::metrics::{font, radius};
use gitaverse_ui_theme::{Icon, IconName, Theme};
use gpui::{
    Bounds, BoxShadow, Div, Hsla, InteractiveElement as _, ParentElement, PathBuilder, Pixels,
    Point, Rgba, Styled, Window, div, point, prelude::FluentBuilder as _, px,
};

use crate::sizes::{
    AGE_DOT, AGE_GAP, BADGE_HEIGHT, BADGE_ICON, DASH, GLOW_BLUR, LAYER_TINT, MIN_LINK_WIDTH,
    OUTLINE_AGE_SHRINK, TINT_DARK, TINT_LIGHT, f32_of, zoomed,
};

/// `color` with its opacity multiplied by `strength`.
pub(crate) fn alpha(color: Rgba, strength: f32) -> Hsla {
    Hsla::from(Rgba {
        a: color.a * strength.clamp(0.0, 1.0),
        ..color
    })
}

/// `color` laid over the theme's `bg`, opaque: what floats over the picture (a link's label,
/// the corner controls) hides what lies under it, as in the mock, while the theme's `panel`
/// keeps its glass for the outline and Details. `color` itself when it is already opaque.
pub(crate) fn solid(t: &Theme, color: Rgba) -> Rgba {
    if color.a >= 1.0 {
        return color;
    }
    let a = color.a.clamp(0.0, 1.0);
    let over = |c: f32, b: f32| c * a + b * (1.0 - a);
    Rgba {
        r: over(color.r, t.bg.r),
        g: over(color.g, t.bg.g),
        b: over(color.b, t.bg.b),
        a: 1.0,
    }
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

/// The icon of a status badge: the view model's (`Add`, `Difference`, `Remove`).
pub(crate) fn status_glyph(status: Status) -> IconName {
    icon_of(status_icon(status))
}

/// The theme has no blur: the high-contrast theme, where age is the dot at full strength and
/// the text in `text`, and no glow is drawn (ui-spec.md section 15.4).
pub(crate) fn no_blur(t: &Theme) -> bool {
    t.kind == ThemeKind::HighContrast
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
    faded_badge(status?, zoom, word, 1.0, t)
}

/// [`badge`] at the strength `strength` (0 to 1): the old and the new badge cross-fade while a
/// change of Since moves the picture (section 15.7). The strength is in the colours, never an
/// element opacity, so the fill never shows through the word.
pub(crate) fn faded_badge(
    status: Status,
    zoom: f64,
    word: bool,
    strength: f32,
    t: &Theme,
) -> Option<Div> {
    let color = status_color(t, Some(status))?;
    let text = status_word(status);
    let ink = alpha(t.ink, strength);
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(zoomed(px(3.0), zoom))
            .h(zoomed(BADGE_HEIGHT, zoom))
            .px(zoomed(px(5.0), zoom))
            .rounded(zoomed(radius::XS, zoom))
            .bg(alpha(color, strength))
            .text_color(ink)
            .text_size(zoomed(font::BADGE, zoom))
            .font_weight(font::SEMIBOLD)
            .whitespace_nowrap()
            .child(
                Icon::new(status_glyph(status))
                    .size(zoomed(BADGE_ICON, zoom))
                    .color(ink),
            )
            .when(word, |d| d.child(text)),
    )
}

/// The glow of a fairly new part (section 15.4): a drop shadow with no offset, 14 px blur, in
/// `add` at `strength`. The focus ring is box shadows too, so a card puts both in one list.
pub(crate) fn glow_shadow(t: &Theme, strength: f32, zoom: f64) -> BoxShadow {
    BoxShadow {
        color: alpha(t.add, strength),
        offset: point(px(0.0), px(0.0)),
        blur_radius: zoomed(GLOW_BLUR, zoom),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// The age at the end of a card's last line or of an Overview row (section 15.4): a 6 px dot in
/// `add` at the step's dot opacity, then the short text in `muted`, mono; in the high-contrast
/// theme the dot at full strength and the text in `text`. A bracket whose older end is unknown
/// has no step: the text alone. It never shrinks.
pub(crate) fn age_mark(age: &AgeView, zoom: f64, t: &Theme) -> Div {
    age_look(div().flex_none(), zoom, t)
        .children(age_dot(age, zoom, t))
        .child(age.chip.clone())
}

/// [`age_mark`] as an outline row draws it: when the row is too narrow its text is cut with an
/// ellipsis (before the part's name is), its dot stays. `dot_selector` names the dot for the
/// tests.
pub(crate) fn outline_age_mark(age: &AgeView, dot_selector: String, t: &Theme) -> Div {
    let mut mark = age_look(div(), 1.0, t)
        .flex_initial()
        .min_w(if age.step.is_some() { AGE_DOT } else { px(0.0) })
        .overflow_hidden();
    mark.style().flex_shrink = Some(OUTLINE_AGE_SHRINK);
    mark.children(age_dot(age, 1.0, t).map(|d| d.debug_selector(move || dot_selector)))
        .child(
            div()
                .flex_initial()
                .min_w_0()
                .truncate()
                .child(age.chip.clone()),
        )
}

/// The look an age mark's box gives its dot and text.
fn age_look(d: Div, zoom: f64, t: &Theme) -> Div {
    d.flex()
        .items_center()
        .gap(zoomed(AGE_GAP, zoom))
        .whitespace_nowrap()
        .font_family(gitaverse_ui_theme::fonts::MONO)
        .text_size(zoomed(font::CAPTION, zoom))
        .text_color(if no_blur(t) { t.text } else { t.muted })
}

/// An age's dot: `add` at its step's dot opacity (full strength in high contrast); none
/// without a step.
fn age_dot(age: &AgeView, zoom: f64, t: &Theme) -> Option<Div> {
    let hc = no_blur(t);
    age.step.map(|s| {
        let a = if hc { 1.0 } else { s.dot() };
        div()
            .flex_none()
            .size(zoomed(AGE_DOT, zoom))
            .rounded_full()
            .bg(alpha(t.add, a))
    })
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

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::ThemeKind;
    use gitaverse_ui_theme::Theme;

    use super::solid;

    #[test]
    fn the_solid_panel_is_opaque_and_the_opaque_panels_stay_as_they_are() {
        for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::HighContrast] {
            let t = Theme::for_kind(kind);
            let s = solid(&t, t.panel);
            assert!((s.a - 1.0).abs() < f32::EPSILON, "{kind:?}: {s:?}");
            if kind != ThemeKind::Dark {
                assert_eq!(s, t.panel, "{kind:?}");
            }
        }
        // The dark panel over the dark canvas: between the two, nearer the panel.
        let t = Theme::for_kind(ThemeKind::Dark);
        assert!(t.panel.a < 1.0, "the dark panel is glass");
        let s = solid(&t, t.panel);
        for (c, p, b) in [
            (s.r, t.panel.r, t.bg.r),
            (s.g, t.panel.g, t.bg.g),
            (s.b, t.panel.b, t.bg.b),
        ] {
            assert!(c >= p.min(b) - 1e-6 && c <= p.max(b) + 1e-6);
            assert!((c - p).abs() <= (c - b).abs() + 1e-6);
        }
    }
}

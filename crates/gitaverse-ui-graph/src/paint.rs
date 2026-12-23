//! Paints the lanes of a [`FramePlan`]: the dotted lines from the names, the lines and their
//! glow, stash markers, star bodies and their glow, and the scrollbars' thumbs.
//!
//! GPUI has no SVG filters or radial gradients, so: a line's glow (a 5 px line blurred by 3.5) is
//! three widening strokes of decreasing opacity; star bodies are concentric discs
//! ([`crate::plan::star_rings`]); star glows are drop shadows whose blur is the CSS blur radius
//! halved (GPUI's blur radius is the Gaussian's sigma, CSS's is twice the sigma).

use gpui::{
    Background, Bounds, BoxShadow, ContentMask, Corners, Hsla, PathBuilder, Pixels, Point, Rgba,
    Window, fill, linear_color_stop, linear_gradient, point, px, size,
};

use gitaverse_ui_model::graph::PathCommand;
use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::scrollbar;

use crate::metrics::paint as gm;
use crate::plan::{ARROW_RADIUS, ArrowPlan, FramePlan, LinePlan, StarPlan, StashPlan, star_rings};

/// The dotted line from the names to a star: dot and gap.
const LEADER_DASH: (f64, f64) = (1.0, 4.0);

/// Converts a plan coordinate (f64, as the view model computes) to pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "canvas coordinates stay far inside f32's range"
)]
pub(crate) fn pxf(v: f64) -> Pixels {
    px(v as f32)
}

/// `color` with its opacity multiplied by `alpha`.
pub(crate) fn with_alpha(color: Rgba, alpha: f32) -> Hsla {
    Hsla::from(Rgba {
        a: color.a * alpha,
        ..color
    })
}

/// Where the coordinates of the plan land in the window.
#[derive(Debug, Clone, Copy)]
struct Mapping {
    origin: Point<Pixels>,
}

impl Mapping {
    fn at(self, x: f64, y: f64) -> Point<Pixels> {
        point(self.origin.x + pxf(x), self.origin.y + pxf(y))
    }

    fn graph_point(self, p: gitaverse_ui_model::graph::Point) -> Point<Pixels> {
        self.at(p.x, p.y)
    }
}

/// The scrollbars' thumbs: start and length in pixels of the view, `None` when everything fits.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Thumbs {
    /// Under the lanes.
    pub(crate) lanes: Option<(f64, f64)>,
    /// Beside the rows.
    pub(crate) rows: Option<(f64, f64)>,
}

/// Paints `plan` into `bounds` (the rows' area, in window pixels).
pub(crate) fn paint_frame(
    plan: &FramePlan,
    bounds: Bounds<Pixels>,
    thumbs: Thumbs,
    t: &Theme,
    window: &mut Window,
) {
    let map = Mapping {
        origin: bounds.origin,
    };
    let lanes = plan.layout.lanes;
    let area = Bounds::new(
        map.at(lanes.x, 0.0),
        size(pxf(lanes.width), bounds.size.height),
    );
    window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
        for l in &plan.leaders {
            let ends = [(l.from, l.y), (l.to, l.y)].map(|(x, y)| map.at(x, y));
            let mut b =
                PathBuilder::stroke(px(1.0)).dash_array(&[pxf(LEADER_DASH.0), pxf(LEADER_DASH.1)]);
            b.move_to(ends[0]);
            b.line_to(ends[1]);
            if let Ok(path) = b.build() {
                window.paint_path(path, with_alpha(l.color, l.alpha));
            }
        }
        // The glow of every line, then the lines, then the stars over them.
        for l in plan.lines.iter().filter(|l| l.glow_alpha > 0.0) {
            let (whole, ending) = l.glow_parts();
            for (width, share) in [(12.0, 0.15), (8.5, 0.2), (5.0, 0.25)] {
                let color = with_alpha(l.color, l.glow_alpha * share);
                paint_path(window, map, &whole, width, None, color);
                paint_path(window, map, &ending, width, None, faded_out(color));
                paint_fade(window, map, l, width, color);
            }
        }
        for l in &plan.lines {
            let color = with_alpha(l.color, l.alpha);
            paint_path(window, map, &l.path, l.width, l.dash, color);
            paint_fade(window, map, l, l.width, color);
        }
        for st in &plan.stashes {
            paint_stash(window, map, st, t);
        }
        for star in &plan.stars {
            paint_star(window, map, star, t);
        }
        for arrow in &plan.arrows {
            paint_arrow(window, map, arrow, t);
        }
    });
    // Scrollbar thumbs (`::-webkit-scrollbar`: a 4 px `--line2` thumb inset by 3 px).
    let thickness = scrollbar::WIDTH - scrollbar::THUMB_INSET * 2.0;
    let mut thumb = |origin, size| {
        window.paint_quad(fill(Bounds::new(origin, size), t.line2).corner_radii(thickness / 2.0));
    };
    if let Some((start, len)) = thumbs.lanes {
        let y = bounds.bottom() - scrollbar::WIDTH + scrollbar::THUMB_INSET;
        thumb(
            point(bounds.origin.x + pxf(start), y),
            size(pxf(len), thickness),
        );
    }
    if let Some((start, len)) = thumbs.rows {
        let x = bounds.right() - scrollbar::WIDTH + scrollbar::THUMB_INSET;
        thumb(
            point(x, bounds.origin.y + pxf(start)),
            size(thickness, pxf(len)),
        );
    }
}

/// A stash's marker: a square turned 45° (TS `.stash-node`).
fn paint_stash(window: &mut Window, map: Mapping, st: &StashPlan, t: &Theme) {
    let c = map.at(st.cx, st.cy);
    let r = pxf(gm::STASH_HALF * std::f64::consts::SQRT_2);
    let corners = [
        point(c.x, c.y - r),
        point(c.x + r, c.y),
        point(c.x, c.y + r),
        point(c.x - r, c.y),
    ];
    let mut body = PathBuilder::fill();
    body.add_polygon(&corners, true);
    if let Ok(path) = body.build() {
        window.paint_path(path, with_alpha(t.bg, st.alpha));
    }
    let mut border =
        PathBuilder::stroke(gm::STASH_STROKE).dash_array(&[gm::STASH_DASH.0, gm::STASH_DASH.1]);
    border.add_polygon(&corners, true);
    if let Ok(path) = border.build() {
        window.paint_path(path, with_alpha(t.muted, st.alpha));
    }
}

/// A star's body with its glow.
fn paint_star(window: &mut Window, map: Mapping, s: &StarPlan, t: &Theme) {
    let d = s.drawn_size();
    let disc = |r: f64| Bounds::new(map.at(s.cx - r, s.cy - r), size(pxf(2.0 * r), pxf(2.0 * r)));
    window.paint_drop_shadows(
        disc(d / 2.0),
        Corners::all(pxf(d / 2.0)),
        &[BoxShadow {
            color: with_alpha(s.color, s.glow.alpha * s.opacity),
            offset: point(px(0.0), px(0.0)),
            blur_radius: pxf(s.glow.blur / 2.0),
            spread_radius: pxf(s.glow.spread),
            inset: false,
        }],
    );
    for (share, color) in star_rings(s.color, t.core) {
        let r = d * f64::from(share);
        window.paint_quad(fill(disc(r), with_alpha(color, s.opacity)).corner_radii(pxf(r)));
    }
}

/// The end of a line that goes to a hidden branch: it fades out.
fn paint_fade(window: &mut Window, map: Mapping, l: &LinePlan, width: f64, color: Hsla) {
    let Some((top, bottom)) = l.fade else {
        return;
    };
    let mut b = PathBuilder::stroke(pxf(width));
    b.move_to(map.graph_point(top));
    b.line_to(map.graph_point(bottom));
    if let Ok(path) = b.build() {
        window.paint_path(path, faded_out(color));
    }
}

/// `color` at the top, nothing at the bottom.
fn faded_out(color: Hsla) -> Background {
    linear_gradient(
        180.0,
        linear_color_stop(color, 0.0),
        linear_color_stop(Hsla { a: 0.0, ..color }, 1.0),
    )
}

/// The arrow towards a star out of view, on a ground that keeps it off the lines.
fn paint_arrow(window: &mut Window, map: Mapping, arrow: &ArrowPlan, t: &Theme) {
    let r = ARROW_RADIUS;
    let ground = Bounds::new(
        map.at(arrow.x - r, arrow.y - r),
        size(pxf(2.0 * r), pxf(2.0 * r)),
    );
    window.paint_quad(fill(ground, t.bg).corner_radii(pxf(r)));
    let (wide, high) = gm::ARROW;
    let wide = if arrow.right { wide } else { -wide };
    let mut head = PathBuilder::fill();
    head.add_polygon(
        &[
            map.at(arrow.x - wide / 2.0, arrow.y - high / 2.0),
            map.at(arrow.x + wide / 2.0, arrow.y),
            map.at(arrow.x - wide / 2.0, arrow.y + high / 2.0),
        ],
        true,
    );
    if let Ok(path) = head.build() {
        window.paint_path(path, with_alpha(arrow.color, arrow.alpha));
    }
}

/// Strokes a line, dashed when `dash` has the dash and the gap.
fn paint_path(
    window: &mut Window,
    map: Mapping,
    path: &[PathCommand],
    width: f64,
    dash: Option<(f64, f64)>,
    color: impl Into<Background>,
) {
    if path.is_empty() {
        return;
    }
    let mut b = PathBuilder::stroke(pxf(width));
    if let Some((dash, gap)) = dash {
        b = b.dash_array(&[pxf(dash), pxf(gap)]);
    }
    for cmd in path {
        match *cmd {
            PathCommand::MoveTo(p) => b.move_to(map.graph_point(p)),
            PathCommand::LineTo(p) => b.line_to(map.graph_point(p)),
            PathCommand::CubicTo(a, c, to) => {
                b.cubic_bezier_to(map.graph_point(to), map.graph_point(a), map.graph_point(c));
            }
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

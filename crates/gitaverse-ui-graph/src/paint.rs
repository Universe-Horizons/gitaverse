//! Paints a [`FramePlan`] on the graph canvas: the axis band, month tick lines, edges and
//! their glow, the working-changes link, stash markers, star bodies and their glow,
//! and the scrollbar thumbs.
//!
//! GPUI has no SVG filters, radial gradients or round line caps through its path API, so: an
//! edge's glow (a 5 px line blurred by 3.5) is three widening strokes of
//! decreasing opacity; star bodies are concentric discs ([`crate::plan::star_rings`]); star glows
//! are drop shadows whose blur is the CSS blur radius halved (GPUI's blur radius is the
//! Gaussian's sigma, CSS's is twice the sigma); the dashed working-changes link (round caps)
//! is a row of capsules.

use gpui::{
    App, BorderStyle, Bounds, BoxShadow, ContentMask, Corners, Hsla, PathBuilder, Pixels, Point,
    Rgba, Window, fill, point, px, quad, size,
};

use gitaverse_ui_model::graph::PathCommand;
use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{frame, scrollbar};

use crate::metrics::paint as gm;
use crate::plan::{DashedLine, FramePlan, star_rings};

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

/// Where content coordinates land in the window: `origin` is the window position of the
/// content's (0, 0), that is the canvas origin minus the scroll offset.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mapping {
    pub(crate) origin: Point<Pixels>,
}

impl Mapping {
    pub(crate) fn at(self, x: f64, y: f64) -> Point<Pixels> {
        point(self.origin.x + pxf(x), self.origin.y + pxf(y))
    }

    fn graph_point(self, p: gitaverse_ui_model::graph::Point) -> Point<Pixels> {
        self.at(p.x, p.y)
    }
}

/// The scrollbars' thumbs, as shares of the track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Thumbs {
    /// Horizontal: start and length as shares of the width; `None` when everything fits.
    pub(crate) x: Option<(f32, f32)>,
    /// Vertical: start and length as shares of the height.
    pub(crate) y: Option<(f32, f32)>,
}

/// Paints `plan` into `bounds` (the canvas, in window pixels).
pub(crate) fn paint_frame(
    plan: &FramePlan,
    bounds: Bounds<Pixels>,
    thumbs: Thumbs,
    t: &Theme,
    window: &mut Window,
    _cx: &mut App,
) {
    let vp = plan.viewport;
    let map = Mapping {
        origin: point(bounds.origin.x - pxf(vp.x), bounds.origin.y - pxf(vp.y)),
    };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // The selected lane's band, under everything else, across the visible width.
        if let Some(band) = &plan.lane_band {
            let top = map.at(vp.x, band.top);
            window.paint_quad(fill(
                Bounds::new(top, size(bounds.size.width, pxf(band.height))),
                with_alpha(band.color, crate::plan::LANE_BAND_ALPHA),
            ));
        }
        // The month axis band (TS: the 34 px `.abs` strip with a bottom border).
        let band_top = map.at(vp.x, 0.0);
        window.paint_quad(quad(
            Bounds::new(band_top, size(bounds.size.width, frame::AXIS_HEAD)),
            Corners::default(),
            t.panel,
            gpui::Edges {
                bottom: gm::HAIRLINE,
                ..gpui::Edges::default()
            },
            t.line,
            BorderStyle::Solid,
        ));
        // Month tick lines.
        for tick in &plan.ticks {
            let top = map.at(tick.x, 0.0);
            window.paint_quad(fill(
                Bounds::new(top, size(gm::HAIRLINE, pxf(plan.metrics.height))),
                with_alpha(t.line, 0.6),
            ));
        }
        // Edge glow, then edges (TS: the `glow` paths under the `lines`).
        for e in &plan.edges {
            if e.glow_alpha <= 0.0 {
                continue;
            }
            for (width, share) in [(12.0, 0.15), (8.5, 0.2), (5.0, 0.25)] {
                paint_path(
                    window,
                    map,
                    &e.path,
                    width,
                    with_alpha(e.color, e.glow_alpha * share),
                );
            }
        }
        for e in &plan.edges {
            paint_path(window, map, &e.path, e.width, with_alpha(e.color, e.alpha));
        }
        if let Some(line) = &plan.wip_line {
            paint_capsule_dashes(window, map, line);
        }
        // Stash links and diamonds (TS `.stash-node`: an 11 px square turned 45°).
        for st in &plan.stashes {
            paint_dashed(window, map, &st.link);
            let half = gm::STASH_HALF;
            let c = map.at(st.x + half, st.y + half);
            let r = pxf(half * std::f64::consts::SQRT_2);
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
            let mut border = PathBuilder::stroke(gm::STASH_STROKE)
                .dash_array(&[gm::STASH_DASH.0, gm::STASH_DASH.1]);
            border.add_polygon(&corners, true);
            if let Ok(path) = border.build() {
                window.paint_path(path, with_alpha(t.muted, st.alpha));
            }
        }
        // Star bodies with their glow.
        for s in &plan.stars {
            let d = s.drawn_size();
            let star = Bounds::new(map.at(s.cx - d / 2.0, s.cy - d / 2.0), size(pxf(d), pxf(d)));
            window.paint_drop_shadows(
                star,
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
                window.paint_quad(
                    fill(
                        Bounds::new(map.at(s.cx - r, s.cy - r), size(pxf(2.0 * r), pxf(2.0 * r))),
                        with_alpha(color, s.opacity),
                    )
                    .corner_radii(pxf(r)),
                );
            }
        }
        // Scrollbar thumbs (`::-webkit-scrollbar`: a 4 px `--line2` thumb inset by 3 px).
        let thickness = scrollbar::WIDTH - scrollbar::THUMB_INSET * 2.0;
        if let Some((start, len)) = thumbs.x {
            let track = bounds.size.width - scrollbar::THUMB_INSET * 2.0;
            let origin = point(
                bounds.origin.x + scrollbar::THUMB_INSET + track * start,
                bounds.bottom() - scrollbar::WIDTH + scrollbar::THUMB_INSET,
            );
            window.paint_quad(
                fill(Bounds::new(origin, size(track * len, thickness)), t.line2)
                    .corner_radii(thickness / 2.0),
            );
        }
        if let Some((start, len)) = thumbs.y {
            let track = bounds.size.height - scrollbar::THUMB_INSET * 2.0;
            let origin = point(
                bounds.right() - scrollbar::WIDTH + scrollbar::THUMB_INSET,
                bounds.origin.y + scrollbar::THUMB_INSET + track * start,
            );
            window.paint_quad(
                fill(Bounds::new(origin, size(thickness, track * len)), t.line2)
                    .corner_radii(thickness / 2.0),
            );
        }
    });
}

/// Strokes an edge path.
fn paint_path(window: &mut Window, map: Mapping, path: &[PathCommand], width: f64, color: Hsla) {
    let mut b = PathBuilder::stroke(pxf(width));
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

/// A dashed straight line with butt caps (`stroke-dasharray`).
fn paint_dashed(window: &mut Window, map: Mapping, line: &DashedLine) {
    let mut b =
        PathBuilder::stroke(pxf(line.width)).dash_array(&[pxf(line.dash.0), pxf(line.dash.1)]);
    b.move_to(map.graph_point(line.from));
    b.line_to(map.graph_point(line.to));
    if let Ok(path) = b.build() {
        window.paint_path(path, Hsla::from(line.color));
    }
}

/// A horizontal dashed line with round caps: each dash is a capsule `dash + width` long.
fn paint_capsule_dashes(window: &mut Window, map: Mapping, line: &DashedLine) {
    let (dash, gap) = line.dash;
    let period = dash + gap;
    if period <= 0.0 {
        return;
    }
    let (x0, x1) = (line.from.x.min(line.to.x), line.from.x.max(line.to.x));
    let w = line.width;
    let mut x = x0;
    while x < x1 {
        let end = (x + dash).min(x1);
        let origin = map.at(x - w / 2.0, line.from.y - w / 2.0);
        window.paint_quad(
            fill(
                Bounds::new(origin, size(pxf(end - x + w), pxf(w))),
                Hsla::from(line.color),
            )
            .corner_radii(pxf(w / 2.0)),
        );
        x += period;
    }
}

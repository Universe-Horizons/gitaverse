//! The deep-space window background (`.app` `background-image` in `app.css`, the brand
//! brief's starfield): a 337 × 313 px tile of eight small stars repeated over the window, and
//! three soft nebulae. The dark theme paints both, the light theme only its faint nebulae, the
//! high-contrast theme nothing (their `--star*` and `--neb*` tokens are transparent).
//!
//! GPUI has no radial gradients: a star is a small round dot at half its token's opacity (the
//! mean of the CSS gradient from the colour to transparent), a nebula the blurred shadow of a
//! rounded bar inside its ellipse ([`nebula_glow`]): the token colour at the centre fading to
//! nothing at 70 % of the radii, smoothly. (A stack of concentric ellipses showed visible
//! bands.)

use gpui::{
    App, Bounds, BoxShadow, Corners, IntoElement, ParentElement as _, Pixels, Point, RenderOnce,
    Rgba, Styled, Window, canvas, div, fill, point, px, size,
};

use crate::theme::{Theme, theme};

/// The size of the star tile (`background-size: 337px 313px`).
pub const STAR_TILE: (f32, f32) = (337.0, 313.0);

/// Which star token a star uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarColor {
    /// `--star`.
    Star,
    /// `--star2`.
    Star2,
}

/// One star of the tile: centre and radius in pixels, and its colour token.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Star {
    /// Centre, from the tile's top-left corner.
    pub x: f32,
    /// Centre, from the tile's top-left corner.
    pub y: f32,
    /// Radius (`1px` or `1.5px`).
    pub radius: f32,
    /// Colour token.
    pub color: StarColor,
}

/// The eight stars of the tile, in stylesheet order.
pub const STARS: [Star; 8] = [
    star(23.0, 41.0, 1.0, StarColor::Star),
    star(131.0, 97.0, 1.0, StarColor::Star2),
    star(201.0, 19.0, 1.5, StarColor::Star),
    star(77.0, 173.0, 1.0, StarColor::Star2),
    star(251.0, 211.0, 1.0, StarColor::Star),
    star(167.0, 251.0, 1.0, StarColor::Star2),
    star(311.0, 131.0, 1.5, StarColor::Star2),
    star(41.0, 287.0, 1.0, StarColor::Star),
];

const fn star(x: f32, y: f32, radius: f32, color: StarColor) -> Star {
    Star {
        x,
        y,
        radius,
        color,
    }
}

/// Which nebula token a nebula uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NebulaColor {
    /// `--neb1`.
    Neb1,
    /// `--neb2`.
    Neb2,
    /// `--neb3`.
    Neb3,
}

/// One nebula: radii and centre as shares of the window (`ellipse 60% 45% at 72% 22%`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nebula {
    /// Horizontal radius, share of the width.
    pub rx: f32,
    /// Vertical radius, share of the height.
    pub ry: f32,
    /// Centre, share of the width.
    pub cx: f32,
    /// Centre, share of the height.
    pub cy: f32,
    /// Colour token.
    pub color: NebulaColor,
}

/// The three nebulae, in stylesheet order.
pub const NEBULAE: [Nebula; 3] = [
    Nebula {
        rx: 0.6,
        ry: 0.45,
        cx: 0.72,
        cy: 0.22,
        color: NebulaColor::Neb1,
    },
    Nebula {
        rx: 0.5,
        ry: 0.4,
        cx: 0.18,
        cy: 0.78,
        color: NebulaColor::Neb2,
    },
    Nebula {
        rx: 0.4,
        ry: 0.35,
        cx: 0.48,
        cy: 0.55,
        color: NebulaColor::Neb3,
    },
];

/// The gradient reaches transparent at this share of the radii (`transparent 70%`).
const NEBULA_EXTENT: f32 = 0.7;
/// The blur (Gaussian sigma) of a nebula, as a share of its smaller radius.
const NEBULA_SIGMA: f32 = 0.33;
/// The glow fades to almost nothing this many sigmas outside its bar, at the gradient's end.
const NEBULA_FADE_SIGMAS: f32 = 2.2;

/// How a nebula is painted: a bar (a stadium, `bounds` with `corner` radii) whose shadow,
/// blurred by `sigma`, is `color` at the centre and fades out at the gradient's end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NebulaGlow {
    /// The bar, in the coordinates of the window box the nebula is placed in.
    pub bounds: Bounds<Pixels>,
    /// Its corner radius (half its shorter side).
    pub corner: Pixels,
    /// The shadow's Gaussian sigma (GPUI's blur radius).
    pub sigma: Pixels,
    /// The shadow colour: the token colour, its opacity raised so that the blurred centre
    /// reaches the token's opacity.
    pub color: Rgba,
}

/// The glow of `nebula` in a `width` × `height` box with origin `origin`, for the token colour
/// `color` (`radial-gradient(ellipse rx ry at cx cy, color, transparent 70%)`).
pub fn nebula_glow(
    nebula: &Nebula,
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    color: Rgba,
) -> NebulaGlow {
    // The gradient ends at 70 % of the radii.
    let (rx, ry) = (
        nebula.rx * width * NEBULA_EXTENT,
        nebula.ry * height * NEBULA_EXTENT,
    );
    let sigma = NEBULA_SIGMA * rx.min(ry);
    let fade = NEBULA_FADE_SIGMAS * sigma;
    let (hx, hy) = ((rx - fade).max(0.0), (ry - fade).max(0.0));
    // The blurred bar's centre is `erf(hx / σ√2) · erf(hy / σ√2)` of the shadow's opacity.
    let centre = |h: f32| erf(h / (sigma * std::f32::consts::SQRT_2));
    // An empty box (no window yet) has no glow.
    let reach = if sigma > 0.0 {
        centre(hx) * centre(hy)
    } else {
        0.0
    };
    let alpha = if reach > 0.0 {
        (color.a / reach).min(1.0)
    } else {
        0.0
    };
    let (cx, cy) = (
        f32::from(origin.x) + nebula.cx * width,
        f32::from(origin.y) + nebula.cy * height,
    );
    NebulaGlow {
        bounds: Bounds::new(
            point(px(cx - hx), px(cy - hy)),
            size(px(2.0 * hx), px(2.0 * hy)),
        ),
        corner: px(hx.min(hy)),
        sigma: px(sigma),
        color: Rgba { a: alpha, ..color },
    }
}

/// The error function (Abramowitz and Stegun 7.1.26, absolute error below 1.5e-7).
fn erf(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152_1 + t * 1.061_405_4))));
    sign * (1.0 - poly * (-x * x).exp())
}

/// The colour of a star token in `theme`.
pub fn star_color(color: StarColor, theme: &Theme) -> Rgba {
    match color {
        StarColor::Star => theme.star,
        StarColor::Star2 => theme.star2,
    }
}

/// The colour of a nebula token in `theme`.
pub fn nebula_color(color: NebulaColor, theme: &Theme) -> Rgba {
    match color {
        NebulaColor::Neb1 => theme.neb1,
        NebulaColor::Neb2 => theme.neb2,
        NebulaColor::Neb3 => theme.neb3,
    }
}

/// The stars that fall inside `area` (a window of that size), with their tile repeated from
/// the top-left corner: centre, radius and token.
pub fn stars_in(area: gpui::Size<Pixels>) -> Vec<(Point<Pixels>, f32, StarColor)> {
    let (tile_w, tile_h) = STAR_TILE;
    let width = f32::from(area.width);
    let height = f32::from(area.height);
    let mut stars = Vec::new();
    let mut top = 0.0;
    while top < height {
        let mut left = 0.0;
        while left < width {
            for s in &STARS {
                let (x, y) = (left + s.x, top + s.y);
                if x < width && y < height {
                    stars.push((point(px(x), px(y)), s.radius, s.color));
                }
            }
            left += tile_w;
        }
        top += tile_h;
    }
    stars
}

/// The window background: the `--bg` fill under the starfield. Put it first in the window's
/// root (absolute, full size) so everything paints over it.
#[derive(IntoElement, Debug, Clone, Copy, Default)]
pub struct Starfield;

impl Starfield {
    /// The background.
    pub fn new() -> Self {
        Self
    }
}

impl RenderOnce for Starfield {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = *theme(cx);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(tokens.bg)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| paint(bounds, &tokens, window),
                )
                .size_full(),
            )
    }
}

fn paint(bounds: Bounds<Pixels>, t: &Theme, window: &mut Window) {
    for nebula in &NEBULAE {
        let color = nebula_color(nebula.color, t);
        if color.a > 0.0 {
            paint_nebula(bounds, nebula, color, window);
        }
    }
    for (center, radius, token) in stars_in(bounds.size) {
        let color = star_color(token, t);
        if color.a <= 0.0 {
            continue;
        }
        let r = px(radius);
        let dot = Bounds::new(
            point(
                bounds.origin.x + center.x - r,
                bounds.origin.y + center.y - r,
            ),
            size(r * 2.0, r * 2.0),
        );
        window.paint_quad(
            fill(
                dot,
                Rgba {
                    a: color.a * 0.5,
                    ..color
                },
            )
            .corner_radii(r),
        );
    }
}

fn paint_nebula(bounds: Bounds<Pixels>, nebula: &Nebula, color: Rgba, window: &mut Window) {
    let glow = nebula_glow(
        nebula,
        bounds.origin,
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
        color,
    );
    if glow.color.a <= 0.0 {
        return;
    }
    window.paint_drop_shadows(
        glow.bounds,
        Corners::all(glow.corner),
        &[BoxShadow {
            color: glow.color.into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: glow.sigma,
            spread_radius: px(0.0),
            inset: false,
        }],
    );
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn the_star_tile_repeats_over_the_window() {
        assert_eq!(stars_in(size(px(337.0), px(313.0))).len(), 8);
        assert_eq!(stars_in(size(px(674.0), px(626.0))).len(), 32);
        // A window narrower than the tile shows only the stars inside it.
        assert_eq!(stars_in(size(px(100.0), px(100.0))).len(), 1);
        assert_eq!(stars_in(size(px(0.0), px(0.0))).len(), 0);
        let second_tile = stars_in(size(px(674.0), px(313.0)));
        assert_eq!(second_tile[8].0, point(px(337.0 + 23.0), px(41.0)));
    }

    #[test]
    fn a_nebula_is_a_smooth_glow_that_ends_inside_its_ellipse() {
        let n = NEBULAE[0];
        let color = Rgba {
            r: 0.5,
            g: 0.4,
            b: 1.0,
            a: 0.16,
        };
        let g = nebula_glow(&n, point(px(0.0), px(0.0)), 1440.0, 900.0, color);
        // Centred on `72% 22%`.
        let c = g.bounds.center();
        assert!((f32::from(c.x) - 0.72 * 1440.0).abs() < 0.5);
        assert!((f32::from(c.y) - 0.22 * 900.0).abs() < 0.5);
        // The bar plus the fade stays within 70 % of the radii.
        let fade = NEBULA_FADE_SIGMAS * f32::from(g.sigma);
        let half_w = f32::from(g.bounds.size.width) / 2.0 + fade;
        let half_h = f32::from(g.bounds.size.height) / 2.0 + fade;
        assert!(half_w <= 0.6 * 1440.0 * NEBULA_EXTENT + 0.5);
        assert!(half_h <= 0.45 * 900.0 * NEBULA_EXTENT + 0.5);
        // The blurred centre is as opaque as the token, so the shadow is a little more.
        assert!(g.color.a > color.a && g.color.a <= 1.0);
        assert_eq!(
            g.corner,
            px(f32::from(g.bounds.size.height).min(f32::from(g.bounds.size.width)) / 2.0)
        );
        // An empty window paints nothing.
        let empty = nebula_glow(&n, point(px(0.0), px(0.0)), 0.0, 0.0, color);
        assert_eq!(empty.color.a, 0.0);
        assert!((erf(0.5) - 0.520_499_9).abs() < 1e-5);
        assert!((erf(-1.0) + 0.842_700_8).abs() < 1e-5);
    }

    #[test]
    fn only_the_dark_theme_has_stars_and_high_contrast_has_no_nebulae() {
        assert!(Theme::DARK.has_stars());
        assert!(!Theme::LIGHT.has_stars());
        assert!(!Theme::HIGH_CONTRAST.has_stars());
        assert!(nebula_color(NebulaColor::Neb1, &Theme::LIGHT).a > 0.0);
        assert!(
            NEBULAE
                .iter()
                .all(|n| nebula_color(n.color, &Theme::HIGH_CONTRAST).a == 0.0)
        );
        assert_eq!(
            star_color(StarColor::Star2, &Theme::DARK),
            Theme::DARK.star2
        );
    }
}

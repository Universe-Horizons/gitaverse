//! Token values against `tokens.css` (spot checks of each theme).

use gpui::rgb;

use super::*;

#[test]
fn the_dark_theme_is_the_starfield_of_the_prototype() {
    assert_eq!(Theme::DARK.bg, rgb(0x0004_050b));
    assert_eq!(Theme::DARK.accent, rgb(0x008e_7cff));
    assert!((Theme::DARK.panel.a - 0.74).abs() < f32::EPSILON);
    assert_eq!(Theme::DARK.shadow.blur, 50.0);
}

#[test]
fn light_and_high_contrast_override_the_root_tokens_and_inherit_the_rest() {
    assert_eq!(Theme::LIGHT.accent, rgb(0x005a_45e0));
    assert_eq!(Theme::HIGH_CONTRAST.accent, rgb(0x00ff_d400));
    assert_eq!(Theme::HIGH_CONTRAST.star.a, 0.0);
    // `--oursBg` is defined in the root block only.
    assert_eq!(Theme::LIGHT.ours_bg, Theme::DARK.ours_bg);
    assert_eq!(Theme::HIGH_CONTRAST.shadow.spread, 2.0);
}

#[test]
fn for_kind_picks_the_theme() {
    for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::HighContrast] {
        assert_eq!(Theme::for_kind(kind).kind, kind);
    }
}

/// `color` over an opaque `under` (alpha compositing).
fn over(color: Rgba, under: Rgba) -> Rgba {
    let a = color.a;
    Rgba {
        r: color.r * a + under.r * (1.0 - a),
        g: color.g * a + under.g * (1.0 - a),
        b: color.b * a + under.b * (1.0 - a),
        a: 1.0,
    }
}

/// WCAG 2 relative luminance.
fn luminance(c: Rgba) -> f32 {
    let lin = |v: f32| {
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The chart colours of the composition bar (and "Other", `muted`) stand out from the surface
/// they sit on by at least 3:1 in every theme (WCAG 1.4.11, non-text contrast). "Other" uses
/// `muted`: `faint` is 2.7:1 in the light theme.
#[test]
fn chart_colours_have_three_to_one_contrast_against_the_surface() {
    for t in [Theme::DARK, Theme::LIGHT, Theme::HIGH_CONTRAST] {
        let surface = over(t.surface, over(t.panel, t.bg));
        for (i, c) in t.chart.iter().chain([&t.muted]).enumerate() {
            let ratio = contrast(*c, surface);
            assert!(ratio >= 3.0, "{:?} chart{} is {ratio:.2}:1", t.kind, i + 1);
        }
        assert_eq!(t.token("chart1"), Some(t.chart[0]));
        assert_eq!(t.token("chart6"), Some(t.chart[5]));
        assert_eq!(t.chart_color(7), t.chart[1]);
    }
}

/// Link-style buttons ("Show me" in "What's new") are accent text on a dialog's `raised`
/// background, and the dialog's icon glyphs use `accent`, `add` and `muted` there: each reads
/// at 4.5:1 or more in every theme (WCAG 1.4.3).
#[test]
fn link_buttons_are_readable_on_dialogs() {
    for t in [Theme::DARK, Theme::LIGHT, Theme::HIGH_CONTRAST] {
        let raised = over(t.raised, t.bg);
        for (name, c) in [("accent", t.accent), ("add", t.add), ("muted", t.muted)] {
            let ratio = contrast(c, raised);
            assert!(
                ratio >= 4.5,
                "{:?} {name} on raised is {ratio:.2}:1",
                t.kind
            );
        }
    }
}

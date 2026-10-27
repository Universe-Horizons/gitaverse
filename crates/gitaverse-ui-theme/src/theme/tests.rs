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

//! The fixed palettes and CSS colour strings.

use gpui::rgb;

use super::*;

#[test]
fn lane_colours_are_the_layout_palette_and_wrap_around() {
    assert_eq!(lane_color(0), rgb(0x0056_b4e9));
    assert_eq!(lane_color(11), rgb(0x00c9_d86b));
    assert_eq!(lane_color(12), lane_color(0));
    assert_eq!(MERGED_LANE, rgb(0x007c_8597));
    assert_eq!(AUTHOR_COLORS[6], rgb(0x00f2_b84b));
}

#[test]
fn css_colours_resolve_hex_rgba_transparent_and_tokens() {
    let dark = Theme::DARK;
    assert_eq!(css_color("#56B4E9", &dark), Some(rgb(0x0056_b4e9)));
    assert_eq!(css_color("#fff", &dark), Some(rgb(0x00ff_ffff)));
    assert_eq!(css_color("#000", &dark), Some(rgb(0)));
    let half = css_color("#ff000080", &dark).unwrap_or(TRANSPARENT);
    assert!((half.a - 128.0 / 255.0).abs() < 1e-6);
    assert_eq!(
        css_color("rgba(0, 0, 0, 0.35)", &dark),
        Some(PALETTE_BACKDROP)
    );
    assert_eq!(css_color("rgb(255,255,255)", &dark), Some(WHITE));
    assert_eq!(css_color("transparent", &dark), Some(TRANSPARENT));
    assert_eq!(css_color("var(--warn)", &dark), Some(dark.warn));
    assert_eq!(
        css_color("var(--accentSoft)", &Theme::LIGHT),
        Some(Theme::LIGHT.accent_soft)
    );
    assert_eq!(css_color("var(--str)", &dark), Some(dark.string));
}

#[test]
fn unknown_colour_strings_are_none() {
    let dark = Theme::DARK;
    for bad in [
        "",
        "#12",
        "#gggggg",
        "var(--nope)",
        "red",
        "rgba(1,2)",
        "rgba(1,2,3,7)",
        "rgb(300,0,0)",
    ] {
        assert_eq!(css_color(bad, &dark), None, "{bad}");
    }
}

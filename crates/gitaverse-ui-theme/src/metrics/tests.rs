//! Layout clamps against the CSS `clamp()` and `min()` expressions.

use super::*;

#[test]
fn column_clamps_follow_the_window_between_their_bounds() {
    // clamp(180px, 19vw, 256px)
    assert_eq!(layout::LEFT_PANEL.resolve(px(800.0)), px(180.0));
    assert_eq!(layout::LEFT_PANEL.resolve(px(1200.0)), px(228.0));
    assert_eq!(layout::LEFT_PANEL.resolve(px(2000.0)), px(256.0));
    // clamp(270px, 27vw, 352px)
    assert_eq!(layout::RIGHT_PANEL.resolve(px(900.0)), px(270.0));
    assert_eq!(layout::RIGHT_PANEL.resolve(px(1200.0)), px(324.0));
    assert_eq!(layout::RIGHT_PANEL.resolve(px(1600.0)), px(352.0));
    // clamp(150px, 17vw, 232px)
    assert_eq!(layout::LANE_COLUMN.resolve(px(1000.0)), px(170.0));
}

#[test]
fn min_expressions_cap_toasts_and_the_palette() {
    // min(400px, 90vw)
    assert_eq!(overlay::TOASTS_WIDTH.resolve(px(1280.0)), px(400.0));
    assert_eq!(overlay::TOASTS_WIDTH.resolve(px(300.0)), px(270.0));
    // min(620px, 92vw)
    assert_eq!(overlay::PALETTE_WIDTH.resolve(px(500.0)), px(460.0));
    assert_eq!(overlay::PALETTE_WIDTH.resolve(px(1280.0)), px(620.0));
}

#[test]
fn the_type_scale_is_ordered() {
    let scale = [
        font::MICRO,
        font::PILL,
        font::BADGE,
        font::CAPTION,
        font::LABEL,
        font::SMALL,
        font::CODE,
        font::UI,
        font::BODY,
        font::TITLE,
    ];
    assert!(scale.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(font::BODY, px(13.0));
}

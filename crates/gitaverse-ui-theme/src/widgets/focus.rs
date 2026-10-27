//! The keyboard focus ring (`:focus-visible { outline: 2px solid var(--focus); outline-offset:
//! 1px }`).
//!
//! GPUI has no outline, so the ring is two box shadows: a 1 px band in the window background
//! (the offset) under a 3 px band in the focus colour, painted outside the element. Like CSS
//! `:focus-visible`, it shows only when focus came from the keyboard.

use gpui::{BoxShadow, InteractiveElement, Styled, point, px};

use crate::metrics::focus;
use crate::theme::Theme;

/// The shadows that draw the focus ring around an element.
pub fn focus_ring_shadows(theme: &Theme) -> Vec<BoxShadow> {
    let band = |color: gpui::Rgba, spread: gpui::Pixels| BoxShadow {
        color: color.into(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: spread,
        inset: false,
    };
    // Later shadows paint over earlier ones: the focus band first, the offset band on top.
    vec![
        band(theme.focus, focus::OFFSET + focus::RING),
        band(theme.bg, focus::OFFSET),
    ]
}

/// Adds the focus ring to a focusable element.
pub trait FocusRing: InteractiveElement + Sized {
    /// Shows the focus ring while the element has keyboard focus.
    #[must_use]
    fn focus_ring(self, theme: &Theme) -> Self {
        let shadows = focus_ring_shadows(theme);
        self.focus_visible(move |style| style.shadow(shadows))
    }
}

impl<E: InteractiveElement> FocusRing for E {}

#[cfg(test)]
mod tests {
    use gpui::{Hsla, px};

    use super::*;

    #[test]
    fn the_ring_is_two_pixels_of_focus_one_pixel_off_the_element() {
        let t = Theme::DARK;
        let ring = focus_ring_shadows(&t);
        assert_eq!(ring.len(), 2);
        assert_eq!(ring[0].color, Hsla::from(t.focus));
        assert_eq!(ring[0].spread_radius, px(3.0));
        assert_eq!(ring[1].color, Hsla::from(t.bg));
        assert_eq!(ring[1].spread_radius, px(1.0));
        assert!(ring.iter().all(|s| s.blur_radius == px(0.0) && !s.inset));
        assert_eq!(
            focus_ring_shadows(&Theme::HIGH_CONTRAST)[0].color,
            Hsla::from(Theme::HIGH_CONTRAST.focus)
        );
    }
}

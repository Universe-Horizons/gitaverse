//! Colours that are the same in every theme, and CSS colour strings from the view model.
//!
//! - The lane palette of `electron/repo/layout.ts` (`LANE_COLORS`, `MERGED_COLOR`) and the
//!   author palette (`AUTHOR_COLORS`), which the TS prototype used in all three themes.
//! - The fixed colours `app.css` writes as literals: the dark ink on light fills (`#0d0f13` on
//!   avatars, head pills and warning buttons), the white of danger buttons, the star label ink
//!   and the backdrops of the palette and of dialogs.
//! - [`css_color`]: the view model keeps colours as the CSS strings TS used (`'#56B4E9'`,
//!   `'var(--warn)'`); views resolve them against the active [`Theme`] with this function.

use gpui::Rgba;

use crate::theme::{Theme, rgba8};

/// `#rrggbb` as an opaque colour.
const fn hex(r: u8, g: u8, b: u8) -> Rgba {
    rgba8(r, g, b, 1.0)
}

/// The lane colours of `electron/repo/layout.ts` (`LANE_COLORS`), in order: a lane takes the
/// colour of its index modulo the length ([`lane_color`]).
pub const LANE_COLORS: [Rgba; 12] = [
    hex(0x56, 0xb4, 0xe9),
    hex(0x2b, 0xb5, 0x89),
    hex(0xe8, 0x74, 0x3b),
    hex(0xcc, 0x79, 0xa7),
    hex(0x7f, 0xa7, 0xff),
    hex(0xe6, 0x9f, 0x00),
    hex(0xb9, 0xa6, 0xff),
    hex(0x6f, 0xd3, 0xc1),
    hex(0xf2, 0x9c, 0xb5),
    hex(0xf6, 0xb4, 0x8c),
    hex(0x8f, 0xb8, 0xff),
    hex(0xc9, 0xd8, 0x6b),
];

/// The colour of merged lanes (`MERGED_COLOR`).
pub const MERGED_LANE: Rgba = hex(0x7c, 0x85, 0x97);

/// The author avatar colours of `electron/repo/layout.ts` (`AUTHOR_COLORS`).
pub const AUTHOR_COLORS: [Rgba; 7] = [
    hex(0xb9, 0xa6, 0xff),
    hex(0x6f, 0xd3, 0xc1),
    hex(0xf6, 0xb4, 0x8c),
    hex(0x8f, 0xb8, 0xff),
    hex(0xf2, 0x9c, 0xb5),
    hex(0xc9, 0xd8, 0x6b),
    hex(0xf2, 0xb8, 0x4b),
];

/// The avatar colour of an unknown author (`data/demo.ts` `UNKNOWN_AUTHOR`).
pub const UNKNOWN_AUTHOR: Rgba = hex(0x93, 0x9c, 0xad);

/// The dark ink on light fills: avatar initials, head pills, warning buttons (`#0d0f13`).
pub const INK_DARK: Rgba = hex(0x0d, 0x0f, 0x13);

/// The ink of the labels inside commit stars (`.star`, `#0b0c14`).
pub const STAR_INK: Rgba = hex(0x0b, 0x0c, 0x14);

/// The text of danger buttons (`.btn.danger`, `#fff`).
pub const WHITE: Rgba = hex(0xff, 0xff, 0xff);

/// The dot of a repository tab (`TitleBar.tsx` `TAB_DOT.repo`).
pub const TAB_DOT_REPO: Rgba = hex(0x2b, 0xb5, 0x89);

/// The backdrop behind the command palette (`.palette-backdrop`).
pub const PALETTE_BACKDROP: Rgba = rgba8(0, 0, 0, 0.35);

/// The backdrop behind dialogs (`.modal-backdrop`).
pub const MODAL_BACKDROP: Rgba = rgba8(0, 0, 0, 0.45);

/// Fully transparent (`transparent`).
pub const TRANSPARENT: Rgba = rgba8(0, 0, 0, 0.0);

/// The colour of lane `index` (TS `LANE_COLORS[i % LANE_COLORS.length]`).
pub fn lane_color(index: usize) -> Rgba {
    LANE_COLORS[index % LANE_COLORS.len()]
}

/// Resolves a CSS colour string of the view model against `theme`: `#rgb`, `#rgba`, `#rrggbb`,
/// `#rrggbbaa`, `rgb(r, g, b)`, `rgba(r, g, b, a)`, `transparent` and `var(--token)` (a
/// `tokens.css` property, see [`Theme::token`]). `None` for anything else, so a view can fall
/// back to a token instead of painting a wrong colour.
pub fn css_color(value: &str, theme: &Theme) -> Option<Rgba> {
    let value = value.trim();
    if let Some(name) = value
        .strip_prefix("var(--")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return theme.token(name.trim());
    }
    if value.eq_ignore_ascii_case("transparent") {
        return Some(TRANSPARENT);
    }
    if let Some(digits) = value.strip_prefix('#') {
        return parse_hex(digits);
    }
    let lower = value.to_ascii_lowercase();
    let args = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    parse_rgb_args(args)
}

fn parse_hex(digits: &str) -> Option<Rgba> {
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |i: usize| u8::from_str_radix(digits.get(i..=i)?, 16).ok();
    let byte = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
    let (r, g, b, a) = match digits.len() {
        3 | 4 => {
            let r = nibble(0)? * 17;
            let g = nibble(1)? * 17;
            let b = nibble(2)? * 17;
            let a = if digits.len() == 4 {
                nibble(3)? * 17
            } else {
                255
            };
            (r, g, b, a)
        }
        6 | 8 => {
            let a = if digits.len() == 8 { byte(6)? } else { 255 };
            (byte(0)?, byte(2)?, byte(4)?, a)
        }
        _ => return None,
    };
    Some(rgba8(r, g, b, f32::from(a) / 255.0))
}

fn parse_rgb_args(args: &str) -> Option<Rgba> {
    let parts: Vec<&str> = args.split(',').map(str::trim).collect();
    let channel = |s: &str| s.parse::<u8>().ok();
    match parts.as_slice() {
        [r, g, b] => Some(rgba8(channel(r)?, channel(g)?, channel(b)?, 1.0)),
        [r, g, b, a] => {
            let a = a.parse::<f32>().ok().filter(|a| (0.0..=1.0).contains(a))?;
            Some(rgba8(channel(r)?, channel(g)?, channel(b)?, a))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;

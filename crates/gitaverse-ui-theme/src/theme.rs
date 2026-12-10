//! The design tokens of `apps/desktop/src/styles/tokens.css` (dark, light, high contrast).
//!
//! Generated from the CSS by the wave 6 scaffold: one field per custom property, named after it
//! in snake case (`--accentSoft` is `accent_soft`; `--str`, the string colour of code, is
//! `string`). Light and high contrast inherit `--oursBg` and `--theirsBg` from the root (dark)
//! block, as in CSS. Views read the active theme with [`theme`]; colours are GPUI [`Rgba`].

use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_model::architecture::Tone;
use gpui::{App, Global, Rgba};

/// A CSS colour `rgba(r, g, b, a)`.
pub(crate) const fn rgba8(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// A box shadow (`--shadow`): vertical offset, blur and spread in pixels, and its colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    /// Vertical offset.
    pub offset_y: f32,
    /// Blur radius.
    pub blur: f32,
    /// Spread radius.
    pub spread: f32,
    /// Colour.
    pub color: Rgba,
}

/// The tokens of one theme. The active theme is a GPUI global, set by [`crate::set_theme`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// Which theme this is.
    pub kind: ThemeKind,
    /// `--bg`.
    pub bg: Rgba,
    /// `--core`.
    pub core: Rgba,
    /// `--star`.
    pub star: Rgba,
    /// `--star2`.
    pub star2: Rgba,
    /// `--neb1`.
    pub neb1: Rgba,
    /// `--neb2`.
    pub neb2: Rgba,
    /// `--neb3`.
    pub neb3: Rgba,
    /// `--code`.
    pub code: Rgba,
    /// `--panel`.
    pub panel: Rgba,
    /// `--surface`.
    pub surface: Rgba,
    /// `--raised`.
    pub raised: Rgba,
    /// `--line`.
    pub line: Rgba,
    /// `--line2`.
    pub line2: Rgba,
    /// `--text`.
    pub text: Rgba,
    /// `--muted`.
    pub muted: Rgba,
    /// `--faint`.
    pub faint: Rgba,
    /// `--accent`.
    pub accent: Rgba,
    /// `--ink`.
    pub ink: Rgba,
    /// `--accentSoft`.
    pub accent_soft: Rgba,
    /// `--add`.
    pub add: Rgba,
    /// `--addBg`.
    pub add_bg: Rgba,
    /// `--addHl`.
    pub add_hl: Rgba,
    /// `--del`.
    pub del: Rgba,
    /// `--delBg`.
    pub del_bg: Rgba,
    /// `--delHl`.
    pub del_hl: Rgba,
    /// `--warn`.
    pub warn: Rgba,
    /// `--warnBg`.
    pub warn_bg: Rgba,
    /// `--focus`.
    pub focus: Rgba,
    /// `--kw`.
    pub kw: Rgba,
    /// `--str`.
    pub string: Rgba,
    /// `--oursBg`.
    pub ours_bg: Rgba,
    /// `--theirsBg`.
    pub theirs_bg: Rgba,
    /// `--shadow`.
    pub shadow: Shadow,
    /// `--chart1` to `--chart6` (Rust addition): the categorical colours of the composition
    /// bar above the changed-files tree, each at least 3:1 against `surface` (WCAG 1.4.11);
    /// "Other" uses `muted` (`faint` is under 3:1 in the light theme). Segments are also
    /// separated by gaps and named in the legend, so colour is never the only signal.
    pub chart: [Rgba; 6],
    /// `--archActor` to `--archPipeline` (Rust addition, ADR-0009): one colour per kind of part
    /// of an architecture, in the order of [`Tone::KINDS`] (actor, frontend, service, worker,
    /// queue, cache, database, object storage, external system, pipeline); read them with
    /// [`arch_color`](Self::arch_color). Each has at least 3:1 against `bg`, `panel`, `surface`
    /// and `raised` (WCAG 1.4.11) and under `ink`, the icon on its chip; neighbours in the
    /// legend stay apart under simulated protanopia and deuteranopia, and so does every pair
    /// of the ten (the tests of this module hold the numbers). A kind is never shown by colour
    /// alone: its icon and its word go with it. The Components diagram colours its layers with
    /// these too (`Tone::LAYERS`), not with `chart`: `chart1` is the accent (the selection),
    /// `chart3` equals `add` (NEW) and `chart4` is next to `warn` (CHANGED), so a layer would
    /// read as selected, new or changed.
    pub arch: [Rgba; 10],
}

impl Theme {
    /// `[data-theme='dark']`.
    pub const DARK: Self = Self {
        kind: ThemeKind::Dark,
        bg: rgba8(4, 5, 11, 1.0),
        core: rgba8(255, 255, 255, 1.0),
        star: rgba8(255, 255, 255, 0.75),
        star2: rgba8(190, 200, 255, 0.45),
        neb1: rgba8(142, 124, 255, 0.16),
        neb2: rgba8(86, 180, 233, 0.1),
        neb3: rgba8(204, 121, 167, 0.08),
        code: rgba8(4, 5, 11, 0.82),
        panel: rgba8(12, 14, 26, 0.74),
        surface: rgba8(255, 255, 255, 0.045),
        raised: rgba8(17, 20, 42, 1.0),
        line: rgba8(255, 255, 255, 0.07),
        line2: rgba8(255, 255, 255, 0.14),
        text: rgba8(230, 232, 238, 1.0),
        muted: rgba8(147, 156, 173, 1.0),
        faint: rgba8(94, 103, 120, 1.0),
        accent: rgba8(142, 124, 255, 1.0),
        ink: rgba8(13, 15, 19, 1.0),
        accent_soft: rgba8(142, 124, 255, 0.15),
        add: rgba8(61, 187, 140, 1.0),
        add_bg: rgba8(61, 187, 140, 0.13),
        add_hl: rgba8(61, 187, 140, 0.34),
        del: rgba8(240, 108, 108, 1.0),
        del_bg: rgba8(240, 108, 108, 0.12),
        del_hl: rgba8(240, 108, 108, 0.34),
        warn: rgba8(242, 184, 75, 1.0),
        warn_bg: rgba8(242, 184, 75, 0.13),
        focus: rgba8(180, 169, 255, 1.0),
        kw: rgba8(185, 166, 255, 1.0),
        string: rgba8(143, 211, 182, 1.0),
        ours_bg: rgba8(86, 180, 233, 0.1),
        theirs_bg: rgba8(127, 167, 255, 0.1),
        shadow: Shadow {
            offset_y: 18.0,
            blur: 50.0,
            spread: 0.0,
            color: rgba8(0, 0, 0, 0.5),
        },
        chart: [
            rgba8(142, 124, 255, 1.0),
            rgba8(86, 180, 233, 1.0),
            rgba8(61, 187, 140, 1.0),
            rgba8(242, 160, 75, 1.0),
            rgba8(230, 121, 180, 1.0),
            rgba8(240, 220, 90, 1.0),
        ],
        arch: [
            rgba8(0xFF, 0xAE, 0x93, 1.0),
            rgba8(0xE6, 0x79, 0xB4, 1.0),
            rgba8(0x56, 0xB4, 0xE9, 1.0),
            rgba8(0xCB, 0x5A, 0x01, 1.0),
            rgba8(0xA9, 0x59, 0xD4, 1.0),
            rgba8(0xC6, 0xA0, 0x02, 1.0),
            rgba8(0x01, 0x9A, 0x78, 1.0),
            rgba8(0x48, 0xED, 0xFF, 1.0),
            rgba8(0xE6, 0xE8, 0x4F, 1.0),
            rgba8(0x00, 0x72, 0x9E, 1.0),
        ],
    };

    /// `[data-theme='light']`.
    pub const LIGHT: Self = Self {
        kind: ThemeKind::Light,
        bg: rgba8(244, 245, 248, 1.0),
        core: rgba8(255, 255, 255, 0.9),
        star: rgba8(0, 0, 0, 0.0),
        star2: rgba8(0, 0, 0, 0.0),
        neb1: rgba8(90, 69, 224, 0.06),
        neb2: rgba8(86, 180, 233, 0.05),
        neb3: rgba8(0, 0, 0, 0.0),
        code: rgba8(255, 255, 255, 1.0),
        panel: rgba8(255, 255, 255, 1.0),
        surface: rgba8(238, 240, 244, 1.0),
        raised: rgba8(255, 255, 255, 1.0),
        line: rgba8(226, 229, 235, 1.0),
        line2: rgba8(205, 211, 220, 1.0),
        text: rgba8(21, 25, 32, 1.0),
        muted: rgba8(86, 96, 112, 1.0),
        faint: rgba8(139, 148, 164, 1.0),
        accent: rgba8(90, 69, 224, 1.0),
        ink: rgba8(255, 255, 255, 1.0),
        accent_soft: rgba8(90, 69, 224, 0.1),
        add: rgba8(22, 122, 85, 1.0),
        add_bg: rgba8(22, 122, 85, 0.09),
        add_hl: rgba8(22, 122, 85, 0.24),
        del: rgba8(193, 54, 54, 1.0),
        del_bg: rgba8(193, 54, 54, 0.08),
        del_hl: rgba8(193, 54, 54, 0.22),
        warn: rgba8(154, 98, 0, 1.0),
        warn_bg: rgba8(154, 98, 0, 0.1),
        focus: rgba8(90, 69, 224, 1.0),
        kw: rgba8(90, 69, 224, 1.0),
        string: rgba8(22, 122, 85, 1.0),
        ours_bg: rgba8(86, 180, 233, 0.1),
        theirs_bg: rgba8(127, 167, 255, 0.1),
        shadow: Shadow {
            offset_y: 18.0,
            blur: 50.0,
            spread: 0.0,
            color: rgba8(20, 25, 40, 0.18),
        },
        chart: [
            rgba8(90, 69, 224, 1.0),
            rgba8(0, 114, 178, 1.0),
            rgba8(22, 122, 85, 1.0),
            rgba8(178, 90, 0, 1.0),
            rgba8(180, 50, 120, 1.0),
            rgba8(120, 105, 0, 1.0),
        ],
        arch: [
            rgba8(0xC2, 0x73, 0x6E, 1.0),
            rgba8(0xB4, 0x32, 0x78, 1.0),
            rgba8(0x00, 0x72, 0xB2, 1.0),
            rgba8(0x8B, 0x31, 0x11, 1.0),
            rgba8(0x72, 0x1D, 0x99, 1.0),
            rgba8(0x75, 0x73, 0x13, 1.0),
            rgba8(0x01, 0x5F, 0x4D, 1.0),
            rgba8(0x04, 0x9A, 0x99, 1.0),
            rgba8(0x4C, 0x9D, 0x00, 1.0),
            rgba8(0x00, 0x30, 0xDE, 1.0),
        ],
    };

    /// `[data-theme='hc']`.
    pub const HIGH_CONTRAST: Self = Self {
        kind: ThemeKind::HighContrast,
        bg: rgba8(0, 0, 0, 1.0),
        core: rgba8(255, 255, 255, 1.0),
        star: rgba8(0, 0, 0, 0.0),
        star2: rgba8(0, 0, 0, 0.0),
        neb1: rgba8(0, 0, 0, 0.0),
        neb2: rgba8(0, 0, 0, 0.0),
        neb3: rgba8(0, 0, 0, 0.0),
        code: rgba8(0, 0, 0, 1.0),
        panel: rgba8(0, 0, 0, 1.0),
        surface: rgba8(11, 11, 11, 1.0),
        raised: rgba8(17, 17, 17, 1.0),
        line: rgba8(138, 138, 138, 1.0),
        line2: rgba8(255, 255, 255, 1.0),
        text: rgba8(255, 255, 255, 1.0),
        muted: rgba8(230, 230, 230, 1.0),
        faint: rgba8(189, 189, 189, 1.0),
        accent: rgba8(255, 212, 0, 1.0),
        ink: rgba8(0, 0, 0, 1.0),
        accent_soft: rgba8(255, 212, 0, 0.22),
        add: rgba8(77, 255, 160, 1.0),
        add_bg: rgba8(77, 255, 160, 0.16),
        add_hl: rgba8(77, 255, 160, 0.4),
        del: rgba8(255, 112, 112, 1.0),
        del_bg: rgba8(255, 112, 112, 0.16),
        del_hl: rgba8(255, 112, 112, 0.4),
        warn: rgba8(255, 212, 0, 1.0),
        warn_bg: rgba8(255, 212, 0, 0.16),
        focus: rgba8(255, 212, 0, 1.0),
        kw: rgba8(255, 212, 0, 1.0),
        string: rgba8(77, 255, 160, 1.0),
        ours_bg: rgba8(86, 180, 233, 0.1),
        theirs_bg: rgba8(127, 167, 255, 0.1),
        shadow: Shadow {
            offset_y: 0.0,
            blur: 0.0,
            spread: 2.0,
            color: rgba8(255, 255, 255, 1.0),
        },
        chart: [
            rgba8(255, 212, 0, 1.0),
            rgba8(0, 200, 255, 1.0),
            rgba8(77, 255, 160, 1.0),
            rgba8(255, 140, 200, 1.0),
            rgba8(190, 150, 255, 1.0),
            rgba8(255, 255, 255, 1.0),
        ],
        arch: [
            rgba8(0xFF, 0xC3, 0x92, 1.0),
            rgba8(0xFF, 0x8C, 0xC8, 1.0),
            rgba8(0x00, 0xC8, 0xFF, 1.0),
            rgba8(0xE6, 0x80, 0x3A, 1.0),
            rgba8(0xBC, 0x70, 0xEE, 1.0),
            rgba8(0xC9, 0xC5, 0x04, 1.0),
            rgba8(0x00, 0xB3, 0x84, 1.0),
            rgba8(0x69, 0xFA, 0xFF, 1.0),
            rgba8(0xFC, 0xFF, 0x68, 1.0),
            rgba8(0x00, 0x88, 0xAC, 1.0),
        ],
    };

    /// The tokens of `kind`.
    pub const fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Dark => Self::DARK,
            ThemeKind::Light => Self::LIGHT,
            ThemeKind::HighContrast => Self::HIGH_CONTRAST,
        }
    }

    /// The colour of the `tokens.css` property `--{name}` (`"accentSoft"`, `"str"`, ...); `None`
    /// for an unknown name and for `--shadow`, which is not a colour. The view model's
    /// `var(--...)` strings resolve through it ([`crate::css_color`]).
    pub fn token(&self, name: &str) -> Option<Rgba> {
        let color = match name {
            "bg" => self.bg,
            "core" => self.core,
            "star" => self.star,
            "star2" => self.star2,
            "neb1" => self.neb1,
            "neb2" => self.neb2,
            "neb3" => self.neb3,
            "code" => self.code,
            "panel" => self.panel,
            "surface" => self.surface,
            "raised" => self.raised,
            "line" => self.line,
            "line2" => self.line2,
            "text" => self.text,
            "muted" => self.muted,
            "faint" => self.faint,
            "accent" => self.accent,
            "ink" => self.ink,
            "accentSoft" => self.accent_soft,
            "add" => self.add,
            "addBg" => self.add_bg,
            "addHl" => self.add_hl,
            "del" => self.del,
            "delBg" => self.del_bg,
            "delHl" => self.del_hl,
            "warn" => self.warn,
            "warnBg" => self.warn_bg,
            "focus" => self.focus,
            "kw" => self.kw,
            "str" => self.string,
            "oursBg" => self.ours_bg,
            "theirsBg" => self.theirs_bg,
            "chart1" => self.chart[0],
            "chart2" => self.chart[1],
            "chart3" => self.chart[2],
            "chart4" => self.chart[3],
            "chart5" => self.chart[4],
            "chart6" => self.chart[5],
            "archActor" => self.arch_color(Tone::Actor),
            "archFrontend" => self.arch_color(Tone::Frontend),
            "archService" => self.arch_color(Tone::Service),
            "archWorker" => self.arch_color(Tone::Worker),
            "archQueue" => self.arch_color(Tone::Queue),
            "archCache" => self.arch_color(Tone::Cache),
            "archDatabase" => self.arch_color(Tone::Database),
            "archStorage" => self.arch_color(Tone::Storage),
            "archExternal" => self.arch_color(Tone::External),
            "archPipeline" => self.arch_color(Tone::Pipeline),
            _ => return None,
        };
        Some(color)
    }

    /// The colour of segment `i` of a categorical chart (`chart1` to `chart6`, repeating).
    pub fn chart_color(&self, i: usize) -> Rgba {
        self.chart[i % self.chart.len()]
    }

    /// The colour of the kind `tone` of an architecture's part ([`arch`](Self::arch)); `muted`
    /// for [`Tone::Neutral`], a part of none of the ten kinds.
    pub fn arch_color(&self, tone: Tone) -> Rgba {
        Tone::KINDS
            .iter()
            .position(|k| *k == tone)
            .and_then(|i| self.arch.get(i))
            .copied()
            .unwrap_or(self.muted)
    }

    /// The stripes of the hatch on the card of a removed part: `del` at 20 % (40 % in the high
    /// contrast theme), weak enough for the card's `muted` text to keep 4.5:1 where a letter
    /// crosses a stripe.
    pub fn arch_removed_hatch(&self) -> Rgba {
        let a = match self.kind {
            ThemeKind::HighContrast => 0.4,
            ThemeKind::Dark | ThemeKind::Light => 0.2,
        };
        Rgba { a, ..self.del }
    }

    /// Whether the starfield (stars and nebulae) is painted: the dark theme only; light keeps
    /// faint nebulae, high contrast neither (their `--star*` and `--neb*` are transparent).
    pub fn has_stars(&self) -> bool {
        self.star.a > 0.0 || self.star2.a > 0.0
    }

    /// The `box-shadow` of `--shadow` as GPUI shadows (raised surfaces: menus, dialogs, toasts).
    pub fn shadow(&self) -> Vec<gpui::BoxShadow> {
        vec![gpui::BoxShadow {
            color: self.shadow.color.into(),
            offset: gpui::point(gpui::px(0.0), gpui::px(self.shadow.offset_y)),
            blur_radius: gpui::px(self.shadow.blur),
            spread_radius: gpui::px(self.shadow.spread),
            inset: false,
        }]
    }
}

impl Global for Theme {}

/// The active theme; the dark theme before [`crate::init`] ran.
pub fn theme(cx: &App) -> &Theme {
    cx.try_global::<Theme>().unwrap_or(&Theme::DARK)
}

pub(crate) mod kit;

#[cfg(test)]
mod tests;

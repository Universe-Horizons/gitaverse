//! Themes as data (F-136, F-139, F-140): built-in light, dark and high-contrast palettes,
//! custom theme files (JSONC, CSS-variable colours) and the choice between them, including OS
//! sync. Port of `settings/themes.ts`.

use std::collections::BTreeMap;

use gitaverse_kernel::{Message, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{invalid, is_js_space, is_lower_alnum, js_len, js_prefix, js_trim, matches_id};
use crate::jsonc::parse_jsonc;
use crate::zod::{self, Check, Issue};

/// A built-in theme id; also the `base` palette a custom theme extends (TS `BuiltinThemeId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltinThemeId {
    /// `light`.
    Light,
    /// `dark`.
    Dark,
    /// `high-contrast`.
    HighContrast,
}

impl BuiltinThemeId {
    /// The TS id (`light`, `dark`, `high-contrast`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::HighContrast => "high-contrast",
        }
    }

    /// The built-in theme named `id`.
    pub fn parse(id: &str) -> Option<Self> {
        BUILTIN_THEME_IDS.into_iter().find(|b| b.as_str() == id)
    }
}

/// Built-in theme ids, in display order (TS `builtinThemeIds`).
pub const BUILTIN_THEME_IDS: [BuiltinThemeId; 3] = [
    BuiltinThemeId::Light,
    BuiltinThemeId::Dark,
    BuiltinThemeId::HighContrast,
];

/// Maximum custom themes.
pub const MAX_CUSTOM_THEMES: usize = 200;
/// Maximum colours per theme.
pub const MAX_THEME_COLOURS: usize = 500;

fn is_theme_id_rest(b: u8) -> bool {
    is_lower_alnum(b) || matches!(b, b'.' | b'_' | b'-')
}

/// True for a valid theme id (TS `themeIdSchema`): lowercase letters, digits, `.`, `_` and
/// `-`, starting with a letter or digit, at most 64 characters.
pub fn is_valid_theme_id(id: &str) -> bool {
    matches_id(id, is_lower_alnum, is_theme_id_rest, 63)
}

/// The `themeIdSchema` check of an untyped value.
pub(crate) fn theme_id(v: &Value) -> Check<&str> {
    let s = zod::string(v)?;
    if is_valid_theme_id(s) {
        Ok(s)
    } else {
        Err(Issue::new("invalid theme id"))
    }
}

fn is_hex_colour(v: &str) -> bool {
    v.strip_prefix('#').is_some_and(|hex| {
        matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// `^(?:rgb|rgba|hsl|hsla)\(\s*[-+0-9.%\s,/deg]+\)$` (case-insensitive).
fn is_function_colour(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    let Some(open) = lower.find('(') else {
        return false;
    };
    if !matches!(lower.get(..open), Some("rgb" | "rgba" | "hsl" | "hsla")) {
        return false;
    }
    let Some(inner) = lower.get(open + 1..).and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    !inner.is_empty()
        && inner.chars().all(|c| {
            c.is_ascii_digit()
                || matches!(c, '-' | '+' | '.' | '%' | ',' | '/' | 'd' | 'e' | 'g')
                || is_js_space(c)
        })
}

/// True for a colour value that is safe to emit into a CSS custom property: hex, `rgb()`,
/// `rgba()`, `hsl()`, `hsla()` with numeric arguments only, or `transparent` /
/// `currentColor`. Everything else (`url(...)`, `;`, braces, comments, `var()`) is rejected so
/// a theme file cannot inject CSS.
pub fn is_safe_colour(value: &str) -> bool {
    let v = js_trim(value);
    if js_len(v) > 64 {
        return false;
    }
    is_hex_colour(v)
        || is_function_colour(v)
        || matches!(v.to_lowercase().as_str(), "transparent" | "currentcolor")
}

fn is_colour_name_rest(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
}

/// `^--[a-z][a-z0-9-]{0,63}$`.
fn is_colour_name(name: &str) -> bool {
    name.strip_prefix("--")
        .is_some_and(|rest| matches_id(rest, |b| b.is_ascii_lowercase(), is_colour_name_rest, 63))
}

/// A custom theme file or stored record (TS `customThemeSchema`, `CustomTheme`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomTheme {
    /// Theme id (see [`is_valid_theme_id`]).
    pub id: String,
    /// Display name (1 to 100 characters).
    pub name: String,
    /// The built-in palette the colours extend.
    pub base: BuiltinThemeId,
    /// CSS variables (`--ga-bg`) and their colours.
    pub colors: BTreeMap<String, String>,
}

impl CustomTheme {
    /// Checks an untyped value against the theme schema (TS `customThemeSchema.safeParse`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.theme`) with the first problem (`path message`) as
    /// `reason`.
    pub fn from_value(value: &Value) -> Result<Self> {
        Self::check(value).map_err(|issue| theme_error(&issue))
    }

    pub(crate) fn check(value: &Value) -> Check<Self> {
        let map = zod::object(value)?;
        let id = theme_id(zod::required(map, "id")?).map_err(|e| e.at("id"))?;
        let name =
            zod::string_len(zod::required(map, "name")?, 1, 100).map_err(|e| e.at("name"))?;
        let base = zod::one_of(
            zod::required(map, "base")?,
            &["light", "dark", "high-contrast"],
        )
        .map_err(|e| e.at("base"))?;
        let colours_value = zod::required(map, "colors")?;
        let colours_map = zod::object(colours_value).map_err(|e| e.at("colors"))?;
        let mut colors = BTreeMap::new();
        for (k, v) in colours_map {
            if !is_colour_name(k) {
                return Err(Issue::new("invalid colour variable name")
                    .at(k.clone())
                    .at("colors"));
            }
            let s = zod::string(v).map_err(|e| e.at(k.clone()).at("colors"))?;
            if !is_safe_colour(s) {
                return Err(Issue::new("unsupported colour value")
                    .at(k.clone())
                    .at("colors"));
            }
            colors.insert(k.clone(), s.to_owned());
        }
        if colors.len() > MAX_THEME_COLOURS {
            return Err(Issue::new("too many colours").at("colors"));
        }
        zod::strict(map, &["id", "name", "base", "colors"])?;
        Ok(Self {
            id: id.to_owned(),
            name: name.to_owned(),
            base: BuiltinThemeId::parse(base).unwrap_or(BuiltinThemeId::Dark),
            colors,
        })
    }
}

fn theme_error(issue: &Issue) -> gitaverse_kernel::AppError {
    let reason = format!("{} {}", issue.path.join("."), issue.message);
    invalid(
        Message::new("error.settings.theme", "The theme is not valid: {reason}")
            .with_param("reason", js_prefix(js_trim(&reason), 200)),
    )
}

/// A theme with every variable resolved (TS `ResolvedTheme`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTheme {
    /// Theme id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The built-in palette it extends (itself for a built-in).
    pub base: BuiltinThemeId,
    /// Whether it is a built-in theme.
    pub builtin: bool,
    /// Every CSS variable and its colour.
    pub colors: BTreeMap<String, String>,
}

type Palette = [(&'static str, &'static str); 13];

const LIGHT: Palette = [
    ("--ga-bg", "#ffffff"),
    ("--ga-bg-subtle", "#f5f6f8"),
    ("--ga-fg", "#1f2328"),
    ("--ga-fg-muted", "#59636e"),
    ("--ga-border", "#d1d9e0"),
    ("--ga-accent", "#0969da"),
    ("--ga-accent-fg", "#ffffff"),
    ("--ga-added", "#1a7f37"),
    ("--ga-removed", "#cf222e"),
    ("--ga-modified", "#9a6700"),
    ("--ga-conflict", "#bc4c00"),
    ("--ga-selection", "#ddf4ff"),
    ("--ga-focus", "#0969da"),
];

const DARK: Palette = [
    ("--ga-bg", "#0d1117"),
    ("--ga-bg-subtle", "#161b22"),
    ("--ga-fg", "#e6edf3"),
    ("--ga-fg-muted", "#8d96a0"),
    ("--ga-border", "#30363d"),
    ("--ga-accent", "#4493f8"),
    ("--ga-accent-fg", "#0d1117"),
    ("--ga-added", "#3fb950"),
    ("--ga-removed", "#f85149"),
    ("--ga-modified", "#d29922"),
    ("--ga-conflict", "#db6d28"),
    ("--ga-selection", "#1f3a5f"),
    ("--ga-focus", "#4493f8"),
];

const HIGH_CONTRAST: Palette = [
    ("--ga-bg", "#000000"),
    ("--ga-bg-subtle", "#0a0a0a"),
    ("--ga-fg", "#ffffff"),
    ("--ga-fg-muted", "#d0d0d0"),
    ("--ga-border", "#ffffff"),
    ("--ga-accent", "#71b7ff"),
    ("--ga-accent-fg", "#000000"),
    ("--ga-added", "#26ff6a"),
    ("--ga-removed", "#ff6a69"),
    ("--ga-modified", "#f0b72f"),
    ("--ga-conflict", "#ffa657"),
    ("--ga-selection", "#00305f"),
    ("--ga-focus", "#ffd33d"),
];

fn palette(id: BuiltinThemeId) -> BTreeMap<String, String> {
    let p = match id {
        BuiltinThemeId::Light => &LIGHT,
        BuiltinThemeId::Dark => &DARK,
        BuiltinThemeId::HighContrast => &HIGH_CONTRAST,
    };
    p.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// True when `id` names a built-in theme.
pub fn is_builtin_theme_id(id: &str) -> bool {
    BuiltinThemeId::parse(id).is_some()
}

/// A built-in theme with its full palette.
pub fn builtin_theme(id: BuiltinThemeId) -> ResolvedTheme {
    let name = match id {
        BuiltinThemeId::Light => "Light",
        BuiltinThemeId::Dark => "Dark",
        BuiltinThemeId::HighContrast => "High contrast",
    };
    ResolvedTheme {
        id: id.as_str().to_owned(),
        name: name.to_owned(),
        base: id,
        builtin: true,
        colors: palette(id),
    }
}

/// Parses and validates a theme file (JSONC). A custom theme may not reuse a built-in id.
///
/// # Errors
///
/// `ParseError` for malformed JSONC, `InvalidArgument` for an invalid theme
/// (`error.settings.theme`) or a built-in id (`error.settings.theme-reserved`).
pub fn parse_theme_file(text: &str) -> Result<CustomTheme> {
    let json = parse_jsonc(text, "theme")?;
    let theme = CustomTheme::from_value(&json)?;
    if is_builtin_theme_id(&theme.id) {
        return Err(reserved_theme(&theme.id));
    }
    Ok(theme)
}

pub(crate) fn reserved_theme(id: &str) -> gitaverse_kernel::AppError {
    invalid(
        Message::new(
            "error.settings.theme-reserved",
            "The theme id \"{id}\" is reserved.",
        )
        .with_param("id", id),
    )
}

/// Resolves a theme id against the custom themes. An unknown id (for instance a removed custom
/// theme) falls back to the built-in `fallback` (TS default `dark`).
pub fn resolve_theme(id: &str, customs: &[CustomTheme], fallback: BuiltinThemeId) -> ResolvedTheme {
    if let Some(b) = BuiltinThemeId::parse(id) {
        return builtin_theme(b);
    }
    let Some(custom) = customs.iter().find(|t| t.id == id) else {
        return builtin_theme(fallback);
    };
    let mut colors = palette(custom.base);
    colors.extend(custom.colors.iter().map(|(k, v)| (k.clone(), v.clone())));
    ResolvedTheme {
        id: custom.id.clone(),
        name: custom.name.clone(),
        base: custom.base,
        builtin: false,
        colors,
    }
}

/// The OS colour scheme as reported by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemColourScheme {
    /// `light`.
    Light,
    /// `dark`.
    Dark,
}

/// Theme-related settings, as the settings service returns them (TS `ThemeChoice`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeChoice {
    /// `ui.theme`.
    pub theme: String,
    /// `ui.themeSync`.
    pub theme_sync: bool,
    /// `ui.themeLight`.
    pub theme_light: String,
    /// `ui.themeDark`.
    pub theme_dark: String,
}

/// The theme id to use: with sync on, the light or dark theme matching the OS scheme.
pub fn choose_theme_id(choice: &ThemeChoice, system: SystemColourScheme) -> &str {
    if !choice.theme_sync {
        return &choice.theme;
    }
    match system {
        SystemColourScheme::Dark => &choice.theme_dark,
        SystemColourScheme::Light => &choice.theme_light,
    }
}

#[cfg(test)]
#[path = "themes_tests.rs"]
mod tests;

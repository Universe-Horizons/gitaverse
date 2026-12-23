//! Icons, avatars, status badges and path labels (TS `components/Icon.tsx`).
//!
//! TS drew icons with the Material Symbols Rounded font (5.4 MB, by ligature name). The port
//! embeds only the glyphs the app uses, as SVG files under `assets/icons` (Material Symbols is
//! Apache-2.0): each glyph of `material-symbols` 0.48.1, the version the prototype bundles,
//! at its default axes (weight 400, grade 0, optical size 24), outlined (`FILL 0`) and filled
//! (`FILL 1`, `<name>-fill.svg`), in the font's 960-unit em box (`viewBox="0 -960 960 960"`)
//! so an icon of size N fills the same N × N box as the TS glyph at `font-size: N`.
//!
//! Imagination's drawing tools (Rust addition) have glyphs the font does not: the pencil, ink
//! pen, marker, airbrush, eraser and paint bucket (`brush_*.svg`, `paint_bucket.svg`) and the
//! hand, zoom and rotate navigation tools (`nav_*.svg`) are drawn
//! for Gitaverse in the same em box and style, one filled path each with strokes about as heavy
//! as the font's weight 400 (`assets/icons/draw_tools.py` draws them). So are four kinds of the
//! Architecture view (`kind_*.svg`, the owner's decision D4 of 2026-12-17): a browser window
//! for a frontend, a sun for a worker, a cylinder for a database and a bucket for object
//! storage, drawn from the shapes of the approved mock. A worktree (`worktree.svg`: two folders,
//! one behind the other) and the padlock of a locked one (`lock.svg`) are drawn the same way.
//!
//! [`Icon`] paints the embedded SVG directly (`svg().data(..)`), so it needs no asset source.
//! [`Assets`] serves the same files under [`IconName::path`] for GPUI Kit widgets that take
//! an icon path, and forwards every other path to an optional fallback (GPUI Kit's own icons).

use std::borrow::Cow;

use gpui::{
    App, AssetSource, HighlightStyle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Rgba, SharedString, StatefulInteractiveElement, Styled, StyledText, Svg, Window,
    div, prelude::FluentBuilder, svg,
};

use crate::fonts;
use crate::metrics::{self, control, font, line_height, radius};
use crate::palette;
use crate::theme::{Theme, theme};

/// The directory [`Assets`] serves the icons from.
pub const ICON_DIR: &str = "icons/gitaverse/";

macro_rules! icon_names {
    ($($variant:ident => $name:literal,)*) => {
        /// A Material Symbols Rounded glyph the app uses, named after its ligature (TS
        /// `<Icon name="call_merge">` is [`IconName::CallMerge`]).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum IconName {
            $(
                #[doc = concat!("`", $name, "`.")]
                $variant,
            )*
        }

        impl IconName {
            /// Every icon, in name order.
            pub const ALL: &'static [IconName] = &[$(IconName::$variant,)*];

            /// The Material Symbols name (the TS ligature text).
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(IconName::$variant => $name,)*
                }
            }

            /// The icon for a Material Symbols name, as the view model stores it (toast icons,
            /// palette sections); `None` for a name the app does not embed.
            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(IconName::$variant),)*
                    _ => None,
                }
            }

            /// The asset path [`Assets`] serves the icon under, outlined or filled.
            pub const fn path(self, fill: bool) -> &'static str {
                match (self, fill) {
                    $(
                        (IconName::$variant, false) => concat!("icons/gitaverse/", $name, ".svg"),
                        (IconName::$variant, true) => concat!("icons/gitaverse/", $name, "-fill.svg"),
                    )*
                }
            }

            /// The SVG document, outlined or filled.
            pub const fn svg(self, fill: bool) -> &'static [u8] {
                match (self, fill) {
                    $(
                        (IconName::$variant, false) =>
                            include_bytes!(concat!("../assets/icons/", $name, ".svg")),
                        (IconName::$variant, true) =>
                            include_bytes!(concat!("../assets/icons/", $name, "-fill.svg")),
                    )*
                }
            }
        }
    };
}

icon_names! {
    AccountTree => "account_tree",
    Add => "add",
    AddBox => "add_box",
    AltRoute => "alt_route",
    ArrowForward => "arrow_forward",
    AutoAwesome => "auto_awesome",
    Block => "block",
    Bolt => "bolt",
    BrushAirbrush => "brush_airbrush",
    BrushEraser => "brush_eraser",
    BrushInk => "brush_ink",
    BrushMarker => "brush_marker",
    BrushPencil => "brush_pencil",
    CallMerge => "call_merge",
    Cancel => "cancel",
    Check => "check",
    CheckCircle => "check_circle",
    ChevronLeft => "chevron_left",
    ChevronRight => "chevron_right",
    Close => "close",
    Cloud => "cloud",
    CloudDone => "cloud_done",
    Construction => "construction",
    ContentCopy => "content_copy",
    Contrast => "contrast",
    Delete => "delete",
    Description => "description",
    DesktopWindows => "desktop_windows",
    Difference => "difference",
    Download => "download",
    DragIndicator => "drag_indicator",
    Edit => "edit",
    Error => "error",
    ExpandMore => "expand_more",
    FastForward => "fast_forward",
    FiberManualRecord => "fiber_manual_record",
    FilterCenterFocus => "filter_center_focus",
    FilterList => "filter_list",
    Fingerprint => "fingerprint",
    Folder => "folder",
    FolderOpen => "folder_open",
    ForkRight => "fork_right",
    History => "history",
    HourglassTop => "hourglass_top",
    Info => "info",
    Inventory2 => "inventory_2",
    Key => "key",
    KindDatabase => "kind_database",
    KindFrontend => "kind_frontend",
    KindStorage => "kind_storage",
    KindWorker => "kind_worker",
    Lock => "lock",
    MoreHoriz => "more_horiz",
    MyLocation => "my_location",
    NavPan => "nav_pan",
    NavRotate => "nav_rotate",
    NavZoom => "nav_zoom",
    North => "north",
    OpenInNew => "open_in_new",
    PaintBucket => "paint_bucket",
    PanelBottom => "panel_bottom",
    PanelLeft => "panel_left",
    PanelRight => "panel_right",
    Person => "person",
    PriorityHigh => "priority_high",
    RadioButtonChecked => "radio_button_checked",
    RadioButtonUnchecked => "radio_button_unchecked",
    Redo => "redo",
    Remove => "remove",
    Reorder => "reorder",
    RestartAlt => "restart_alt",
    RestorePage => "restore_page",
    Search => "search",
    Sell => "sell",
    South => "south",
    Star => "star",
    StarOutline => "star_outline",
    Sync => "sync",
    Terminal => "terminal",
    Tune => "tune",
    Unarchive => "unarchive",
    Undo => "undo",
    Verified => "verified",
    Visibility => "visibility",
    VisibilityOff => "visibility_off",
    Warning => "warning",
    Widgets => "widgets",
    Worktree => "worktree",
}

impl IconName {
    /// The icon and fill state of an asset path ([`IconName::path`]).
    pub fn from_path(path: &str) -> Option<(Self, bool)> {
        let file = path.strip_prefix(ICON_DIR)?.strip_suffix(".svg")?;
        match file.strip_suffix("-fill") {
            Some(name) => Self::from_name(name).map(|icon| (icon, true)),
            None => Self::from_name(file).map(|icon| (icon, false)),
        }
    }
}

impl gpui_component::IconNamed for IconName {
    fn path(self) -> SharedString {
        SharedString::new_static(IconName::path(self, false))
    }
}

/// A Material Symbols glyph (TS `Icon`): decorative, hidden from assistive technology like the
/// TS `aria-hidden` span; the control around it carries the accessible name.
#[derive(IntoElement, Debug, Clone)]
pub struct Icon {
    name: IconName,
    size: Pixels,
    color: Option<Hsla>,
    fill: bool,
}

impl Icon {
    /// The icon at the default size (16 px) in the theme's text colour.
    pub fn new(name: IconName) -> Self {
        Self {
            name,
            size: metrics::icon::DEFAULT,
            color: None,
            fill: false,
        }
    }

    /// The edge length (TS `size`).
    #[must_use]
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// The colour (TS `color`); the theme's text colour when unset (TS `currentColor`).
    #[must_use]
    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// The filled variant (TS `fill`: `font-variation-settings: 'FILL' 1`).
    #[must_use]
    pub fn fill(mut self, fill: bool) -> Self {
        self.fill = fill;
        self
    }
}

impl Icon {
    /// The SVG element, in `default` unless a colour was set.
    pub(crate) fn into_svg(self, default: Hsla) -> Svg {
        svg()
            .data(self.name.svg(self.fill))
            .size(self.size)
            .flex_none()
            .text_color(self.color.unwrap_or(default))
    }
}

impl RenderOnce for Icon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = theme(cx).text.into();
        self.into_svg(text)
    }
}

/// The icon assets: [`IconName::path`] paths are served from the embedded SVGs, every other
/// path from the fallback. `gitaverse-desktop` installs it with
/// `application().with_assets(Assets::new().with_fallback(..))`, the fallback being GPUI Kit's
/// icon assets.
#[derive(Default)]
pub struct Assets {
    fallback: Option<Box<dyn AssetSource>>,
}

impl Assets {
    /// The icons alone.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forwards paths that are not Gitaverse icons to `fallback`.
    #[must_use]
    pub fn with_fallback(mut self, fallback: impl AssetSource) -> Self {
        self.fallback = Some(Box::new(fallback));
        self
    }
}

impl std::fmt::Debug for Assets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Assets")
            .field("fallback", &self.fallback.is_some())
            .finish()
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some((icon, fill)) = IconName::from_path(path) {
            return Ok(Some(Cow::Borrowed(icon.svg(fill))));
        }
        match &self.fallback {
            Some(fallback) => fallback.load(path),
            None => Ok(None),
        }
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut paths: Vec<SharedString> = IconName::ALL
            .iter()
            .flat_map(|icon| [icon.path(false), icon.path(true)])
            .filter(|p| p.starts_with(path))
            .map(SharedString::new_static)
            .collect();
        if let Some(fallback) = &self.fallback {
            paths.extend(fallback.list(path)?);
        }
        Ok(paths)
    }
}

/// A small round avatar with initials (TS `Avatar`). With a title it is an image with that
/// accessible name and a tooltip (TS `title`).
#[derive(IntoElement, Debug, Clone)]
pub struct Avatar {
    id: Option<SharedString>,
    initials: SharedString,
    color: Rgba,
    size: Pixels,
    font_size: Pixels,
    title: Option<SharedString>,
    ring: bool,
}

impl Avatar {
    /// An avatar of 22 px with 8 px initials.
    pub fn new(initials: impl Into<SharedString>, color: Rgba) -> Self {
        Self {
            id: None,
            initials: initials.into(),
            color,
            size: control::AVATAR,
            font_size: control::AVATAR_FONT,
            title: None,
            ring: false,
        }
    }

    /// The element id of an avatar with a title (default `avatar-<initials>`); set it when one
    /// list shows the same initials twice.
    #[must_use]
    pub fn id(mut self, id: impl Into<SharedString>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// The diameter (TS `size`).
    #[must_use]
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// The initials size (TS `fontSize`).
    #[must_use]
    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = size;
        self
    }

    /// The name shown on hover and read by screen readers (TS `title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// A 2 px ring in the panel colour, for stacked avatars (TS `ring`).
    #[must_use]
    pub fn ring(mut self, ring: bool) -> Self {
        self.ring = ring;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = theme(cx);
        let body = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(self.size)
            .rounded_full()
            .bg(self.color)
            .text_color(palette::INK_DARK)
            .font_family(fonts::MONO)
            .font_weight(font::SEMIBOLD)
            .text_size(self.font_size)
            .when(self.ring, |d| {
                d.border(control::AVATAR_RING).border_color(tokens.panel)
            })
            .child(self.initials.clone());
        match self.title {
            Some(title) => body
                .id(self
                    .id
                    .unwrap_or_else(|| format!("avatar-{}", self.initials).into()))
                .role(gpui::Role::Image)
                .aria_label(title.clone())
                .tooltip(crate::widgets::tooltip(title))
                .into_any_element(),
            None => body.into_any_element(),
        }
    }
}

/// The background and text colours of a status badge letter (TS `BADGES`); the surface and
/// muted colours for any other letter.
pub fn badge_colors(status: &str, theme: &Theme) -> (Rgba, Rgba) {
    match status {
        "A" => (theme.add_bg, theme.add),
        "M" => (theme.warn_bg, theme.warn),
        "D" | "C" | "!" => (theme.del_bg, theme.del),
        "R" => (theme.accent_soft, theme.accent),
        _ => (theme.surface, theme.muted),
    }
}

/// The name of a status badge letter (TS `STATUS_NAMES`).
pub fn status_name(status: &str) -> Option<&'static str> {
    match status {
        "A" => Some("Added"),
        "M" => Some("Modified"),
        "D" => Some("Deleted"),
        "R" => Some("Renamed"),
        "C" | "!" => Some("Conflicted"),
        _ => None,
    }
}

/// A file status badge: `A`, `M`, `D`, `R`, `C` or `!` (conflict) (TS `StatusBadge`). Its
/// accessible name and tooltip are the status name (TS `title`).
#[derive(IntoElement, Debug, Clone)]
pub struct StatusBadge {
    id: SharedString,
    status: SharedString,
}

impl StatusBadge {
    /// The badge for a status letter; `id` makes its element id unique in a list (the path).
    pub fn new(id: impl Into<SharedString>, status: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            status: status.into(),
        }
    }

    /// The badge of a file status.
    pub fn for_status(id: impl Into<SharedString>, status: gitaverse_ui_model::FileStatus) -> Self {
        Self::new(id, status.letter().to_string())
    }
}

impl RenderOnce for StatusBadge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (bg, fg) = badge_colors(&self.status, theme(cx));
        let name = status_name(&self.status);
        div()
            .id(SharedString::from(format!("badge-{}", self.id)))
            .flex_none()
            .w(control::BADGE_WIDTH)
            .line_height(line_height::BADGE)
            .rounded(radius::XS)
            .bg(bg)
            .text_color(fg)
            .font_family(fonts::MONO)
            .font_weight(font::SEMIBOLD)
            .text_size(font::BADGE)
            .text_center()
            .when_some(name, |d, name| {
                d.role(gpui::Role::Image)
                    .aria_label(name)
                    .tooltip(crate::widgets::tooltip(name))
            })
            .child(self.status)
    }
}

/// The directory part of `path` with its trailing slash (`"src/model/"`) and the file name
/// (TS `PathLabel` split).
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    }
}

/// `dir/` in faint text followed by the file name (TS `PathLabel`), as one text run so it
/// truncates with an ellipsis like `.file-name`.
pub fn path_label(path: impl Into<SharedString>, theme: &Theme) -> StyledText {
    let path = path.into();
    let dir = split_path(&path).0.len();
    let faint = HighlightStyle {
        color: Some(theme.faint.into()),
        ..HighlightStyle::default()
    };
    let highlights = if dir > 0 {
        vec![(0..dir, faint)]
    } else {
        Vec::new()
    };
    StyledText::new(path).with_highlights(highlights)
}

#[cfg(test)]
mod tests;

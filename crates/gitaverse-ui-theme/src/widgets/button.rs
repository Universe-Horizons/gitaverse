//! Buttons (`.btn` and its variants), icon buttons (`.icon-btn`) and toggle chips
//! (`.chip-btn`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, Rgba, Role, SharedString, StatefulInteractiveElement,
    Styled, Toggled, Window, div, prelude::FluentBuilder as _,
};

use crate::icon::{Icon, IconName};
use crate::metrics::{self, control, font, radius, space};
use crate::palette;
use crate::theme::{Theme, theme};
use crate::widgets::focus::FocusRing as _;
use crate::widgets::tooltip::tooltip;

/// A click handler shared by the widgets (GPUI `on_click`).
pub type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The look of a [`Button`] (`.btn`, `.btn.ghost`, `.btn.primary`, `.btn.danger`, `.btn.warn`,
/// `.btn.disabled`, and the Rust addition [`ButtonVariant::Link`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// Outlined on the surface colour.
    #[default]
    Default,
    /// Outlined, transparent.
    Ghost,
    /// Accent fill, ink text, semibold.
    Primary,
    /// Red fill, white text.
    Danger,
    /// Amber fill, dark text.
    Warn,
    /// Accent text with no fill or border, semibold, the soft accent on hover; its small side
    /// padding ([`control::LINK_PADDING`]) is cancelled by a negative margin, so its text lines
    /// up with the text around it (a link-style action inside text, such as a note's button in
    /// "What's new").
    Link,
}

/// The size of a [`Button`] (`.btn.sm`, `.btn`, `.btn.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonSize {
    /// 22 px high, 11.5 px text.
    Small,
    /// 28 px high, 12 px text.
    #[default]
    Default,
    /// 32 px high, 12.5 px text.
    Medium,
}

impl ButtonSize {
    /// Height, side padding, corner radius and font size.
    pub fn metrics(self) -> (Pixels, Pixels, Pixels, Pixels) {
        match self {
            Self::Small => (
                control::BUTTON_SM_HEIGHT,
                control::BUTTON_SM_PADDING,
                radius::SM,
                font::SMALL,
            ),
            Self::Default => (
                control::BUTTON_HEIGHT,
                control::BUTTON_PADDING,
                radius::CONTROL,
                font::CODE,
            ),
            Self::Medium => (
                control::BUTTON_MD_HEIGHT,
                control::BUTTON_MD_PADDING,
                radius::FIELD,
                font::UI,
            ),
        }
    }
}

/// The fill, text and border colours of a button variant; a disabled button is `.btn.disabled`
/// whatever its variant.
pub(crate) fn button_colors(
    variant: ButtonVariant,
    disabled: bool,
    t: &Theme,
) -> (Rgba, Rgba, Option<Rgba>) {
    if disabled {
        return (t.surface, t.faint, None);
    }
    match variant {
        ButtonVariant::Default => (t.surface, t.text, Some(t.line2)),
        ButtonVariant::Ghost => (palette::TRANSPARENT, t.text, Some(t.line2)),
        ButtonVariant::Primary => (t.accent, t.ink, None),
        ButtonVariant::Danger => (t.del, palette::WHITE, None),
        ButtonVariant::Warn => (t.warn, palette::INK_DARK, None),
        ButtonVariant::Link => (palette::TRANSPARENT, t.accent, None),
    }
}

/// A text button with an optional leading icon (`.btn`): a tab stop, activated by click, Enter
/// or Space, with the role `button`, its label (or [`Button::aria_label`]) as accessible name,
/// an optional tooltip (TS `title`) and keyboard shortcut.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    variant: ButtonVariant,
    size: ButtonSize,
    disabled: bool,
    title: Option<SharedString>,
    aria_label: Option<SharedString>,
    shortcut: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
}

impl Button {
    /// A default button.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            variant: ButtonVariant::Default,
            size: ButtonSize::Default,
            disabled: false,
            title: None,
            aria_label: None,
            shortcut: None,
            focus: None,
            on_click: None,
        }
    }

    /// The look.
    #[must_use]
    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// `.btn.primary`.
    #[must_use]
    pub fn primary(self) -> Self {
        self.variant(ButtonVariant::Primary)
    }

    /// `.btn.ghost`.
    #[must_use]
    pub fn ghost(self) -> Self {
        self.variant(ButtonVariant::Ghost)
    }

    /// A link-style button ([`ButtonVariant::Link`]).
    #[must_use]
    pub fn link(self) -> Self {
        self.variant(ButtonVariant::Link)
    }

    /// `.btn.danger`.
    #[must_use]
    pub fn danger(self) -> Self {
        self.variant(ButtonVariant::Danger)
    }

    /// `.btn.warn`.
    #[must_use]
    pub fn warn(self) -> Self {
        self.variant(ButtonVariant::Warn)
    }

    /// The size.
    #[must_use]
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// `.btn.sm`.
    #[must_use]
    pub fn small(self) -> Self {
        self.size(ButtonSize::Small)
    }

    /// `.btn.md`.
    #[must_use]
    pub fn medium(self) -> Self {
        self.size(ButtonSize::Medium)
    }

    /// A leading icon.
    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// `.btn.disabled`: faint, not clickable and not a tab stop (GPUI 0.3.9 has no accessible
    /// disabled state, so screen readers announce it as a plain button).
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The hover tooltip (TS `title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The accessible name when it differs from the label (TS `aria-label`).
    #[must_use]
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// The shortcut announced by screen readers (`aria-keyshortcuts`, e.g. `Control+Enter`).
    #[must_use]
    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// Uses `handle` as its focus handle instead of an anonymous tab stop, so the owner can tell
    /// when it is focused (and focus it). The handle should be a tab stop (`tab_index(0)`,
    /// `tab_stop(true)`) to stay in the Tab order. Role, name and Enter, Space or click are
    /// unchanged.
    #[must_use]
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// The click handler (also run by Enter and Space while focused).
    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let (height, padding, corner, text_size) = self.size.metrics();
        let (bg, fg, border) = button_colors(self.variant, self.disabled, &t);
        let strong = !self.disabled
            && matches!(
                self.variant,
                ButtonVariant::Primary
                    | ButtonVariant::Danger
                    | ButtonVariant::Warn
                    | ButtonVariant::Link
            );
        let link = self.variant == ButtonVariant::Link && !self.disabled;
        let padding = if link { control::LINK_PADDING } else { padding };
        let name = self.aria_label.unwrap_or_else(|| self.label.clone());
        let debug = format!("button-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(name)
            .when_some(self.shortcut, StatefulInteractiveElement::aria_keyshortcuts)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(control::BUTTON_GAP)
            .h(height)
            .px(padding)
            // A link may be long: it ends in an ellipsis where its row has no more room.
            .when(link, |d| {
                d.mx(-control::LINK_PADDING)
                    .flex_initial()
                    .min_w_0()
                    .max_w_full()
            })
            .rounded(corner)
            .bg(bg)
            .text_color(fg)
            .text_size(text_size)
            .whitespace_nowrap()
            .when(strong, |d| d.font_weight(font::SEMIBOLD))
            .when_some(border, |d, border| {
                d.border_1()
                    .border_color(border)
                    .when(!self.disabled, |d| d.hover(|s| s.border_color(t.muted)))
            })
            .when(link, |d| d.hover(|s| s.bg(t.accent_soft)))
            .when_some(self.icon, |d, icon| {
                d.child(Icon::new(icon).size(metrics::icon::BUTTON).color(fg))
            })
            .map(|d| {
                if link {
                    d.child(div().min_w_0().truncate().child(self.label))
                } else {
                    d.child(self.label)
                }
            })
            .when(!self.disabled, |d| {
                let d = match &self.focus {
                    Some(handle) => d.track_focus(handle),
                    None => d.tab_index(0),
                };
                d.focus_ring(&t)
                    .cursor_pointer()
                    .when_some(self.on_click, |d, handler| {
                        d.on_click(move |event, window, cx| handler(event, window, cx))
                    })
            })
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
    }
}

/// An icon-only button (`.icon-btn`): faint, the text colour on a surface fill on hover. Its
/// accessible name is required (TS `aria-label`); a tooltip shows only with
/// [`IconButton::title`], as the TS `title` attribute.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    title: Option<SharedString>,
    size: Pixels,
    fill: bool,
    color: Option<Hsla>,
    hover_color: Option<Hsla>,
    selected: Option<bool>,
    shortcut: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    /// An icon button of 15 px.
    pub fn new(id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            title: None,
            size: metrics::icon::BUTTON,
            fill: false,
            color: None,
            hover_color: None,
            selected: None,
            shortcut: None,
            on_click: None,
        }
    }

    /// The tooltip (TS `title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The glyph size (TS `style.fontSize`).
    #[must_use]
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// The filled form of the glyph.
    #[must_use]
    pub fn fill(mut self, fill: bool) -> Self {
        self.fill = fill;
        self
    }

    /// The resting colour (default `--faint`).
    #[must_use]
    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// The hover colour (default `--text`; `.icon-btn.stage` uses `--add`, `.discard` `--del`).
    #[must_use]
    pub fn hover_color(mut self, color: impl Into<Hsla>) -> Self {
        self.hover_color = Some(color.into());
        self
    }

    /// A toggle state, announced as pressed or not (`aria-pressed`).
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// The shortcut announced by screen readers.
    #[must_use]
    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// The click handler (also run by Enter and Space while focused).
    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let rest: Hsla = self.color.unwrap_or_else(|| t.faint.into());
        let hover: Hsla = self.hover_color.unwrap_or_else(|| t.text.into());
        let group = SharedString::from(format!("icon-btn-{}", self.id));
        let debug = format!("icon-button-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .group(group.clone())
            .role(Role::Button)
            .aria_label(self.label)
            .when_some(self.selected, |d, on| {
                d.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .when_some(self.shortcut, StatefulInteractiveElement::aria_keyshortcuts)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .p(control::ICON_BUTTON_PADDING)
            .rounded(radius::XS)
            .cursor_pointer()
            .hover(|s| s.bg(t.surface))
            .tab_index(0)
            .focus_ring(&t)
            .child(
                Icon::new(self.icon)
                    .size(self.size)
                    .fill(self.fill)
                    .color(rest)
                    .into_svg_with_group_hover(group, hover),
            )
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
    }
}

/// A toggle chip (`.chip-btn`, `.chip-btn.on`): an outlined button with an optional icon that
/// shows the accent tint while on and is announced as a toggle (`aria-pressed`).
#[derive(IntoElement)]
pub struct ChipButton {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    show_label: bool,
    on: bool,
    disabled: bool,
    title: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl ChipButton {
    /// A chip, off.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            show_label: true,
            on: false,
            disabled: false,
            title: None,
            on_click: None,
        }
    }

    /// A leading icon.
    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Whether the label is drawn. A chip without it needs an icon; the label stays its
    /// accessible name.
    #[must_use]
    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    /// The toggle state.
    #[must_use]
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    /// Disabled, as [`Button::disabled`]: faint, not clickable and not a tab stop; its tooltip
    /// still says why (GPUI 0.3.9 has no accessible disabled state).
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The tooltip (TS `title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The click handler.
    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ChipButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let debug = format!("chip-{}", self.id);
        let fg = if self.disabled { t.faint } else { t.text };
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .aria_toggled(if self.on {
                Toggled::True
            } else {
                Toggled::False
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX6)
            .h(control::SEARCH_HEIGHT)
            .px(space::PX10)
            .rounded(radius::CONTROL)
            .border_1()
            .border_color(t.line)
            .bg(if self.on {
                t.accent_soft
            } else {
                palette::TRANSPARENT
            })
            .text_color(fg)
            .text_size(font::CODE)
            .whitespace_nowrap()
            .when_some(self.icon, |d, icon| d.child(Icon::new(icon).color(fg)))
            .when(self.show_label, |d| d.child(self.label))
            .when(!self.disabled, |d| {
                d.cursor_pointer()
                    .tab_index(0)
                    .focus_ring(&t)
                    .when_some(self.on_click, |d, handler| {
                        d.on_click(move |event, window, cx| handler(event, window, cx))
                    })
            })
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
    }
}

impl Icon {
    /// The icon as an SVG element that switches to `hover` while the group `group` is hovered
    /// (`.icon-btn:hover { color: var(--text) }`).
    pub(crate) fn into_svg_with_group_hover(self, group: SharedString, hover: Hsla) -> AnyElement {
        self.into_svg(hover)
            .group_hover(group, move |s| s.text_color(hover))
            .into_any_element()
    }
}

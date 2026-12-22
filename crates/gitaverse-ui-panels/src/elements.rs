//! Elements only these panels use (rust-coding-standards.md §15.1: a widget used by one view
//! crate stays in it): the toolbar button (`.tb-btn`), the status bar's link button
//! (`.link-btn`), a button that looks disabled but still answers clicks (the banner's
//! Continue, TS `aria-disabled`), and the virtual list the long lists use.

use std::collections::HashMap;
use std::rc::Rc;

use gitaverse_ui_theme::metrics::{self, control, font, radius, space};
use gitaverse_ui_theme::widgets::{ButtonSize, ClickHandler, FocusRing as _, tooltip};
use gitaverse_ui_theme::{Icon, IconName, fonts, theme};
use gpui::{
    App, ClickEvent, ElementId, FocusHandle, InteractiveElement as _, IntoElement, ListAlignment,
    ListState, ParentElement as _, Pixels, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, div,
    prelude::FluentBuilder as _, px,
};

/// How a [`ToolButton`] is drawn and whether it answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Plain,
    /// `.tb-btn.off`: faint, still clickable.
    Off,
    Warn,
    Disabled,
}

/// A toolbar button (`.tb-btn`, TS `ToolButton`): an 18 px glyph, the label (hidden in narrow
/// windows, `.nh`), an optional count in the accent colour, faint when there is nothing to do
/// (`.tb-btn.off`, still clickable as in TS). A button that switches a view on and off (Rust
/// addition: Architecture) has a selected state ([`on`](Self::on)).
#[derive(IntoElement)]
pub(crate) struct ToolButton {
    id: SharedString,
    icon: IconName,
    label: SharedString,
    title: SharedString,
    tone: Tone,
    /// `Some` for a toggle button: whether it is selected.
    on: Option<bool>,
    /// `Some` for a panel's button, which has no words: whether the panel is open.
    open: Option<bool>,
    /// The window has to be this wide for the words, besides being wider than a narrow one.
    words_from: Pixels,
    count: String,
    split: bool,
    shortcut: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl ToolButton {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        icon: IconName,
        label: impl Into<SharedString>,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            title: title.into(),
            tone: Tone::Plain,
            on: None,
            open: None,
            words_from: Pixels::ZERO,
            count: String::new(),
            split: false,
            shortcut: None,
            on_click: None,
        }
    }

    /// `.tb-btn.off`.
    pub(crate) fn off(mut self, off: bool) -> Self {
        if off {
            self.tone = Tone::Off;
        }
        self
    }

    /// Drawn in the warning colour on its soft background (a folder tab's "Initialize git").
    pub(crate) fn warn(mut self) -> Self {
        self.tone = Tone::Warn;
        self
    }

    /// A toggle button, selected when `on`: the `accent_soft` background, and pressed for
    /// screen readers (ui-spec.md section 2).
    pub(crate) fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    /// The button of a panel around the graph (Rust addition): its icon alone, filled while the
    /// panel is `open`, and announced as expanded or not.
    pub(crate) fn panel(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    /// Faint, not clickable and not a tab stop; the tooltip says why (GPUI 0.3.9 has no
    /// accessible disabled state).
    pub(crate) fn disabled(mut self) -> Self {
        self.tone = Tone::Disabled;
        self
    }

    /// The words show in a window of `width` or more only: for an icon everybody knows, which
    /// makes room for the others first.
    pub(crate) fn words_from(mut self, width: Pixels) -> Self {
        self.words_from = width;
        self
    }

    /// The count (`.tb-count`), hidden when empty.
    pub(crate) fn count(mut self, count: String) -> Self {
        self.count = count;
        self
    }

    /// The first half of a split button (`.split-btn .tb-btn:first-child`).
    pub(crate) fn split(mut self) -> Self {
        self.split = true;
        self
    }

    /// The shortcut announced by screen readers.
    pub(crate) fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ToolButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let width = window.viewport_size().width;
        let wide = width > metrics::layout::NARROW_WINDOW && width >= self.words_from;
        let fg = match self.tone {
            Tone::Plain => t.text,
            Tone::Off | Tone::Disabled => t.faint,
            Tone::Warn => t.warn,
        };
        let selected = self.on == Some(true);
        let open = self.open == Some(true);
        let words = wide && self.open.is_none();
        let debug = format!("tool-{}", self.id);
        // Tests see the selected state through a selector of its own on the glyph.
        let debug_on = format!("tool-{}-on", self.id);
        let glyph = Icon::new(self.icon)
            .size(metrics::icon::TOOLBAR)
            .fill(open)
            .color(fg);
        div()
            .id(ElementId::Name(self.id))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .when_some(self.on, |d, on| {
                d.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .when_some(self.open, gpui::StatefulInteractiveElement::aria_expanded)
            .when_some(
                self.shortcut,
                gpui::StatefulInteractiveElement::aria_keyshortcuts,
            )
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX6)
            .h(control::TOOLBAR_BUTTON_HEIGHT)
            .px(control::TOOLBAR_BUTTON_PADDING)
            .map(|d| {
                if self.split {
                    d.rounded_l(radius::CONTROL).pr(space::PX6)
                } else {
                    d.rounded(radius::CONTROL)
                }
            })
            .text_color(fg)
            .when(self.tone == Tone::Warn, |d| d.bg(t.warn_bg))
            .when(selected, |d| d.bg(t.accent_soft))
            .text_size(font::UI)
            .when(self.tone != Tone::Disabled, |d| {
                d.cursor_pointer()
                    .when(!selected, |d| d.hover(|s| s.bg(t.surface)))
                    .tab_index(0)
                    .focus_ring(&t)
                    .when_some(self.on_click, |d, handler| {
                        d.on_click(move |e, w, cx| handler(e, w, cx))
                    })
            })
            .map(|d| {
                if selected || open {
                    d.child(div().debug_selector(move || debug_on).child(glyph))
                } else {
                    d.child(glyph)
                }
            })
            .when(words, |d| d.child(self.label))
            .when(!self.count.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(fonts::MONO)
                        .font_weight(font::SEMIBOLD)
                        .text_size(font::CAPTION)
                        .text_color(t.accent)
                        .child(self.count),
                )
            })
            .tooltip(tooltip(self.title))
    }
}

/// A text link with an optional glyph (`.link-btn`): muted, 11.5 px, no padding.
#[derive(IntoElement)]
pub(crate) struct LinkButton {
    id: SharedString,
    label: SharedString,
    icon: Option<IconName>,
    mono: bool,
    title: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl LinkButton {
    pub(crate) fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            mono: false,
            title: None,
            on_click: None,
        }
    }

    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The label in the mono family (TS `font: 500 11px var(--mono)`).
    pub(crate) fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    pub(crate) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for LinkButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let debug = format!("link-{}", self.id);
        div()
            .id(ElementId::Name(self.id))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX4)
            .text_color(t.muted)
            .map(|d| {
                if self.mono {
                    d.font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::LABEL)
                } else {
                    d.text_size(font::SMALL)
                }
            })
            .cursor_pointer()
            .hover(|s| s.text_color(t.text))
            .tab_index(0)
            .focus_ring(&t)
            .when_some(self.icon, |d, icon| {
                d.child(Icon::new(icon).size(metrics::icon::SMALL).color(t.muted))
            })
            .child(self.label)
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |e, w, cx| handler(e, w, cx))
            })
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
    }
}

/// A medium button that shows `.btn.md.disabled` while `disabled`, but stays a tab stop and
/// keeps its click handler (TS `aria-disabled` on a live button: the banner's Continue explains
/// why it cannot continue). Enabled, it is `.btn.md.primary`. GPUI 0.3.9 has no accessible
/// disabled state, so the reason is the accessible description.
#[derive(IntoElement)]
pub(crate) struct SoftDisabledButton {
    id: SharedString,
    label: SharedString,
    disabled: bool,
    title: SharedString,
    on_click: Option<ClickHandler>,
}

impl SoftDisabledButton {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        disabled: bool,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            disabled,
            title: title.into(),
            on_click: None,
        }
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for SoftDisabledButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let (height, padding, corner, size) = ButtonSize::Medium.metrics();
        let (bg, fg) = if self.disabled {
            (t.surface, t.faint)
        } else {
            (t.accent, t.ink)
        };
        let state = if self.disabled { "disabled" } else { "enabled" };
        let debug = format!("button-{}-{state}", self.id);
        div()
            .id(ElementId::Name(self.id))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .when(self.disabled, |d| d.aria_description(self.title.clone()))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(height)
            .px(padding)
            .rounded(corner)
            .bg(bg)
            .text_color(fg)
            .text_size(size)
            .when(!self.disabled, |d| d.font_weight(font::SEMIBOLD))
            .whitespace_nowrap()
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(&t)
            .child(self.label)
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |e, w, cx| handler(e, w, cx))
            })
            .tooltip(tooltip(self.title))
    }
}

/// A medium ghost button whose text has a token colour other than `--text` (the banner's
/// Abort in `--del`; TS `className="btn md ghost" style={{ color: 'var(--del)' }}`).
#[derive(IntoElement)]
pub(crate) struct GhostButton {
    id: SharedString,
    label: SharedString,
    color: gpui::Rgba,
    size: ButtonSize,
    on_click: Option<ClickHandler>,
}

impl GhostButton {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        color: gpui::Rgba,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            color,
            size: ButtonSize::Medium,
            on_click: None,
        }
    }

    /// The size (medium by default).
    pub(crate) fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for GhostButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let (height, padding, corner, size) = self.size.metrics();
        let debug = format!("button-{}", self.id);
        div()
            .id(ElementId::Name(self.id))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(height)
            .px(padding)
            .rounded(corner)
            .border_1()
            .border_color(t.line2)
            .hover(|s| s.border_color(t.muted))
            .text_color(self.color)
            .text_size(size)
            .whitespace_nowrap()
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(&t)
            .child(self.label)
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |e, w, cx| handler(e, w, cx))
            })
    }
}

/// A paragraph whose runs switch to the mono family or another colour and still wrap as one
/// text (TS inline `<span className="mono">` inside a sentence). Each part is its text,
/// whether it is mono, and its colour; size and line height come from the parent.
pub(crate) fn mixed_text(parts: &[(&str, bool, gpui::Rgba)]) -> gpui::StyledText {
    let mut text = String::new();
    let mut runs = Vec::with_capacity(parts.len());
    for &(part, mono, color) in parts {
        text.push_str(part);
        runs.push(gpui::TextRun {
            len: part.len(),
            font: gpui::font(if mono { fonts::MONO } else { fonts::SANS }),
            color: color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    gpui::StyledText::new(text).with_runs(runs)
}

/// How far a virtual list renders beyond its visible area.
const OVERDRAW: Pixels = px(200.0);

/// The items of a virtualised list (GPUI `list`: only the visible rows are built), its state
/// and the focus handles of its focusable items.
///
/// [`VirtualRows::set`] takes the new items on every render and re-measures only when they
/// changed, keeping the scroll position when their number and keys did not change. Each
/// focusable item has a focus handle kept under its key, so focus survives a re-layout (a
/// section collapsing, a file being staged), and GPUI keeps rendering the focused item when it
/// scrolls out of view. [`VirtualRows::move_focus`] moves focus to the previous or next
/// focusable item and scrolls it into view (the arrow keys of a tree or list).
pub(crate) struct VirtualRows<T> {
    state: ListState,
    items: Rc<Vec<T>>,
    keys: Vec<Option<String>>,
    focus: Rc<Vec<Option<FocusHandle>>>,
    handles: HashMap<String, FocusHandle>,
}

impl<T: PartialEq> VirtualRows<T> {
    pub(crate) fn new() -> Self {
        Self {
            state: ListState::new(0, ListAlignment::Top, OVERDRAW),
            items: Rc::new(Vec::new()),
            keys: Vec::new(),
            focus: Rc::new(Vec::new()),
            handles: HashMap::new(),
        }
    }

    /// Replaces the items; `key` names each focusable item (`None`: not focusable).
    pub(crate) fn set(&mut self, items: Vec<T>, key: impl Fn(&T) -> Option<String>, cx: &mut App) {
        if *self.items == items {
            return;
        }
        let keys: Vec<Option<String>> = items.iter().map(key).collect();
        let mut handles = HashMap::with_capacity(keys.len());
        let focus: Vec<Option<FocusHandle>> = keys
            .iter()
            .map(|k| {
                k.as_ref().map(|k| {
                    let handle = self
                        .handles
                        .get(k)
                        .cloned()
                        .unwrap_or_else(|| cx.focus_handle().tab_stop(true).tab_index(0));
                    handles.insert(k.clone(), handle.clone());
                    handle
                })
            })
            .collect();
        if keys == self.keys {
            self.state.remeasure();
        } else {
            self.state.reset(items.len());
            self.state
                .splice_focusable(0..items.len(), focus.iter().cloned());
        }
        self.items = Rc::new(items);
        self.keys = keys;
        self.focus = Rc::new(focus);
        self.handles = handles;
    }

    /// The items, for the list's render closure.
    pub(crate) fn items(&self) -> Rc<Vec<T>> {
        Rc::clone(&self.items)
    }

    /// The focus handles by index, for the list's render closure.
    pub(crate) fn focus_handles(&self) -> Rc<Vec<Option<FocusHandle>>> {
        Rc::clone(&self.focus)
    }

    /// The list state, for `gpui::list`.
    pub(crate) fn state(&self) -> ListState {
        self.state.clone()
    }

    /// Moves focus from the focused item to the next (or previous) focusable one and scrolls
    /// it into view; false when no item of this list has focus or there is none further.
    pub(crate) fn move_focus(&self, down: bool, window: &mut Window, cx: &mut App) -> bool {
        let Some(current) = self
            .focus
            .iter()
            .position(|h| h.as_ref().is_some_and(|h| h.is_focused(window)))
        else {
            return false;
        };
        let target = if down {
            (current + 1..self.focus.len()).find(|&i| self.focus[i].is_some())
        } else {
            (0..current).rev().find(|&i| self.focus[i].is_some())
        };
        let Some((index, handle)) =
            target.and_then(|i| self.focus[i].as_ref().map(|h| (i, h.clone())))
        else {
            return false;
        };
        handle.focus(window, cx);
        self.state.scroll_to_reveal_item(index);
        true
    }
}

/// Makes `element` focusable through `handle` (a virtual list item), or a plain tab stop
/// without one.
pub(crate) fn focusable_item(
    element: gpui::Stateful<gpui::Div>,
    handle: Option<&FocusHandle>,
) -> gpui::Stateful<gpui::Div> {
    match handle {
        Some(h) => element.track_focus(h),
        None => element.tab_index(0),
    }
}

/// Up and Down: the key that moves through a virtual list, if `event` is one.
pub(crate) fn arrow(event: &gpui::KeyDownEvent) -> Option<bool> {
    match event.keystroke.key.as_str() {
        "down" if !event.keystroke.modifiers.modified() => Some(true),
        "up" if !event.keystroke.modifiers.modified() => Some(false),
        _ => None,
    }
}

//! The chips of the diff and merge headers (`.chip-btn` as `DiffView.tsx` and `MergeTool.tsx`
//! use it): plain action chips (History, Meld, Take …), the whitespace toggle in the mono
//! face, and labels that hide on narrow windows (`.nh`).
//!
//! `gitaverse_ui_theme::widgets::ChipButton` is always a toggle in the sans face; these
//! variants are used by this crate only, so they stay here (rust-coding-standards.md §15.1).

use std::rc::Rc;

use gitaverse_ui_theme::metrics::{control, font, radius, space};
use gitaverse_ui_theme::widgets::{ClickHandler, FocusRing as _, tooltip};
use gitaverse_ui_theme::{Icon, IconName, fonts, palette, theme};
use gpui::{
    App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, Window,
    div, prelude::FluentBuilder as _,
};

/// An outlined header chip (`.chip-btn`): a tab stop activated by click, Enter or Space.
#[derive(IntoElement)]
pub(crate) struct Chip {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    pressed: Option<bool>,
    mono: bool,
    show_label: bool,
    title: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Chip {
    /// A plain chip labelled `label` (its accessible name, also while the label is hidden).
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            pressed: None,
            mono: false,
            show_label: true,
            title: None,
            on_click: None,
        }
    }

    /// A toggle (TS `aria-pressed`), on the accent tint while pressed.
    pub(crate) fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = Some(pressed);
        self
    }

    /// A leading icon (15 px, as TS).
    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The label in `500 11.5px var(--mono)` with 9 px sides (the whitespace chip).
    pub(crate) fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// Whether the label is drawn (`.nh` hides it on narrow windows; the icon stays).
    pub(crate) fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    /// The tooltip (TS `title`).
    pub(crate) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The click handler.
    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let on = self.pressed.unwrap_or(false);
        let debug = format!("chip-{}", self.id);
        // TS `padding: '0 9px'` on the History, Meld and whitespace chips.
        let compact = self.icon.is_some() || self.mono;
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .when_some(self.pressed, |d, on| {
                d.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX6)
            .h(control::SEARCH_HEIGHT)
            .px(if compact { space::PX9 } else { space::PX10 })
            .rounded(radius::CONTROL)
            .border_1()
            .border_color(t.line)
            .bg(if on {
                t.accent_soft
            } else {
                palette::TRANSPARENT
            })
            .text_color(t.text)
            .text_size(font::CODE)
            .when(self.mono, |d| {
                d.font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::SMALL)
            })
            .whitespace_nowrap()
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(&t)
            .when_some(self.icon, |d, icon| {
                d.child(
                    Icon::new(icon)
                        .size(gitaverse_ui_theme::metrics::icon::BUTTON)
                        .color(t.text),
                )
            })
            .when(self.show_label, |d| d.child(self.label))
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
    }
}

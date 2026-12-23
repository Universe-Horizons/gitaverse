//! Segmented toggles (`.seg`, `.seg-btn`, `.seg-btn.on`) and tabs (`.tab`, `.tab.active`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Toggled, Window,
    div, prelude::FluentBuilder as _,
};

use crate::icon::{Icon, IconName};
use crate::metrics::{control, font, icon as icon_size, radius, space};
use crate::palette;
use crate::theme::theme;
use crate::widgets::button::ClickHandler;
use crate::widgets::focus::FocusRing as _;
use crate::widgets::tooltip::tooltip;

/// A segmented group (`.seg`): a row of [`SegButton`]s on a rounded surface, announced as a
/// group with a name (TS `role="group" aria-label`).
#[derive(IntoElement)]
pub struct Seg {
    id: ElementId,
    label: SharedString,
    title: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl Seg {
    /// An empty group named `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            title: None,
            children: Vec::new(),
        }
    }

    /// The tooltip (TS `title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
}

impl ParentElement for Seg {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Seg {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(self.label)
            .flex()
            .flex_none()
            .items_center()
            .gap(control::SEG_PADDING)
            .p(control::SEG_PADDING)
            .rounded(radius::CONTROL)
            .bg(t.surface)
            .border_1()
            .border_color(t.line)
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
            .children(self.children)
    }
}

/// One option of a [`Seg`] (`.seg-btn`): the raised fill and text colour while on, announced
/// as a toggle (`aria-pressed`).
#[derive(IntoElement)]
pub struct SegButton {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    on: Option<bool>,
    title: Option<SharedString>,
    aria_label: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl SegButton {
    /// An option labelled `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            on: None,
            title: None,
            aria_label: None,
            on_click: None,
        }
    }

    /// Whether this option is the selected one (TS `seg-btn on` and `aria-pressed`). A button
    /// without a state (the zoom reset) is a plain button.
    #[must_use]
    pub fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    /// Draws `icon` in place of the label where there is no room for words; the label stays the
    /// accessible name.
    #[must_use]
    pub fn icon(mut self, icon: Option<IconName>) -> Self {
        self.icon = icon;
        self
    }

    /// The tooltip (TS `title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The accessible name when it differs from the label.
    #[must_use]
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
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

impl RenderOnce for SegButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let on = self.on.unwrap_or(false);
        let debug = format!("seg-{}", self.id);
        let name = self.aria_label.unwrap_or_else(|| self.label.clone());
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(name)
            .when_some(self.on, |d, on| {
                d.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(control::SEG_BUTTON_HEIGHT)
            .px(if self.icon.is_some() {
                control::SEG_ICON_PADDING
            } else {
                control::SEG_BUTTON_PADDING
            })
            .rounded(radius::SM)
            .bg(if on { t.raised } else { palette::TRANSPARENT })
            .text_color(if on { t.text } else { t.muted })
            .text_size(font::SMALL)
            .whitespace_nowrap()
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(&t)
            .map(|d| match self.icon {
                Some(icon) => d.child(Icon::new(icon).size(icon_size::BUTTON).color(if on {
                    t.text
                } else {
                    t.muted
                })),
                None => d.child(self.label),
            })
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.title, |d, title| d.tooltip(tooltip(title)))
    }
}

/// A tab list (TS `role="tablist"`): a row of [`Tab`]s named `label`.
pub fn tab_list(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::TabList)
        .aria_label(label)
        .flex()
        .items_stretch()
        .gap(space::PX2)
        .min_w_0()
}

/// A tab (`.tab`, `.tab.active`): muted and transparent, or in the window background with a
/// border when active; announced as a selected or unselected tab. Children (a dot, a key
/// hint, a close button) follow the label.
#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    label: SharedString,
    description: Option<SharedString>,
    icon: Option<IconName>,
    active: bool,
    leading: Vec<AnyElement>,
    trailing: Vec<AnyElement>,
    on_click: Option<ClickHandler>,
}

impl Tab {
    /// An inactive tab.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
            icon: None,
            active: false,
            leading: Vec::new(),
            trailing: Vec::new(),
            on_click: None,
        }
    }

    /// Whether this is the active tab (`aria-selected`).
    #[must_use]
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// What screen readers say after the label: what the element before it stands for.
    #[must_use]
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Draws `icon` in place of the label where there is no room for words; the label stays the
    /// accessible name and becomes the tooltip.
    #[must_use]
    pub fn icon(mut self, icon: Option<IconName>) -> Self {
        self.icon = icon;
        self
    }

    /// An element before the label (the `.tab-dot`).
    #[must_use]
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading.push(element.into_any_element());
        self
    }

    /// An element after the label (the `.tab-key` hint, the close button).
    #[must_use]
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    /// The click handler (select the tab).
    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Tab {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let debug = format!("tab-{}", self.id);
        // Tests read `aria-selected` through this marker (the test platform records no
        // accessibility tree): `tab-selected-<id>` is drawn inside the active tab only.
        let selected = format!("tab-selected-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::Tab)
            .aria_label(self.label.clone())
            .when_some(
                self.description,
                StatefulInteractiveElement::aria_description,
            )
            .aria_selected(self.active)
            .flex()
            .items_center()
            .gap(space::PX8)
            .pl(space::PX12)
            .pr(space::PX8)
            .mt(space::PX6)
            .min_w_0()
            .rounded_tl(radius::FIELD)
            .rounded_tr(radius::FIELD)
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(if self.active {
                t.line
            } else {
                palette::TRANSPARENT
            })
            .bg(if self.active {
                t.bg
            } else {
                palette::TRANSPARENT
            })
            .text_color(if self.active { t.text } else { t.muted })
            .text_size(font::UI)
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(&t)
            .when(self.active, |d| {
                d.child(div().absolute().size_0().debug_selector(move || selected))
            })
            .children(self.leading)
            .map(|d| match self.icon {
                Some(icon) => d
                    .flex_none()
                    .pl(space::PX8)
                    .child(Icon::new(icon).size(icon_size::BUTTON).color(t.muted))
                    .tooltip(tooltip(self.label)),
                None => d.child(div().min_w_0().truncate().child(self.label)),
            })
            .children(self.trailing)
            .when_some(self.on_click, |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}

//! Popover menus (`.menu`, `.menu-title`, `.menu-item`, `.menu-item.danger`, `.menu-sep`,
//! `.menu-rich`) and the context-menu container that places one at the pointer (TS
//! `ContextMenu` in `Menus.tsx`).
//!
//! Which entries a menu has and what they do is the overlay view's (and the view model's);
//! these widgets give the look, the roles (`menu`, `menuitem`, `separator`) and the placement.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    Pixels, Point, RenderOnce, Role, SharedString, Size, Stateful, StatefulInteractiveElement,
    Styled, Window, anchored, deferred, div, point, prelude::FluentBuilder as _, px,
};

use crate::fonts;
use crate::icon::{Icon, IconName};
use crate::metrics::{font, overlay, radius, row, space};
use crate::palette;
use crate::theme::{Theme, theme};
use crate::widgets::button::ClickHandler;
use crate::widgets::focus::FocusRing as _;
use crate::widgets::tooltip::tooltip;

/// The menu surface (`.menu`): an empty column, raised, outlined, rounded, with the theme
/// shadow, announced as a menu named `label`.
pub fn menu(id: impl Into<ElementId>, label: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Menu)
        .aria_label(label)
        .flex()
        .flex_col()
        .p(overlay::MENU_PADDING)
        .rounded(radius::MENU)
        .border_1()
        .border_color(t.line2)
        .bg(t.raised)
        .shadow(t.shadow())
        .text_color(t.text)
        .occlude()
}

/// The title line of a menu (`.menu-title`): small mono muted text, one line.
pub fn menu_title(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .pt(space::PX6)
        .pb(space::PX8)
        .px(space::PX10)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::LABEL)
        .text_color(t.muted)
        .min_w_0()
        .truncate()
        .child(text.into())
}

/// A separator between groups of items (`.menu-sep`, `role="separator"`).
pub fn menu_separator(id: impl Into<ElementId>, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Splitter)
        .h(space::PX1)
        .my(space::PX4)
        .mx(overlay::MENU_SEPARATOR_INSET)
        .bg(t.line)
}

/// A menu entry (`.menu-item`): a 28 px row with the label and an optional hint on the right
/// (a shortcut or detail in faint mono text), the accent tint on hover and focus, red when
/// destructive (`.menu-item.danger`), faint and inert when disabled.
#[derive(IntoElement)]
pub struct MenuItem {
    id: ElementId,
    label: SharedString,
    hint: Option<SharedString>,
    icon: Option<IconName>,
    checked: Option<bool>,
    danger: bool,
    disabled: bool,
    off: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl MenuItem {
    /// An entry labelled `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            hint: None,
            icon: None,
            checked: None,
            danger: false,
            disabled: false,
            off: None,
            on_click: None,
        }
    }

    /// Text on the right (TS the second tuple field: a shortcut or a detail).
    #[must_use]
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// A leading icon.
    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A leading check mark slot (the pull-mode menu: `check` on the current mode).
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Destructive (`.menu-item.danger`).
    #[must_use]
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// Disabled: the label in `faint`, no hover or focus tint, the default cursor, no click, and
    /// not a tab stop, as [`RichMenuItem::disabled`] (GPUI 0.3.9 has no accessible disabled
    /// state, so assistive technology cannot reach it by Tab and cannot press it).
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Off, and why: it looks [`disabled`](Self::disabled) and can't be pressed, but the focus
    /// still reaches it, so that the reason (its tooltip and accessible description) can be
    /// read. `None` leaves it on.
    #[must_use]
    pub fn off_because(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.off = why.map(Into::into);
        self
    }

    /// The click handler (also Enter and Space).
    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for MenuItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let disabled = self.disabled || self.off.is_some();
        let color = if disabled {
            t.faint
        } else if self.danger {
            t.del
        } else {
            t.text
        };
        let debug = format!("menu-item-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::MenuItem)
            .aria_label(self.label.clone())
            .flex()
            .items_center()
            .gap(space::PX8)
            .w_full()
            .h(row::MENU_ITEM)
            .px(space::PX10)
            .rounded(radius::ROW)
            .text_size(font::UI)
            .text_color(color)
            .when(!disabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(t.accent_soft))
                    .focus(|s| s.bg(t.accent_soft))
                    .tab_index(0)
            })
            .when_some(self.off, |d, why| {
                d.tab_index(0)
                    .focus(|s| s.bg(t.accent_soft))
                    .aria_description(why.clone())
                    .tooltip(tooltip(why))
            })
            .when_some(self.checked, |d, checked| {
                d.child(
                    div()
                        .w(crate::metrics::icon::DEFAULT)
                        .flex_none()
                        .when(checked, |d| {
                            d.child(Icon::new(IconName::Check).color(t.accent))
                        }),
                )
            })
            .when_some(self.icon, |d, icon| d.child(Icon::new(icon).color(t.muted)))
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .when_some(self.hint, |d, hint| {
                d.child(
                    div()
                        .flex_none()
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::CAPTION)
                        .text_color(t.faint)
                        .child(hint),
                )
            })
            .when_some(self.on_click.filter(|_| !disabled), |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}

/// A two-line entry with an icon (`.menu-rich`: the pull modes, the drop menu): title and a
/// muted, wrapping subtitle; a disabled entry is faint and inert.
#[derive(IntoElement)]
pub struct RichMenuItem {
    id: ElementId,
    icon: IconName,
    title: SharedString,
    sub: SharedString,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl RichMenuItem {
    /// An entry with an icon, a title and a subtitle.
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            title: title.into(),
            sub: sub.into(),
            disabled: false,
            on_click: None,
        }
    }

    /// `.menu-rich.disabled`.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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

impl RenderOnce for RichMenuItem {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let debug = format!("menu-rich-{}", self.id);
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::MenuItem)
            .aria_label(self.title.clone())
            .aria_description(self.sub.clone())
            .flex()
            .items_start()
            .gap(space::PX10)
            .w_full()
            .px(space::PX10)
            .py(space::PX8)
            .rounded(radius::CONTROL)
            .text_color(if self.disabled { t.faint } else { t.text })
            .child(Icon::new(self.icon).size(px(17.0)).color(if self.disabled {
                t.faint
            } else {
                t.accent
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(font::UI).child(self.title))
                    .child(
                        div()
                            .text_size(font::SMALL)
                            .text_color(t.muted)
                            .whitespace_normal()
                            .child(self.sub),
                    ),
            )
            .when(!self.disabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(t.surface))
                    .tab_index(0)
                    .focus_ring(&t)
                    .when_some(self.on_click, |d, handler| {
                        d.on_click(move |event, window, cx| handler(event, window, cx))
                    })
            })
    }
}

/// Where a context menu opened at `pointer` goes so it stays inside the window (TS
/// `Math.max(0, Math.min(x, innerWidth - 260))` and the same with `innerHeight - 420`).
pub fn context_menu_origin(pointer: Point<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
    let x = pointer
        .x
        .min(window.width - overlay::CONTEXT_MENU_EDGE_X)
        .max(px(0.0));
    let y = pointer
        .y
        .min(window.height - overlay::CONTEXT_MENU_EDGE_Y)
        .max(px(0.0));
    point(x, y)
}

/// A menu floating above the window at a pointer position (TS `ContextMenu`: `position: fixed`
/// at the clamped click point, 250 px wide). It paints after the rest of the window
/// (`deferred`) and blocks the pointer from what is under it; closing it (Escape, a click
/// outside) is the view's job, as in TS (`store.closeMenus`).
#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    label: SharedString,
    pointer: Point<Pixels>,
    title: Option<SharedString>,
    width: Pixels,
    children: Vec<AnyElement>,
}

impl ContextMenu {
    /// A menu named `label`, opened at `pointer` (window coordinates).
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        pointer: Point<Pixels>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            pointer,
            title: None,
            width: overlay::CONTEXT_MENU_WIDTH,
            children: Vec::new(),
        }
    }

    /// The title line (`.menu-title`).
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The width (default 250 px).
    #[must_use]
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }
}

impl ParentElement for ContextMenu {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let origin = context_menu_origin(self.pointer, window.viewport_size());
        let menu = menu(self.id, self.label, &t)
            .debug_selector(|| "context-menu".to_owned())
            .w(self.width)
            .when_some(self.title, |d, title| d.child(menu_title(title, &t)))
            .children(self.children)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        deferred(
            anchored()
                .position(origin)
                .snap_to_window()
                .child(div().bg(palette::TRANSPARENT).child(menu)),
        )
        .with_priority(1)
    }
}

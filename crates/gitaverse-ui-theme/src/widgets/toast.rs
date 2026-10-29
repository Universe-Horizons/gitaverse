//! The toast container (`.toasts`) and one notification card (`.toast`, `.toast.error`,
//! `.toast-undo`), as `Toasts.tsx` lays them out. The overlay view decides which toasts show
//! and wires Undo, Dismiss and the actions to the store.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, deferred, div,
    prelude::FluentBuilder as _, px, relative,
};

use crate::icon::{Icon, IconName};
use crate::metrics::{self, control, font, line_height, overlay, radius, space};
use crate::theme::theme;
use crate::widgets::a11y::{announced, static_text};
use crate::widgets::button::{Button, ClickHandler, IconButton};
use crate::widgets::focus::FocusRing as _;

/// The stack of toasts in the bottom-right corner, above the status bar (`.toasts`: 16 px from
/// the right, 38 px from the bottom, `min(400px, 90vw)` wide, newest last). It floats above
/// the window and lets the pointer through outside the cards.
#[derive(IntoElement, Default)]
pub struct ToastStack {
    children: Vec<AnyElement>,
}

impl ToastStack {
    /// An empty stack.
    pub fn new() -> Self {
        Self::default()
    }
}

impl ParentElement for ToastStack {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ToastStack {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let width = overlay::TOASTS_WIDTH.resolve(window.viewport_size().width);
        deferred(
            div()
                .debug_selector(|| "toasts".to_owned())
                .absolute()
                .right(overlay::TOASTS_RIGHT)
                .bottom(overlay::TOASTS_BOTTOM)
                .w(width)
                .flex()
                .flex_col()
                .gap(space::PX8)
                .children(self.children),
        )
        .with_priority(2)
    }
}

/// Whether a toast reports an error (TS `kind: 'error'`): errors have a red border and icon and
/// the `alert` role; the rest are `status` messages with the accent icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastKindStyle {
    /// An informational or success message.
    #[default]
    Info,
    /// An error.
    Error,
}

/// One toast (`.toast`): icon, message, Undo (when offered) and Dismiss on the first line, then
/// the fix hint and the action buttons indented under the message.
#[derive(IntoElement)]
pub struct ToastCard {
    id: SharedString,
    message: SharedString,
    kind: ToastKindStyle,
    icon: Option<IconName>,
    fix: Option<SharedString>,
    on_undo: Option<ClickHandler>,
    on_dismiss: Option<ClickHandler>,
    actions: Vec<(SharedString, ClickHandler)>,
}

impl ToastCard {
    /// A toast with id `id` (the store's toast id) showing `message`.
    pub fn new(id: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            message: message.into(),
            kind: ToastKindStyle::Info,
            icon: None,
            fix: None,
            on_undo: None,
            on_dismiss: None,
            actions: Vec::new(),
        }
    }

    /// Error or info.
    #[must_use]
    pub fn kind(mut self, kind: ToastKindStyle) -> Self {
        self.kind = kind;
        self
    }

    /// The icon (TS `t.icon`); `error` or `info` by kind when unset or unknown.
    #[must_use]
    pub fn icon(mut self, icon: Option<IconName>) -> Self {
        self.icon = icon;
        self
    }

    /// The fix hint under the message (TS `t.fix`).
    #[must_use]
    pub fn fix(mut self, fix: impl Into<SharedString>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    /// Offers Undo (TS `t.undo`).
    #[must_use]
    pub fn on_undo(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_undo = Some(Rc::new(handler));
        self
    }

    /// The Dismiss button's handler.
    #[must_use]
    pub fn on_dismiss(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// An action button (TS `t.actions`).
    #[must_use]
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push((label.into(), Rc::new(handler)));
        self
    }
}

impl RenderOnce for ToastCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let error = self.kind == ToastKindStyle::Error;
        let icon = self.icon.unwrap_or(if error {
            IconName::Error
        } else {
            IconName::Info
        });
        let id = self.id;
        let undo = self.on_undo.map(|handler| {
            div()
                .id(ElementId::Name(format!("toast-undo-{id}").into()))
                .debug_selector({
                    let id = id.clone();
                    move || format!("toast-undo-{id}")
                })
                .role(Role::Button)
                .aria_label("Undo")
                .flex()
                .flex_none()
                .items_center()
                .h(control::PILL_HEIGHT)
                .px(space::PX8)
                .rounded(radius::SM)
                .bg(t.accent_soft)
                .text_color(t.text)
                .text_size(font::CODE)
                .font_weight(font::SEMIBOLD)
                .cursor_pointer()
                .tab_index(0)
                .focus_ring(&t)
                .on_click(move |event, window, cx| handler(event, window, cx))
                .child("Undo")
        });
        let dismiss = IconButton::new(
            ElementId::Name(format!("toast-dismiss-{id}").into()),
            IconName::Close,
            "Dismiss notification",
        )
        .size(metrics::icon::DEFAULT)
        .when_some(self.on_dismiss, |b, handler| {
            b.on_click(move |event, window, cx| handler(event, window, cx))
        });
        let actions: Vec<AnyElement> = self
            .actions
            .into_iter()
            .map(|(label, handler)| {
                Button::new(
                    ElementId::Name(format!("toast-action-{id}-{label}").into()),
                    label,
                )
                .on_click(move |event, window, cx| handler(event, window, cx))
                .into_any_element()
            })
            .collect();
        div()
            .id(ElementId::Name(format!("toast-{id}").into()))
            .debug_selector({
                let id = id.clone();
                move || format!("toast-{id}")
            })
            .role(if error { Role::Alert } else { Role::Status })
            .aria_label(self.message.clone())
            // The fix hint is read with the message (and is its own text node below).
            .when_some(self.fix.clone(), StatefulInteractiveElement::aria_description)
            .occlude()
            .flex()
            .flex_col()
            .gap(space::PX8)
            .pl(space::PX12)
            .pr(space::PX10)
            .py(space::PX10)
            .rounded(radius::MENU)
            .bg(t.raised)
            .border_1()
            .border_color(if error { t.del } else { t.line2 })
            .shadow(t.shadow())
            .text_color(t.text)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(space::PX9)
                    .child(Icon::new(icon).size(metrics::icon::TOAST).color(if error {
                        t.del
                    } else {
                        t.accent
                    }))
                    // The message is announced when the toast appears (an error interrupts, a
                    // notice waits for a pause); only the message, not the buttons beside it.
                    .child(
                        announced(static_text("toast-message", self.message), error)
                            .flex_1()
                            .min_w_0()
                            .text_size(font::UI)
                            .line_height(relative(line_height::TOAST)),
                    )
                    .children(undo)
                    .child(dismiss),
            )
            .when_some(self.fix, |d, fix| {
                d.child(
                    static_text("toast-fix", fix)
                        .pl(overlay::TOAST_INDENT)
                        .text_size(font::CODE)
                        .text_color(t.muted),
                )
            })
            .when(!actions.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(space::PX6)
                        .pl(overlay::TOAST_INDENT)
                        .children(actions),
                )
            })
            .min_h(px(0.0))
    }
}

//! Controls only the dialogs use (rust-coding-standards.md §15.1: a widget one view crate uses
//! stays in that crate): the check box (`.check`), the radio choice (`.choice`), the native-like
//! select (`.ir-select`, the remote picker), and the small pieces every dialog repeats
//! (`UndoHint`, `.modal-actions`, `.modal-title`, `.modal-text`).

use std::rc::Rc;

use gitaverse_ui_theme::metrics::{control, font, line_height, radius, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, labelled, tooltip};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts, palette, theme};
use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, RenderOnce, Rgba, Role, SharedString,
    StatefulInteractiveElement, Styled, Toggled, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, relative,
};

use crate::metrics::dialog;

/// A handler without event arguments.
pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The title of a dialog (`.modal-title`).
pub fn modal_title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(font::TITLE)
        .font_weight(font::SEMIBOLD)
        .child(text.into())
}

/// Body text of a dialog (`.modal-text`): muted, wrapping, 1.55 line height. Screen readers
/// read it as one text named `name` (the sentence its children draw; GPUI exposes no text
/// without an id and a role).
pub fn modal_text(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    t: &Theme,
) -> gpui::Stateful<Div> {
    labelled(id, name)
        .text_size(font::BODY)
        .line_height(relative(line_height::PROSE))
        .text_color(t.muted)
        .whitespace_normal()
}

/// The button row at the end of a dialog (`.modal-actions`): right-aligned, 8 px apart.
pub fn modal_actions() -> Div {
    div().flex().justify_end().gap(space::PX8)
}

/// The green "Undoable with Ctrl+Z" line (TS `UndoHint`), read as its text.
pub fn undo_hint(text: &'static str, t: &Theme) -> gpui::Stateful<Div> {
    labelled("undo-hint", text)
        .debug_selector(|| "undo-hint".to_owned())
        .flex()
        .items_center()
        .gap(space::PX6)
        .text_size(font::CODE)
        .text_color(t.add)
        .child(
            Icon::new(IconName::Undo)
                .size(dialog::UNDO_ICON)
                .color(t.add),
        )
        .child(text)
}

/// A labelled check box (`label.check` around `input[type=checkbox]`): a tab stop announced as
/// a check box, toggled by click, Enter or Space.
#[derive(IntoElement)]
pub struct CheckBox {
    id: ElementId,
    label: SharedString,
    sub: Option<SharedString>,
    checked: bool,
    boxed: bool,
    muted: bool,
    focus: Option<FocusHandle>,
    on_toggle: Option<Handler>,
    disabled: Option<SharedString>,
}

impl CheckBox {
    /// A check box labelled `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            sub: None,
            checked,
            boxed: false,
            muted: false,
            focus: None,
            on_toggle: None,
            disabled: None,
        }
    }

    /// Disabled, for `reason`: faint, not toggled by click, Enter or Space, with `reason` as its
    /// hover tooltip and after its label in the accessible name (GPUI 0.3.9 has no accessible
    /// disabled state). It stays a tab stop, so the keyboard reaches the reason.
    #[must_use]
    pub fn disabled_because(mut self, reason: impl Into<SharedString>) -> Self {
        self.disabled = Some(reason.into());
        self
    }

    /// Uses `handle` as its focus handle instead of an anonymous tab stop, so the owner can tell
    /// when it is focused (a scrolling dialog brings it into view). The handle should be a tab
    /// stop (`tab_index(0)`, `tab_stop(true)`).
    #[must_use]
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// A second, muted line (the clone options).
    #[must_use]
    pub fn detail(mut self, sub: impl Into<SharedString>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    /// Outlined like the clone options (`border: 1px solid var(--line)`).
    #[must_use]
    pub fn boxed(mut self) -> Self {
        self.boxed = true;
        self
    }

    /// Muted label (`.check.muted`).
    #[must_use]
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// What a toggle does.
    #[must_use]
    pub fn on_toggle(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for CheckBox {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let debug = format!("check-{}", self.id);
        let has_sub = self.sub.is_some();
        let off = self.disabled.is_some();
        let name = match &self.disabled {
            Some(reason) => SharedString::from(format!("{}. {reason}", self.label)),
            None => self.label.clone(),
        };
        let mark = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(space::PX14)
            .mt(if has_sub { space::PX2 } else { Pixels::ZERO })
            .rounded(radius::HAIRLINE)
            .border_1()
            .border_color(match (self.checked, off) {
                (_, true) => t.line,
                (true, false) => t.accent,
                (false, false) => t.line2,
            })
            .bg(if self.checked && !off {
                t.accent
            } else {
                palette::TRANSPARENT
            })
            .when(self.checked, |d| {
                d.child(Icon::new(IconName::Check).size(space::PX12).color(if off {
                    t.faint
                } else {
                    t.ink
                }))
            });
        let text = match self.sub {
            Some(sub) => div()
                .flex()
                .flex_col()
                .gap(space::PX1)
                .child(div().text_size(font::UI).child(self.label.clone()))
                .child(div().text_size(font::LABEL).text_color(t.muted).child(sub)),
            None => div().child(self.label.clone()),
        };
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::CheckBox)
            .aria_label(name)
            .aria_toggled(if self.checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .flex()
            .when(!has_sub, Styled::items_center)
            .when(self.boxed, |d| {
                d.items_start()
                    .gap(space::PX8)
                    .px(space::PX10)
                    .py(space::PX8)
                    .rounded(radius::FIELD)
                    .border_1()
                    .border_color(t.line)
            })
            .when(!self.boxed, |d| d.gap(space::PX6))
            .text_color(match (off, self.muted) {
                (true, _) => t.faint,
                (false, true) => t.muted,
                (false, false) => t.text,
            })
            .when(!off, Styled::cursor_pointer)
            .when_some(self.disabled, |d, reason| d.tooltip(tooltip(reason)))
            .map(|d| match &self.focus {
                Some(handle) => d.track_focus(handle),
                None => d.tab_index(0),
            })
            .focus_ring(&t)
            .child(mark)
            .child(text)
            .when_some(self.on_toggle.filter(|_| !off), |d, handler| {
                d.on_click(move |_, window, cx| handler(window, cx))
            })
    }
}

/// A radio choice (`.choice`, `.choice.on`, `.choice.on.danger`): an outlined two-line option
/// announced as a radio button (the reset modes, the Export dialog's targets). An empty
/// explanation draws one line.
#[derive(IntoElement)]
pub struct Choice {
    id: ElementId,
    title: SharedString,
    sub: SharedString,
    on: bool,
    danger: bool,
    on_pick: Option<Handler>,
}

impl Choice {
    /// A choice titled `title` with the explanation `sub`.
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        on: bool,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            sub: sub.into(),
            on,
            danger: false,
            on_pick: None,
        }
    }

    /// Red when chosen (`.choice.on.danger`).
    #[must_use]
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// What choosing it does.
    #[must_use]
    pub fn on_pick(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Choice {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let debug = format!("choice-{}", self.id);
        let (border, bg) = match (self.on, self.on && self.danger) {
            (_, true) => (t.del, t.del_bg),
            (true, false) => (t.accent, t.accent_soft),
            (false, _) => (t.line, palette::TRANSPARENT),
        };
        div()
            .id(self.id)
            .debug_selector(move || debug)
            .role(Role::RadioButton)
            .aria_label(self.title.clone())
            .when(!self.sub.is_empty(), |d| {
                d.aria_description(self.sub.clone())
            })
            .aria_toggled(if self.on {
                Toggled::True
            } else {
                Toggled::False
            })
            .flex()
            .items_start()
            .gap(space::PX10)
            .w_full()
            .px(space::PX12)
            .py(space::PX10)
            .rounded(radius::BOX)
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(t.text)
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(&t)
            .child(
                Icon::new(if self.on {
                    IconName::RadioButtonChecked
                } else {
                    IconName::RadioButtonUnchecked
                })
                .size(dialog::CHOICE_ICON)
                .color(t.accent),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::PX2)
                    .min_w_0()
                    .child(
                        div()
                            .text_size(font::BODY)
                            .font_weight(font::SEMIBOLD)
                            .child(self.title),
                    )
                    .when(!self.sub.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(font::CODE)
                                .line_height(relative(line_height::TOAST))
                                .text_color(t.muted)
                                .whitespace_normal()
                                .child(self.sub),
                        )
                    }),
            )
            .when_some(self.on_pick, |d, handler| {
                d.on_click(move |_, window, cx| handler(window, cx))
            })
    }
}

/// What a [`Select`] reports: open or close its list, or pick option `i`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMsg {
    /// Open the list.
    Open,
    /// Close the list.
    Close,
    /// Pick option `i` (and close the list).
    Pick(usize),
}

/// What a [`Select`] calls with its messages.
pub type SelectHandler = Rc<dyn Fn(SelectMsg, &mut Window, &mut App)>;

/// A native-like select (`<select>`, `.ir-select`): a tab stop announced as a combo box that
/// shows its value; a press, Enter or Space open the list of options, the arrow keys step through
/// the options while it is closed, Escape or a click outside close it. The open state belongs to
/// the view (TS had the browser's).
#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    label: SharedString,
    options: Vec<SharedString>,
    selected: usize,
    open: bool,
    width: Option<Pixels>,
    height: Pixels,
    color: Option<Rgba>,
    field: bool,
    focus: Option<FocusHandle>,
    on_msg: Option<SelectHandler>,
}

impl Select {
    /// A select named `label` (its accessible name) over `options` with `selected` chosen.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: Vec<SharedString>,
        selected: usize,
        open: bool,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options,
            selected,
            open,
            width: None,
            height: control::SELECT_HEIGHT,
            color: None,
            field: false,
            focus: None,
            on_msg: None,
        }
    }

    /// Uses `handle` as its focus handle instead of an anonymous tab stop, so the owner can tell
    /// when it is focused and focus it. The handle should be a tab stop (`tab_index(0)`,
    /// `tab_stop(true)`).
    #[must_use]
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// A fixed width.
    #[must_use]
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// Styled as a `.field` (the remote picker) instead of `.ir-select`.
    #[must_use]
    pub fn field(mut self) -> Self {
        self.field = true;
        self.height = control::FIELD_HEIGHT;
        self
    }

    /// The value's colour (the rebase actions are coloured).
    #[must_use]
    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    /// What the select reports.
    #[must_use]
    pub fn on_msg(mut self, handler: impl Fn(SelectMsg, &mut Window, &mut App) + 'static) -> Self {
        self.on_msg = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Select {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *theme(cx);
        let count = self.options.len();
        let selected = self.selected.min(count.saturating_sub(1));
        let value = self.options.get(selected).cloned().unwrap_or_default();
        let id = self.id.clone();
        let on_msg = self.on_msg.clone();
        let send = move |msg: SelectMsg, window: &mut Window, cx: &mut App| {
            if let Some(handler) = &on_msg {
                handler(msg, window, cx);
            }
        };
        let send_key = send.clone();
        let send_click = send.clone();
        let open = self.open;
        // The list's outside-click handler closes it on the same mouse down, so the trigger
        // says what it saw when it was drawn instead of toggling.
        let toggle = if open {
            SelectMsg::Close
        } else {
            SelectMsg::Open
        };
        let trigger = div()
            .id(ElementId::Name(id.clone()))
            .debug_selector({
                let id = id.clone();
                move || format!("select-{id}")
            })
            .role(Role::ComboBox)
            .aria_label(self.label.clone())
            .aria_value(value.clone())
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(space::PX4)
            .when_some(self.width, Styled::w)
            .h(self.height)
            .px(if self.field { space::PX8 } else { space::PX4 })
            .rounded(if self.field {
                radius::FIELD
            } else {
                radius::ROW
            })
            .border_1()
            .border_color(t.line2)
            .bg(if self.field { t.surface } else { t.raised })
            .text_color(self.color.unwrap_or(t.text))
            .when(!self.field, |d| {
                d.font_family(fonts::MONO)
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::SMALL)
            })
            .when(self.field, |d| d.text_size(font::UI))
            .cursor_pointer()
            .map(|d| match &self.focus {
                Some(handle) => d.track_focus(handle),
                None => d.tab_index(0),
            })
            .focus_ring(&t)
            .child(div().flex_1().min_w_0().truncate().child(value))
            .child(
                Icon::new(IconName::ExpandMore)
                    .size(space::PX14)
                    .color(t.faint),
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                send_click(toggle, window, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let msg = match key {
                    "up" | "left" => Some(SelectMsg::Pick(selected.saturating_sub(1))),
                    "down" | "right" => {
                        Some(SelectMsg::Pick((selected + 1).min(count.saturating_sub(1))))
                    }
                    "enter" | "space" => Some(toggle),
                    "escape" if open => Some(SelectMsg::Close),
                    _ => None,
                };
                if let Some(msg) = msg {
                    send_key(msg, window, cx);
                    window.prevent_default();
                }
                // A focused select keeps every key but Escape and Tab to itself, as a native
                // select does (TS `isTyping` counted a SELECT as a text field).
                if !(key == "tab" || (key == "escape" && !open)) {
                    cx.stop_propagation();
                }
            });
        let list = open.then(|| {
            let options = self.options.iter().enumerate().map(|(i, option)| {
                let send = send.clone();
                let on = i == selected;
                let debug = format!("select-{id}-{option}");
                div()
                    .id(ElementId::Name(format!("{id}-{option}").into()))
                    .debug_selector(move || debug)
                    .role(Role::ListBoxOption)
                    .aria_label(option.clone())
                    .aria_selected(on)
                    .flex()
                    .items_center()
                    .h(control::SELECT_HEIGHT)
                    .px(space::PX8)
                    .rounded(radius::ROW)
                    .when(on, |d| d.bg(t.accent_soft))
                    .hover(|s| s.bg(t.surface))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_ring(&t)
                    .child(option.clone())
                    .on_click(move |_, window, cx| send(SelectMsg::Pick(i), window, cx))
                    .into_any_element()
            });
            let send_out = send.clone();
            div().absolute().top(relative(1.0)).left_0().child(
                deferred(
                    anchored().snap_to_window().child(
                        div()
                            .id(ElementId::Name(format!("{id}-list").into()))
                            .role(Role::ListBox)
                            .aria_label(self.label.clone())
                            .occlude()
                            .flex()
                            .flex_col()
                            .min_w(self.width.unwrap_or(Pixels::ZERO))
                            .mt(space::PX2)
                            .p(space::PX4)
                            .rounded(radius::FIELD)
                            .border_1()
                            .border_color(t.line2)
                            .bg(t.raised)
                            .shadow(t.shadow())
                            .text_color(t.text)
                            .text_size(font::UI)
                            .children(options.collect::<Vec<AnyElement>>())
                            .on_mouse_down_out(move |_, window, cx| {
                                send_out(SelectMsg::Close, window, cx);
                            }),
                    ),
                )
                .with_priority(3),
            )
        });
        div().relative().flex_none().child(trigger).children(list)
    }
}

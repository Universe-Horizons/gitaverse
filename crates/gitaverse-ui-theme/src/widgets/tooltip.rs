//! Tooltips: the hover hint of a control (TS `title`), shown by GPUI after
//! [`TOOLTIP_DELAY`]; [`press_watch`], which keeps the hint of what was just pressed away; and
//! [`DelayedShow`], the delayed show-and-hide of a custom tooltip such as the graph's commit
//! card (TS `Universe` `showTip`/`hideTip`, `TIP_DELAY_MS`).

use std::time::{Duration, Instant};

use gpui::{
    AnyView, App, AppContext as _, Context, DispatchPhase, Empty, Global, InteractiveElement as _,
    IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled, Task, Window, canvas, div,
};

use crate::metrics::{font, radius, space};
use crate::theme::theme;
use crate::widgets::{kbd, title_label};

/// How long the pointer rests on a control before its tooltip shows (GPUI's default, close to
/// the native `title` delay the prototype had).
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(500);

/// The pause before the graph's commit tooltip shows, so sweeping across stars does not
/// flicker (TS `TIP_DELAY_MS`).
pub const GRAPH_TIP_DELAY: Duration = Duration::from_millis(220);

/// How far the pointer moves from where it pressed before it has left that place.
const PRESS_REACH: f64 = 8.0;

/// The last press or release of a mouse button in the window ([`press_watch`]).
#[derive(Debug, Clone, Copy, Default)]
struct LastPress {
    /// When it was.
    at: Option<Instant>,
    /// Where it was, until the pointer leaves that place.
    place: Option<Point<Pixels>>,
}

impl Global for LastPress {}

/// Watches the presses in a window for its tooltips; a child of the window's root view.
///
/// GPUI takes the tooltip that shows away when a mouse button goes down, but not one that still
/// waits for its delay: after a quick click it came up over the menu or the dialog that the
/// click had opened. With the watch, the hint of what was pressed, or of what a drag was
/// dropped on, stays away until the pointer has left it. Hints in the menu or dialog show as
/// usual.
pub fn press_watch() -> impl IntoElement {
    fn pressed(place: Point<Pixels>, phase: DispatchPhase, cx: &mut App) {
        if phase.capture() {
            let at = Some(cx.background_executor().now());
            cx.set_global(LastPress {
                at,
                place: Some(place),
            });
        }
    }
    canvas(
        |_, _, _| {},
        |_, (), window, _| {
            window.on_mouse_event(|ev: &MouseDownEvent, phase, _, cx| {
                pressed(ev.position, phase, cx);
            });
            window.on_mouse_event(|ev: &MouseUpEvent, phase, _, cx| {
                pressed(ev.position, phase, cx);
            });
            window.on_mouse_event(|ev: &MouseMoveEvent, phase, _, cx| {
                let left = phase.capture()
                    && cx
                        .try_global::<LastPress>()
                        .and_then(|press| press.place)
                        .is_some_and(|place| (ev.position - place).magnitude() > PRESS_REACH);
                if left {
                    cx.global_mut::<LastPress>().place = None;
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Whether the tooltip that comes up now belongs to what was just pressed: the pointer still
/// rests there, or the press came while the tooltip waited for its delay.
fn after_press(cx: &App) -> bool {
    let now = cx.background_executor().now();
    cx.try_global::<LastPress>().is_some_and(|press| {
        press.place.is_some()
            || press
                .at
                .is_some_and(|at| now.duration_since(at) < TOOLTIP_DELAY)
    })
}

/// A text tooltip: a small raised card with the text and an optional key hint.
#[derive(Debug, Clone)]
pub struct Tooltip {
    text: SharedString,
    keys: Option<SharedString>,
    /// Nothing is drawn: what it belongs to was just pressed ([`press_watch`]). GPUI asks for
    /// the next one when the pointer comes back.
    quiet: bool,
}

impl Tooltip {
    /// A tooltip showing `text`, its parenthesised shortcuts written for this platform
    /// ([`title_label`]): the titles are written for Linux and Windows.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: title_label(&text.into()).into(),
            keys: None,
            quiet: false,
        }
    }

    /// A key hint after the text (`New tab` `Ctrl+T`).
    #[must_use]
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    /// The text.
    pub fn text(&self) -> &SharedString {
        &self.text
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.quiet {
            return Empty.into_any_element();
        }
        let t = *theme(cx);
        let row = div()
            .id("tooltip")
            .debug_selector(|| "tooltip".to_owned())
            .role(Role::Tooltip)
            .aria_label(self.text.clone())
            .flex()
            .items_center()
            .gap(space::PX8)
            .max_w(crate::metrics::overlay::TOOLTIP_WIDTH)
            .px(space::PX8)
            .py(space::PX4)
            .rounded(radius::ROW)
            .border_1()
            .border_color(t.line2)
            .bg(t.raised)
            .shadow(t.shadow())
            .text_color(t.text)
            .text_size(font::CODE)
            // A block of its own: the text of a flex row does not wrap at the card's width.
            .child(div().min_w_0().whitespace_normal().child(self.text.clone()));
        match &self.keys {
            Some(keys) => row.child(kbd(keys.clone(), &t)),
            None => row,
        }
        .into_any_element()
    }
}

/// The builder `StatefulInteractiveElement::tooltip` takes, for a text tooltip.
pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        let tip = Tooltip {
            quiet: after_press(cx),
            ..Tooltip::new(text.clone())
        };
        cx.new(|_| tip).into()
    }
}

/// A value shown after a delay and hidden at once (TS `Universe` `showTip`/`hideTip` with
/// `tipTimer`). The pending timer is a GPUI [`Task`] held here: scheduling again replaces it
/// and hiding drops it, which cancels it (TS `clearTimeout`). Keep it in the view struct.
pub struct DelayedShow<T> {
    shown: Option<T>,
    pending: Option<Task<()>>,
}

impl<T> Default for DelayedShow<T> {
    fn default() -> Self {
        Self {
            shown: None,
            pending: None,
        }
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for DelayedShow<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DelayedShow")
            .field("shown", &self.shown)
            .field("pending", &self.pending.is_some())
            .finish()
    }
}

impl<T: 'static> DelayedShow<T> {
    /// Nothing shown, nothing pending.
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `value` after `delay`, replacing any pending value; what is shown now stays until
    /// then. `slot` finds this field in the view `V`, which is notified when the value shows.
    pub fn schedule<V: 'static>(
        &mut self,
        value: T,
        delay: Duration,
        slot: fn(&mut V) -> &mut Self,
        cx: &mut Context<'_, V>,
    ) {
        self.pending = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(delay).await;
            // The view may be gone; then there is nothing to show.
            let _ = view.update(cx, |view, cx| {
                let this = slot(view);
                this.pending = None;
                this.shown = Some(value);
                cx.notify();
            });
        }));
    }

    /// Hides the value and cancels a pending one; `true` when something was shown (the view
    /// should re-render).
    pub fn hide(&mut self) -> bool {
        self.pending = None;
        self.shown.take().is_some()
    }

    /// The value shown now.
    pub fn shown(&self) -> Option<&T> {
        self.shown.as_ref()
    }

    /// Whether a value is waiting for its delay.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
}

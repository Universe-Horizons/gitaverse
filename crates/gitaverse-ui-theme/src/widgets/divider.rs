//! The panels around the graph and the dividers that resize them (Rust addition), shared by
//! [`SplitPane`](super::SplitPane) and [`StackPane`](super::StackPane).
//!
//! A divider is drawn in two parts. The [`line`] lies inside the panel, right after its
//! content, so that Tab reaches it after the panel; it is what assistive technology sees and
//! what the keys act on. The [`grip`] is the wider area for the pointer; it is painted last,
//! because it also covers a few pixels of the graph.
//!
//! While the pointer drags, the size lives in the [`DividerState`] and not in the store: the
//! store hears of it once, when the button is released.

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::panels::Panel;
use gpui::accesskit::{Action, Orientation};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, CursorStyle, DragMoveEvent, Empty, Entity,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, MouseButton, ParentElement as _,
    Pixels, Point, Role, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::metrics::layout;
use crate::theme::theme;

/// A panel beside or below the graph: what it shows, and the size chosen for it.
pub struct Pane {
    pub(super) panel: Panel,
    pub(super) content: AnyElement,
    /// `None` for the automatic size.
    pub(super) chosen: Option<Pixels>,
    /// The least automatic height of the pane below the graph.
    pub(super) auto_min: Pixels,
    pub(super) store: Arc<AppStore>,
    /// Its place in the Tab order of a view that orders its parts in groups.
    pub(super) tab_group: Option<isize>,
}

impl Pane {
    /// `content` in the place of `panel`, at the size the store has for it. Resizing it writes
    /// the new size into the store.
    pub fn new(store: &Arc<AppStore>, panel: Panel, content: impl IntoElement) -> Self {
        Self {
            panel,
            content: content.into_any_element(),
            chosen: store.state().panel_size(panel).map(px),
            auto_min: layout::BOTTOM_PANE_MIN,
            store: Arc::clone(store),
            tab_group: None,
        }
    }

    /// Below the graph, while nobody chose a height, the pane takes at least `height`, as long as
    /// the graph keeps its own least height.
    #[must_use]
    pub fn auto_at_least(mut self, height: Pixels) -> Self {
        self.auto_min = height;
        self
    }

    /// Puts the panel and its divider in tab group `index`, for a view that orders its parts
    /// with such groups: a divider outside them would come before every part.
    #[must_use]
    pub fn tab_group(mut self, index: isize) -> Self {
        self.tab_group = Some(index);
        self
    }
}

/// The press that may begin a drag of a divider.
struct Press {
    at: Point<Pixels>,
    /// The size the panel had then.
    size: Pixels,
    /// Hears of the new size, also when the panel was hidden during the drag.
    store: Arc<AppStore>,
}

/// The value of a divider's drag: whose divider it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DividerDrag(Panel);

/// What the dividers of one split keep between frames.
#[derive(Default)]
pub(super) struct DividerState {
    pressed: Option<Press>,
    /// The size under the pointer while a divider is dragged.
    live: Option<(Panel, Pixels)>,
    /// The panel resized last: it keeps its size while the other one gives way.
    pub(super) resized: Option<Panel>,
}

/// The size `panel` has under the pointer, while its divider is dragged.
pub(super) fn live_size(state: &Entity<DividerState>, panel: Panel, cx: &App) -> Option<Pixels> {
    state
        .read(cx)
        .live
        .filter(|(dragged, _)| *dragged == panel && cx.has_active_drag())
        .map(|(_, size)| size)
}

/// The sizes a panel can have right now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Limits {
    pub(super) min: Pixels,
    pub(super) max: Pixels,
}

impl Limits {
    pub(super) fn clamp(self, size: Pixels) -> Pixels {
        size.min(self.max).max(self.min)
    }
}

/// The size after the divider of `panel` moved by `delta` (right or down is positive).
fn dragged_size(panel: Panel, start: Pixels, delta: Point<Pixels>) -> Pixels {
    match panel {
        Panel::Left => start + delta.x,
        Panel::Right => start - delta.x,
        Panel::Bottom => start - delta.y,
    }
}

/// What a key does to a divider.
#[derive(Debug, Clone, Copy, PartialEq)]
enum KeyMove {
    /// The new size.
    To(Pixels),
    /// Back to the automatic size.
    Auto,
}

/// The arrows move the divider of `panel`, Home and End go to its smallest and largest size,
/// Enter puts the automatic size back. `None` for a key that is not the divider's.
fn key_move(panel: Panel, size: Pixels, limits: Limits, key: &Keystroke) -> Option<KeyMove> {
    let m = key.modifiers;
    if m.control || m.platform || m.alt || m.function {
        return None;
    }
    let step = if m.shift {
        layout::DIVIDER_BIG_STEP
    } else {
        layout::DIVIDER_STEP
    };
    let to = match (panel, key.key.as_str()) {
        (Panel::Left, "right") | (Panel::Right, "left") | (Panel::Bottom, "up") => size + step,
        (Panel::Left, "left") | (Panel::Right, "right") | (Panel::Bottom, "down") => size - step,
        (_, "home") => limits.min,
        (_, "end") => limits.max,
        (_, "enter") => return Some(KeyMove::Auto),
        _ => return None,
    };
    Some(KeyMove::To(limits.clamp(to)))
}

/// Writes a chosen size (`None`: the automatic one) into the store.
fn choose(
    store: &AppStore,
    state: &Entity<DividerState>,
    panel: Panel,
    size: Option<Pixels>,
    cx: &mut App,
) {
    state.update(cx, |s, _| s.resized = Some(panel));
    store.set_panel_size(panel, size.map(|size| f32::from(size).round()));
}

/// One divider: whose it is, the size drawn now and the sizes it can have.
#[derive(Clone)]
pub(super) struct Divider {
    pub(super) state: Entity<DividerState>,
    pub(super) store: Arc<AppStore>,
    pub(super) panel: Panel,
    pub(super) size: Pixels,
    pub(super) limits: Limits,
}

impl Divider {
    const fn key(&self) -> &'static str {
        match self.panel {
            Panel::Left => "left",
            Panel::Bottom => "bottom",
            Panel::Right => "right",
        }
    }

    /// The line itself, for the end of the panel's box: a Tab stop with the splitter role.
    /// Unfocused it draws nothing, the panel's own border shows.
    pub(super) fn line(&self, cx: &App) -> impl IntoElement + use<> {
        let t = *theme(cx);
        let id = self.key();
        let keys = self.clone();
        let (more, less) = (self.clone(), self.clone());
        let nudge = |d: Divider, by: Pixels| {
            move |_: Option<&gpui::accesskit::ActionData>, _: &mut Window, cx: &mut App| {
                let size = d.limits.clamp(d.size + by);
                choose(&d.store, &d.state, d.panel, Some(size), cx);
            }
        };
        let base = div()
            .id(format!("divider-{id}"))
            .debug_selector(move || format!("divider-{id}"))
            .role(Role::Splitter)
            .aria_label(self.panel.size_name())
            .aria_orientation(match self.panel {
                Panel::Bottom => Orientation::Horizontal,
                Panel::Left | Panel::Right => Orientation::Vertical,
            })
            .aria_numeric_value(f64::from(f32::from(self.size).round()))
            .aria_min_numeric_value(f64::from(f32::from(self.limits.min).round()))
            .aria_max_numeric_value(f64::from(f32::from(self.limits.max).round()))
            .aria_numeric_value_step(f64::from(f32::from(layout::DIVIDER_STEP)))
            .on_a11y_action(Action::Increment, nudge(more, layout::DIVIDER_STEP))
            .on_a11y_action(Action::Decrement, nudge(less, -layout::DIVIDER_STEP))
            .absolute()
            .tab_index(0)
            .focus(move |s| s.bg(t.accent))
            .on_key_down(move |ev: &KeyDownEvent, _, cx| {
                let Some(to) = key_move(keys.panel, keys.size, keys.limits, &ev.keystroke) else {
                    return;
                };
                let size = match to {
                    KeyMove::To(size) => Some(size),
                    KeyMove::Auto => None,
                };
                choose(&keys.store, &keys.state, keys.panel, size, cx);
                cx.stop_propagation();
            });
        let over = layout::DIVIDER_ACTIVE;
        match self.panel {
            Panel::Left => base.top_0().bottom_0().right(-BORDER).w(over),
            Panel::Right => base.top_0().bottom_0().left(-BORDER).w(over),
            Panel::Bottom => base.left_0().right_0().top(-BORDER).h(over),
        }
    }

    /// The area for the pointer over the line. The caller places it; it is
    /// [`layout::DIVIDER_GRIP`] wide, takes no room and reaches [`over_main`] over the graph.
    pub(super) fn grip(&self, cx: &App) -> gpui::Stateful<gpui::Div> {
        let t = *theme(cx);
        let id = self.key();
        let group = format!("divider-grip-{id}");
        let dragged = live_size(&self.state, self.panel, cx).is_some();
        let over = layout::DIVIDER_ACTIVE;
        let gap = over_main(self.panel);
        // Over the border and the pixel of the panel beside it, as the focused line.
        let mark = div()
            .debug_selector(move || format!("divider-mark-{id}"))
            .absolute()
            .group_hover(group.clone(), move |s| s.bg(t.accent));
        let mark = if dragged { mark.bg(t.accent) } else { mark };
        let mark = match self.panel {
            Panel::Left => mark.top_0().bottom_0().left(gap + BORDER - over).w(over),
            Panel::Right => mark.top_0().bottom_0().left(gap).w(over),
            Panel::Bottom => mark.left_0().right_0().top(gap).h(over),
        };
        let (press, reset, drag) = (self.clone(), self.clone(), self.clone());
        let grip = div()
            .id(format!("divider-grip-{id}"))
            .debug_selector(move || format!("divider-grip-{id}"))
            .group(group)
            .absolute()
            .block_mouse_except_scroll()
            .cursor(match self.panel {
                Panel::Bottom => CursorStyle::ResizeUpDown,
                Panel::Left | Panel::Right => CursorStyle::ResizeLeftRight,
            })
            // The press neither takes the focus from where it is nor selects text.
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                press.state.update(cx, |s, _| {
                    s.pressed = Some(Press {
                        at: ev.position,
                        size: press.size,
                        store: Arc::clone(&press.store),
                    });
                    s.live = None;
                });
            })
            .on_drag(DividerDrag(self.panel), move |_, _, window, cx| {
                drag.state.update(cx, |s, _| s.resized = Some(drag.panel));
                // The move that began the drag counts too.
                drag.drag_to(window.mouse_position(), cx);
                cx.new(|_| Empty)
            })
            .on_click(move |ev: &ClickEvent, _, cx| {
                if ev.click_count() == 2 {
                    choose(&reset.store, &reset.state, reset.panel, None, cx);
                }
            })
            .child(mark);
        match self.panel {
            Panel::Bottom => grip.left_0().right_0().h(layout::DIVIDER_GRIP),
            Panel::Left | Panel::Right => grip.top_0().bottom_0().w(layout::DIVIDER_GRIP),
        }
    }

    /// Gives the panel the size for the pointer at `position`.
    fn drag_to(&self, position: Point<Pixels>, cx: &mut App) {
        self.state.update(cx, |s, cx| {
            let Some(press) = &s.pressed else {
                return;
            };
            let size = dragged_size(self.panel, press.size, position - press.at);
            let live = Some((self.panel, self.limits.clamp(size)));
            if s.live != live {
                s.live = live;
                cx.notify();
            }
        });
    }

    /// Follows the pointer in `container`, which is there also when the pointer leaves the
    /// divider or the panel is hidden during the drag.
    pub(super) fn follow(&self, container: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
        let divider = self.clone();
        container.on_drag_move::<DividerDrag>(move |ev: &DragMoveEvent<DividerDrag>, _, cx| {
            if ev.drag(cx).0 == divider.panel {
                divider.drag_to(ev.event.position, cx);
            }
        })
    }
}

/// The width of a panel's own line.
pub(super) const BORDER: Pixels = px(1.0);

/// How far the grip of `panel` reaches over the graph: half of it, but less beside the right
/// panel, where the graph's scrollbar is.
pub(super) fn over_main(panel: Panel) -> Pixels {
    match panel {
        Panel::Left | Panel::Bottom => (layout::DIVIDER_GRIP - BORDER) / 2.0,
        Panel::Right => layout::DIVIDER_OVER_SCROLLBAR,
    }
}

/// Ends a drag of one of `container`'s dividers: the size goes to the store, once. A container
/// without a panel needs it too: the panel may be hidden during the drag.
pub(super) fn end_drag(
    container: gpui::Stateful<gpui::Div>,
    state: &Entity<DividerState>,
) -> gpui::Stateful<gpui::Div> {
    let end = |state: Entity<DividerState>| {
        move |cx: &mut App| {
            let (pressed, live) = state.update(cx, |s, _| (s.pressed.take(), s.live.take()));
            if let Some((press, (panel, size))) = pressed.zip(live) {
                choose(&press.store, &state, panel, Some(size), cx);
            }
        }
    };
    let (inside, outside) = (end(state.clone()), end(state.clone()));
    container
        .capture_any_mouse_up(move |_, _, cx| inside(cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| outside(cx))
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, point};

    use super::*;

    const LIMITS: Limits = Limits {
        min: px(160.0),
        max: px(480.0),
    };

    fn key(name: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: name.to_owned(),
            key_char: None,
        }
    }

    fn to(panel: Panel, name: &str, modifiers: Modifiers) -> Option<KeyMove> {
        key_move(panel, px(300.0), LIMITS, &key(name, modifiers))
    }

    #[test]
    fn the_arrows_move_the_line_and_not_the_panel() {
        let none = Modifiers::default();
        let sized = |w: f32| Some(KeyMove::To(px(w)));
        assert_eq!(to(Panel::Left, "right", none), sized(316.0));
        assert_eq!(to(Panel::Left, "left", none), sized(284.0));
        assert_eq!(to(Panel::Right, "right", none), sized(284.0));
        assert_eq!(to(Panel::Right, "left", none), sized(316.0));
        assert_eq!(to(Panel::Bottom, "up", none), sized(316.0));
        assert_eq!(to(Panel::Bottom, "down", none), sized(284.0));
        assert_eq!(to(Panel::Left, "up", none), None, "not along its line");
        assert_eq!(to(Panel::Bottom, "left", none), None);
        assert_eq!(to(Panel::Left, "right", Modifiers::shift()), sized(364.0));
    }

    #[test]
    fn home_end_and_enter_go_to_the_limits_and_back_to_the_automatic_size() {
        let none = Modifiers::default();
        assert_eq!(to(Panel::Left, "home", none), Some(KeyMove::To(px(160.0))));
        assert_eq!(to(Panel::Left, "end", none), Some(KeyMove::To(px(480.0))));
        assert_eq!(to(Panel::Left, "enter", none), Some(KeyMove::Auto));
        assert_eq!(to(Panel::Left, "tab", none), None);
        assert_eq!(
            to(Panel::Left, "end", Modifiers::control()),
            None,
            "Ctrl+End is the graph's"
        );
    }

    #[test]
    fn a_step_stops_at_the_limit() {
        let shift = Modifiers::shift();
        let at = |size: f32, name| key_move(Panel::Left, px(size), LIMITS, &key(name, shift));
        assert_eq!(at(470.0, "right"), Some(KeyMove::To(px(480.0))));
        assert_eq!(at(170.0, "left"), Some(KeyMove::To(px(160.0))));
    }

    #[test]
    fn a_drag_grows_the_panel_away_from_its_own_edge() {
        let by = point(px(20.0), px(-30.0));
        assert_eq!(dragged_size(Panel::Left, px(200.0), by), px(220.0));
        assert_eq!(dragged_size(Panel::Right, px(200.0), by), px(180.0));
        assert_eq!(dragged_size(Panel::Bottom, px(200.0), by), px(230.0));
    }

    #[test]
    fn limits_that_leave_no_room_give_the_smallest_size() {
        let tight = Limits {
            min: px(160.0),
            max: px(100.0),
        };
        assert_eq!(tight.clamp(px(300.0)), px(160.0));
    }
}

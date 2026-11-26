//! Focus for overlays (rust-coding-standards.md §15.5): an overlay takes focus when it opens,
//! keeps Tab and the arrow keys inside itself, and gives focus back when it closes.
//!
//! GPUI focus moves between frames, so the moves are deferred to after the current one; the
//! tab order is GPUI's (paint order), which inside one overlay is the TS DOM order.
//!
//! Tab and Shift+Tab never reach an overlay's key-down listener: GPUI dispatches key bindings
//! before key-down listeners, and GPUI Kit's `Root` binds them to its own focus move, which
//! steps out of the overlay. So an overlay marks itself with [`trap_tab`], whose key context
//! binds the two keys (deeper than `Root`'s, so they win) to actions that call
//! [`cycle_focus`]. [`bind_keys`] registers those bindings; run it once at start-up.

use std::cell::RefCell;

use gpui::{
    App, Context, FocusHandle, InteractiveElement, KeyBinding, WeakFocusHandle, Window, actions,
};

/// Steps through the window's tab stops at most this many times looking for one inside an
/// overlay (a window has far fewer).
const MAX_STEPS: usize = 4096;

actions!(
    overlay_focus,
    [
        /// Tab inside an overlay: the next tab stop inside it, wrapping at the end.
        FocusNextInside,
        /// Shift+Tab inside an overlay: the previous tab stop inside it, wrapping at the start.
        FocusPrevInside,
    ]
);

/// The key context of an overlay that keeps Tab inside itself ([`trap_tab`]).
pub const TRAP_CONTEXT: &str = "OverlayFocusTrap";

/// Binds Tab and Shift+Tab inside [`TRAP_CONTEXT`]; run once at start-up, after GPUI Kit's
/// init.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNextInside, Some(TRAP_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevInside, Some(TRAP_CONTEXT)),
    ]);
}

/// Keeps Tab and Shift+Tab inside `element`, the element that tracks `container`: they cycle
/// through its tab stops and wrap around (every dialog, menu and the palette).
pub fn trap_tab<E: InteractiveElement>(element: E, container: &FocusHandle) -> E {
    let next = container.clone();
    let prev = container.clone();
    element
        .key_context(TRAP_CONTEXT)
        .on_action(move |_: &FocusNextInside, window, cx| cycle_focus(&next, true, window, cx))
        .on_action(move |_: &FocusPrevInside, window, cx| cycle_focus(&prev, false, window, cx))
}

thread_local! {
    /// The focus targets of overlays that are closed now. A keeper does not give the focus back
    /// to one of them: a dialog opened from the command palette remembers the palette's input,
    /// which is gone when the dialog closes, and focusing it would leave the keys going nowhere.
    static CLOSED_TARGETS: RefCell<Vec<WeakFocusHandle>> = const { RefCell::new(Vec::new()) };
}

/// Notes that the overlay whose focus target is `target` opened (`open`) or closed.
fn note_target(target: &FocusHandle, open: bool) {
    CLOSED_TARGETS.with_borrow_mut(|closed| {
        closed.retain(|w| w != target && w.upgrade().is_some());
        if !open {
            closed.push(target.downgrade());
        }
    });
}

/// `handle` is the focus target of an overlay that is closed now.
fn is_closed_target(handle: &FocusHandle) -> bool {
    CLOSED_TARGETS.with_borrow(|closed| closed.iter().any(|w| w == handle))
}

/// Remembers which overlay is open and where focus was before it opened.
#[derive(Debug, Default)]
pub struct FocusKeeper {
    open: Option<String>,
    restore: Option<FocusHandle>,
    /// The focus target of what is open.
    target: Option<FocusHandle>,
}

impl FocusKeeper {
    /// A keeper with nothing open.
    pub fn new() -> Self {
        Self::default()
    }

    /// Call once per render with the key of what is open (a dialog name, a menu's target) and
    /// the handle to focus: when something opens (or another thing replaces it), focus moves to
    /// `target` after this frame and the previous focus is remembered; when it closes, the
    /// remembered focus comes back, unless it was the target of another overlay that has closed
    /// since (then the window's focus-lost fallback takes the focus). Returns true when
    /// something just opened.
    pub fn sync<V: 'static>(
        &mut self,
        open: Option<&str>,
        target: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<'_, V>,
    ) -> bool {
        if open == self.open.as_deref() {
            return false;
        }
        let was_open = self.open.is_some();
        self.open = open.map(str::to_owned);
        if open.is_some() {
            if !was_open {
                self.restore = window.focused(cx).filter(|f| f != target);
            }
            note_target(target, true);
            self.target = Some(target.clone());
            let target = target.clone();
            window.defer(cx, move |window, cx| window.focus(&target, cx));
            true
        } else {
            if let Some(closed) = self.target.take() {
                note_target(&closed, false);
            }
            if let Some(previous) = self.restore.take().filter(|p| !is_closed_target(p)) {
                window.defer(cx, move |window, cx| window.focus(&previous, cx));
            }
            false
        }
    }

    /// What is open, as last synced.
    pub fn open(&self) -> Option<&str> {
        self.open.as_deref()
    }
}

/// True when focus is on an element inside `container` (not on the container itself).
pub fn focus_inside(container: &FocusHandle, window: &Window, cx: &App) -> bool {
    container.contains_focused(window, cx) && !container.is_focused(window)
}

/// Moves focus to the next (or previous) tab stop inside `container`, wrapping around at its
/// ends: Tab in a dialog, the arrow keys in a menu. Does nothing when `container` has no tab
/// stop.
pub fn cycle_focus(container: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    let start = window.focused(cx);
    for _ in 0..MAX_STEPS {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let now = window.focused(cx);
        if focus_inside(container, window, cx) {
            return;
        }
        if now.is_none() || now == start {
            break;
        }
    }
    window.focus(container, cx);
}

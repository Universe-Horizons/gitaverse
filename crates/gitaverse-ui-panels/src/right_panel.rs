//! The right panel (TS `components/panels/RightPanel.tsx`): one of four modes
//! ([`crate::details::right_mode`]): the selected commit's details, the working changes with
//! the commit form, the demo rebase's conflict summary, or the pull request.
//!
//! The view owns what React kept in components: the commit form's summary and description inputs
//! (kept in step with `AppState::summary` and `desc`), the pull request's reply (local, as the
//! TS `useState`), the virtual lists of the commit files and the working changes, and the
//! bounds of the "More actions" button that its menu opens under.

mod commit_details;
mod conflict_panel;
mod pull_request_panel;
mod working_changes;

use std::cell::Cell;
use std::rc::Rc;

use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_theme::{StoreHandle, fonts, theme};
use gpui::{
    AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Render, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};

use crate::details::{RightMode, right_mode};
use crate::elements::{VirtualRows, arrow};

pub use self::commit_details::CommitItem;
pub use self::working_changes::WipItem;

/// Where the panel takes "now" for relative dates and the local time zone for dates.
#[derive(Clone)]
pub struct PanelClock {
    now: Rc<dyn Fn() -> i64>,
    utc_offset_minutes: i64,
}

impl PanelClock {
    /// A clock reading `now` (milliseconds since the epoch) at `utc_offset_minutes` from UTC.
    pub fn new(now: impl Fn() -> i64 + 'static, utc_offset_minutes: i64) -> Self {
        Self {
            now: Rc::new(now),
            utc_offset_minutes,
        }
    }

    /// The demo's clock: the prototype's fixed "now" (TS `relativeDate` defaulted to
    /// `DEMO_NOW`), in UTC.
    pub fn demo() -> Self {
        Self::new(|| DEMO_NOW, 0)
    }

    /// Now, in milliseconds since the epoch.
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    /// The offset of local time from UTC, in minutes.
    pub fn utc_offset_minutes(&self) -> i64 {
        self.utc_offset_minutes
    }
}

impl std::fmt::Debug for PanelClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanelClock")
            .field("utc_offset_minutes", &self.utc_offset_minutes)
            .finish_non_exhaustive()
    }
}

/// The right panel view (TS `RightPanel`).
pub struct RightPanel {
    store: Entity<StoreHandle>,
    summary: Entity<InputState>,
    desc: Entity<TextareaState>,
    reply: Entity<InputState>,
    commit_rows: VirtualRows<CommitItem>,
    wip_rows: VirtualRows<WipItem>,
    more_bounds: Rc<Cell<Bounds<Pixels>>>,
    clock: PanelClock,
    _subscriptions: Vec<Subscription>,
}

impl RightPanel {
    /// The panel over the store; it re-renders on every store change. Dates are relative to the
    /// demo's fixed "now" until [`RightPanel::set_clock`].
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let state = store.read(cx).state();
        let (summary_text, desc_text) = (state.summary.clone(), state.desc.clone());
        let summary = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Summary")
                .default_value(summary_text)
        });
        // No Kit placeholder: Kit draws one line only, so the commit form draws
        // `DESCRIPTION_PLACEHOLDER` itself, wrapping as the TS `<textarea>` placeholder did.
        let desc = cx.new(|cx| TextareaState::new(window, cx).default_value(desc_text));
        let reply = cx.new(|cx| InputState::new(window, cx).placeholder("Reply…"));
        let typed_summary = cx.subscribe_in(&summary, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.store.read(cx).store().update(|s| {
                    if s.summary == value {
                        return false;
                    }
                    s.summary = value;
                    true
                });
            }
        });
        let typed_desc = cx.subscribe_in(&desc, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.store.read(cx).store().update(|s| {
                    if s.desc == value {
                        return false;
                    }
                    s.desc = value;
                    true
                });
            }
        });
        let synced = cx.observe_in(&store, window, |this, store, window, cx| {
            let state = store.read(cx).state();
            if this.summary.read(cx).value() != state.summary.as_str() {
                let value = state.summary.clone();
                this.summary
                    .update(cx, |input, cx| input.set_value(value, window, cx));
            }
            if this.desc.read(cx).value() != state.desc.as_str() {
                let value = state.desc.clone();
                this.desc
                    .update(cx, |input, cx| input.set_value(value, window, cx));
            }
            cx.notify();
        });
        Self {
            store,
            summary,
            desc,
            reply,
            commit_rows: VirtualRows::new(),
            wip_rows: VirtualRows::new(),
            more_bounds: Rc::new(Cell::new(Bounds::default())),
            clock: PanelClock::demo(),
            _subscriptions: vec![typed_summary, typed_desc, synced],
        }
    }

    /// Sets where relative dates take "now" and the local time zone (the desktop passes the
    /// system clock and the local offset).
    pub fn set_clock(&mut self, clock: PanelClock, cx: &mut Context<'_, Self>) {
        self.clock = clock;
        cx.notify();
    }

    /// Moves keyboard focus to the commit summary.
    pub fn focus_summary(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.summary.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Moves keyboard focus to the commit description.
    pub fn focus_description(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.desc.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Moves keyboard focus to the pull request's reply.
    pub fn focus_reply(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.reply.update(cx, |input, cx| input.focus(window, cx));
    }

    /// The summary input.
    pub fn summary_input(&self) -> &Entity<InputState> {
        &self.summary
    }

    /// The description input.
    pub fn description_input(&self) -> &Entity<TextareaState> {
        &self.desc
    }

    /// The pull request's reply input.
    pub fn reply_input(&self) -> &Entity<InputState> {
        &self.reply
    }
}

impl Render for RightPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);
        let (mode, commit) = right_mode(&s);
        let body = match (mode, commit) {
            (RightMode::PullRequest, _) => {
                pull_request_panel::render(&s, &store, &self.reply, &t).into_any_element()
            }
            (RightMode::Conflict, _) => conflict_panel::render(&s, &store, &t).into_any_element(),
            (RightMode::Commit, Some(c)) => {
                let id = c.id.clone();
                commit_details::render(
                    &s,
                    &id,
                    &store,
                    &mut self.commit_rows,
                    &self.more_bounds,
                    &self.clock,
                    cx,
                )
                .into_any_element()
            }
            (RightMode::Commit | RightMode::Wip, _) => working_changes::render(
                &s,
                &store,
                &mut self.wip_rows,
                &working_changes::CommitFormInputs {
                    summary: &self.summary,
                    desc: &self.desc,
                },
                &t,
                window,
                cx,
            )
            .into_any_element(),
        };
        div()
            .id("right-panel")
            .debug_selector(|| "right-panel".to_owned())
            .role(Role::Complementary)
            .aria_label("Details")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .text_color(t.text)
            .font_family(fonts::SANS)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if let Some(down) = arrow(event)
                    && (this.commit_rows.move_focus(down, window, cx)
                        || this.wip_rows.move_focus(down, window, cx))
                {
                    cx.stop_propagation();
                }
            }))
            .child(body)
    }
}
